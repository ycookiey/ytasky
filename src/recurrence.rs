//! Recurrence expansion: rules are materialized as task rows up to a persisted horizon date, and later runs expand only the range past it.

use anyhow::{Context, Result, bail};
use chrono::NaiveDate;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use ybasey::{Database, NewRecord, Op};

use crate::model::{Recurrence, Task};

// ---- horizon config -----------------------------------------------------------

pub struct HorizonConfig {
    pub horizon_date: NaiveDate,
    pub years_ahead: u32,
}

impl Default for HorizonConfig {
    fn default() -> Self {
        Self {
            // No file yet: treat it as nothing expanded
            horizon_date: chrono::NaiveDate::from_ymd_opt(1970, 1, 1).unwrap(),
            years_ahead: 2,
        }
    }
}

pub fn config_dir() -> Result<PathBuf> {
    if let Ok(dir) = std::env::var("YTASKY_CONFIG_DIR") {
        return Ok(PathBuf::from(dir));
    }
    let base = dirs::config_dir().context("OS config dir not found")?;
    Ok(base.join("ytasky"))
}

fn horizon_path() -> Result<PathBuf> {
    Ok(config_dir()?.join("recurrence_horizon"))
}

pub fn read_horizon() -> Result<HorizonConfig> {
    let path = horizon_path()?;
    if !path.exists() {
        return Ok(HorizonConfig::default());
    }
    let content = std::fs::read_to_string(&path)?;
    let mut horizon_date: Option<NaiveDate> = None;
    let mut years_ahead: u32 = 2;
    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            match k.trim() {
                "horizon_date" => {
                    horizon_date = NaiveDate::parse_from_str(v.trim(), "%Y-%m-%d").ok();
                }
                "years_ahead" => {
                    years_ahead = v.trim().parse().unwrap_or(2);
                }
                _ => {}
            }
        }
    }
    Ok(HorizonConfig {
        horizon_date: horizon_date.unwrap_or_else(|| HorizonConfig::default().horizon_date),
        years_ahead,
    })
}

pub fn write_horizon(config: &HorizonConfig) -> Result<()> {
    let path = horizon_path()?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let content = format!(
        "# ytasky recurrence horizon\nhorizon_date: {}\nyears_ahead: {}\n",
        config.horizon_date.format("%Y-%m-%d"),
        config.years_ahead,
    );
    std::fs::write(&path, content)?;
    Ok(())
}

// ---- pattern matching -------------------------------------------------------

pub fn matches_recurrence_pattern(rec: &Recurrence, target_date: NaiveDate) -> Result<bool> {
    use chrono::Datelike;

    let start_date = NaiveDate::parse_from_str(&rec.start_date, "%Y-%m-%d")
        .with_context(|| format!("start_date の形式が不正です: {}", rec.start_date))?;
    if target_date < start_date {
        return Ok(false);
    }

    let pd = parse_pattern_data(rec.pattern_data.as_deref())?;
    let interval = pd.interval.unwrap_or(1).max(1) as i64;
    let days = pd.days.unwrap_or_default();

    match rec.pattern.as_str() {
        "daily" => {
            let delta_days = (target_date - start_date).num_days();
            Ok(delta_days >= 0 && delta_days % interval == 0)
        }
        "weekly" => {
            let delta_days = (target_date - start_date).num_days();
            if delta_days < 0 {
                return Ok(false);
            }
            // Count weeks from the Monday of the start date's week to apply interval
            let start_monday = start_date
                - chrono::Duration::days(start_date.weekday().num_days_from_monday() as i64);
            let target_monday = target_date
                - chrono::Duration::days(target_date.weekday().num_days_from_monday() as i64);
            let delta_weeks = (target_monday - start_monday).num_days() / 7;
            if delta_weeks % interval != 0 {
                return Ok(false);
            }
            let weekday = target_date.weekday().number_from_monday() as u8;
            Ok(days.contains(&weekday))
        }
        "monthly" => {
            let delta_months = (target_date.year() as i32 - start_date.year() as i32) * 12
                + (target_date.month() as i32 - start_date.month() as i32);
            if delta_months < 0 || (delta_months as i64) % interval != 0 {
                return Ok(false);
            }
            match pd.setpos {
                None => {
                    // BYMONTHDAY: days are day-of-month numbers
                    let day = target_date.day() as u8;
                    Ok(days.contains(&day))
                }
                Some(n) => {
                    // BYDAY=NTU etc.: days are weekday numbers 1..=7; setpos picks the occurrence
                    let target_weekday = target_date.weekday().number_from_monday() as u8;
                    if !days.contains(&target_weekday) {
                        return Ok(false);
                    }
                    let nth = if n > 0 {
                        ((target_date.day() - 1) / 7 + 1) as i8
                    } else {
                        let last_day = last_day_of_month(target_date);
                        ((last_day - target_date.day()) / 7 + 1) as i8
                    };
                    Ok(if n > 0 { nth == n } else { nth == -n })
                }
            }
        }
        _ => Ok(false),
    }
}

