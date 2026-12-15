//! Paint-time motion for space analysis: interruptible highlight springs and
//! scope transitions. Never touches the disk, owns timers, or relayouts the tree.
use crate::ui_style::motion::{Spring, ease_out};
use std::time::{Duration, Instant};

pub(super) type Rect = [f32; 4];

#[derive(Default)]
struct RectSpring {
    target: Option<Rect>,
    springs: Option<[Spring; 4]>,
}

impl RectSpring {
    fn clear(&mut self) {
        self.target = None;
        self.springs = None;
    }

    fn snap_next(&mut self) {
        self.springs = None;
    }

    fn update(
        &mut self,
        target: Option<Rect>,
        snap: bool,
        duration: Duration,
        now: Instant,
    ) -> Option<(Rect, bool)> {
        let Some(to) = target else {
            self.clear();
            return None;
        };
        if snap || duration.is_zero() || self.springs.is_none() {
            self.target = Some(to);
            self.springs = Some(std::array::from_fn(|i| Spring::new(to[i], now)));
            return Some((to, false));
        }
        if self.target != Some(to) {
            if let Some(springs) = self.springs.as_mut() {
                for (i, spring) in springs.iter_mut().enumerate() {
                    spring.retarget(to[i], duration, now);
                }
            }
            self.target = Some(to);
        }
        let springs = self.springs.as_ref()?;
        let samples = springs.each_ref().map(|spring| spring.sample(now));
        let rect = samples.map(|sample| sample.value);
        let active = samples.iter().any(|sample| sample.active);
        Some((rect, active))
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct ScopeSample {
    pub opacity: f32,
    pub slide_x: f32,
    pub expand_rect: Option<Rect>,
    pub expand_alpha: f32,
}

struct ScopeTransition {
    started: Instant,
    direction: i8,
    origin: Option<Rect>,
}

impl ScopeTransition {
    fn sample(&self, now: Instant, duration: Duration) -> Option<ScopeSample> {
        if duration.is_zero() {
            return None;
        }
        let elapsed = now.saturating_duration_since(self.started);
        if elapsed >= duration {
            return None;
        }
        let progress = (elapsed.as_secs_f32() / duration.as_secs_f32()).clamp(0., 1.);
        let eased = ease_out(progress);
        let remaining = 1. - eased;
        let expand_rect = if self.direction > 0 {
            self.origin.map(|[ox, oy, ow, oh]| {
                [
                    ox * remaining,
                    oy * remaining,
                    ow + (1. - ow) * eased,
                    oh + (1. - oh) * eased,
                ]
            })
        } else {
            None
        };
        Some(ScopeSample {
            opacity: 0.88 + 0.12 * eased,
            slide_x: f32::from(self.direction) * 6. * remaining,
            expand_rect,
            expand_alpha: remaining * 0.6,
        })
    }
}

#[derive(Default)]
pub(super) struct State {
    hover: RectSpring,
    selection: RectSpring,
    scope: Option<ScopeTransition>,
    pending_origin: Option<Rect>,
    last_map_size: [f32; 2],
}

#[derive(Default)]
pub(super) struct OverlayFrame {
    pub hover: Option<Rect>,
    pub selection: Option<Rect>,
    pub expand: Option<(Rect, f32)>,
    pub active: bool,
}

impl State {
    pub(super) fn set_pending_origin(&mut self, origin: Rect) {
        self.pending_origin = Some([
            origin[0].clamp(0., 1.),
            origin[1].clamp(0., 1.),
            origin[2].clamp(0., 1.),
            origin[3].clamp(0., 1.),
        ]);
    }

    pub(super) fn begin_scope(&mut self, direction: i8, now: Instant) {
        let origin = if direction > 0 {
            self.pending_origin.take()
        } else {
            self.pending_origin = None;
            None
        };
        self.hover.clear();
        self.selection.clear();
        self.scope = Some(ScopeTransition {
            started: now,
            direction,
            origin,
        });
    }

    pub(super) fn clear_targets(&mut self) {
        self.hover.clear();
        self.selection.clear();
    }

    pub(super) fn snap(&mut self) {
        self.hover.snap_next();
        self.selection.snap_next();
        self.scope = None;
        self.pending_origin = None;
    }

    pub(super) fn sample_scope(&mut self, now: Instant, duration: Duration) -> Option<ScopeSample> {
        let sample = self.scope.as_ref().and_then(|s| s.sample(now, duration));
        if sample.is_none() {
            self.scope = None;
        }
        sample
    }

    pub(super) fn sample_overlay(
        &mut self,
        hover_target: Option<Rect>,
        selection_target: Option<Rect>,
        map_size: [f32; 2],
        force_snap: bool,
        ring_duration: Duration,
        scope_duration: Duration,
        now: Instant,
    ) -> OverlayFrame {
        let resized = (map_size[0] - self.last_map_size[0]).abs() > 0.5
            || (map_size[1] - self.last_map_size[1]).abs() > 0.5;
        self.last_map_size = map_size;
        let snap = force_snap || resized;
        let mut active = false;

        let hover = self
            .hover
            .update(hover_target, snap, ring_duration, now)
            .map(|(rect, moving)| {
                active |= moving;
                rect
            });
        let selection = self
            .selection
            .update(selection_target, snap, ring_duration, now)
            .map(|(rect, moving)| {
                active |= moving;
                rect
            });
        let expand = if force_snap {
            self.scope = None;
            None
        } else {
            self.sample_scope(now, scope_duration).and_then(|sample| {
                active = true;
                sample.expand_rect.map(|norm| {
                    (
                        [
                            norm[0] * map_size[0],
                            norm[1] * map_size[1],
                            norm[2] * map_size[0],
                            norm[3] * map_size[1],
                        ],
                        sample.expand_alpha,
                    )
                })
            })
        };

        OverlayFrame {
            hover,
            selection,
            expand,
            active,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlight_spring_is_interruptible_and_snaps_on_resize_or_reduce_motion() {
        let start = Instant::now();
        let dur = Duration::from_millis(120);
        let mut state = State::default();
        let a = [0., 0., 100., 100.];
        let b = [120., 0., 80., 100.];
        let c = [220., 40., 60., 60.];

        let f0 = state.sample_overlay(Some(a), None, [400., 300.], false, dur, dur, start);
        assert_eq!(f0.hover, Some(a));
        assert!(!f0.active);

        let f1 = state.sample_overlay(Some(b), None, [400., 300.], false, dur, dur, start);
        assert!(f1.active);
        let mid = start + Duration::from_millis(40);
        let f_mid = state.sample_overlay(Some(b), None, [400., 300.], false, dur, dur, mid);
        let mid_x = f_mid.hover.unwrap()[0];
        assert!(mid_x > 0. && mid_x < 120.);

        // Interrupt mid-flight to a third tile: starts continuously from mid_x.
        let f_int = state.sample_overlay(Some(c), None, [400., 300.], false, dur, dur, mid);
        assert!((f_int.hover.unwrap()[0] - mid_x).abs() < 0.01);
        assert!(f_int.active);

        // Resizing the map snaps immediately with no lag.
        let f_resize = state.sample_overlay(Some(c), None, [420., 300.], false, dur, dur, mid);
        assert_eq!(f_resize.hover, Some(c));
        assert!(!f_resize.active);

        // Reduced motion (zero duration) snaps immediately.
        let f_rm = state.sample_overlay(Some(a), None, [420., 300.], false, Duration::ZERO, Duration::ZERO, mid);
        assert_eq!(f_rm.hover, Some(a));
        assert!(!f_rm.active);
    }

    #[test]
    fn scope_drill_expands_from_origin_and_settles_with_zero_idle_frames() {
        let start = Instant::now();
        let dur = Duration::from_millis(100);
        let mut state = State::default();
        state.set_pending_origin([0.1, 0.2, 0.4, 0.5]);
        state.begin_scope(1, start);

        let mid = state.sample_scope(start + Duration::from_millis(40), dur).unwrap();
        let r = mid.expand_rect.unwrap();
        assert!(r[0] < 0.1 && r[2] > 0.4 && r[2] < 1.0);
        assert!(mid.opacity > 0.88 && mid.opacity < 1.0);
        assert!(mid.expand_alpha > 0.);

        assert!(state.sample_scope(start + dur, dur).is_none());
        assert!(state.sample_scope(start + dur * 2, dur).is_none());
    }
}
