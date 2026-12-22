use crate::{db, model};
use anyhow::{Context, Result, bail};
use chrono::Local;
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "ytasky", about = "Terminal time-blocking scheduler")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Subcommand)]
pub enum Commands {
    /// タスク一覧
    List {
        /// 対象日 (YYYY-MM-DD, デフォルト: 今日)
        #[arg(short, long)]
        date: Option<String>,
    },
    /// タスク追加
    Add {
        /// タスク名
        #[arg(short, long)]
        title: String,
        /// カテゴリの番号か名前 (3, 開発・仕事, work など。英語名: work, study, sleep, meal, exercise, personal, break, commute, errand)
        #[arg(short, long)]
        category: String,
        /// 所要時間(分)
        #[arg(short = 'D', long)]
        duration: i32,
        /// 対象日 (YYYY-MM-DD)
        #[arg(long)]
        date: Option<String>,
        /// 固定開始時刻 (HH:MM)
        #[arg(short, long)]
        fixed_start: Option<String>,
    },
    /// タスク編集
    Edit {
        /// タスクID
        id: i64,
        #[arg(short, long)]
        title: Option<String>,
        #[arg(short, long)]
        category: Option<String>,
        #[arg(short = 'D', long)]
        duration: Option<i32>,
        #[arg(short, long)]
        fixed_start: Option<String>,
    },
    /// タスク削除
    Delete {
        /// タスクID
        id: i64,
    },
    /// タスク開始
    Start {
        /// タスクID
        id: i64,
    },
    /// タスク完了
    Done {
        /// タスクID
        id: i64,
    },
    /// タスク並び替え
    Move {
        /// 移動するタスクID
        id: i64,
        /// この位置(sort_order)の後に移動
        #[arg(long)]
        after: i64,
    },
    /// 日次レポート
    Report {
        /// 対象日 (YYYY-MM-DD)
        #[arg(short, long)]
        date: Option<String>,
    },
    /// カテゴリ一覧
    Categories,
    /// バックログ一覧
    Backlog,
    /// バックログにタスク追加
    AddBacklog {
        /// タスク名
        #[arg(short, long)]
        title: String,
        /// カテゴリの番号か名前
        #[arg(short, long)]
        category: String,
        /// 所要時間(分)
        #[arg(short = 'D', long)]
        duration: i32,
        /// 期限 (YYYY-MM-DD or "YYYY-MM-DD HH:MM")
        #[arg(long)]
        deadline: Option<String>,
    },
    /// バックログタスク編集
    EditBacklog {
        /// タスクID
        id: i64,
        #[arg(short, long)]
        title: Option<String>,
        #[arg(short, long)]
        category: Option<String>,
        #[arg(short = 'D', long)]
        duration: Option<i32>,
        /// 期限 ("none"で削除)
        #[arg(long)]
        deadline: Option<String>,
    },
    /// バックログタスク削除
    DeleteBacklog {
        /// タスクID
        id: i64,
    },
    /// バックログからスケジュールに挿入
    ScheduleBacklog {
        /// バックログタスクID
        id: i64,
        /// 対象日 (YYYY-MM-DD)
        #[arg(long)]
        date: Option<String>,
        /// 挿入位置 (0始まり、省略で末尾)
        #[arg(long)]
        position: Option<usize>,
    },
    /// スケジュールタスクをバックログに送る
    ToBacklog {
        /// タスクID
        id: i64,
    },
    /// 繰り返しルール一覧
    ListRecurrences,
    /// 繰り返しルール追加
    AddRecurrence {
        /// タスク名
        #[arg(short, long)]
        title: String,
        /// カテゴリの番号か名前
        #[arg(short, long)]
        category: String,
        /// 所要時間(分)
        #[arg(short = 'D', long)]
        duration: i32,
        /// 固定開始時刻 (HH:MM)
        #[arg(short, long)]
        fixed_start: Option<String>,
        /// daily, weekly, monthly
        #[arg(short, long)]
        pattern: String,
        /// JSON: {\"days\":[1,3,5],\"interval\":2,\"setpos\":-1} 等。指定時は --interval/--setpos を上書き
        #[arg(long)]
        pattern_data: Option<String>,
        /// INTERVAL=N (隔日/隔週/隔月)
        #[arg(long)]
        interval: Option<u8>,
        /// BYSETPOS。monthly で "第N曜日" (1,2,..) / "最終曜日" (-1)
        #[arg(long)]
        setpos: Option<i8>,
        /// 開始日 (YYYY-MM-DD)
        #[arg(long)]
        start_date: String,
        /// 終了日 (YYYY-MM-DD)
        #[arg(long)]
        end_date: Option<String>,
    },
    /// 繰り返しルール編集(明日以降の未着手のタスクにも反映)
    EditRecurrence {
        /// ルールID
        id: i64,
        #[arg(short, long)]
        title: Option<String>,
        #[arg(short, long)]
        category: Option<String>,
        #[arg(short = 'D', long)]
        duration: Option<i32>,
        #[arg(short, long)]
        fixed_start: Option<String>,
        #[arg(short, long)]
        pattern: Option<String>,
        /// JSON 完全置換。"none" で削除。指定時は --interval/--setpos を上書き
        #[arg(long)]
        pattern_data: Option<String>,
        /// INTERVAL を上書き。"none" で削除
        #[arg(long)]
        interval: Option<String>,
        /// BYSETPOS を上書き。"none" で削除
        #[arg(long)]
        setpos: Option<String>,
        #[arg(long)]
        start_date: Option<String>,
        #[arg(long)]
        end_date: Option<String>,
    },
    /// 繰り返しルール削除(明日以降の未着手のタスクも削除。個別に変更したものは残す)
    DeleteRecurrence {
        /// ルールID
        id: i64,
    },
    /// 操作履歴
    History {
        /// 表示件数 (default: 20)
        #[arg(short = 'n', long, default_value = "20")]
        limit: usize,
        /// テーブルフィルタ
        #[arg(short, long)]
        table: Option<String>,
    },
    /// MCP サーバー起動
    Mcp,
    /// Scoop でインストールした ytasky を自己更新 (Windows/Scoop 専用)
    Update,
    /// ybasey schema を初期化
    Init {
        /// 既存 schema を上書き (data dir ごと再作成)
        #[arg(long)]
        force: bool,
        /// 確認プロンプトを skip
        #[arg(long, short)]
        yes: bool,
    },
    /// Google Calendar からイベントを import
    #[cfg(feature = "gcal")]
    ImportGcal {
        /// 開始日 (YYYY-MM-DD, デフォルト: 今日)
        #[arg(long)]
        from: Option<String>,
        /// 終了日 (YYYY-MM-DD, デフォルト: from + 30 日)
        #[arg(long)]
        to: Option<String>,
        /// カレンダー ID (デフォルト: primary)
        #[arg(long)]
        calendar: Option<String>,
        /// 取り込むタスクのカテゴリの番号か名前 (デフォルト: 6 = 身支度・自由時間)
        #[arg(long)]
        category: Option<String>,
    },
    /// GitHub issue を backlog タスクとして import (upstream で closed 化した既存 backlog タスクは status=done へ)
    #[cfg(feature = "github")]
    ImportGithub {
        /// 検索クエリ (複数指定可。省略時は config.json の github_import_queries)
        #[arg(long)]
        query: Vec<String>,
        /// 取り込むタスクのカテゴリの番号か名前 (デフォルト: 3 = 開発・仕事)
        #[arg(long)]
        category: Option<String>,
    },
    /// Google Calendar への OAuth ログインを実行
    #[cfg(feature = "gcal")]
    GcalLogin,
    /// 保存済み Google Calendar token を削除
    #[cfg(feature = "gcal")]
    GcalLogout,
}

