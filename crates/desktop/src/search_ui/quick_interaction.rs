//! Keyboard and context actions for the launcher's rendered result order.
use super::*;
use crate::{preview_window::FileInformation, semantic};
use std::time::Instant;

#[derive(Clone)]
pub(super) enum Item {
    File(fm_contracts::Entry),
    Packaged(fm_platform_windows::program_catalog::packaged::App),
}

impl Item {
    fn file(&self) -> Option<&fm_contracts::Entry> {
        match self {
            Self::File(entry) => Some(entry),
            Self::Packaged(_) => None,
        }
    }

    fn name(&self) -> &str {
        match self {
            Self::File(entry) => &entry.name,
            Self::Packaged(app) => &app.label,
        }
    }
}

#[derive(Clone)]
pub(super) struct ResultRow {
    pub focus: String,
    pub key: String,
    pub item: Item,
    pub slot: usize,
    pub open: Option<semantic::Command>,
    pub reveal: Option<semantic::Command>,
    pub copy: Option<semantic::Command>,
    pub open_with: Option<semantic::Command>,
    pub properties: Option<semantic::Command>,
    pub narrow: Option<QuickFolder>,
    pub select: Option<semantic::Command>,
    pub context: Option<QuickContext>,
    pub excerpt: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SideMode {
    Preview,
    Actions,
}

#[derive(Clone)]
struct Side {
    key: String,
    mode: SideMode,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct PathTarget {
    result: ResultIdentity,
    window: WindowId,
    key: String,
    file: fm_contracts::LocatedFile,
    slot: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct VisualCandidate {
    pub key: String,
    pub openable: bool,
    pub host_selected: bool,
    pub focused: bool,
}

/// Resolve the single visually selected row key for the Quick Launcher so at most
/// one row can ever appear selected across query editing, keyboard list navigation,
/// side preview interaction, and unfocused/toolbar states.
pub(super) fn resolve_visual_selected(
    candidates: &[VisualCandidate],
    keyboard_row: Option<&str>,
    side_key: Option<&str>,
    editor_focused: bool,
) -> Option<String> {
    if let Some(row) = candidates.iter().find(|c| c.focused) {
        return Some(row.key.clone());
    }
    if let Some(key) = keyboard_row
        && candidates.iter().any(|c| c.key == key)
    {
        return Some(key.to_owned());
    }
    if !editor_focused
        && let Some(key) = side_key
        && candidates.iter().any(|c| c.key == key)
    {
        return Some(key.to_owned());
    }
    if editor_focused {
        return candidates.iter().find(|c| c.openable).map(|c| c.key.clone());
    }
    candidates
        .iter()
        .find(|c| c.host_selected)
        .or_else(|| candidates.iter().find(|c| c.openable))
        .map(|c| c.key.clone())
}

// The editor keeps real focus for text input. Its default highlight is an
// Enter/arrow anchor, not an explicit selection for the Space preview.
fn result_target(
    key: &str,
    focused: Option<usize>,
    len: usize,
    page_size: usize,
    openable: impl Fn(usize) -> bool,
) -> Option<usize> {
    let focused = focused.filter(|&index| index < len);
    let current = || focused.or_else(|| (0..len).find(|&index| openable(index)));
    match key {
        "enter" | "right" | "menu" | "f10" => current(),
        "space" => focused,
        "down" => {
            let start = current()?;
            (start + 1..len).find(|&index| openable(index)).or(Some(start))
        }
        "up" if focused.is_none() => (0..len).rfind(|&index| openable(index)),
        "up" => {
            let start = focused?;
            (0..start).rfind(|&index| openable(index)).or(Some(start))
        }
        _ => crate::views::navigation::destination(key, focused, len, 1, page_size),
    }
}

#[derive(Default)]
pub(super) struct Interaction {
    pub rows: Vec<ResultRow>,
    pub query: Option<SavedSearch>,
    side: Option<Side>,
    keyboard_row: Option<String>,
    visual_selected: Option<String>,
    path_result: Option<ResultIdentity>,
    path_clicks: quick_path_click::State<PathTarget>,
}

fn shortcut(modifiers: Modifiers, key: &str) -> Option<usize> {
    if !modifiers.control || modifiers.shift || modifiers.alt || modifiers.platform {
        return None;
    }
    let bytes = key.as_bytes();
    match bytes {
        [digit @ b'1'..=b'9'] => Some(usize::from(digit - b'1')),
        _ => None,
    }
}

fn rank_hint(rank: usize) -> Option<&'static str> {
    ["↵", "Ctrl+2", "Ctrl+3", "Ctrl+4", "Ctrl+5", "Ctrl+6", "Ctrl+7", "Ctrl+8", "Ctrl+9"]
        .get(rank).copied()
}

pub(crate) fn pane_width(width: f32, gap: f32) -> f32 {
    (width * 0.50).min(420.).min((width - gap - 150.).max(0.))
}

impl Interaction {
    pub fn reset(&mut self) {
        self.rows.clear();
        self.query = None;
        self.side = None;
        self.keyboard_row = None;
        self.visual_selected = None;
        self.path_result = None;
        self.path_clicks.cancel();
    }

