use super::*;
use fm_platform_windows::accessibility::Role;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DragKind {
    Categories,
    CategoryExtensions,
    Extensions,
    SortShown,
    SortHidden,
}
#[derive(Clone)]
pub(super) struct DragItem {
    pub page: Entity<SettingsUi>,
    pub kind: DragKind,
    pub key: String,
    pub label: String,
    theme: Entity<ThemeSnapshot>,
    pick_offset: Option<Point<Pixels>>,
}
impl Render for DragItem {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme.read(cx);
        if let Some(offset) = self.pick_offset {
            let icon = ui_style::glyph(item_icon(&self.key), ui_style::Typography::ICON, theme.text).into_any_element();
            return crate::navigation::reference_drag_chip_with_icon(&self.label, theme, icon, Some(offset)).into_any_element();
        }
        ui_style::choice_card(
            theme,
            ui_style::ChoiceCardState {
                selected: true,
                enabled: true,
            },
        )
        .px(px(12.))
        .py(px(8.))
        .text_size(px(ui_style::Typography::BODY))
        .child(self.label.clone())
        .into_any_element()
    }
}
/// Native geometry: exactly two columns and three rows, using the current theme ink.
pub(in crate::settings_tab) fn six_dots(ink: u32) -> Div {
    div()
        .size(px(ui_style::Typography::ICON))
        .flex_none()
        .child(
            canvas(
                |bounds, _, _| bounds,
                move |bounds, _, window, _| {
                    for row in 0..3 {
                        for column in 0..2 {
                            let dot = Bounds::new(
                                point(
                                    bounds.left() + px(4. + column as f32 * 5.),
                                    bounds.top() + px(2. + row as f32 * 5.),
                                ),
                                size(px(2.), px(2.)),
                            );
                            window.paint_quad(fill(dot, rgb(ink)).corner_radii(px(1.)));
                        }
                    }
                },
            )
            .size_full(),
        )
}
pub(super) fn item_icon(id: &str) -> Glyph {
    if let Some(icon) = Glyph::sort_id(id) { return icon; }
    match id {
        "All" => Glyph::Files,
        "Documents" => Glyph::Document,
        "Folders" => Glyph::Folder,
        "Images" => Glyph::Picture,
        "Media" => Glyph::Media,
        "Apps" | "Applications" => Glyph::Applications,
        "Executables" => Glyph::Application,
        "preset-audio" => Glyph::Volume,
        "preset-video" => Glyph::Play,
        "preset-archives" => Glyph::Archive,
        "preset-code" => Glyph::Terminal,
        "preset-fonts" => Glyph::Text,
        "preset-design" => Glyph::Palette,
        "preset-ebooks" => Glyph::Book,
        "preset-images" => Glyph::ImageCover,
        _ => Glyph::Tag,
    }
}
impl Browser {
    pub(super) fn filter_sort_primary_button(
        &self,
        id: u64,
        label: &str,
        enabled: bool,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let d = self.settings_design(cx);
        self.settings_visual_action(
            id,
            label,
            Role::Button,
            SettingsActionState::Checked(false),
            enabled,
            primary_button_surface(&t, enabled)

            .min_h(px(d.control_height))
            .px(px(d.card_padding))
            .py(px(d.card_gap / 4.))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(d.field))
            .child(label.to_owned()),
            action,
            cx,
        )
    }
    pub(super) fn filter_sort_icon_button(
        &self,
        id: u64,
        label: &str,
        icon: Glyph,
        enabled: bool,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let d = self.settings_design(cx);
        self.settings_visual_action(
            id,
            label,
            Role::Button,
            SettingsActionState::Checked(false),
            enabled,
            div()
                .size(px(d.control_height))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(ui_style::Metrics::new(&t).card_radius))
                .text_color(rgb(if enabled { t.text } else { t.disabled }))
                .child(ui_style::glyph(
                    icon,
                    ui_style::Typography::ICON,
                    if enabled { t.text } else { t.disabled },
                )),
            action,
            cx,
        )
    }
    pub(super) fn filter_sort_input(
        &self,
        id: u64,
        label: &str,
        input: Entity<input::Input>,
        enabled: bool,
        cx: &App,
    ) -> AnyElement {
        let frame = self.accessibility_frame.as_ref().expect("settings frame");
        if enabled {
            semantic::element(
                input.clone(),
                id,
                1,
                Role::TextInput,
                label,
                Some(semantic::Route::InputEntity(input.clone())),
                Some(input.read(cx).focus.clone()),
                frame,
            )
            .value(input.read(cx).buffer.text.clone())
            .into_any_element()
        } else {
            semantic::element(
                self.settings_note(&input.read(cx).buffer.text, cx),
                id,
                1,
                Role::TextInput,
                label,
                None,
                None,
                frame,
            )
            .disabled(true)
            .read_only()
            .value(input.read(cx).buffer.text.clone())
            .into_any_element()
        }
    }
    pub(super) fn filter_sort_grip(
        &self,
        page: Entity<SettingsUi>,
        kind: DragKind,
        key: String,
        label: String,
        enabled: bool,
        cx: &App,
    ) -> AnyElement {
        let t = self.theme.read(cx);
        let drag = DragItem {
            page,
            kind,
            key,
            label,
            theme: self.theme.clone(),
            pick_offset: None,
        };
        div()
            .id(SharedString::from(format!("filter-sort-grip-{}", drag.key)))
            .flex_none()
            .w(px(ui_style::Typography::ICON + 4.))
            .h(px(self.settings_design(cx).control_height))
            .flex()
            .items_center()
            .justify_center()
            .child(six_dots(if enabled { t.muted } else { t.disabled }))
            .when(enabled, |body| {
                body.cursor_pointer()
                    .on_drag(drag, |drag: &DragItem, offset, _, cx| {
                        let mut preview = drag.clone();
                        if matches!(preview.kind, DragKind::SortShown | DragKind::SortHidden) {
                            preview.pick_offset = Some(offset);
                        }
                        cx.new(|_| preview)
                    })
            })
            .into_any_element()
    }
    pub(super) fn filter_sort_drop_row(
        &self,
        row: Div,
        page: Entity<SettingsUi>,
        kind: DragKind,
        before: String,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        row.id(SharedString::from(format!("filter-sort-drop-{before}")))
            .on_drop(cx.listener(move |host, drag: &DragItem, _, cx| {
                host.filter_sort_drop(&page, kind, Some(before.clone()), drag, cx);
                cx.stop_propagation();
            }))
    }
    pub(super) fn filter_sort_row_label(
        &self,
        id: u64,
        label: &str,
        selected: bool,
        selection: bool,
        enabled: bool,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let d = self.settings_design(cx);
        self.settings_visual_action(
            id,
            label,
            if selection {
                Role::RadioButton
            } else {
                Role::Button
            },
            SettingsActionState::Checked(selected),
            enabled,
            div()
                .w_full()
                .min_w_0()
                .min_h(px(d.control_height))
                .flex()
                .items_center()
                .text_size(px(d.field))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(t.text))
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .child(label.to_owned()),
                ),
            action,
            cx,
        )
    }
    /// Each list owns its own viewport and right-edge rail. No centre splitter or shared rail.
    pub(super) fn filter_sort_scroll(
        &self,
        page: Entity<SettingsUi>,
        slot: usize,
        count: usize,
        body: Div,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = page.read(cx).filter_sort.as_ref().unwrap();
        let scroll = state.scrolls[slot].clone();
        let feedback = state.rails[slot].clone();
        let d = self.settings_design(cx);
        let row_height = d.control_height + d.card_gap / 2.;
        let height = row_height * count.clamp(1, 9) as f32;
        let painted = scroll.clone();
        let ink = self.theme.read(cx).muted;
        let reduce_motion=self.theme.read(cx).reduce_motion;
        let painted_feedback = feedback.clone();
        let paint = canvas(
            |bounds, _, _| bounds,
            move |_, _, window, cx| {
                let bounds = painted.bounds();
                let overflow = f32::from(painted.max_offset().height);
                if overflow <= 1. / window.scale_factor() + 0.01 {
                    return;
                }
                let geometry = crate::scrollbar::Geometry::new(
                    f32::from(bounds.size.height),
                    f32::from(bounds.size.height) + overflow,
                );
                let top = geometry.thumb_top(-f32::from(painted.offset().y));
                let width = crate::scrollbar::thumb_width(
                    painted_feedback.hover.get(),
                    painted_feedback.grab.get().is_some(),
                );
                let rail_bounds=Bounds::new(point(bounds.right()-px(12.),bounds.top()),size(px(12.),bounds.size.height));
                let alpha=crate::scrollbar::opacity(("filter-sort-fade",slot),rail_bounds,f32::from(painted.offset().y),overflow,
                    painted_feedback.grab.get().is_some(),reduce_motion,window,cx);
                window.paint_quad(
                    fill(
                        Bounds::new(
                            point(bounds.right() - px(width), bounds.top() + px(top)),
                            size(px(width), px(geometry.thumb)),
                        ),
                        crate::scrollbar::ink(ink,alpha),
                    )
                    .corner_radii(px(width / 2.)),
                );
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        let hover = feedback.hover.clone();
        let down = feedback.grab.clone();
        let up = feedback.grab.clone();
        let outside = feedback.grab.clone();
        let down_scroll = scroll.clone();
        let moving_scroll = scroll.clone();
        let moving = feedback.grab.clone();
        let viewport = div()
            .id(("filter-sort-scroll", slot))
            .w_full()
            .min_w_0()
            .h(px(height))
            .relative()
            .child(
                div()
                    .id(("filter-sort-scroll-body", slot))
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .child(body.w_full().min_w_0().pr(px(12.))),
            )
            .child(paint)
            .child(
                div()
                    .id(("filter-sort-rail", slot))
                    .absolute()
                    .right_0()
                    .top_0()
                    .bottom_0()
                    .w(px(12.))
                    .on_hover(cx.listener(move |_, over: &bool, _, cx| {
                        hover.set(*over);
                        cx.notify();
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |_, event: &MouseDownEvent, _, cx| {
                            let bounds = down_scroll.bounds();
                            let overflow = f32::from(down_scroll.max_offset().height);
                            if overflow <= 0. {
                                return;
                            }
                            let geometry = crate::scrollbar::Geometry::new(
                                f32::from(bounds.size.height),
                                f32::from(bounds.size.height) + overflow,
                            );
                            let y = f32::from(event.position.y - bounds.top());
                            let top = geometry.thumb_top(-f32::from(down_scroll.offset().y));
                            let grab = if y >= top && y <= top + geometry.thumb {
                                y - top
                            } else {
                                geometry.thumb / 2.
                            };
                            down.set(Some(grab));
                            set_scroll(&down_scroll, y - grab);
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    )
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(move |_, _, _, cx| {
                            up.set(None);
                            cx.notify();
                        }),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(move |_, _, _, cx| {
                            outside.set(None);
                            cx.notify();
                        }),
                    ),
            )
            .on_mouse_move(cx.listener(move |_, event: &MouseMoveEvent, _, cx| {
                if let Some(grab) = moving.get() {
                    let y = f32::from(event.position.y - moving_scroll.bounds().top()) - grab;
                    set_scroll(&moving_scroll, y);
                    cx.notify();
                    cx.stop_propagation();
                }
            }));
        viewport.into_any_element()
    }
}
fn set_scroll(scroll: &ScrollHandle, top: f32) {
    let view = f32::from(scroll.bounds().size.height);
    let overflow = f32::from(scroll.max_offset().height);
    let geometry = crate::scrollbar::Geometry::new(view, view + overflow);
    scroll.set_offset(point(scroll.offset().x, px(-geometry.scroll_at(top))));
}

// settings_visual_action owns the Button hover style. Keep this surface inert:
// installing choice_card's hover too panics when an edit first enables Save.
fn primary_button_surface(t: &ThemeSnapshot, enabled: bool) -> Div {
    div().min_w_0().border_1()
        .rounded(px(ui_style::Metrics::new(t).control_radius))
        .border_color(rgb(if enabled { t.accent } else { t.border }))
        .bg(ui_style::choice_tint(t, true))
        .text_color(rgb(if enabled { t.text } else { t.disabled }))
        .when(enabled, |d| d.shadow(vec![ui_style::choice_shadow(t)]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn save_surface_accepts_its_single_action_hover_after_dirty_transition() {
        let theme = ThemeSnapshot::new(fm_contracts::Skin::Light, 1);
        for enabled in [false, true, false, true] {
            let _ = primary_button_surface(&theme, enabled)
                .when(enabled, |d| d.hover(|s| s.bg(ui_style::command_hover_surface(&theme, false))));
        }
    }
}
