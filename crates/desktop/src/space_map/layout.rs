//! Layout changes reuse the inventory and save only preferences, never scan data.
use super::*;
use serde::{Deserialize, Serialize};
pub(super) const KEY: &str = "disk_space_layout_v1";
pub(super) const DIVIDER_WIDTH: f32 = 12.;
pub(super) const HORIZONTAL_PADDING: f32 = 20.;
const MIN_PERCENT: u8 = 10;
const MAX_PERCENT: u8 = 90;
#[derive(Clone, Copy, Serialize, Deserialize, Default, PartialEq, Eq, Debug)]
pub(super) enum Arrangement {
    #[default]
    Side,
    Stack,
    Map,
    List,
}
#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Debug)]
#[serde(default)]
pub(super) struct Layout {
    pub kind: Arrangement,
    pub side: u8,
    pub stack: u8,
    pub depth: u8,
    pub gap: u8,
    pub scale: u8,
}
impl Default for Layout {
    fn default() -> Self {
        Self {
            kind: Arrangement::Side,
            side: 25,
            stack: 33,
            depth: Self::AUTO,
            gap: 3,
            scale: 100,
        }
    }
}
impl Layout {
    pub const AUTO: u8 = u8::MAX;

    pub fn step_depth(self, visible: u8, increase: bool) -> u8 {
        let current = if self.depth == Self::AUTO { visible } else { self.depth };
        if increase {
            current.saturating_add(1).min(view::MAX_DEPTH)
        } else {
            current.saturating_sub(1).max(1)
        }
    }

    pub fn bounded(mut self) -> Self {
        self.side = self.side.clamp(MIN_PERCENT, MAX_PERCENT);
        self.stack = self.stack.clamp(MIN_PERCENT, MAX_PERCENT);
        if self.depth != Self::AUTO {
            self.depth = self.depth.clamp(1, view::MAX_DEPTH);
        }
        self.gap = self.gap.min(10);
        self.scale = self.scale.clamp(75, 160);
        self
    }
    pub fn portion(&self) -> u8 {
        if self.kind == Arrangement::Stack {
            self.stack
        } else {
            self.side
        }
    }
    pub fn set_portion(&mut self, p: u8) {
        if self.kind == Arrangement::Stack {
            self.stack = p
        } else {
            self.side = p
        }
    }
    fn constrain(self, span: f32, available: f32) -> f32 {
        let (list, map): (f32, f32) = if self.kind == Arrangement::Stack {
            (94., 90.)
        } else {
            (180., 160.)
        };
        let min = list.min(available * 0.45).max(available * MIN_PERCENT as f32 / 100.);
        let max = (available - map.min(available * 0.45)).min(available * MAX_PERCENT as f32 / 100.);
        span.clamp(min, max)
    }
    pub fn span(self, available: f32) -> f32 {
        self.constrain(available * self.portion() as f32 / 100., available)
    }
    pub fn displayed_portion(self, region: Option<Size<Pixels>>) -> u8 {
        let Some(region) = region else { return self.portion() };
        let extent = if self.kind == Arrangement::Stack {
            f32::from(region.height) - 16.
        } else {
            f32::from(region.width) - HORIZONTAL_PADDING
        };
        let available = (extent - DIVIDER_WIDTH).max(1.);
        (self.span(available) * 100. / available).round() as u8
    }
}

pub(super) fn effective_arrangement(
    saved: Arrangement,
    available_width: f32,
    font_size: f32,
    compact_list: bool,
) -> (Arrangement, bool) {
    let narrow_side = (font_size * 35.).clamp(460., 560.);
    if saved == Arrangement::Side && available_width < narrow_side {
        (
            if compact_list {
                Arrangement::List
            } else {
                Arrangement::Map
            },
            true,
        )
    } else {
        (saved, false)
    }
}

