//! Time-based motion policy shared by controls. No timers or window state.
use std::time::{Duration, Instant};

pub(crate) fn ease_out(progress: f32) -> f32 {
    let progress = if progress.is_finite() { progress.clamp(0., 1.) } else { 1. };
    1. - (1. - progress).powi(3)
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
    fn gpui_easing_stays_in_the_allowed_range() {
        for n in 0..=1000 { assert!((0. ..=1.).contains(&ease_out(n as f32 / 1000.))); }
        assert_eq!(ease_out(0.), 0.);
        assert_eq!(ease_out(1.), 1.);
    }
}
