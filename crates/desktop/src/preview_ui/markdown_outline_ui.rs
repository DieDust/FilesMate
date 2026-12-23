//! Shared visible controls and native actions; semantic decoration comes from the host frame.
use super::super::body_style;
use super::{ReadingScroll, outline, outline_state, outline_a11y as a11y};
use fm_contracts::ThemeSnapshot;
use fm_platform_windows::accessibility::{Action, ActionData};
use gpui::{prelude::*, *};
use std::{cell::{Cell, RefCell}, collections::BTreeMap, rc::Rc};

#[derive(Default)]
pub(crate) struct Controller {
    state: Rc<RefCell<outline_state::State>>,
    directory_scroll: ScrollHandle,
    directory_frame: Rc<Cell<Option<(usize, Size<Pixels>, usize, Pixels)>>>,
    focus: RefCell<BTreeMap<(usize, bool), FocusHandle>>,
    rail_grab: Rc<Cell<Option<f32>>>,
    viewport_height: Rc<Cell<f32>>,
    ids: Cell<a11y::Ids>,
    range: Rc<Cell<(f32, f32, f32)>>,
}
impl Controller {
    pub(crate) fn replace(&self, model: outline::Outline) {
        self.state.borrow_mut().replace(model);
        self.ids.set(a11y::Ids::fresh());
        self.directory_scroll.set_offset(point(px(0.), px(0.)));
        self.directory_frame.set(None);
        self.focus.borrow_mut().clear(); self.rail_grab.set(None);
        self.range.set((0., 0., 0.));
    }
    pub(crate) fn active_block239(&self)->Option<usize>{self.state.borrow().active_visible()}
    pub(crate) fn empty(&self) -> bool { self.state.borrow().model.entries().is_empty() }
    pub(crate) fn complete(&self) -> bool { self.state.borrow().model.complete() }
    pub(crate) fn set_rendered(&self, enabled: bool) { self.state.borrow_mut().set_rendered(enabled); }
    fn focus(&self, block: usize, toggle: bool, cx: &App) -> FocusHandle {
        self.focus.borrow_mut().entry((block, toggle)).or_insert_with(|| cx.focus_handle()).clone()
    }
    fn control(&self, kind: a11y::Kind, name: String, parent: Option<u64>) -> a11y::Control {
        let state = self.state.borrow(); let mut node = a11y::Control::new(self.ids.get(), kind, name); node.parent = parent;
        match kind {
            a11y::Kind::Directory => node.expanded = Some(state.directory_open()),
            a11y::Kind::Heading(block) => {
                node.selected = Some(state.active_visible() == Some(block));
                node.depth = state.model.entry(block).map(|entry| entry.depth);
                if state.model.has_children(block) { node.expanded = Some(!state.model.is_collapsed(block)); }
            }
            a11y::Kind::Fold(block) => node.expanded = Some(!state.model.is_collapsed(block)), _ => {}
        }
        node
    }
    fn action(&self, kind: a11y::Kind, scroll: &ReadingScroll, focus: FocusHandle, preference: Option<&std::path::Path>) -> a11y::Run {
        let shared = self.state.clone(); let epoch = shared.borrow().epoch(); let scroll = scroll.clone();
        let preference = preference.map(std::path::Path::to_owned);
        Rc::new(move |action, data, window, cx| {
            let Some(request) = a11y::Request::native(action, data) else { return false };
            if let (ReadingScroll::Virtual(rows), a11y::Kind::Heading(block), a11y::Request::Click) = (&scroll, kind, request) {
                let state = shared.borrow();
                if !state.live(epoch) || !state.control_visible(block) { return false; }
                rows.jump(block);
                window.focus(&focus);
                window.refresh();
                return true;
            }
            let effect = a11y::apply(&mut shared.borrow_mut(), epoch, kind, request, f32::from(scroll.max_offset().height));
            if let Some(path) = &preference
                && matches!(effect, a11y::Effect::Changed | a11y::Effect::Unchanged)
            {
                let open = shared.borrow().directory_open();
                super::change_display_preferences(path, cx, |prefs| prefs.outline_open = Some(open));
            }
            match effect {
                a11y::Effect::Focus | a11y::Effect::Changed => window.focus(&focus),
                a11y::Effect::Scroll(top) => {
                    scroll.set_offset(point(scroll.offset().x, px(-top)));
                    if matches!(kind, a11y::Kind::Heading(_)) { window.focus(&focus); }
                }, _ => {}
            }
            if effect.accepted() { window.refresh(); }
            effect.accepted()
        })
    }
    fn row_control(&self, kind: a11y::Kind, name: String, parent: u64, tree: u64) -> a11y::Control {
        let mut control = self.control(kind, name, Some(parent)); control.fallback = Some(tree); control
    }
}

