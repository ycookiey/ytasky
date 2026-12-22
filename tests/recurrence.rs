//! Integration tests for recurrence expansion into concrete tasks.

use std::path::Path;

// ---- setup helper ------------------------------------------------------------

fn setup_db(data_dir: &Path) -> ybasey::Database {
    std::fs::write(data_dir.join("_meta"), "tz: Asia/Tokyo\nview_sync: async\n").unwrap();
    let mut db = ybasey::Database::open(data_dir, Some("test-db")).unwrap();
    ytasky::init::apply_schema(&mut db).unwrap();
    db
}

/// Points `YTASKY_CONFIG_DIR` at a temp dir so the horizon file stays out of the
/// user's config. The variable is process-wide, so tests that use it run one at a time.
/// Keep the returned value alive for the whole test.
fn setup_horizon_env() -> (std::sync::MutexGuard<'static, ()>, tempfile::TempDir) {
    static ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    // SAFETY: test-only, and the guard keeps other tests from reading or setting it.
    unsafe {
        std::env::set_var("YTASKY_CONFIG_DIR", tmp.path().to_str().unwrap());
    }
    (guard, tmp)
}

fn insert_recurrence(
    db: &mut ybasey::Database,
    title: &str,
    pattern: &str,
    pattern_data: Option<&str>,
    start_date: &str,
    end_date: Option<&str>,
) -> i64 {
    ytasky::db::insert_recurrence(
        db,
        title,
        "1",
        30,
        None,
        pattern,
        pattern_data,
        start_date,
        end_date,
    )
    .unwrap()
}

// ---- generate_dates_for_recurrence / build_task_records ----------------------

#[test]
fn test_generate_dates_daily_7days() {
    let rec = ytasky::model::Recurrence {
        id: 1,
        title: "daily".into(),
        category_id: "1".into(),
        duration_min: 30,
        fixed_start: None,
        pattern: "daily".into(),
        pattern_data: None,
        start_date: "2026-04-01".into(),
        end_date: None,
        external_id: None,
    };
    use chrono::NaiveDate;
    let from = NaiveDate::from_ymd_opt(2026, 4, 1).unwrap();
    let to = NaiveDate::from_ymd_opt(2026, 4, 7).unwrap();
    let dates = ytasky::recurrence::generate_dates_for_recurrence(&rec, from, to).unwrap();
    assert_eq!(dates.len(), 7);
}

