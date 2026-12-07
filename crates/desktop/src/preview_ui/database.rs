//! A read-only SQLite snapshot of the selected file. Tables are read on demand.
use super::*;
use crate::ui_style;
use fm_settings::localization::{format, tr};
use rusqlite::{config::DbConfig, limits::Limit, types::ValueRef, Connection, OpenFlags};
use std::{fs, io, path::Path, time::Instant};

const TABLE_LIMIT: usize = 128;
pub(crate) const TABLE_BASE: u64 = 370_000;
pub(crate) const TABLE_LAST: u64 = TABLE_BASE + TABLE_LIMIT as u64 - 1;
const DATA_BASE: u64 = TABLE_LAST + 8;
const ROW_LIMIT: usize = 50;
const COLUMN_LIMIT: usize = 32;

pub(crate) fn supports(path: &Path) -> bool {
    path.extension().and_then(|s| s.to_str()).is_some_and(|ext|
        ["db", "sqlite", "sqlite3"].iter().any(|s| s.eq_ignore_ascii_case(ext)))
}

#[derive(Default)]
pub(crate) struct Tables {
    pub(crate) names: Vec<String>,
    pub(crate) truncated: bool,
}

pub(crate) struct Sample {
    pub(crate) columns: Vec<String>,
    pub(crate) rows: Vec<Vec<String>>,
    pub(crate) truncated: bool,
}

pub(crate) struct Database {
    pub(crate) file: LocatedFile,
    pub(crate) cancel: Cancel,
    pub(crate) tables: Tables,
    pub(crate) active: Option<usize>,
    pub(crate) sample: Option<Sample>,
    pub(crate) status: &'static str,
    pub(crate) scroll: ScrollHandle,
    pub(crate) tables_scroll: ScrollHandle,
    pub(crate) focus: Vec<FocusHandle>,
}

impl Database {
    pub(crate) fn new(file: LocatedFile, cancel: Cancel) -> Self {
        Self {
            file,
            cancel,
            tables: Tables::default(),
            active: None,
            sample: None,
            status: "preview.db.loading",
            scroll: ScrollHandle::new(),
            tables_scroll: ScrollHandle::new(),
            focus: Vec::new(),
        }
    }

    pub(crate) fn load_tables(file: &LocatedFile, cancel: &Cancel) -> io::Result<Tables> {
        read_only(file, cancel, list_tables)
    }

    pub(crate) fn load_sample(file: &LocatedFile, table: &str, cancel: &Cancel) -> io::Result<Sample> {
        read_only(file, cancel, |db| sample(db, table))
    }