fn today() -> String {
    Local::now().format("%Y-%m-%d").to_string()
}

fn current_minutes() -> i32 {
    let now = Local::now();
    now.format("%H").to_string().parse::<i32>().unwrap() * 60
        + now.format("%M").to_string().parse::<i32>().unwrap()
}

/// Converts HH:MM to minutes.
fn parse_time(s: &str) -> Result<i32> {
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() != 2 {
        bail!("時刻形式が不正: {s} (HH:MM を使用)");
    }
    let h: i32 = parts[0].parse().context("時が不正")?;
    let m: i32 = parts[1].parse().context("分が不正")?;
    Ok(h * 60 + m)
}

fn print_json(value: &impl serde::Serialize) {
    println!("{}", serde_json::to_string_pretty(value).unwrap());
}

/// For AddRecurrence: --pattern-data wins; otherwise builds the JSON from --interval/--setpos
fn build_pattern_data_for_add(
    pattern_data: Option<&str>,
    interval: Option<u8>,
    setpos: Option<i8>,
) -> Result<Option<String>> {
    if let Some(raw) = pattern_data {
        return Ok(Some(raw.to_string()));
    }
    if interval.is_none() && setpos.is_none() {
        return Ok(None);
    }
    let pd = model::PatternData {
        days: None,
        interval,
        setpos,
    };
    Ok(Some(serde_json::to_string(&pd)?))
}

