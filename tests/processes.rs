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
                    run(
                        dir,
                        &["add", "-t", &title, "-c", "3", "-D", "30", "--date", day],
                    );
                }
            });
        }
    });
    let want: Vec<String> = (0..4)
        .flat_map(|w| (0..5).map(move |i| format!("cli{w}-{i}")))
        .collect();
    assert_eq!(titles(tmp.path(), day), want);
}

/// Titles with full-width and no-break spaces, which the data files quote.
#[test]
fn titles_with_any_space_are_kept() {
    let tmp = init();
    let day = "2027-03-01";
    let mut want = [
        "会議\u{3000}資料",
        "a\u{a0}b",
        "\u{3000}前後\u{3000}",
        "half width",
    ];
    for title in want {
        run(
            tmp.path(),
            &["add", "-t", title, "-c", "3", "-D", "30", "--date", day],
        );
    }
    want.sort();
    assert_eq!(titles(tmp.path(), day), want);
    run(tmp.path(), &["edit", "1", "-t", "編集\u{3000}後"]);
    assert!(titles(tmp.path(), day).contains(&"編集\u{3000}後".to_string()));
}

/// Categories are accepted by id, English name and Japanese name everywhere.
#[test]
fn category_names_are_accepted() {
    let tmp = init();
    let day = "2027-03-01";
    let categories = || -> Vec<String> {
        let out = run(tmp.path(), &["list", "--date", day]);
        let tasks: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let tasks = tasks.as_array().unwrap();
        tasks
            .iter()
            .map(|t| t["category_id"].as_str().unwrap().to_string())
            .collect()
    };
    for category in ["3", "work", "Study", "開発・仕事", "errand"] {
        run(
            tmp.path(),
            &["add", "-t", "x", "-c", category, "-D", "30", "--date", day],
        );
    }
    assert_eq!(categories(), ["3", "3", "4", "3", "9"]);
    run(tmp.path(), &["edit", "1", "-c", "sleep"]);
    assert_eq!(categories()[0], "1");
    run(
        tmp.path(),
        &["add-backlog", "-t", "x", "-c", "meal", "-D", "30"],
    );
    run(tmp.path(), &["edit-backlog", "6", "-c", "break"]);
    run(
        tmp.path(),
        &[
            "add-recurrence",
            "-t",
            "x",
            "-c",
            "commute",
            "-D",
            "30",
            "-p",
            "daily",
            "--start-date",
            "2027-04-01",
        ],
    );
    run(tmp.path(), &["edit-recurrence", "1", "-c", "exercise"]);

    let out = ytasky(tmp.path())
        .args(["add", "-t", "x", "-c", "wrok", "-D", "30", "--date", day])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let message = String::from_utf8_lossy(&out.stderr);
    assert!(
        message.contains("wrok") && message.contains("3 開発・仕事 (work)"),
        "{message}"
    );
    assert_eq!(categories().len(), 5);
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
            let mut server = Server {
                child,
                input,
                output,
                last_id: 0,
            };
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
                assert!(
                    self.output.read_line(&mut line).unwrap() > 0,
                    "the server has exited"
                );
                let reply: Value = serde_json::from_str(&line).unwrap();
                if reply["id"] == id {
                    return reply;
                }
            }
        }

        fn call(&mut self, tool: &str, arguments: Value) -> Value {
            let reply = self.request(
                "tools/call",
                json!({ "name": tool, "arguments": arguments }),
            );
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

    #[test]
    fn category_names_are_accepted_by_every_tool() {
        let tmp = init();
        let mut server = Server::start(tmp.path());
        let day = "2027-03-01";
        let names = [
            "sleep", "meal", "work", "study", "exercise", "personal", "break", "commute", "errand",
        ];
        for name in names {
            let task = json!({ "title": name, "category": name, "duration": 30, "date": day });
            server.call("add_task", task);
        }
        let ids = |list: &Value| -> Vec<String> {
            let tasks = list["tasks"].as_array().unwrap();
            tasks
                .iter()
                .map(|t| t["category_id"].as_str().unwrap().to_string())
                .collect()
        };
        let list = server.call("list_tasks", json!({ "date": day }));
        assert_eq!(ids(&list), ["1", "2", "3", "4", "5", "6", "7", "8", "9"]);

        server.call("edit_task", json!({ "id": 1, "category": "work" }));
        server.call(
            "add_backlog",
            json!({ "title": "x", "category": "study", "duration": 30 }),
        );
        server.call("edit_backlog", json!({ "id": 10, "category": "errand" }));
        server.call("edit_task", json!({ "id": 2, "title": "category kept" }));
        let list = server.call("list_tasks", json!({ "date": day }));
        assert_eq!(ids(&list)[..2], ["3", "2"]);
        let backlog = server.call("list_backlog", json!({}));
        assert_eq!(ids(&backlog), ["9"]);

        let rule = json!({
            "title": "x",
            "category": "meal",
            "duration": 30,
            "pattern": "daily",
            "start_date": "2027-04-01",
        });
        server.call("add_recurrence", rule);
        server.call("edit_recurrence", json!({ "id": 1, "category": "commute" }));
        let rules = server.call("list_recurrences", json!({}));
        assert_eq!(rules["recurrences"][0]["category_id"], "8");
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
        let message = reply["error"]["message"]
            .as_str()
            .unwrap_or_else(|| panic!("{reply}"));
        assert!(
            message.contains("MO,WE") && message.contains("days"),
            "{message}"
        );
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
        let fields: Vec<_> = fields
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        db.insert("recurrences", ybasey::NewRecord::from(fields))
            .unwrap();

        let day = server.call("list_tasks", json!({ "date": "2027-01-04" }));
        assert_eq!(day["tasks"].as_array().unwrap().len(), 1);
        assert!(
            day["warnings"][0].as_str().unwrap().contains("壊れた規則"),
            "{day}"
        );
        assert_eq!(titles(tmp.path(), "2027-01-06"), ["週次"]);
    }

    #[test]
    fn one_day_of_a_recurrence_stays_removed() {
        let tmp = init();
        let mut server = Server::start(tmp.path());
        let mut other = Server::start(tmp.path());
        let rule = json!({
            "title": "毎日",
            "category": "3",
            "duration": 30,
            "pattern": "daily",
            "start_date": "2027-03-01",
        });
        server.call("add_recurrence", rule);
        for (day, tool) in [("2027-03-01", "delete_task"), ("2027-03-02", "to_backlog")] {
            let list = server.call("list_tasks", json!({ "date": day }));
            server.call(tool, json!({ "id": list["tasks"][0]["id"] }));
            for server in [&mut server, &mut other] {
                let list = server.call("list_tasks", json!({ "date": day }));
                assert_eq!(list["tasks"], json!([]), "{tool}");
            }
        }
        assert_eq!(titles(tmp.path(), "2027-03-03"), ["毎日"]);
        let backlog = other.call("list_backlog", json!({}));
        assert_eq!(backlog["tasks"].as_array().unwrap().len(), 1);
    }

    fn day(offset: i64) -> String {
        (chrono::Local::now().date_naive() + chrono::Duration::days(offset)).to_string()
    }

    /// Ids and start times of the day's tasks.
    fn starts(server: &mut Server, date: &str) -> Vec<(i64, String)> {
        let list = server.call("list_tasks", json!({ "date": date }));
        let tasks = list["tasks"].as_array().unwrap();
        tasks
            .iter()
            .map(|t| {
                (
                    t["id"].as_i64().unwrap(),
                    t["fixed_start"].as_str().unwrap().to_string(),
                )
            })
            .collect()
    }

    fn daily_rule(server: &mut Server) -> i64 {
        let rule = json!({
            "title": "毎日",
            "category": "3",
            "duration": 30,
            "fixed_start": "13:00",
            "pattern": "daily",
            "start_date": day(-1),
        });
        server.call("add_recurrence", rule)["id"].as_i64().unwrap()
    }

    /// `edit_recurrence` changes the tasks that exist already, in the MCP server and the CLI.
    #[test]
    fn changed_rule_reaches_its_existing_tasks() {
        let tmp = init();
        let mut server = Server::start(tmp.path());
        let mut other = Server::start(tmp.path());
        let rule = daily_rule(&mut server);
        let days: Vec<String> = (-1..4).map(day).collect();
        let ids: Vec<i64> = days.iter().map(|d| starts(&mut server, d)[0].0).collect();
        server.call("edit_task", json!({ "id": ids[3], "fixed_start": "10:00" }));

        let result = other.call(
            "edit_recurrence",
            json!({ "id": rule, "fixed_start": "15:00" }),
        );
        let now = |server: &mut Server| -> Vec<String> {
            days.iter()
                .map(|d| starts(server, d)[0].1.clone())
                .collect()
        };
        for server in [&mut server, &mut other] {
            assert_eq!(now(server), ["13:00", "13:00", "15:00", "10:00", "15:00"]);
        }
        assert_eq!(
            (&result["updated"], &result["kept"]),
            (&json!(2), &json!(1))
        );
        assert_eq!(result["kept_dates"], json!([days[3]]));

        let out = run(
            tmp.path(),
            &["edit-recurrence", &rule.to_string(), "-f", "16:00"],
        );
        let result: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(
            now(&mut server),
            ["13:00", "13:00", "16:00", "10:00", "16:00"]
        );
        assert_eq!(
            (&result["updated"], &result["kept_dates"]),
            (&json!(2), &json!([days[3]]))
        );
    }

    /// `delete_recurrence` removes the unchanged tasks from tomorrow on, in the MCP server and
    /// the CLI.
    #[test]
    fn deleted_rule_takes_its_future_tasks_along() {
        let tmp = init();
        let mut server = Server::start(tmp.path());
        let mut other = Server::start(tmp.path());
        let days: Vec<String> = (-1..5).map(day).collect();
        for cli in [false, true] {
            let rule = daily_rule(&mut server);
            let ids: Vec<i64> = days
                .iter()
                .map(|d| starts(&mut server, d).last().unwrap().0)
                .collect();
            server.call("edit_task", json!({ "id": ids[2], "duration": 60 }));
            server.call("start_task", json!({ "id": ids[3] }));

            let result = if cli {
                let out = run(tmp.path(), &["delete-recurrence", &rule.to_string()]);
                serde_json::from_slice(&out.stdout).unwrap()
            } else {
                other.call("delete_recurrence", json!({ "id": rule }))
            };
            let left: Vec<usize> = days.iter().map(|d| starts(&mut server, d).len()).collect();
            assert_eq!(left, [1, 1, 1, 1, 0, 0]);
            assert_eq!(
                (&result["removed"], &result["kept"]),
                (&json!(2), &json!(2))
            );
            assert_eq!(result["kept_dates"], json!([days[2], days[3]]));
            for id in &ids[..4] {
                server.call("delete_task", json!({ "id": id }));
            }
        }
        let reply = server.request(
            "tools/call",
            json!({ "name": "delete_recurrence", "arguments": { "id": 99 } }),
        );
        assert!(reply["error"].is_object(), "{reply}");
    }

    /// Three servers change a rule, add tasks and list the days at the same time, and one of
    /// them deletes a second rule. No added task is lost, and every day ends with one task of
    /// the rule, as last changed.
    #[test]
    fn rule_changes_and_additions_at_the_same_time_lose_nothing() {
        let tmp = init();
        let mut servers: Vec<Server> = (0..3).map(|_| Server::start(tmp.path())).collect();
        let days: Vec<String> = (1..11).map(day).collect();
        let rule = daily_rule(&mut servers[0]);
        let gone = daily_rule(&mut servers[0]);
        for d in &days {
            assert_eq!(starts(&mut servers[0], d).len(), 2);
        }
        std::thread::scope(|s| {
            for (w, server) in servers.iter_mut().enumerate() {
                let days = &days;
                s.spawn(move || {
                    for i in 0..30 {
                        let d = &days[(i * 7 + w) % days.len()];
                        let mut task = json!({
                            "title": format!("add{w}-{i:02}"),
                            "category": "4",
                            "duration": 15,
                            "date": d,
                        });
                        if i % 3 == 0 {
                            task["fixed_start"] = json!(format!("{:02}:30", 8 + i % 12));
                        }
                        server.call("add_task", task);
                        if i % 2 == w % 2 {
                            let start = format!("{:02}:{:02}", 14 + w, i);
                            server.call(
                                "edit_recurrence",
                                json!({ "id": rule, "fixed_start": start }),
                            );
                        }
                        if i == 15 && w == 1 {
                            server.call("delete_recurrence", json!({ "id": gone }));
                        }
                        server.call("list_tasks", json!({ "date": days[i % days.len()] }));
                    }
                });
            }
        });
        let rules = servers[0].call("list_recurrences", json!({}));
        assert_eq!(rules["recurrences"].as_array().unwrap().len(), 1);
        let start = rules["recurrences"][0]["fixed_start"].as_i64().unwrap();
        let start = format!("{:02}:{:02}", start / 60, start % 60);
        let mut want: Vec<String> = (0..3)
            .flat_map(|w| (0..30).map(move |i| format!("add{w}-{i:02}")))
            .collect();
        want.sort();
        for server in &mut servers {
            let mut added = Vec::new();
            for d in &days {
                let list = server.call("list_tasks", json!({ "date": d }));
                let mut of_rule = Vec::new();
                for (i, task) in list["tasks"].as_array().unwrap().iter().enumerate() {
                    assert_eq!(task["sort_order"], i, "{d}");
                    if task["title"] == "毎日" {
                        of_rule.push(task["fixed_start"].as_str().unwrap().to_string());
                    } else {
                        added.push(task["title"].as_str().unwrap().to_string());
                    }
                }
                assert_eq!(of_rule, [start.clone()], "{d}");
            }
            added.sort();
            assert_eq!(added, want);
        }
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
                run(
                    tmp.path(),
                    &[
                        "add",
                        "-t",
                        &format!("cli-{i}"),
                        "-c",
                        "3",
                        "-D",
                        "30",
                        "--date",
                        day,
                    ],
                );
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