#[derive(Clone)]
pub(crate) struct Measurement {
    state: Rc<RefCell<outline_state::State>>, scroll: ScrollHandle, directory_scroll: ScrollHandle,
    directory_frame: Rc<Cell<Option<(usize, Size<Pixels>, usize, Pixels)>>>,
    epoch: u64, origin: Rc<Cell<f32>>, stamp: Rc<Cell<Option<outline_state::Stamp>>>,
    range: Rc<Cell<(f32, f32, f32)>>,
}
impl Measurement {
    pub(crate) fn new(controller: &Controller, scroll: &ScrollHandle) -> Self {
        Self { state: controller.state.clone(), scroll: scroll.clone(), directory_scroll: controller.directory_scroll.clone(), directory_frame: controller.directory_frame.clone(),
            epoch: controller.state.borrow().epoch(), origin: Rc::new(Cell::new(0.)), stamp: Rc::new(Cell::new(None)), range: controller.range.clone() }
    }
    pub(crate) fn root(&self) -> AnyElement {
        let pre = self.clone(); let paint = self.clone();
        canvas(move |bounds, _, _| {
            pre.origin.set(f32::from(bounds.top()));
            pre.stamp.set(pre.state.borrow_mut().begin(pre.epoch, f32::from(bounds.size.width), f32::from(bounds.size.height)));
        }, move |_, _, window, _| {
            let Some(stamp) = paint.stamp.get() else { return };
            let mut state = paint.state.borrow_mut();
            let range = (-f32::from(paint.scroll.offset().y), f32::from(paint.scroll.max_offset().height), f32::from(paint.scroll.bounds().size.height));
            let changed_range = a11y::range_changed(paint.range.get(), range);
            if changed_range { paint.range.set(range); }
            let changed = state.finish(stamp, range.0, range.1, range.2);
            let mut sync_directory = false;
            if state.ready_for(stamp) {
                if let Some(row) = state.active_row() {
                    let size = paint.directory_scroll.bounds().size;
                    let count = paint.directory_scroll.children_count();
                    if let Some(bounds) = paint.directory_scroll.bounds_for_item(row) {
                        if size.width > px(0.) && size.height > px(0.) && row < count {
                            let key = (row, size, count, bounds.size.height);
                            sync_directory = paint.directory_frame.replace(Some(key)) != Some(key);
                            if sync_directory { paint.directory_scroll.scroll_to_item(row); }
                        }
                    }
                } else { paint.directory_frame.set(None); }
            }
            // Follow a reflowed active row once, even when the active heading did
            // not change. Ordinary directory scrolling does not alter this key.
            if changed || changed_range || sync_directory { window.request_animation_frame(); }
        }).absolute().top_0().left_0().size_full().into_any_element()
    }
    pub(crate) fn heading(&self, block: usize) -> AnyElement {
        let measure = self.clone();
        canvas(move |bounds, _, _| {
            if let Some(stamp) = measure.stamp.get() { measure.state.borrow_mut().heading(stamp, block, f32::from(bounds.top()) - measure.origin.get()); }
        }, |_, _, _, _| {}).absolute().top_0().left_0().size_full().into_any_element()
    }
}

fn button(id: ElementId, focus: FocusHandle, run: a11y::Run, theme: &ThemeSnapshot, radius: f32) -> Stateful<Div> {
    let mouse_focus = focus.clone(); let key_focus = focus.clone(); let keys = run.clone();
    let hover_bg = crate::ui_style::role_surface(theme, crate::ui_style::SurfaceRole::ControlHover);
    div().id(id).min_w_0().track_focus(&focus).tab_stop(true).cursor_pointer()
        .rounded(px(radius)).hover(move |style| style.bg(hover_bg))
        .on_mouse_down(MouseButton::Left, move |_, window, cx| { window.focus(&mouse_focus); cx.stop_propagation(); })
        .on_click(move |_, window, cx| { run(Action::Click, None, window, cx); cx.stop_propagation(); })
        .on_key_down(move |event, window, cx| {
            if !key_focus.is_focused(window) { return }
            match event.keystroke.key.as_str() {
                // Enter/Space click once on GPUI key-up; do not execute twice.
                "enter" | "space" => cx.stop_propagation(),
                "left" | "right" => {
                    keys(if event.keystroke.key == "left" { Action::Collapse } else { Action::Expand }, None, window, cx);
                    cx.stop_propagation();
                }, _ => {}
            }
        })
}

