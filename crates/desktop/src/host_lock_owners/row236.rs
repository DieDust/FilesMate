//! Processes and the matching resources they have open or loaded.
use super::*;
use super::view::{OwnerColumns, detail_line, process_row_height, resource_row_height};
use crate::{operation_history::middle_ellipsis, ui_catalog::Glyph};
use fm_platform_windows::accessibility::Role;

#[derive(Clone, Copy)]
enum ResourceKind {
    Open,
    Image,
    Module,
}

impl ResourceKind {
    fn label(self) -> &'static str {
        let tr = fm_settings::localization::tr;
        tr(match self {
            Self::Open => "lock.owner.open_path",
            Self::Image => "lock.owner.executable",
            Self::Module => "lock.owner.loaded_module",
        })
    }
}

// The immutable report owns the paths. Store only their positions, in display
// order, so scrolling or expanding one process never sorts all of them again.
#[derive(Clone, Copy)]
pub(super) enum Resource {
    File(usize),
    Reference(usize),
    Module(usize),
}

impl Resource {
    pub(super) fn path(self, owner: &native::Owner) -> std::borrow::Cow<'_, str> {
        match self {
            Self::File(i) => owner.files[i].path.to_string_lossy(),
            Self::Reference(i) => owner.references[i].as_str().into(),
            Self::Module(i) => owner.modules[i].as_str().into(),
        }
    }
    pub(super) fn label(self, owner: &native::Owner, path: &str) -> &'static str {
        self.kind(path, owner).label()
    }

    fn kind(self, path: &str, owner: &native::Owner) -> ResourceKind {
        if matches!(self, Self::Module(_)) {
            ResourceKind::Module
        } else if volume236_native::same_path(Path::new(path), Path::new(&owner.image)) {
            ResourceKind::Image
        } else {
            ResourceKind::Open
        }
    }
}

pub(super) fn resources(owner: &native::Owner) -> Vec<Resource> {
    let mut paths = std::collections::BTreeMap::new();
    for item in (0..owner.files.len()).map(Resource::File)
        .chain((0..owner.references.len()).map(Resource::Reference))
        .chain((0..owner.modules.len()).map(Resource::Module))
    {
        paths.entry(item.path(owner)).or_insert(item);
    }
    paths.into_values().collect()
}

fn display_resource(path: &str, targets: &[LocatedFile]) -> String {
    // The target bar already shows the directory shared by these paths.
    // Keep the full path for tooltips and accessibility.
    let [target] = targets else { return path.to_owned(); };
    let file = Path::new(path);
    if let Ok(relative) = file.strip_prefix(&target.path) {
        if !relative.as_os_str().is_empty() {
            return relative.to_string_lossy().into_owned();
        }
        if let Some(name) = file.file_name() {
            return name.to_string_lossy().into_owned();
        }
    }
    path.to_owned()
}