#[test]
fn test_generate_dates_weekly_14days() {
    // Mondays (1) and Wednesdays (3) only.
    let rec = ytasky::model::Recurrence {
        id: 1,
        title: "weekly".into(),
        category_id: "1".into(),
        duration_min: 30,
        fixed_start: None,
        pattern: "weekly".into(),
        pattern_data: Some(r#"{"days":[1,3]}"#.into()),
        start_date: "2026-04-01".into(),
        end_date: None,
        external_id: None,
    };
    use chrono::NaiveDate;
    // 2026-04-01 is a Wednesday. 14 days hold 2 Mondays and 2 Wednesdays.
    let from = NaiveDate::from_ymd_opt(2026, 4, 1).unwrap();
    let to = NaiveDate::from_ymd_opt(2026, 4, 14).unwrap();
    let dates = ytasky::recurrence::generate_dates_for_recurrence(&rec, from, to).unwrap();
    assert_eq!(dates.len(), 4);
}

#[test]
fn test_generate_dates_monthly_60days() {
    // The 15th of every month.
    let rec = ytasky::model::Recurrence {
        id: 1,
        title: "monthly".into(),
        category_id: "1".into(),
        duration_min: 30,
        fixed_start: None,
        pattern: "monthly".into(),
        pattern_data: Some(r#"{"days":[15]}"#.into()),
        start_date: "2026-04-01".into(),
        end_date: None,
        external_id: None,
    };
    use chrono::NaiveDate;
    // 60 days from 2026-04-01 hold 4/15 and 5/15.
    let from = NaiveDate::from_ymd_opt(2026, 4, 1).unwrap();
    let to = NaiveDate::from_ymd_opt(2026, 5, 30).unwrap();
    let dates = ytasky::recurrence::generate_dates_for_recurrence(&rec, from, to).unwrap();
    assert_eq!(dates.len(), 2);
}

// ---- interval / setpos edge cases ---------------------------------------------

fn make_rec(pattern: &str, pattern_data: Option<&str>, start: &str) -> ytasky::model::Recurrence {
    ytasky::model::Recurrence {
        id: 1,
        title: "t".into(),
        category_id: "1".into(),
        duration_min: 30,
        fixed_start: None,
        pattern: pattern.into(),
        pattern_data: pattern_data.map(Into::into),
        start_date: start.into(),
        end_date: None,
        external_id: None,
    }
}

#[test]
fn test_daily_interval_2() {
    use chrono::NaiveDate;
    let rec = make_rec("daily", Some(r#"{"interval":2}"#), "2026-04-01");
    let from = NaiveDate::from_ymd_opt(2026, 4, 1).unwrap();
    let to = NaiveDate::from_ymd_opt(2026, 4, 10).unwrap();
    let dates = ytasky::recurrence::generate_dates_for_recurrence(&rec, from, to).unwrap();
    // 4/1, 4/3, 4/5, 4/7, 4/9
    assert_eq!(dates.len(), 5);
    assert_eq!(dates[0], NaiveDate::from_ymd_opt(2026, 4, 1).unwrap());
    assert_eq!(dates[4], NaiveDate::from_ymd_opt(2026, 4, 9).unwrap());
}

#[test]
fn test_weekly_interval_2_tuesday() {
    use chrono::NaiveDate;
    // 2026-04-01 is a Wednesday; the rule is Tuesdays with interval=2.
    // 4/7 falls in the week after the start week (3/30-4/5), so delta_weeks=1: no match.
    // 4/14 has delta_weeks=2 and 4/28 has delta_weeks=4: both match.
    let rec = make_rec("weekly", Some(r#"{"days":[2],"interval":2}"#), "2026-04-01");
    let from = NaiveDate::from_ymd_opt(2026, 4, 1).unwrap();
    let to = NaiveDate::from_ymd_opt(2026, 4, 30).unwrap();
    let dates = ytasky::recurrence::generate_dates_for_recurrence(&rec, from, to).unwrap();
    assert_eq!(
        dates,
        vec![
            NaiveDate::from_ymd_opt(2026, 4, 14).unwrap(),
            NaiveDate::from_ymd_opt(2026, 4, 28).unwrap(),
        ]
    );
}

#[test]
fn test_monthly_interval_2_bymonthday() {
    use chrono::NaiveDate;
    // The 15th of every other month, starting 2026-04-15.
    let rec = make_rec(
        "monthly",
        Some(r#"{"days":[15],"interval":2}"#),
        "2026-04-15",
    );
    let from = NaiveDate::from_ymd_opt(2026, 4, 1).unwrap();
    let to = NaiveDate::from_ymd_opt(2026, 12, 31).unwrap();
    let dates = ytasky::recurrence::generate_dates_for_recurrence(&rec, from, to).unwrap();
    // 4/15, 6/15, 8/15, 10/15, 12/15
    assert_eq!(dates.len(), 5);
}

#[test]
fn test_monthly_setpos_2nd_tuesday() {
    use chrono::NaiveDate;
    // Second Tuesday (days=[2], setpos=2).
    let rec = make_rec("monthly", Some(r#"{"days":[2],"setpos":2}"#), "2026-04-01");
    let from = NaiveDate::from_ymd_opt(2026, 4, 1).unwrap();
    let to = NaiveDate::from_ymd_opt(2026, 7, 31).unwrap();
    let dates = ytasky::recurrence::generate_dates_for_recurrence(&rec, from, to).unwrap();
    // 4/14, 5/12, 6/9, 7/14
    assert_eq!(
        dates,
        vec![
            NaiveDate::from_ymd_opt(2026, 4, 14).unwrap(),
            NaiveDate::from_ymd_opt(2026, 5, 12).unwrap(),
            NaiveDate::from_ymd_opt(2026, 6, 9).unwrap(),
            NaiveDate::from_ymd_opt(2026, 7, 14).unwrap(),
        ]
    );
}

#[test]
fn test_monthly_setpos_last_friday() {
    use chrono::NaiveDate;
    // Last Friday (days=[5], setpos=-1).
    let rec = make_rec("monthly", Some(r#"{"days":[5],"setpos":-1}"#), "2026-04-01");
    let from = NaiveDate::from_ymd_opt(2026, 4, 1).unwrap();
    let to = NaiveDate::from_ymd_opt(2026, 7, 31).unwrap();
    let dates = ytasky::recurrence::generate_dates_for_recurrence(&rec, from, to).unwrap();
    // 4/24, 5/29, 6/26, 7/31
    assert_eq!(
        dates,
        vec![
            NaiveDate::from_ymd_opt(2026, 4, 24).unwrap(),
            NaiveDate::from_ymd_opt(2026, 5, 29).unwrap(),
            NaiveDate::from_ymd_opt(2026, 6, 26).unwrap(),
            NaiveDate::from_ymd_opt(2026, 7, 31).unwrap(),
        ]
    );
}

#[test]
fn test_monthly_setpos_last_day_boundary() {
    use chrono::NaiveDate;
    // The last Wednesday must be right across months of different lengths: Jan 2026 (31 days), Feb 2026 (28 days).
    let rec = make_rec("monthly", Some(r#"{"days":[3],"setpos":-1}"#), "2026-01-01");
    let from = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
    let to = NaiveDate::from_ymd_opt(2026, 3, 31).unwrap();
    let dates = ytasky::recurrence::generate_dates_for_recurrence(&rec, from, to).unwrap();
    // 1/28, 2/25, 3/25
    assert_eq!(
        dates,
        vec![
            NaiveDate::from_ymd_opt(2026, 1, 28).unwrap(),
            NaiveDate::from_ymd_opt(2026, 2, 25).unwrap(),
            NaiveDate::from_ymd_opt(2026, 3, 25).unwrap(),
        ]
    );
}

#[test]
fn test_target_before_start_date_returns_false() {
    use chrono::NaiveDate;
    let rec = make_rec("daily", None, "2026-04-10");
    let from = NaiveDate::from_ymd_opt(2026, 4, 1).unwrap();
    let to = NaiveDate::from_ymd_opt(2026, 4, 9).unwrap();
    let dates = ytasky::recurrence::generate_dates_for_recurrence(&rec, from, to).unwrap();
    assert!(
        dates.is_empty(),
        "expected no dates before start_date, got {dates:?}"
    );
}

// ---- expand_recurrences_to_horizon ---------------------------------------------

#[test]
fn test_expand_to_horizon_daily() {
    let _cfg = setup_horizon_env();
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());

    let today = chrono::Local::now().date_naive();
    let start_str = today.format("%Y-%m-%d").to_string();
    insert_recurrence(&mut db, "daily task", "daily", None, &start_str, None);

    let result = ytasky::recurrence::expand_recurrences_to_horizon(&mut db).unwrap();
    // The horizon is about 2 years ahead (~730 days), today included.
    assert!(
        result.total_inserted >= 700,
        "inserted: {}",
        result.total_inserted
    );
    assert!(result.total_inserted <= 740);
}

#[test]
fn test_expand_to_horizon_weekly() {
    let _cfg = setup_horizon_env();
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());

    let today = chrono::Local::now().date_naive();
    let start_str = today.format("%Y-%m-%d").to_string();
    // Mondays (1) and Wednesdays (3).
    insert_recurrence(
        &mut db,
        "weekly task",
        "weekly",
        Some(r#"{"days":[1,3]}"#),
        &start_str,
        None,
    );

    let result = ytasky::recurrence::expand_recurrences_to_horizon(&mut db).unwrap();
    // About 104 weeks with 2 days each: ~208 tasks.
    assert!(
        result.total_inserted >= 200,
        "inserted: {}",
        result.total_inserted
    );
    assert!(result.total_inserted <= 216);
}

#[test]
fn test_expand_to_horizon_incremental() {
    let _cfg = setup_horizon_env();
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());

    let today = chrono::Local::now().date_naive();
    let start_str = today.format("%Y-%m-%d").to_string();
    insert_recurrence(&mut db, "daily task", "daily", None, &start_str, None);

    let result1 = ytasky::recurrence::expand_recurrences_to_horizon(&mut db).unwrap();
    assert!(result1.total_inserted > 0);

    // The horizon has moved forward, so the second run inserts nothing.
    let result2 = ytasky::recurrence::expand_recurrences_to_horizon(&mut db).unwrap();
    assert_eq!(result2.total_inserted, 0);
}

#[test]
fn test_expand_to_horizon_with_end_date() {
    let _cfg = setup_horizon_env();
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());

    let today = chrono::Local::now().date_naive();
    let start_str = today.format("%Y-%m-%d").to_string();
    // end_date is 3 months from today.
    let end = today + chrono::Months::new(3);
    let end_str = end.format("%Y-%m-%d").to_string();
    insert_recurrence(
        &mut db,
        "daily task",
        "daily",
        None,
        &start_str,
        Some(&end_str),
    );

    let result = ytasky::recurrence::expand_recurrences_to_horizon(&mut db).unwrap();
    // About 90 days (±1).
    assert!(
        result.total_inserted >= 88,
        "inserted: {}",
        result.total_inserted
    );
    assert!(result.total_inserted <= 93);
}

#[test]
fn test_expand_to_horizon_with_exceptions() {
    let _cfg = setup_horizon_env();
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());

    let today = chrono::Local::now().date_naive();
    let start_str = today.format("%Y-%m-%d").to_string();
    let rec_id = insert_recurrence(&mut db, "daily task", "daily", None, &start_str, None);

    // Make today and tomorrow exceptions.
    let tomorrow = today + chrono::Duration::days(1);
    ytasky::db::add_recurrence_exception(&mut db, rec_id, &today.format("%Y-%m-%d").to_string())
        .unwrap();
    ytasky::db::add_recurrence_exception(&mut db, rec_id, &tomorrow.format("%Y-%m-%d").to_string())
        .unwrap();

    let result = ytasky::recurrence::expand_recurrences_to_horizon(&mut db).unwrap();
    // 2 years minus 2 days: ~728 tasks.
    assert!(
        result.total_inserted >= 698,
        "inserted: {}",
        result.total_inserted
    );
    assert!(result.total_inserted <= 738);
}

// ---- changing a rule -----------------------------------------------------------

use chrono::NaiveDate;
use ytasky::recurrence::FutureTasks;

fn date(s: &str) -> NaiveDate {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
}

/// Changes the rule as of `today`, with nothing expanded past `horizon`.
fn change_rule(
    db: &mut ybasey::Database,
    id: i64,
    today: &str,
    horizon: &str,
    fields: &[(&str, &str)],
) -> FutureTasks {
    let rule = |db: &ybasey::Database| ytasky::db::load_recurrence_by_id(db, id).unwrap().unwrap();
    let old = rule(db);
    let fields = fields
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    db.update("recurrences", id as u64, fields).unwrap();
    let new = rule(db);
    ytasky::recurrence::update_future_tasks(db, &old, &new, date(today), date(horizon)).unwrap()
}

/// The start times (minutes) of the day's tasks as saved, without generating any.
fn saved(db: &ybasey::Database, day: &str) -> Vec<Option<i32>> {
    let mut tasks: Vec<(i64, Option<i32>)> = db
        .table("tasks")
        .unwrap()
        .list()
        .iter()
        .filter(|r| r.get("date") == Some(&ybasey::schema::Value::Str(day.into())))
        .map(|r| {
            ytasky::db::load_task_by_id(db, r.id as i64)
                .unwrap()
                .unwrap()
        })
        .map(|t| (t.id, t.fixed_start))
        .collect();
    tasks.sort();
    tasks.into_iter().map(|(_, start)| start).collect()
}

/// A daily rule at 13:00 with tasks generated on each of the days.
fn daily_rule(db: &mut ybasey::Database, days: &[&str]) -> i64 {
    let id = ytasky::db::insert_recurrence(
        db,
        "毎日",
        "4",
        90,
        Some(780),
        "daily",
        None,
        "2026-12-01",
        None,
    )
    .unwrap();
    for day in days {
        ytasky::db::load_tasks(db, day).unwrap();
    }
    id
}

/// The last day of a year: today stays, tomorrow is in the next year. The past, started and
/// completed tasks, and those changed one by one stay as well.
#[test]
fn test_changed_time_applies_from_tomorrow_to_unchanged_tasks() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());
    let changed = ["2027-01-03", "2027-01-04", "2027-01-05", "2027-01-06"];
    let mut days = vec!["2026-12-30", "2026-12-31", "2027-01-01", "2027-01-02"];
    days.extend(changed);
    days.extend([
        "2027-01-07",
        "2027-01-08",
        "2027-01-09",
        "2027-02-28",
        "2027-03-01",
    ]);
    let rule = daily_rule(&mut db, &days);
    let mut id = |day: &str| ytasky::db::load_tasks(&mut db, day).unwrap()[0].id;
    let ids: Vec<i64> = changed.iter().map(|day| id(day)).collect();
    let (started, done, excluded) = (id("2027-01-07"), id("2027-01-08"), id("2027-01-09"));
    let first = id("2027-01-01");
    ytasky::db::update_task(&mut db, ids[0], "毎日", "4", 90, Some(600)).unwrap();
    ytasky::db::update_task(&mut db, ids[1], "別の題", "4", 90, Some(780)).unwrap();
    ytasky::db::update_task(&mut db, ids[2], "毎日", "3", 90, Some(780)).unwrap();
    ytasky::db::update_task(&mut db, ids[3], "毎日", "4", 60, Some(780)).unwrap();
    ytasky::db::update_actual(&mut db, started, Some(780), None).unwrap();
    ytasky::db::update_actual(&mut db, done, Some(780), Some(870)).unwrap();
    ytasky::db::delete_task(&mut db, excluded).unwrap();

    let result = change_rule(
        &mut db,
        rule,
        "2026-12-31",
        "2026-12-31",
        &[("fixed_start", "900")],
    );
    let kept = [
        "2027-01-03",
        "2027-01-04",
        "2027-01-05",
        "2027-01-06",
        "2027-01-07",
        "2027-01-08",
    ];
    assert_eq!(result.kept_dates, kept);
    assert_eq!((result.updated, result.added, result.removed), (4, 0, 0));
    let mut start = |day: &str| {
        let tasks = ytasky::db::load_tasks(&mut db, day).unwrap();
        tasks
            .iter()
            .map(|t| t.fixed_start.unwrap())
            .collect::<Vec<_>>()
    };
    for day in [
        "2026-12-30",
        "2026-12-31",
        "2027-01-04",
        "2027-01-05",
        "2027-01-06",
    ] {
        assert_eq!(start(day), [780], "{day}");
    }
    assert_eq!(start("2027-01-03"), [600]);
    for day in [
        "2027-01-01",
        "2027-01-02",
        "2027-02-28",
        "2027-03-01",
        "2027-03-02",
    ] {
        assert_eq!(start(day), [900], "{day}");
    }
    assert!(
        start("2027-01-09").is_empty(),
        "the deleted day stays empty"
    );
    // Changed in place, so what the task has besides stays
    let task = ytasky::db::load_task_by_id(&db, first).unwrap().unwrap();
    assert_eq!(
        (task.date.as_str(), task.fixed_start),
        ("2027-01-01", Some(900))
    );
}

#[test]
fn test_every_field_of_a_rule_reaches_its_tasks() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());
    let rule = daily_rule(&mut db, &["2027-01-05"]);
    let id = ytasky::db::load_tasks(&mut db, "2027-01-05").unwrap()[0].id;
    let task = ytasky::db::load_task_by_id(&db, id).unwrap().unwrap();
    ytasky::db::update_task_with_deadline(
        &mut db,
        id,
        &task.title,
        &task.category_id,
        90,
        Some(780),
        Some("2027-01-06"),
    )
    .unwrap();
    let fields = [
        ("title", "\"新しい\u{3000}題\""),
        ("category_id", "3"),
        ("duration_min", "45"),
        ("fixed_start", "_"),
    ];
    let result = change_rule(&mut db, rule, "2026-12-31", "2026-12-31", &fields);
    assert_eq!(
        result,
        FutureTasks {
            updated: 1,
            ..Default::default()
        }
    );
    let task = ytasky::db::load_task_by_id(&db, id).unwrap().unwrap();
    assert_eq!(
        (
            task.title.as_str(),
            task.category_id.as_str(),
            task.duration_min,
            task.fixed_start
        ),
        ("新しい\u{3000}題", "3", 45, None)
    );
    assert_eq!(task.deadline.as_deref(), Some("2027-01-06"));

    // A second change finds the tasks as the first one left them
    let result = change_rule(
        &mut db,
        rule,
        "2026-12-31",
        "2026-12-31",
        &[("fixed_start", "600")],
    );
    assert_eq!(result.updated, 1);
    assert_eq!(saved(&db, "2027-01-05"), [Some(600)]);
}

/// Days the rule leaves lose their task unless it was changed; days it gains get one, unless
/// they were deleted before.
#[test]
fn test_changed_days_of_a_rule() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());
    // Monday 2027-01-25 to Monday 2027-02-08
    let days: Vec<String> = (0..15)
        .map(|i| (date("2027-01-25") + chrono::Duration::days(i)).to_string())
        .collect();
    let days: Vec<&str> = days.iter().map(String::as_str).collect();
    let rule = daily_rule(&mut db, &days);
    let mut id = |day: &str| ytasky::db::load_tasks(&mut db, day).unwrap()[0].id;
    let (edited, deleted) = (id("2027-01-30"), id("2027-02-01"));
    ytasky::db::update_task(&mut db, edited, "毎日", "4", 90, Some(600)).unwrap();
    ytasky::db::delete_task(&mut db, deleted).unwrap();
    // A neighbour keeps its place when the task before it goes
    ytasky::db::insert_task(&mut db, "2027-01-29", "ほか", "1", 30, None).unwrap();

    // Mondays only, as of Wednesday the 27th
    let monday = [("pattern", "weekly"), ("pattern_data", r#"{"days":[1]}"#)];
    let result = change_rule(&mut db, rule, "2027-01-27", "2027-02-15", &monday);
    assert_eq!(result.kept_dates, ["2027-01-30"]);
    assert_eq!((result.updated, result.removed, result.added), (0, 9, 1));
    let left: Vec<&str> = days
        .iter()
        .copied()
        .filter(|d| !saved(&db, d).is_empty())
        .collect();
    let past = ["2027-01-25", "2027-01-26", "2027-01-27"];
    assert_eq!(left[..3], past);
    assert_eq!(left[3..], ["2027-01-29", "2027-01-30", "2027-02-08"]);
    assert_eq!(
        saved(&db, "2027-02-15"),
        [Some(780)],
        "added up to the horizon"
    );
    let neighbour = &ytasky::db::load_tasks(&mut db, "2027-01-29").unwrap()[0];
    assert_eq!(
        (neighbour.title.as_str(), neighbour.sort_order),
        ("ほか", 0)
    );
    assert!(
        ytasky::db::load_tasks(&mut db, "2027-02-01")
            .unwrap()
            .is_empty()
    );

    // Every day again: the deleted day stays empty, the changed one has one task
    let every_day = [("pattern", "daily"), ("pattern_data", "_")];
    let result = change_rule(&mut db, rule, "2027-01-27", "2027-02-15", &every_day);
    assert_eq!(
        (result.removed, result.added, result.kept_dates.len()),
        (0, 15, 1)
    );
    for (day, tasks) in [("2027-01-30", 1), ("2027-02-01", 0), ("2027-02-02", 1)] {
        assert_eq!(
            ytasky::db::load_tasks(&mut db, day).unwrap().len(),
            tasks,
            "{day}"
        );
    }
}

#[test]
fn test_changed_period_of_a_rule() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());
    let days = [
        "2027-01-30",
        "2027-01-31",
        "2027-02-01",
        "2027-02-28",
        "2027-03-01",
    ];
    let rule = daily_rule(&mut db, &days);
    // The end date itself still belongs to the rule
    let end = [("end_date", "2027-02-28")];
    let result = change_rule(&mut db, rule, "2027-01-30", "2027-01-30", &end);
    assert_eq!(
        result,
        FutureTasks {
            removed: 1,
            ..Default::default()
        }
    );
    // Ended today: nothing is left after today
    let end = [("end_date", "2027-01-30")];
    let result = change_rule(&mut db, rule, "2027-01-30", "2028-01-30", &end);
    assert_eq!(
        result,
        FutureTasks {
            removed: 3,
            ..Default::default()
        }
    );
    assert_eq!(saved(&db, "2027-01-30").len(), 1);
    // Starting later
    let later = [("end_date", "_"), ("start_date", "2027-02-02")];
    let result = change_rule(&mut db, rule, "2027-01-30", "2027-02-03", &later);
    assert_eq!(
        result,
        FutureTasks {
            added: 2,
            ..Default::default()
        }
    );
    assert!(
        ytasky::db::load_tasks(&mut db, "2027-02-01")
            .unwrap()
            .is_empty()
    );
}

/// The same rule in other words touches nothing, not even tasks outside the rule.
#[test]
fn test_unchanged_rule_touches_no_task() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());
    let rule = daily_rule(&mut db, &["2027-01-05", "2027-01-06"]);
    db.update(
        "recurrences",
        rule as u64,
        vec![("end_date".into(), "2027-01-05".into())],
    )
    .unwrap();
    let log = || std::fs::read_to_string(tmp.path().join("log.1.yb")).unwrap();
    let tasks = |log: String| log.lines().filter(|l| l.contains(" tasks ")).count();
    let before = tasks(log());
    let same = [("title", "毎日"), ("pattern_data", r#"{"interval":1}"#)];
    let result = change_rule(&mut db, rule, "2026-12-31", "2028-12-31", &same);
    assert_eq!(result, FutureTasks::default());
    assert_eq!(tasks(log()), before);
}

/// A task moved to another day is on its own: it keeps its time, and the rule's own task on
/// that day changes.
#[test]
fn test_moved_task_does_not_follow_the_rule() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());
    let rule = daily_rule(&mut db, &["2027-01-05", "2027-01-06"]);
    let moved = ytasky::db::load_tasks(&mut db, "2027-01-05").unwrap()[0].id;
    ytasky::db::append_backlog_task(&mut db, moved, "2027-01-06").unwrap();
    let result = change_rule(
        &mut db,
        rule,
        "2026-12-31",
        "2027-01-06",
        &[("fixed_start", "900")],
    );
    assert_eq!(result.updated, 1);
    assert_eq!(saved(&db, "2027-01-06"), [Some(780), Some(900)]);
    assert!(saved(&db, "2027-01-05").is_empty());
}

/// The last day of February: today stays, March goes, up to and past the end of the rule.
#[test]
fn test_deleted_rule_removes_unchanged_tasks_from_tomorrow() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());
    let days = [
        "2027-02-27",
        "2027-02-28",
        "2027-03-01",
        "2027-03-02",
        "2028-01-01",
    ];
    let id = daily_rule(&mut db, &days);
    let other = daily_rule(&mut db, &days);
    // A task left over after the rule was shortened by an older version
    let end = vec![("end_date".into(), "2027-12-31".into())];
    db.update("recurrences", id as u64, end).unwrap();
    let edited = ytasky::db::load_tasks(&mut db, "2027-03-02").unwrap()[0].clone();
    assert_eq!(edited.recurrence_id, Some(id));
    ytasky::db::update_task(&mut db, edited.id, "毎日", "4", 90, None).unwrap();

    let rule = ytasky::db::load_recurrence_by_id(&db, id).unwrap().unwrap();
    let result =
        ytasky::recurrence::remove_future_tasks(&mut db, &rule, date("2027-02-28")).unwrap();
    assert_eq!(
        (result.removed, result.kept_dates),
        (2, vec!["2027-03-02".to_string()])
    );
    for (day, tasks) in days.iter().zip([2, 2, 1, 2, 1]) {
        assert_eq!(saved(&db, day).len(), tasks, "{day}");
    }
    let links = |db: &ybasey::Database| {
        let tasks = db.table("tasks").unwrap();
        tasks.find_by_field("recurrence_id", &id.to_string()).len()
    };
    assert_eq!(links(&db), 0);
    let left = ytasky::db::load_tasks(&mut db, "2028-01-01").unwrap();
    assert_eq!(
        (left[0].recurrence_id, left[0].sort_order),
        (Some(other), 0)
    );
}

