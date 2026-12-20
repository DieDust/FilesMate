//! One topmost window, one independent authorization per submitted plan.
use super::sizing::{self, Preview};
use super::*;
#[link(name = "user32")]
unsafe extern "system" {
    fn MessageBeep(kind: u32) -> i32;
}
use windows::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos},
};
fn announce(w: &mut Window) {
    let hwnd = crate::host_search::native_window_handle(w);
    if hwnd != 0 {
        crate::preview_window::install_resize_edges(hwnd);
        // SAFETY: this HWND belongs to this window. Only change its Z order.
        unsafe {
            let _ = SetWindowPos(
                HWND(hwnd as _),
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
            );
        }
    }
    w.activate_window();
    // MB_ICONINFORMATION uses the user's Windows sound scheme and mute state.
    unsafe {
        MessageBeep(0x40);
    }
}

struct Drag {
    index: usize,
    top: f32,
    limit: Preview,
}

pub(super) struct Inbox {
    cards: Vec<Entity<Card>>,
    theme: Entity<ThemeSnapshot>,
    grouped: bool,
    changed: Instant,
    drag: Option<Drag>,
    manual: Option<Vec<f32>>,
    viewport: f32,
}
impl Inbox {
    pub(super) fn new(
        plan: Rc<Review>,
        theme: Entity<ThemeSnapshot>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self {
            cards: Vec::new(),
            theme,
            grouped: false,
            changed: Instant::now(),
            drag: None,
            manual: None,
            viewport: 0.,
        };
        view.append(plan, w, cx);
        announce(w);
        cx.spawn_in(w, async move |this, cx| {
            loop {
                Timer::after(Duration::from_millis(350)).await;
                if !matches!(this.update_in(cx, |s, w, cx| s.refresh(w, cx)), Ok(true)) {
                    break;
                }
            }
        })
        .detach();
        view
    }
    fn refresh(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let old = self.cards.len();
        self.cards.retain(|c| {
            let id = &c.read(cx).plan.id;
            ACTIVE.with_borrow(|all| {
                all.iter()
                    .any(|p| p.plan.id == *id && p.decision.is_none() && p.live())
            })
        });
        if self.cards.is_empty() {
            INBOX.set(None);
            w.remove_window();
            return false;
        }
        if self.cards.len() != old {
            self.reset_sizes();
            self.changed = Instant::now();
            w.focus(&self.cards[0].read(cx).focus);
            cx.notify();
        }
        true
    }
    pub(super) fn append(&mut self, plan: Rc<Review>, w: &mut Window, cx: &mut Context<Self>) {
        let first = self.cards.is_empty();
        if !first && !self.grouped {
            self.grouped = true;
            self.cards[0].update(cx, |card, cx| {
                card.grouped = true;
                cx.notify();
            });
        }
        let card = cx.new(|cx| Card::new(plan, self.theme.clone(), w, cx));
        if first {
            w.focus(&card.read(cx).focus);
        } else {
            card.update(cx, |s, _| {
                s.grouped = true;
                s.select_group(false);
            });
        }
        cx.observe(&card, |_, _, cx| cx.notify()).detach();
        self.reset_sizes();
        self.cards.push(card);
        self.changed = Instant::now();
        if self.grouped {
            // Grow around the old center only when a new group needs the room.
            let t = self.theme.read(cx);
            let desired = self
                .cards
                .iter()
                .map(|c| Self::preview(c.read(cx), t).initial)
                .sum::<f32>()
                + sizing::chrome(self.cards.len());
            let mut bounds = w.bounds();
            let max_height = w
                .display(cx)
                .map(|d| f32::from(d.bounds().size.height) * 0.82)
                .unwrap_or(690.);
            let height = (desired.min(720.) * w.content_scale()).min(max_height);
            if bounds.size.height < px(height) {
                let top = bounds.origin.y - (px(height) - bounds.size.height) * 0.5;
                bounds.origin.y = top.max(
                    w.display(cx)
                        .map(|d| d.bounds().origin.y + px(12.))
                        .unwrap_or(px(0.)),
                );
                let scale = w.scale_factor() / w.content_scale();
                let hwnd = crate::host_search::native_window_handle(w);
                if hwnd != 0 {
                    // SAFETY: same live HWND, same UI thread. Do not steal focus
                    // again or move the pointer as further batches arrive.
                    let placed = unsafe {
                        SetWindowPos(
                            HWND(hwnd as _),
                            Some(HWND_TOPMOST),
                            (f32::from(bounds.origin.x) * scale).round() as i32,
                            (f32::from(bounds.origin.y) * scale).round() as i32,
                            (f32::from(bounds.size.width) * scale).round() as i32,
                            (height * scale).round() as i32,
                            SWP_NOACTIVATE,
                        )
                    };
                    // WM_SIZE is synchronous here. Its callback cannot re-enter
                    // the borrowed App, so refresh the viewport before rendering.
                    if placed.is_ok() {
                        w.sync_native_geometry(cx);
                    } else {
                        w.resize(size(bounds.size.width, px(height)));
                    }
                }
            }
        }
        cx.notify();
    }
    fn preview(c: &Card, t: &ThemeSnapshot) -> Preview {
        Preview::new(Layout::new(&c.plan, t), c.plan.items.len())
    }
    fn reset_sizes(&mut self) {
        self.manual = None;
        self.drag = None;
    }
    fn resize_preview(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        if !e.dragging() {
            self.drag = None;
            return;
        }
        if let (Some(d), Some(heights)) = (&self.drag, &mut self.manual) {
            let next = (f32::from(e.position.y) - d.top)
                .round()
                .clamp(d.limit.min, d.limit.max);
            if heights[d.index] != next {
                heights[d.index] = next;
                self.changed = Instant::now();
                cx.notify();
            }
        }
    }
    fn divider(
        &self,
        index: usize,
        limit: Preview,
        heights: &[f32],
        t: &ThemeSnapshot,
        cx: &Context<Self>,
    ) -> AnyElement {
        let bar = div().w_full().flex_none().h(px(sizing::GAP));
        if limit.max <= limit.min {
            return bar.into_any_element();
        }
        let theme = t.clone();
        let snapshot = heights.to_vec();
        let active = self.drag.as_ref().is_some_and(|d| d.index == index);
        bar.id(("review-height", index))
            .cursor(CursorStyle::ResizeUpDown)
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .rounded(px(2.))
                    .h(px(3.))
                    .w(px(34.))
                    .bg(rgb(if active {
                        t.accent
                    } else {
                        ui_style::blend(t.muted, t.border, 0.45)
                    })),
            )
            .hover(|d| d.bg(rgb(ui_style::blend(t.accent, t.sidebar, 0.10))))
            .tooltip(move |_, cx| {
                cx.new(|_| ui_style::Hint {
                    text: tr("拖动调整大小，双击重置").into(),
                    theme: theme.clone(),
                })
                .into()
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if e.click_count == 2 {
                        s.reset_sizes();
                    } else {
                        s.drag = Some(Drag {
                            index,
                            top: f32::from(e.position.y) - snapshot[index],
                            limit,
                        });
                        s.manual = Some(snapshot.clone());
                    }
                    s.changed = Instant::now();
                    cx.notify();
                }),
            )
            .into_any_element()
    }
    fn selected(&self, cx: &App) -> Vec<String> {
        self.cards
            .iter()
            .filter_map(|c| {
                let s = c.read(cx);
                (s.chosen && s.include.iter().any(|v| *v)).then(|| s.plan.id.clone())
            })
            .collect()
    }
    fn confirm(&mut self, snapshot: &[String], w: &mut Window, cx: &mut Context<Self>) {
        // Never carry a click over a layout change, cancellation or new arrival.
        if self.drag.is_some()
            || self.changed.elapsed() < Duration::from_millis(450)
            || self.selected(cx) != snapshot
        {
            return;
        }
        for c in &self.cards {
            let card = c.read(cx);
            if snapshot.contains(&card.plan.id) {
                card.approve();
            }
        }
        self.refresh(w, cx);
    }
}