impl Browser {
    pub(super) fn lock_owner_row(
        &self,
        owner: &native::Owner,
        index: usize,
        state: &State,
        columns: Option<OwnerColumns>,
        theme: &ThemeSnapshot,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tr = fm_settings::localization::tr;
        let radius = ui_style::CornerRadii::new(theme).row;
        let generation = state.generation;
        let key = owner.key();
        let expanded = state.expanded.contains(&key);
        let id = 71650 + index as u64;
        let name = owner.name();
        let paths = &state.resources[index];
        let count = fm_settings::localization::format("lock.owner.resource_count", &[("count", paths.len().to_string())]);
        let label = format!("{name} · PID {} · {count} · {}", owner.pid,
            tr(if expanded { "lock.owner.collapse" } else { "lock.owner.details" }));
        let select_label = fm_settings::localization::format("lock.owner.select_process", &[
            ("process", name.clone()), ("pid", owner.pid.to_string()),
        ]);
        let focus = self.semantic_focus(id, cx);
        let click_focus = focus.clone();
        let key_focus = focus.clone();
        let action: semantic::Command = Rc::new(move |host, cx| {
            let Some(state) = host.lock_owners.as_mut().filter(|state| state.generation == generation) else { return; };
            if state.owners().iter().any(|owner| owner.key() == key) {
                if !state.expanded.remove(&key) {
                    state.expanded.insert(key);
                    state.scroll.scroll_to_top_of_item(index);
                }
                record(serde_json::json!({
                    "event":"lock_owner_details_toggled","generation":generation,
                    "pid":key.0,"created":key.1,"expanded":state.expanded.contains(&key)
                }));
                cx.notify();
            }
        });
        let click = action.clone();
        let keyboard = action.clone();
        let base = theme.font_size.max(12.);
        let line = detail_line(theme);
        let icon_side = (base * 1.65).clamp(22., 33.);
        let icon = if let Some(file) = owner.image_file.clone() {
            let fallback = crate::ui_icons::bundled_icon_path(&name, false);
            crate::ui_icons::system::visible_icon(
                crate::ui_icons::system::executable(file, None, icon_side, fallback), icon_side,
            ).into_any_element()
        } else {
            div().size(px(icon_side)).rounded(px(radius)).flex_none().flex().items_center().justify_center()
                .bg(ui_style::surface(theme, theme.selected))
                .child(ui_style::glyph(Glyph::Application, base, theme.accent))
                .into_any_element()
        };
        let mut muted = theme.clone();
        muted.text = theme.muted;
        let frame = self.accessibility_frame.as_ref().expect("frame before owner card").clone();
        let item_text = if owner.can_end { count } else { tr("lock.owner.protected").to_owned() };
        let metadata = div().flex_none().flex().text_size(px(theme.details_font_size)).text_color(rgb(theme.muted));
        let metadata = if let Some(columns) = columns {
            metadata.items_center().gap(px(5.))
                .child(div().flex_none().w(columns.pid).text_right().child(owner.pid.to_string()))
                .child(div().flex_none().w(columns.items).text_right().truncate().child(item_text))
        } else {
            metadata.max_w(px(theme.details_font_size * 7.)).flex_col().items_end()
                .child(div().whitespace_nowrap().child(format!("PID {}", owner.pid)))
                .child(div().truncate().max_w_full().child(item_text))
        };
        let mut main = div().id(("lock-owner-heading", id)).flex_1().h_full().min_w_0().flex().items_center().gap(px(7.))
            .px(px(7.)).rounded(px(radius)).track_focus(&focus).tab_stop(true).cursor_pointer()
            .child(ui_style::glyph(if expanded { Glyph::ChevronDown } else { Glyph::ChevronRight }, base * 0.84, theme.muted).flex_shrink_0())
            .child(icon)
            .child(div().flex_1().min_w_0().flex().flex_col()
                .child(div().font_weight(FontWeight::SEMIBOLD).truncate().child(name))
                .child(div().w_full().h(px(line)).overflow_hidden().child(middle_ellipsis::render(
                    if owner.image == "Process details unavailable" { tr("lock.owner.process_restricted").to_owned() } else { owner.image.clone() },
                    &muted,
                ))))
            .child(metadata)
            .on_click(cx.listener(move |host, event: &ClickEvent, window, cx| {
                if !event.is_keyboard() {
                    window.focus(&click_focus);
                    click(host, cx);
                }
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(move |host, event: &KeyDownEvent, window, cx| {
                if key_focus.is_focused(window) && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    if !event.is_held { keyboard(host, cx); }
                    cx.stop_propagation();
                }
            }));
        if owner.image_file.is_some() {
            let path = owner.image.clone();
            let tooltip = theme.clone();
            main = main.tooltip(move |_, cx| cx.new(|_| ui_style::Hint { text: path.clone(), theme: tooltip.clone() }).into());
        }
        let main = semantic::element(main, id, 1, Role::Button, label,
            Some(semantic::Route::Button {key:"lock-owner-details",run:action}), Some(focus), &frame)
            .author_id(format!("fm-owner-{}-{}",key.0,key.1));
        let selected = owner.can_end && state.chosen.contains(&key);
        let selector = self.lock_owner_checkbox(72000 + index as u64, &select_label, selected,
            state.ready(generation) && owner.can_end, false,
            move |host, cx| host.toggle_lock_owner_selection(generation, key, cx), cx);
        let row = div().id(("lock-owner-row", id)).min_w_0().flex_shrink_0().flex().flex_col()
            .child(div().id(("lock-owner-row-surface", id)).w_full().h(px(process_row_height(theme))).min_w_0()
                .pl(px(2.)).flex().items_center().rounded(px(radius))
                .when(expanded, |row| row.bg(ui_style::surface(theme, theme.canvas)))
                .hover(|row| row.bg(ui_style::command_hover_surface(theme, false)))
                .child(selector).child(main));
        if !expanded || paths.is_empty() {
            return row.into_any_element();
        }
        let mut tree = div().ml(px(44.)).mt(px(2.)).mb(px(5.)).pl(px(8.))
            .min_w_0().border_l_1().border_color(rgb(theme.border))
            .flex().flex_col();
        for (offset, &item) in paths.iter().enumerate() {
            let path = item.path(owner).into_owned();
            let kind = item.kind(&path, owner);
            let shown = display_resource(&path, &state.files);
            let hint = fm_settings::localization::format("lock.owner.copy_resource", &[("path", path.clone())]);
            let is_folder = state.files.iter().any(|file| file.path == Path::new(&path))
                && state.report.as_ref().is_some_and(|report| report.coverage.processes_seen > 0);
            let id = 73000 + index as u64 * 256 + offset as u64;
            let copied = state.copied(id);
            let leaf = div().id(("lock-owner-resource", index * 256 + offset))
                .h(px(resource_row_height(theme))).min_w_0().flex_shrink_0().flex().items_center().gap(px(6.))
                .px(px(4.)).rounded(px(radius)).hover(|d| d.bg(ui_style::command_hover_surface(theme, false)))
                .child(crate::ui_icons::bundled_file_icon(&path, is_folder, (base * 1.15).max(14.)))
                .child(div().flex_1().min_w_0().h(px(line)).overflow_hidden().child(middle_ellipsis::render(shown, theme)))
                .child(div().flex_none().w(px(theme.details_font_size * 7.5)).text_right().truncate()
                    .text_size(px(theme.details_font_size)).text_color(rgb(theme.muted)).child(kind.label()))
                .child(ui_style::glyph(if copied { Glyph::Check } else { Glyph::Copy },
                    theme.details_font_size, if copied { theme.accent } else { theme.muted }).flex_none());
            let label = format!("{} · {}", kind.label(), hint);
            tree = tree.child(self.lock_owner_control(id, id, &label, Some(&hint), true, None, leaf,
                move |host, cx| host.copy_owner_text(generation, id, path.clone(), cx), cx));
        }
        row.child(tree).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_paths_deduplicate_and_keep_full_names_for_copy() {
        let path = r"C:\demo\部件\文档.txt";
        let target = LocatedFile { path: r"C:\demo".into(), id: fm_contracts::FileId { volume: 1, object: 2 } };
        let owner = native::Owner {
            pid: 7, created: 100, image: r"C:\demo\app.exe".into(), image_file: None, can_end: true,
            files: vec![LocatedFile { path: path.into(), id: fm_contracts::FileId { volume: 1, object: 3 } }],
            references: vec![path.into(), r"C:\demo\app.exe".into()],
            modules: vec![path.into(), r"C:\demo\lib.dll".into()],
        };
        let mut state = State::new(vec![target], None);
        state.set_report(native::Report { owners: vec![owner], ..Default::default() });
        let owner = &state.owners()[0];
        let paths = &state.resources[0];
        assert_eq!(paths.len(), 3);
        assert!(matches!(paths[0].kind(&paths[0].path(owner), owner), ResourceKind::Image));
        assert!(matches!(paths[1], Resource::Module(_)));
        assert!(matches!(paths[2], Resource::File(_)));
        assert_eq!(paths[2].path(owner), path);
        assert_eq!(display_resource(path, &state.files), r"部件\文档.txt");
        state.fail_query("failed recheck".to_owned());
        assert_eq!(state.selected().count(), 0);
        assert!(!state.ready(state.generation));
        assert!(state.resources.is_empty());
        state.error.clear();
        assert!(state.owners().is_empty());
        assert!(!state.ready(state.generation));
        state.set_report(native::Report::default());
        assert!(state.resources.is_empty());
        assert!(state.expanded.is_empty());
    }
}

#[cfg(feature = "alt204-diagnostic")]
pub(crate) fn diagnostic236(s: &Browser) -> serde_json::Value {
    let Some(state) = s.lock_owners.as_ref() else { return serde_json::Value::Null; };
    serde_json::json!({"generation":state.generation,"busy":state.busy,"error":state.error,
        "drive":state.drive,"expanded":state.expanded,"cancelled":state.lifetime.0.is_cancelled(),
        "cancel_node":cancel_identity::node(state.generation),
        "report":state.report.as_ref().map(|r|serde_json::json!({"scanned":r.scanned,
            "partial":r.partial,"cancelled":r.cancelled,"volume":r.coverage.volume,
            "checked":r.coverage.processes_checked,"restricted":r.coverage.processes_restricted,
            "unresolved":r.coverage.unresolved_handles,"truncated":r.coverage.truncated,
            "owners":r.owners.iter().enumerate().map(|(i,o)|serde_json::json!({"pid":o.pid,
                "created":o.created,"files":o.files,"references":o.references,"modules":o.modules,"can_end":o.can_end,
                "node":71650+i as u64})).collect::<Vec<_>>() }))})
}