    pub fn begin_projection(&mut self, query: Option<SavedSearch>, path_result: Option<ResultIdentity>) {
        if self.query != query || self.path_result != path_result {
            self.path_clicks.cancel();
        }
        if self.query != query {
            self.side = None;
            self.keyboard_row = None;
        }
        self.query = query;
        self.path_result = path_result;
        self.visual_selected = None;
        self.rows.clear();
    }

    pub(super) fn path_target(&self, key: &str, w: &Window) -> Option<PathTarget> {
        let result = self.path_result?;
        let row = self.rows.iter().find(|row| row.key == key && row.narrow.is_some())?;
        Some(PathTarget { result, window: w.window_handle().window_id(), key: key.to_owned(),
            file: row.item.file()?.file.clone(), slot: row.slot })
    }

    fn side_row(&self) -> Option<(&Side, &ResultRow)> {
        let side = self.side.as_ref()?;
        self.rows.iter().find(|row| row.key == side.key).map(|row| (side, row))
    }
}

#[derive(Clone)]
enum ItemAction {
    Tool(fm_settings::external_tools::Tool),
    Open,
    Preview,
    Reveal,
    CopyPath,
    CopyName,
    OpenWith,
    Properties,
    SearchParent,
    FileMenu,
}

impl ItemAction {
    fn label(&self, item: &Item) -> String {
        fm_settings::localization::tr(match self {
            Self::Tool(tool) => return tool.label(),
            Self::Open => "打开",
            Self::Preview => "预览",
            Self::Reveal => "打开所在位置",
            Self::CopyPath => "复制完整路径",
            Self::CopyName if matches!(item, Item::Packaged(_)) => "launcher.copy_app_name",
            Self::CopyName => "launcher.copy_name",
            Self::OpenWith => "打开方式",
            Self::Properties => "属性",
            Self::SearchParent => "launcher.search_parent",
            Self::FileMenu => "更多文件操作",
        }).to_owned()
    }

    fn glyph(&self) -> ui_catalog::Glyph {
        match self {
            Self::Tool(tool) => crate::external_tools::glyph(tool),
            Self::Open => ui_catalog::Glyph::Open,
            Self::Preview => ui_catalog::Glyph::Preview,
            Self::Reveal => ui_catalog::Glyph::Folder,
            Self::CopyPath => ui_catalog::Glyph::Link,
            Self::CopyName => ui_catalog::Glyph::Copy,
            Self::OpenWith => ui_catalog::Glyph::OpenWith,
            Self::Properties => ui_catalog::Glyph::Info,
            Self::SearchParent => ui_catalog::Glyph::Search,
            Self::FileMenu => ui_catalog::Glyph::More,
        }
    }
}

fn action_height(t: &ThemeSnapshot) -> f32 {
    (t.details_font_size * 1.6 + 6.).max(26.)
}

fn actions(row: &ResultRow,cx:&App) -> Vec<ItemAction> {
    let mut actions = vec![ItemAction::Open, ItemAction::Preview];
    if row.reveal.is_some() { actions.push(ItemAction::Reveal); }
    if row.copy.is_some() { actions.push(ItemAction::CopyPath); }
    actions.push(ItemAction::CopyName);
    if row.open_with.is_some() { actions.push(ItemAction::OpenWith); }
    if row.properties.is_some() { actions.push(ItemAction::Properties); }
    if row.narrow.is_some() { actions.push(ItemAction::SearchParent); }
    if let Some(entry)=row.item.file().filter(|e|!e.is_dir) {
        actions.extend(crate::external_tools::actions(std::slice::from_ref(&entry.file),cx).into_iter().map(ItemAction::Tool));
    }
    if row.context.is_some() { actions.push(ItemAction::FileMenu); }
    actions
}

impl SearchPanel {
    fn can_route_quick(&self, cx: &App) -> bool {
        self.active && !self.quick_size_frozen && self.surface == Surface::Quick
            && self.popup.is_none() && !self.content_menu.open && !self.host_menu_requested
            && self.query.read(cx).edit_menu_height(cx) == 0.
            && !self.composing(cx)
            && self.quick_interaction.query.as_ref().is_some_and(|draft| *draft == self.snapshot(cx))
    }