fn directory(controller: &Controller, scroll: &ReadingScroll, theme: &ThemeSnapshot, plan: super::layout::Navigation,
    preference: Option<&std::path::Path>, cx: &App, decorate: &a11y::Decorate) -> Option<Div> {
    let state = controller.state.borrow();
    if state.model.entries().is_empty() { return None }
    let surface = body_style::navigation_color(theme);
    let colors = super::colors::surface(theme, surface);
    let theme = &colors;
    let selected = body_style::navigation_selection(theme);
    let active_ink = super::colors::readable(theme.accent, selected, 4.5);
    let label = fm_settings::localization::tr("preview.pdf.outline.title").to_owned();
    let total_headings = state.model.entries().len();
    let header_focus = controller.focus(usize::MAX - 1, false, cx);
    let header_run = controller.action(a11y::Kind::Directory, scroll, header_focus.clone(), preference);
    let corners = crate::ui_style::CornerRadii::new(theme);
    let open = state.directory_open();
    let badge_fill = crate::ui_style::blend(theme.text, surface, 0.065);
    let badge_ink = super::colors::readable(theme.muted, badge_fill, 4.5);
    let header_hint = if open { fm_settings::localization::tr("收起文档目录").to_owned() } else { fm_settings::localization::tr("展开文档目录").to_owned() };
    let header_hint_theme = theme.clone();
    // Left collapses the drawer and right expands it.
    let pane_glyph = if open { crate::ui_catalog::Glyph::OpenPane } else { crate::ui_catalog::Glyph::ClosePane };
    let header = button("markdown-directory-toggle".into(), header_focus.clone(), header_run.clone(), theme, corners.control)
        .w_full().h(px(30.)).flex_shrink_0()
        .flex().items_center().gap(px(6.)).text_color(rgb(theme.muted))
        .when(!open, |d| d.justify_center())
        .when(open, |d| d.px(px(8.)).justify_between())
        .tooltip(move |_, cx| cx.new(|_| crate::ui_style::Hint { text: header_hint.clone(), theme: header_hint_theme.clone() }).into())
        .when(open, |d| d
            .child(div().min_w_0().flex_1().flex().items_center().gap(px(6.)).overflow_hidden()
                .child(div().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD)
                    .text_size(px((theme.details_font_size - 0.5).max(12.)))
                    .text_color(rgb(theme.text)).child(label.clone()))
                .child(div().flex_none().px(px(6.)).py(px(1.)).rounded_full()
                    .bg(rgb(badge_fill)).font_family("Consolas")
                    .text_size(px(10.5)).line_height(relative(1.2))
                    .text_color(rgb(badge_ink))
                    .child(total_headings.to_string())))
            .child(div().size(px(22.)).flex_none().flex().items_center().justify_center()
                .child(crate::ui_style::glyph(pane_glyph, 13., theme.muted))))
        .when(!open, |d| d
            .child(crate::ui_style::glyph(pane_glyph, 13.5, theme.muted)));
    let header = decorate(header.into_any_element(), controller.control(a11y::Kind::Directory, label.clone(), None), Some(header_run), Some(header_focus));
    let header_wrap = div().w_full().flex_none()
        .when(open, |d| d.pb(px(6.)).mb(px(2.)).border_b_1().border_color(body_style::navigation_border(theme)))
        .child(header);
    let mut body = div().min_w_0().w(px(plan.drawn)).h_full().flex_shrink_0().flex().flex_col().gap(px(4.))
        .px(px(if open { 8. } else { 5. })).py(px(8.))
        .border_r_1().border_color(body_style::navigation_border(theme)).bg(rgb(surface)).occlude()
        .when(plan.overlay && open, |d| d.shadow(crate::ui_style::elevation::shadows(theme, crate::ui_style::elevation::Elevation::Popover)))
        .child(header_wrap);
    if !state.directory_open() { return Some(body) }
    let tree_id = controller.ids.get().node(a11y::Kind::Tree).unwrap();
    let guide_color = rgba((theme.border << 8) | 0x60);
    let mut rows = div().id("markdown-directory-scroll").w_full().min_w_0().min_h_0()
        .flex_1()
        .overflow_y_scroll().track_scroll(&controller.directory_scroll).flex().flex_col().gap(px(2.))
        .py(px(2.));
    for entry in state.model.visible() {
        let block = entry.block;
        let active = state.active_visible() == Some(block);
        let parent = entry.parent.and_then(|block| controller.ids.get().node(a11y::Kind::Heading(block))).unwrap_or(tree_id);
        let title = if entry.title.is_empty() { fm_settings::localization::tr("preview.pdf.outline.untitled").to_owned() } else { entry.title.clone() };
        let indent = super::layout::indentation(entry.depth, plan.drawn, theme.details_font_size, theme.gap);
        let row_font = if entry.depth == 0 { theme.details_font_size } else { (theme.details_font_size - 0.5).max(12.) };
        let inactive_ink = if entry.depth == 0 {
            theme.text
        } else {
            super::colors::readable(crate::ui_style::blend(theme.text, theme.muted, 0.35), surface, 4.5)
        };
        let mut row = div().relative().min_w_0().w_full().flex_shrink_0().flex().items_center()
            .gap(px(2.)).rounded(px(corners.control))
            .pl(px(indent + 6.)).pr(px(4.))
            .when(entry.depth > 0 && !active, |d| d.child(
                div().absolute().left(px((indent - 2.).max(6.))).top(px(4.)).bottom(px(4.))
                    .w(px(1.)).bg(guide_color)
            ))
            .when(active, |d| d.bg(rgb(selected)).child(div().absolute().left(px(2.)).top(px(5.)).bottom(px(5.))
                .w(px(2.5)).rounded_full().bg(rgb(theme.accent))));
        if state.model.has_children(block) {
            let kind = a11y::Kind::Fold(block); let focus = controller.focus(block, true, cx); let run = controller.action(kind, scroll, focus.clone(), None);
            let visual = button(("markdown-directory-fold", block).into(), focus.clone(), run.clone(), theme, corners.row)
                .size(px(18.)).flex_shrink_0().flex().items_center().justify_center()
                .child(crate::ui_style::glyph(
                    if state.model.is_collapsed(block) {
                        crate::ui_catalog::Glyph::ChevronRight
                    } else {
                        crate::ui_catalog::Glyph::ChevronDown
                    },
                    10.5, if active { active_ink } else { theme.muted },
                ));
            row = row.child(decorate(visual.into_any_element(), controller.row_control(kind, title.clone(), parent, tree_id), Some(run), Some(focus)));
        } else { row = row.child(div().w(px(14.)).flex_shrink_0()); }
        let kind = a11y::Kind::Heading(block); let focus = controller.focus(block, false, cx); let run = controller.action(kind, scroll, focus.clone(), None);
        let title_hint = title.clone(); let hint_theme = theme.clone();
        let visual = button(("markdown-directory-title", block).into(), focus.clone(), run.clone(), theme, corners.row)
            .flex_1().min_w_0().min_h(px(27.))
            .flex().items_center().px(px(4.)).overflow_hidden()
            .text_color(rgb(if active { active_ink } else { inactive_ink }))
            .when(entry.depth == 0 && !active, |style| style.font_weight(FontWeight::MEDIUM))
            .when(active, |style| style.font_weight(FontWeight::SEMIBOLD))
            // This shared label shapes against the final bounded row width,
            // preserving the complete model/native title while painting a tail ellipsis.
            .child(crate::ui_elided_label::label(title.clone(), row_font, crate::ui_elided_label::Elide::Tail).with_inherited_line_height())
            .tooltip(move |_, cx| cx.new(|_| crate::ui_style::Hint { text: title_hint.clone(), theme: hint_theme.clone() }).into());
        rows = rows.child(row.child(decorate(visual.into_any_element(), controller.row_control(kind, title, parent, tree_id), Some(run), Some(focus))));
    }
    let complete = state.model.complete();
    body = body.child(decorate(rows.into_any_element(), controller.control(a11y::Kind::Tree, label, None), None, None));
    Some(body.when(!complete, |d| d.child(div().flex_none().text_color(rgb(theme.muted))
        .child(fm_settings::localization::tr("preview.pdf.outline.partial")))))
}

