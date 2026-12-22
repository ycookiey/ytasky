//! Undo/redo with the command pattern.

use anyhow::{Context, Result, bail};
use std::collections::HashMap;
use ybasey::engine::Record;
use ybasey::{Database, NewRecord, Op};

use crate::model::Task;

pub trait Command {
    fn execute(&mut self, db: &mut Database) -> Result<()>;
    fn undo(&mut self, db: &mut Database) -> Result<()>;
    fn redo(&mut self, db: &mut Database) -> Result<()>;
}

pub struct UndoManager {
    undo_stack: Vec<Box<dyn Command>>,
    redo_stack: Vec<Box<dyn Command>>,
    max_size: usize,
}

impl Default for UndoManager {
    fn default() -> Self {
        Self::with_max_size(100)
    }
}

/// Each execute, undo and redo runs under the write lock as one step.
impl UndoManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_max_size(max_size: usize) -> Self {
        Self {
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            max_size,
        }
    }

    pub fn execute_command(
        &mut self,
        db: &mut Database,
        mut command: Box<dyn Command>,
    ) -> Result<()> {
        crate::db::locked(db, |db| command.execute(db))?;
        self.record(command);
        Ok(())
    }

    /// Adds a command that has been executed already.
    pub fn record(&mut self, command: Box<dyn Command>) {
        if self.undo_stack.len() >= self.max_size {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(command);
        self.redo_stack.clear();
    }

    pub fn undo(&mut self, db: &mut Database) -> Result<bool> {
        let Some(mut command) = self.undo_stack.pop() else {
            return Ok(false);
        };
        crate::db::locked(db, |db| command.undo(db))?;
        self.redo_stack.push(command);
        Ok(true)
    }

    pub fn redo(&mut self, db: &mut Database) -> Result<bool> {
        let Some(mut command) = self.redo_stack.pop() else {
            return Ok(false);
        };
        crate::db::locked(db, |db| command.redo(db))?;
        self.undo_stack.push(command);
        Ok(true)
    }

    pub fn undo_len(&self) -> usize {
        self.undo_stack.len()
    }

    pub fn redo_len(&self) -> usize {
        self.redo_stack.len()
    }
}

#[allow(dead_code)]
pub struct AddTaskCommand {
    date: String,
    title: String,
    category_id: String,
    duration_min: i32,
    fixed_start: Option<i32>,
    inserted_task: Option<Task>,
}

#[allow(dead_code)]
impl AddTaskCommand {
    pub fn new(
        date: String,
        title: String,
        category_id: String,
        duration_min: i32,
        fixed_start: Option<i32>,
    ) -> Self {
        Self {
            date,
            title,
            category_id,
            duration_min,
            fixed_start,
            inserted_task: None,
        }
    }
}

impl Command for AddTaskCommand {
    fn execute(&mut self, db: &mut Database) -> Result<()> {
        let id = crate::db::insert_task(
            db,
            &self.date,
            &self.title,
            &self.category_id,
            self.duration_min,
            self.fixed_start,
        )?;
        let task = crate::db::load_task_by_id(db, id)?
            .context("追加後のタスク状態を取得できませんでした")?;
        self.inserted_task = Some(task);
        Ok(())
    }

    fn undo(&mut self, db: &mut Database) -> Result<()> {
        if let Some(task) = &self.inserted_task {
            crate::db::delete_task(db, task.id)?;
        }
        Ok(())
    }

    fn redo(&mut self, db: &mut Database) -> Result<()> {
        let task = self
            .inserted_task
            .as_ref()
            .context("Redo対象の追加タスク情報がありません")?;
        restore_task(db, task)?;
        Ok(())
    }
}

#[allow(dead_code)]
pub struct EditTaskCommand {
    task_id: i64,
    title: String,
    category_id: String,
    duration_min: i32,
    fixed_start: Option<i32>,
    before: Option<Task>,
    after: Option<Task>,
    before_sort_orders: Vec<(i64, i32)>,
    after_sort_orders: Vec<(i64, i32)>,
    before_deadline: Option<String>,
    after_deadline: Option<String>,
}

#[allow(dead_code)]
impl EditTaskCommand {
    pub fn new(
        task_id: i64,
        title: String,
        category_id: String,
        duration_min: i32,
        fixed_start: Option<i32>,
    ) -> Self {
        Self {
            task_id,
            title,
            category_id,
            duration_min,
            fixed_start,
            before: None,
            after: None,
            before_sort_orders: Vec::new(),
            after_sort_orders: Vec::new(),
            before_deadline: None,
            after_deadline: None,
        }
    }
}

