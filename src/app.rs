use anyhow::{Context, bail};
use chrono::{Datelike, Duration, Local, Months, NaiveDate, Timelike};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ybasey::Database;

use crate::history::{
    Command, DeleteRecurrenceCommand, DeleteTaskCommand, ReorderTaskCommand, ToggleActualCommand,
    UndoManager,
};
use crate::model::{Category, CategoryReport, Recurrence, Task, TitleReport};

const DAY_MINUTES: i32 = 24 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormMode {
    Add,
    Edit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelFocus {
    Table,
    Backlog,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BacklogTab {
    Backlog,
    Recurrences,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormTarget {
    Schedule,
    Backlog,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::enum_variant_names)]
pub enum ViewMode {
    TableView,
    TimelineView,
    ReportView,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormField {
    Category,
    Duration,
    FixedStart,
    Deadline,
    Title,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecurrenceFormField {
    Pattern,
    Interval,
    Setpos,
    EndDate,
}

#[derive(Debug, Clone)]
pub struct RecurrenceFormState {
    pub task_id: i64,
    pub task_date: String,
    pub pattern: String,
    pub pattern_idx: usize,
    pub weekly_days: Vec<u8>,
    pub monthly_days: Vec<u8>,
    /// Empty means unset, which is an interval of 1.
    pub interval_input: String,
    /// BYSETPOS, monthly only. Cycles through None / 1..=5 / -1.
    pub setpos: Option<i8>,
    /// Weekday (1..=7) picked for monthly + setpos. Ignored when setpos is None.
    pub monthly_weekday: u8,
    pub end_date: Option<String>,
    pub end_date_input: String,
    pub field: RecurrenceFormField,
    pub editing_recurrence_id: Option<i64>,
    pub day_cursor: usize,
}

#[derive(Debug, Clone)]
pub enum DeleteChoice {
    ThisDayOnly,
    DeleteRule,
}

#[derive(Debug, Clone)]
pub struct TaskFormState {
    pub target: FormTarget,
    pub mode: FormMode,
    pub task_id: Option<i64>,
    pub title: String,
    pub is_title_custom: bool,
    pub category_idx: usize,
    pub duration_input: String,
    pub fixed_start: Option<i32>,
    pub deadline: Option<String>,
    pub deadline_input: String,
    pub field: FormField,
}

#[derive(Debug, Clone)]
pub enum InputMode {
    Normal,
    TaskForm(TaskFormState),
    ConfirmDelete {
        task_id: i64,
        title: String,
    },
    ConfirmDeleteRecurrence {
        task_id: i64,
        recurrence_id: i64,
        title: String,
        choice: DeleteChoice,
    },
    BacklogSelect {
        cursor: usize,
    },
    RecurrenceForm(RecurrenceFormState),
    #[cfg(feature = "gcal")]
    GcalConfirm,
    #[cfg(feature = "github")]
    GithubConfirm,
}

enum FormAction {
    KeepOpen,
    Submit,
    Cancel,
}

pub struct App {
    db: Database,
    pub view_start_date: String,
    pub day_tasks: Vec<(String, Vec<Task>)>,
    pub backlog_tasks: Vec<Task>,
    pub recurrences: Vec<Recurrence>,
    pub categories: Vec<Category>,
    pub category_reports: Vec<CategoryReport>,
    pub title_reports: Vec<TitleReport>,
    pub view_days: usize,
    pub col_cursor: usize,
    pub row_cursor: usize,
    pub preferred_row: usize,
    pub backlog_cursor: usize,
    /// Whether the GitHub section (the imported tasks at the end of backlog_tasks) is expanded.
    /// Starts collapsed on every launch and is not stored in the DB.
    pub backlog_github_expanded: bool,
    /// While the GitHub section header has focus, `selected_backlog_task()` returns `None`.
    pub backlog_header_focused: bool,
    pub recurrence_cursor: usize,
    pub focus: PanelFocus,
    pub backlog_tab: BacklogTab,
    pub view_mode: ViewMode,
    pub should_quit: bool,
    pub input_mode: InputMode,
    pub status_message: Option<String>,
    undo_manager: UndoManager,
    // Receivers of the background syncs. The &str is both the display name and the key
    // that prevents starting the same source twice.
    #[cfg(any(feature = "gcal", feature = "github"))]
    sync_rx: Vec<(&'static str, std::sync::mpsc::Receiver<SyncMessage>)>,
}

/// Completion notice of a background sync, carrying the formatted status text.
/// The source lives in the `sync_rx` tuple so that in-progress checks can use it.
#[cfg(any(feature = "gcal", feature = "github"))]
pub(crate) struct SyncMessage {
    pub status: anyhow::Result<String>,
}

impl App {
    pub fn new(mut db: Database) -> anyhow::Result<Self> {
        match crate::recurrence::expand_recurrences_to_horizon(&mut db) {
            Ok(result) if result.total_inserted > 0 => {
                eprintln!(
                    "ytasky: expanded {} recurrence tasks to horizon ({}ms)",
                    result.total_inserted, result.elapsed_ms
                );
            }
            Ok(_) => {}
            Err(e) => {
                eprintln!("ytasky: warning: recurrence expansion failed: {e}");
            }
        }

        let view_days = 3usize;
        let col_cursor = view_days / 2;
        let center_date = Local::now().date_naive();
        let start = center_date - Duration::days(col_cursor as i64);
        let view_start_date = start.format("%Y-%m-%d").to_string();
        let mut day_tasks = Vec::with_capacity(view_days);
        for i in 0..view_days {
            let date = (start + Duration::days(i as i64))
                .format("%Y-%m-%d")
                .to_string();
            let tasks = crate::db::load_tasks(&mut db, &date)?;
            day_tasks.push((date, tasks));
        }
        let cursor_date = day_tasks
            .get(col_cursor)
            .map(|(date, _)| date.clone())
            .unwrap_or_else(|| Local::now().format("%Y-%m-%d").to_string());
        let backlog_tasks = crate::db::load_backlog_tasks(&db)?;
        let recurrences = crate::db::load_recurrences(&db)?;
        let categories = crate::db::load_categories(&db)?;
        let category_reports = crate::db::report_by_category(&db, &cursor_date)?;
        let title_reports = crate::db::report_by_title(&db, &cursor_date)?;

        let mut app = Self {
            db,
            view_start_date,
            day_tasks,
            backlog_tasks,
            recurrences,
            categories,
            category_reports,
            title_reports,
            view_days,
            col_cursor,
            row_cursor: 0,
            preferred_row: 0,
            backlog_cursor: 0,
            backlog_github_expanded: false,
            backlog_header_focused: false,
            recurrence_cursor: 0,
            focus: PanelFocus::Table,
            backlog_tab: BacklogTab::Backlog,
            view_mode: ViewMode::TableView,
            should_quit: false,
            input_mode: InputMode::Normal,
            status_message: None,
            undo_manager: UndoManager::new(),
            #[cfg(any(feature = "gcal", feature = "github"))]
            sync_rx: spawn_lazy_syncs(),
        };
        app.partition_backlog_manual_first();
        // clamp_cursors also fixes the section state (moves backlog_cursor to the header
        // when it points into the collapsed GitHub section), so call it at startup too:
        // with manual_count=0 and github_count>0, cursor=0 points at a hidden GitHub row.
        app.clamp_cursors();
        app.refresh_recurrences()?;
        let warnings = crate::recurrence::rule_warnings(&app.db)?;
        if !warnings.is_empty() {
            app.status_message = Some(warnings.join(" | "));
        }
        Ok(app)
    }

    /// Called from the main event loop.
    pub fn poll_background_sync(&mut self) {
        #[cfg(any(feature = "gcal", feature = "github"))]
        {
            use std::sync::mpsc::TryRecvError;
            let mut received = false;
            let mut i = 0;
            while i < self.sync_rx.len() {
                let (source, rx) = &self.sync_rx[i];
                match rx.try_recv() {
                    Ok(msg) => {
                        let new_msg = match msg.status {
                            Ok(s) => format!("{source} auto-sync: {s}"),
                            Err(e) => format!("{source} auto-sync エラー: {e}"),
                        };
                        // When several receivers finish in the same poll, join the messages
                        // with " | " so a later one does not overwrite an earlier one.
                        self.status_message = Some(match self.status_message.take() {
                            Some(prev) => format!("{prev} | {new_msg}"),
                            None => new_msg,
                        });
                        received = true;
                        self.sync_rx.swap_remove(i); // i is checked again after the swap
                    }
                    Err(TryRecvError::Empty) => i += 1,
                    // The thread ended without sending (e.g. it panicked).
                    Err(TryRecvError::Disconnected) => {
                        self.sync_rx.swap_remove(i);
                    }
                }
            }
            // Show what the sync thread has written.
            if received && let Err(e) = self.refresh_tasks() {
                // eprintln would corrupt the alt-screen TUI, so show the error in the status line.
                let msg = format!("db refresh after background sync failed: {e}");
                self.status_message = Some(match self.status_message.take() {
                    Some(prev) => format!("{prev} | {msg}"),
                    None => msg,
                });
            }
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) {
        if matches!(self.input_mode, InputMode::Normal) {
            self.handle_normal_key(key);
        } else {
            self.handle_modal_key(key);
        }
    }

    fn handle_normal_key(&mut self, key: KeyEvent) {
        if self.view_mode == ViewMode::ReportView {
            if matches!(key.code, KeyCode::Char('q') | KeyCode::Esc) {
                self.view_mode = ViewMode::TableView;
            }
            return;
        }

        // The handlers and the key binding bar are both built from the keymap tables,
        // so adding one entry there updates both.
        if dispatch_binding(self, &key, COMMON_BINDINGS) {
            return;
        }

        match (self.view_mode, self.focus) {
            (ViewMode::TableView, PanelFocus::Table) => {
                dispatch_binding(self, &key, TABLE_BINDINGS);
            }
            (ViewMode::TableView, PanelFocus::Backlog) => {
                self.handle_backlog_panel_key(key);
            }
            (ViewMode::TimelineView, _) => {
                dispatch_binding(self, &key, TIMELINE_BINDINGS);
            }
            _ => {}
        }
    }

    fn select_row_down(&mut self) {
        let max_row = self.cursor_tasks().len().saturating_sub(1);
        if self.row_cursor < max_row {
            self.row_cursor += 1;
        }
        self.preferred_row = self.row_cursor;
    }

    fn select_row_up(&mut self) {
        if self.row_cursor > 0 {
            self.row_cursor -= 1;
        }
        self.preferred_row = self.row_cursor;
    }

    fn report_err(&mut self, result: anyhow::Result<()>) {
        if let Err(err) = result {
            self.status_message = Some(err.to_string());
        }
    }

    fn toggle_view_mode(&mut self) {
        self.view_mode = match self.view_mode {
            ViewMode::TableView => ViewMode::TimelineView,
            ViewMode::TimelineView => ViewMode::TableView,
            ViewMode::ReportView => ViewMode::TableView,
        };
        if self.view_mode != ViewMode::TableView {
            self.focus = PanelFocus::Table;
        }
    }

    fn open_backlog_select(&mut self) {
        let cursor = self
            .backlog_cursor
            .min(self.backlog_tasks.len().saturating_sub(1));
        self.input_mode = InputMode::BacklogSelect { cursor };
    }

    fn handle_backlog_panel_key(&mut self, key: KeyEvent) {
        if matches!(key.code, KeyCode::Char('T') | KeyCode::BackTab) {
            // Leaving the Backlog tab drops the header focus.
            self.backlog_header_focused = false;
            self.backlog_tab = match self.backlog_tab {
                BacklogTab::Backlog => BacklogTab::Recurrences,
                BacklogTab::Recurrences => BacklogTab::Backlog,
            };
            return;
        }

        if self.backlog_tab == BacklogTab::Recurrences {
            self.handle_recurrence_tab_key(key);
            return;
        }

        let manual_count = self.backlog_manual_count();
        let has_gh = self.has_backlog_github_section();

        match key.code {
            KeyCode::Char('j') | KeyCode::Down => {
                self.backlog_cursor_move_down(manual_count, has_gh);
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.backlog_cursor_move_up(manual_count);
            }
            KeyCode::Enter => {
                if self.backlog_header_focused {
                    self.backlog_github_expanded = !self.backlog_github_expanded;
                } else if let Err(err) = self.insert_backlog_to_schedule_end() {
                    self.status_message = Some(err.to_string());
                }
            }
            KeyCode::Char('d') => {
                if self.backlog_header_focused {
                    return;
                }
                if let Err(err) = self.delete_selected_backlog() {
                    self.status_message = Some(err.to_string());
                }
            }
            KeyCode::Char('e') => {
                if self.backlog_header_focused {
                    return;
                }
                self.open_edit_task_form(FormTarget::Backlog);
            }
            KeyCode::Char('a') => self.open_add_task_form(FormTarget::Backlog),
            KeyCode::Tab => {
                self.focus = PanelFocus::Table;
            }
            _ => {}
        }
    }

    /// Moves down through the header (when there is a GitHub section) into the next section.
    /// While collapsed, the cursor stops at the header.
    fn backlog_cursor_move_down(&mut self, manual_count: usize, has_gh: bool) {
        if self.backlog_header_focused {
            // From the header: to the first GitHub task when expanded, otherwise stay.
            if self.backlog_github_expanded && manual_count < self.backlog_tasks.len() {
                self.backlog_header_focused = false;
                self.backlog_cursor = manual_count;
            }
            return;
        }
        let next = self.backlog_cursor + 1;
        if next < manual_count {
            self.backlog_cursor = next;
        } else if next == manual_count && has_gh {
            // From the last manual task to the header.
            self.backlog_header_focused = true;
        } else if self.backlog_github_expanded && next < self.backlog_tasks.len() {
            self.backlog_cursor = next;
        }
    }

    /// Moves up through the header back into the manual section.
    fn backlog_cursor_move_up(&mut self, manual_count: usize) {
        if self.backlog_header_focused {
            if manual_count > 0 {
                self.backlog_header_focused = false;
                self.backlog_cursor = manual_count - 1;
            }
            return;
        }
        if self.backlog_cursor == manual_count && manual_count < self.backlog_tasks.len() {
            // From the first GitHub task to the header.
            self.backlog_header_focused = true;
        } else if self.backlog_cursor > 0 {
            self.backlog_cursor -= 1;
        }
    }

    fn handle_recurrence_tab_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => {
                if !self.recurrences.is_empty()
                    && self.recurrence_cursor < self.recurrences.len() - 1
                {
                    self.recurrence_cursor += 1;
                }
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.recurrence_cursor = self.recurrence_cursor.saturating_sub(1);
            }
            KeyCode::Char('d') => {
                let Some(recurrence) = self.recurrences.get(self.recurrence_cursor).cloned() else {
                    return;
                };
                self.status_message = Some(
                    self.delete_recurrence(recurrence.id, &recurrence.title)
                        .unwrap_or_else(|err| err.to_string()),
                );
            }
            KeyCode::Char('e') => {
                self.status_message = Some("繰り返しルール編集は未実装です".to_string());
            }
            KeyCode::Tab => {
                self.focus = PanelFocus::Table;
            }
            _ => {}
        }
    }

    fn handle_modal_key(&mut self, key: KeyEvent) {
        let mode = std::mem::replace(&mut self.input_mode, InputMode::Normal);

        match mode {
            InputMode::TaskForm(mut form) => match self.handle_task_form_key(key, &mut form) {
                FormAction::KeepOpen => self.input_mode = InputMode::TaskForm(form),
                FormAction::Cancel => self.status_message = None,
                FormAction::Submit => {
                    if let Err(err) = self.submit_task_form(&form) {
                        self.status_message = Some(err.to_string());
                        self.input_mode = InputMode::TaskForm(form);
                    } else {
                        self.status_message = None;
                    }
                }
            },
            InputMode::ConfirmDelete { task_id, title } => match key.code {
                KeyCode::Esc => self.status_message = None,
                KeyCode::Enter => {
                    if let Err(err) = self.run_command(Box::new(DeleteTaskCommand::new(task_id))) {
                        self.status_message = Some(err.to_string());
                        self.input_mode = InputMode::ConfirmDelete { task_id, title };
                    } else {
                        self.status_message = None;
                    }
                }
                _ => self.input_mode = InputMode::ConfirmDelete { task_id, title },
            },
            InputMode::ConfirmDeleteRecurrence {
                task_id,
                recurrence_id,
                title,
                mut choice,
            } => match key.code {
                KeyCode::Esc => self.status_message = None,
                KeyCode::Left | KeyCode::Char('h') => {
                    choice = DeleteChoice::ThisDayOnly;
                    self.input_mode = InputMode::ConfirmDeleteRecurrence {
                        task_id,
                        recurrence_id,
                        title,
                        choice,
                    };
                }
                KeyCode::Right | KeyCode::Char('l') => {
                    choice = DeleteChoice::DeleteRule;
                    self.input_mode = InputMode::ConfirmDeleteRecurrence {
                        task_id,
                        recurrence_id,
                        title,
                        choice,
                    };
                }
                KeyCode::Enter => {
                    let result = match choice {
                        DeleteChoice::ThisDayOnly => self
                            .run_command(Box::new(DeleteTaskCommand::new(task_id)))
                            .map(|_| None),
                        DeleteChoice::DeleteRule => {
                            self.delete_recurrence(recurrence_id, &title).map(Some)
                        }
                    };
                    match result {
                        Ok(message) => self.status_message = message,
                        Err(err) => {
                            self.status_message = Some(err.to_string());
                            self.input_mode = InputMode::ConfirmDeleteRecurrence {
                                task_id,
                                recurrence_id,
                                title,
                                choice,
                            };
                        }
                    }
                }
                _ => {
                    self.input_mode = InputMode::ConfirmDeleteRecurrence {
                        task_id,
                        recurrence_id,
                        title,
                        choice,
                    };
                }
            },
            InputMode::BacklogSelect { mut cursor } => match key.code {
                KeyCode::Esc => {
                    self.status_message = None;
                    // In BacklogSelect, backlog_cursor can point at any index, including the
                    // collapsed GitHub part, so restore the section state on return to Normal.
                    self.clamp_cursors();
                }
                KeyCode::Char('j') | KeyCode::Down => {
                    if !self.backlog_tasks.is_empty() && cursor < self.backlog_tasks.len() - 1 {
                        cursor += 1;
                    }
                    self.backlog_cursor = cursor;
                    self.input_mode = InputMode::BacklogSelect { cursor };
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    cursor = cursor.saturating_sub(1);
                    self.backlog_cursor = cursor;
                    self.input_mode = InputMode::BacklogSelect { cursor };
                }
                KeyCode::Enter => {
                    if let Err(err) = self.insert_backlog_to_schedule_at_cursor(cursor) {
                        self.status_message = Some(err.to_string());
                        self.input_mode = InputMode::BacklogSelect { cursor };
                    } else {
                        self.status_message = None;
                    }
                }
                _ => {
                    self.input_mode = InputMode::BacklogSelect { cursor };
                }
            },
            InputMode::RecurrenceForm(mut form) => {
                match self.handle_recurrence_form_key(key, &mut form) {
                    FormAction::KeepOpen => self.input_mode = InputMode::RecurrenceForm(form),
                    FormAction::Cancel => self.status_message = None,
                    FormAction::Submit => match self.submit_recurrence_form(&form) {
                        Ok(message) => self.status_message = Some(message),
                        Err(err) => {
                            self.status_message = Some(err.to_string());
                            self.input_mode = InputMode::RecurrenceForm(form);
                        }
                    },
                }
            }
            #[cfg(feature = "gcal")]
            InputMode::GcalConfirm => match key.code {
                KeyCode::Esc => {
                    self.status_message = None;
                }
                KeyCode::Enter => {
                    self.kick_gcal_import_background(30);
                }
                _ => self.input_mode = InputMode::GcalConfirm,
            },
            #[cfg(feature = "github")]
            InputMode::GithubConfirm => match key.code {
                KeyCode::Esc => {
                    self.status_message = None;
                }
                KeyCode::Enter => {
                    self.kick_github_import_background();
                }
                _ => self.input_mode = InputMode::GithubConfirm,
            },
            InputMode::Normal => {}
        }
    }

    /// Runs a GCal import started from the TUI on a separate thread. The main thread shows
    /// "Importing..." and picks up the result as a toast through `poll_background_sync`.
    #[cfg(feature = "gcal")]
    fn kick_gcal_import_background(&mut self, days: u32) {
        if self.sync_in_progress("GCal") {
            self.status_message =
                Some("GCal 同期が既に進行中です。完了までお待ちください。".to_string());
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let spawn = std::thread::Builder::new()
            .name("ytasky-gcal-manual-sync".into())
            .spawn(move || {
                let status = run_gcal_lazy_sync(days).map(|s| format_gcal_summary(&s));
                let _ = tx.send(SyncMessage { status });
            });
        match spawn {
            Ok(_) => {
                self.sync_rx.push(("GCal", rx));
                self.status_message = Some("Importing from Google Calendar...".to_string());
            }
            Err(e) => {
                self.status_message = Some(format!("GCal import スレッド起動失敗: {e}"));
            }
        }
    }

    #[cfg(any(feature = "gcal", feature = "github"))]
    fn sync_in_progress(&self, source: &str) -> bool {
        self.sync_rx.iter().any(|(s, _)| *s == source)
    }

    /// Runs a GitHub import started from the TUI on a separate thread.
    #[cfg(feature = "github")]
    fn kick_github_import_background(&mut self) {
        if self.sync_in_progress("GitHub") {
            self.status_message =
                Some("GitHub 同期が既に進行中です。完了までお待ちください。".to_string());
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let spawn = std::thread::Builder::new()
            .name("ytasky-github-manual-sync".into())
            .spawn(move || {
                let status = run_github_lazy_sync().map(|s| format_github_summary(&s));
                let _ = tx.send(SyncMessage { status });
            });
        match spawn {
            Ok(_) => {
                self.sync_rx.push(("GitHub", rx));
                self.status_message = Some("Importing from GitHub...".to_string());
            }
            Err(e) => {
                self.status_message = Some(format!("GitHub import スレッド起動失敗: {e}"));
            }
        }
    }

    fn handle_task_form_key(&mut self, key: KeyEvent, form: &mut TaskFormState) -> FormAction {
        match key.code {
            KeyCode::Esc => FormAction::Cancel,
            KeyCode::Enter => match form.field {
                FormField::Category => {
                    form.field = FormField::Duration;
                    FormAction::KeepOpen
                }
                FormField::Duration => {
                    form.field = if form.target == FormTarget::Schedule {
                        FormField::FixedStart
                    } else {
                        FormField::Deadline
                    };
                    FormAction::KeepOpen
                }
                FormField::FixedStart => {
                    form.field = FormField::Deadline;
                    FormAction::KeepOpen
                }
                FormField::Deadline => {
                    form.field = FormField::Title;
                    FormAction::KeepOpen
                }
                FormField::Title => FormAction::Submit,
            },
            KeyCode::Tab => {
                form.field = match form.field {
                    FormField::Category => FormField::Duration,
                    FormField::Duration => {
                        if form.target == FormTarget::Schedule {
                            FormField::FixedStart
                        } else {
                            FormField::Deadline
                        }
                    }
                    FormField::FixedStart => FormField::Deadline,
                    FormField::Deadline => FormField::Title,
                    FormField::Title => FormField::Category,
                };
                FormAction::KeepOpen
            }
            KeyCode::Backspace => {
                match form.field {
                    FormField::Title => {
                        form.title.pop();
                        form.is_title_custom = true;
                    }
                    FormField::Duration => {
                        form.duration_input.pop();
                        if form.duration_input.is_empty() {
                            form.duration_input.push('0');
                        }
                    }
                    FormField::Deadline => {
                        if !form.deadline_input.is_empty() {
                            form.deadline_input.pop();
                            self.try_resolve_absolute_deadline_input(form);
                        } else {
                            form.deadline = None;
                        }
                    }
                    FormField::Category | FormField::FixedStart => {}
                }
                FormAction::KeepOpen
            }
            KeyCode::Up | KeyCode::Char('k') if form.field == FormField::Category => {
                self.select_prev_category(form);
                if !form.is_title_custom {
                    self.sync_title_with_selected_category(form);
                }
                FormAction::KeepOpen
            }
            KeyCode::Down | KeyCode::Char('j') if form.field == FormField::Category => {
                self.select_next_category(form);
                if !form.is_title_custom {
                    self.sync_title_with_selected_category(form);
                }
                FormAction::KeepOpen
            }
            KeyCode::Up | KeyCode::Char('k') if form.field == FormField::Duration => {
                Self::adjust_duration(form, 15);
                FormAction::KeepOpen
            }
            KeyCode::Down | KeyCode::Char('j') if form.field == FormField::Duration => {
                Self::adjust_duration(form, -15);
                FormAction::KeepOpen
            }
            KeyCode::Right | KeyCode::Char('l') if form.field == FormField::Duration => {
                Self::adjust_duration(form, 60);
                FormAction::KeepOpen
            }
            KeyCode::Left | KeyCode::Char('h') if form.field == FormField::Duration => {
                Self::adjust_duration(form, -60);
                FormAction::KeepOpen
            }
            KeyCode::Up | KeyCode::Char('k') if form.field == FormField::FixedStart => {
                self.adjust_fixed_start(form, -15);
                FormAction::KeepOpen
            }
            KeyCode::Down | KeyCode::Char('j') if form.field == FormField::FixedStart => {
                self.adjust_fixed_start(form, 15);
                FormAction::KeepOpen
            }
            KeyCode::Right | KeyCode::Char('l') if form.field == FormField::FixedStart => {
                self.adjust_fixed_start(form, 60);
                FormAction::KeepOpen
            }
            KeyCode::Left | KeyCode::Char('h') if form.field == FormField::FixedStart => {
                self.adjust_fixed_start(form, -60);
                FormAction::KeepOpen
            }
            KeyCode::Char('L') if form.field == FormField::FixedStart => {
                self.adjust_fixed_start(form, 360);
                FormAction::KeepOpen
            }
            KeyCode::Char('H') if form.field == FormField::FixedStart => {
                self.adjust_fixed_start(form, -360);
                FormAction::KeepOpen
            }
            KeyCode::Char('n') if form.field == FormField::FixedStart => {
                form.fixed_start = None;
                FormAction::KeepOpen
            }
            KeyCode::Up | KeyCode::Char('k') if form.field == FormField::Deadline => {
                self.shift_deadline(form, -1);
                FormAction::KeepOpen
            }
            KeyCode::Down | KeyCode::Char('j') if form.field == FormField::Deadline => {
                self.shift_deadline(form, 1);
                FormAction::KeepOpen
            }
            KeyCode::Right | KeyCode::Char('l') if form.field == FormField::Deadline => {
                self.shift_deadline(form, 7);
                FormAction::KeepOpen
            }
            KeyCode::Left | KeyCode::Char('h') if form.field == FormField::Deadline => {
                self.shift_deadline(form, -7);
                FormAction::KeepOpen
            }
            KeyCode::Char('L') if form.field == FormField::Deadline => {
                self.shift_deadline(form, 30);
                FormAction::KeepOpen
            }
            KeyCode::Char('H') if form.field == FormField::Deadline => {
                self.shift_deadline(form, -30);
                FormAction::KeepOpen
            }
            KeyCode::Char('n') if form.field == FormField::Deadline => {
                form.deadline = None;
                form.deadline_input.clear();
                FormAction::KeepOpen
            }
            KeyCode::Char(c) => {
                match form.field {
                    FormField::Title => {
                        if !c.is_control() {
                            form.title.push(c);
                            form.is_title_custom = true;
                        }
                    }
                    FormField::Duration => {
                        if c.is_ascii_digit() {
                            if form.duration_input == "0" {
                                form.duration_input.clear();
                            }
                            if form.duration_input.len() < 4 {
                                form.duration_input.push(c);
                            }
                        }
                    }
                    FormField::FixedStart => {
                        if c.is_ascii_digit() {
                            let digit = c as i32 - '0' as i32;
                            let current_hour = form.fixed_start.unwrap_or(0) / 60;
                            let new_hour = current_hour % 10 * 10 + digit;
                            if new_hour < 24 {
                                form.fixed_start = Some(new_hour * 60);
                            } else {
                                form.fixed_start = Some(digit * 60);
                            }
                        }
                    }
                    FormField::Deadline => {
                        if c.is_ascii_digit() {
                            if form.deadline_input.len() < 8 {
                                form.deadline_input.push(c);
                            }
                            self.try_resolve_absolute_deadline_input(form);
                        } else if matches!(c, 'd' | 'w' | 'm') {
                            if let Err(err) = self.apply_relative_deadline_input(form, c) {
                                self.status_message = Some(err.to_string());
                            } else {
                                self.status_message = None;
                            }
                        }
                    }
                    FormField::Category => {}
                }
                FormAction::KeepOpen
            }
            _ => FormAction::KeepOpen,
        }
    }

    fn handle_recurrence_form_key(
        &mut self,
        key: KeyEvent,
        form: &mut RecurrenceFormState,
    ) -> FormAction {
        const PATTERNS: [&str; 3] = ["daily", "weekly", "monthly"];

        let next_field = |f: RecurrenceFormField, pattern: &str| -> RecurrenceFormField {
            match f {
                RecurrenceFormField::Pattern => RecurrenceFormField::Interval,
                RecurrenceFormField::Interval if pattern == "monthly" => {
                    RecurrenceFormField::Setpos
                }
                RecurrenceFormField::Interval => RecurrenceFormField::EndDate,
                RecurrenceFormField::Setpos => RecurrenceFormField::EndDate,
                RecurrenceFormField::EndDate => RecurrenceFormField::Pattern,
            }
        };

        match key.code {
            KeyCode::Esc => {
                if form.field != RecurrenceFormField::Pattern {
                    form.field = RecurrenceFormField::Pattern;
                    FormAction::KeepOpen
                } else {
                    FormAction::Cancel
                }
            }
            KeyCode::Enter => {
                if form.field == RecurrenceFormField::EndDate {
                    FormAction::Submit
                } else {
                    form.field = next_field(form.field, form.pattern.as_str());
                    FormAction::KeepOpen
                }
            }
            KeyCode::Tab => {
                form.field = next_field(form.field, form.pattern.as_str());
                FormAction::KeepOpen
            }
            KeyCode::Backspace => {
                match form.field {
                    RecurrenceFormField::Pattern if form.pattern == "monthly" => {
                        if form.setpos.is_none() {
                            if let Some(day) = form.monthly_days.first_mut() {
                                *day /= 10;
                                if *day == 0 {
                                    form.monthly_days.clear();
                                }
                            }
                        }
                    }
                    RecurrenceFormField::Interval => {
                        form.interval_input.pop();
                    }
                    RecurrenceFormField::EndDate => {
                        if !form.end_date_input.is_empty() {
                            form.end_date_input.pop();
                            self.try_resolve_recurrence_end_date_input(form);
                        } else {
                            form.end_date = None;
                        }
                    }
                    _ => {}
                }
                FormAction::KeepOpen
            }
            // Pattern zone: j/k moves between pattern rows
            KeyCode::Up | KeyCode::Char('k') if form.field == RecurrenceFormField::Pattern => {
                let idx = if form.pattern_idx == 0 {
                    PATTERNS.len() - 1
                } else {
                    form.pattern_idx - 1
                };
                self.set_recurrence_pattern(form, idx);
                FormAction::KeepOpen
            }
            KeyCode::Down | KeyCode::Char('j') if form.field == RecurrenceFormField::Pattern => {
                let idx = (form.pattern_idx + 1) % PATTERNS.len();
                self.set_recurrence_pattern(form, idx);
                FormAction::KeepOpen
            }
            // Pattern zone (weekly): h/l moves the weekday cursor
            KeyCode::Left | KeyCode::Char('h')
                if form.field == RecurrenceFormField::Pattern && form.pattern == "weekly" =>
            {
                if form.day_cursor > 0 {
                    form.day_cursor -= 1;
                }
                FormAction::KeepOpen
            }
            KeyCode::Right | KeyCode::Char('l')
                if form.field == RecurrenceFormField::Pattern && form.pattern == "weekly" =>
            {
                if form.day_cursor < 6 {
                    form.day_cursor += 1;
                }
                FormAction::KeepOpen
            }
            // Pattern zone (weekly): space toggles the weekday
            KeyCode::Char(' ')
                if form.field == RecurrenceFormField::Pattern && form.pattern == "weekly" =>
            {
                let day = (form.day_cursor + 1) as u8;
                if let Some(pos) = form.weekly_days.iter().position(|d| *d == day) {
                    form.weekly_days.remove(pos);
                } else {
                    form.weekly_days.push(day);
                    form.weekly_days.sort_unstable();
                }
                FormAction::KeepOpen
            }
            // EndDate zone
            KeyCode::Char('n') if form.field == RecurrenceFormField::EndDate => {
                form.end_date = None;
                form.end_date_input.clear();
                FormAction::KeepOpen
            }
            KeyCode::Up | KeyCode::Char('k') if form.field == RecurrenceFormField::EndDate => {
                self.shift_recurrence_end_date(form, -1);
                FormAction::KeepOpen
            }
            KeyCode::Down | KeyCode::Char('j') if form.field == RecurrenceFormField::EndDate => {
                self.shift_recurrence_end_date(form, 1);
                FormAction::KeepOpen
            }
            KeyCode::Left | KeyCode::Char('h') if form.field == RecurrenceFormField::EndDate => {
                self.shift_recurrence_end_date(form, -7);
                FormAction::KeepOpen
            }
            KeyCode::Right | KeyCode::Char('l') if form.field == RecurrenceFormField::EndDate => {
                self.shift_recurrence_end_date(form, 7);
                FormAction::KeepOpen
            }
            // Setpos zone: h/l cycles None -> 1 -> 2 -> 3 -> 4 -> 5 -> -1 -> None
            KeyCode::Left | KeyCode::Char('h') | KeyCode::Up | KeyCode::Char('k')
                if form.field == RecurrenceFormField::Setpos =>
            {
                form.setpos = cycle_setpos(form.setpos, -1);
                FormAction::KeepOpen
            }
            KeyCode::Right | KeyCode::Char('l') | KeyCode::Down | KeyCode::Char('j')
                if form.field == RecurrenceFormField::Setpos =>
            {
                form.setpos = cycle_setpos(form.setpos, 1);
                FormAction::KeepOpen
            }
            // Setpos zone (monthly): 1-7 picks the weekday
            KeyCode::Char(c)
                if form.field == RecurrenceFormField::Setpos
                    && form.setpos.is_some()
                    && ('1'..='7').contains(&c) =>
            {
                form.monthly_weekday = (c as u8) - b'0';
                FormAction::KeepOpen
            }
            KeyCode::Char(c) => {
                match form.field {
                    RecurrenceFormField::Pattern if form.pattern == "weekly" => {
                        // 1-7 toggles a weekday directly
                        if ('1'..='7').contains(&c) {
                            let day = (c as u8) - b'0';
                            if let Some(pos) = form.weekly_days.iter().position(|d| *d == day) {
                                form.weekly_days.remove(pos);
                            } else {
                                form.weekly_days.push(day);
                                form.weekly_days.sort_unstable();
                            }
                        }
                    }
                    RecurrenceFormField::Pattern if form.pattern == "monthly" => {
                        // Digits type a day of the month (without setpos)
                        if form.setpos.is_none() && c.is_ascii_digit() {
                            let digit = (c as u8 - b'0') as i32;
                            let current = form.monthly_days.first().copied().unwrap_or(0) as i32;
                            let mut next = current * 10 + digit;
                            if next > 31 || next <= 0 {
                                next = digit;
                            }
                            if (1..=31).contains(&next) {
                                if form.monthly_days.is_empty() {
                                    form.monthly_days.push(next as u8);
                                } else {
                                    form.monthly_days[0] = next as u8;
                                }
                            }
                        }
                    }
                    RecurrenceFormField::Interval => {
                        if c.is_ascii_digit() && form.interval_input.len() < 3 {
                            // No leading zero
                            if !(form.interval_input.is_empty() && c == '0') {
                                form.interval_input.push(c);
                            }
                        }
                    }
                    RecurrenceFormField::EndDate => {
                        if c.is_ascii_digit() || c == '-' {
                            if form.end_date_input.len() < 10 {
                                form.end_date_input.push(c);
                            }
                            self.try_resolve_recurrence_end_date_input(form);
                        }
                    }
                    _ => {}
                }
                FormAction::KeepOpen
            }
            _ => FormAction::KeepOpen,
        }
    }

    /// Saves the form and returns the message to show.
    fn submit_recurrence_form(&mut self, form: &RecurrenceFormState) -> anyhow::Result<String> {
        let pattern = form.pattern.as_str();

        let interval_value: Option<u8> = if form.interval_input.is_empty() {
            None
        } else {
            let n: u8 = form
                .interval_input
                .parse()
                .map_err(|_| anyhow::anyhow!("INTERVAL は 1-255 の数値"))?;
            if n == 0 {
                bail!("INTERVAL は 1 以上");
            }
            if n == 1 { None } else { Some(n) }
        };

        let pattern_data = match pattern {
            "daily" => {
                if interval_value.is_none() {
                    None
                } else {
                    Some(serde_json::to_string(&crate::model::PatternData {
                        days: None,
                        interval: interval_value,
                        setpos: None,
                    })?)
                }
            }
            "weekly" => {
                if form.weekly_days.is_empty() {
                    bail!("weekly は曜日を1つ以上選択してください (1=月..7=日)");
                }
                Some(serde_json::to_string(&crate::model::PatternData {
                    days: Some(form.weekly_days.clone()),
                    interval: interval_value,
                    setpos: None,
                })?)
            }
            "monthly" => match form.setpos {
                None => {
                    if form.monthly_days.is_empty() {
                        bail!("monthly は日付を入力してください (1-31)");
                    }
                    Some(serde_json::to_string(&crate::model::PatternData {
                        days: Some(form.monthly_days.clone()),
                        interval: interval_value,
                        setpos: None,
                    })?)
                }
                Some(n) => Some(serde_json::to_string(&crate::model::PatternData {
                    days: Some(vec![form.monthly_weekday]),
                    interval: interval_value,
                    setpos: Some(n),
                })?),
            },
            _ => bail!("未対応の繰り返しパターンです"),
        };

        let end_date = self.resolve_recurrence_end_date_for_submit(form)?;

        let done = if let Some(recurrence_id) = form.editing_recurrence_id {
            let tasks = crate::db::locked(&mut self.db, |db| {
                let rec = crate::db::load_recurrence_by_id(db, recurrence_id)?
                    .context("繰り返しルールが見つかりません")?;
                crate::db::update_recurrence(
                    db,
                    recurrence_id,
                    &rec.title,
                    &rec.category_id,
                    rec.duration_min,
                    rec.fixed_start,
                    pattern,
                    pattern_data.as_deref(),
                    &rec.start_date,
                    end_date.as_deref(),
                )
            })?;
            format!("繰り返しを更新しました{}", future_tasks_text(&tasks))
        } else {
            crate::db::create_recurrence_from_task(
                &mut self.db,
                form.task_id,
                pattern,
                pattern_data.as_deref(),
                end_date.as_deref(),
            )?;
            "繰り返しを設定しました".to_string()
        };
        self.refresh_tasks()?;
        self.refresh_recurrences()?;

        if let Some(idx) = self
            .cursor_tasks()
            .iter()
            .position(|task| task.id == form.task_id)
        {
            self.row_cursor = idx;
            self.preferred_row = idx;
        }

        Ok(done)
    }

    fn submit_task_form(&mut self, form: &TaskFormState) -> anyhow::Result<()> {
        let title = form.title.trim();
        if title.is_empty() {
            bail!("タイトルを入力してください");
        }

        let duration_min: i32 = form
            .duration_input
            .parse()
            .context("見積もり時間は数値で入力してください")?;

        if duration_min <= 0 || duration_min % 15 != 0 {
            bail!("見積もり時間は15分単位で入力してください");
        }

        let category = self
            .categories
            .get(form.category_idx)
            .context("カテゴリが見つかりません")?;
        let deadline = self.resolve_deadline_for_submit(form)?;

        match (form.target, form.mode) {
            (FormTarget::Schedule, FormMode::Add) => {
                let command = AddScheduledTaskCommand::new(
                    self.cursor_date().to_string(),
                    title.to_string(),
                    category.id.clone(),
                    duration_min,
                    form.fixed_start,
                    deadline.clone(),
                );
                self.run_command(Box::new(command))?;
                if !self.cursor_tasks().is_empty() {
                    self.row_cursor = self.cursor_tasks().len() - 1;
                    self.preferred_row = self.row_cursor;
                }
            }
            (FormTarget::Schedule, FormMode::Edit) => {
                let task_id = form.task_id.context("編集対象タスクが不正です")?;
                let command = EditScheduledTaskCommand::new(
                    task_id,
                    title.to_string(),
                    category.id.clone(),
                    duration_min,
                    form.fixed_start,
                    deadline.clone(),
                );
                self.run_command(Box::new(command))?;
                if let Some(idx) = self
                    .cursor_tasks()
                    .iter()
                    .position(|task| task.id == task_id)
                {
                    self.row_cursor = idx;
                    self.preferred_row = self.row_cursor;
                }
            }
            (FormTarget::Backlog, FormMode::Add) => {
                let command = AddBacklogCommand::new(
                    title.to_string(),
                    category.id.clone(),
                    duration_min,
                    deadline.clone(),
                );
                self.run_command(Box::new(command))?;
                // After partitioning, manual tasks come first, so a new manual task is at
                // manual_count-1. The last index (backlog_tasks.len()-1) could be a
                // collapsed GitHub row.
                let manual_count = self.backlog_manual_count();
                if manual_count > 0 {
                    self.backlog_cursor = manual_count - 1;
                    self.backlog_header_focused = false;
                }
            }
            (FormTarget::Backlog, FormMode::Edit) => {
                let task_id = form.task_id.context("編集対象タスクが不正です")?;
                let command = UpdateBacklogCommand::new(
                    task_id,
                    title.to_string(),
                    category.id.clone(),
                    duration_min,
                    deadline,
                );
                self.run_command(Box::new(command))?;
                if let Some(idx) = self
                    .backlog_tasks
                    .iter()
                    .position(|task| task.id == task_id)
                {
                    self.backlog_cursor = idx;
                }
            }
        }

        Ok(())
    }

    fn adjust_duration(form: &mut TaskFormState, delta: i32) {
        let current: i32 = form.duration_input.parse().unwrap_or(0);
        let new_val = (current + delta).clamp(15, 1440);
        form.duration_input = new_val.to_string();
    }

    fn adjust_fixed_start(&self, form: &mut TaskFormState, delta: i32) {
        let base = form
            .fixed_start
            .unwrap_or_else(|| self.default_fixed_start());
        let next = normalize_fixed_start_time(base + delta);
        form.fixed_start = Some(next);
    }

    fn default_fixed_start(&self) -> i32 {
        if self.cursor_tasks().is_empty() {
            return round_up_to_next_15_minutes(current_minutes());
        }

        let mut current_min = 0;
        for task in self.cursor_tasks() {
            let start = match task.fixed_start {
                Some(fixed_start) => normalize_schedule_fixed_start(fixed_start, current_min),
                None => current_min,
            };
            current_min = start + task.duration_min;
        }

        normalize_fixed_start_time(current_min)
    }

    fn open_add_task_form(&mut self, target: FormTarget) {
        if self.categories.is_empty() {
            self.status_message = Some("カテゴリが未定義です".to_string());
            return;
        }

        let default_title = self.categories[0].name.clone();

        self.input_mode = InputMode::TaskForm(TaskFormState {
            target,
            mode: FormMode::Add,
            task_id: None,
            title: default_title,
            is_title_custom: false,
            category_idx: 0,
            duration_input: "60".to_string(),
            fixed_start: None,
            deadline: None,
            deadline_input: String::new(),
            field: FormField::Category,
        });
    }

    fn open_edit_task_form(&mut self, target: FormTarget) {
        if self.categories.is_empty() {
            self.status_message = Some("カテゴリが未定義です".to_string());
            return;
        }

        let source = match target {
            FormTarget::Schedule => self.selected_task().cloned(),
            FormTarget::Backlog => self.selected_backlog_task().cloned(),
        };
        let Some(task) = source else {
            return;
        };
        let task = match self.reload_task(task.id) {
            Ok(task) => task,
            Err(err) => {
                self.status_message = Some(err.to_string());
                return;
            }
        };

        let mut category_idx = 0;
        let mut is_title_custom = true;
        if let Some((idx, category)) = self
            .categories
            .iter()
            .enumerate()
            .find(|(_, cat)| cat.id == task.category_id)
        {
            category_idx = idx;
            is_title_custom = task.title != category.name;
        }

        self.input_mode = InputMode::TaskForm(TaskFormState {
            target,
            mode: FormMode::Edit,
            task_id: Some(task.id),
            title: task.title,
            is_title_custom,
            category_idx,
            duration_input: task.duration_min.to_string(),
            fixed_start: if target == FormTarget::Schedule {
                task.fixed_start
            } else {
                None
            },
            deadline: task.deadline,
            deadline_input: String::new(),
            field: FormField::Category,
        });
    }

    fn open_recurrence_form(&mut self) {
        let Some(task) = self.selected_task() else {
            return;
        };

        let task_id = task.id;
        let task_date = task.date.clone();

        if let Some(recurrence_id) = task.recurrence_id {
            // Edit mode: prefill from the existing rule
            let Some(rec) = self
                .recurrences
                .iter()
                .find(|r| r.id == recurrence_id)
                .cloned()
            else {
                self.status_message = Some("繰り返しルールが見つかりません".to_string());
                return;
            };
            let pattern_idx = match rec.pattern.as_str() {
                "daily" => 0,
                "weekly" => 1,
                "monthly" => 2,
                _ => 0,
            };
            let pd_parsed = rec
                .pattern_data
                .as_deref()
                .and_then(|d| serde_json::from_str::<crate::model::PatternData>(d).ok())
                .unwrap_or_default();
            let days = pd_parsed.days.clone().unwrap_or_default();
            let setpos = pd_parsed.setpos;
            let interval_input = pd_parsed
                .interval
                .filter(|n| *n != 1)
                .map(|n| n.to_string())
                .unwrap_or_default();
            // With monthly + setpos, days holds one weekday number. Without setpos it holds days of the month.
            let (weekly_days, monthly_days, monthly_weekday) = match rec.pattern.as_str() {
                "weekly" => (days, Vec::new(), 1),
                "monthly" if setpos.is_some() => {
                    let wd = days.first().copied().unwrap_or(1).clamp(1, 7);
                    (Vec::new(), Vec::new(), wd)
                }
                "monthly" => (Vec::new(), days, 1),
                _ => (Vec::new(), Vec::new(), 1),
            };
            let day_cursor = weekly_days
                .first()
                .map(|d| (*d as usize).saturating_sub(1))
                .unwrap_or(0);

            self.input_mode = InputMode::RecurrenceForm(RecurrenceFormState {
                task_id,
                task_date,
                pattern: rec.pattern.clone(),
                pattern_idx,
                weekly_days,
                monthly_days,
                interval_input,
                setpos,
                monthly_weekday,
                end_date: rec.end_date.clone(),
                end_date_input: String::new(),
                field: RecurrenceFormField::Pattern,
                editing_recurrence_id: Some(recurrence_id),
                day_cursor,
            });
        } else {
            // New rule. Switching to weekly/monthly fills in defaults.
            self.input_mode = InputMode::RecurrenceForm(RecurrenceFormState {
                task_id,
                task_date,
                pattern: "daily".to_string(),
                pattern_idx: 0,
                weekly_days: Vec::new(),
                monthly_days: Vec::new(),
                interval_input: String::new(),
                setpos: None,
                monthly_weekday: 1,
                end_date: None,
                end_date_input: String::new(),
                field: RecurrenceFormField::Pattern,
                editing_recurrence_id: None,
                day_cursor: 0,
            });
        }
    }

    fn open_delete_confirm(&mut self) {
        let Some(task) = self.selected_task() else {
            return;
        };

        let task_id = task.id;
        let title = task.title.clone();
        let recurrence_id = task.recurrence_id;

        if let Some(recurrence_id) = recurrence_id {
            self.input_mode = InputMode::ConfirmDeleteRecurrence {
                task_id,
                recurrence_id,
                title,
                choice: DeleteChoice::ThisDayOnly,
            };
        } else {
            self.input_mode = InputMode::ConfirmDelete { task_id, title };
        }
    }

    fn select_next_category(&self, form: &mut TaskFormState) {
        if self.categories.is_empty() {
            return;
        }
        form.category_idx = (form.category_idx + 1) % self.categories.len();
    }

    fn select_prev_category(&self, form: &mut TaskFormState) {
        if self.categories.is_empty() {
            return;
        }
        if form.category_idx == 0 {
            form.category_idx = self.categories.len() - 1;
        } else {
            form.category_idx -= 1;
        }
    }

    fn sync_title_with_selected_category(&self, form: &mut TaskFormState) {
        if let Some(category) = self.categories.get(form.category_idx) {
            form.title = category.name.clone();
        }
    }

    fn resolve_deadline_for_submit(&self, form: &TaskFormState) -> anyhow::Result<Option<String>> {
        if form.deadline_input.is_empty() {
            return Ok(form.deadline.clone());
        }

        if form.deadline_input.chars().all(|c| c.is_ascii_digit()) {
            let today = Local::now().date_naive();
            return Ok(Some(parse_absolute_deadline(&form.deadline_input, today)?));
        }

        bail!("期限入力が不正です（MMDD / MMDDhh / Nd/Nw/Nm）");
    }

    fn try_resolve_absolute_deadline_input(&mut self, form: &mut TaskFormState) {
        if form.deadline_input.len() != 4 && form.deadline_input.len() != 6 {
            if !form.deadline_input.is_empty() {
                self.status_message = None;
            }
            return;
        }

        if !form.deadline_input.chars().all(|c| c.is_ascii_digit()) {
            self.status_message = Some("期限は数字で入力してください".to_string());
            return;
        }

        match parse_absolute_deadline(&form.deadline_input, Local::now().date_naive()) {
            Ok(value) => {
                form.deadline = Some(value);
                if form.deadline_input.len() == 6 {
                    form.deadline_input.clear();
                }
                self.status_message = None;
            }
            Err(err) => {
                self.status_message = Some(err.to_string());
            }
        }
    }

    fn apply_relative_deadline_input(
        &mut self,
        form: &mut TaskFormState,
        unit: char,
    ) -> anyhow::Result<()> {
        let raw = form.deadline_input.trim();
        if raw.is_empty() {
            bail!("期限の相対指定は数字の後に d/w/m を入力してください");
        }
        if !raw.chars().all(|c| c.is_ascii_digit()) {
            bail!("期限の相対指定は数字のみ使用できます");
        }
        let amount: i64 = raw.parse().context("期限の相対指定が不正です")?;
        if amount <= 0 {
            bail!("期限の相対指定は1以上を入力してください");
        }

        let base = Local::now().date_naive();
        let next = match unit {
            'd' => base + Duration::days(amount),
            'w' => base + Duration::days(amount * 7),
            'm' => base
                .checked_add_months(Months::new(amount as u32))
                .context("期限の月指定が不正です")?,
            _ => bail!("未対応の期限単位です"),
        };

        form.deadline = Some(next.format("%Y-%m-%d").to_string());
        form.deadline_input.clear();
        Ok(())
    }

    fn shift_deadline(&mut self, form: &mut TaskFormState, delta_days: i64) {
        if !form.deadline_input.is_empty() {
            self.try_resolve_absolute_deadline_input(form);
            form.deadline_input.clear();
        }

        let current = form
            .deadline
            .as_deref()
            .and_then(parse_deadline_date_time)
            .unwrap_or((Local::now().date_naive(), None));

        let shifted = current.0 + Duration::days(delta_days);
        let new_deadline = match current.1 {
            Some(time) => format!("{} {}", shifted.format("%Y-%m-%d"), time),
            None => shifted.format("%Y-%m-%d").to_string(),
        };
        form.deadline = Some(new_deadline);
        self.status_message = None;
    }

    fn set_recurrence_pattern(&self, form: &mut RecurrenceFormState, pattern_idx: usize) {
        form.pattern_idx = pattern_idx.min(2);
        form.pattern = match form.pattern_idx {
            0 => "daily",
            1 => "weekly",
            2 => "monthly",
            _ => "daily",
        }
        .to_string();

        match form.pattern.as_str() {
            "daily" => {}
            "weekly" => {
                if form.weekly_days.is_empty()
                    && let Ok(date) = NaiveDate::parse_from_str(&form.task_date, "%Y-%m-%d")
                {
                    let weekday = date.weekday().number_from_monday() as u8;
                    form.weekly_days = vec![weekday];
                    form.day_cursor = (weekday - 1) as usize;
                }
            }
            "monthly" => {
                if form.monthly_days.is_empty()
                    && let Ok(date) = NaiveDate::parse_from_str(&form.task_date, "%Y-%m-%d")
                {
                    form.monthly_days = vec![date.day() as u8];
                }
            }
            _ => {}
        }
    }

    fn resolve_recurrence_end_date_for_submit(
        &self,
        form: &RecurrenceFormState,
    ) -> anyhow::Result<Option<String>> {
        if form.end_date_input.is_empty() {
            return Ok(form.end_date.clone());
        }
        Ok(Some(parse_recurrence_end_date(&form.end_date_input)?))
    }

    fn try_resolve_recurrence_end_date_input(&mut self, form: &mut RecurrenceFormState) {
        if form.end_date_input.is_empty() {
            self.status_message = None;
            form.end_date = None;
            return;
        }

        match parse_recurrence_end_date(&form.end_date_input) {
            Ok(value) => {
                form.end_date = Some(value);
                self.status_message = None;
            }
            Err(err) => {
                if form.end_date_input.len() == 8 || form.end_date_input.len() == 10 {
                    self.status_message = Some(err.to_string());
                } else {
                    self.status_message = None;
                }
            }
        }
    }

    fn shift_recurrence_end_date(&mut self, form: &mut RecurrenceFormState, delta_days: i64) {
        if !form.end_date_input.is_empty() {
            self.try_resolve_recurrence_end_date_input(form);
            form.end_date_input.clear();
        }

        let base = form
            .end_date
            .as_deref()
            .and_then(|raw| NaiveDate::parse_from_str(raw, "%Y-%m-%d").ok())
            .unwrap_or_else(|| Local::now().date_naive());
        let shifted = base + Duration::days(delta_days);
        form.end_date = Some(shifted.format("%Y-%m-%d").to_string());
        self.status_message = None;
    }

    fn selected_backlog_task(&self) -> Option<&Task> {
        if self.backlog_header_focused {
            return None;
        }
        self.backlog_tasks.get(self.backlog_cursor)
    }

    /// Stable partition, so each section keeps its deadline order.
    pub(crate) fn partition_backlog_manual_first(&mut self) {
        partition_manual_first(&mut self.backlog_tasks);
    }

    pub fn backlog_manual_count(&self) -> usize {
        self.backlog_tasks
            .iter()
            .filter(|t| !is_github_task(t))
            .count()
    }

    pub fn backlog_github_count(&self) -> usize {
        self.backlog_tasks
            .iter()
            .filter(|t| is_github_task(t))
            .count()
    }

    pub fn has_backlog_github_section(&self) -> bool {
        self.backlog_github_count() > 0
    }

    fn move_selected_task_to_backlog(&mut self) -> anyhow::Result<()> {
        let Some(task) = self.selected_task().cloned() else {
            return Ok(());
        };
        let command = MoveToBacklogCommand::new(task.id);
        self.run_command(Box::new(command))
    }

    fn insert_backlog_to_schedule_end(&mut self) -> anyhow::Result<()> {
        let Some(task) = self.selected_backlog_task().cloned() else {
            return Ok(());
        };
        let command = InsertFromBacklogCommand::new(task.id, self.cursor_date().to_string(), None);
        self.run_command(Box::new(command))
    }

    fn insert_backlog_to_schedule_at_cursor(
        &mut self,
        backlog_cursor: usize,
    ) -> anyhow::Result<()> {
        let Some(task) = self.backlog_tasks.get(backlog_cursor).cloned() else {
            return Ok(());
        };
        let insert_at = self.row_cursor.min(self.cursor_tasks().len());
        let command =
            InsertFromBacklogCommand::new(task.id, self.cursor_date().to_string(), Some(insert_at));
        self.run_command(Box::new(command))
    }

    fn delete_selected_backlog(&mut self) -> anyhow::Result<()> {
        let Some(task) = self.selected_backlog_task() else {
            return Ok(());
        };
        self.run_command(Box::new(DeleteBacklogCommand::new(task.id)))
    }

    fn move_task_down(&mut self) -> anyhow::Result<()> {
        if self.cursor_tasks().is_empty() || self.row_cursor >= self.cursor_tasks().len() - 1 {
            return Ok(());
        }

        let id1 = self.cursor_tasks()[self.row_cursor].id;
        let id2 = self.cursor_tasks()[self.row_cursor + 1].id;
        self.run_command(Box::new(ReorderTaskCommand::new(id1, id2)))?;
        self.row_cursor = (self.row_cursor + 1).min(self.cursor_tasks().len().saturating_sub(1));
        self.preferred_row = self.row_cursor;

        Ok(())
    }

    fn move_task_up(&mut self) -> anyhow::Result<()> {
        if self.cursor_tasks().is_empty() || self.row_cursor == 0 {
            return Ok(());
        }

        let id1 = self.cursor_tasks()[self.row_cursor].id;
        let id2 = self.cursor_tasks()[self.row_cursor - 1].id;
        self.run_command(Box::new(ReorderTaskCommand::new(id1, id2)))?;
        self.row_cursor = self.row_cursor.saturating_sub(1);
        self.preferred_row = self.row_cursor;

        Ok(())
    }

    fn toggle_actual_for_selected(&mut self) -> anyhow::Result<()> {
        let Some(id) = self.selected_task().map(|t| t.id) else {
            return Ok(());
        };
        let task = self.reload_task(id)?;

        let now_min = current_minutes();
        self.run_command(Box::new(ToggleActualCommand::new(&task, now_min)))?;

        Ok(())
    }

    /// The task as it is now: another process may have changed it since it was displayed.
    fn reload_task(&mut self, id: i64) -> anyhow::Result<Task> {
        self.db.refresh()?;
        if let Some(task) = crate::db::load_task_by_id(&self.db, id)? {
            return Ok(task);
        }
        self.refresh_tasks()?;
        bail!("このタスクは既に削除されています")
    }

    fn run_command(&mut self, command: Box<dyn Command>) -> anyhow::Result<()> {
        self.undo_manager.execute_command(&mut self.db, command)?;
        self.refresh_tasks()?;
        Ok(())
    }

    /// Deletes a rule along with its unchanged future tasks and returns the message to show.
    fn delete_recurrence(&mut self, id: i64, title: &str) -> anyhow::Result<String> {
        let (command, tasks) = DeleteRecurrenceCommand::run(&mut self.db, id)?;
        self.undo_manager.record(Box::new(command));
        self.refresh_tasks()?;
        Ok(format!(
            "繰り返しルールを削除: {title}{}",
            future_tasks_text(&tasks)
        ))
    }

    fn undo(&mut self) -> anyhow::Result<()> {
        if self.undo_manager.undo(&mut self.db)? {
            self.refresh_tasks()?;
            return Ok(());
        }
        // TODO: optionally fall back to the database's session undo when the app's
        // undo stack is empty. Disabled for now because its granularity differs from
        // the app's undo commands.
        // let result = self.db.undo(UndoOptions::default())?;
        // if result.undone_ops > 0 { self.refresh_tasks()?; }
        self.status_message = Some("戻す操作がありません".into());
        Ok(())
    }

    fn redo(&mut self) -> anyhow::Result<()> {
        if self.undo_manager.redo(&mut self.db)? {
            self.refresh_tasks()?;
        }
        Ok(())
    }

    /// Reads what other processes have written and rebuilds the displayed lists.
    fn refresh_tasks(&mut self) -> anyhow::Result<()> {
        self.db.refresh()?;
        let start = NaiveDate::parse_from_str(&self.view_start_date, "%Y-%m-%d")
            .with_context(|| format!("日付形式が不正です: {}", self.view_start_date))?;
        self.day_tasks.clear();
        for i in 0..self.view_days {
            let date = (start + Duration::days(i as i64))
                .format("%Y-%m-%d")
                .to_string();
            let tasks = crate::db::load_tasks(&mut self.db, &date)?;
            self.day_tasks.push((date, tasks));
        }
        self.backlog_tasks = crate::db::load_backlog_tasks(&self.db)?;
        self.partition_backlog_manual_first();
        self.refresh_recurrences()?;
        self.clamp_cursors();
        self.refresh_reports()?;

        Ok(())
    }

    fn refresh_recurrences(&mut self) -> anyhow::Result<()> {
        self.recurrences = crate::db::load_recurrences(&self.db)?;
        self.recurrence_cursor = self
            .recurrence_cursor
            .min(self.recurrences.len().saturating_sub(1));
        Ok(())
    }

    fn refresh_reports(&mut self) -> anyhow::Result<()> {
        if self.day_tasks.is_empty() {
            self.category_reports.clear();
            self.title_reports.clear();
            return Ok(());
        }
        let date = self.cursor_date().to_string();
        self.category_reports = crate::db::report_by_category(&self.db, &date)?;
        self.title_reports = crate::db::report_by_title(&self.db, &date)?;
        Ok(())
    }

    fn set_view_days(&mut self, n: usize) -> anyhow::Result<()> {
        if !(1..=9).contains(&n) {
            bail!("表示日数は1-9で指定してください");
        }
        let cursor_date = self.cursor_date().to_string();
        self.view_days = n;
        let cursor = NaiveDate::parse_from_str(&cursor_date, "%Y-%m-%d")
            .with_context(|| format!("日付形式が不正です: {cursor_date}"))?;
        let offset = (n / 2) as i64;
        let start = cursor - Duration::days(offset);
        self.view_start_date = start.format("%Y-%m-%d").to_string();
        self.col_cursor = offset as usize;
        self.refresh_tasks()?;
        Ok(())
    }

    fn selected_task(&self) -> Option<&Task> {
        self.cursor_tasks().get(self.row_cursor)
    }

    fn move_column_left(&mut self) -> anyhow::Result<()> {
        if self.col_cursor > 0 {
            self.col_cursor -= 1;
            self.restore_row_from_preferred();
            self.refresh_reports()?;
        } else {
            let start = NaiveDate::parse_from_str(&self.view_start_date, "%Y-%m-%d")
                .with_context(|| format!("日付形式が不正です: {}", self.view_start_date))?;
            self.view_start_date = (start - Duration::days(1)).format("%Y-%m-%d").to_string();
            self.refresh_tasks()?;
            self.col_cursor = 0;
        }
        Ok(())
    }

    fn move_column_right(&mut self) -> anyhow::Result<()> {
        let last_col = self.view_days.saturating_sub(1);
        if self.col_cursor < last_col {
            self.col_cursor += 1;
            self.restore_row_from_preferred();
            self.refresh_reports()?;
        } else {
            let start = NaiveDate::parse_from_str(&self.view_start_date, "%Y-%m-%d")
                .with_context(|| format!("日付形式が不正です: {}", self.view_start_date))?;
            self.view_start_date = (start + Duration::days(1)).format("%Y-%m-%d").to_string();
            self.refresh_tasks()?;
            self.col_cursor = last_col;
        }
        Ok(())
    }

    fn clamp_cursors(&mut self) {
        if self.day_tasks.is_empty() {
            self.col_cursor = 0;
            self.row_cursor = 0;
            self.preferred_row = 0;
        } else {
            if self.col_cursor >= self.day_tasks.len() {
                self.col_cursor = self.day_tasks.len() - 1;
            }
            self.restore_row_from_preferred();
        }

        if self.backlog_tasks.is_empty() {
            self.backlog_cursor = 0;
            self.backlog_header_focused = false;
        } else if self.backlog_cursor >= self.backlog_tasks.len() {
            self.backlog_cursor = self.backlog_tasks.len() - 1;
        }
        // While collapsed, move the cursor off a GitHub task.
        let manual_count = self.backlog_manual_count();
        if !self.backlog_github_expanded
            && !self.backlog_header_focused
            && self.backlog_cursor >= manual_count
            && self.backlog_tasks.len() > manual_count
        {
            if manual_count > 0 {
                self.backlog_cursor = manual_count - 1;
            } else {
                self.backlog_header_focused = true;
                self.backlog_cursor = 0;
            }
        }
        // The GitHub section is gone but the header has focus: move to the last manual task.
        if self.backlog_header_focused && !self.has_backlog_github_section() {
            self.backlog_header_focused = false;
            self.backlog_cursor = manual_count.saturating_sub(1);
        }

        if self.recurrences.is_empty() {
            self.recurrence_cursor = 0;
        } else if self.recurrence_cursor >= self.recurrences.len() {
            self.recurrence_cursor = self.recurrences.len() - 1;
        }
    }

    fn restore_row_from_preferred(&mut self) {
        let task_len = self.cursor_tasks().len();
        self.row_cursor = if task_len == 0 {
            0
        } else {
            self.preferred_row.min(task_len - 1)
        };
    }

    pub fn cursor_date(&self) -> &str {
        self.day_tasks
            .get(self.col_cursor)
            .map(|(date, _)| date.as_str())
            .unwrap_or(self.view_start_date.as_str())
    }

    pub fn cursor_tasks(&self) -> &[Task] {
        self.day_tasks
            .get(self.col_cursor)
            .map(|(_, tasks)| tasks.as_slice())
            .unwrap_or(&[])
    }

    /// Minutes left in the day after all tasks of the cursor column.
    pub fn remaining_minutes(&self) -> i32 {
        let used_minutes: i64 = self
            .cursor_tasks()
            .iter()
            .map(|t| i64::from(t.duration_min))
            .sum();
        let remaining = i64::from(DAY_MINUTES) - used_minutes;
        remaining.clamp(i32::MIN as i64, i32::MAX as i64) as i32
    }

    pub fn is_today(&self) -> bool {
        self.cursor_date() == Local::now().format("%Y-%m-%d").to_string()
    }

    pub fn undo_count(&self) -> usize {
        self.undo_manager.undo_len()
    }

    pub fn redo_count(&self) -> usize {
        self.undo_manager.redo_len()
    }

    pub fn backlog_select_cursor(&self) -> Option<usize> {
        match &self.input_mode {
            InputMode::BacklogSelect { cursor } => Some(*cursor),
            _ => None,
        }
    }
}

struct AddScheduledTaskCommand {
    date: String,
    title: String,
    category_id: String,
    duration_min: i32,
    fixed_start: Option<i32>,
    deadline: Option<String>,
    inserted_id: Option<i64>,
}

impl AddScheduledTaskCommand {
    fn new(
        date: String,
        title: String,
        category_id: String,
        duration_min: i32,
        fixed_start: Option<i32>,
        deadline: Option<String>,
    ) -> Self {
        Self {
            date,
            title,
            category_id,
            duration_min,
            fixed_start,
            deadline,
            inserted_id: None,
        }
    }
}

impl Command for AddScheduledTaskCommand {
    fn execute(&mut self, db: &mut Database) -> anyhow::Result<()> {
        let id = crate::db::insert_task_with_deadline(
            db,
            &self.date,
            &self.title,
            &self.category_id,
            self.duration_min,
            self.fixed_start,
            self.deadline.as_deref(),
        )?;
        self.inserted_id = Some(id);
        Ok(())
    }

    fn undo(&mut self, db: &mut Database) -> anyhow::Result<()> {
        if let Some(id) = self.inserted_id {
            crate::db::delete_task(db, id)?;
        }
        Ok(())
    }

    fn redo(&mut self, db: &mut Database) -> anyhow::Result<()> {
        self.execute(db)
    }
}

struct EditScheduledTaskCommand {
    task_id: i64,
    title: String,
    category_id: String,
    duration_min: i32,
    fixed_start: Option<i32>,
    deadline: Option<String>,
    before: Option<Task>,
    after: Option<Task>,
}

impl EditScheduledTaskCommand {
    fn new(
        task_id: i64,
        title: String,
        category_id: String,
        duration_min: i32,
        fixed_start: Option<i32>,
        deadline: Option<String>,
    ) -> Self {
        Self {
            task_id,
            title,
            category_id,
            duration_min,
            fixed_start,
            deadline,
            before: None,
            after: None,
        }
    }
}

impl Command for EditScheduledTaskCommand {
    fn execute(&mut self, db: &mut Database) -> anyhow::Result<()> {
        let before = crate::db::load_task_by_id(db, self.task_id)?
            .context("編集対象タスクが見つかりません")?;
        crate::db::update_task_with_deadline(
            db,
            self.task_id,
            &self.title,
            &self.category_id,
            self.duration_min,
            self.fixed_start,
            self.deadline.as_deref(),
        )?;
        let after = crate::db::load_task_by_id(db, self.task_id)?
            .context("編集後のタスク状態を取得できませんでした")?;
        self.before = Some(before);
        self.after = Some(after);
        Ok(())
    }

    fn undo(&mut self, db: &mut Database) -> anyhow::Result<()> {
        let before = self.before.as_ref().context("Undo対象がありません")?;
        crate::db::update_task_with_deadline(
            db,
            before.id,
            &before.title,
            &before.category_id,
            before.duration_min,
            before.fixed_start,
            before.deadline.as_deref(),
        )?;
        Ok(())
    }

    fn redo(&mut self, db: &mut Database) -> anyhow::Result<()> {
        let after = self.after.as_ref().context("Redo対象がありません")?;
        crate::db::update_task_with_deadline(
            db,
            after.id,
            &after.title,
            &after.category_id,
            after.duration_min,
            after.fixed_start,
            after.deadline.as_deref(),
        )?;
        Ok(())
    }
}

struct MoveToBacklogCommand {
    task_id: i64,
    from_date: Option<String>,
    from_sort: Option<i32>,
}

impl MoveToBacklogCommand {
    fn new(task_id: i64) -> Self {
        Self {
            task_id,
            from_date: None,
            from_sort: None,
        }
    }
}

impl Command for MoveToBacklogCommand {
    fn execute(&mut self, db: &mut Database) -> anyhow::Result<()> {
        if self.from_date.is_none() || self.from_sort.is_none() {
            let Some((date, sort_order, is_backlog)) =
                crate::db::load_task_position(db, self.task_id)?
            else {
                return Ok(());
            };
            if is_backlog {
                return Ok(());
            }
            self.from_date = Some(date);
            self.from_sort = Some(sort_order);
        }

        crate::db::set_backlog_flag(db, self.task_id, true)?;
        Ok(())
    }

    fn undo(&mut self, db: &mut Database) -> anyhow::Result<()> {
        let date = self.from_date.as_deref().context("元の日付がありません")?;
        let sort = self.from_sort.context("元の順序がありません")?;
        crate::db::restore_task_to_schedule(db, self.task_id, date, sort)?;
        Ok(())
    }

    fn redo(&mut self, db: &mut Database) -> anyhow::Result<()> {
        crate::db::set_backlog_flag(db, self.task_id, true)?;
        Ok(())
    }
}

struct InsertFromBacklogCommand {
    task_id: i64,
    target_date: String,
    target_index: Option<usize>,
    source_backlog_sort: Option<i32>,
    source_recurrence: Option<i64>,
    inserted_sort: Option<i32>,
}

impl InsertFromBacklogCommand {
    fn new(task_id: i64, target_date: String, target_index: Option<usize>) -> Self {
        Self {
            task_id,
            target_date,
            target_index,
            source_backlog_sort: None,
            source_recurrence: None,
            inserted_sort: None,
        }
    }
}

impl Command for InsertFromBacklogCommand {
    fn execute(&mut self, db: &mut Database) -> anyhow::Result<()> {
        if self.source_backlog_sort.is_none() {
            let Some(task) = crate::db::load_task_by_id(db, self.task_id)? else {
                return Ok(());
            };
            if !task.is_backlog {
                return Ok(());
            }
            self.source_backlog_sort = Some(task.sort_order);
            self.source_recurrence = task.recurrence_id;
        }

        if let Some(index) = self.target_index {
            crate::db::insert_backlog_task_at(db, self.task_id, &self.target_date, index)?;
        } else {
            crate::db::append_backlog_task(db, self.task_id, &self.target_date)?;
        }

        if let Some((_, sort_order, _)) = crate::db::load_task_position(db, self.task_id)? {
            self.inserted_sort = Some(sort_order);
        }
        Ok(())
    }

    fn undo(&mut self, db: &mut Database) -> anyhow::Result<()> {
        let sort = self
            .source_backlog_sort
            .context("元のバックログ順序がありません")?;
        crate::db::restore_task_to_backlog(db, self.task_id, sort, self.source_recurrence)?;
        Ok(())
    }

    fn redo(&mut self, db: &mut Database) -> anyhow::Result<()> {
        if let Some(sort) = self.inserted_sort {
            crate::db::insert_backlog_task_at(db, self.task_id, &self.target_date, sort as usize)?;
        } else if let Some(index) = self.target_index {
            crate::db::insert_backlog_task_at(db, self.task_id, &self.target_date, index)?;
        } else {
            crate::db::append_backlog_task(db, self.task_id, &self.target_date)?;
        }
        Ok(())
    }
}

struct AddBacklogCommand {
    title: String,
    category_id: String,
    duration_min: i32,
    deadline: Option<String>,
    inserted_id: Option<i64>,
}

impl AddBacklogCommand {
    fn new(
        title: String,
        category_id: String,
        duration_min: i32,
        deadline: Option<String>,
    ) -> Self {
        Self {
            title,
            category_id,
            duration_min,
            deadline,
            inserted_id: None,
        }
    }
}

impl Command for AddBacklogCommand {
    fn execute(&mut self, db: &mut Database) -> anyhow::Result<()> {
        let id = crate::db::insert_backlog_task(
            db,
            &self.title,
            &self.category_id,
            self.duration_min,
            self.deadline.as_deref(),
        )?;
        self.inserted_id = Some(id);
        Ok(())
    }

    fn undo(&mut self, db: &mut Database) -> anyhow::Result<()> {
        if let Some(id) = self.inserted_id {
            crate::db::delete_task(db, id)?;
        }
        Ok(())
    }

    fn redo(&mut self, db: &mut Database) -> anyhow::Result<()> {
        self.execute(db)
    }
}

struct UpdateBacklogCommand {
    task_id: i64,
    title: String,
    category_id: String,
    duration_min: i32,
    deadline: Option<String>,
    before: Option<Task>,
    after: Option<Task>,
}

impl UpdateBacklogCommand {
    fn new(
        task_id: i64,
        title: String,
        category_id: String,
        duration_min: i32,
        deadline: Option<String>,
    ) -> Self {
        Self {
            task_id,
            title,
            category_id,
            duration_min,
            deadline,
            before: None,
            after: None,
        }
    }
}

impl Command for UpdateBacklogCommand {
    fn execute(&mut self, db: &mut Database) -> anyhow::Result<()> {
        let before = crate::db::load_task_by_id(db, self.task_id)?
            .context("編集対象バックログが見つかりません")?;
        crate::db::update_task_with_deadline(
            db,
            self.task_id,
            &self.title,
            &self.category_id,
            self.duration_min,
            None,
            self.deadline.as_deref(),
        )?;
        let after = crate::db::load_task_by_id(db, self.task_id)?
            .context("編集後のバックログ状態を取得できませんでした")?;
        self.before = Some(before);
        self.after = Some(after);
        Ok(())
    }

    fn undo(&mut self, db: &mut Database) -> anyhow::Result<()> {
        let before = self.before.as_ref().context("Undo対象がありません")?;
        crate::db::update_task_with_deadline(
            db,
            before.id,
            &before.title,
            &before.category_id,
            before.duration_min,
            None,
            before.deadline.as_deref(),
        )?;
        Ok(())
    }

    fn redo(&mut self, db: &mut Database) -> anyhow::Result<()> {
        let after = self.after.as_ref().context("Redo対象がありません")?;
        crate::db::update_task_with_deadline(
            db,
            after.id,
            &after.title,
            &after.category_id,
            after.duration_min,
            None,
            after.deadline.as_deref(),
        )?;
        Ok(())
    }
}

struct DeleteBacklogCommand {
    task_id: i64,
    backup: Option<(String, String, i32, Option<String>)>,
    restored_id: Option<i64>,
}

impl DeleteBacklogCommand {
    fn new(task_id: i64) -> Self {
        Self {
            task_id,
            backup: None,
            restored_id: None,
        }
    }
}

impl Command for DeleteBacklogCommand {
    fn execute(&mut self, db: &mut Database) -> anyhow::Result<()> {
        let current_id = self.restored_id.unwrap_or(self.task_id);
        let Some(task) = crate::db::load_task_by_id(db, current_id)? else {
            return Ok(());
        };
        if self.backup.is_none() {
            self.backup = Some((
                task.title.clone(),
                task.category_id.clone(),
                task.duration_min,
                task.deadline.clone(),
            ));
        }
        crate::db::delete_task(db, current_id)?;
        self.restored_id = None;
        Ok(())
    }

    fn undo(&mut self, db: &mut Database) -> anyhow::Result<()> {
        let (title, category_id, duration_min, deadline) =
            self.backup.as_ref().context("Undo対象がありません")?;
        let id = crate::db::insert_backlog_task(
            db,
            title,
            category_id,
            *duration_min,
            deadline.as_deref(),
        )?;
        self.restored_id = Some(id);
        Ok(())
    }

    fn redo(&mut self, db: &mut Database) -> anyhow::Result<()> {
        self.execute(db)
    }
}

/// What happened to the tasks of a changed or deleted rule, for the status line.
fn future_tasks_text(tasks: &crate::recurrence::FutureTasks) -> String {
    let counts: Vec<String> = [
        ("変更", tasks.updated),
        ("追加", tasks.added),
        ("削除", tasks.removed),
    ]
    .iter()
    .filter(|(_, n)| *n > 0)
    .map(|(name, n)| format!("{name}{n}件"))
    .collect();
    let mut text = String::new();
    if !counts.is_empty() {
        text += &format!("(明日以降のタスク: {})", counts.join("・"));
    }
    let kept = &tasks.kept_dates;
    if !kept.is_empty() {
        const SHOWN: usize = 5;
        text += &format!(
            "。個別に変更したタスクと開始済みのタスク{}件はそのまま: {}",
            kept.len(),
            kept[..kept.len().min(SHOWN)].join(", ")
        );
        if kept.len() > SHOWN {
            text += &format!(" ほか{}件", kept.len() - SHOWN);
        }
    }
    text
}

/// Reads MMDD or MMDDhh as the next such date, today included: in December, 0110 is in
/// the next year.
pub(crate) fn parse_absolute_deadline(raw: &str, today: NaiveDate) -> anyhow::Result<String> {
    if raw.len() != 4 && raw.len() != 6 {
        bail!("期限は MMDD または MMDDhh で入力してください");
    }
    if !raw.chars().all(|c| c.is_ascii_digit()) {
        bail!("期限は数字で入力してください");
    }

    let month: u32 = raw[0..2].parse().context("月が不正です")?;
    let day: u32 = raw[2..4].parse().context("日が不正です")?;
    let date = [today.year(), today.year() + 1]
        .into_iter()
        .filter_map(|year| NaiveDate::from_ymd_opt(year, month, day))
        .find(|date| *date >= today)
        .context("日付が不正です")?;

    if raw.len() == 4 {
        return Ok(date.format("%Y-%m-%d").to_string());
    }

    let hour: u32 = raw[4..6].parse().context("時刻が不正です")?;
    if hour > 23 {
        bail!("時刻は00-23で入力してください");
    }
    Ok(format!("{} {:02}:00", date.format("%Y-%m-%d"), hour))
}

fn parse_recurrence_end_date(raw: &str) -> anyhow::Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("終了日は YYYY-MM-DD で入力してください");
    }

    if trimmed.len() == 10 {
        let date = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d")
            .with_context(|| format!("終了日が不正です: {trimmed}"))?;
        return Ok(date.format("%Y-%m-%d").to_string());
    }

    if trimmed.len() == 8 && trimmed.chars().all(|c| c.is_ascii_digit()) {
        let year: i32 = trimmed[0..4].parse().context("年が不正です")?;
        let month: u32 = trimmed[4..6].parse().context("月が不正です")?;
        let day: u32 = trimmed[6..8].parse().context("日が不正です")?;
        let date = NaiveDate::from_ymd_opt(year, month, day).context("日付が不正です")?;
        return Ok(date.format("%Y-%m-%d").to_string());
    }

    bail!("終了日は YYYY-MM-DD または YYYYMMDD で入力してください")
}

fn parse_deadline_date_time(deadline: &str) -> Option<(NaiveDate, Option<String>)> {
    if let Some((date_part, time_part)) = deadline.split_once(' ') {
        let date = NaiveDate::parse_from_str(date_part, "%Y-%m-%d").ok()?;
        return Some((date, Some(time_part.to_string())));
    }
    let date = NaiveDate::parse_from_str(deadline, "%Y-%m-%d").ok()?;
    Some((date, None))
}

pub(crate) fn current_minutes() -> i32 {
    let now = Local::now();
    now.hour() as i32 * 60 + now.minute() as i32
}

fn normalize_schedule_fixed_start(fixed_start: i32, current_min: i32) -> i32 {
    if fixed_start >= current_min {
        return fixed_start;
    }

    let shift_days = (current_min - fixed_start + DAY_MINUTES - 1) / DAY_MINUTES;
    fixed_start + shift_days * DAY_MINUTES
}

fn normalize_fixed_start_time(minutes: i32) -> i32 {
    let normalized = (minutes % DAY_MINUTES + DAY_MINUTES) % DAY_MINUTES;
    normalized - normalized % 15
}

fn round_up_to_next_15_minutes(minutes: i32) -> i32 {
    let normalized = (minutes % DAY_MINUTES + DAY_MINUTES) % DAY_MINUTES;
    let remainder = normalized % 15;
    if remainder == 0 {
        normalized
    } else {
        (normalized + (15 - remainder)) % DAY_MINUTES
    }
}

/// Starts the startup syncs and returns the receivers of those in progress.
/// GCal sync is skipped without `gcal_token.json` or when `gcal_auto_sync` is false.
/// Each sync opens its own `Database` handle and relies on the database's write lock.
#[cfg(any(feature = "gcal", feature = "github"))]
fn spawn_lazy_syncs() -> Vec<(&'static str, std::sync::mpsc::Receiver<SyncMessage>)> {
    let mut rxs = Vec::new();
    #[cfg(feature = "gcal")]
    if let Some(rx) = spawn_gcal_lazy_sync() {
        rxs.push(("GCal", rx));
    }
    #[cfg(feature = "github")]
    if let Some(rx) = spawn_github_lazy_sync() {
        rxs.push(("GitHub", rx));
    }
    rxs
}

#[cfg(feature = "gcal")]
fn format_gcal_summary(s: &crate::gcal::import::ImportSummary) -> String {
    format!(
        "{} created / {} updated / {} skipped",
        s.created, s.updated, s.skipped
    )
}

#[cfg(feature = "gcal")]
fn spawn_gcal_lazy_sync() -> Option<std::sync::mpsc::Receiver<SyncMessage>> {
    let cfg = crate::gcal::load_config().unwrap_or_default();
    if !cfg.gcal_auto_sync {
        return None;
    }
    let config_dir = crate::recurrence::config_dir().ok()?;
    if !config_dir.join("gcal_token.json").exists() {
        return None;
    }
    let days = cfg.gcal_auto_sync_days;
    let (tx, rx) = std::sync::mpsc::channel();
    match std::thread::Builder::new()
        .name("ytasky-gcal-lazy-sync".into())
        .spawn(move || {
            let status = run_gcal_lazy_sync(days).map(|s| format_gcal_summary(&s));
            let _ = tx.send(SyncMessage { status });
        }) {
        Ok(_) => Some(rx),
        Err(e) => {
            eprintln!("ytasky: GCal lazy sync スレッドの起動に失敗: {e}");
            None
        }
    }
}

#[cfg(feature = "gcal")]
fn run_gcal_lazy_sync(days: u32) -> anyhow::Result<crate::gcal::import::ImportSummary> {
    let data_dir = crate::db::data_dir()?;
    let session = crate::db::session_id("ytasky-gcal-sync");
    let mut db = ybasey::Database::open(&data_dir, Some(&session))?;
    crate::init::migrate_schema(&mut db)?;
    let today = chrono::Local::now().date_naive();
    let to = today + chrono::Duration::days(days as i64);
    let opts = crate::gcal::import::ImportOptions::default();
    crate::gcal::import::import_range(&mut db, today, to, &opts)
}

fn is_github_task(t: &Task) -> bool {
    t.external_id
        .as_deref()
        .map(|e| e.starts_with("github:"))
        .unwrap_or(false)
}

/// Stable partition: manual tasks first, GitHub tasks last, each keeping its order.
fn partition_manual_first(tasks: &mut Vec<Task>) {
    let mut manual = Vec::with_capacity(tasks.len());
    let mut github = Vec::new();
    for t in tasks.drain(..) {
        if is_github_task(&t) {
            github.push(t);
        } else {
            manual.push(t);
        }
    }
    tasks.extend(manual);
    tasks.extend(github);
}

#[cfg(feature = "github")]
fn format_github_summary(s: &crate::github::import::ImportSummary) -> String {
    let mut out = format!(
        "{} created / {} updated / {} skipped / {} closed",
        s.created, s.updated, s.skipped, s.closed_done
    );
    if !s.errors.is_empty() {
        out.push_str(&format!(" ({} errors)", s.errors.len()));
    }
    out
}

/// Starts a sync when `github_auto_sync` is on and queries are set.
#[cfg(feature = "github")]
fn spawn_github_lazy_sync() -> Option<std::sync::mpsc::Receiver<SyncMessage>> {
    // Report a config load error (such as invalid JSON) in the TUI instead of
    // silently using defaults, which would hide a typo as "no queries".
    let cfg = match crate::github::load_config() {
        Ok(c) => c,
        Err(e) => {
            let (tx, rx) = std::sync::mpsc::channel();
            let _ = tx.send(SyncMessage {
                status: Err(anyhow::anyhow!("config load 失敗: {e}")),
            });
            return Some(rx);
        }
    };
    if !cfg.github_auto_sync || cfg.github_import_queries.is_empty() {
        return None;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    match std::thread::Builder::new()
        .name("ytasky-github-lazy-sync".into())
        .spawn(move || {
            let status = run_github_lazy_sync().map(|s| format_github_summary(&s));
            let _ = tx.send(SyncMessage { status });
        }) {
        Ok(_) => Some(rx),
        Err(e) => {
            eprintln!("ytasky: GitHub lazy sync スレッドの起動に失敗: {e}");
            None
        }
    }
}

#[cfg(feature = "github")]
fn run_github_lazy_sync() -> anyhow::Result<crate::github::import::ImportSummary> {
    let cfg = crate::github::load_config()?;
    if cfg.github_import_queries.is_empty() {
        anyhow::bail!("github_import_queries が config.json に設定されていません");
    }
    let data_dir = crate::db::data_dir()?;
    let session = crate::db::session_id("ytasky-github-sync");
    let mut db = ybasey::Database::open(&data_dir, Some(&session))?;
    crate::init::migrate_schema(&mut db)?;
    let opts = crate::github::import::ImportOptions::default();
    crate::github::import::import_queries(&mut db, &cfg.github_import_queries, &opts)
}

// ---- keymap: the single source of key bindings -------------------------------
//
// Each Binding holds the key test (matcher), the bar entry (hint) and the action.
// handle_normal_key and draw_keybindings_bar read the same tables, so a new
// shortcut is one entry and cannot be missing from the bar.
//
// Covers the common keys in Normal mode, TableView and TimelineView. The backlog
// panel and the forms/modals keep their own match because of text input and tabs.

pub(crate) struct Binding {
    pub matcher: fn(&KeyEvent) -> bool,
    /// (key label, description) for the bar. None hides internal keys.
    pub hint: Option<(&'static str, &'static str)>,
    pub action: fn(&mut App, &KeyEvent),
}

/// Runs the action of the first matching Binding. Returns false if none matches.
fn dispatch_binding(app: &mut App, key: &KeyEvent, table: &[Binding]) -> bool {
    for b in table {
        if (b.matcher)(key) {
            (b.action)(app, key);
            return true;
        }
    }
    false
}

/// Keys shared by all views in Normal mode, except ReportView.
pub(crate) const COMMON_BINDINGS: &[Binding] = &[
    Binding {
        matcher: |k| k.code == KeyCode::Char('q'),
        hint: Some(("q", "終了")),
        action: |a, _| a.should_quit = true,
    },
    Binding {
        matcher: |k| k.code == KeyCode::Char('u'),
        hint: Some(("u/^r", "undo/redo")),
        action: |a, _| {
            let r = a.undo();
            a.report_err(r);
        },
    },
    Binding {
        matcher: |k| k.code == KeyCode::Char('z') && k.modifiers.contains(KeyModifiers::CONTROL),
        hint: None,
        action: |a, _| {
            let r = a.undo();
            a.report_err(r);
        },
    },
    Binding {
        matcher: |k| k.code == KeyCode::Char('r') && k.modifiers.contains(KeyModifiers::CONTROL),
        hint: None,
        action: |a, _| {
            let r = a.redo();
            a.report_err(r);
        },
    },
    Binding {
        matcher: |k| k.code == KeyCode::Char('r') && k.modifiers.is_empty(),
        hint: Some(("r", "Report")),
        action: |a, _| a.view_mode = ViewMode::ReportView,
    },
    Binding {
        matcher: |k| matches!(k.code, KeyCode::Char('1'..='9')) && k.modifiers.is_empty(),
        hint: Some(("1-9", "日数")),
        action: |a, k| {
            if let KeyCode::Char(c) = k.code {
                let r = a.set_view_days((c as usize) - ('0' as usize));
                a.report_err(r);
            }
        },
    },
    #[cfg(feature = "gcal")]
    Binding {
        matcher: |k| k.code == KeyCode::Char('G') && k.modifiers.contains(KeyModifiers::SHIFT),
        hint: Some(("G", "GCal")),
        action: |a, _| a.input_mode = InputMode::GcalConfirm,
    },
    #[cfg(feature = "github")]
    Binding {
        matcher: |k| k.code == KeyCode::Char('H') && k.modifiers.contains(KeyModifiers::SHIFT),
        hint: Some(("H", "GitHub")),
        action: |a, _| a.input_mode = InputMode::GithubConfirm,
    },
];

/// TableView (table focus) keys.
pub(crate) const TABLE_BINDINGS: &[Binding] = &[
    Binding {
        matcher: |k| matches!(k.code, KeyCode::Char('j') | KeyCode::Down),
        hint: Some(("j/k", "移動")),
        action: |a, _| a.select_row_down(),
    },
    Binding {
        matcher: |k| matches!(k.code, KeyCode::Char('k') | KeyCode::Up),
        hint: None,
        action: |a, _| a.select_row_up(),
    },
    Binding {
        matcher: |k| k.code == KeyCode::Char('h'),
        hint: Some(("h/l", "日")),
        action: |a, _| {
            let r = a.move_column_left();
            a.report_err(r);
        },
    },
    Binding {
        matcher: |k| k.code == KeyCode::Char('l'),
        hint: None,
        action: |a, _| {
            let r = a.move_column_right();
            a.report_err(r);
        },
    },
    Binding {
        matcher: |k| k.code == KeyCode::Char('a'),
        hint: Some(("a", "追加")),
        action: |a, _| a.open_add_task_form(FormTarget::Schedule),
    },
    Binding {
        matcher: |k| k.code == KeyCode::Char('e'),
        hint: Some(("e", "編集")),
        action: |a, _| a.open_edit_task_form(FormTarget::Schedule),
    },
    Binding {
        matcher: |k| k.code == KeyCode::Char('d'),
        hint: Some(("d", "削除")),
        action: |a, _| a.open_delete_confirm(),
    },
    Binding {
        matcher: |k| k.code == KeyCode::Char('R'),
        hint: Some(("R", "繰返")),
        action: |a, _| a.open_recurrence_form(),
    },
    Binding {
        matcher: |k| k.code == KeyCode::Char('J'),
        hint: Some(("J/K", "並替")),
        action: |a, _| {
            let r = a.move_task_down();
            a.report_err(r);
        },
    },
    Binding {
        matcher: |k| k.code == KeyCode::Char('K'),
        hint: None,
        action: |a, _| {
            let r = a.move_task_up();
            a.report_err(r);
        },
    },
    Binding {
        matcher: |k| k.code == KeyCode::Char(' '),
        hint: Some(("Space", "実績")),
        action: |a, _| {
            let r = a.toggle_actual_for_selected();
            a.report_err(r);
        },
    },
    Binding {
        matcher: |k| k.code == KeyCode::Tab,
        hint: Some(("Tab", "BL")),
        action: |a, _| a.focus = PanelFocus::Backlog,
    },
    Binding {
        matcher: |k| k.code == KeyCode::Char('B'),
        hint: Some(("B", "→BL")),
        action: |a, _| {
            let r = a.move_selected_task_to_backlog();
            a.report_err(r);
        },
    },
    Binding {
        matcher: |k| k.code == KeyCode::Char('p'),
        hint: Some(("p", "←BL")),
        action: |a, _| a.open_backlog_select(),
    },
    Binding {
        matcher: |k| k.code == KeyCode::Char('t'),
        hint: Some(("t", "TL")),
        action: |a, _| a.toggle_view_mode(),
    },
];

/// TimelineView keys.
pub(crate) const TIMELINE_BINDINGS: &[Binding] = &[
    Binding {
        matcher: |k| matches!(k.code, KeyCode::Char('j') | KeyCode::Down),
        hint: Some(("j/k", "移動")),
        action: |a, _| a.select_row_down(),
    },
    Binding {
        matcher: |k| matches!(k.code, KeyCode::Char('k') | KeyCode::Up),
        hint: None,
        action: |a, _| a.select_row_up(),
    },
    Binding {
        matcher: |k| k.code == KeyCode::Char('h'),
        hint: Some(("h/l", "日")),
        action: |a, _| {
            let r = a.move_column_left();
            a.report_err(r);
        },
    },
    Binding {
        matcher: |k| k.code == KeyCode::Char('l'),
        hint: None,
        action: |a, _| {
            let r = a.move_column_right();
            a.report_err(r);
        },
    },
    Binding {
        matcher: |k| k.code == KeyCode::Char('a'),
        hint: Some(("a", "追加")),
        action: |a, _| a.open_add_task_form(FormTarget::Schedule),
    },
    Binding {
        matcher: |k| k.code == KeyCode::Char('e'),
        hint: Some(("e", "編集")),
        action: |a, _| a.open_edit_task_form(FormTarget::Schedule),
    },
    Binding {
        matcher: |k| k.code == KeyCode::Char('d'),
        hint: Some(("d", "削除")),
        action: |a, _| a.open_delete_confirm(),
    },
    Binding {
        matcher: |k| k.code == KeyCode::Char('J'),
        hint: Some(("J/K", "並替")),
        action: |a, _| {
            let r = a.move_task_down();
            a.report_err(r);
        },
    },
    Binding {
        matcher: |k| k.code == KeyCode::Char('K'),
        hint: None,
        action: |a, _| {
            let r = a.move_task_up();
            a.report_err(r);
        },
    },
    Binding {
        matcher: |k| k.code == KeyCode::Char(' '),
        hint: Some(("Space", "実績")),
        action: |a, _| {
            let r = a.toggle_actual_for_selected();
            a.report_err(r);
        },
    },
    Binding {
        matcher: |k| k.code == KeyCode::Char('t'),
        hint: Some(("t", "Table")),
        action: |a, _| a.toggle_view_mode(),
    },
];

/// BYSETPOS cycle: None -> 1 -> 2 -> 3 -> 4 -> 5 -> -1 -> None
fn cycle_setpos(current: Option<i8>, direction: i32) -> Option<i8> {
    const SEQ: [Option<i8>; 7] = [None, Some(1), Some(2), Some(3), Some(4), Some(5), Some(-1)];
    let idx = SEQ.iter().position(|v| *v == current).unwrap_or(0);
    let n = SEQ.len() as i32;
    let next_idx = ((idx as i32 + direction).rem_euclid(n)) as usize;
    SEQ[next_idx]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(id: i64, external_id: Option<&str>) -> Task {
        Task {
            id,
            date: "_".into(),
            sort_order: id as i32,
            title: format!("t{id}"),
            category_id: "3".into(),
            duration_min: 30,
            fixed_start: None,
            actual_start: None,
            actual_end: None,
            recurrence_id: None,
            is_backlog: true,
            deadline: None,
            external_id: external_id.map(str::to_string),
        }
    }

    /// An app on a temp data dir, with a second handle like the ones the startup syncs and
    /// other processes use. Keep the dir alive for the whole test.
    fn app_with_other_handle() -> (tempfile::TempDir, App, Database) {
        let tmp = tempfile::tempdir().unwrap();
        // SAFETY: test-only. Every test sets a temp dir, so the user's config is never used.
        unsafe { std::env::set_var("YTASKY_CONFIG_DIR", tmp.path().join("config")) };
        std::fs::write(
            tmp.path().join("_meta"),
            "tz: Asia/Tokyo\nview_sync: async\n",
        )
        .unwrap();
        let mut db = Database::open(tmp.path(), Some("test-tui")).unwrap();
        crate::init::apply_schema(&mut db).unwrap();
        let app = App::new(db).unwrap();
        let other = Database::open(tmp.path(), Some("test-sync")).unwrap();
        (tmp, app, other)
    }

    fn shown(app: &App) -> Vec<&str> {
        app.cursor_tasks()
            .iter()
            .map(|t| t.title.as_str())
            .collect()
    }

    /// The TUI and its sync threads write through separate handles at the same time.
    #[test]
    fn tui_and_sync_keep_each_others_tasks() {
        let (_tmp, mut app, mut sync) = app_with_other_handle();
        let today = app.cursor_date().to_string();
        let add = |title: &str| {
            Box::new(AddScheduledTaskCommand::new(
                today.clone(),
                title.into(),
                "3".into(),
                30,
                None,
                None,
            ))
        };
        crate::db::insert_task(&mut sync, &today, "sync1", "6", 30, None).unwrap();
        app.run_command(add("tui1")).unwrap();
        crate::db::insert_task(&mut sync, &today, "sync2", "6", 30, None).unwrap();
        assert_eq!(shown(&app), ["sync1", "tui1"]);

        // Undo removes the app's own task, not the one the other handle added last.
        app.undo().unwrap();
        assert_eq!(shown(&app), ["sync1", "sync2"]);
        app.redo().unwrap();
        assert_eq!(shown(&app), ["sync1", "sync2", "tui1"]);
    }

    /// The edit form and the start/done key use the task as it is now, not as displayed.
    #[test]
    fn tui_edits_start_from_the_current_task() {
        let (_tmp, mut app, mut other) = app_with_other_handle();
        let today = app.cursor_date().to_string();
        let id = crate::db::insert_task(&mut other, &today, "old title", "3", 30, None).unwrap();
        app.refresh_tasks().unwrap();
        crate::db::update_task(&mut other, id, "new title", "3", 45, None).unwrap();
        crate::db::update_actual(&mut other, id, Some(0), None).unwrap();

        app.open_edit_task_form(FormTarget::Schedule);
        let InputMode::TaskForm(form) = std::mem::replace(&mut app.input_mode, InputMode::Normal)
        else {
            panic!("no form");
        };
        assert_eq!(
            (form.title.as_str(), form.duration_input.as_str()),
            ("new title", "45")
        );

        // Started elsewhere at 00:00, so the key completes it instead of starting it again.
        app.toggle_actual_for_selected().unwrap();
        let task = crate::db::load_task_by_id(&app.db, id).unwrap().unwrap();
        assert_eq!(task.actual_start, Some(0));
        assert!(task.actual_end.is_some());

        crate::db::delete_task(&mut other, id).unwrap();
        app.open_edit_task_form(FormTarget::Schedule);
        assert!(matches!(app.input_mode, InputMode::Normal));
        assert!(app.cursor_tasks().is_empty());
        assert!(app.status_message.unwrap().contains("削除"));
    }

    /// B, then p on the next day, then undo twice.
    #[test]
    fn moving_a_day_of_a_recurrence_can_be_undone() {
        let (_tmp, mut app, _other) = app_with_other_handle();
        let day = app.cursor_date().to_string();
        let rule = crate::db::insert_recurrence(
            &mut app.db,
            "毎日",
            "3",
            30,
            None,
            "daily",
            None,
            &day,
            None,
        )
        .unwrap();
        app.refresh_tasks().unwrap();
        let id = app.cursor_tasks()[0].id;
        let next = app.day_tasks[app.col_cursor + 1].0.clone();
        app.run_command(Box::new(MoveToBacklogCommand::new(id)))
            .unwrap();
        app.run_command(Box::new(InsertFromBacklogCommand::new(
            id,
            next.clone(),
            None,
        )))
        .unwrap();
        let counts = |app: &App| -> Vec<usize> {
            app.day_tasks[app.col_cursor..]
                .iter()
                .map(|(_, tasks)| tasks.len())
                .collect()
        };
        assert_eq!(counts(&app), [0, 2]);
        let task = crate::db::load_task_by_id(&app.db, id).unwrap().unwrap();
        assert_eq!(
            task.recurrence_id, None,
            "a moved task no longer follows the rule"
        );

        app.undo().unwrap();
        app.undo().unwrap();
        assert_eq!(counts(&app), [1, 1]);
        let task = crate::db::load_task_by_id(&app.db, id).unwrap().unwrap();
        assert_eq!((task.date, task.recurrence_id), (day, Some(rule)));
        assert!(
            app.db
                .table("recurrence_exceptions")
                .unwrap()
                .list()
                .is_empty()
        );
    }

    /// R on a task of a rule, then a change of its days.
    #[test]
    fn changed_rule_keeps_the_days_changed_one_by_one() {
        let (_tmp, mut app, _other) = app_with_other_handle();
        let today = app.cursor_date().to_string();
        let db = &mut app.db;
        crate::db::insert_recurrence(db, "毎日", "3", 30, Some(780), "daily", None, &today, None)
            .unwrap();
        app.refresh_tasks().unwrap();
        app.set_view_days(9).unwrap();
        let first = app.day_tasks[app.col_cursor + 1].1[0].id;
        let edited = app.day_tasks[app.col_cursor + 2].1[0].id;
        crate::db::update_task(&mut app.db, edited, "毎日", "3", 30, Some(600)).unwrap();

        app.open_recurrence_form();
        let InputMode::RecurrenceForm(form) = &mut app.input_mode else {
            panic!("no form");
        };
        form.interval_input = "2".into();
        form.field = RecurrenceFormField::EndDate;
        app.handle_key(KeyEvent::from(KeyCode::Enter));
        assert!(matches!(app.input_mode, InputMode::Normal));
        let starts: Vec<Vec<Option<i32>>> = app.day_tasks[app.col_cursor..]
            .iter()
            .map(|(_, tasks)| tasks.iter().map(|t| t.fixed_start).collect())
            .collect();
        assert_eq!(
            starts[..4],
            [vec![Some(780)], vec![], vec![Some(600)], vec![]]
        );
        assert!(
            crate::db::load_task_by_id(&app.db, first)
                .unwrap()
                .is_none()
        );
        let message = app.status_message.unwrap();
        assert!(message.contains("削除") && message.contains(&app.day_tasks[app.col_cursor + 2].0));
    }

    /// Every task, rule and excluded day as saved, by id.
    fn everything(db: &Database) -> Vec<String> {
        let mut all = Vec::new();
        for table in ["recurrences", "recurrence_exceptions", "tasks"] {
            for r in db.table(table).unwrap().list() {
                let mut fields = r.fields_as_strings();
                fields.retain(|(_, value)| value != "_");
                fields.sort();
                all.push(format!("{table} {} {fields:?}", r.id));
            }
        }
        all.sort();
        all
    }

    /// The rule is deleted from its list (d), or from one of its tasks (d, l, Enter).
    #[test]
    fn deleting_a_rule_can_be_undone() {
        for from_list in [true, false] {
            let (_tmp, mut app, mut other) = app_with_other_handle();
            let today = Local::now().date_naive();
            let day = |i: i64| (today + Duration::days(i)).to_string();
            // An imported rule with a title that the data files quote
            let title = "\"数学\"\u{3000}と 英語";
            let rule = {
                let start = day(-1);
                let db = &mut app.db;
                crate::db::insert_recurrence(
                    db,
                    title,
                    "4",
                    90,
                    Some(780),
                    "daily",
                    None,
                    &start,
                    None,
                )
                .unwrap()
            };
            let link = vec![("external_id".into(), "gcal:primary:x".into())];
            app.db.update("recurrences", rule as u64, link).unwrap();
            app.refresh_tasks().unwrap();
            app.set_view_days(9).unwrap();
            let id = |app: &App, i: usize| app.day_tasks[app.col_cursor + i].1[0].id;
            let (edited, started, excluded, to_backlog) =
                (id(&app, 1), id(&app, 2), id(&app, 3), id(&app, 4));
            crate::db::update_task(&mut app.db, edited, title, "4", 90, Some(600)).unwrap();
            crate::db::update_actual(&mut app.db, started, Some(780), None).unwrap();
            crate::db::delete_task(&mut app.db, excluded).unwrap();
            crate::db::set_backlog_flag(&mut app.db, to_backlog, true).unwrap();
            app.refresh_tasks().unwrap();
            let before = everything(&app.db);

            let press = |app: &mut App, keys: &[KeyCode]| {
                for key in keys {
                    app.handle_key(KeyEvent::from(*key));
                }
            };
            if from_list {
                app.focus = PanelFocus::Backlog;
                app.backlog_tab = BacklogTab::Recurrences;
                press(&mut app, &[KeyCode::Char('d')]);
                app.focus = PanelFocus::Table;
            } else {
                press(
                    &mut app,
                    &[KeyCode::Char('d'), KeyCode::Char('l'), KeyCode::Enter],
                );
            }
            let counts = |app: &App| -> Vec<usize> {
                app.day_tasks.iter().map(|(_, tasks)| tasks.len()).collect()
            };
            // Yesterday, today, the changed and the started task stay
            let left = [0, 0, 0, 1, 1, 1, 1, 0, 0];
            assert_eq!(counts(&app), left, "from_list: {from_list}");
            assert!(app.recurrences.is_empty());
            let message = app.status_message.clone().unwrap();
            assert!(
                message.contains(&day(1)) && message.contains(&day(2)),
                "{message}"
            );

            // A task added elsewhere in the meantime stays through undo and redo
            let extra = crate::db::insert_task(&mut other, &day(5), "ほか", "3", 30, None).unwrap();
            app.undo().unwrap();
            crate::db::delete_task(&mut other, extra).unwrap();
            app.refresh_tasks().unwrap();
            assert_eq!(everything(&app.db), before, "from_list: {from_list}");
            app.redo().unwrap();
            assert_eq!(counts(&app), left);
            app.undo().unwrap();
            assert_eq!(everything(&app.db), before);
        }
    }

    /// "This day only" can be undone as well.
    #[test]
    fn deleting_one_day_of_a_rule_can_be_undone() {
        let (_tmp, mut app, _other) = app_with_other_handle();
        let today = app.cursor_date().to_string();
        let db = &mut app.db;
        crate::db::insert_recurrence(db, "毎日", "3", 30, None, "daily", None, &today, None)
            .unwrap();
        app.refresh_tasks().unwrap();
        let before = everything(&app.db);
        for key in [KeyCode::Char('d'), KeyCode::Enter] {
            app.handle_key(KeyEvent::from(key));
        }
        assert!(app.cursor_tasks().is_empty());
        app.undo().unwrap();
        assert_eq!(everything(&app.db), before);
    }

    #[test]
    fn typed_deadline_is_the_next_such_date() {
        let on = |today: &str, raw: &str| {
            parse_absolute_deadline(raw, NaiveDate::parse_from_str(today, "%Y-%m-%d").unwrap())
                .map_err(|e| e.to_string())
        };
        assert_eq!(on("2026-12-22", "0110"), Ok("2027-01-10".into()));
        assert_eq!(on("2026-12-22", "011009"), Ok("2027-01-10 09:00".into()));
        assert_eq!(on("2026-12-22", "1222"), Ok("2026-12-22".into()));
        assert_eq!(on("2026-12-22", "122200"), Ok("2026-12-22 00:00".into()));
        assert_eq!(on("2026-12-22", "1221"), Ok("2027-12-21".into()));
        assert_eq!(on("2026-12-22", "1231"), Ok("2026-12-31".into()));
        // February 29: this year, next year, or neither
        assert_eq!(on("2028-01-10", "0229"), Ok("2028-02-29".into()));
        assert_eq!(on("2027-12-22", "0229"), Ok("2028-02-29".into()));
        assert!(on("2026-12-22", "0229").is_err());
        assert!(on("2028-03-01", "0229").is_err());
        assert!(on("2026-12-22", "1301").is_err());
        assert!(on("2026-12-22", "011024").is_err());
    }

    #[test]
    fn is_github_task_variants() {
        assert!(is_github_task(&task(1, Some("github:o/r#1"))));
        assert!(!is_github_task(&task(2, Some("gcal:x:y"))));
        assert!(!is_github_task(&task(3, None)));
        // The prefix must include ":"
        assert!(!is_github_task(&task(4, Some("githubfoo"))));
    }

    #[test]
    fn partition_manual_first_reorders() {
        let mut v = vec![
            task(1, Some("github:o/r#1")),
            task(2, None),
            task(3, Some("github:o/r#3")),
            task(4, Some("gcal:c:e")),
        ];
        partition_manual_first(&mut v);
        // Manual (2, 4) first, then GitHub (1, 3), each in the original order.
        let ids: Vec<i64> = v.iter().map(|t| t.id).collect();
        assert_eq!(ids, vec![2, 4, 1, 3]);
    }

    #[test]
    fn partition_manual_first_empty_and_single_section() {
        let mut empty: Vec<Task> = vec![];
        partition_manual_first(&mut empty);
        assert!(empty.is_empty());

        let mut all_manual = vec![task(1, None), task(2, None)];
        partition_manual_first(&mut all_manual);
        assert_eq!(
            all_manual.iter().map(|t| t.id).collect::<Vec<_>>(),
            vec![1, 2]
        );

        let mut all_github = vec![task(1, Some("github:o/r#1")), task(2, Some("github:o/r#2"))];
        partition_manual_first(&mut all_github);
        assert_eq!(
            all_github.iter().map(|t| t.id).collect::<Vec<_>>(),
            vec![1, 2]
        );
    }
}
