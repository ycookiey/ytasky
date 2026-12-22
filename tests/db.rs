//! Integration tests for the `db` module.
//!
//! Each test opens its own database in a temporary directory.

use std::path::Path;

// ---- setup helper ------------------------------------------------------------

fn setup_db(data_dir: &Path) -> ybasey::Database {
    std::fs::write(data_dir.join("_meta"), "tz: Asia/Tokyo\nview_sync: async\n").unwrap();
    let mut db = ybasey::Database::open(data_dir, Some("test-db")).unwrap();
    ytasky::init::apply_schema(&mut db).unwrap();
    db
}

// ---- load_categories ---------------------------------------------------------

#[test]
fn test_load_categories_returns_9() {
    let tmp = tempfile::tempdir().unwrap();
    let db = setup_db(tmp.path());
    let cats = ytasky::db::load_categories(&db).unwrap();
    assert_eq!(cats.len(), 9);
    // Category ids are the strings "1".."9".
    assert!(cats.iter().any(|c| c.id == "1"));
    assert!(cats.iter().any(|c| c.id == "9"));
}

// ---- load_tasks / insert_task / delete_task ----------------------------------

#[test]
fn test_insert_and_load_task() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());

    let id = ytasky::db::insert_task(&mut db, "2026-04-19", "テスト", "1", 30, None).unwrap();
    assert!(id > 0);

    let tasks = ytasky::db::load_tasks(&mut db, "2026-04-19").unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].title, "テスト");
    assert_eq!(tasks[0].category_id, "1");
    assert_eq!(tasks[0].duration_min, 30);
    assert!(!tasks[0].is_backlog);
}

#[test]
fn test_load_tasks_empty_day() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());
    let tasks = ytasky::db::load_tasks(&mut db, "2026-04-20").unwrap();
    assert!(tasks.is_empty());
}

#[test]
fn test_load_tasks_filter_is_backlog() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());

    ytasky::db::insert_backlog_task(&mut db, "backlog task", "1", 30, None).unwrap();
    ytasky::db::insert_task(&mut db, "2026-04-19", "schedule task", "1", 30, None).unwrap();

    let tasks = ytasky::db::load_tasks(&mut db, "2026-04-19").unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].title, "schedule task");
}

#[test]
fn test_delete_task() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());

    let id = ytasky::db::insert_task(&mut db, "2026-04-19", "削除対象", "1", 30, None).unwrap();
    ytasky::db::delete_task(&mut db, id).unwrap();

    let tasks = ytasky::db::load_tasks(&mut db, "2026-04-19").unwrap();
    assert!(tasks.is_empty());
}

#[test]
fn test_update_task() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());

    let id = ytasky::db::insert_task(&mut db, "2026-04-19", "元タイトル", "1", 30, None).unwrap();
    ytasky::db::update_task(&mut db, id, "新タイトル", "2", 60, None).unwrap();

    let task = ytasky::db::load_task_by_id(&db, id).unwrap().unwrap();
    assert_eq!(task.title, "新タイトル");
    assert_eq!(task.category_id, "2");
    assert_eq!(task.duration_min, 60);
}

// ---- insert_task_with_deadline -----------------------------------------------

#[test]
fn test_insert_task_with_deadline() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());

    let id = ytasky::db::insert_task_with_deadline(
        &mut db,
        "2026-04-19",
        "期限付き",
        "1",
        30,
        None,
        Some("2026-04-30"),
    )
    .unwrap();

    let task = ytasky::db::load_task_by_id(&db, id).unwrap().unwrap();
    assert_eq!(task.deadline, Some("2026-04-30".to_string()));
}

// ---- update_actual -----------------------------------------------------------

#[test]
fn test_update_actual() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());

    let id = ytasky::db::insert_task(&mut db, "2026-04-19", "実績", "1", 30, None).unwrap();
    ytasky::db::update_actual(&mut db, id, Some(540), Some(570)).unwrap();

    let task = ytasky::db::load_task_by_id(&db, id).unwrap().unwrap();
    assert_eq!(task.actual_start, Some(540));
    assert_eq!(task.actual_end, Some(570));
}

// ---- sort_order / normalize --------------------------------------------------

#[test]
fn test_sort_order_sequential() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());

    ytasky::db::insert_task(&mut db, "2026-04-19", "T1", "1", 30, None).unwrap();
    ytasky::db::insert_task(&mut db, "2026-04-19", "T2", "1", 30, None).unwrap();
    ytasky::db::insert_task(&mut db, "2026-04-19", "T3", "1", 30, None).unwrap();

    let tasks = ytasky::db::load_tasks(&mut db, "2026-04-19").unwrap();
    let orders: Vec<i32> = tasks.iter().map(|t| t.sort_order).collect();
    assert_eq!(orders, vec![0, 1, 2]);
}

