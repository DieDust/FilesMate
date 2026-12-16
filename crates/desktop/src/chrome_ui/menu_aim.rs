//! Track one passage toward the visible child, not just one mouse event.
//! Coordinates are logical pixels, the same as the measured popup geometry.
use super::layout::{Rect, approaches_open_submenu};
use std::time::{Duration, Instant};

type Point = (f32, f32);
pub(super) const SETTLE: Duration = Duration::from_millis(185);
const MAX_TRIP: Duration = Duration::from_millis(1200);
const LOOKBACK: Duration = Duration::from_millis(100);
const SLOP: f32 = 3.0;

#[derive(Default)]
pub(super) struct Aim {
    history: [Option<(Point, Instant)>; 24],
    head: usize,
    current: Option<Point>,
    trip: Option<Trip>,
}
struct Trip {
    owner: Rect,
    child: Rect,
    start: Point,
    best: Point,
    began: Instant,
    advanced: Instant,
}
fn inside(p: Point, r: Rect) -> bool {
    p.0 >= r.x && p.0 < r.x + r.width && p.1 >= r.y && p.1 < r.y + r.height
}
impl Aim {
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }
    pub(super) fn sample(&mut self, at: Point, now: Instant) {
        if self.current == Some(at) {
            return;
        }
        self.current = Some(at);
        self.history[self.head] = Some((at, now));
        self.head = (self.head + 1) % self.history.len();
        if let Some(t) = self.trip.as_mut() {
            if !t.advance(at, now) {
                self.trip = None;
                // Never re-arm from samples preceding a turn or a timeout.
                self.history.fill(None);
                self.history[0] = Some((at, now));
                self.head = 1;
            }
        }
    }
    pub(super) fn toward(&mut self, owner: Rect, child: Rect, now: Instant) -> bool {
        if self
            .trip
            .as_ref()
            .is_some_and(|t| t.owner == owner && t.child == child && t.remaining(now).is_some())
        {
            return true;
        }
        self.trip = None;
        let Some(at) = self.current else { return false };
        // A sample describes the pointer position until the *next* move.
        // After a pause over the parent, Windows may deliver the very first
        // move on a sibling. Bound the time outside the parent, not the time
        // spent reading it. The first older point can only be the departure
        // point; never look back through a pause elsewhere.
        let mut anchor = None;
        for i in 1..=self.history.len() {
            let Some((p, t)) =
                self.history[(self.head + self.history.len() - i) % self.history.len()]
            else {
                break;
            };
            let older = now.saturating_duration_since(t) > LOOKBACK;
            if older && (i == 1 || anchor.is_some()) {
                break;
            }
            if inside(p, owner) {
                anchor = Some(p);
                if (at.0 - p.0).abs() >= 9. {
                    break;
                }
            } else if anchor.is_some() {
                break;
            }
            if older {
                break;
            }
        }
        let Some(start) = anchor else { return false };
        let mut trip = Trip {
            owner,
            child,
            start,
            best: start,
            began: now,
            advanced: now,
        };
        if !trip.advance(at, now) || trip.best == start {
            return false;
        }
        self.trip = Some(trip);
        true
    }
    pub(super) fn remaining(&self, now: Instant) -> Option<Duration> {
        self.trip.as_ref()?.remaining(now)
    }
    pub(super) fn over(&self, row: Rect) -> bool {
        self.current.is_some_and(|p| inside(p, row))
    }
}
impl Trip {
    fn remaining(&self, now: Instant) -> Option<Duration> {
        let until = (self.began + MAX_TRIP).min(self.advanced + SETTLE);
        (until > now).then(|| until - now)
    }
    fn advance(&mut self, p: Point, now: Instant) -> bool {
        if self.remaining(now).is_none() || inside(p, self.child) || inside(p, self.owner) {
            return false;
        }
        // Constrain the diagonal to the child's *near* edge, including flipped
        // panels. A slight hand tremor should not end the gesture. Near the
        // owner the narrower opening lets vertical exploration win immediately.
        let side = if self.child.x >= self.owner.x + self.owner.width {
            1.
        } else {
            -1.
        };
        let dx = (p.0 - self.best.0) * side;
        if dx < -SLOP || (dx <= SLOP && (p.1 - self.best.1).abs() > self.owner.height * 0.48) {
            return false;
        }
        if (p.0 - self.start.0) * side < ((p.1 - self.start.1).abs() * 0.15).max(1.0) {
            return false;
        }
        let edge = if side > 0. {
            self.child.x
        } else {
            self.child.x + self.child.width
        };
        let margin = Rect {
            y: self.child.y - 5.,
            height: self.child.height + 10.,
            ..self.child
        };
        if !approaches_open_submenu(self.start, p, self.owner, margin) {
            return false;
        }
        // Once near the opening, accept small vertical corrections. Only real
        // progress extends the idle grace, never jitter or another row crossing.
        if dx >= 2. || (p.0 - edge).abs() < 1. {
            self.best = p;
            self.advanced = now;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const O: Rect = Rect {
        x: 40.,
        y: 100.,
        width: 180.,
        height: 28.,
    };
    const R: Rect = Rect {
        x: 224.,
        y: 96.,
        width: 166.,
        height: 290.,
    };
    fn replay(points: &[(f32, f32, u64)], child: Rect) -> Vec<bool> {
        let mut a = Aim::default();
        let start = Instant::now();
        points
            .iter()
            .map(|&(x, y, n)| {
                let now = start + Duration::from_millis(n);
                a.sample((x, y), now);
                a.toward(O, child, now)
            })
            .collect()
    }
    #[test]
    fn multi_row_diagonal_survives_until_the_child() {
        let points = [
            (90., 115., 0),
            (121., 141., 20),
            (152., 170., 65),
            (183., 201., 156),
            (215., 228., 247),
            (240., 244., 314),
        ];
        assert_eq!(replay(&points, R), [false, true, true, true, true, false]);
        let flipped = points.map(|(x, y, t)| (260. - x, y, t));
        assert_eq!(
            replay(&flipped, Rect { x: -130., ..R }),
            [false, true, true, true, true, false]
        );
    }
    #[test]
    fn vertical_scan_turn_back_or_pause_release_the_item() {
        assert_eq!(
            replay(&[(91., 118., 0), (92., 145., 22), (93., 170., 53)], R),
            [false, false, false]
        );
        assert_eq!(
            replay(&[(90., 112., 0), (152., 140., 22), (145., 146., 30)], R),
            [false, true, false]
        );
        assert_eq!(
            replay(&[(90., 112., 0), (152., 140., 22), (152., 163., 45)], R),
            [false, true, false]
        );
        assert_eq!(
            replay(&[(90., 112., 0), (152., 140., 22), (178., 163., 220)], R),
            [false, true, false]
        );
    }
    #[test]
    fn small_steps_cross_a_gap_but_stale_or_vertical_motion_does_not_arm() {
        for (speed, delay, expect) in [(1., 8, true), (0., 8, false), (1., 140, false)] {
            let mut a = Aim::default();
            let now = Instant::now();
            for i in 0..8 {
                a.sample(
                    (120. + speed * i as f32, 124. + i as f32),
                    now + Duration::from_millis(i),
                );
            }
            assert_eq!(a.toward(O, R, now + Duration::from_millis(delay)), expect);
        }
    }
    #[test]
    fn stationary_pointer_does_not_rearm_even_near_the_edge() {
        let mut a = Aim::default();
        let now = Instant::now();
        a.sample((160., 110.), now);
        a.sample((192., 144.), now);
        assert!(a.toward(O, R, now));
        a.sample((193., 144.), now + Duration::from_millis(110));
        assert!(a.remaining(now + SETTLE).is_none());
        a.reset();
        assert!(!a.toward(O, R, now));
    }

    #[test]
    fn held_extension_row_to_gif_across_date_and_size_after_mouse_moves_coalesce() {
        // Real window samples. After reading the menu the next delivered event
        // is already over Date, 620ms after the last one over Extensions.
        let owner = Rect {
            x: 556.,
            y: 241.,
            width: 286.,
            height: 39.,
        };
        let child = Rect {
            x: 282.5,
            y: 241.,
            width: 260.,
            height: 336.,
        };
        for flip in [false, true] {
            let x = |v: f32| if flip { 1398. - v } else { v };
            let side = if flip {
                Rect {
                    x: x(child.x + child.width),
                    ..child
                }
            } else {
                child
            };
            let mut a = Aim::default();
            let start = Instant::now();
            for (px, py, ms) in [
                (690., 260., 0),
                (653., 291., 620),
                (605., 332., 698),
                (557., 372., 776),
                (509., 413., 854),
            ] {
                let now = start + Duration::from_millis(ms);
                a.sample((x(px), py), now);
                if ms == 620 || ms == 698 {
                    assert!(a.toward(owner, side, now));
                }
                assert_eq!(a.remaining(now).is_some(), (620..854).contains(&ms));
            }
        }
    }

    #[test]
    fn a_pause_on_the_owner_does_not_protect_vertical_scanning_or_a_move_away() {
        for (x, y) in [(107., 150.), (104., 165.), (70., 150.)] {
            assert_eq!(replay(&[(105., 114., 0), (x, y, 2400)], R), [false, false]);
        }
    }

    #[test]
    fn slow_progress_is_allowed_but_hovering_a_sibling_has_a_deadline() {
        let mut a = Aim::default();
        let start = Instant::now();
        a.sample((56., 110.), start);
        for n in 1..=7 {
            let now = start + Duration::from_millis(n * 135);
            a.sample((56. + n as f32 * 21., 110. + n as f32 * 22.), now);
            assert!(a.toward(O, R, now), "step {n}");
        }
        assert!(a.remaining(start + Duration::from_millis(1180)).is_none());
    }
}