/// Checks a rule before it is saved: a rule that cannot be read, or that never falls on any
/// date, is an error that says what to change.
pub fn check_rule(
    pattern: &str,
    pattern_data: Option<&str>,
    start_date: &str,
    end_date: Option<&str>,
) -> Result<()> {
    let pd = parse_pattern_data(pattern_data)?;
    if pd.interval == Some(0) {
        bail!("interval は 1 以上で指定してください");
    }
    let days = pd.days.unwrap_or_default();
    let days_within = |max: u8| !days.is_empty() && days.iter().all(|d| (1..=max).contains(d));
    match (pattern, pd.setpos) {
        ("daily", _) => {}
        ("weekly", _) if days_within(7) => {}
        ("weekly", _) => bail!(
            "weekly は pattern_data の days に曜日を 1(月)〜7(日)で指定してください。例: {{\"days\":[1,3,5]}}"
        ),
        ("monthly", None) if days_within(31) => {}
        ("monthly", None) => bail!(
            "monthly は pattern_data の days に日付を 1〜31 で指定してください。例: {{\"days\":[15]}}"
        ),
        ("monthly", Some(n)) if days_within(7) && (1..=5).contains(&n.unsigned_abs()) => {}
        ("monthly", Some(_)) => bail!(
            "setpos を使う monthly は、days に曜日を 1(月)〜7(日)、setpos に 1〜5 または -1〜-5 で指定してください。例: {{\"days\":[2],\"setpos\":-1}}"
        ),
        _ => bail!("pattern は daily・weekly・monthly のどれかを指定してください: {pattern}"),
    }
    // Dates are compared as text, so 2027-1-5 would sort after 2027-01-05
    for (name, date) in [("start_date", Some(start_date)), ("end_date", end_date)] {
        if let Some(date) = date
            && !NaiveDate::parse_from_str(date, "%Y-%m-%d").is_ok_and(|d| d.to_string() == date)
        {
            bail!("{name} は YYYY-MM-DD で指定してください: {date}");
        }
    }
    Ok(())
}

/// One message for each saved rule that [`check_rule`] refuses. Such a rule can generate too
/// few tasks or none; the other rules are not affected.
pub fn rule_warnings(db: &Database) -> Result<Vec<String>> {
    Ok(crate::db::load_recurrences(db)?
        .iter()
        .filter_map(|r| {
            check_rule(
                &r.pattern,
                r.pattern_data.as_deref(),
                &r.start_date,
                r.end_date.as_deref(),
            )
            .err()
            .map(|e| format!("繰り返し {} ({}) の設定が不正です: {e}", r.id, r.title))
        })
        .collect())
}