#[test]
fn test_swap_sort_order() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());

    let id1 = ytasky::db::insert_task(&mut db, "2026-04-19", "T1", "1", 30, None).unwrap();
    let id2 = ytasky::db::insert_task(&mut db, "2026-04-19", "T2", "1", 30, None).unwrap();

    ytasky::db::swap_sort_order(&mut db, id1, id2).unwrap();

    let t1 = ytasky::db::load_task_by_id(&db, id1).unwrap().unwrap();
    let t2 = ytasky::db::load_task_by_id(&db, id2).unwrap().unwrap();
    assert_eq!(t1.sort_order, 1);
    assert_eq!(t2.sort_order, 0);
}

#[test]
fn test_swap_sort_order_different_dates_noop() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());

    let id1 = ytasky::db::insert_task(&mut db, "2026-04-19", "T1", "1", 30, None).unwrap();
    let id2 = ytasky::db::insert_task(&mut db, "2026-04-20", "T2", "1", 30, None).unwrap();

    // Swapping tasks on different dates is a no-op.
    ytasky::db::swap_sort_order(&mut db, id1, id2).unwrap();

    let t1 = ytasky::db::load_task_by_id(&db, id1).unwrap().unwrap();
    let t2 = ytasky::db::load_task_by_id(&db, id2).unwrap().unwrap();
    assert_eq!(t1.sort_order, 0);
    assert_eq!(t2.sort_order, 0);
}

// ---- backlog -----------------------------------------------------------------

#[test]
fn test_load_backlog_tasks() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());

    ytasky::db::insert_backlog_task(&mut db, "B1", "1", 30, None).unwrap();
    ytasky::db::insert_backlog_task(&mut db, "B2", "1", 30, Some("2026-04-25")).unwrap();

    let tasks = ytasky::db::load_backlog_tasks(&db).unwrap();
    assert_eq!(tasks.len(), 2);
    // Tasks with a deadline come before tasks without one.
    assert_eq!(tasks[0].title, "B2");
    assert_eq!(tasks[1].title, "B1");
}

#[test]
fn test_set_backlog_flag_to_true() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());

    let id = ytasky::db::insert_task(&mut db, "2026-04-19", "スケジュール", "1", 30, None).unwrap();
    ytasky::db::set_backlog_flag(&mut db, id, true).unwrap();

    let task = ytasky::db::load_task_by_id(&db, id).unwrap().unwrap();
    assert!(task.is_backlog);

    let bl = ytasky::db::load_backlog_tasks(&db).unwrap();
    assert_eq!(bl.len(), 1);
}

#[test]
fn test_insert_backlog_task_at_head() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());

    let sched_id = ytasky::db::insert_task(&mut db, "2026-04-19", "既存", "1", 30, None).unwrap();
    let bl_id = ytasky::db::insert_backlog_task(&mut db, "挿入", "1", 30, None).unwrap();

    ytasky::db::insert_backlog_task_at(&mut db, bl_id, "2026-04-19", 0).unwrap();

    let tasks = ytasky::db::load_tasks(&mut db, "2026-04-19").unwrap();
    assert_eq!(tasks.len(), 2);
    assert_eq!(tasks[0].id, bl_id);
    assert_eq!(tasks[1].id, sched_id);
}

#[test]
fn test_append_backlog_task() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());

    let id1 = ytasky::db::insert_task(&mut db, "2026-04-19", "T1", "1", 30, None).unwrap();
    let bl_id = ytasky::db::insert_backlog_task(&mut db, "末尾挿入", "1", 30, None).unwrap();

    ytasky::db::append_backlog_task(&mut db, bl_id, "2026-04-19").unwrap();

    let tasks = ytasky::db::load_tasks(&mut db, "2026-04-19").unwrap();
    assert_eq!(tasks.len(), 2);
    assert_eq!(tasks[0].id, id1);
    assert_eq!(tasks[1].id, bl_id);
}

// ---- restore_task_to_schedule / restore_task_to_backlog ----------------------

#[test]
fn test_restore_task_to_schedule() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());

    let id = ytasky::db::insert_task(&mut db, "2026-04-19", "元タスク", "1", 30, None).unwrap();
    ytasky::db::set_backlog_flag(&mut db, id, true).unwrap();
    ytasky::db::restore_task_to_schedule(&mut db, id, "2026-04-19", 0).unwrap();

    let tasks = ytasky::db::load_tasks(&mut db, "2026-04-19").unwrap();
    assert_eq!(tasks.len(), 1);
    assert!(!tasks[0].is_backlog);
}

