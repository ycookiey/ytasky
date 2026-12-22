//! Several real ytasky processes on one data directory.

use std::path::Path;
use std::process::{Command, Output};
use tempfile::TempDir;

/// A command on an isolated data and config dir that cannot reach the network.
fn ytasky(dir: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_ytasky"));
    cmd.env("YTASKY_DATA_DIR", dir.join("data"))
        .env("YTASKY_CONFIG_DIR", dir.join("config"))
        .env("HTTPS_PROXY", "http://127.0.0.1:9")
        .env("HTTP_PROXY", "http://127.0.0.1:9");
    cmd
}

fn run(dir: &Path, args: &[&str]) -> Output {
    let out = ytasky(dir).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out
}

fn init() -> TempDir {
    let tmp = TempDir::new().unwrap();
    run(tmp.path(), &["init", "--yes"]);
    tmp
}

fn titles(dir: &Path, date: &str) -> Vec<String> {
    let out = run(dir, &["list", "--date", date]);
    let tasks: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let mut titles: Vec<String> = tasks
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["title"].as_str().unwrap().to_string())
        .collect();
    titles.sort();
    titles
}

#[test]
fn commands_running_at_the_same_time_all_succeed() {
    let tmp = init();
    let day = "2027-03-01";
    std::thread::scope(|s| {
        for w in 0..4 {
            let dir = tmp.path();
            s.spawn(move || {
                for i in 0..5 {
                    let title = format!("cli{w}-{i}");
                    run(dir, &["add", "-t", &title, "-c", "3", "-D", "30", "--date", day]);
                }
            });
        }
    });
    let want: Vec<String> = (0..4).flat_map(|w| (0..5).map(move |i| format!("cli{w}-{i}"))).collect();
    assert_eq!(titles(tmp.path(), day), want);
}

#[cfg(feature = "mcp")]
mod mcp {
    use super::*;
    use serde_json::{Value, json};
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Child, ChildStdin, ChildStdout, Stdio};

    struct Server {
        child: Child,
        input: Option<ChildStdin>,
        output: BufReader<ChildStdout>,
        last_id: u64,
    }

    impl Server {
        fn start(dir: &Path) -> Self {
            let mut child = ytasky(dir)
                .arg("mcp")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let input = child.stdin.take();
            let output = BufReader::new(child.stdout.take().unwrap());
            let mut server = Server { child, input, output, last_id: 0 };
            server.request(
                "initialize",
                json!({
                    "protocolVersion": "2024-11-05",
                    "capabilities": {},
                    "clientInfo": { "name": "test", "version": "0" },
                }),
            );
            server.send(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
            server
        }

        fn send(&mut self, message: Value) {
            writeln!(self.input.as_mut().unwrap(), "{message}").unwrap();
        }

        fn request(&mut self, method: &str, params: Value) -> Value {
            self.last_id += 1;
            let id = self.last_id;
            self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
            loop {
                let mut line = String::new();
                assert!(self.output.read_line(&mut line).unwrap() > 0, "the server has exited");
                let reply: Value = serde_json::from_str(&line).unwrap();
                if reply["id"] == id {
                    return reply;
                }
            }
        }

        fn call(&mut self, tool: &str, arguments: Value) -> Value {
            let reply = self.request("tools/call", json!({ "name": tool, "arguments": arguments }));
            let text = reply["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or_else(|| panic!("{tool}: {reply}"));
            serde_json::from_str(text).unwrap()
        }
    }

    impl Drop for Server {
        fn drop(&mut self) {
            drop(self.input.take()); // the server exits when its input closes
            let _ = self.child.wait();
        }
    }

    /// The MCP server refuses a rule it could not use. One that is already saved is reported
    /// next to the tasks of the day.
    #[test]
    fn unusable_recurrence_is_refused_or_reported() {
        let tmp = init();
        let mut server = Server::start(tmp.path());
        let rule = |data: &str| {
            json!({
                "title": "週次",
                "category": "3",
                "duration": 30,
                "pattern": "weekly",
                "pattern_data": data,
                "start_date": "2027-01-04",
            })
        };
        let reply = server.request(
            "tools/call",
            json!({ "name": "add_recurrence", "arguments": rule("MO,WE") }),
        );
        let message = reply["error"]["message"].as_str().unwrap_or_else(|| panic!("{reply}"));
        assert!(message.contains("MO,WE") && message.contains("days"), "{message}");
        server.call("add_recurrence", rule(r#"{"days":[1,3]}"#));

        let mut db = ybasey::Database::open(&tmp.path().join("data"), Some("other")).unwrap();
        let fields = [
            ("title", "壊れた規則"),
            ("category_id", "3"),
            ("duration_min", "30"),
            ("pattern", "weekly"),
            ("pattern_data", "none"),
            ("start_date", "2027-01-04"),
        ];
        let fields: Vec<_> =
            fields.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        db.insert("recurrences", ybasey::NewRecord::from(fields)).unwrap();

        let day = server.call("list_tasks", json!({ "date": "2027-01-04" }));
        assert_eq!(day["tasks"].as_array().unwrap().len(), 1);
        assert!(day["warnings"][0].as_str().unwrap().contains("壊れた規則"), "{day}");
        assert_eq!(titles(tmp.path(), "2027-01-06"), ["週次"]);
    }

    /// Three servers and a CLI add 126 tasks at the same time; all of them stay, and every
    /// server sees them all.
    #[test]
    fn servers_and_cli_lose_nothing() {
        let tmp = init();
        let day = "2027-03-01";
        let mut servers: Vec<Server> = (0..3).map(|_| Server::start(tmp.path())).collect();
        std::thread::scope(|s| {
            for (w, server) in servers.iter_mut().enumerate() {
                s.spawn(move || {
                    for i in 0..40 {
                        let mut task = json!({
                            "title": format!("mcp{w}-{i:02}"),
                            "category": "3",
                            "duration": 30,
                            "date": day,
                        });
                        if i % 5 == 0 {
                            task["fixed_start"] = json!(format!("{:02}:00", 8 + i % 12));
                        }
                        server.call("add_task", task);
                    }
                });
            }
            for i in 0..6 {
                run(tmp.path(), &["add", "-t", &format!("cli-{i}"), "-c", "3", "-D", "30", "--date", day]);
            }
        });

        let mut want: Vec<String> = (0..6).map(|i| format!("cli-{i}")).collect();
        want.extend((0..3).flat_map(|w| (0..40).map(move |i| format!("mcp{w}-{i:02}"))));
        assert_eq!(titles(tmp.path(), day), want);
        for server in &mut servers {
            let seen = server.call("list_tasks", json!({ "date": day }));
            assert_eq!(seen["tasks"].as_array().unwrap().len(), want.len());
            let report = server.call("report", json!({ "date": day }));
            assert_eq!(report["by_category"][0]["planned_min"], 30 * want.len());
        }
    }
}
