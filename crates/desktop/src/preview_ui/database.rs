//! A read-only SQLite snapshot of the selected file. Tables are read on demand.
use super::*;
use crate::ui_style;
use fm_settings::localization::{format, tr};
use rusqlite::{config::DbConfig, limits::Limit, types::ValueRef, Connection, OpenFlags};
use std::{fs, io, path::Path, time::Instant};

const TABLE_LIMIT: usize = 128;
pub(super) const TABLE_BASE: u64 = 370_000;
pub(super) const TABLE_LAST: u64 = TABLE_BASE + TABLE_LIMIT as u64 - 1;
const DATA_BASE: u64 = TABLE_LAST + 8;
const ROW_LIMIT: usize = 50;
const COLUMN_LIMIT: usize = 32;

pub(super) fn supports(path: &Path) -> bool {
    path.extension().and_then(|s| s.to_str()).is_some_and(|ext|
        ["db", "sqlite", "sqlite3"].iter().any(|s| s.eq_ignore_ascii_case(ext)))
}

#[derive(Default)]
struct Tables {
    names: Vec<String>,
    truncated: bool,
}

struct Sample {
    columns: Vec<String>,
    rows: Vec<Vec<String>>,
    truncated: bool,
}

pub(super) struct Database {
    file: LocatedFile,
    cancel: Cancel,
    tables: Tables,
    active: Option<usize>,
    sample: Option<Sample>,
    status: &'static str,
    scroll: ScrollHandle,
    pub(super) focus: Vec<FocusHandle>,
}

impl Drop for Database {
    fn drop(&mut self) { self.cancel.cancel(); }
}

fn uri(path: &Path) -> String {
    let display = crate::ui_elided_label::directory_label::display(&path.to_string_lossy());
    let normalized = display.replace('\\', "/");
    let mut result = String::from("file:");
    if normalized.starts_with("//") { result.push_str("//"); }
    for byte in normalized.bytes() {
        if byte.is_ascii_alphanumeric() || b"/:._~-".contains(&byte) {
            result.push(char::from(byte));
        } else {
            use std::fmt::Write;
            let _ = write!(result, "%{byte:02X}");
        }
    }
    result.push_str("?mode=ro&immutable=1");
    result
}

fn read_only<T>(file: &LocatedFile, cancel: &Cancel,
    read: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> io::Result<T> {
    let entry = fm_platform_windows::resolve(file, cancel)?;
    if entry.is_dir || entry.is_link {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "Not a regular SQLite file"));
    }
    // Keep an identity-checked handle that denies writes and replacement for this
    // short read. An immutable connection creates no journal or shared-memory file.
    let source = fm_platform_windows::source_lease(&file.path, false)?;
    if fm_platform_windows::identity(&source)? != file.id {
        return Err(io::Error::other("SQLite file changed"));
    }
    for suffix in ["-wal", "-journal"] {
        let mut sidecar = file.path.as_os_str().to_owned();
        sidecar.push(suffix);
        match fs::symlink_metadata(&sidecar) {
            Ok(metadata) if metadata.len() == 0 && metadata.is_file() && !metadata.file_type().is_symlink() => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            _ => return Err(io::Error::other("SQLite journal needs normal database access")),
        }
    }
    let db = Connection::open_with_flags(uri(&file.path),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI | OpenFlags::SQLITE_OPEN_NO_MUTEX)
        .map_err(io::Error::other)?;
    let read_cancel = cancel.clone();
    let deadline = Instant::now() + Duration::from_secs(2);
    db.progress_handler(1000, Some(move || read_cancel.is_cancelled() || Instant::now() >= deadline));
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false).map_err(io::Error::other)?;
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_VIEW, false).map_err(io::Error::other)?;
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_TRIGGER, false).map_err(io::Error::other)?;
    db.set_limit(Limit::SQLITE_LIMIT_LENGTH, 2 * 1024 * 1024).map_err(io::Error::other)?;
    db.pragma_update(None, "query_only", true).map_err(io::Error::other)?;
    let result = read(&db).map_err(io::Error::other)?;
    if cancel.is_cancelled() || Instant::now() >= deadline {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "SQLite preview stopped"));
    }
    Ok(result)
}