impl Command for EditTaskCommand {
    fn execute(&mut self, db: &mut Database) -> Result<()> {
        let before = crate::db::load_task_by_id(db, self.task_id)?
            .context("編集対象タスクが見つかりません")?;
        let date = before.date.clone();
        self.before_deadline = before.deadline.clone();
        self.before_sort_orders = crate::db::snapshot_sort_orders(db, &date)?;

        crate::db::update_task(
            db,
            self.task_id,
            &self.title,
            &self.category_id,
            self.duration_min,
            self.fixed_start,
        )?;

        let after = crate::db::load_task_by_id(db, self.task_id)?
            .context("編集後のタスク状態を取得できませんでした")?;
        self.after_deadline = after.deadline.clone();
        self.after_sort_orders = crate::db::snapshot_sort_orders(db, &date)?;
        self.before = Some(before);
        self.after = Some(after);
        Ok(())
    }

    fn undo(&mut self, db: &mut Database) -> Result<()> {
        let before = self
            .before
            .as_ref()
            .context("Undo対象の編集前状態がありません")?;
        crate::db::update_task_fields_only(
            db,
            before.id,
            &before.title,
            &before.category_id,
            before.duration_min,
            before.fixed_start,
            self.before_deadline.as_deref(),
        )?;
        crate::db::apply_sort_orders(db, &self.before_sort_orders)?;
        Ok(())
    }

    fn redo(&mut self, db: &mut Database) -> Result<()> {
        let after = self
            .after
            .as_ref()
            .context("Redo対象の編集後状態がありません")?;
        crate::db::update_task_fields_only(
            db,
            after.id,
            &after.title,
            &after.category_id,
            after.duration_min,
            after.fixed_start,
            self.after_deadline.as_deref(),
        )?;
        crate::db::apply_sort_orders(db, &self.after_sort_orders)?;
        Ok(())
    }
}

pub struct DeleteTaskCommand {
    task_id: i64,
    deleted_task: Option<Task>,
}

impl DeleteTaskCommand {
    pub fn new(task_id: i64) -> Self {
        Self {
            task_id,
            deleted_task: None,
        }
    }
}

impl Command for DeleteTaskCommand {
    fn execute(&mut self, db: &mut Database) -> Result<()> {
        let task = crate::db::load_task_by_id(db, self.task_id)?
            .context("削除対象タスクが見つかりません")?;
        crate::db::delete_task(db, self.task_id)?;
        self.deleted_task = Some(task);
        Ok(())
    }

    fn undo(&mut self, db: &mut Database) -> Result<()> {
        let task = self
            .deleted_task
            .as_ref()
            .context("Undo対象の削除タスク情報がありません")?;
        restore_task(db, task)?;
        Ok(())
    }

    fn redo(&mut self, db: &mut Database) -> Result<()> {
        crate::db::delete_task(db, self.task_id)?;
        Ok(())
    }
}

/// Deletes a recurrence together with its unchanged future tasks.
pub struct DeleteRecurrenceCommand {
    recurrence_id: u64,
    /// The rule and its exceptions
    rule: Vec<(String, String)>,
    exceptions: Vec<Record>,
    /// The tasks that were deleted
    removed: Vec<Record>,
    /// The tasks that stayed and lost their link to the rule
    unlinked: Vec<u64>,
    /// (id, sort_order) on the days of the deleted tasks
    sort_orders: Vec<(i64, i32)>,
}

impl DeleteRecurrenceCommand {
    /// Deletes the recurrence, and returns the command to record along with what happened to
    /// the tasks.
    pub fn run(
        db: &mut Database,
        recurrence_id: i64,
    ) -> Result<(Self, crate::recurrence::FutureTasks)> {
        crate::db::locked(db, |db| {
            let id = recurrence_id as u64;
            let of_rule = |db: &Database, table: &str| -> Result<Vec<Record>> {
                let table = db.table(table)?;
                let records = table.find_by_field("recurrence_id", &id.to_string());
                Ok(records.into_iter().cloned().collect())
            };
            let rule = db
                .table("recurrences")?
                .get(id)
                .context("繰り返しルールが見つかりません")?
                .fields_as_strings();
            let exceptions = of_rule(db, "recurrence_exceptions")?;
            let tasks = of_rule(db, "tasks")?;
            let mut before: HashMap<String, Vec<(i64, i32)>> = HashMap::new();
            for task in db.table("tasks")?.list() {
                let task = crate::db::record_to_task(task);
                if !task.is_backlog {
                    let day = before.entry(task.date).or_default();
                    day.push((task.id, task.sort_order));
                }
            }

            let result = crate::db::delete_recurrence(db, recurrence_id)?;

            let left = db.table("tasks")?;
            let (unlinked, removed): (Vec<Record>, Vec<Record>) =
                tasks.into_iter().partition(|r| left.get(r.id).is_ok());
            let sort_orders = removed
                .iter()
                .filter_map(|r| before.remove(&crate::db::record_to_task(r).date))
                .flatten()
                .collect();
            let command = Self {
                recurrence_id: id,
                rule,
                exceptions,
                removed,
                unlinked: unlinked.iter().map(|r| r.id).collect(),
                sort_orders,
            };
            Ok((command, result))
        })
    }
}

