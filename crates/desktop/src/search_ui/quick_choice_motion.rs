//! Interruptible selection opacity; first paint and reduced motion never animate.
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Motion { transition: Option<Transition> }
struct Transition { from: f32, to: f32, start: Instant, duration: Duration }
impl Transition {
    fn sample(&self, now: Instant) -> (f32, bool) {
        let progress = if self.duration.is_zero() { 1. } else {
            (now.saturating_duration_since(self.start).as_secs_f32() / self.duration.as_secs_f32()).min(1.)
        };
        let eased = progress * progress * (3. - 2. * progress);
        (self.from + (self.to - self.from) * eased, progress < 1. && self.from != self.to)
    }
}
impl Motion {
    pub(super) fn update(&mut self, selected: bool, duration: Duration, now: Instant) -> (f32, bool) {
        let to = if selected { 1. } else { 0. };
        match self.transition.as_mut() {
            None => self.transition = Some(Transition { from: to, to, start: now, duration: Duration::ZERO }),
            Some(current) if duration.is_zero() => {
                *current = Transition { from: to, to, start: now, duration };
            }
            Some(current) if current.to != to => {
                *current = Transition { from: current.sample(now).0, to, start: now, duration };
            }
            _ => {}
        }
        self.transition.as_ref().unwrap().sample(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn initial_and_same_selection_do_not_flash_or_restart() {
        let now = Instant::now(); let d = Duration::from_millis(100); let mut m = Motion::default();
        assert_eq!(m.update(false, d, now), (0., false));
        assert_eq!(m.update(true, d, now), (0., true));
        assert_eq!(m.update(true, d, now + d / 2), (0.5, true));
        assert_eq!(m.update(true, d, now + d), (1., false));
        assert_eq!(Motion::default().update(true, d, now), (1., false));
    }
    #[test]
    fn rapid_toggle_reverses_from_current_opacity_without_jump() {
        let now = Instant::now(); let d = Duration::from_millis(100); let mut m = Motion::default();
        m.update(false, d, now); m.update(true, d, now);
        assert_eq!(m.update(false, d, now + d / 2), (0.5, true));
        assert_eq!(m.update(false, d, now + d), (0.25, true));
        assert_eq!(m.update(false, d, now + d + d / 2), (0., false));
    }
    #[test]
    fn reducing_motion_during_transition_settles_immediately() {
        let now = Instant::now(); let d = Duration::from_millis(100); let mut m = Motion::default();
        m.update(false, d, now); m.update(true, d, now);
        assert_eq!(m.update(true, Duration::ZERO, now + d / 4), (1., false));
        assert_eq!(m.update(false, Duration::ZERO, now + d / 2), (0., false));
    }
    #[test]
    fn multi_select_cards_animate_independently() {
        let now = Instant::now(); let d = Duration::from_millis(100);
        let mut a = Motion::default(); let mut b = Motion::default();
        a.update(true, d, now); b.update(false, d, now);
        b.update(true, d, now);
        assert_eq!(a.update(true, d, now + d / 2), (1., false));
        assert_eq!(b.update(true, d, now + d / 2), (0.5, true));
    }
}
