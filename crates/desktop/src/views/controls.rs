use crate::{
    Browser, semantic,
    ui_catalog::{CommandId, Glyph},
    ui_style,
};
use gpui::{prelude::*, *};
#[derive(Clone, Copy)]
enum Presentation {
    Button,
    Header(bool, f32),
    Choice,
    DocumentMode(f32),
    DocumentWrap(f32),
    Checkbox,
    Menu(bool, bool),
    Command(Glyph),
    Navigation(Glyph, bool),
    GroupedNavigation(Glyph, bool),
}
impl Browser {
    pub(crate) fn view_control(
        &self,
        id: u64,
        label: &str,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.view_control_styled(id, label, action, Presentation::Button, false, true, cx)
    }
    pub(crate) fn view_header_control(
        &self,
        id: u64,
        label: &str,
        right: bool,
        leading: f32,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.view_control_styled(
            id,
            label,
            action,
            Presentation::Header(right, leading),
            false,
            true,
            cx,
        )
    }
    pub(crate) fn view_checkbox(
        &self,
        id: u64,
        label: &str,
        checked: bool,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.view_control_styled(id, label, action, Presentation::Checkbox, checked, true, cx)
    }
    pub(crate) fn view_choice(
        &self,
        id: u64,
        label: &str,
        selected: bool,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.view_control_styled(id, label, action, Presentation::Choice, selected, true, cx)
    }
    pub(crate) fn view_document_mode_choice(
        &self, id: u64, label: &str, selected: bool, font: f32,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.view_control_styled(id, label, action, Presentation::DocumentMode(font), selected, true, cx)
    }
    pub(crate) fn view_document_wrap(
        &self, id: u64, label: &str, selected: bool, font: f32,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static, cx: &mut Context<Self>,
    ) -> AnyElement { self.view_control_styled(id, label, action, Presentation::DocumentWrap(font), selected, true, cx) }
    pub(crate) fn view_available_choice(
        &self,
        id: u64,
        label: &str,
        selected: bool,
        enabled: bool,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.view_control_styled(
            id,
            label,
            action,
            Presentation::Choice,
            selected,
            enabled,
            cx,
        )
    }
    pub(crate) fn view_available_control(
        &self,
        id: u64,
        label: &str,
        enabled: bool,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.view_control_styled(id, label, action, Presentation::Button, false, enabled, cx)
    }
    pub(crate) fn view_menu_choice(
        &self,
        id: u64,
        label: &str,
        submenu: bool,
        checked: Option<bool>,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.view_control_styled(
            id,
            label,
            action,
            Presentation::Menu(submenu, checked.is_some()),
            checked.unwrap_or(false),
            true,
            cx,
        )
    }
    pub(crate) fn view_navigation_choice(
        &self,
        id: u64,
        label: &str,
        icon: Glyph,
        selected: bool,
        compact: bool,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.view_control_styled(
            id,
            label,
            action,
            Presentation::Navigation(icon, compact),
            selected,
            true,
            cx,
        )
    }
    pub(crate) fn view_navigation_group_choice(
        &self,
        id: u64,
        label: &str,
        icon: Glyph,
        selected: bool,
        compact: bool,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.view_control_styled(id, label, action,
            Presentation::GroupedNavigation(icon, compact), selected, true, cx)
    }
    fn view_control_styled(
        &self,
        id: u64,
        label: &str,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        presentation: Presentation,
        selected: bool,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let frame = self
            .accessibility_frame
            .as_ref()
            .expect("frame before view controls");
        let focus = self.semantic_focus(id, cx);
        let click_focus = focus.clone();
        let key_focus = focus.clone();
        let run: semantic::Command = std::rc::Rc::new(action);
        let click = run.clone();
        let key = run.clone();
        let header = matches!(presentation, Presentation::Header(..));
        let t = if header {self.view_presentation_theme(cx)} else {self.theme.read(cx).clone()};
        let m = ui_style::Metrics::new(&t);
        let menu = matches!(presentation, Presentation::Menu(..));
        let navigation = matches!(presentation, Presentation::Navigation(..) | Presentation::GroupedNavigation(..));
        let compact = matches!(presentation, Presentation::Navigation(_, true) | Presentation::GroupedNavigation(_, true));
        let icon = match presentation {
            Presentation::Command(icon) | Presentation::Navigation(icon, _) | Presentation::GroupedNavigation(icon, _) => Some(icon),
            _ => None,
        };
        let document_font = match presentation { Presentation::DocumentMode(font) | Presentation::DocumentWrap(font) => Some(font), _ => None };
        let height = if document_font.is_some() { crate::preview_window::common_header::metrics(&t).mode_height } else if id==69610 {24.} else if header {
            t.row_height.max((t.details_font_size * 1.5).ceil() + 4.)
        } else if navigation {
            m.control_height + m.gap
        } else if menu {
            m.menu_height.max(m.control_height)
        } else {
            m.control_height
        };
        let mut content = div()
            .min_w_0()
            .flex()
            .items_center()
            .when(header, |d| d.w_full())
            .when(matches!(presentation, Presentation::Header(true, _)), |d| {
                d.text_right()
            })
            .gap(px(if compact { m.gap / 4. } else { m.gap }));
        if let Some(icon) = icon {
            content = content.child(
                div()
                    .w(px(m.glyph_slot))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(ui_style::glyph(
                        icon,
                        m.command_icon_size,
                        if enabled { t.text } else { t.muted },
                    )),
            );
        }
        if !compact {
            let direction=if header && label.ends_with('\u{25b4}') {Some(Glyph::SortAscending)}
                else if header && label.ends_with('\u{25be}') {Some(Glyph::SortDescending)} else {None};
            let plain=if direction.is_some(){label.trim_end_matches([' ', '\u{25b4}', '\u{25be}'])}else if matches!(presentation, Presentation::DocumentWrap(_)) { fm_settings::localization::tr("换行") } else{label};
            let text=div().min_w_0().when(document_font.is_some(), |d| d.whitespace_nowrap())
                .when(document_font.is_none(), |d| d.truncate()).child(plain.to_owned());
            content=content.child(div().min_w_0().flex().items_center().gap(px(m.gap/2.))
                .when(document_font.is_none(), |d| d.flex_1())
                .when(matches!(presentation,Presentation::Header(true, _)),|d|d.justify_end())
                .child(text).when_some(direction,|d,icon|d.child(ui_style::glyph(icon,10.,t.muted))));
        }
        if matches!(presentation, Presentation::Menu(true, _)) {
            content = content.child(ui_style::glyph(
                Glyph::ChevronRight,
                m.command_icon_size,
                t.muted,
            ));
        }
        let is_choice = matches!(presentation, Presentation::Choice | Presentation::DocumentMode(_) | Presentation::DocumentWrap(_) | Presentation::Checkbox | Presentation::Navigation(..) | Presentation::GroupedNavigation(..) | Presentation::Menu(_, true));
        let surface = if is_choice {
            let state = ui_style::ChoiceCardState { selected, enabled };
            if matches!(presentation, Presentation::DocumentMode(_) | Presentation::DocumentWrap(_)) {
                // Selection uses the shared tint; keyboard focus is drawn once by Semantic.
                ui_style::choice_card(&t, state).border_color(transparent_black()).shadow(Vec::new())
            } else if matches!(presentation, Presentation::GroupedNavigation(..)) {
                ui_style::choice_group_card(&t, state)
            } else { ui_style::choice_card(&t, state) }
        } else { div() };
        let leading = match presentation { Presentation::Header(_, leading) => leading, _ => 0. };
        let radius = if header {
            super::control_policy::header_radius(m.control_radius, height)
        } else if menu || navigation {
            m.row_radius
        } else {
            m.control_radius
        };
        let element = surface
            .when(navigation && !selected, |d| d.border_color(transparent_black()))
            .id(("view-control", id))
            .flex_shrink_0()
            .px(px(if header {
                0.
            } else if compact {
                m.gap / 4.
            } else {
                m.gap * 1.5
            }))
            .when_some(document_font, |d, font| d.min_w(px(font * 2. + m.gap)).px(px(m.gap)).rounded(px(height * 0.5)).justify_center())
            .when(header, |d| d.flex_shrink().pl(px(leading.max(0.))).pr(px(m.gap))
                .h(px(height)).max_h_full())
            .when(!header, |d| d.h(px(height)))
            .flex()
            .items_center()
            .min_w_0()
            .rounded(px(radius))
            .when(!is_choice && !header, |d| d.bg(crate::ui_style::surface(&t, if menu { t.panel } else { t.raised })))
            .text_size(px(if let Some(font) = document_font { font } else if header {
                t.details_font_size
            } else {
                t.font_size
            }))
            .line_height(relative(1.35))
            .text_color(rgb(if !enabled || header { t.muted } else { t.text }))
            .when(header || menu || navigation, |d| {
                d.w_full().overflow_hidden()
            })
            .child(content)
            .when(compact || matches!(presentation, Presentation::DocumentWrap(_)), |d| {
                let label = label.to_owned();
                let theme = t.clone();
                d.tooltip(move |_, cx| {
                    cx.new(|_| ui_style::Hint {
                        text: label.clone(),
                        theme: theme.clone(),
                    })
                    .into()
                })
            })
            .when(enabled, |d| {
                d.track_focus(&focus)
                    .cursor_pointer()
                    .when(!is_choice, |d| d.hover(|s| s.bg(ui_style::command_hover_surface(&t, selected))))
                    .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                        if e.is_keyboard() { cx.stop_propagation(); return; }
                        w.focus(&click_focus);
                        click(s, cx);
                        if header { cx.stop_propagation(); }
                    }))
                    .on_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
                        if key_focus.is_focused(w) {
                            use crate::chrome_ui::key_policy::{KeyAction, control};
                            match control(&e.keystroke.key, e.keystroke.modifiers.modified(), e.is_held) {
                                KeyAction::Activate => { key(s, cx); cx.stop_propagation(); }
                                KeyAction::Consume => cx.stop_propagation(),
                                KeyAction::Ignore => {}
                            }
                        }
                    }))
            });
        let semantic = semantic::element(
            element,
            id,
            1,
            fm_platform_windows::accessibility::Role::Button,
            label,
            Some(semantic::Route::Button {
                key: "view-control",
                run,
            }),
            Some(focus),
            frame,
        )
        .choice_focus(matches!(presentation, Presentation::DocumentMode(_) | Presentation::DocumentWrap(_)))
        .disabled(!enabled);
        let semantic = if menu || navigation { semantic.sidebar_row_focus() } else { semantic };
        let semantic = if matches!(
            presentation,
            Presentation::Choice
                | Presentation::DocumentMode(_)
                | Presentation::DocumentWrap(_)
                | Presentation::Checkbox
                | Presentation::Navigation(..)
                | Presentation::Menu(_, true)
        ) {
            semantic.checked(selected)
        } else {
            semantic
        };
        semantic.into_any_element()
    }
    /// The host inserts this single entry in its restored command bar.
    pub(crate) fn render_view_commands(&self, cx: &mut Context<Self>) -> AnyElement {
        let weak = cx.entity().downgrade();
        let spec = CommandId::ViewMenu.spec();
        let button = self.view_control_styled(
            52010,
            spec.label,
            |s, cx| s.toggle_view_menu(cx),
            Presentation::Command(spec.icon.unwrap_or(Glyph::View)),
            self.view_menu.open,
            true,
            cx,
        );
        div()
            .relative()
            .flex()
            .items_center()
            .child(button)
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let anchor = bounds.bottom_right();
                        let weak = weak.clone();
                        cx.defer(move |cx| {
                            let _ = weak.update(cx, |s, cx| {
                                if s.view_menu.anchor != Some(anchor) {
                                    s.view_menu.anchor = Some(anchor);
                                    if s.view_menu.open {
                                        cx.notify();
                                    }
                                }
                            });
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .into_any_element()
    }
}