/// For EditRecurrence: --pattern-data replaces the whole value; otherwise merges --interval/--setpos into the current value
fn build_pattern_data_for_edit(
    pattern_data_arg: Option<&str>,
    interval_arg: Option<&str>,
    setpos_arg: Option<&str>,
    current: Option<&str>,
) -> Result<Option<String>> {
    if let Some(raw) = pattern_data_arg {
        if raw == "none" {
            return Ok(None);
        }
        return Ok(Some(raw.to_string()));
    }
    if interval_arg.is_none() && setpos_arg.is_none() {
        return Ok(current.map(|s| s.to_string()));
    }
    let mut pd: model::PatternData = match current {
        Some(raw) => serde_json::from_str(raw)
            .with_context(|| format!("既存 pattern_data JSON が不正: {raw}"))?,
        None => model::PatternData::default(),
    };
    if let Some(v) = interval_arg {
        pd.interval = if v == "none" {
            None
        } else {
            Some(v.parse().context("--interval は数値")?)
        };
    }
    if let Some(v) = setpos_arg {
        pd.setpos = if v == "none" {
            None
        } else {
            Some(v.parse().context("--setpos は数値")?)
        };
    }
    Ok(Some(serde_json::to_string(&pd)?))
}

/// Result of changing or deleting a rule, with what happened to its tasks.
fn rule_json(id: i64, tasks: &crate::recurrence::FutureTasks) -> serde_json::Value {
    let mut result = tasks.to_json();
    result["ok"] = serde_json::json!(true);
    result["id"] = serde_json::json!(id);
    result
}