fn parse_pattern_data(pattern_data: Option<&str>) -> Result<crate::model::PatternData> {
    let Some(raw) = pattern_data else {
        return Ok(crate::model::PatternData::default());
    };
    serde_json::from_str::<crate::model::PatternData>(raw).with_context(|| {
        format!("pattern_data の JSON が不正です: {raw} (例: {{\"days\":[1,3,5],\"interval\":2}})")
    })
}

/// Last day (1-31) of the given month
fn last_day_of_month(d: NaiveDate) -> u32 {
    use chrono::Datelike;
    let (y, m) = if d.month() == 12 {
        (d.year() + 1, 1)
    } else {
        (d.year(), d.month() + 1)
    };
    NaiveDate::from_ymd_opt(y, m, 1)
        .and_then(|nm| nm.pred_opt())
        .map(|last| last.day())
        .unwrap_or(28)
}

// ---- expansion --------------------------------------------------------------

/// Returns the dates in from..=to that match the recurrence pattern
pub fn generate_dates_for_recurrence(
    rec: &Recurrence,
    from: NaiveDate,
    to: NaiveDate,
) -> Result<Vec<NaiveDate>> {
    let mut dates = Vec::new();
    let mut d = from;
    while d <= to {
        if matches_recurrence_pattern(rec, d)? {
            dates.push(d);
        }
        d += chrono::Duration::days(1);
    }
    Ok(dates)
}

// ---- helper: exception / existing map ----------------------------------------

fn build_exception_map(db: &Database) -> Result<HashMap<i64, HashSet<String>>> {
    let table = db.table("recurrence_exceptions")?;
    let mut map: HashMap<i64, HashSet<String>> = HashMap::new();
    for r in table.list() {
        let rec_id = match r.get("recurrence_id") {
            Some(ybasey::schema::Value::Int(v)) => *v,
            _ => continue,
        };
        let date = match r.get("exception_date") {
            Some(ybasey::schema::Value::Str(s)) => s.clone(),
            _ => continue,
        };
        map.entry(rec_id).or_default().insert(date);
    }
    Ok(map)
}

fn build_existing_map(db: &Database) -> Result<HashMap<i64, HashSet<String>>> {
    let table = db.table("tasks")?;
    let mut map: HashMap<i64, HashSet<String>> = HashMap::new();
    for r in table.list() {
        let rec_id = match r.get("recurrence_id") {
            Some(ybasey::schema::Value::Int(v)) => *v,
            _ => continue,
        };
        let date = match r.get("date") {
            Some(ybasey::schema::Value::Str(s)) => s.clone(),
            _ => continue,
        };
        let is_backlog = match r.get("is_backlog") {
            Some(ybasey::schema::Value::Int(v)) => *v != 0,
            _ => false,
        };
        if !is_backlog {
            map.entry(rec_id).or_default().insert(date);
        }
    }
    Ok(map)
}

/// Next sort_order for each date, fetched in one pass
fn build_date_sort_map(db: &Database) -> Result<HashMap<String, i32>> {
    let table = db.table("tasks")?;
    let mut map: HashMap<String, i32> = HashMap::new();
    for r in table.list() {
        let date = match r.get("date") {
            Some(ybasey::schema::Value::Str(s)) => s.clone(),
            _ => continue,
        };
        let is_backlog = match r.get("is_backlog") {
            Some(ybasey::schema::Value::Int(v)) => *v != 0,
            _ => false,
        };
        if is_backlog {
            continue;
        }
        let sort = match r.get("sort_order") {
            Some(ybasey::schema::Value::Int(v)) => *v as i32,
            _ => 0,
        };
        let entry = map.entry(date).or_insert(-1);
        if sort > *entry {
            *entry = sort;
        }
    }
    for v in map.values_mut() {
        *v += 1;
    }
    Ok(map)
}

// ---- expand_recurrences_to_horizon -------------------------------------------

pub struct ExpandResult {
    pub total_inserted: usize,
    pub elapsed_ms: u64,
}