#[test]
fn test_restore_task_to_backlog() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());

    let sched_id =
        ytasky::db::insert_task(&mut db, "2026-04-19", "スケジュール", "1", 30, None).unwrap();
    let bl_id = ytasky::db::insert_backlog_task(&mut db, "バックログ", "1", 30, None).unwrap();

    ytasky::db::set_backlog_flag(&mut db, sched_id, true).unwrap();

    ytasky::db::restore_task_to_backlog(&mut db, bl_id, 0, None).unwrap();

    let bl = ytasky::db::load_backlog_tasks(&db).unwrap();
    assert_eq!(bl.len(), 2);
}

// ---- report ------------------------------------------------------------------

#[test]
fn test_report_by_category() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());

    ytasky::db::insert_task(&mut db, "2026-04-19", "T1", "1", 60, None).unwrap();
    ytasky::db::insert_task(&mut db, "2026-04-19", "T2", "1", 30, None).unwrap();
    ytasky::db::insert_task(&mut db, "2026-04-19", "T3", "2", 45, None).unwrap();

    let report = ytasky::db::report_by_category(&db, "2026-04-19").unwrap();
    let r1 = report.iter().find(|r| r.category_id == "1").unwrap();
    assert_eq!(r1.planned_min, 90);
    let r2 = report.iter().find(|r| r.category_id == "2").unwrap();
    assert_eq!(r2.planned_min, 45);
}

#[test]
fn test_report_by_title() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());

    ytasky::db::insert_task(&mut db, "2026-04-19", "同タイトル", "1", 60, None).unwrap();
    ytasky::db::insert_task(&mut db, "2026-04-19", "同タイトル", "1", 30, None).unwrap();
    ytasky::db::insert_task(&mut db, "2026-04-19", "別タイトル", "2", 45, None).unwrap();

    let report = ytasky::db::report_by_title(&db, "2026-04-19").unwrap();
    // Tasks with the same title are summed into one row.
    let r = report.iter().find(|r| r.title == "同タイトル").unwrap();
    assert_eq!(r.planned_min, 90);
    // Rows are sorted by planned minutes, largest first.
    assert_eq!(report[0].title, "同タイトル");
}

// ---- recurrence CRUD ---------------------------------------------------------

#[test]
fn test_insert_load_recurrence() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());

    let id = ytasky::db::insert_recurrence(
        &mut db,
        "毎日タスク",
        "1",
        30,
        None,
        "daily",
        None,
        "2026-01-01",
        None,
    )
    .unwrap();
    assert!(id > 0);

    let recs = ytasky::db::load_recurrences(&db).unwrap();
    assert_eq!(recs.len(), 1);
    assert_eq!(recs[0].title, "毎日タスク");
    assert_eq!(recs[0].pattern, "daily");
}

#[test]
fn test_update_recurrence() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());

    let id = ytasky::db::insert_recurrence(
        &mut db,
        "元タイトル",
        "1",
        30,
        None,
        "daily",
        None,
        "2026-01-01",
        None,
    )
    .unwrap();

    ytasky::db::update_recurrence(
        &mut db,
        id,
        "新タイトル",
        "2",
        60,
        None,
        "weekly",
        Some(r#"{"days":[1,3,5]}"#),
        "2026-01-01",
        None,
    )
    .unwrap();

    let recs = ytasky::db::load_recurrences(&db).unwrap();
    assert_eq!(recs[0].title, "新タイトル");
    assert_eq!(recs[0].pattern, "weekly");
}

#[test]
fn test_delete_recurrence_cascades() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());

    let rec_id = ytasky::db::insert_recurrence(
        &mut db,
        "週次",
        "1",
        30,
        None,
        "weekly",
        Some(r#"{"days":[1]}"#),
        "2026-01-01",
        None,
    )
    .unwrap();

    ytasky::db::add_recurrence_exception(&mut db, rec_id, "2026-04-21").unwrap();

    let task_id =
        ytasky::db::insert_task(&mut db, "2026-04-21", "週次インスタンス", "1", 30, None).unwrap();
    // Link the task by hand so the test does not depend on generate_recurring_tasks.
    ybasey::Database::update(
        &mut db,
        "tasks",
        task_id as u64,
        vec![("recurrence_id".into(), rec_id.to_string())],
    )
    .unwrap();

    ytasky::db::delete_recurrence(&mut db, rec_id).unwrap();

    // Exceptions are removed by the cascade.
    let recs = ytasky::db::load_recurrences(&db).unwrap();
    assert!(recs.is_empty());

    // The task stays, with recurrence_id cleared (on-delete=set-null).
    let task = ytasky::db::load_task_by_id(&db, task_id).unwrap().unwrap();
    assert!(task.recurrence_id.is_none());
}

// ---- generate_recurring_tasks ------------------------------------------------

#[test]
fn test_generate_daily_recurring_task() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());

    ytasky::db::insert_recurrence(
        &mut db,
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

    let tasks = ytasky::db::load_tasks(&mut db, "2026-04-19").unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].title, "毎日");
}