    pub(crate) fn render_view(
        &self,
        width: f32,
        t: &ThemeSnapshot,
        frame: &semantic::Frame,
        on_select: std::rc::Rc<dyn Fn(usize, &mut App)>,
        route_for: impl Fn(usize) -> semantic::Route,
    ) -> Div {
        use fm_platform_windows::accessibility::Role;
        let m = ui_style::Metrics::new(t);
        let nav_bg = body_style::navigation_color(t);
        let nav_sel = body_style::navigation_selection(t);
        let active_ink = markdown_view::colors::readable(t.accent, nav_sel, 4.5);
        let narrow = width < 460.;
        let navigation = if narrow {
            div()
                .id("preview-db-tables-strip")
                .w_full()
                .min_w_0()
                .flex_none()
                .bg(rgb(nav_bg))
                .border_b_1()
                .border_color(body_style::navigation_border(t))
                .px(px(8.))
                .py(px(6.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_size(px((t.details_font_size - 1.).max(11.)))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(t.muted))
                                .child(tr("preview.db.tables")),
                        )
                        .when(self.tables.truncated, |d| {
                            d.child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(t.muted))
                                    .child(tr("preview.db.table_limit")),
                            )
                        }),
                )
                .when(!self.tables.names.is_empty(), |d| {
                    d.child(
                        div()
                            .id("preview-db-tables")
                            .w_full()
                            .min_w_0()
                            .overflow_x_scroll()
                            .track_scroll(&self.tables_scroll)
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .children(self.tables.names.iter().enumerate().map(|(i, name)| {
                                let focus = &self.focus[i];
                                let keyboard = focus.clone();
                                let selected = self.active == Some(i);
                                let click_select = on_select.clone();
                                let key_select = on_select.clone();
                                let chip = div()
                                    .id(("preview-db-table", i))
                                    .flex_none()
                                    .max_w(px(180.))
                                    .px(px(9.))
                                    .py(px(4.))
                                    .truncate()
                                    .cursor_pointer()
                                    .rounded_full()
                                    .border_1()
                                    .border_color(if selected {
                                        rgba((t.accent << 8) | 0x66)
                                    } else {
                                        rgba(0)
                                    })
                                    .text_size(px((t.details_font_size - 0.5).max(11.5)))
                                    .when(selected, |d| {
                                        d.bg(rgb(nav_sel))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(active_ink))
                                    })
                                    .when(!selected, |d| {
                                        d.bg(ui_style::surface(t, t.panel))
                                            .text_color(rgb(t.text))
                                    })
                                    .hover(|d| d.bg(ui_style::command_hover_surface(t, selected)))
                                    .focus(|d| d.border_color(rgb(t.accent)))
                                    .track_focus(focus)
                                    .tab_stop(true)
                                    .on_click(move |e: &ClickEvent, _, cx| {
                                        if !e.is_keyboard() {
                                            click_select(i, cx);
                                        }
                                        cx.stop_propagation();
                                    })
                                    .on_key_down(move |e: &KeyDownEvent, w, cx| {
                                        if keyboard.is_focused(w)
                                            && !e.is_held
                                            && !e.keystroke.modifiers.modified()
                                            && matches!(e.keystroke.key.as_str(), "enter" | "space")
                                        {
                                            key_select(i, cx);
                                            cx.stop_propagation();
                                        }
                                    })
                                    .child(name.clone());
                                semantic::element(
                                    chip,
                                    TABLE_BASE + i as u64,
                                    1,
                                    Role::Button,
                                    name.clone(),
                                    Some(route_for(i)),
                                    Some(focus.clone()),
                                    frame,
                                )
                                .selected(selected)
                            })),
                    )
                })
        } else {
            div()
                .id("preview-db-tables")
                .flex_none()
                .w(px(164.))
                .h_full()
                .overflow_y_scroll()
                .bg(rgb(nav_bg))
                .border_r_1()
                .border_color(body_style::navigation_border(t))
                .py(px(6.))
                .px(px(6.))
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .px(px(8.))
                        .py(px(6.))
                        .text_size(px((t.details_font_size - 0.5).max(11.5)))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(t.muted))
                        .child(tr("preview.db.tables")),
                )
                .children(self.tables.names.iter().enumerate().map(|(i, name)| {
                    let focus = &self.focus[i];
                    let keyboard = focus.clone();
                    let selected = self.active == Some(i);
                    let click_select = on_select.clone();
                    let key_select = on_select.clone();
                    let tab = div()
                        .id(("preview-db-table", i))
                        .relative()
                        .px(px(10.))
                        .py(px(6.))
                        .truncate()
                        .cursor_pointer()
                        .rounded(px(m.row_radius))
                        .border_1()
                        .border_color(transparent_black())
                        .text_size(px(t.details_font_size))
                        .when(selected, |d| {
                            d.bg(rgb(nav_sel))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(active_ink))
                                .child(
                                    div()
                                        .absolute()
                                        .left(px(2.))
                                        .top(px(5.))
                                        .bottom(px(5.))
                                        .w(px(2.))
                                        .rounded(px(1.))
                                        .bg(rgb(t.accent)),
                                )
                        })
                        .hover(|d| d.bg(ui_style::command_hover_surface(t, selected)))
                        .focus(|d| d.border_color(rgb(t.accent)))
                        .track_focus(focus)
                        .tab_stop(true)
                        .on_click(move |e: &ClickEvent, _, cx| {
                            if !e.is_keyboard() {
                                click_select(i, cx);
                            }
                            cx.stop_propagation();
                        })
                        .on_key_down(move |e: &KeyDownEvent, w, cx| {
                            if keyboard.is_focused(w)
                                && !e.is_held
                                && !e.keystroke.modifiers.modified()
                                && matches!(e.keystroke.key.as_str(), "enter" | "space")
                            {
                                key_select(i, cx);
                                cx.stop_propagation();
                            }
                        })
                        .child(name.clone());
                    semantic::element(
                        tab,
                        TABLE_BASE + i as u64,
                        1,
                        Role::Button,
                        name.clone(),
                        Some(route_for(i)),
                        Some(focus.clone()),
                        frame,
                    )
                    .selected(selected)
                }))
                .when(self.tables.truncated, |d| {
                    d.child(
                        div()
                            .p(px(t.gap))
                            .text_size(px(11.5))
                            .text_color(rgb(t.muted))
                            .child(tr("preview.db.table_limit")),
                    )
                })
        };
        let header_fill = ui_style::blend(t.accent, t.panel, 0.09);
        let stripe_fill = ui_style::blend(t.sidebar, t.panel, 0.30);
        let line = common_header::divider_color(t);
        let cell_width = if narrow { 116. } else { 140. };
        let data = if let Some(sample) = &self.sample {
            let cell = |value: &str| {
                div()
                    .w(px(cell_width))
                    .flex_none()
                    .truncate()
                    .px(px(if narrow { 8. } else { 10. }))
                    .py(px(6.))
                    .border_r_1()
                    .border_color(line)
                    .text_size(px(t.details_font_size))
                    .child(value.to_owned())
            };
            let status = format(
                if sample.truncated {
                    "preview.db.partial"
                } else {
                    "preview.db.rows"
                },
                &[("count", sample.rows.len().to_string())],
            );
            div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .flex()
                .flex_col()
                .bg(rgb(t.panel))
                .child(
                    div()
                        .id("preview-db-data")
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .overflow_scroll()
                        .track_scroll(&self.scroll)
                        .child(
                            div()
                                .w(px(cell_width * sample.columns.len().max(1) as f32))
                                .flex_none()
                                .child(
                                    div()
                                        .flex()
                                        .bg(rgb(header_fill))
                                        .border_b_1()
                                        .border_color(line)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .children(sample.columns.iter().map(|column| cell(column))),
                                )
                                .children(sample.rows.iter().enumerate().map(|(i, row)| {
                                    let data = div()
                                        .flex()
                                        .border_b_1()
                                        .border_color(rgba((t.border << 8) | 0x44))
                                        .when(i % 2 == 1, |d| d.bg(rgb(stripe_fill)))
                                        .children(row.iter().map(|value| cell(value)));
                                    semantic::element(
                                        data,
                                        DATA_BASE + 1 + i as u64,
                                        1,
                                        Role::Label,
                                        row.join(" · "),
                                        None,
                                        None,
                                        frame,
                                    )
                                })),
                        ),
                )
                .child(semantic::element(
                    common_header::footer_bar(t).child(status.clone()),
                    DATA_BASE,
                    1,
                    Role::Label,
                    status,
                    None,
                    None,
                    frame,
                ))
        } else {
            div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(t.panel))
                .p(px(t.gap * 2.))
                .text_color(rgb(t.muted))
                .child(semantic::element(
                    div().whitespace_normal().text_center().child(tr(self.status)),
                    DATA_BASE,
                    1,
                    Role::Label,
                    tr(self.status),
                    None,
                    None,
                    frame,
                ))
        };
        div()
            .size_full()
            .min_h_0()
            .min_w_0()
            .flex()
            .when(narrow, |d| d.flex_col())
            .bg(rgb(t.panel))
            .child(navigation)
            .child(data)
    }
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
        self.database = Some(Database::new(file.clone(), cancel.clone()));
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

    pub(super) fn database_body(&self, width: f32, t: &ThemeSnapshot, frame: &semantic::Frame, cx: &mut Context<Self>) -> Div {
        let Some(db) = &self.database else { return div() };
        let owner = cx.weak_entity();
        let on_select: std::rc::Rc<dyn Fn(usize, &mut App)> = std::rc::Rc::new(move |i, cx| {
            let _ = owner.update(cx, |s, cx| s.read_table(i, cx));
        });
        db.render_view(width, t, frame, on_select, |_| semantic::Route::Preview)
    }
}