pub fn expand_recurrences_to_horizon(db: &mut Database) -> Result<ExpandResult> {
    let config = read_horizon()?;
    let today = chrono::Local::now().date_naive();
    if config.horizon_date >= today + chrono::Months::new(config.years_ahead * 12) {
        return Ok(ExpandResult {
            total_inserted: 0,
            elapsed_ms: 0,
        });
    }
    // The horizon is read again under the lock, so two processes never expand the same range
    crate::db::locked(db, expand_recurrences_locked)
}

fn expand_recurrences_locked(db: &mut Database) -> Result<ExpandResult> {
    let start_time = std::time::Instant::now();
    let today = chrono::Local::now().date_naive();
    let config = read_horizon()?;
    let target_horizon = today + chrono::Months::new(config.years_ahead * 12);

    if config.horizon_date >= target_horizon {
        return Ok(ExpandResult {
            total_inserted: 0,
            elapsed_ms: 0,
        });
    }

    let expand_from = std::cmp::max(config.horizon_date + chrono::Duration::days(1), today);

    let recurrences = crate::db::load_recurrences(db)?;
    if recurrences.is_empty() {
        write_horizon(&HorizonConfig {
            horizon_date: target_horizon,
            years_ahead: config.years_ahead,
        })?;
        return Ok(ExpandResult {
            total_inserted: 0,
            elapsed_ms: start_time.elapsed().as_millis() as u64,
        });
    }

    let exceptions = build_exception_map(db)?;
    let existing = build_existing_map(db)?;
    let mut date_sort_map = build_date_sort_map(db)?;

    let mut all_records: Vec<NewRecord> = Vec::new();

    for rec in &recurrences {
        // A rule that cannot be read is skipped; see rule_warnings
        let Ok(dates) = dates_to_expand(rec, expand_from, target_horizon) else {
            continue;
        };
        let exc_set = exceptions.get(&rec.id);
        let exist_set = existing.get(&rec.id);

        for date in dates {
            let ds = date.format("%Y-%m-%d").to_string();
            if exc_set.is_some_and(|s| s.contains(&ds)) {
                continue;
            }
            if exist_set.is_some_and(|s| s.contains(&ds)) {
                continue;
            }
            let sort = *date_sort_map.entry(ds.clone()).or_insert(0);
            let mut fields = vec![
                ("date".into(), ds.clone()),
                ("title".into(), rec.title.clone()),
                ("category_id".into(), rec.category_id.clone()),
                ("duration_min".into(), rec.duration_min.to_string()),
                ("status".into(), "todo".into()),
                ("sort_order".into(), sort.to_string()),
                ("is_backlog".into(), "0".into()),
                ("recurrence_id".into(), rec.id.to_string()),
            ];
            if let Some(fs) = rec.fixed_start {
                fields.push(("fixed_start".into(), fs.to_string()));
            }
            all_records.push(NewRecord::from(fields));
            *date_sort_map.get_mut(&ds).unwrap() += 1;
        }
    }

    let total = all_records.len();
    const CHUNK_SIZE: usize = 500;
    for chunk in all_records.chunks(CHUNK_SIZE) {
        db.batch_insert("tasks", chunk.to_vec())?;
    }

    write_horizon(&HorizonConfig {
        horizon_date: target_horizon,
        years_ahead: config.years_ahead,
    })?;

    Ok(ExpandResult {
        total_inserted: total,
        elapsed_ms: start_time.elapsed().as_millis() as u64,
    })
}

/// The rule's dates in from..=to that are also within its start and end dates.
fn dates_to_expand(rec: &Recurrence, from: NaiveDate, to: NaiveDate) -> Result<Vec<NaiveDate>> {
    let end = match &rec.end_date {
        Some(ed) => NaiveDate::parse_from_str(ed, "%Y-%m-%d")
            .with_context(|| format!("end_date の形式が不正です: {ed}"))?,
        None => to,
    };
    let start = NaiveDate::parse_from_str(&rec.start_date, "%Y-%m-%d")
        .with_context(|| format!("start_date の形式が不正です: {}", rec.start_date))?;
    generate_dates_for_recurrence(rec, from.max(start), to.min(end))
}