#[test]
fn test_generate_recurring_task_with_exception() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());

    let rec_id = ytasky::db::insert_recurrence(
        &mut db,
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

    ytasky::db::add_recurrence_exception(&mut db, rec_id, "2026-04-19").unwrap();

    let tasks = ytasky::db::load_tasks(&mut db, "2026-04-19").unwrap();
    assert!(tasks.is_empty(), "exception day should not generate task");
}

#[test]
fn test_generate_recurring_task_existing_skips() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());

    ytasky::db::insert_recurrence(
        &mut db,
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

    ytasky::db::load_tasks(&mut db, "2026-04-19").unwrap();
    // A second load must not generate the task again.
    let tasks = ytasky::db::load_tasks(&mut db, "2026-04-19").unwrap();
    assert_eq!(tasks.len(), 1, "should not duplicate");
}

#[test]
fn test_generate_weekly_recurring_task() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());

    // 2026-04-19 is a Sunday, weekday 7 (Monday = 1).
    ytasky::db::insert_recurrence(
        &mut db,
        "日曜タスク",
        "1",
        30,
        None,
        "weekly",
        Some(r#"{"days":[7]}"#),
        "2026-04-01",
        None,
    )
    .unwrap();

    let tasks = ytasky::db::load_tasks(&mut db, "2026-04-19").unwrap();
    assert_eq!(tasks.len(), 1);

    let tasks_mon = ytasky::db::load_tasks(&mut db, "2026-04-20").unwrap();
    assert!(tasks_mon.is_empty());
}

// ---- load_task_by_id / load_task_position ------------------------------------

#[test]
fn test_load_task_by_id_not_found() {
    let tmp = tempfile::tempdir().unwrap();
    let db = setup_db(tmp.path());
    let result = ytasky::db::load_task_by_id(&db, 9999).unwrap();
    assert!(result.is_none());
}

#[test]
fn test_load_task_position() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());

    let id = ytasky::db::insert_task(&mut db, "2026-04-19", "位置テスト", "1", 30, None).unwrap();
    let pos = ytasky::db::load_task_position(&db, id).unwrap().unwrap();
    assert_eq!(pos.0, "2026-04-19");
    assert_eq!(pos.1, 0);
    assert!(!pos.2);
}

// ---- query_history -----------------------------------------------------------

#[test]
fn test_query_history_returns_recent() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());

    ytasky::db::insert_task(&mut db, "2026-04-19", "task1", "1", 30, None).unwrap();
    ytasky::db::insert_task(&mut db, "2026-04-19", "task2", "1", 30, None).unwrap();
    ytasky::db::insert_task(&mut db, "2026-04-19", "task3", "1", 30, None).unwrap();

    let entries = ytasky::db::query_history(&db, None, 2).unwrap();
    assert_eq!(entries.len(), 2, "limit=2 should return 2 entries");
}

#[test]
fn test_query_history_table_filter() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());

    ytasky::db::insert_task(&mut db, "2026-04-19", "タスク", "1", 30, None).unwrap();
    // The seeded categories are written during schema setup, so they are in the history.

    let all = ytasky::db::query_history(&db, None, 100).unwrap();
    let tasks_only = ytasky::db::query_history(&db, Some("tasks"), 100).unwrap();

    assert!(tasks_only.len() < all.len() || !all.is_empty());
    for entry in &tasks_only {
        assert!(
            entry.contains("tasks"),
            "entry should mention tasks: {entry}"
        );
    }
}

// ---- reordering of fixed-time tasks on insert / edit / load -------------------

#[test]
fn test_insert_fixed_tasks_sorted_by_time_regardless_of_order() {
    // Fixed-time tasks are ordered by fixed_start regardless of insertion order.
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());

    ytasky::db::insert_task(&mut db, "2026-05-06", "会議", "9", 60, Some(1260)).unwrap();
    // Inserted later but earlier in the day, so it must come first.
    ytasky::db::insert_task(&mut db, "2026-05-06", "運動", "5", 60, Some(1110)).unwrap();

    let tasks = ytasky::db::load_tasks(&mut db, "2026-05-06").unwrap();
    assert_eq!(tasks.len(), 2);
    assert_eq!(tasks[0].title, "運動");
    assert_eq!(tasks[1].title, "会議");
}

#[test]
fn test_unscheduled_task_appended_to_end() {
    // Tasks without a fixed start are appended at the end.
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());

    ytasky::db::insert_task(&mut db, "2026-05-06", "固定", "1", 60, Some(600)).unwrap();
    ytasky::db::insert_task(&mut db, "2026-05-06", "未定A", "1", 60, None).unwrap();
    ytasky::db::insert_task(&mut db, "2026-05-06", "未定B", "1", 60, None).unwrap();

    let tasks = ytasky::db::load_tasks(&mut db, "2026-05-06").unwrap();
    assert_eq!(tasks[0].title, "固定");
    assert_eq!(tasks[1].title, "未定A");
    assert_eq!(tasks[2].title, "未定B");
}

