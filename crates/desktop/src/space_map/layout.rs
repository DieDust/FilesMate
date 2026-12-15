//! Layout changes reuse the inventory and save only preferences, never scan data.
use super::*;
use serde::{Deserialize, Serialize};
pub(super) const KEY: &str = "disk_space_layout_v1";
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
        self.side = self.side.clamp(15, 75);
        self.stack = self.stack.clamp(15, 75);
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
    pub fn span(self, available: f32) -> f32 {
        let min: f32 = if self.kind == Arrangement::Stack { 94. } else { 180. };
        (available * self.portion() as f32 / 100.).clamp(min.min(available * 0.45), available * 0.75)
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
    pub origin: f32,
    pub span: f32,
    pub available: f32,
    pub start: Layout,
}
impl Divider {
    fn slide(self, at: f32) -> Layout {
        let mut layout = self.start;
        layout.set_portion(((self.span + at - self.origin) * 100. / self.available.max(1.)).round() as u8);
        layout.bounded()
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
        if self.layout == layout {
            return;
        }
        self.layout = layout;
        self.peek = None;
        self.hovered = None;
        self.motion.borrow_mut().snap();
        self.remember(cx)
    }
    pub(super) fn finish_drag(&mut self, cx: &mut Context<Self>) {
        if let Some(divider) = self.drag.take() {
            if divider.start != self.layout {
                self.remember(cx)
            }
            cx.notify()
        }
    }
    pub(super) fn slide(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(divider) = self.drag else { return };
        if e.pressed_button != Some(MouseButton::Left) {
            self.finish_drag(cx);
            return;
        }
        let next = divider.slide(if divider.start.kind == Arrangement::Stack {
            e.position.y.into()
        } else {
            e.position.x.into()
        });
        if next != self.layout {
            self.layout = next;
            cx.notify()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Arrangement, Divider, Layout, effective_arrangement};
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
        assert_eq!((l.side, l.stack, l.depth, l.gap, l.scale), (15, 75, 1, 10, 75));
        assert_eq!(serde_json::from_value::<Layout>(serde_json::json!(l)).unwrap(), l);
        assert_eq!(serde_json::from_str::<Layout>("{}").unwrap(), Layout::default());
    }
    #[test]
    fn divider_tracks_each_axis_without_collapsing_either_pane() {
        let mut d = Divider {
            origin: 200.,
            span: 300.,
            available: 1000.,
            start: Layout::default(),
        };
        assert_eq!(d.slide(400.).side, 50);
        d.start.kind = Arrangement::Stack;
        assert_eq!(d.slide(250.).stack, 35);
        assert_eq!(d.slide(250.).side, 25);
        assert!(d.slide(-500.).span(300.) >= 94.);
        assert!(d.slide(2000.).span(300.) < 300.);
    }
}