// ---- tasks of a changed or deleted rule ---------------------------------------

/// What changing or deleting a rule did to its tasks from tomorrow on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FutureTasks {
    /// Given the rule's new title, category, duration or start time
    pub updated: usize,
    /// Generated on days the rule did not cover before
    pub added: usize,
    pub removed: usize,
    /// Days of the tasks left as they were: changed one by one, or already started
    pub kept_dates: Vec<String>,
}

impl FutureTasks {
    /// The fields the CLI and the MCP tools report.
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "updated": self.updated,
            "added": self.added,
            "removed": self.removed,
            "kept": self.kept_dates.len(),
            "kept_dates": self.kept_dates,
        })
    }
}

/// Brings the tasks after `today` in line with a rule that changed from `old` to `new`.
///
/// Only tasks that are not started and still have the content of `old` change. They get the
/// new content on the days `new` falls on, and are removed from the other days. Days `new`
/// adds are filled up to `horizon`; later ones are generated when they are first displayed.
pub fn update_future_tasks(
    db: &mut Database,
    old: &Recurrence,
    new: &Recurrence,
    today: NaiveDate,
    horizon: NaiveDate,
) -> Result<FutureTasks> {
    if same_rule(old, new) {
        return Ok(FutureTasks::default());
    }
    crate::db::locked(db, |db| {
        let (as_generated, kept) = future_tasks(db, old, today)?;
        let mut taken: HashSet<String> = kept.iter().map(|t| t.date.clone()).collect();
        let (stay, leave): (Vec<Task>, Vec<Task>) = as_generated
            .into_iter()
            .partition(|t| falls_on(new, &t.date));
        taken.extend(stay.iter().map(|t| t.date.clone()));

        let content_changed = !same_content(old, new);
        let mut ops: Vec<Op> = Vec::new();
        if content_changed {
            ops.extend(stay.iter().map(|t| Op::Update {
                id: t.id as u64,
                fields: content_fields(new),
            }));
        }

        let excluded = build_exception_map(db)?.remove(&new.id).unwrap_or_default();
        let added: Vec<String> = dates_to_expand(new, today + chrono::Duration::days(1), horizon)?
            .into_iter()
            .map(|d| d.to_string())
            .filter(|d| !excluded.contains(d) && !taken.contains(d))
            .collect();

        let days = leave
            .iter()
            .map(|t| &t.date)
            .chain(&added)
            .cloned()
            .collect();
        let (renumber, mut next_sort) = crate::db::order_without(db, &days, &ids(&leave))?;
        ops.extend(renumber);
        ops.extend(leave.iter().map(|t| Op::Delete { id: t.id as u64 }));
        for date in &added {
            let sort = next_sort.entry(date.clone()).or_default();
            let mut fields = content_fields(new);
            fields.extend([
                ("date".into(), date.clone()),
                ("status".into(), "todo".into()),
                ("sort_order".into(), sort.to_string()),
                ("is_backlog".into(), "0".into()),
                ("recurrence_id".into(), new.id.to_string()),
            ]);
            *sort += 1;
            ops.push(Op::Insert {
                record: NewRecord::from(fields),
            });
        }
        if !ops.is_empty() {
            db.batch("tasks", ops)?;
        }
        Ok(FutureTasks {
            updated: if content_changed { stay.len() } else { 0 },
            added: added.len(),
            removed: leave.len(),
            kept_dates: kept.into_iter().map(|t| t.date).collect(),
        })
    })
}