#[derive(Clone, Copy)]
pub(super) struct Divider {
    origin: f32,
    initial_span: f32,
    available: f32,
    pub span: f32,
    pub start: Layout,
}
impl Divider {
    pub fn new(start: Layout, available: f32, at: Point<Pixels>) -> Self {
        let span = start.span(available);
        Self { origin: Self::axis(start.kind, at), initial_span: span, span, available, start }
    }
    fn axis(kind: Arrangement, at: Point<Pixels>) -> f32 {
        if kind == Arrangement::Stack { at.y.into() } else { at.x.into() }
    }
    fn slide(&mut self, at: Point<Pixels>) -> bool {
        let delta = Self::axis(self.start.kind, at) - self.origin;
        let next = self.start.constrain(self.initial_span + delta, self.available);
        let moved = next != self.span;
        self.span = next;
        moved
    }
    pub fn percent(self) -> u8 {
        (self.span * 100. / self.available).round() as u8
    }
    fn committed(self) -> Layout {
        let mut layout = self.start;
        // A click on a minimum-sized pane must not change its saved wide-window ratio.
        if self.span != self.initial_span {
            layout.set_portion(self.percent());
        }
        layout
    }
}
impl Analyzer {
    pub(super) fn remember(&mut self, cx: &mut Context<Self>) {
        let layout = self.layout;
        let saved = self.owner.upgrade().is_some_and(|host| {
            let prefs = host.read(cx).preferences.clone();
            prefs.update(cx, |state, cx| {
                let value = serde_json::json!(layout);
                if state.prefs.extensions.get(KEY) != Some(&value) {
                    state.change(
                        |p| {
                            p.extensions.insert(KEY.into(), value.clone());
                        },
                        cx,
                    );
                }
                state.prefs.extensions.get(KEY) == Some(&value)
            })
        });
        if !saved {
            self.notify("布局更改仅在此窗口生效", cx)
        }
        cx.notify()
    }
    pub(super) fn use_layout(&mut self, layout: Layout, cx: &mut Context<Self>) {
        let layout = layout.bounded();
        let dragging = self.drag.take().is_some();
        if self.layout == layout && !dragging {
            return;
        }
        self.layout = layout;
        self.peek = None;
        self.hovered = None;
        self.motion.borrow_mut().snap();
        self.remember(cx)
    }
    fn finish_drag(&mut self, at: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let Some(mut divider) = self.drag.take() else { return };
        if let Some(at) = at {
            // The last move may have been coalesced with the button release.
            divider.slide(at);
        }
        self.layout = divider.committed();
        if self.layout != divider.start {
            self.remember(cx)
        } else {
            cx.notify()
        }
    }
    // Treemap cells consume bubbling moves. Register in paint, before the press,
    // so even a fast first move over another cell or pane reaches the divider.
    pub(super) fn track_divider(page: WeakEntity<Self>, window: &mut Window) {
        let moving = page.clone();
        window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
            if phase != DispatchPhase::Capture { return; }
            let Some(page) = moving.upgrade() else { return };
            if page.read(cx).drag.is_none() { return; }
            page.update(cx, |s, cx| {
                if e.pressed_button != Some(MouseButton::Left) {
                    s.finish_drag(None, cx);
                } else if s.drag.as_mut().is_some_and(|d| d.slide(e.position)) {
                    cx.notify();
                }
            });
            cx.stop_propagation();
        });
        window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
            if phase != DispatchPhase::Capture || e.button != MouseButton::Left { return; }
            let Some(page) = page.upgrade() else { return };
            if page.read(cx).drag.is_some() {
                page.update(cx, |s, cx| s.finish_drag(Some(e.position), cx));
                cx.stop_propagation();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{Arrangement, Divider, Layout, effective_arrangement, point, px, size};
    #[test]
    fn temporary_narrow_pane_does_not_mutate_saved_wide_side_ratio() {
        let saved = Layout {
            kind: Arrangement::Side,
            side: 38,
            ..Default::default()
        };
        assert_eq!(effective_arrangement(saved.kind, 430., 13., false), (Arrangement::Map, true));
        assert_eq!(effective_arrangement(saved.kind, 430., 13., true), (Arrangement::List, true));
        assert_eq!(effective_arrangement(saved.kind, 600., 13., true), (Arrangement::Side, false));
        assert_eq!(effective_arrangement(Arrangement::Stack, 430., 13., false), (Arrangement::Stack, false));
        assert_eq!(saved.side, 38);
    }
    #[test]
    fn manual_depth_survives_upgrade_and_auto_follows_the_view() {
        let saved: Layout = serde_json::from_str(r#"{"depth":6}"#).unwrap();
        assert_eq!(saved.bounded().depth, 6);
        assert_eq!(saved.step_depth(1, true), 7);
        let auto = Layout::default().bounded();
        assert_eq!(auto.depth, Layout::AUTO);
        assert_eq!(auto.step_depth(11, false), 10);
        assert_eq!(auto.step_depth(32, true), 32);
        assert_eq!(auto.step_depth(1, false), 1);
    }
    #[test]
    fn preferences_are_bounded_and_round_trip() {
        let l = Layout {
            side: 0,
            stack: 255,
            depth: 0,
            gap: 20,
            scale: 30,
            ..Default::default()
        }
        .bounded();
        assert_eq!((l.side, l.stack, l.depth, l.gap, l.scale), (10, 90, 1, 10, 75));
        assert_eq!(serde_json::from_value::<Layout>(serde_json::json!(l)).unwrap(), l);
        assert_eq!(serde_json::from_str::<Layout>("{}").unwrap(), Layout::default());
    }
    #[test]
    fn divider_tracks_each_axis_without_collapsing_either_pane() {
        let origin = point(px(330.), px(420.));
        let mut d = Divider::new(Layout::default(), 1200., origin);
        assert!(d.slide(point(px(779.), px(36.))));
        assert_eq!((d.span, d.committed().side), (749., 62));
        assert!(d.slide(point(px(780.), px(36.))));
        assert_eq!(d.span, 750.);
        d.slide(point(px(2200.), px(-1.)));
        assert_eq!(d.span, 1040.);
        d.slide(point(px(-50.), px(300.)));
        assert_eq!(d.span, 180.);
        d.slide(origin);
        assert_eq!(d.committed(), d.start);
        let stacked = Layout { kind: Arrangement::Stack, ..Layout::default() };
        let mut d = Divider::new(stacked, 500., origin);
        d.slide(point(px(80.), px(655.)));
        assert_eq!((d.committed().stack, d.committed().side), (80, 25));
        d.slide(point(px(0.), px(0.)));
        assert_eq!(d.span, 94.);
    }
    #[test]
    fn a_click_or_drag_against_a_clamp_keeps_the_users_ratio() {
        let layout = Layout { side: 12, ..Layout::default() };
        let mut d = Divider::new(layout, 610., point(px(190.), px(30.)));
        assert!(!d.slide(point(px(165.), px(300.))));
        assert_eq!(d.committed(), layout);
        assert_eq!(d.committed().span(2000.), 240.);
        assert_eq!(layout.displayed_portion(Some(size(px(642.), px(600.)))), 30);
        assert_eq!(layout.displayed_portion(Some(size(px(2032.), px(600.)))), 12);
        let stacked = Layout { kind: Arrangement::Stack, stack: 90, ..layout };
        assert_eq!(stacked.displayed_portion(Some(size(px(642.), px(328.)))), 70);
        for width in [1., 80., 128., 459., 800., 4000.] {
            for p in [10, 50, 90] {
                let span = Layout { side: p, ..layout }.span(width);
                assert!(span > 0. && span < width);
            }
        }
    }
}
