//! Approved Home panels project real references; no file enumeration or sample data.
use super::*;
#[path = "home_layout.rs"]
pub(super) mod layout;
pub(super) use layout::{tile_columns, TILE_ICON};
use layout::{LowerLayout, RecentView};
use fm_settings::localization::tr;
use interactions::HOME_ACTION_BASE;

const LOCATION_NODE: u64 = (1 << 43) + 64000;

pub(super) fn section_title(title: &str, t: &ThemeSnapshot) -> Div {
    div().flex_none().whitespace_nowrap()
        .text_size(px(t.font_size * 1.15)).font_weight(FontWeight::SEMIBOLD)
        .child(fm_settings::localization::placeholder(title))
}

pub(super) fn section(title: &str, columns: u16, items: Vec<AnyElement>,
    empty: &str, tools: Option<AnyElement>, t: &ThemeSnapshot) -> Div {
    let is_empty = items.is_empty();
    // Keep the page's tracks even when this group has only one item.
    div().w_full().flex().flex_col().flex_shrink_0().gap(px(t.gap * 1.5))
        .border_t_1().border_color(rgb(ui_style::blend(t.border, t.canvas, 0.50))).pt(px(t.gap * 2.))
        .child(div().w_full().min_w_0().min_h(px(ui_style::Metrics::new(t).control_height)).flex_none()
            .flex().flex_wrap().items_center().justify_between().gap(px(t.gap))
            .child(section_title(title, t))
            .children(tools.map(|tool|div().flex_none().flex().items_center().child(tool))))
        .when(!is_empty, |d| d.child(div().w_full().min_w_0().flex_none().grid().grid_cols(columns)
            .gap(px(t.gap * 2.)).children(items)))
        .when(is_empty && !empty.is_empty(), |d| d.child(div().text_color(rgb(t.muted))
            .child(fm_settings::localization::placeholder(empty).to_owned())))
}

fn location_content(icon: AnyElement, size: f32, t: &ThemeSnapshot) -> Div {
    div().flex_1().min_w_0().flex().items_center().gap(px(t.gap * 1.5))
        .child(div().size(px(size)).flex_none().flex().items_center().justify_center().child(icon))
}

pub(super) fn tile(id: impl Into<ElementId>, enabled: bool, icon: AnyElement, lines: Div,
    trailing: Option<Div>, t: &ThemeSnapshot) -> Stateful<Div> {
    let content = location_content(icon, TILE_ICON, t)
        .child(lines.flex_1().min_w_0().flex().flex_col().gap(px(t.gap * 0.5)))
        .children(trailing);
    ui_style::choice_card(t, ui_style::ChoiceCardState {selected: false, enabled})
        .id(id).w_full().min_w_0().h(px(layout::tile_height(t.font_size, t.details_font_size, t.gap)))
        .overflow_hidden().flex_none().flex().items_center().px(px(t.gap * 2.)).py(px(t.gap))
        .bg(ui_style::surface(t, t.panel))
        .border_1().border_color(rgb(ui_style::blend(t.border, t.panel, 0.56)))
        .rounded(px(ui_style::Metrics::new(t).card_radius.min(10.)))
        .shadow(vec![ui_style::elevation::control(t)]).child(content)
}