fn list_tables(db: &Connection) -> rusqlite::Result<Tables> {
    let mut statement = db.prepare("PRAGMA main.table_list")?;
    let mut rows = statement.query([])?;
    let mut tables = Tables::default();
    while let Some(row) = rows.next()? {
        let name: String = row.get(1)?;
        let kind: String = row.get(2)?;
        if kind != "table" || name.starts_with("sqlite_") { continue; }
        if tables.names.len() == TABLE_LIMIT {
            tables.truncated = true;
            break;
        }
        tables.names.push(name);
    }
    tables.names.sort_by_cached_key(|name| name.to_lowercase());
    Ok(tables)
}

fn text_sample(value: &str) -> String {
    let mut characters = value.chars();
    let mut result: String = characters.by_ref().take(120)
        .map(|c| if c.is_control() { ' ' } else { c }).collect();
    if characters.next().is_some() { result.push('…'); }
    result
}

fn sample(db: &Connection, table: &str) -> rusqlite::Result<Sample> {
    // Resolve only an ordinary table present in this exact read-only snapshot.
    let safe_table = list_tables(db)?.names.into_iter().find(|name| name == table)
        .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
    let sql = format!("SELECT * FROM main.\"{}\" LIMIT {}", safe_table.replace('"', "\"\""), ROW_LIMIT + 1);
    let mut statement = db.prepare(&sql)?;
    if !statement.readonly() { return Err(rusqlite::Error::InvalidQuery); }
    let columns: Vec<_> = statement.column_names().into_iter().take(COLUMN_LIMIT).map(text_sample).collect();
    let mut truncated = columns.len() < statement.column_count();
    let mut values = Vec::new();
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        if values.len() == ROW_LIMIT {
            truncated = true;
            break;
        }
        let mut cells = Vec::with_capacity(columns.len());
        for i in 0..columns.len() {
            let shown = match row.get_ref(i)? {
                ValueRef::Null => "NULL".into(),
                ValueRef::Integer(number) => number.to_string(),
                ValueRef::Real(number) => number.to_string(),
                ValueRef::Text(bytes) => text_sample(&String::from_utf8_lossy(bytes)),
                ValueRef::Blob(bytes) => format!("BLOB · {} B", bytes.len()),
            };
            cells.push(shown);
        }
        values.push(cells);
    }
    Ok(Sample { columns, rows: values, truncated })
}

impl PreviewWindow {
    pub(super) fn suspend_database(&self) {
        if let Some(database) = &self.database { database.cancel.cancel(); }
    }

    pub(super) fn resume_database(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(database) = &self.database else { return false; };
        if database.status == "preview.db.loading" && database.sample.is_none() {
            if let Some(table) = database.active {
                self.read_table(table, cx);
            } else {
                self.open_database(self.file.clone(), cx);
            }
        }
        true
    }

