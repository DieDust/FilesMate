//! Home controls use existing inputs, semantic routes and the search-page factory.
use super::*;
use fm_settings::workspace_policy::{WorkspaceCommand, home::Component};
pub(super) const HOME_ACTION_BASE: u64 = (1 << 43) + 62500;

impl Browser {
    pub(crate) fn set_home_component(&mut self, component: Component, visible: bool, cx: &mut Context<Self>) {
        if !self.preferences.read(cx).sidebar_writable() { return; }
        if let Err(error) = self.apply_workspace_command(WorkspaceCommand::SetHomeComponent(component, visible), cx) {
            self.preferences.update(cx, |state, cx| { state.notice = error; cx.notify(); });
        }
    }
    pub(super) fn home_action(&self, node: u64, label: &str, icon: crate::chrome_ui::Icon,
        enabled: bool, selected: bool, run: semantic::Command, frame: &semantic::Frame,
        cx: &mut Context<Self>) -> AnyElement {
        self.home_action_content(node, label, Some(icon), enabled, selected, run, frame, cx)
    }
    pub(super) fn home_text_action(&self, node: u64, label: &str,
        enabled: bool, selected: bool, run: semantic::Command, frame: &semantic::Frame,
        cx: &mut Context<Self>) -> AnyElement {
        self.home_action_content(node, label, None, enabled, selected, run, frame, cx)
    }
    fn home_action_content(&self, node: u64, label: &str, icon: Option<crate::chrome_ui::Icon>,
        enabled: bool, selected: bool, run: semantic::Command, frame: &semantic::Frame,
        cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let m = ui_style::Metrics::new(&t);
        let focus = self.semantic_focus(node, cx).tab_stop(true);
        let key_focus = focus.clone();
        let run: semantic::Command = std::rc::Rc::new(move |s, cx| { if enabled { run(s, cx); } });
        let mouse = run.clone(); let key = run.clone();
        let recent_segment = matches!(node, n if n == HOME_ACTION_BASE + 10 || n == HOME_ACTION_BASE + 11);
        let surface = if recent_segment {ui_style::choice_segment_item(&t, ui_style::ChoiceCardState {selected, enabled})
            .when(selected, |d| d.bg(ui_style::surface(&t, t.selected)))} else {ui_style::choice_card(&t, ui_style::ChoiceCardState {selected, enabled})};
        let row = surface
            .id(("home-action", node)).min_h(px(m.control_height)).px(px(t.gap)).py(px(t.gap * 0.5))
            .flex_shrink_0().flex().items_center().gap(px(t.gap * 0.75)).text_size(px(t.font_size))
            .track_focus(&focus).children(icon.map(|icon| icon.render(&t, m.command_icon_size, if enabled {t.muted} else {t.border})))
            .child(fm_settings::localization::placeholder(label).to_owned())
            .on_click(cx.listener(move |s, e: &ClickEvent, _, cx| {
                if !e.is_keyboard() { mouse(s, cx); } cx.stop_propagation();
            }))
            .on_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
                if key_focus.is_focused(w) && matches!(e.keystroke.key.as_str(), "enter" | "space") {
                    if !e.is_held { key(s, cx); } cx.stop_propagation();
                }
            }));
        let role = if recent_segment {fm_platform_windows::accessibility::Role::RadioButton}
            else {fm_platform_windows::accessibility::Role::Button};
        let control=semantic::element(row, node, 1, role,
            fm_settings::localization::placeholder(label), Some(semantic::Route::Button {key: "home-action", run}), Some(focus), frame)
            .when(recent_segment, |control| control.selected(selected).checked(selected))
            .disabled(!enabled).into_any_element();
        if node==HOME_ACTION_BASE+12 {
            let weak=cx.entity().downgrade();
            div().relative().flex_none().flex().items_center().child(control).child(canvas(move|bounds,_,cx|{
                let weak=weak.clone();cx.defer(move|cx|{let _=weak.update(cx,|s,_|{
                    s.approved_chrome.anchors.insert("bookmark-menu",bounds.bottom_left());
                    s.approved_chrome.trigger_bounds.insert("bookmark-menu",bounds);
                });});
            },|_,_,_,_|{}).absolute().top_0().left_0().size_full()).into_any_element()
        } else {control}
    }
    pub(super) fn render_home_header(&self, owner: u64, generation: u64,
        frame: &semantic::Frame, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let customize = self.home_action(HOME_ACTION_BASE, "自定义主页", ui_catalog::Glyph::Settings.into(),
            self.preferences.read(cx).sidebar_writable(), false, std::rc::Rc::new(move |s, cx| {
                if s.home_current(owner, generation) { s.workspace_policy.home.customize_pending = true; cx.notify(); }
            }), frame, cx);
        div().w_full().flex_none().flex().flex_wrap().items_center().justify_between().gap(px(t.gap * 1.25))
            .child(div().flex_none().flex().items_center().gap(px(10.))
                .child(div().size(px(36.)).flex_none().rounded(px(9.))
                    .border_1().border_color(rgb(ui_style::blend(t.accent, t.canvas, 0.18)))
                    .bg(ui_style::surface(&t, ui_style::blend(t.accent, t.canvas, 0.09)))
                    .flex().items_center().justify_center()
                    .child(crate::ui_icons::brand(24.)))
                .child(div().flex_none().whitespace_nowrap().text_size(px((t.font_size * 1.85).max(26.)))
                    .font_weight(FontWeight::SEMIBOLD).child(fm_settings::localization::tr("\u{4e3b}\u{9875}"))))
            .child(customize).into_any_element()
    }

    pub(super) fn show_home_components(&mut self, owner: u64, generation: u64, w: &mut Window, cx: &mut Context<Self>) {
        if !self.home_current(owner, generation) { return; }
        use crate::chrome_ui::model::{Item, Model};
        use std::collections::BTreeMap;
        let writable = self.preferences.read(cx).sidebar_writable();
        let prefs = self.preferences.read(cx).prefs.workspace.home.clone();
        let mut items = vec![Item::heading(fm_settings::localization::tr("显示主页组件"))];
        let mut commands = BTreeMap::<u64, semantic::Command>::new();
        for (index, component) in Component::ALL.into_iter().enumerate() {
            let id = HOME_ACTION_BASE + 50 + index as u64;
            let visible = prefs.visible(component);
            items.push(Item::command(id, fm_settings::localization::tr(component.label())).selected(visible).enabled(writable));
            commands.insert(id, std::rc::Rc::new(move |s, cx| {
                if s.home_current(owner, generation) && s.preferences.read(cx).prefs.workspace.home.visible(component) == visible {
                    s.set_home_component(component, !visible, cx);
                }
            }));
        }
        // Use the approved popup's viewport fitting, scrolling, edge padding and focus restoration.
        self.open_chrome_menu(Model::plain(items), BTreeMap::new(), commands,
            point(w.viewport_size().width - px(280.), px(crate::chrome_ui::metrics(self.theme.read(cx)).title_height + 64.)), w, cx);
    }
}