#[test]
fn test_fixed_task_inserted_between_existing_by_proximity() {
    // With fixed tasks at 9:00 (540) and 18:00 (1080), add one at 12:00 (720):
    // gap to prev = 720 - (540+60) = 120, gap to next = 1080 - 720 = 360, so it goes after prev.
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());

    ytasky::db::insert_task(&mut db, "2026-05-06", "朝", "1", 60, Some(540)).unwrap();
    ytasky::db::insert_task(&mut db, "2026-05-06", "夕", "1", 60, Some(1080)).unwrap();
    ytasky::db::insert_task(&mut db, "2026-05-06", "昼", "1", 60, Some(720)).unwrap();

    let tasks = ytasky::db::load_tasks(&mut db, "2026-05-06").unwrap();
    assert_eq!(tasks[0].title, "朝");
    assert_eq!(tasks[1].title, "昼");
    assert_eq!(tasks[2].title, "夕");
}

#[test]
fn test_load_tasks_auto_normalizes_existing_misordered_fixed_tasks() {
    // Data stored out of time order is fixed when loaded through load_tasks.
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());

    // Write sort_order directly through the database API to create a wrong order.
    use ybasey::NewRecord;
    let _ = db
        .insert(
            "tasks",
            NewRecord::from(vec![
                ("date".into(), "2026-05-06".into()),
                ("title".into(), "会議".into()),
                ("category_id".into(), "9".into()),
                ("duration_min".into(), "60".into()),
                ("status".into(), "todo".into()),
                ("sort_order".into(), "0".into()),
                ("is_backlog".into(), "0".into()),
                ("fixed_start".into(), "1260".into()),
            ]),
        )
        .unwrap();
    let _ = db
        .insert(
            "tasks",
            NewRecord::from(vec![
                ("date".into(), "2026-05-06".into()),
                ("title".into(), "運動".into()),
                ("category_id".into(), "5".into()),
                ("duration_min".into(), "60".into()),
                ("status".into(), "todo".into()),
                ("sort_order".into(), "1".into()),
                ("is_backlog".into(), "0".into()),
                ("fixed_start".into(), "1110".into()),
            ]),
        )
        .unwrap();

    let tasks = ytasky::db::load_tasks(&mut db, "2026-05-06").unwrap();
    assert_eq!(tasks[0].title, "運動");
    assert_eq!(tasks[1].title, "会議");
}

#[test]
fn test_edit_fixed_start_relocates_task() {
    // Changing fixed_start on edit moves the task to its new time slot.
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());

    let a = ytasky::db::insert_task(&mut db, "2026-05-06", "A", "1", 60, Some(540)).unwrap(); // 9:00
    let b = ytasky::db::insert_task(&mut db, "2026-05-06", "B", "1", 60, Some(720)).unwrap(); // 12:00
    let _c = ytasky::db::insert_task(&mut db, "2026-05-06", "C", "1", 60, Some(1080)).unwrap(); // 18:00

    // Move B to 19:00 (1140); it must end up after C (18:00).
    ytasky::db::update_task(&mut db, b, "B", "1", 60, Some(1140)).unwrap();

    let tasks = ytasky::db::load_tasks(&mut db, "2026-05-06").unwrap();
    assert_eq!(tasks[0].id, a);
    assert_eq!(tasks[1].title, "C");
    assert_eq!(tasks[2].title, "B");
}

#[test]
fn test_edit_fixed_to_unscheduled_moves_to_end() {
    // Clearing the fixed start on edit moves the task to the end.
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());

    let _a = ytasky::db::insert_task(&mut db, "2026-05-06", "A", "1", 60, Some(540)).unwrap();
    let b = ytasky::db::insert_task(&mut db, "2026-05-06", "B", "1", 60, Some(720)).unwrap();
    let _c = ytasky::db::insert_task(&mut db, "2026-05-06", "C", "1", 60, Some(1080)).unwrap();

    ytasky::db::update_task(&mut db, b, "B", "1", 60, None).unwrap();

    let tasks = ytasky::db::load_tasks(&mut db, "2026-05-06").unwrap();
    assert_eq!(tasks[0].title, "A");
    assert_eq!(tasks[1].title, "C");
    assert_eq!(tasks[2].title, "B");
}