impl Command for DeleteRecurrenceCommand {
    fn execute(&mut self, db: &mut Database) -> Result<()> {
        *self = Self::run(db, self.recurrence_id as i64)?.0;
        Ok(())
    }

    fn undo(&mut self, db: &mut Database) -> Result<()> {
        // An import since then has added the rule again: two of them would double every day
        let link = self.rule.iter().find(|(name, _)| name == "external_id");
        let imported_again = link.is_some_and(|(_, value)| {
            value != "_"
                && db
                    .table("recurrences")
                    .is_ok_and(|t| !t.find_by_field("external_id", value).is_empty())
        });
        if imported_again {
            bail!("このルールは削除した後に再び取り込まれているため、元に戻せません");
        }

        let restore = |id: u64, fields: Vec<(String, String)>| Op::InsertWithId {
            id,
            record: NewRecord::from(fields),
        };
        let records = |list: &[Record]| -> Vec<Op> {
            list.iter()
                .map(|r| restore(r.id, r.fields_as_strings()))
                .collect()
        };
        db.batch(
            "recurrences",
            vec![restore(self.recurrence_id, self.rule.clone())],
        )?;
        if !self.exceptions.is_empty() {
            db.batch("recurrence_exceptions", records(&self.exceptions))?;
        }

        // Tasks deleted since then stay deleted, and ones given another rule keep it
        let mut ops = records(&self.removed);
        let tasks = db.table("tasks")?;
        ops.extend(
            self.unlinked
                .iter()
                .filter(|&&id| {
                    tasks
                        .get(id)
                        .is_ok_and(|r| crate::db::record_to_task(r).recurrence_id.is_none())
                })
                .map(|&id| Op::Update {
                    id,
                    fields: vec![("recurrence_id".into(), self.recurrence_id.to_string())],
                }),
        );
        if !ops.is_empty() {
            db.batch("tasks", ops)?;
        }
        crate::db::apply_sort_orders(db, &self.sort_orders)?;
        // Tasks added to these days since then
        crate::db::normalize_days(
            db,
            &self
                .removed
                .iter()
                .map(|r| crate::db::record_to_task(r).date)
                .collect(),
        )
    }

    fn redo(&mut self, db: &mut Database) -> Result<()> {
        self.execute(db)
    }
}

pub struct ReorderTaskCommand {
    id1: i64,
    id2: i64,
}

impl ReorderTaskCommand {
    pub fn new(id1: i64, id2: i64) -> Self {
        Self { id1, id2 }
    }
}

impl Command for ReorderTaskCommand {
    fn execute(&mut self, db: &mut Database) -> Result<()> {
        crate::db::swap_sort_order(db, self.id1, self.id2)?;
        Ok(())
    }

    fn undo(&mut self, db: &mut Database) -> Result<()> {
        crate::db::swap_sort_order(db, self.id1, self.id2)?;
        Ok(())
    }

    fn redo(&mut self, db: &mut Database) -> Result<()> {
        crate::db::swap_sort_order(db, self.id1, self.id2)?;
        Ok(())
    }
}

pub struct ToggleActualCommand {
    task_id: i64,
    before_start: Option<i32>,
    before_end: Option<i32>,
    after_start: Option<i32>,
    after_end: Option<i32>,
}

impl ToggleActualCommand {
    pub fn new(task: &Task, now_min: i32) -> Self {
        let (after_start, after_end) = match (task.actual_start, task.actual_end) {
            (None, None) => (Some(now_min), None),
            (Some(start), None) => (Some(start), Some(now_min)),
            (Some(_), Some(_)) | (None, Some(_)) => (None, None),
        };
        Self {
            task_id: task.id,
            before_start: task.actual_start,
            before_end: task.actual_end,
            after_start,
            after_end,
        }
    }
}

impl Command for ToggleActualCommand {
    fn execute(&mut self, db: &mut Database) -> Result<()> {
        crate::db::update_actual(db, self.task_id, self.after_start, self.after_end)?;
        Ok(())
    }

