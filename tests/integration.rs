//! Integration tests: CLI/TUI-equivalent same data directory access
//!
//! Verifies that two Database handles opened on the same directory:
//! 1. Can see inserts from the other handle after refresh
//! 2. Never produce duplicate IDs under concurrent inserts (sequential via 2 handles)

use std::path::Path;
use tempfile::TempDir;
use ybasey::Database;

fn setup_db(data_dir: &Path) -> Database {
    std::fs::write(data_dir.join("_meta"), "tz: Asia/Tokyo\nview_sync: async\n").unwrap();
    let mut db = Database::open(data_dir, Some("integration-test")).unwrap();
    ytasky::init::apply_schema(&mut db).unwrap();
    db
}

#[test]
fn test_cli_insert_visible_to_another_handle() {
    let tmp = TempDir::new().unwrap();
    let mut db_a = setup_db(tmp.path());

    let mut db_b = Database::open(tmp.path(), Some("handle-b")).unwrap();

    let id = ytasky::db::insert_task(&mut db_a, "2026-04-19", "共有テスト", "1", 30, None).unwrap();
    assert!(id > 0);

    // Handle B sees the insert only after refresh.
    db_b.refresh().unwrap();

    let tasks = ytasky::db::load_tasks(&mut db_b, "2026-04-19").unwrap();
    assert_eq!(
        tasks.len(),
        1,
        "handle B が handle A の insert を refresh 後に参照できる"
    );
    assert_eq!(tasks[0].title, "共有テスト");
}

#[test]
fn test_concurrent_handles_no_duplicate_id() {
    let tmp = TempDir::new().unwrap();
    let mut db_a = setup_db(tmp.path());
    let mut db_b = Database::open(tmp.path(), Some("handle-b")).unwrap();

    let mut ids = Vec::new();

    for i in 0..50 {
        let id = ytasky::db::insert_task(&mut db_a, "2026-04-19", &format!("A-{i}"), "1", 15, None)
            .unwrap();
        ids.push(id);
    }

    db_b.refresh().unwrap();
    for i in 0..50 {
        let id = ytasky::db::insert_task(&mut db_b, "2026-04-19", &format!("B-{i}"), "1", 15, None)
            .unwrap();
        ids.push(id);
    }

    let mut sorted = ids.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(
        ids.len(),
        sorted.len(),
        "100 inserts (2 handles) で id 重複: {:?}",
        ids
    );

    db_a.refresh().unwrap();
    let tasks = ytasky::db::load_tasks(&mut db_a, "2026-04-19").unwrap();
    assert_eq!(tasks.len(), 100);
}

// ---- handles that write without refreshing first ---------------------------------

fn titles(db: &mut Database, date: &str) -> Vec<String> {
    ytasky::db::load_tasks(db, date)
        .unwrap()
        .into_iter()
        .map(|t| t.title)
        .collect()
}

/// The TUI, its sync threads, MCP servers and the CLI each hold their own handle.
#[test]
fn test_stale_handles_lose_nothing() {
    let tmp = TempDir::new().unwrap();
    let mut a = setup_db(tmp.path());
    let mut b = Database::open(tmp.path(), Some("handle-b")).unwrap();

    let day = "2026-04-19";
    let first = ytasky::db::insert_task(&mut a, day, "A1", "1", 30, None).unwrap();
    let second = ytasky::db::insert_task(&mut b, day, "B1", "1", 30, Some(540)).unwrap();
    ytasky::db::insert_task(&mut a, day, "A2", "1", 30, None).unwrap();
    // Both handles edit a task the other one created.
    ytasky::db::update_actual(&mut b, first, Some(500), None).unwrap();
    ytasky::db::update_task(&mut a, second, "B1 renamed", "1", 45, Some(540)).unwrap();
    // Moving to the backlog renumbers the day, which must not touch deleted tasks.
    let third = ytasky::db::insert_task(&mut b, day, "B2", "1", 30, None).unwrap();
    ytasky::db::set_backlog_flag(&mut a, third, true).unwrap();
    ytasky::db::insert_backlog_task(&mut b, "B3", "1", 30, None).unwrap();

    let mut fresh = Database::open(tmp.path(), Some("fresh")).unwrap();
    let tasks = ytasky::db::load_tasks(&mut fresh, day).unwrap();
    assert_eq!(titles(&mut fresh, day), ["A1", "B1 renamed", "A2"]);
    assert_eq!(
        tasks.iter().map(|t| t.sort_order).collect::<Vec<_>>(),
        [0, 1, 2]
    );
    assert_eq!(tasks[0].actual_start, Some(500));
    assert_eq!(tasks[1].duration_min, 45);
    let backlog = ytasky::db::load_backlog_tasks(&fresh).unwrap();
    assert_eq!(
        backlog.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(),
        ["B2", "B3"]
    );
    assert_eq!(
        backlog.iter().map(|t| t.sort_order).collect::<Vec<_>>(),
        [0, 1]
    );
}

/// Several processes showing a day for the first time generate its recurring task once.
#[test]
fn test_recurring_task_is_generated_once() {
    let tmp = TempDir::new().unwrap();
    let mut a = setup_db(tmp.path());
    ytasky::db::insert_recurrence(
        &mut a,
        "毎日",
        "1",
        30,
        None,
        "daily",
        None,
        "2026-04-01",
        None,
    )
    .unwrap();
    let mut others: Vec<Database> = (0..3)
        .map(|i| Database::open(tmp.path(), Some(&format!("other-{i}"))).unwrap())
        .collect();

    // One after another, none of them refreshed.
    for db in &mut others {
        assert_eq!(titles(db, "2026-04-19"), ["毎日"]);
    }

    // And at the same time.
    let start = std::sync::Barrier::new(others.len());
    std::thread::scope(|s| {
        for db in &mut others {
            s.spawn(|| {
                start.wait();
                for day in 20..30 {
                    ytasky::db::load_tasks(db, &format!("2026-04-{day}")).unwrap();
                }
            });
        }
    });

    let mut fresh = Database::open(tmp.path(), Some("fresh")).unwrap();
    for day in 19..30 {
        assert_eq!(
            titles(&mut fresh, &format!("2026-04-{day}")),
            ["毎日"],
            "4/{day}"
        );
    }
}

/// Undoing the order of a day skips a task another process has deleted since.
#[test]
fn test_apply_sort_orders_skips_deleted_tasks() {
    let tmp = TempDir::new().unwrap();
    let mut a = setup_db(tmp.path());
    let day = "2026-04-19";
    let first = ytasky::db::insert_task(&mut a, day, "t1", "1", 30, None).unwrap();
    ytasky::db::insert_task(&mut a, day, "t2", "1", 30, None).unwrap();
    let orders = ytasky::db::snapshot_sort_orders(&a, day).unwrap();
    let mut b = Database::open(tmp.path(), Some("handle-b")).unwrap();
    ytasky::db::delete_task(&mut b, first).unwrap();
    ytasky::db::apply_sort_orders(&mut a, &orders).unwrap();
    assert_eq!(titles(&mut a, day), ["t2"]);
}