#[test]
fn test_edit_fixed_same_rank_keeps_sort_order() {
    // If the time rank does not change, sort_order must not change.
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());

    let a = ytasky::db::insert_task(&mut db, "2026-05-06", "A", "1", 60, Some(540)).unwrap(); // 9:00
    let b = ytasky::db::insert_task(&mut db, "2026-05-06", "B", "1", 60, Some(720)).unwrap(); // 12:00
    let c = ytasky::db::insert_task(&mut db, "2026-05-06", "C", "1", 60, Some(1080)).unwrap(); // 18:00

    let before = ytasky::db::load_task_by_id(&db, b).unwrap().unwrap();

    // Move B to 13:00 (780); A (9:00) < B < C (18:00), so the rank stays.
    ytasky::db::update_task(&mut db, b, "B", "1", 60, Some(780)).unwrap();

    let after = ytasky::db::load_task_by_id(&db, b).unwrap().unwrap();
    assert_eq!(before.sort_order, after.sort_order);

    let tasks = ytasky::db::load_tasks(&mut db, "2026-05-06").unwrap();
    assert_eq!(tasks[0].id, a);
    assert_eq!(tasks[1].id, b);
    assert_eq!(tasks[2].id, c);
}

// ---- create_recurrence_from_task ---------------------------------------------

#[test]
fn test_create_recurrence_from_task() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());

    let task_id =
        ytasky::db::insert_task(&mut db, "2026-04-19", "元タスク", "1", 30, None).unwrap();

    let rec_id =
        ytasky::db::create_recurrence_from_task(&mut db, task_id, "daily", None, None).unwrap();
    assert!(rec_id > 0);

    let task = ytasky::db::load_task_by_id(&db, task_id).unwrap().unwrap();
    assert_eq!(task.recurrence_id, Some(rec_id));
}

// ---- rules that cannot be used -----------------------------------------------

/// Adds a rule without the checks, as an older version or another tool could have saved it.
fn insert_raw_recurrence(
    db: &mut ybasey::Database,
    title: &str,
    pattern: &str,
    data: &str,
    start: &str,
) {
    let fields = [
        ("title", title),
        ("category_id", "1"),
        ("duration_min", "30"),
        ("pattern", pattern),
        ("pattern_data", data),
        ("start_date", start),
    ];
    let fields: Vec<_> = fields
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    db.insert("recurrences", ybasey::NewRecord::from(fields))
        .unwrap();
}

