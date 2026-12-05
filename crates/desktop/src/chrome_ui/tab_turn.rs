use std::time::{Duration, Instant};

struct Turn {
    tab: u64,
    from: f32,
    to: f32,
    started: Instant,
    duration: Duration,
}

impl Turn {
    fn lift(&self, now: Instant) -> f32 {
        let progress = (now.saturating_duration_since(self.started).as_secs_f32()
            / self.duration.as_secs_f32()).min(1.);
        let eased = 1. - (1. - progress).powi(3);
        self.from + (self.to - self.from) * eased
    }
}

#[derive(Default)]
pub(crate) struct Motion {
    selected: Option<u64>,
    turns: Vec<Turn>,
}

impl Motion {
    pub(crate) fn advance(&mut self, selected: u64, now: Instant, duration: Duration,
        live: impl Fn(u64) -> bool) -> bool {
        let previous = self.selected.replace(selected);
        let Some(previous) = previous.filter(|_| !duration.is_zero()) else {
            self.turns.clear();
            return false;
        };
        self.turns.retain(|turn| live(turn.tab)
            && now.saturating_duration_since(turn.started) < turn.duration);

        if previous != selected {
            let from = self.lift(previous, now).unwrap_or(1.);
            let next = self.lift(selected, now).unwrap_or(0.);
            self.turns.retain(|turn| turn.tab != selected && turn.tab != previous);
            if from > 0. && live(previous) {
                self.turns.push(Turn { tab: previous, from, to: 0., started: now, duration });
            }
            if next < 1. {
                self.turns.push(Turn { tab: selected, from: next, to: 1., started: now, duration });
            }
        }
        !self.turns.is_empty()
    }

    pub(crate) fn lift(&self, tab: u64, now: Instant) -> Option<f32> {
        self.turns.iter().find(|turn| turn.tab == tab).map(|turn| turn.lift(now))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TURN: Duration = Duration::from_millis(140);

    #[test]
    fn first_tab_is_already_raised_and_another_tab_lifts_from_its_base() {
        let now = Instant::now();
        let mut motion = Motion::default();
        assert!(!motion.advance(1, now, TURN, |_| true));
        assert!(motion.advance(2, now, TURN, |_| true));
        assert_eq!(motion.lift(1, now), Some(1.));
        assert_eq!(motion.lift(2, now), Some(0.));
        let middle = now + TURN / 3;
        assert!(motion.lift(1, middle).unwrap() < 1.);
        assert!(motion.lift(2, middle).unwrap() > 0.);
        assert!(!motion.advance(2, now + TURN, TURN, |_| true));
        assert_eq!(motion.lift(1, now + TURN), None);
    }

    #[test]
    fn reversing_a_wheel_turn_uses_the_current_outline_heights() {
        let now = Instant::now();
        let mut motion = Motion::default();
        motion.advance(1, now, TURN, |_| true);
        motion.advance(2, now, TURN, |_| true);
        let reverse = now + TURN / 4;
        let heights = [motion.lift(1, reverse), motion.lift(2, reverse)];
        assert!(motion.advance(1, reverse, TURN, |_| true));
        assert_eq!([motion.lift(1, reverse), motion.lift(2, reverse)], heights);
        assert!(!motion.advance(1, reverse + TURN, TURN, |_| true));
    }

    #[test]
    fn closing_a_tab_and_reducing_motion_remove_history() {
        let now = Instant::now();
        let mut motion = Motion::default();
        motion.advance(1, now, TURN, |_| true);
        motion.advance(2, now, TURN, |_| true);
        let close = now + TURN / 3;
        assert!(motion.advance(2, close, TURN, |id| id == 2));
        assert_eq!(motion.lift(1, close), None);
        assert!(!motion.advance(2, close, Duration::ZERO, |_| true));
        assert_eq!(motion.lift(2, close), None);
    }
}