    fn undo(&mut self, db: &mut Database) -> Result<()> {
        crate::db::update_actual(db, self.task_id, self.before_start, self.before_end)?;
        Ok(())
    }

    fn redo(&mut self, db: &mut Database) -> Result<()> {
        crate::db::update_actual(db, self.task_id, self.after_start, self.after_end)?;
        Ok(())
    }
}

// ---- Internal helper (restore_task) ---------------------------------------------

/// Restores a deleted task (for undo).
fn restore_task(db: &mut Database, task: &Task) -> Result<()> {
    // Do nothing when the task still exists
    if crate::db::load_task_by_id(db, task.id)?.is_some() {
        return Ok(());
    }

    // Shift sort_order at and after its position
    if task.is_backlog {
        let to_shift: Vec<(u64, i32)> = {
            let table = db.table("tasks")?;
            table
                .list()
                .iter()
                .map(|r| {
                    let id = r.id;
                    let sort = match r.get("sort_order") {
                        Some(ybasey::schema::Value::Int(v)) => *v as i32,
                        _ => 0,
                    };
                    let is_bl = match r.get("is_backlog") {
                        Some(ybasey::schema::Value::Int(v)) => *v != 0,
                        _ => false,
                    };
                    (id, sort, is_bl)
                })
                .filter(|(_, sort, is_bl)| *is_bl && *sort >= task.sort_order)
                .map(|(id, sort, _)| (id, sort))
                .collect()
        };
        if !to_shift.is_empty() {
            let ops: Vec<ybasey::Op> = to_shift
                .iter()
                .map(|&(id, sort)| ybasey::Op::Update {
                    id,
                    fields: vec![("sort_order".into(), (sort + 1).to_string())],
                })
                .collect();
            db.batch("tasks", ops)?;
        }
    } else {
        let to_shift: Vec<(u64, i32)> = {
            let table = db.table("tasks")?;
            table
                .list()
                .iter()
                .map(|r| {
                    let id = r.id;
                    let sort = match r.get("sort_order") {
                        Some(ybasey::schema::Value::Int(v)) => *v as i32,
                        _ => 0,
                    };
                    let date = match r.get("date") {
                        Some(ybasey::schema::Value::Str(s)) => s.clone(),
                        _ => String::new(),
                    };
                    let is_bl = match r.get("is_backlog") {
                        Some(ybasey::schema::Value::Int(v)) => *v != 0,
                        _ => false,
                    };
                    (id, sort, date, is_bl)
                })
                .filter(|(_, sort, date, is_bl)| {
                    !is_bl && date == &task.date && *sort >= task.sort_order
                })
                .map(|(id, sort, _, _)| (id, sort))
                .collect()
        };
        if !to_shift.is_empty() {
            let ops: Vec<ybasey::Op> = to_shift
                .iter()
                .map(|&(id, sort)| ybasey::Op::Update {
                    id,
                    fields: vec![("sort_order".into(), (sort + 1).to_string())],
                })
                .collect();
            db.batch("tasks", ops)?;
        }
    }

    // Restore with the original id through InsertWithId
    let mut fields = vec![
        ("date".into(), task.date.clone()),
        ("title".into(), task.title.clone()),
        ("category_id".into(), task.category_id.clone()),
        ("duration_min".into(), task.duration_min.to_string()),
        ("status".into(), "todo".into()),
        ("sort_order".into(), task.sort_order.to_string()),
        (
            "is_backlog".into(),
            if task.is_backlog { "1" } else { "0" }.into(),
        ),
    ];
    if let Some(fs) = task.fixed_start {
        fields.push(("fixed_start".into(), fs.to_string()));
    }
    if let Some(s) = task.actual_start {
        fields.push(("actual_start".into(), s.to_string()));
    }
    if let Some(e) = task.actual_end {
        fields.push(("actual_end".into(), e.to_string()));
    }
    if let Some(rid) = task.recurrence_id {
        fields.push(("recurrence_id".into(), rid.to_string()));
    }
    if let Some(dl) = &task.deadline {
        fields.push(("deadline".into(), dl.clone()));
    }

    db.batch(
        "tasks",
        vec![ybasey::Op::InsertWithId {
            id: task.id as u64,
            record: ybasey::NewRecord::from(fields),
        }],
    )?;

    if task.is_backlog {
        crate::db::normalize_backlog_sort_order_pub(db)?;
    } else {
        if let Some(rule) = task.recurrence_id {
            crate::db::remove_recurrence_exception(db, rule, &task.date)?;
        }
        crate::db::normalize_sort_order_pub(db, &task.date)?;
    }
    Ok(())
}