/// Undo does not add an imported rule next to the one a later import has added.
#[test]
fn test_undo_of_a_deleted_rule_that_was_imported_again() {
    use ytasky::history::{DeleteRecurrenceCommand, UndoManager};
    let _cfg = setup_horizon_env();
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());
    let link = || vec![("external_id".to_string(), "gcal:primary:x".to_string())];
    let rule = daily_rule(&mut db, &[]);
    db.update("recurrences", rule as u64, link()).unwrap();
    let mut undo = UndoManager::new();
    undo.record(Box::new(
        DeleteRecurrenceCommand::run(&mut db, rule).unwrap().0,
    ));
    let again = daily_rule(&mut db, &[]);
    db.update("recurrences", again as u64, link()).unwrap();
    assert!(undo.undo(&mut db).is_err());
    let rules = ytasky::db::load_recurrences(&db).unwrap();
    assert_eq!(rules.iter().map(|r| r.id).collect::<Vec<_>>(), [again]);
}

/// A task that stayed and was given a new rule in the meantime keeps it when the deletion of
/// the old rule is undone.
#[test]
fn test_undo_of_a_deleted_rule_leaves_a_new_link_alone() {
    use ytasky::history::{DeleteRecurrenceCommand, UndoManager};
    let _cfg = setup_horizon_env();
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());
    let today = chrono::Local::now().date_naive();
    let days = [today - chrono::Duration::days(1), today].map(|d| d.to_string());
    let old = daily_rule(&mut db, &[&days[0], &days[1]]);
    let ids: Vec<i64> = days
        .iter()
        .map(|d| ytasky::db::load_tasks(&mut db, d).unwrap()[0].id)
        .collect();
    let mut undo = UndoManager::new();
    undo.record(Box::new(
        DeleteRecurrenceCommand::run(&mut db, old).unwrap().0,
    ));
    let new =
        ytasky::db::create_recurrence_from_task(&mut db, ids[1], "daily", None, None).unwrap();
    undo.undo(&mut db).unwrap();
    let links: Vec<Option<i64>> = ids
        .iter()
        .map(|&id| {
            ytasky::db::load_task_by_id(&db, id)
                .unwrap()
                .unwrap()
                .recurrence_id
        })
        .collect();
    assert_eq!(links, [Some(old), Some(new)]);
}