#[test]
fn test_unusable_recurrences_are_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());
    let day = "2027-01-05";
    let id =
        ytasky::db::insert_recurrence(&mut db, "毎日", "1", 30, None, "daily", None, day, None)
            .unwrap();

    let bad = [
        ("weekly", Some("MO,WE"), day, None),
        ("weekly", Some("none"), day, None),
        ("weekly", Some("[1,3]"), day, None),
        ("weekly", None, day, None),
        ("weekly", Some(r#"{"days":[]}"#), day, None),
        ("weekly", Some(r#"{"days":[0]}"#), day, None),
        ("weekly", Some(r#"{"days":[1,8]}"#), day, None),
        ("monthly", None, day, None),
        ("monthly", Some(r#"{"days":[32]}"#), day, None),
        ("monthly", Some(r#"{"days":[8],"setpos":1}"#), day, None),
        ("monthly", Some(r#"{"days":[2],"setpos":0}"#), day, None),
        ("monthly", Some(r#"{"days":[2],"setpos":6}"#), day, None),
        ("monthly", Some(r#"{"setpos":-1}"#), day, None),
        ("daily", Some(r#"{"interval":0}"#), day, None),
        ("yearly", None, day, None),
        ("daily", None, "2027-1-5", None),
        ("daily", None, "2027/01/05", None),
        ("daily", None, "2027-02-30", None),
        ("daily", None, day, Some("2027-3-1")),
    ];
    for (pattern, data, start, end) in bad {
        let case = format!("{pattern} {data:?} {start} {end:?}");
        assert!(
            ytasky::db::insert_recurrence(&mut db, "x", "1", 30, None, pattern, data, start, end)
                .is_err(),
            "add {case}"
        );
        assert!(
            ytasky::db::update_recurrence(
                &mut db, id, "x", "1", 30, None, pattern, data, start, end
            )
            .is_err(),
            "edit {case}"
        );
    }
    let recs = ytasky::db::load_recurrences(&db).unwrap();
    assert_eq!(recs.len(), 1);
    assert_eq!(
        (recs[0].title.as_str(), recs[0].pattern.as_str()),
        ("毎日", "daily")
    );

    let good = [
        ("daily", Some(r#"{"interval":2}"#), None),
        ("weekly", Some(r#"{"days":[1,7]}"#), Some("2027-03-01")),
        ("monthly", Some(r#"{"days":[1,31]}"#), None),
        (
            "monthly",
            Some(r#"{"days":[5],"setpos":-1,"interval":3}"#),
            None,
        ),
    ];
    for (pattern, data, end) in good {
        ytasky::db::insert_recurrence(&mut db, "x", "1", 30, None, pattern, data, day, end)
            .unwrap_or_else(|e| panic!("{pattern} {data:?}: {e:#}"));
    }
    assert!(ytasky::recurrence::rule_warnings(&db).unwrap().is_empty());
}

#[test]
fn test_unusable_recurrence_leaves_the_others_working() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());
    insert_raw_recurrence(&mut db, "壊れた規則", "weekly", "MO,WE", "2027-01-01");
    ytasky::db::insert_recurrence(
        &mut db,
        "毎日",
        "1",
        30,
        None,
        "daily",
        None,
        "2027-01-01",
        None,
    )
    .unwrap();
    ytasky::db::insert_task(&mut db, "2027-01-05", "予定", "1", 30, None).unwrap();

    let tasks = ytasky::db::load_tasks(&mut db, "2027-01-05").unwrap();
    let titles: Vec<_> = tasks.iter().map(|t| t.title.as_str()).collect();
    assert_eq!(titles, ["予定", "毎日"]);
    let warnings = ytasky::recurrence::rule_warnings(&db).unwrap();
    assert_eq!(warnings.len(), 1);
    assert!(
        warnings[0].contains("壊れた規則") && warnings[0].contains("MO,WE"),
        "{warnings:?}"
    );
}

// ---- work past midnight ------------------------------------------------------

#[test]
fn test_actual_time_past_midnight_is_counted() {
    use ytasky::history::{ToggleActualCommand, UndoManager};
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());
    let day = "2027-01-05";
    let actual = |db: &ybasey::Database| {
        let by_category = ytasky::db::report_by_category(db, day).unwrap()[0].actual_min;
        let by_title = ytasky::db::report_by_title(db, day).unwrap()[0].actual_min;
        assert_eq!(by_category, by_title);
        by_category
    };

    // 23:50 to 08:13 the next morning, as the CLI and the MCP server record it
    let id = ytasky::db::insert_task(&mut db, day, "睡眠", "1", 480, None).unwrap();
    ytasky::db::update_actual(&mut db, id, Some(23 * 60 + 50), Some(8 * 60 + 13)).unwrap();
    assert_eq!(actual(&db), 503);

    // The same in the TUI: started, then completed in the morning
    ytasky::db::update_actual(&mut db, id, Some(23 * 60 + 50), None).unwrap();
    assert_eq!(actual(&db), 0);
    let task = ytasky::db::load_task_by_id(&db, id).unwrap().unwrap();
    let mut undo = UndoManager::new();
    let done = ToggleActualCommand::new(&task, 8 * 60 + 13);
    undo.execute_command(&mut db, Box::new(done)).unwrap();
    assert_eq!(actual(&db), 503);

    // Within a day, and completed in the minute it was started
    ytasky::db::update_actual(&mut db, id, Some(600), Some(645)).unwrap();
    assert_eq!(actual(&db), 45);
    ytasky::db::update_actual(&mut db, id, Some(600), Some(600)).unwrap();
    assert_eq!(actual(&db), 0);
}

// ---- one day of a recurrence -------------------------------------------------

/// A daily rule and the id of its task on the day.
fn setup_daily(db: &mut ybasey::Database, day: &str) -> (i64, i64) {
    let rule =
        ytasky::db::insert_recurrence(db, "毎日", "1", 30, None, "daily", None, "2027-01-01", None)
            .unwrap();
    (rule, ytasky::db::load_tasks(db, day).unwrap()[0].id)
}

fn count(db: &mut ybasey::Database, day: &str) -> usize {
    ytasky::db::load_tasks(db, day).unwrap().len()
}

fn exceptions(db: &ybasey::Database) -> usize {
    db.table("recurrence_exceptions").unwrap().list().len()
}

#[test]
fn test_deleted_day_of_a_recurrence_stays_deleted() {
    use ytasky::history::{DeleteTaskCommand, UndoManager};
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());
    let day = "2027-01-05";
    let (_, id) = setup_daily(&mut db, day);

    ytasky::db::delete_task(&mut db, id).unwrap();
    assert_eq!(count(&mut db, day), 0);
    assert_eq!(count(&mut db, "2027-01-06"), 1);

    // Undo brings the day back in full, redo removes it again
    let id = ytasky::db::load_tasks(&mut db, "2027-01-06").unwrap()[0].id;
    let mut undo = UndoManager::new();
    undo.execute_command(&mut db, Box::new(DeleteTaskCommand::new(id)))
        .unwrap();
    assert_eq!(count(&mut db, "2027-01-06"), 0);
    undo.undo(&mut db).unwrap();
    assert_eq!(count(&mut db, "2027-01-06"), 1);
    assert_eq!(exceptions(&db), 1, "only the first day is excluded");
    undo.redo(&mut db).unwrap();
    assert_eq!(count(&mut db, "2027-01-06"), 0);
}

#[test]
fn test_day_of_a_recurrence_moved_to_the_backlog_is_not_doubled() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());
    let day = "2027-01-05";
    let (_, id) = setup_daily(&mut db, day);

    ytasky::db::set_backlog_flag(&mut db, id, true).unwrap();
    assert_eq!(count(&mut db, day), 0);
    assert_eq!(ytasky::db::load_backlog_tasks(&db).unwrap().len(), 1);

    // Undo
    ytasky::db::restore_task_to_schedule(&mut db, id, day, 0).unwrap();
    assert_eq!((count(&mut db, day), exceptions(&db)), (1, 0));

    // To the backlog, back into the same day, then deleted there
    ytasky::db::set_backlog_flag(&mut db, id, true).unwrap();
    ytasky::db::append_backlog_task(&mut db, id, day).unwrap();
    assert_eq!(count(&mut db, day), 1);
    ytasky::db::delete_task(&mut db, id).unwrap();
    assert_eq!((count(&mut db, day), exceptions(&db)), (0, 1));
}

/// Removing one of two tasks of the same rule from a day leaves the other to the rule.
#[test]
fn test_day_with_another_task_of_the_rule_is_not_excluded() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());
    let (_, moved) = setup_daily(&mut db, "2027-01-05");
    assert_eq!(count(&mut db, "2027-01-06"), 1);
    ytasky::db::set_backlog_flag(&mut db, moved, true).unwrap();
    ytasky::db::append_backlog_task(&mut db, moved, "2027-01-06").unwrap();
    assert_eq!((count(&mut db, "2027-01-06"), exceptions(&db)), (2, 1));

    ytasky::db::delete_task(&mut db, moved).unwrap();
    assert_eq!((count(&mut db, "2027-01-06"), exceptions(&db)), (1, 1));

    // Deleting from the backlog excludes no date
    let other = ytasky::db::load_tasks(&mut db, "2027-01-07").unwrap()[0].id;
    ytasky::db::set_backlog_flag(&mut db, other, true).unwrap();
    ytasky::db::delete_task(&mut db, other).unwrap();
    assert_eq!(exceptions(&db), 2);
}

/// A task of a rule moved straight to another day does not come back on the day it left,
/// and the other day keeps its own task of the rule, displayed before the move or not.
#[test]
fn test_day_of_a_recurrence_moved_to_another_day_is_not_doubled() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());
    // The end of a month and of a year, to a day displayed before
    let (_, moved) = setup_daily(&mut db, "2027-12-31");
    assert_eq!(count(&mut db, "2028-01-01"), 1);
    ytasky::db::append_backlog_task(&mut db, moved, "2028-01-01").unwrap();
    assert_eq!(count(&mut db, "2027-12-31"), 0);
    assert_eq!(count(&mut db, "2028-01-01"), 2);

    // To a day not displayed yet, at a position
    let moved = ytasky::db::load_tasks(&mut db, "2027-02-28").unwrap()[0].id;
    ytasky::db::insert_backlog_task_at(&mut db, moved, "2027-03-01", 0).unwrap();
    assert_eq!(count(&mut db, "2027-02-28"), 0);
    assert_eq!(count(&mut db, "2027-03-01"), 2);

    // Within the same day nothing is excluded, and the task still belongs to the rule
    let excluded = exceptions(&db);
    let same = ytasky::db::load_tasks(&mut db, "2027-04-01").unwrap()[0].id;
    ytasky::db::append_backlog_task(&mut db, same, "2027-04-01").unwrap();
    assert_eq!(
        (count(&mut db, "2027-04-01"), exceptions(&db)),
        (1, excluded)
    );
    let task = ytasky::db::load_task_by_id(&db, same).unwrap().unwrap();
    assert!(task.recurrence_id.is_some());
}

/// The tasks a moved one leaves behind close up, so that the next one goes to the end.
#[test]
fn test_moving_a_task_leaves_no_gap_in_the_order() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());
    let day = "2027-01-05";
    let ids: Vec<i64> = ["a", "b", "c"]
        .iter()
        .map(|t| ytasky::db::insert_task(&mut db, day, t, "1", 30, None).unwrap())
        .collect();
    let last = ytasky::db::insert_backlog_task(&mut db, "d", "1", 30, None).unwrap();
    ytasky::db::append_backlog_task(&mut db, ids[0], "2027-01-06").unwrap();
    ytasky::db::append_backlog_task(&mut db, last, day).unwrap();
    let titles: Vec<String> = ytasky::db::load_tasks(&mut db, day)
        .unwrap()
        .into_iter()
        .map(|t| t.title)
        .collect();
    assert_eq!(titles, ["b", "c", "d"]);
}
