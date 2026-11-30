use crate::{Browser, TabKind, semantic, ui_style};
use fm_contracts::ThemeSnapshot;
use fm_settings::view_preferences::{IconSize, ViewMode};
use gpui::{prelude::*, *};
use std::{cell::Cell, rc::Rc};

const NODE: u64 = 69647;

fn level_at(fraction: f32) -> IconSize {
    let size = (fraction.clamp(0., 1.) * (IconSize::ALL.len() - 1) as f32).round() as usize;
    IconSize::ALL[size]
}

fn level_index(size: IconSize) -> usize {
    IconSize::ALL.iter().position(|candidate| *candidate == size).unwrap_or(0)
}

impl Browser {
    fn footer_zoom_current(&self, session: u64, cx: &App) -> bool {
        let tab = &self.tabs[self.active];
        tab.session.id == session && tab.kind == TabKind::Directory
            && !tab.sleeping && !tab.unavailable && !tab.relocating
            && !self.recursive_view() && self.naming.is_none()
            && self.active_folder_view(cx).mode == ViewMode::Icons
    }

    fn footer_zoom_to(&mut self, session: u64, size: IconSize, cx: &mut Context<Self>) {
        if !self.footer_zoom_current(session, cx) || self.active_folder_view(cx).icon_size == size {
            return;
        }
        self.change_folder_view(|view| view.icon_size = size, cx);
        cx.notify();
    }

    pub(super) fn render_footer_zoom(&self, width: f32, theme: &ThemeSnapshot, w: &mut Window,
        frame: &semantic::Frame, cx: &mut Context<Self>) -> Option<AnyElement> {
        let session = self.tabs[self.active].session.id;
        if !self.footer_zoom_current(session, cx) { return None; }
        let current = self.active_folder_view(cx).icon_size;
        let index = level_index(current);
        let label = fm_settings::localization::tr("图标大小");
        let value = fm_settings::localization::tr(current.label()).to_owned();
        let handle = self.semantic_focus(NODE, cx).tab_stop(true);
        let click_focus = handle.clone();
        let keyboard = handle.clone();
        let dragging = w.use_keyed_state(("footer-zoom-drag", session), cx, |_, _| Cell::new(false));
        let press_state = dragging.clone();
        let held_state = dragging.clone();
        let host = cx.weak_entity();
        let bounds = Rc::new(Cell::new(None::<Bounds<Pixels>>));
        let measured = bounds.clone();
        let slide = |b: Bounds<Pixels>, x: Pixels| {
            let width = f32::from(b.size.width - px(12.)).max(1.);
            level_at(f32::from(x - b.left() - px(6.)) / width)
        };
        let ink = rgb(theme.accent);
        let track = rgb(theme.border);
        let surface = ui_style::surface(theme, theme.panel);
        let thumb = 10.;
        let bar = div().id("footer-icon-size").relative().flex_none()
            .w(px(if width < 530. { 74. } else { 112. })).h(px(22.))
            .rounded(px(ui_style::CornerRadii::new(theme).control))
            .border_1().border_color(transparent_black()).focus(|style| style.border_color(ink))
            .track_focus(&handle).tab_stop(true).cursor_pointer()
            .tooltip({ let theme = theme.clone(); move |_, cx| cx.new(|_| ui_style::Hint {
                text: fm_settings::localization::tr("图标大小 · 拖动滑块或使用方向键").to_owned(),
                theme: theme.clone(),
            }).into() })
            .child(canvas(
                move |b, _, _| { measured.set(Some(b)); b },
                move |_, b, w, _| {
                    let length = (b.size.width - px(12.)).max(px(1.));
                    let start = b.left() + px(6.);
                    let y = b.center().y;
                    let amount = length * (index as f32 / (IconSize::ALL.len() - 1) as f32);
                    w.paint_quad(fill(Bounds::new(point(start, y - px(1.5)), size(length, px(3.))), track)
                        .corner_radii(px(1.5)));
                    if amount > px(0.) {
                        w.paint_quad(fill(Bounds::new(point(start, y - px(1.5)), size(amount, px(3.))), ink)
                            .corner_radii(px(1.5)));
                    }
                    w.paint_quad(fill(Bounds::new(point(start + amount - px(thumb / 2.), y - px(thumb / 2.)),
                        size(px(thumb), px(thumb))), surface).corner_radii(px(thumb / 2.))
                        .border_color(ink).border_widths(px(1.5)));
                    let drag_host = host.clone();
                    let state = held_state.clone();
                    w.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                        if phase != DispatchPhase::Capture || !state.read(cx).get() { return; }
                        if e.pressed_button != Some(MouseButton::Left) {
                            state.read(cx).set(false);
                            return;
                        }
                        let size = slide(b, e.position.x);
                        let _ = drag_host.update(cx, |s,cx| s.footer_zoom_to(session, size, cx));
                        cx.stop_propagation();
                    });
                    let state = held_state.clone();
                    w.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture && e.button == MouseButton::Left
                            && state.read(cx).replace(false) {
                            cx.stop_propagation();
                        }
                    });
                },
            ).size_full())
            .on_mouse_down(MouseButton::Left,cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                if let Some(b) = bounds.get().filter(|b| b.contains(&e.position)) {
                    if s.footer_zoom_current(session, cx) {
                        w.focus(&click_focus);
                        press_state.read(cx).set(true);
                        s.footer_zoom_to(session, slide(b, e.position.x), cx);
                        cx.stop_propagation();
                    }
                }
            }))
            .on_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
                if !keyboard.is_focused(w) || e.keystroke.modifiers.modified() { return; }
                let current = level_index(s.active_folder_view(cx).icon_size);
                let index = match e.keystroke.key.as_str() {
                    "left" | "down" => current.saturating_sub(1),
                    "right" | "up" => (current + 1).min(IconSize::ALL.len() - 1),
                    "home" => 0,
                    "end" => IconSize::ALL.len() - 1,
                    _ => return,
                };
                s.footer_zoom_to(session, IconSize::ALL[index], cx);
                cx.stop_propagation();
            }));
        Some(semantic::element(bar, NODE, 1, fm_platform_windows::accessibility::Role::Slider,
            label, None, Some(handle), frame).value(value).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;

    #[test]
    fn footer_zoom_quantizes_all_levels_and_clamps_the_track() {
        for (index, level) in IconSize::ALL.into_iter().enumerate() {
            assert_eq!(level_at(index as f32 / (IconSize::ALL.len() - 1) as f32), level);
        }
        assert_eq!(level_at(-1.), IconSize::Small);
        assert_eq!(level_at(2.), IconSize::Maximum);
    }
}