/// `update_recurrence` starts from the clock's today and fills the days up to the horizon.
#[test]
fn test_update_recurrence_updates_the_expanded_tasks() {
    let _cfg = setup_horizon_env();
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());
    let today = chrono::Local::now().date_naive();
    let yesterday = (today - chrono::Duration::days(1)).to_string();
    let rule = insert_recurrence(&mut db, "daily task", "daily", None, &yesterday, None);
    ytasky::recurrence::expand_recurrences_to_horizon(&mut db).unwrap();
    let all = db.table("tasks").unwrap().list().len();

    let mut change = |start: Option<i32>, pattern: &str, data: Option<&str>| {
        ytasky::db::update_recurrence(
            &mut db,
            rule,
            "daily task",
            "1",
            30,
            start,
            pattern,
            data,
            &yesterday,
            None,
        )
        .unwrap()
    };
    let result = change(Some(540), "daily", None);
    assert_eq!(
        result,
        FutureTasks {
            updated: all - 1,
            ..Default::default()
        }
    );
    let weekly = change(Some(540), "weekly", Some(r#"{"days":[1]}"#));
    let mondays = all - 1 - weekly.removed;
    assert!((103..=105).contains(&mondays), "{weekly:?}");
    let daily = change(Some(540), "daily", None);
    assert_eq!(
        daily,
        FutureTasks {
            added: weekly.removed,
            ..Default::default()
        }
    );
    assert_eq!(saved(&db, &today.to_string()), [None], "today stays");
}

// ---- UndoManager max_size ------------------------------------------------------

#[test]
fn test_undo_manager_max_size() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = setup_db(tmp.path());
    let mut manager = ytasky::history::UndoManager::with_max_size(100);

    // After 101 executes the stack holds 100 entries; the oldest is dropped.
    for i in 0..101 {
        let date = format!("2026-04-{:02}", (i % 28) + 1);
        let cmd = Box::new(ytasky::history::AddTaskCommand::new(
            date,
            format!("task {i}"),
            "1".into(),
            30,
            None,
        ));
        manager.execute_command(&mut db, cmd).unwrap();
    }
    assert_eq!(manager.undo_len(), 100);
}

/// A saved rule that cannot be read does not stop the others from being expanded.
#[test]
fn test_expand_skips_unusable_rules() {
    let tmp = tempfile::tempdir().unwrap();
    let _config = setup_horizon_env();
    let mut db = setup_db(tmp.path());
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    for data in ["[1,3]", "MO,WE"] {
        let fields = [
            ("title", "壊れた規則"),
            ("category_id", "1"),
            ("duration_min", "30"),
            ("pattern", "daily"),
            ("pattern_data", data),
            ("start_date", today.as_str()),
        ];
        let fields: Vec<_> = fields
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        db.insert("recurrences", ybasey::NewRecord::from(fields))
            .unwrap();
    }
    insert_recurrence(&mut db, "daily task", "daily", None, &today, None);

    let result = ytasky::recurrence::expand_recurrences_to_horizon(&mut db).unwrap();
    assert!(
        (730..=732).contains(&result.total_inserted),
        "{}",
        result.total_inserted
    );
    assert_eq!(ytasky::recurrence::rule_warnings(&db).unwrap().len(), 2);
}