struct Location {
    node: u64, width: f32, name: String, detail: String, date: Option<String>,
    directory: bool, enabled: bool, card: bool, mouse_activate_once: bool, folder_press: bool, row_layout_width: Option<f32>, icon: Option<AnyElement>, trailing: Option<crate::chrome_ui::Icon>,
    recent: Option<fm_settings::workspace_policy::home::RecentUsed>,
}
impl Location {
    fn card(node: u64, width: f32, name: String, detail: String, directory: bool) -> Self {
        Self {node, width, name, detail, date: None, directory, enabled: true, card: true, mouse_activate_once: false, folder_press: false, row_layout_width: None, icon: None, trailing: None, recent: None}
    }
}
impl Browser {
    fn home_location(&self, item: Location, run: semantic::Command,
        frame: &semantic::Frame, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let m = ui_style::Metrics::new(&t);
        let focus = self.semantic_focus(item.node, cx).tab_stop(true);
        let key_focus = focus.clone(); let click_focus = focus.clone();
        let enabled = item.enabled;
        let mouse_activate_once = item.mouse_activate_once;
        let run: semantic::Command = std::rc::Rc::new(move |s, cx| {if enabled {run(s, cx);}});
        let mouse = run.clone(); let keyboard = run.clone();
        let accessible = format!("{}\n{}{}", item.name, item.detail,
            item.date.as_ref().map(|d| format!("\n{d}")).unwrap_or_default());
        let hint = accessible.clone(); let hint_theme = t.clone();
        let icon_size = if item.card { TILE_ICON } else { 20. };
        let icon = item.icon.unwrap_or_else(||ui_icons::file_icon(&item.name, item.directory, icon_size).into_any_element());
        let id = ("home-location", item.node);
        let row = if item.card {
            let lines = div()
                .child(div().font_weight(FontWeight::MEDIUM).child(ui_elided_label::label(item.name, t.font_size, ui_elided_label::Elide::Tail)))
                .child(div().text_color(rgb(t.muted)).child(ui_elided_label::label(item.detail, t.details_font_size, ui_elided_label::Elide::Middle)));
            tile(id, enabled, icon, lines, item.trailing.map(|icon| icon.render(&t, m.command_icon_size, t.muted)), &t)
        } else {
            let width = item.row_layout_width.unwrap_or(item.width);
            let row_height = layout::recent_row_height(width, t.font_size, t.details_font_size, t.gap);
            let mut content = location_content(icon, icon_size, &t);
            let wide = layout::recent_wide(width, t.font_size.max(t.details_font_size));
            if wide {
                content = content.child(div().w(relative(0.32)).min_w_0().child(ui_elided_label::label(item.name, t.font_size, ui_elided_label::Elide::Tail)))
                    .child(div().flex_1().min_w_0().text_color(rgb(t.muted)).child(ui_elided_label::label(item.detail, t.details_font_size, ui_elided_label::Elide::Middle)))
                    .children(item.date.map(|date| div().w(px(t.details_font_size * 9.5)).min_w_0().text_color(rgb(t.muted))
                        .child(ui_elided_label::label(date, t.details_font_size, ui_elided_label::Elide::Tail))));
            } else {
                content = content.child(div().flex_1().min_w_0().flex().flex_col().gap(px(t.gap * 0.25))
                    .child(ui_elided_label::label(item.name, t.font_size, ui_elided_label::Elide::Tail))
                    .child(div().text_color(rgb(t.muted)).child(ui_elided_label::label(item.detail, t.details_font_size, ui_elided_label::Elide::Middle))));
            }
            ui_style::choice_card(&t, ui_style::ChoiceCardState {selected: false, enabled})
                .id(id).w(px(item.width)).min_w_0().overflow_hidden().flex_shrink_0()
                .min_h(px(row_height)).h(px(row_height)).px(px(t.gap)).py(px(layout::recent_row_padding(t.gap)))
                .bg(ui_style::surface(&t, t.panel)).rounded(px(m.control_radius))
                .border_1().border_color(rgb(ui_style::blend(t.border, t.panel, 0.44)))
                .flex().items_center().child(content)
                .when_some(item.recent, |row, recent| {
                    let first = (item.node - LOCATION_NODE) * 2 + 994_000;
                    let action_height = row_height - 2. * layout::recent_row_padding(t.gap) - 2.;
                    self.with_recent_file_actions(row, item.node, first, action_height, recent, window, frame, cx)
                })
        };
        let row = row.track_focus(&focus)
            .tooltip(move |_, cx| cx.new(|_| ui_style::Hint {text: hint.clone(), theme: hint_theme.clone()}).into());
        let row = if enabled && item.folder_press {
            navigation::folder_navigation_button(row, mouse, Some(click_focus), cx)
        } else {
            row.on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                if enabled && !e.is_keyboard() && (!mouse_activate_once || e.click_count() == 1) {
                    w.focus(&click_focus);
                    mouse(s, cx);
                }
                cx.stop_propagation();
            }))
        };
        let row = row
            .on_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
                if key_focus.is_focused(w) && matches!(e.keystroke.key.as_str(), "enter" | "space") {
                    if !e.is_held {keyboard(s, cx);} cx.stop_propagation();
                }
            }));
        semantic::element(row, item.node, 1, fm_platform_windows::accessibility::Role::Button, accessible,
            Some(semantic::Route::Button {key: "home-location", run}), Some(focus), frame).disabled(!enabled).into_any_element()
    }

    pub(super) fn render_home_sections(&self, available: f32, columns: u16, owner: u64, generation: u64,
        frame: &semantic::Frame, window: &Window, cx: &mut Context<Self>) -> (Option<AnyElement>, Option<AnyElement>) {
        let t = self.theme.read(cx).clone();
        let prefs = &self.preferences.read(cx).prefs.workspace.home;
        let view = self.workspace_policy.home.recent_view.resolve(prefs);
        let choices = RecentView::visible(prefs).collect::<Vec<_>>();
        let slots = LowerLayout::new(available, t.font_size.max(t.details_font_size), t.gap * 2.,
            view.is_some(), prefs.show_bookmarks);
        let quick = if prefs.show_quick_access {
            let mut items = Vec::new();
            for (index, pin) in self.preferences.read(cx).prefs.navigation.pins.clone().into_iter().enumerate() {
                let mut item = Location::card(LOCATION_NODE + index as u64, available, crate::known_folder_labels::pin_caption(&pin).to_owned(),
                    pin.unavailable.clone().map(|e| format!("{} · {e}", pin.address()))
                        .unwrap_or_else(|| pin.address().to_string()), true);
                item.enabled = pin.unavailable.is_none(); item.trailing = Some(ui_catalog::Glyph::Pin.into());
                item.mouse_activate_once = true;
                // Warm the type off-thread, but keep the same click handler from press to release.
                if item.enabled { self.reference_directory_kind(&pin, cx); }
                let run: semantic::Command = std::rc::Rc::new(move |s, cx| {
                    if s.home_owner_current(owner) && pin.unavailable.is_none()
                        && s.preferences.read(cx).prefs.navigation.pins.iter().any(|current| current == &pin) {s.open_pin(pin.id, cx);}
                });
                items.push(self.home_location(item, run, frame, window, cx));
            }
            Some(section("快速访问", columns, items,
                "尚未固定位置，可从已有侧栏添加。", None, &t).into_any_element())
        } else {None};
        let mut panels = Vec::new();
        if let (Some(width), Some(view)) = (slots.recent, view) {
            let mut items = Vec::new();
            if view == RecentView::Frequent {
                let pinned = self.preferences.read(cx).prefs.navigation.pins.iter()
                    .filter_map(|pin| pin.location().map(|file| fm_contracts::path_key(&file.path)))
                    .collect();
                let folders = crate::command_palette::frequent_home_folders(pinned, cx);
                for (index, (path, last_visit)) in folders.into_iter().enumerate() {
                    let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned();
                    let detail = path.parent().unwrap_or(&path).display().to_string();
                    let mut item = Location::card(LOCATION_NODE + 3000 + index as u64,
                        (width - layout::RECENT_RAIL_WIDTH).max(1.), name, detail, true);
                    item.card = false;
                    item.date = Some(columns::format_local_timestamp(last_visit));
                    item.folder_press = true;
                    let run: semantic::Command = std::rc::Rc::new(move |s, cx| {
                        if s.home_current(owner, generation) && s.workspace_policy.home.recent_view
                            .resolve(&s.preferences.read(cx).prefs.workspace.home) == Some(RecentView::Frequent) {
                            s.request_home_open(owner, path.clone(), HomeTarget::FrequentFolder, cx);
                        }
                    });
                    items.push(self.home_location(item, run, frame, window, cx));
                }
            } else if view == RecentView::Closed {
                for (index, entry) in self.closed_tabs.iter().rev().filter(|entry| !entry.restored).enumerate() {
                    let id = entry.id;
                    let detail = entry.saved.as_ref().map(|tab| tab.directory.path.display().to_string())
                        .unwrap_or_else(|| tr("最近关闭").into());
                    let mut item = Location::card(LOCATION_NODE + 1500 + index as u64,
                        (width - layout::RECENT_RAIL_WIDTH).max(1.), entry.display_title(), detail, true);
                    item.card = false;
                    item.date = entry.at_ms.map(columns::format_local_timestamp);
                    item.mouse_activate_once = true;
                    item.icon = Some(ui_style::glyph(ui_catalog::Glyph::History, 17., t.muted).into_any_element());
                    let run: semantic::Command = std::rc::Rc::new(move |s, cx| {
                        if s.home_current(owner, generation) { s.reopen_history_tab(id, cx); }
                    });
                    items.push(self.home_location(item, run, frame, window, cx));
                }
            } else {
                let count = self.preferences.read(cx).prefs.workspace.home.recent_used.len();
                for index in 0..count.min(fm_settings::workspace_policy::home::RECENT_LIMIT) {
                    let recent = self.preferences.read(cx).prefs.workspace.home.recent_used[index].clone();
                    let name = recent.file.path.file_name().unwrap_or(recent.file.path.as_os_str()).to_string_lossy().into_owned();
                    let detail = recent.file.path.parent().unwrap_or(&recent.file.path).display().to_string();
                    let mut item = Location::card(LOCATION_NODE + 1000 + index as u64, (width - layout::RECENT_RAIL_WIDTH).max(1.), name, detail, recent.directory);
                    item.card = false; item.date = Some(columns::format_local_timestamp(recent.opened_at_ms));
                    item.folder_press = recent.directory;
                    item.recent = Some(recent.clone());
                    let run: semantic::Command = std::rc::Rc::new(move |s, cx| {
                        if !s.home_current(owner, generation) || !s.preferences.read(cx).prefs.workspace.home.recent_used.contains(&recent) {return;}
                        let request = SystemRequest {schema: SYSTEM_COMMAND_SCHEMA, id: next(), origin: CommandOrigin::Sidebar,
                            session: owner, command: SystemCommand::Open, files: vec![recent.file.clone()]};
                        s.operations.update(cx, |hub, cx| hub.system(request, s.native_handle, cx));
                    });
                    items.push(self.home_location(item, run, frame, window, cx));
                }
            }
            let heading = if choices.len() > 1 {
                let mut tabs = div().min_w_0().flex().flex_wrap().items_center().gap(px(2.));
                for tab in choices {
                    let choice = self.home_text_action(HOME_ACTION_BASE + tab.offset(), tab.component().label(), true, view == tab,
                        std::rc::Rc::new(move |s, cx| {
                            if s.home_current(owner, generation) && s.workspace_policy.home.recent_view != tab {
                                s.workspace_policy.home.recent_view = tab;
                                s.workspace_policy.home.recent_scroll.grab.set(None);
                                s.recent_actions_hover = None;
                                cx.notify();
                            }
                        }), frame, cx);
                    tabs = tabs.child(choice);
                }
                Some(tabs.into_any_element())
            } else { None };
            let empty = if view == RecentView::Frequent { "home.frequent.empty" } else { "暂无记录" };
            let history = (view != RecentView::Frequent).then(|| self.home_text_action(HOME_ACTION_BASE + 13, "查看历史记录", true, false,
                std::rc::Rc::new(move |host, cx| {
                    if host.home_current(owner, generation) {
                        host.open_settings_category(crate::settings_tab::category::Category::History.index(), cx);
                    }
                }), frame, cx));
            panels.push(div().w(px(width)).min_w_0().flex_shrink_0().flex().flex_col()
                .when(!slots.side_by_side, |panel| panel.flex_grow())
                .child(recent::section(self, width, view.component().label(),
                    heading, empty, items, history, view.scroll_slot(), &t, cx))
                .into_any_element());
        }
        if let Some(width) = slots.bookmarks {
            let inset = if slots.side_by_side {t.gap * 2. + 1.} else {0.};
            let mut items = Vec::new();
            let row_layout_width = slots.recent.map(|width|(width-layout::RECENT_RAIL_WIDTH).max(1.));
            if let Some(state) = &self.profile_compat.state {
                let revision = state.revision; let origin = state.origin.clone();
                let mut roots = state.bookmarks.iter().filter(|b| b.parent.is_none()).collect::<Vec<_>>();
                roots.sort_by_key(|b| b.ordinal);
                for (index, bookmark) in roots.into_iter().take(3).cloned().enumerate() {
                    let detail = if bookmark.is_group() {tr("书签分组").into()}
                        else if bookmark.needs_confirmation() {tr("位置未确认").into()}
                        else {bookmark.path.as_ref().map(|p| p.display().to_string()).unwrap_or_default()};
                    let mut item = Location::card(LOCATION_NODE + 2000 + index as u64, (width - inset - layout::RECENT_RAIL_WIDTH).max(1.), bookmark.label.clone(), detail,
                        bookmark.is_group() || bookmark.is_directory);
                    item.card=false; item.row_layout_width=row_layout_width;
                    item.enabled=!bookmark.needs_confirmation();
                    item.trailing = Some(ui_catalog::Glyph::ChevronRight.into());
                    let expected_origin = origin.clone();
                    let run: semantic::Command = std::rc::Rc::new(move |s, cx| {
                        if !s.home_current(owner, generation) || !s.profile_compat.state.as_ref().is_some_and(|state|
                            state.revision == revision && state.origin == expected_origin && state.bookmarks.iter().any(|b| b.legacy_id == bookmark.legacy_id)) {return;}
                        if bookmark.is_group() { s.queue_main_menu("bookmark-menu", cx); }
                        else if !bookmark.needs_confirmation() { s.compat_bookmark_action(bookmark.legacy_id.clone(), cx); }
                    });
                    items.push(self.home_location(item, run, frame, window, cx));
                }
            }
            // Only the independent Bar projection belongs to Home's bookmarks.
            let legacy = self.profile_compat.state.as_ref();
            let pins = self.preferences.read(cx).prefs.navigation.references(fm_settings::bookmarks::Surface::Bar).iter()
                .filter(|pin| pin.location().is_none_or(|file| !legacy.is_some_and(|state|
                    state.bookmarks.iter().any(|b| b.path.as_ref() == Some(&file.path)))))
                .take(3usize.saturating_sub(items.len())).cloned().collect::<Vec<_>>();
            for (index, pin) in pins.into_iter().enumerate() {
                let detail=pin.unavailable.clone().unwrap_or_else(||pin.address().to_string());
                let mut item=Location::card(LOCATION_NODE+2100+index as u64,(width-inset-layout::RECENT_RAIL_WIDTH).max(1.),crate::known_folder_labels::pin_caption(&pin).to_owned(),detail,true);
                item.card=false; item.row_layout_width=row_layout_width; item.icon=Some(self.reference_icon(&pin,cx));
                item.enabled=pin.unavailable.is_none();item.trailing=Some(ui_catalog::Glyph::ChevronRight.into());
                item.mouse_activate_once = true;
                let run:semantic::Command=std::rc::Rc::new(move|s,cx|{
                    if s.home_owner_current(owner) && s.preferences.read(cx).prefs.navigation.references(fm_settings::bookmarks::Surface::Bar).iter().any(|p|p==&pin) {
                        s.open_reference(fm_settings::bookmarks::Surface::Bar,pin.id,cx);
                    }
                });
                items.push(self.home_location(item,run,frame,window,cx));
            }
            let tools = self.home_text_action(HOME_ACTION_BASE + 12, "全部书签", true, false,
                std::rc::Rc::new(move |s, cx| {
                    if s.home_current(owner, generation) { s.open_bookmark_management(cx); }
                }), frame, cx);
            let empty = "暂无书签，可在文件或文件夹菜单中添加。";
            panels.push(div().w(px(width)).min_w_0().flex_shrink_0().flex().flex_col()
                .when(!slots.side_by_side, |panel| panel.flex_grow())
                .when(slots.side_by_side, |d| d.border_l_1().border_color(rgb(t.border)).pl(px(t.gap * 2.)))
                .child(recent::section(self, (width-inset).max(1.), "书签", None, empty, items, Some(tools), 2, &t, cx)).into_any_element());
        }
        let lower = (!panels.is_empty()).then(|| div().w_full().min_w_0().flex_grow().flex_shrink_0().flex()
            .when(!slots.side_by_side, |row|row.flex_col())
            .gap(px(t.gap * 2.)).children(panels).into_any_element());
        (quick, lower)
    }
}