/// Removes the tasks after `today` that are as the rule generated them and not started.
/// Called right before the rule itself is deleted. The tasks that stay are unlinked here, in
/// one write: the deletion of the rule would rewrite the table once for each of them.
pub fn remove_future_tasks(
    db: &mut Database,
    rule: &Recurrence,
    today: NaiveDate,
) -> Result<FutureTasks> {
    crate::db::locked(db, |db| {
        let (leave, kept) = future_tasks(db, rule, today)?;
        let days = leave.iter().map(|t| t.date.clone()).collect();
        let (mut ops, _) = crate::db::order_without(db, &days, &ids(&leave))?;
        let removed = ids(&leave);
        let linked = db
            .table("tasks")?
            .find_by_field("recurrence_id", &rule.id.to_string());
        ops.extend(linked.into_iter().map(|r| {
            if removed.contains(&(r.id as i64)) {
                return Op::Delete { id: r.id };
            }
            Op::Update {
                id: r.id,
                fields: vec![("recurrence_id".into(), "_".into())],
            }
        }));
        if !ops.is_empty() {
            db.batch("tasks", ops)?;
        }
        Ok(FutureTasks {
            removed: leave.len(),
            kept_dates: kept.into_iter().map(|t| t.date).collect(),
            ..Default::default()
        })
    })
}

/// The rule's scheduled tasks after `today`, by date: those that are as the rule generated
/// them, and those that were changed one by one or are already started.
fn future_tasks(
    db: &Database,
    rule: &Recurrence,
    today: NaiveDate,
) -> Result<(Vec<Task>, Vec<Task>)> {
    let today = today.to_string();
    let mut tasks: Vec<Task> = db
        .table("tasks")?
        .find_by_field("recurrence_id", &rule.id.to_string())
        .into_iter()
        .map(crate::db::record_to_task)
        .filter(|t| !t.is_backlog && t.date > today)
        .collect();
    tasks.sort_by(|a, b| (&a.date, a.id).cmp(&(&b.date, b.id)));
    Ok(tasks.into_iter().partition(|t| {
        t.actual_start.is_none()
            && t.actual_end.is_none()
            && t.title == rule.title
            && t.category_id == rule.category_id
            && t.duration_min == rule.duration_min
            && t.fixed_start == rule.fixed_start
    }))
}

fn ids(tasks: &[Task]) -> HashSet<i64> {
    tasks.iter().map(|t| t.id).collect()
}

fn same_content(a: &Recurrence, b: &Recurrence) -> bool {
    (&a.title, &a.category_id, a.duration_min, a.fixed_start)
        == (&b.title, &b.category_id, b.duration_min, b.fixed_start)
}

fn same_rule(a: &Recurrence, b: &Recurrence) -> bool {
    let days = |r: &Recurrence| {
        let pd = parse_pattern_data(r.pattern_data.as_deref()).ok()?;
        let mut days = pd.days.unwrap_or_default();
        days.sort();
        Some((days, pd.interval.unwrap_or(1), pd.setpos))
    };
    same_content(a, b)
        && (&a.pattern, &a.start_date, &a.end_date) == (&b.pattern, &b.start_date, &b.end_date)
        && days(a) == days(b)
}

/// Whether the rule covers the date, whatever is excluded from it.
fn falls_on(rule: &Recurrence, date: &str) -> bool {
    rule.end_date.as_deref().is_none_or(|end| date <= end)
        && NaiveDate::parse_from_str(date, "%Y-%m-%d")
            .is_ok_and(|d| matches_recurrence_pattern(rule, d).unwrap_or(false))
}

/// The fields a generated task takes from its rule.
fn content_fields(rule: &Recurrence) -> Vec<(String, String)> {
    vec![
        ("title".into(), rule.title.clone()),
        ("category_id".into(), rule.category_id.clone()),
        ("duration_min".into(), rule.duration_min.to_string()),
        (
            "fixed_start".into(),
            rule.fixed_start.map_or("_".into(), |v| v.to_string()),
        ),
    ]
}
