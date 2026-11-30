//! Reusable GPUI RGB picker. Uses the real input/font/theme services and never persists colors.
use crate::{input::Input, ui_style};
use fm_contracts::{ThemeSnapshot, skin::Color};
use gpui::{prelude::*, *};
use std::{cell::RefCell, rc::Rc, sync::mpsc};

pub fn open(
    color: Color,
    theme: Entity<ThemeSnapshot>,
    cx: &mut App,
) -> Task<Result<Option<Color>, String>> {
    let (tx, rx) = mpsc::channel();
    let result = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(430.), px(370.)),
                cx,
            ))),
            titlebar: Some(TitlebarOptions {
                title: Some(fm_settings::localization::tr("选择颜色").into()),
                ..Default::default()
            }),
            window_min_size: Some(size(px(380.), px(340.))),
            ..Default::default()
        },
        |w, cx| { crate::ui_scale::observe(w, cx); cx.new(|cx| Picker::new(color, theme, tx, cx)) },
    );
    cx.background_executor().spawn(async move {
        result.map_err(|e| e.to_string())?;
        rx.recv()
            .map_err(|_| "Color picker closed without a result".into())
    })
}

pub struct Picker {
    theme: Entity<ThemeSnapshot>,
    value: Color,
    original: Color,
    hex: Entity<Input>,
    valid: bool,
    tx: Option<mpsc::Sender<Option<Color>>>,
    focus: [FocusHandle; 5],
}
impl Drop for Picker {
    fn drop(&mut self) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(None);
        }
    }
}
impl Picker {
    fn new(
        color: Color,
        theme: Entity<ThemeSnapshot>,
        tx: mpsc::Sender<Option<Color>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let hex = cx.new(|cx| {
            let mut field = Input::new("#RRGGBB", theme.clone(), cx);
            field.buffer.text = format!("#{:06X}", color.rgb());
            field
        });
        cx.observe(&hex, |s, field, cx| {
            let field = field.read(cx);
            let parsed = if field.buffer.marked.is_none() {
                serde_json::from_value::<Color>(serde_json::Value::String(
                    field.buffer.text.clone(),
                ))
                .ok()
            } else {
                None
            };
            s.valid = parsed.is_some();
            if let Some(value) = parsed {
                s.value = value;
            }
            cx.notify();
        })
        .detach();
        cx.observe(&theme, |_, _, cx| cx.notify()).detach();
        Self {
            theme,
            value: color,
            original: color,
            hex,
            valid: true,
            tx: Some(tx),
            focus: std::array::from_fn(|_| cx.focus_handle()),
        }
    }
    fn channel(&self, index: usize) -> u32 {
        (self.value.rgb() >> (16 - index * 8)) & 255
    }
    fn set_channel(&mut self, index: usize, value: u32, cx: &mut Context<Self>) {
        let shift = 16 - index * 8;
        let rgb = (self.value.rgb() & !(255 << shift)) | (value.min(255) << shift);
        self.value =
            serde_json::from_value(serde_json::json!(format!("#{rgb:06X}"))).expect("24-bit RGB");
        self.valid = true;
        self.hex.update(cx, |field, cx| {
            field.buffer = Default::default();
            field.buffer.text = format!("#{rgb:06X}");
            field.buffer.selection = 7..7;
            field.buffer.anchor = 7;
            cx.notify();
        });
        cx.notify();
    }
    fn finish(&mut self, accept: bool, w: &mut Window) {
        if accept && !self.valid {
            return;
        }
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(accept.then_some(self.value));
        }
        w.remove_window();
    }
    fn slider(&self, index: usize, t: &ThemeSnapshot, cx: &mut Context<Self>) -> AnyElement {
        let value = self.channel(index);
        let base = self.value.rgb() & !(255 << (16 - index * 8));
        let bounds = Rc::new(RefCell::new(Bounds::<Pixels>::default()));
        let paint_bounds = bounds.clone();
        let down_bounds = bounds.clone();
        let focus = self.focus[index].clone();
        let click_focus = focus.clone();
        let from_point = move |x: Pixels, bounds: Bounds<Pixels>| {
            ((f32::from(x - bounds.origin.x) / f32::from(bounds.size.width).max(1.)).clamp(0., 1.)
                * 255.)
                .round() as u32
        };
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(div().w(px(16.)).child(["R", "G", "B"][index]))
            .child(
                div()
                    .id(("rgb-channel", index))
                    .track_focus(&focus)
                    .tab_stop(true)
                    .flex_1()
                    .h(px(30.))
                    .rounded(px(6.))
                    .border_2()
                    .border_color(rgb(t.border))
                    .focus(|s| s.border_color(rgb(t.focus)))
                    .relative()
                    .overflow_hidden()
                    .child(
                        canvas(
                            move |b, _, _| {
                                *paint_bounds.borrow_mut() = b;
                                b
                            },
                            move |_, b, w, _| {
                                for n in 0..64 {
                                    let cell = Bounds::new(
                                        point(
                                            b.origin.x + b.size.width * (n as f32 / 64.),
                                            b.origin.y,
                                        ),
                                        size(b.size.width / 64. + px(1.), b.size.height),
                                    );
                                    w.paint_quad(fill(
                                        cell,
                                        rgb(base | ((n * 255 / 63) << (16 - index * 8))),
                                    ));
                                }
                            },
                        )
                        .size_full(),
                    )
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left(relative(value as f32 / 255.))
                            .w(px(3.))
                            .bg(rgb(t.text)),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                            click_focus.focus(w);
                            s.set_channel(
                                index,
                                from_point(e.position.x, *down_bounds.borrow()),
                                cx,
                            );
                            cx.stop_propagation();
                        }),
                    )
                    .on_mouse_move(cx.listener(move |s, e: &MouseMoveEvent, _, cx| {
                        if e.pressed_button == Some(MouseButton::Left) {
                            s.set_channel(index, from_point(e.position.x, *bounds.borrow()), cx);
                        }
                    }))
                    .on_key_down(cx.listener(move |s, e: &KeyDownEvent, _, cx| {
                        let current = s.channel(index);
                        let next = match e.keystroke.key.as_str() {
                            "left" | "down" => current.saturating_sub(1),
                            "right" | "up" => (current + 1).min(255),
                            "home" => 0,
                            "end" => 255,
                            _ => return,
                        };
                        s.set_channel(index, next, cx);
                        cx.stop_propagation();
                    })),
            )
            .child(div().w(px(32.)).child(value.to_string()))
            .into_any_element()
    }
}
impl Render for Picker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme.read(cx).clone();
        let mut controls = div().flex().justify_end().gap(px(12.));
        for (index, accept, label) in [(3, false, fm_settings::localization::tr("取消")), (4, true, fm_settings::localization::tr("使用颜色"))] {
            controls = controls.child(
                div()
                    .id(("picker-result", index))
                    .track_focus(&self.focus[index])
                    .tab_stop(true)
                    .px(px(18.))
                    .py(px(9.))
                    .rounded(px(t.radius))
                    .border_1()
                    .border_color(rgb(t.border))
                    .bg(rgb(if accept { t.accent } else { t.panel }))
                    .text_color(rgb(if accept { t.on_accent } else { t.text }))
                    .focus(|s| s.border_2().border_color(rgb(t.focus)))
                    .child(label)
                    .on_click(cx.listener(move |s, _, w, _| s.finish(accept, w)))
                    .on_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
                        if matches!(e.keystroke.key.as_str(), "enter" | "space") {
                            s.finish(accept, w);
                            cx.stop_propagation();
                        }
                    })),
            );
        }
        div()
            .id("color-picker-scroll")
            .size_full()
            .overflow_y_scroll()
            .p(px(20.))
            .font(ui_style::font(&t))
            .text_size(px(t.font_size))
            .text_color(rgb(t.text))
            .bg(rgb(t.panel))
            .flex()
            .flex_col()
            .gap(px(14.))
            .on_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                if e.keystroke.key == "escape" {
                    s.finish(false, w);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .items_center()
                    .child(
                        div()
                            .size(px(45.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(rgb(t.border))
                            .bg(rgb(self.original.rgb())),
                    )
                    .child(
                        div()
                            .size(px(45.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(rgb(t.border))
                            .bg(rgb(self.value.rgb())),
                    )
                    .child(div().flex_1().child(self.hex.clone())),
            )
            .children((0..3).map(|index| self.slider(index, &t, cx)))
            .child(
                div()
                    .h(px(20.))
                    .text_color(rgb(if self.valid { t.muted } else { t.danger }))
                    .child(if self.valid {
                        fm_settings::localization::tr("RGB 通道支持拖动、方向键、Home / End")
                    } else {
                        fm_settings::localization::tr("请输入完整的 #RRGGBB")
                    }),
            )
            .child(controls)
    }
}