    pub(crate) fn cancel_quick_path(&mut self) {
        self.quick_interaction.path_clicks.cancel();
    }

    pub(super) fn quick_path_input(&self, cx: &Context<Self>) -> AnyElement {
        let move_ptr = cx.weak_entity();
        let up_ptr = move_ptr.clone();
        let wheel = move_ptr.clone();
        canvas(|_, _, _| (), move |_, (), window, _| {
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture { return; }
                let _ = move_ptr.update(cx, |panel, cx| {
                    let pos = [f32::from(event.position.x), f32::from(event.position.y)];
                    if panel.quick_interaction.path_clicks.move_pointer(
                        pos,
                        crate::item_interaction::click_timing(window.scale_factor()),
                    ) {
                        cx.notify();
                    }
                });
            });
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                if phase != DispatchPhase::Capture || event.button != MouseButton::Left { return; }
                let _ = up_ptr.update(cx, |panel, cx| {
                    if panel.quick_interaction.path_clicks.release_pointer() {
                        cx.notify();
                    }
                });
            });
            window.on_mouse_event(move |_: &ScrollWheelEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    let _ = wheel.update(cx, |panel, cx| {
                        if panel.quick_interaction.path_clicks.cancel() {
                            cx.notify();
                        }
                    });
                }
            });
        }).absolute().size_full().into_any_element()
    }

    fn quick_path_row(&self, target: &PathTarget, w: &Window, cx: &App) -> Option<&ResultRow> {
        if !w.is_window_active() || !self.can_route_quick(cx) || self.quick_context.is_some()
            || self.quick_interaction.path_target(&target.key, w).as_ref() != Some(target)
        { return None; }
        self.quick_interaction.rows.iter().find(|row| row.key == target.key)
    }

    pub(super) fn begin_quick_path_hold(
        &mut self,
        target: &PathTarget,
        depth: usize,
        event: &MouseDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.click_count != 1 || self.composing(cx) {
            self.quick_interaction.path_clicks.cancel();
            return;
        }
        if self.quick_path_row(target, w, cx).and_then(|row| row.narrow.as_ref()).is_none() {
            return;
        }
        let origin = [f32::from(event.position.x), f32::from(event.position.y)];
        let (token, delay) = self.quick_interaction.path_clicks.begin_hold(
            target.clone(),
            depth,
            origin,
            Instant::now(),
        );
        // Start the first paint here. The path control schedules subsequent
        // progress frames while the pointer is held.
        cx.notify();
        let timer = cx.background_executor().timer(delay);
        cx.spawn_in(w, async move |panel, cx| {
            timer.await;
            let _ = cx.update(|w, cx| {
                let _ = panel.update(cx, |panel, cx| panel.finish_quick_path(token, w, cx));
            });
        })
        .detach();
    }

    pub(super) fn quick_path_hold_progress(
        &self,
        target: &PathTarget,
        depth: usize,
    ) -> Option<f32> {
        self.quick_interaction
            .path_clicks
            .hold_progress(target, depth, Instant::now())
    }

    pub(super) fn quick_path_click(&mut self, target: &PathTarget, _depth: usize, event: &ClickEvent,
        w: &mut Window, cx: &mut Context<Self>) {
        let ClickEvent::Mouse(mouse) = event else { return; };
        if !event.standard_click() || mouse.down.click_count != mouse.up.click_count { return; }
        let Some(open) = self.quick_path_row(target, w, cx).and_then(|row| row.open.clone()) else { return; };
        match self.quick_interaction.path_clicks.take_click_action(target, mouse.up.click_count) {
            quick_path_click::ClickOutcome::ConsumedByLongPress => {}
            quick_path_click::ClickOutcome::Open => self.dispatch(Action::Host(Some(open)), cx),
            quick_path_click::ClickOutcome::SelectRow => {
                self.quick_follow_clicked(&target.key, w, cx);
            }
        }
    }

    fn finish_quick_path(&mut self, token: u64, w: &Window, cx: &mut Context<Self>) {
        let Some((target, depth)) = self.quick_interaction.path_clicks.finish_hold(token) else { return; };
        let Some(run) = self.quick_path_row(&target, w, cx).and_then(|row| row.narrow.clone()) else { return; };
        self.dispatch(Action::Host(Some(Rc::new(move |host, cx| run(depth, host, cx)))), cx);
        cx.notify();
    }

    pub(crate) fn launcher_preview_file(&self, cx: &App) -> Option<fm_contracts::LocatedFile> {
        let (side, row) = self.quick_interaction.side_row()?;
        let entry = row.item.file()?;
        (self.can_route_quick(cx) && side.mode == SideMode::Preview && row.select.is_some())
            .then(|| entry.file.clone())
    }

    pub(super) fn register_quick_result(&mut self, row: ResultRow) -> Option<&'static str> {
        if self.quick_interaction.query.is_none() { return None; }
        let hint = row.open.is_some().then(|| rank_hint(self.quick_interaction.rows.len())).flatten();
        self.quick_interaction.rows.push(row);
        hint
    }

    // Keep the real input focused so Windows can deliver the first keystroke
    // (including an IME composition) to the query after using the result list.
    fn arm_quick_result(&mut self, key: &str, w: &mut Window, cx: &mut Context<Self>) {
        let editor = self.query.read(cx).focus.clone();
        let entering = self.quick_interaction.keyboard_row.is_none() || !editor.is_focused(w);
        self.quick_interaction.keyboard_row = Some(key.to_owned());
        w.focus(&editor);
        if entering {
            self.query.update(cx, |input, cx| { input.select_all(); cx.notify(); });
        }
    }

    pub(super) fn update_quick_visual_selected(
        &mut self,
        candidates: &[VisualCandidate],
        w: &Window,
        cx: &App,
    ) {
        let editor_focused = self.query.read(cx).focus.is_focused(w);
        let keyboard_row = self.quick_interaction.keyboard_row.as_deref();
        let side_key = self.quick_interaction.side.as_ref().map(|s| s.key.as_str());
        self.quick_interaction.visual_selected =
            resolve_visual_selected(candidates, keyboard_row, side_key, editor_focused);
    }

    pub(super) fn quick_visual_selected(&self, key: &str) -> bool {
        self.quick_interaction.visual_selected.as_deref() == Some(key)
    }

    pub(super) fn quick_list_active(&self, w: &Window, cx: &App) -> bool {
        if self.query.read(cx).focus.is_focused(w) {
            return self.quick_interaction.keyboard_row.is_some();
        }
        self.quick_interaction.rows.iter().any(|row|
            self.controls.get(&row.focus).is_some_and(|focus| focus.is_focused(w)))
    }

    pub(super) fn return_to_quick_editing(&mut self, cx: &mut Context<Self>) {
        if self.quick_interaction.keyboard_row.take().is_some() { cx.notify(); }
    }

    fn focus_quick_result(&mut self, row: &ResultRow, w: &mut Window, cx: &mut Context<Self>) {
        self.arm_quick_result(&row.key, w, cx);
        self.quick_scroll.scroll_to_item(row.slot);
        if let Some(select) = &row.select {
            self.dispatch(Action::Host(Some(select.clone())), cx);
        }
        cx.notify();
    }

    pub(super) fn quick_side_for(&mut self, key: &str, mode: SideMode, w: &mut Window, cx: &mut Context<Self>) {
        self.cancel_quick_path();
        if !self.can_route_quick(cx) { return; }
        let Some(row) = self.quick_interaction.rows.iter().find(|row| row.key == key && row.open.is_some()).cloned() else { return; };
        self.focus_quick_result(&row, w, cx);
        self.quick_interaction.side = Some(Side { key: row.key, mode });
        if mode == SideMode::Actions {
            self.pending_focus = Some("quick-action-0".into());
        }
        cx.notify();
    }

    pub(super) fn quick_follow_clicked(&mut self, key: &str, w: &mut Window, cx: &mut Context<Self>) {
        if !self.can_route_quick(cx) { return; }
        if !self.quick_interaction.rows.iter().any(|row| row.key == key && row.open.is_some()) { return; }
        self.arm_quick_result(key, w, cx);
        if let Some(side) = self.quick_interaction.side.as_mut().filter(|side| side.mode == SideMode::Preview) {
            side.key = key.to_owned();
        }
        cx.notify();
    }

    fn close_quick_side(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(side) = self.quick_interaction.side.take() else { return false; };
        if self.quick_interaction.rows.iter().any(|row| row.key == side.key) {
            self.arm_quick_result(&side.key, w, cx);
        } else {
            self.return_to_quick_editing(cx);
            w.focus(&self.query.read(cx).focus);
        }
        if self.pending_focus.as_deref().is_some_and(|key| key.starts_with("quick-action-")) {
            self.pending_focus = None;
        }
        cx.notify();
        true
    }

    fn run_quick_item(&mut self, key: &str, item: ItemAction, w: &mut Window, cx: &mut Context<Self>) {
        if !self.can_route_quick(cx) { return; }
        let Some(row) = self.quick_interaction.rows.iter().find(|row| row.key == key).cloned() else { return; };
        let command = match item {
            ItemAction::Tool(tool)=>{
                let Some(entry)=row.item.file().filter(|e|!e.is_dir)else{return};
                let file=entry.file.clone();
                Some(Rc::new(move|host:&mut crate::Browser,cx:&mut Context<crate::Browser>|host.run_tool(tool.clone(),vec![file.clone()],cx)) as semantic::Command)
            }
            ItemAction::Open => row.open,
            ItemAction::Reveal => row.reveal,
            ItemAction::CopyPath => row.copy,
            ItemAction::OpenWith => row.open_with,
            ItemAction::Properties => row.properties,
            ItemAction::CopyName => {
                cx.write_to_clipboard(ClipboardItem::new_string(row.item.name().to_owned()));
                self.close_quick_side(w, cx);
                return;
            }
            ItemAction::SearchParent => {
                let Some(run) = row.narrow else { return; };
                let Some(host) = self.host.clone() else { return; };
                self.close_quick_side(w, cx);
                let _ = host.update(cx, |host, cx| run(0, host, cx));
                return;
            }
            ItemAction::Preview => {
                self.quick_side_for(key, SideMode::Preview, w, cx);
                return;
            }
            ItemAction::FileMenu => {
                let Some(context) = row.context else { return; };
                let Some(host) = self.host.clone() else { return; };
                self.close_quick_side(w, cx);
                let anchor = point(px(14.), px(66.));
                let _ = host.update(cx, |host, cx| context(anchor, w, host, cx));
                return;
            }
        };
        if let Some(command) = command {
            self.close_quick_side(w, cx);
            self.dispatch(Action::Host(Some(command)), cx);
        }
    }

    pub(super) fn quick_keyboard(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if !self.can_route_quick(cx) { return; }
        let key = e.keystroke.key.as_str();
        let modifiers = e.keystroke.modifiers;
        let editor = self.query.read(cx).focus.is_focused(w);
        let focused = self.quick_interaction.rows.iter().position(|row| {
            if editor {
                self.quick_interaction.keyboard_row.as_deref() == Some(row.key.as_str())
            } else {
                self.controls.get(&row.focus).is_some_and(|focus| focus.is_focused(w))
            }
        });
        let editing = editor && focused.is_none();
        if let Some(rank) = shortcut(modifiers, key) {
            if let Some((side, row)) = self.quick_interaction.side_row().filter(|(side, _)| side.mode == SideMode::Actions) {
                if !e.is_held {
                    let key = side.key.clone();
                    if let Some(item) = actions(row,cx).get(rank).cloned() {
                        self.run_quick_item(&key, item, w, cx);
                    }
                }
                cx.stop_propagation();
                return;
            }
            if let Some(row) = self.quick_interaction.rows.get(rank).cloned() {
                if !e.is_held && row.open.is_some() { self.run_quick_item(&row.key, ItemAction::Open, w, cx); }
                cx.stop_propagation();
            }
            return;
        }

        if modifiers.modified() && !(key == "f10" && modifiers.shift && !modifiers.control
            && !modifiers.alt && !modifiers.platform) { return; }

        if let Some((side, row)) = self.quick_interaction.side_row()
            && side.mode == SideMode::Actions && !editor && focused.is_none()
            && actions(row,cx).iter().enumerate().any(|(i, _)| self.controls.get(&format!("quick-action-{i}"))
                .is_some_and(|focus| focus.is_focused(w)))
        {
            let key_row = row.key.clone();
            let entries = actions(row,cx);
            let active = (0..entries.len()).find(|i| self.controls.get(&format!("quick-action-{i}"))
                .is_some_and(|focus| focus.is_focused(w))).unwrap_or(0);
            match key {
                "left" | "escape" => { self.close_quick_side(w, cx); }
                "up" | "down" | "home" | "end" => {
                    let next = match key {
                        "up" => active.saturating_sub(1),
                        "down" => (active + 1).min(entries.len() - 1),
                        "end" => entries.len() - 1,
                        _ => 0,
                    };
                    if let Some(focus) = self.controls.get(&format!("quick-action-{next}")) { w.focus(focus); }
                    cx.notify();
                }
                "enter" | "space" => {
                    if !e.is_held {
                        if let Some(action) = entries.get(active).cloned() {
                            self.run_quick_item(&key_row, action, w, cx);
                        }
                    }
                }
                _ => return,
            }
            cx.stop_propagation();
            return;
        }

        if !editor && focused.is_none() { return; }
        let rows = &self.quick_interaction.rows;
        let target = result_target(key, focused, rows.len(), self.quick_page_size, |i| rows[i].open.is_some());
        match key {
            "enter" => {
                let Some(row) = target.and_then(|i| rows.get(i)).filter(|row| row.open.is_some()).cloned() else { return; };
                if !e.is_held { self.run_quick_item(&row.key, ItemAction::Open, w, cx); }
            }
            "space" => {
                let Some(row) = target.and_then(|i| rows.get(i)).filter(|row| row.open.is_some()).cloned() else {
                    return;
                };
                if !e.is_held && !self.close_quick_side(w, cx) {
                    self.quick_side_for(&row.key, SideMode::Preview, w, cx);
                }
            }
            "right" | "menu" | "f10" if !editing => {
                if !e.is_held {
                    if let Some(row) = target.and_then(|i| rows.get(i)).cloned() {
                        self.quick_side_for(&row.key, SideMode::Actions, w, cx);
                    }
                }
            }
            "left" if !editing => {
                if !self.close_quick_side(w, cx) {
                    self.return_to_quick_editing(cx);
                    w.focus(&self.query.read(cx).focus);
                }
            }
            "up" | "down" | "pageup" | "pagedown" | "home" | "end" if !editing || !matches!(key, "home" | "end") => {
                let Some(index) = target else { return; };
                let Some(row) = rows.get(index).cloned() else { return; };
                if self.quick_interaction.side.as_ref().is_some_and(|side| side.mode == SideMode::Preview) {
                    self.quick_side_for(&row.key, SideMode::Preview, w, cx);
                } else {
                    self.focus_quick_result(&row, w, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    pub(crate) fn quick_back(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        self.close_quick_side(w, cx)
    }

    pub(super) fn quick_actions_open(&self, cx: &App) -> bool {
        self.can_route_quick(cx) && self.quick_interaction.side_row().is_some_and(|(side, _)| side.mode == SideMode::Actions)
    }

    pub(super) fn quick_side_open(&self, cx: &App) -> bool {
        self.can_route_quick(cx) && self.quick_interaction.side_row().is_some()
    }

    pub(super) fn quick_side_min_height(&self, t: &ThemeSnapshot,cx:&App) -> f32 {
        let Some((side, row)) = self.quick_interaction.side_row() else { return 0.; };
        match side.mode {
            SideMode::Preview => (t.details_font_size * 18.).max(268.),
            SideMode::Actions => ((action_height(t) + 2.) * actions(row,cx).len() as f32 + t.gap * 1.3).max(215.),
        }
    }

    pub(super) fn quick_side_body(&mut self, width: f32, height: f32,
        inspector: Option<(fm_contracts::LocatedFile, AnyElement)>, w: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.can_route_quick(cx) { return None; }
        let (side, row) = self.quick_interaction.side_row()?;
        let row = row.clone();
        let side = side.clone();
        if side.mode == SideMode::Preview && let Some(entry) = row.item.file()
            && let Some((_, element)) = inspector.filter(|(file, _)| *file == entry.file) {
            return Some(element);
        }
        let t = self.theme.read(cx).clone();
        let (icon, details) = match &row.item {
            Item::Packaged(app) => {
                let icon = crate::ui_icons::system::packaged_app(app.id.clone(), 24.);
                let details = div().w_full().min_w_0().flex().flex_col().gap(px(t.gap * 0.5))
                    .child(fm_settings::localization::tr("launcher.windows_app"))
                    .child(crate::ui_elided_label::label(app.package_name().to_owned(), t.details_font_size,
                        crate::ui_elided_label::Elide::Middle));
                (icon.into_any_element(), details.into_any_element())
            }
            Item::File(entry) => {
                let info = FileInformation::from_entry(entry);
                let pending = side.mode == SideMode::Preview && row.select.is_some() && !entry.is_dir;
                let details = if let Some(excerpt) = row.excerpt.as_deref().filter(|_| side.mode == SideMode::Preview) {
                    div().w_full().min_w_0().whitespace_normal().line_height(relative(1.45))
                        .child(excerpt.to_owned()).into_any_element()
                } else if pending {
                    crate::preview_window::preview_text(fm_settings::localization::tr("正在加载预览…"), false, &t).into_any_element()
                } else {
                    crate::preview_window::launcher_information_view(&entry.file, Some(&info),
                        &fm_contracts::UiText::Verbatim(String::new()), None, &t).into_any_element()
                };
                (crate::ui_icons::launcher_entry_icon(entry, true, 24.).into_any_element(), details)
            }
        };
        let content = div().id("quick-item-side").w(px(width)).h(px(height)).flex_shrink_0().min_h_0()
            .overflow_y_scroll().flex().flex_col().gap(px(t.gap * 0.65)).p(px(t.gap))
            .rounded(px(ui_style::CornerRadii::new(&t).surface)).border_1().border_color(quick_hairline(&t))
            .bg(ui_style::role_surface(&t, ui_style::SurfaceRole::Floating))
            .child(div().w_full().flex().items_center().gap(px(t.gap * 0.7)).min_w_0()
                .pb(px(t.gap * 0.45)).border_b_1().border_color(quick_hairline(&t))
                .child(icon)
                .child(div().min_w_0().flex_1().overflow_hidden().font_weight(FontWeight::SEMIBOLD)
                    .child(crate::ui_elided_label::label(row.item.name().to_owned(), t.details_font_size,
                        crate::ui_elided_label::Elide::Middle))))
            .child(details);
        if side.mode == SideMode::Preview { return (width >= 80.).then_some(content.into_any_element()); }
        let mut list = div().id("quick-action-list").min_w_0().flex_1().h(px(height))
            .overflow_y_scroll().flex().flex_col().gap(px(2.)).p(px(t.gap * 0.65))
            .rounded(px(ui_style::CornerRadii::new(&t).surface)).border_1().border_color(quick_hairline(&t))
            .bg(ui_style::role_surface(&t, ui_style::SurfaceRole::Floating));
        for (i, action) in actions(&row,cx).into_iter().enumerate() {
            let focus = self.focus_handle(&format!("quick-action-{i}"), false, w, cx);
            if self.pending_focus.as_deref() == Some(format!("quick-action-{i}").as_str()) {
                self.pending_focus = None;
                w.focus(&focus);
            }
            let key = row.key.clone();
            let native_key = key.clone();
            let weak = cx.weak_entity();
            let window = w.window_handle();
            let click_action=action.clone();
            let item = div().id(("quick-side-action", i)).track_focus(&focus).tab_stop(true).cursor_pointer()
                .flex_none().h(px(action_height(&t)))
                .px(px(t.gap * 0.7)).flex().items_center().gap(px(t.gap * 0.7)).min_w_0()
                .rounded(px(ui_style::CornerRadii::new(&t).row))
                .focus(|d| d.bg(rgb(quick_selected_ink(&t))))
                .hover(|d| d.bg(rgb(quick_hover_ink(&t))))
                .child(ui_style::glyph(action.glyph(), 15., t.accent))
                .child(div().flex_1().min_w_0().truncate().child(action.label(&row.item)))
                .children(rank_hint(i).filter(|_| width >= 118.).map(|hint|
                    quick_keycap(hint, &t).text_size(px(t.details_font_size * 0.82))))
                .on_click(cx.listener(move |panel, e: &ClickEvent, w, cx| {
                    if !e.is_keyboard() { panel.run_quick_item(&key, click_action.clone(), w, cx); }
                    cx.stop_propagation();
                }));
            let item = if let Some(frame) = self.frame.as_ref() {
                semantic::element(item, 54970 + i as u64, 54100,
                    fm_platform_windows::accessibility::Role::MenuItem, action.label(&row.item),
                    Some(semantic::Route::Button { key: "launcher-item-action", run: Rc::new(move |_, cx| {
                        let weak = weak.clone();
                        let native_key = native_key.clone();
                        let action=action.clone();
                        cx.defer(move |cx| {
                            let _ = window.update(cx, |_, w, cx| {
                                let _ = weak.update(cx, |panel, cx| panel.run_quick_item(&native_key, action.clone(), w, cx));
                            });
                        });
                    }) }), Some(focus), frame).focus_outline(false).into_any_element()
            } else { item.into_any_element() };
            list = list.child(item);
        }
        Some(div().size_full().min_h_0().min_w_0().flex().gap(px(t.gap))
            .child(list).children((width >= 118.).then_some(content)).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launcher_ranks_use_control_and_do_not_bind_windows_or_typing() {
        let ctrl = Modifiers { control: true, ..Default::default() };
        assert_eq!(shortcut(ctrl, "1"), Some(0));
        assert_eq!(shortcut(ctrl, "9"), Some(8));
        assert_eq!(rank_hint(1), Some("Ctrl+2"));
        assert_eq!(rank_hint(9), None);
        for text in ["0", "10", "q", " "] { assert_eq!(shortcut(ctrl, text), None); }
        assert_eq!(shortcut(Modifiers { platform: true, ..Default::default() }, "2"), None);
        assert_eq!(shortcut(Modifiers { alt: true, ..ctrl }, "2"), None);
    }

    #[test]
    fn launcher_first_down_advances_from_the_implicit_enter_target() {
        let rows = [true, true, true];
        let key = |key, focused| result_target(key, focused, rows.len(), 2, |i| rows[i]);
        assert_eq!(key("enter", None), Some(0));
        let second = key("down", None);
        assert_eq!(second, Some(1));
        assert_eq!(key("enter", second), Some(1));
        assert_eq!(key("down", second), Some(2));
        assert_eq!(key("down", Some(2)), Some(2));
        assert_eq!(key("up", second), Some(0));
        assert_eq!(key("up", None), Some(2));
    }

    #[test]
    fn launcher_space_requires_an_explicit_row_even_with_a_default_highlight() {
        let key = |key, focused| result_target(key, focused, 3, 2, |_| true);
        assert_eq!(key("space", None), None);
        assert_eq!(key("space", key("down", None)), Some(1));
        // Editing again clears the explicit row, including after a query change.
        assert_eq!(key("space", None), None);
        assert_eq!(key("down", None), Some(1));
        assert_eq!(key("space", Some(9)), None);
    }

    #[test]
    fn launcher_arrows_follow_rendered_order_and_skip_unavailable_rows() {
        let rows = [false, true, false, true, false];
        let key = |key, focused| result_target(key, focused, rows.len(), 3, |i| rows[i]);
        assert_eq!(key("enter", None), Some(1));
        assert_eq!(key("down", None), Some(3));
        assert_eq!(key("up", Some(3)), Some(1));
        assert_eq!(key("down", Some(3)), Some(3));
        assert_eq!(key("up", Some(1)), Some(1));
        assert_eq!(key("down", Some(9)), Some(3));
        assert_eq!(key("pagedown", Some(1)), Some(4));
        assert_eq!(key("pageup", Some(3)), Some(0));
    }

    #[test]
    fn launcher_empty_and_single_result_never_move_outside_the_list() {
        for key in ["up", "down", "enter"] {
            assert_eq!(result_target(key, None, 0, 3, |_| panic!("empty list")), None);
            assert_eq!(result_target(key, None, 2, 3, |_| false), None);
            assert_eq!(result_target(key, None, 1, 3, |_| true), Some(0));
        }
    }

    #[test]
    fn visual_selection_is_always_unique_across_preview_and_editing_focus() {
        let rows = vec![
            VisualCandidate { key: "r0".into(), openable: true, host_selected: false, focused: false },
            VisualCandidate { key: "r1".into(), openable: true, host_selected: true, focused: false },
            VisualCandidate { key: "r2".into(), openable: true, host_selected: false, focused: false },
        ];
        // Returning to query editing clears keyboard_row; only default Enter target (r0) highlights, not stale r1.
        assert_eq!(
            resolve_visual_selected(&rows, None, None, true).as_deref(),
            Some("r0")
        );
        // Clicking inside right-side Preview pane blurs query while keyboard_row/side remain on r1: only r1 highlights!
        assert_eq!(
            resolve_visual_selected(&rows, Some("r1"), Some("r1"), false).as_deref(),
            Some("r1")
        );
        // Unfocused with no keyboard_row keeps host_selected (r1) alone without also lighting r0.
        assert_eq!(
            resolve_visual_selected(&rows, None, None, false).as_deref(),
            Some("r1")
        );
        // Direct focus on r2 always wins alone.
        let mut focused_rows = rows.clone();
        focused_rows[2].focused = true;
        assert_eq!(
            resolve_visual_selected(&focused_rows, Some("r1"), Some("r1"), false).as_deref(),
            Some("r2")
        );
    }
}