impl Render for Inbox {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.grouped
            && let Some(card) = self.cards.first()
        {
            return card.clone().into_any_element();
        }
        let t = self.theme.read(cx).clone();
        let radius = ui_style::CornerRadii::new(&t);
        let frame = ui_style::sync_popup_corners(w, cx, radius.surface);
        let ids = self.selected(cx);
        let count = ids.len();
        let total = self.cards.len();
        let all = count == total
            && self
                .cards
                .iter()
                .all(|c| c.read(cx).include.iter().all(|v| *v));
        let danger = self.cards.iter().any(|c| {
            let c = c.read(cx);
            c.chosen
                && matches!(
                    c.plan.kind,
                    Kind::Recycle | Kind::OverwriteCopy | Kind::OverwriteMove
                )
        });
        let caption = localization::format(
            "mcp.review.groups",
            &[("count", count.to_string()), ("total", total.to_string())],
        );
        let viewport = f32::from(w.viewport_size().height);
        if self.viewport != viewport {
            self.viewport = viewport;
            self.reset_sizes();
        }
        let previews: Vec<_> = self
            .cards
            .iter()
            .map(|c| Self::preview(c.read(cx), &t))
            .collect();
        let heights = self
            .manual
            .clone()
            .unwrap_or_else(|| sizing::fit(&previews, viewport));
        let mut rows = div()
            .id("requests")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .px(px(sizing::GAP))
            .pt(px(sizing::GAP))
            .bg(rgb(t.sidebar));
        for (index, card) in self.cards.iter().enumerate() {
            let c = card.read(cx);
            let height = heights[index];
            rows = rows
                .child(
                    div()
                        .id(SharedString::from(c.plan.id.clone()))
                        .flex_none()
                        .bg(rgb(t.panel))
                        .w_full()
                        .h(px(height))
                        .rounded(px(radius.control))
                        .overflow_hidden()
                        .border_1()
                        .border_color(rgb(if c.chosen {
                            ui_style::blend(t.accent, t.panel, 0.52)
                        } else {
                            t.border
                        }))
                        .child(card.clone()),
                )
                .child(self.divider(index, previews[index], &heights, &t, cx));
        }
        let select = div()
            .id("all-groups")
            .flex()
            .items_center()
            .gap(px(8.))
            .cursor_pointer()
            .child(selection_mark(&t, all, !all && count > 0))
            .child(tr("mcp.review.select_groups"))
            .on_click(cx.listener(move |s, _, _, cx| {
                for card in &s.cards {
                    card.update(cx, |c, cx| {
                        c.select_group(!all);
                        cx.notify()
                    });
                }
                cx.notify();
            }));
        let header = div()
            .w_full()
            .h(px(sizing::HEADER))
            .px(px(PAD))
            .flex_none()
            .flex()
            .gap(px(10.))
            .items_center()
            .border_b_1()
            .border_color(rgb(t.border))
            .window_control_area(WindowControlArea::Drag)
            .child(ui_style::glyph(Glyph::Shield, 20., t.accent))
            .child(
                div()
                    .text_size(px(t.font_size + 3.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("mcp.review.title")),
            )
            .child(clipped(caption, t.details_font_size, t.muted, &t))
            .child(
                centered(30.)
                    .h(px(30.))
                    .id("close-inbox")
                    .rounded(px(radius.control))
                    .cursor_pointer()
                    .hover(|d| d.bg(rgb(t.hover)))
                    .child(ui_style::glyph(Glyph::Close, 16., t.muted))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, w, _| w.remove_window()),
            );
        let footer = div()
            .w_full()
            .h(px(sizing::FOOTER))
            .flex_none()
            .px(px(PAD))
            .flex()
            .items_center()
            .gap(px(10.))
            .border_t_1()
            .border_color(rgb(t.border))
            .child(select)
            .child(div().flex_1())
            .child(
                button_face(
                    "dismiss-inbox",
                    tr("mcp.review.cancel_groups"),
                    Tone::Neutral,
                    true,
                    &t,
                )
                .h(px(36.))
                .px(px(14.))
                .on_click(|_, w, _| w.remove_window()),
            )
            .child(
                button_face(
                    "accept-inbox",
                    tr("mcp.review.confirm_groups"),
                    if danger {
                        Tone::DangerSolid
                    } else {
                        Tone::Primary
                    },
                    count > 0,
                    &t,
                )
                .h(px(36.))
                .px(px(14.))
                .when(count > 0, |d| {
                    d.on_click(cx.listener(move |s, _, w, cx| s.confirm(&ids, w, cx)))
                }),
            );
        div()
            .size_full()
            .flex()
            .flex_col()
            .rounded(px(frame))
            .overflow_hidden()
            .font(ui_style::font(&t))
            .text_color(rgb(t.text))
            .text_size(px(t.font_size))
            .bg(rgb(t.panel))
            .on_mouse_move(cx.listener(|s, e: &MouseMoveEvent, _, cx| s.resize_preview(e, cx)))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|s, _, _, cx| {
                    if s.drag.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|s, _, _, cx| {
                    if s.drag.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .child(header)
            .child(rows)
            .child(footer)
            .into_any_element()
    }
}