    pub(super) fn open_database(&mut self, file: LocatedFile, cx: &mut Context<Self>) {
        if self.mode != PaneMode::Preview { return; }
        let cancel = Cancel::default();
        self.loading = false;
        self.loading_hint = false;
        self.loading_task = None;
        self.database = Some(Database { file: file.clone(), cancel: cancel.clone(),
            tables: Tables::default(), active: None, sample: None, status: "preview.db.loading",
            scroll: ScrollHandle::new(), focus: Vec::new() });
        let read_cancel = cancel.clone();
        let task = cx.background_executor().spawn(async move { read_only(&file, &read_cancel, list_tables) });
        cx.spawn(async move |preview, cx| {
            let result = task.await;
            if cancel.is_cancelled() { return; }
            let _ = preview.update(cx, |s, cx| {
                if s.mode != PaneMode::Preview { return; }
                let Some(database) = &mut s.database else { return };
                match result {
                    Ok(tables) => {
                        database.focus = tables.names.iter().map(|_| cx.focus_handle()).collect();
                        database.tables = tables;
                        database.status = "preview.db.empty";
                        if !database.tables.names.is_empty() { s.read_table(0, cx); }
                    }
                    Err(_) => database.status = "preview.db.unavailable",
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    pub(super) fn read_table(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.mode != PaneMode::Preview { return; }
        let Some(database) = &mut self.database else { return };
        let Some(table) = database.tables.names.get(index).cloned() else { return };
        database.cancel.cancel();
        let cancel = Cancel::default();
        database.cancel = cancel.clone();
        database.active = Some(index);
        database.sample = None;
        database.status = "preview.db.loading";
        database.scroll.set_offset(point(px(0.), px(0.)));
        let file = database.file.clone();
        let read_cancel = cancel.clone();
        let task = cx.background_executor().spawn(async move {
            read_only(&file, &read_cancel, |db| sample(db, &table))
        });
        cx.spawn(async move |preview, cx| {
            let result = task.await;
            if cancel.is_cancelled() { return; }
            let _ = preview.update(cx, |s, cx| {
                if s.mode != PaneMode::Preview { return; }
                if let Some(database) = &mut s.database {
                    match result {
                        Ok(data) => database.sample = Some(data),
                        Err(_) => database.status = "preview.db.unavailable",
                    }
                    cx.notify();
                }
            });
        }).detach();
        cx.notify();
    }

    pub(super) fn database_body(&self, t: &ThemeSnapshot, frame: &semantic::Frame, cx: &mut Context<Self>) -> Div {
        let Some(db) = &self.database else { return div() };
        use fm_platform_windows::accessibility::Role;
        let m = ui_style::Metrics::new(t);
        let sidebar = div().id("preview-db-tables").flex_none().w(px(156.)).h_full()
            .rounded(px(m.control_radius)).overflow_y_scroll().bg(ui_style::surface(t, t.sidebar))
            .child(div().p(px(t.gap)).font_weight(FontWeight::SEMIBOLD).child(tr("preview.db.tables")))
            .children(db.tables.names.iter().enumerate().map(|(i, name)| {
                let focus = &db.focus[i];
                let keyboard = focus.clone();
                let selected = db.active == Some(i);
                let tab = div().id(("preview-db-table", i)).mx(px(4.)).p(px(6.)).truncate().cursor_pointer()
                    .rounded(px(m.row_radius)).border_1().border_color(transparent_black())
                    .when(selected, |d| d.bg(rgb(t.selected)))
                    .hover(|d| d.bg(ui_style::command_hover_surface(t, selected)))
                    .focus(|d| d.border_color(rgb(t.accent)))
                    .track_focus(focus).tab_stop(true)
                    .on_click(cx.listener(move |s, e: &ClickEvent, _, cx| {
                        if !e.is_keyboard() { s.read_table(i, cx); }
                    }))
                    .on_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
                        if keyboard.is_focused(w) && !e.is_held && !e.keystroke.modifiers.modified()
                            && matches!(e.keystroke.key.as_str(), "enter" | "space") {
                            s.read_table(i, cx);
                            cx.stop_propagation();
                        }
                    }))
                    .child(name.clone());
                semantic::element(tab, TABLE_BASE + i as u64, 1, Role::Button, name.clone(),
                    Some(semantic::Route::Preview), Some(focus.clone()), frame).selected(selected)
            }))
            .when(db.tables.truncated, |d| d.child(div().p(px(t.gap)).text_color(rgb(t.muted))
                .child(tr("preview.db.table_limit"))));
        let data = if let Some(sample) = &db.sample {
            let cell = |value: &str| div().w(px(136.)).flex_none().truncate()
                .p(px(6.)).border_r_1().border_color(common_header::divider_color(t))
                .child(value.to_owned());
            let status = format(if sample.truncated { "preview.db.partial" } else { "preview.db.rows" },
                &[("count", sample.rows.len().to_string())]);
            div().flex_1().min_w_0().min_h_0().flex().flex_col()
                .child(div().id("preview-db-data").flex_1().min_h_0().min_w_0().overflow_scroll()
                    .track_scroll(&db.scroll)
                    .child(div().w(px(136. * sample.columns.len() as f32)).flex_none()
                        .child(div().flex().bg(ui_style::surface(t, t.sidebar)).font_weight(FontWeight::SEMIBOLD)
                            .children(sample.columns.iter().map(|column| cell(column))))
                        .children(sample.rows.iter().enumerate().map(|(i, row)| {
                            let data = div().flex().when(i % 2 == 0, |d| d.bg(ui_style::surface(t, t.raised)))
                                .children(row.iter().map(|value| cell(value)));
                            semantic::element(data, DATA_BASE + 1 + i as u64, 1, Role::Label,
                                row.join(" · "), None, None, frame)
                        }))))
                .child(semantic::element(div().flex_none().py(px(4.)).text_color(rgb(t.muted)).child(status.clone()),
                    DATA_BASE, 1, Role::Label, status, None, None, frame))
        } else {
            div().flex_1().min_w_0().p(px(t.gap)).text_color(rgb(t.muted))
                .child(semantic::element(div().child(tr(db.status)), DATA_BASE, 1, Role::Label,
                    tr(db.status), None, None, frame))
        };
        div().size_full().min_h_0().min_w_0().flex().gap(px(t.gap)).p(px(t.gap))
            .child(sidebar).child(data)
    }
}