fn rail(controller: &Controller, scroll: &ReadingScroll, theme: &ThemeSnapshot, cx: &App, decorate: &a11y::Decorate) -> AnyElement {
    let epoch = controller.state.borrow().epoch(); let focus = controller.focus(usize::MAX, false, cx);
    let run = controller.action(a11y::Kind::Scrollbar, scroll, focus.clone(), None); let press_run = run.clone(); let key_run = run.clone();
    let mouse_focus = focus.clone(); let key_focus = focus.clone();
    let maximum = f32::from(scroll.max_offset().height).max(0.); let value = (-f32::from(scroll.offset().y)).clamp(0., maximum);
    let mut control = controller.control(a11y::Kind::Scrollbar, fm_settings::localization::tr("Markdown 垂直滚动条").into(), None);
    control.range = Some((value as f64, 0., maximum as f64)); control.page = f32::from(scroll.bounds().size.height) as f64;
    let bounds = Rc::new(Cell::new(Bounds::<Pixels>::default())); let measured = bounds.clone(); let press_bounds = bounds.clone();
    let grab = controller.rail_grab.clone(); let paint_grab = grab.clone(); let press_grab = grab.clone();
    let state = controller.state.clone(); let paint_state = state.clone();
    let paint_scroll = scroll.clone(); let press_scroll = scroll.clone(); let key_scroll = scroll.clone(); let theme = theme.clone();
    let visual = div().id("markdown-rendered-vertical-rail").w(px(12.)).h_full().flex_shrink_0().track_focus(&focus).tab_stop(maximum > 0.)
        .child(canvas(move |bounds, _, _| measured.set(bounds), move |bounds, _, window, _| {
            let maximum = f32::from(paint_scroll.max_offset().height).max(0.);
            let height = f32::from(bounds.size.height); let geometry = crate::scrollbar::Geometry::new(height, height + maximum);
            let top = geometry.thumb_top(-f32::from(paint_scroll.offset().y));
            if maximum > 0. {
                let width = px(if paint_grab.get().is_some() { 7. } else { 4. });
                window.paint_quad(fill(Bounds::new(point(bounds.left() + (bounds.size.width - width) / 2., bounds.top() + px(top)),
                    size(width, px(geometry.thumb))), rgb(theme.muted)).corner_radii(width / 2.));
            }
            let drag = paint_grab.clone(); let scroll = paint_scroll.clone(); let state = paint_state.clone(); let action = run.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture { return }
                let Some(offset) = drag.get() else { return };
                if event.pressed_button != Some(MouseButton::Left) || !state.borrow().live(epoch) { drag.set(None); return }
                let maximum = f32::from(scroll.max_offset().height).max(0.); let geometry = crate::scrollbar::Geometry::new(height, height + maximum);
                let top = geometry.scroll_at(f32::from(event.position.y - bounds.top()) - offset);
                action(Action::SetValue, Some(&ActionData::NumericValue(top as f64)), window, cx); cx.stop_propagation();
            });
            let drag = paint_grab.clone();
            window.on_mouse_event(move |_: &MouseUpEvent, phase, _, _| { if phase == DispatchPhase::Capture { drag.set(None); } });
        }).size_full())
        .on_mouse_down(MouseButton::Left, move |event, window, cx| {
            let bounds = press_bounds.get(); let height = f32::from(bounds.size.height); let maximum = f32::from(press_scroll.max_offset().height).max(0.);
            if maximum <= 0. || !state.borrow().live(epoch) { cx.stop_propagation(); return }
            let geometry = crate::scrollbar::Geometry::new(height, height + maximum); let position = f32::from(event.position.y - bounds.top());
            let top = geometry.thumb_top(-f32::from(press_scroll.offset().y)); let offset = if position >= top && position <= top + geometry.thumb { position - top } else { geometry.thumb / 2. };
            press_grab.set(Some(offset)); window.focus(&mouse_focus);
            press_run(Action::SetValue, Some(&ActionData::NumericValue(geometry.scroll_at(position - offset) as f64)), window, cx); cx.stop_propagation();
        })
        .on_key_down(move |event, window, cx| {
            if !key_focus.is_focused(window) { return }
            let old = -f32::from(key_scroll.offset().y); let maximum = f32::from(key_scroll.max_offset().height).max(0.); let page = f32::from(key_scroll.bounds().size.height);
            let next = match event.keystroke.key.as_str() {
                "up" => old - 40., "down" => old + 40., "pageup" => old - page, "pagedown" => old + page, "home" => 0., "end" => maximum, _ => return,
            };
            key_run(Action::SetValue, Some(&ActionData::NumericValue(next as f64)), window, cx); cx.stop_propagation();
        });
    decorate(visual.into_any_element(), control, Some(controller.action(a11y::Kind::Scrollbar, scroll, focus.clone(), None)), Some(focus))
}

