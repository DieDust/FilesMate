//! Time-based motion policy shared by controls. No timers or window state.
use std::time::{Duration, Instant};

pub(crate) fn ease_out(progress: f32) -> f32 {
    let progress = if progress.is_finite() { progress.clamp(0., 1.) } else { 1. };
    1. - (1. - progress).powi(3)
}


/// Track the visible destination rather than an element's mount lifetime.
/// A delayed page, metadata refresh or remount cannot replay the entrance.
#[derive(Default)]
pub(crate) struct ViewTransition {
    shown: Option<(u64, std::path::PathBuf)>,
    entry: Option<(Instant, i8)>,
}

impl ViewTransition {
    /// Only a new tab or committed directory can begin a transition. A fast
    /// sequence shares the remaining time so repeated input never pulses.
    pub(crate) fn observe(&mut self, session: u64, path: &std::path::Path, now: Instant,
        duration: Duration, folders: bool) -> Option<(f32, f32)> {
        let Some((owner, old)) = self.shown.as_mut() else {
            self.shown = Some((session, path.to_owned()));
            return None;
        };
        let tab = session != *owner;
        if tab || old.as_path() != path {
            let direction = if tab { 0 } else if !path.as_os_str().is_empty() && old.starts_with(path) { -1 } else { 1 };
            *owner = session;
            path.clone_into(old);
            if self.entry.is_none_or(|(start, _)| now.saturating_duration_since(start) >= duration) {
                self.entry = Some((now, direction));
            } else if self.entry.is_some_and(|(_, active)| active != direction) {
                // A reversal should not displace the new list in the old direction.
                self.entry = None;
            }
        }
        let (start, direction) = self.entry?;
        let elapsed = now.saturating_duration_since(start);
        if elapsed >= duration || (!folders && direction != 0) {
            self.entry = None;
            return None;
        }
        let remaining = 1. - ease_out(elapsed.as_secs_f32() / duration.as_secs_f32());
        Some((1. - 0.08 * remaining, f32::from(direction) * 2. * remaining))
    }
}

#[derive(Clone, Copy)]
pub(crate) struct SpringSample {
    pub(crate) value: f32,
    pub(crate) speed: f32,
    pub(crate) active: bool,
}

pub(crate) struct Spring {
    start: [f32; 2],
    goal: f32,
    since: Instant,
    duration: Duration,
}

impl Spring {
    pub(crate) fn new(value: f32, now: Instant) -> Self {
        Self { start: [value, 0.], goal: value, since: now, duration: Duration::ZERO }
    }

    pub(crate) fn retarget(&mut self, goal: f32, duration: Duration, now: Instant) -> SpringSample {
        if duration.is_zero() {
            *self = Self::new(goal, now);
        } else if self.goal != goal {
            let previous = self.sample(now);
            self.restart(previous.value, previous.speed, goal, duration, now);
        }
        self.sample(now)
    }

    pub(crate) fn restart(&mut self, value: f32, speed: f32, goal: f32, duration: Duration, now: Instant) {
        *self = Self { start: [value, speed], goal, since: now, duration };
    }

    pub(crate) fn sample(&self, now: Instant) -> SpringSample {
        let elapsed = now.saturating_duration_since(self.since);
        let settled = SpringSample { value: self.goal, speed: 0., active: false };
        if elapsed >= self.duration { return settled; }
        if self.start == [self.goal, 0.] { return settled; }
        if elapsed.is_zero() {
            return SpringSample { value: self.start[0], speed: self.start[1], active: true };
        }
        let t = elapsed.as_secs_f32();
        let rate = 9. / self.duration.as_secs_f32();
        let residual = self.start[0] - self.goal;
        let bias = self.start[1] + rate * residual;
        let envelope = (-rate * t).exp();
        let value = self.goal + (residual + bias * t) * envelope;
        let speed = (self.start[1] - rate * bias * t) * envelope;
        if (value - self.goal).abs() < 0.02 && speed.abs() < 0.1 { return settled; }
        SpringSample { value, speed, active: true }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reversing_keeps_position_and_velocity_then_stops() {
        let start = Instant::now();
        let duration = Duration::from_millis(180);
        let mut spring = Spring::new(3., start);
        for index in 0..6 {
            let now = start + Duration::from_millis(20 * index);
            let old = spring.sample(now);
            let sample = spring.retarget(if index % 2 == 0 { 8. } else { 3. }, duration, now);
            assert!((sample.value - old.value).abs() < 0.00001);
            assert_eq!(sample.speed, old.speed);
        }
        let end = spring.sample(start + Duration::from_secs(10));
        assert_eq!((end.value, end.speed, end.active), (3., 0., false));
        let snap = spring.retarget(8., Duration::ZERO, start);
        assert_eq!((snap.value, snap.active), (8., false));
    }

    #[test]
    fn navigation_uses_displayed_path_and_redraws_cannot_restart_it() {
        let mut state = ViewTransition::default();
        let start = Instant::now();
        let duration = Duration::from_millis(100);
        let mut frame = |path: &str, ms| state.observe(1, path.as_ref(),
            start + Duration::from_millis(ms), duration, true);
        assert!(frame("root", 0).is_none());
        assert!(frame("root", 230).is_none());
        let first = frame("root/a", 260).unwrap();
        let middle = frame("root/a", 310).unwrap();
        assert!(first.0 >= 0.9 && middle.0 > first.0 && middle.1 < first.1);
        assert!(frame("root/a", 360).is_none());
        assert!(frame("root/a", 900).is_none());
        assert!(frame("root", 910).unwrap().1 < 0.);
        assert!(frame("root/b", 930).is_none());
    }

    #[test]
    fn rapid_tabs_share_the_clock_and_motion_options_never_replay() {
        let mut state = ViewTransition::default();
        let start = Instant::now();
        let duration = Duration::from_millis(100);
        let mut frame = |id, path: &str, ms, duration, folders| state.observe(
            id, path.as_ref(), start + Duration::from_millis(ms), duration, folders);
        assert!(frame(1, "a", 0, duration, true).is_none());
        let first = frame(2, "b", 10, duration, false).unwrap();
        let next = frame(3, "c", 60, duration, false).unwrap();
        assert!(next.0 > first.0 && first.1 == 0. && next.1 == 0.);
        assert!(frame(3, "c", 110, duration, true).is_none());
        assert!(frame(3, "c/d", 120, duration, false).is_none());
        assert!(frame(3, "c/d", 130, duration, true).is_none());
        assert!(frame(2, "b", 140, Duration::ZERO, true).is_none());
        assert!(frame(2, "b", 150, duration, true).is_none());
    }

    #[test]
    fn gpui_easing_stays_in_the_allowed_range() {
        for n in 0..=1000 { assert!((0. ..=1.).contains(&ease_out(n as f32 / 1000.))); }
        assert_eq!(ease_out(0.), 0.);
        assert_eq!(ease_out(1.), 1.);
    }
}