pub fn run(cmd: Commands, db: &mut ybasey::Database) -> Result<()> {
    match cmd {
        Commands::List { date } => {
            let date = date.unwrap_or_else(today);
            let tasks = db::load_tasks(db, &date)?;
            for warning in crate::recurrence::rule_warnings(db)? {
                eprintln!("ytasky: {warning}");
            }
            print_json(&tasks);
        }
        Commands::Add {
            title,
            category,
            duration,
            date,
            fixed_start,
        } => {
            let date = date.unwrap_or_else(today);
            let fixed = fixed_start.map(|s| parse_time(&s)).transpose()?;
            let category = db::resolve_category(db, &category)?;
            let id = db::insert_task(db, &date, &title, &category, duration, fixed)?;
            print_json(&serde_json::json!({ "id": id, "date": date }));
        }
        Commands::Edit {
            id,
            title,
            category,
            duration,
            fixed_start,
        } => {
            // Load the current values and update only the given fields
            db::locked(db, |db| {
                let task = db::load_task_by_id(db, id)?.context("タスクが見つからない")?;

                let new_title = title.as_deref().unwrap_or(&task.title);
                let new_category = match &category {
                    Some(s) => &db::resolve_category(db, s)?,
                    None => &task.category_id,
                };
                let new_duration = duration.unwrap_or(task.duration_min);
                let new_fixed = match &fixed_start {
                    Some(s) if s == "none" => None,
                    Some(s) => Some(parse_time(s)?),
                    None => task.fixed_start,
                };

                db::update_task(db, id, new_title, new_category, new_duration, new_fixed)?;
                Ok(())
            })?;
            print_json(&serde_json::json!({ "ok": true, "id": id }));
        }
        Commands::Delete { id } => {
            db::delete_task(db, id)?;
            print_json(&serde_json::json!({ "ok": true, "id": id }));
        }
        Commands::Start { id } => {
            let mins = current_minutes();
            db::update_actual(db, id, Some(mins), None)?;
            print_json(&serde_json::json!({
                "ok": true,
                "id": id,
                "actual_start": model::format_time(mins),
            }));
        }
        Commands::Done { id } => {
            let mins = current_minutes();
            let start = db::locked(db, |db| {
                // Also set actual_start when it is not set yet
                let current_start: Option<i32> = db::load_task_by_id(db, id)?
                    .context("タスクが見つからない")?
                    .actual_start;
                let start = current_start.unwrap_or(mins);
                db::update_actual(db, id, Some(start), Some(mins))?;
                Ok(start)
            })?;
            print_json(&serde_json::json!({
                "ok": true,
                "id": id,
                "actual_start": model::format_time(start),
                "actual_end": model::format_time(mins),
            }));
        }
        Commands::Move { id, after } => {
            db::swap_sort_order(db, id, after)?;
            print_json(&serde_json::json!({ "ok": true }));
        }
        Commands::Report { date } => {
            let date = date.unwrap_or_else(today);
            let by_cat = db::report_by_category(db, &date)?;
            let by_title = db::report_by_title(db, &date)?;
            print_json(&serde_json::json!({
                "date": date,
                "by_category": by_cat,
                "by_title": by_title,
            }));
        }
        Commands::Categories => {
            let cats = db::load_categories(db)?;
            print_json(&cats);
        }
        Commands::Backlog => {
            let tasks = db::load_backlog_tasks(db)?;
            print_json(&tasks);
        }
        Commands::AddBacklog {
            title,
            category,
            duration,
            deadline,
        } => {
            let category = db::resolve_category(db, &category)?;
            let id = db::insert_backlog_task(db, &title, &category, duration, deadline.as_deref())?;
            print_json(&serde_json::json!({ "id": id }));
        }
        Commands::EditBacklog {
            id,
            title,
            category,
            duration,
            deadline,
        } => {
            db::locked(db, |db| {
                let task = db::load_task_by_id(db, id)?.context("タスクが見つからない")?;

                let new_title = title.as_deref().unwrap_or(&task.title);
                let new_category = match &category {
                    Some(s) => &db::resolve_category(db, s)?,
                    None => &task.category_id,
                };
                let new_duration = duration.unwrap_or(task.duration_min);
                let new_deadline = match &deadline {
                    Some(s) if s == "none" => None,
                    Some(s) => Some(s.as_str()),
                    None => task.deadline.as_deref(),
                };

                db::update_task_with_deadline(
                    db,
                    id,
                    new_title,
                    new_category,
                    new_duration,
                    task.fixed_start,
                    new_deadline,
                )?;
                Ok(())
            })?;
            print_json(&serde_json::json!({ "ok": true, "id": id }));
        }
        Commands::DeleteBacklog { id } => {
            db::delete_task(db, id)?;
            print_json(&serde_json::json!({ "ok": true, "id": id }));
        }
        Commands::ScheduleBacklog { id, date, position } => {
            let date = date.unwrap_or_else(today);
            match position {
                Some(pos) => db::insert_backlog_task_at(db, id, &date, pos)?,
                None => db::append_backlog_task(db, id, &date)?,
            }
            print_json(&serde_json::json!({ "ok": true, "id": id, "date": date }));
        }
        Commands::ToBacklog { id } => {
            db::set_backlog_flag(db, id, true)?;
            print_json(&serde_json::json!({ "ok": true, "id": id }));
        }
        Commands::ListRecurrences => {
            let recurrences = db::load_recurrences(db)?;
            print_json(&recurrences);
        }
        Commands::AddRecurrence {
            title,
            category,
            duration,
            fixed_start,
            pattern,
            pattern_data,
            interval,
            setpos,
            start_date,
            end_date,
        } => {
            let fixed = fixed_start.map(|s| parse_time(&s)).transpose()?;
            let pd = build_pattern_data_for_add(pattern_data.as_deref(), interval, setpos)?;
            let category = db::resolve_category(db, &category)?;
            let id = db::insert_recurrence(
                db,
                &title,
                &category,
                duration,
                fixed,
                &pattern,
                pd.as_deref(),
                &start_date,
                end_date.as_deref(),
            )?;
            print_json(&serde_json::json!({ "ok": true, "id": id }));
        }
        Commands::EditRecurrence {
            id,
            title,
            category,
            duration,
            fixed_start,
            pattern,
            pattern_data,
            interval,
            setpos,
            start_date,
            end_date,
        } => {
            let tasks = db::locked(db, |db| {
                let recurrences = db::load_recurrences(db)?;
                let current = recurrences
                    .into_iter()
                    .find(|item| item.id == id)
                    .context("繰り返しルールが見つからない")?;

                let new_title = title.unwrap_or(current.title);
                let new_category = match &category {
                    Some(s) => db::resolve_category(db, s)?,
                    None => current.category_id,
                };
                let new_duration = duration.unwrap_or(current.duration_min);
                let new_fixed_start = match fixed_start.as_deref() {
                    Some("none") => None,
                    Some(s) => Some(parse_time(s)?),
                    None => current.fixed_start,
                };
                let new_pattern = pattern.unwrap_or(current.pattern);
                let new_pattern_data = build_pattern_data_for_edit(
                    pattern_data.as_deref(),
                    interval.as_deref(),
                    setpos.as_deref(),
                    current.pattern_data.as_deref(),
                )?;
                let new_start_date = start_date.unwrap_or(current.start_date);
                let new_end_date = match end_date.as_deref() {
                    Some("none") => None,
                    Some(date) => Some(date),
                    None => current.end_date.as_deref(),
                };

                db::update_recurrence(
                    db,
                    id,
                    &new_title,
                    &new_category,
                    new_duration,
                    new_fixed_start,
                    &new_pattern,
                    new_pattern_data.as_deref(),
                    &new_start_date,
                    new_end_date,
                )
            })?;
            print_json(&rule_json(id, &tasks));
        }
        Commands::DeleteRecurrence { id } => {
            let tasks = db::delete_recurrence(db, id)?;
            print_json(&rule_json(id, &tasks));
        }
        Commands::History { limit, table } => {
            let entries = db::query_history(db, table.as_deref(), limit)?;
            for entry in &entries {
                println!("{entry}");
            }
            if entries.is_empty() {
                println!("(履歴なし)");
            }
        }
        Commands::Mcp => {
            // main.rs handles MCP directly
            unreachable!();
        }
        Commands::Update => {
            // main.rs handles update directly: it needs no DB
            unreachable!();
        }
        Commands::Init { .. } => {
            // main.rs handles Init directly
            unreachable!();
        }
        #[cfg(feature = "gcal")]
        Commands::ImportGcal {
            from,
            to,
            calendar,
            category,
        } => {
            use chrono::NaiveDate;
            let from_str = from.unwrap_or_else(today);
            let from_date = NaiveDate::parse_from_str(&from_str, "%Y-%m-%d")
                .with_context(|| format!("--from の形式不正: {from_str}"))?;
            let to_date = match to {
                Some(s) => NaiveDate::parse_from_str(&s, "%Y-%m-%d")
                    .with_context(|| format!("--to の形式不正: {s}"))?,
                None => from_date + chrono::Duration::days(30),
            };
            let opts = crate::gcal::import::ImportOptions {
                calendar_id: calendar.unwrap_or_else(|| "primary".into()),
                category_id: db::resolve_category(db, category.as_deref().unwrap_or("6"))?,
            };
            let summary = crate::gcal::import::import_range(db, from_date, to_date, &opts)?;
            print_json(&serde_json::json!({
                "ok": true,
                "from": from_date.format("%Y-%m-%d").to_string(),
                "to": to_date.format("%Y-%m-%d").to_string(),
                "created": summary.created,
                "updated": summary.updated,
                "skipped": summary.skipped,
                "skipped_exdates": summary.skipped_exdates,
                "skipped_rdates": summary.skipped_rdates,
                "errors": summary.errors,
            }));
        }
        #[cfg(feature = "github")]
        Commands::ImportGithub { query, category } => {
            let queries = if query.is_empty() {
                crate::github::load_config()?.github_import_queries
            } else {
                query
            };
            if queries.is_empty() {
                bail!(
                    "検索クエリがありません。--query で指定するか config.json の github_import_queries を設定してください"
                );
            }
            let opts = crate::github::import::ImportOptions {
                category_id: db::resolve_category(db, category.as_deref().unwrap_or("3"))?,
            };
            let summary = crate::github::import::import_queries(db, &queries, &opts)?;
            print_json(&serde_json::json!({
                "ok": true,
                "created": summary.created,
                "updated": summary.updated,
                "skipped": summary.skipped,
                "closed_done": summary.closed_done,
                "errors": summary.errors,
            }));
        }
        #[cfg(feature = "gcal")]
        Commands::GcalLogin | Commands::GcalLogout => {
            // main.rs handles these without db::open(): they need no DB
            unreachable!();
        }
    }
    Ok(())
}