pub(crate) fn surface(body: Div, controller: &Controller, scroll: &ReadingScroll,
    theme: &ThemeSnapshot, width: f32, path: &std::path::Path, cx: &App, decorate: &a11y::Decorate) -> Div {
    let preferences = super::display_preferences(path, cx);
    let preference_path = preferences.map(|_| path);
    let mut state = controller.state.borrow_mut();
    let entries = !state.model.entries().is_empty();
    let compact = super::layout::navigation(width, theme.details_font_size, theme.gap, state.directory_open(), entries).compact;
    state.responsive(compact);
    if let Some(open) = preferences.and_then(|prefs| prefs.outline_open) {
        state.sync_directory_open(open);
    }
    let plan = super::layout::navigation(width, theme.details_font_size, theme.gap, state.directory_open(), entries);
    drop(state);
    let framed = width - plan.reserve > theme.details_font_size * 42.;
    let reading_width = (theme.details_font_size * 54.).clamp(600., 820.);
    let scroll_viewport_w = (width - plan.reserve - 12.).max(120.);
    let card_width = if framed {
        (scroll_viewport_w - body_style::inset(theme) * 2.)
            .max(120.)
            .min(reading_width)
    } else {
        scroll_viewport_w
    };
    let (workspace, body) = if framed {
        (body_style::workspace(theme), body_style::paper(body.w(px(card_width)), theme, theme.panel).overflow_hidden())
    } else {
        (div().bg(rgb(theme.panel)), body.w(px(card_width)).bg(rgb(theme.panel)).overflow_hidden())
    };
    let content = div().min_w_0().w_full().flex().flex_col().items_center()
        .when(matches!(scroll, ReadingScroll::Virtual(_)), |d| d.h_full().min_h_0())
        .when(framed, |d| d.p(px(body_style::inset(theme)))).child(body);
    let body_viewport = div().id("markdown-rendered-body-scroll").flex_1().min_w_0().h_full().min_h_0();
    let body_viewport = match scroll {
        ReadingScroll::Eager(scroll) => body_viewport.overflow_y_scroll().track_scroll(scroll),
        ReadingScroll::Virtual(rows) => {
            let rows = rows.clone();
            let state = controller.state.clone();
            let directory_scroll = controller.directory_scroll.clone();
            body_viewport.relative().overflow_hidden().child(canvas(|_, _, _| (), move |_, _, window, _| {
                let mut state = state.borrow_mut();
                if state.follow_block(rows.top_block()) {
                    if let Some(row) = state.active_row() { directory_scroll.scroll_to_item(row); }
                    window.request_animation_frame();
                }
            }).absolute().size_full())
        }
    };
    let measured = controller.viewport_height.clone();
    workspace.relative().w_full().h_full().min_w_0().min_h_0().overflow_hidden().flex()
        .font(crate::ui_style::font(theme)).text_size(px(theme.details_font_size)).text_color(rgb(theme.text))
        .child(canvas(move |bounds, _, _| {
            let height = f32::from(bounds.size.height); let changed = height.is_finite() && (height - measured.get()).abs() > 0.5;
            if changed { measured.set(height); } changed
        }, |_, changed, window, _| { if changed { window.request_animation_frame(); } }).absolute().top_0().left_0().size_full())
        .children(if plan.overlay { None } else { directory(controller, scroll, theme, plan, preference_path, cx, decorate) })
        .when(plan.overlay, |d| d.child(div().w(px(plan.reserve)).h_full().flex_shrink_0()))
        .child(div().w_full().min_w_0().flex_1().min_h_0().overflow_hidden().flex()
            .child(body_viewport.child(content))
            .child(rail(controller, scroll, theme, cx, decorate)))
        .children(if plan.overlay { directory(controller, scroll, theme, plan, preference_path, cx, decorate).map(|d| d.absolute().top_0().left_0()) } else { None })
}
