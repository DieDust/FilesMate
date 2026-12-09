use std::time::{Duration, Instant};

const DISPLAY_TIME: Duration = Duration::from_millis(2500);
pub(crate) const RESULT_RETENTION: Duration = Duration::from_millis(2800);

#[derive(Clone, Copy, Default)]
pub(crate) struct NotificationSlot {
    order: u64,
    hidden: bool,
    dismiss_at: Option<Instant>,
    pub(crate) wake_at: Option<Instant>,
}

pub(crate) struct NotificationFrame {
    pub(crate) leaving: bool,
    pub(crate) wake: Option<Instant>,
}

impl NotificationSlot {
    pub(crate) fn update(&mut self, order: u64, running: bool, enabled: bool, now: Instant,
        exit_duration: Duration) -> Option<NotificationFrame> {
        if order < self.order { return None; }
        if order > self.order {
            *self = Self { order, ..Default::default() };
        }
        // Once superseded or suppressed, an earlier notification cannot return.
        self.hidden |= !enabled;
        if self.hidden { return None; }
        if running {
            self.dismiss_at = None;
            self.wake_at = None;
            return Some(NotificationFrame { leaving: false, wake: None });
        }
        let dismiss_at = *self.dismiss_at.get_or_insert(now + DISPLAY_TIME);
        let leaving = now >= dismiss_at;
        let next = if leaving { dismiss_at + exit_duration } else { dismiss_at };
        if now >= next {
            self.hidden = true;
            self.wake_at = None;
            return None;
        }
        let wake = (self.wake_at != Some(next)).then_some(next);
        self.wake_at = Some(next);
        Some(NotificationFrame { leaving, wake })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANIMATION: Duration = Duration::from_millis(100);

    #[test]
    fn completion_fades_without_restarting_its_timer_on_renders() {
        let now = Instant::now();
        let mut slot = NotificationSlot::default();
        let frame = slot.update(1, false, true, now, ANIMATION).unwrap();
        assert!(!frame.leaving);
        assert_eq!(frame.wake, Some(now + DISPLAY_TIME));
        let frame = slot.update(1, false, true, now + Duration::from_secs(1), ANIMATION).unwrap();
        assert_eq!(frame.wake, None);
        let frame = slot.update(1, false, true, now + DISPLAY_TIME, ANIMATION).unwrap();
        assert!(frame.leaving);
        assert_eq!(frame.wake, Some(now + DISPLAY_TIME + ANIMATION));
        assert!(slot.update(1, false, true, now + DISPLAY_TIME + ANIMATION, ANIMATION).is_none());
    }

    #[test]
    fn running_card_stays_and_a_replacement_does_not_restore_it() {
        let now = Instant::now();
        let later = now + Duration::from_secs(10);
        let mut slot = NotificationSlot::default();
        assert!(slot.update(1, true, true, now, ANIMATION).unwrap().wake.is_none());
        assert!(slot.update(1, true, true, later, ANIMATION).is_some());
        let frame = slot.update(2, false, true, later, ANIMATION).unwrap();
        assert_eq!(frame.wake, Some(later + DISPLAY_TIME));
        assert!(slot.update(1, true, true, later, ANIMATION).is_none());
        assert!(slot.update(2, false, true, later + DISPLAY_TIME, Duration::ZERO).is_none());
        assert!(slot.update(1, false, true, later + DISPLAY_TIME, ANIMATION).is_none());
    }

    #[test]
    fn enabling_cards_does_not_replay_an_operation_hidden_by_the_setting() {
        let now = Instant::now();
        let mut slot = NotificationSlot::default();
        assert!(slot.update(1, false, false, now, ANIMATION).is_none());
        assert!(slot.update(1, false, true, now, ANIMATION).is_none());
        assert!(slot.update(2, false, true, now, ANIMATION).is_some());
    }

    #[test]
    fn counting_down_starts_when_current_progress_completes() {
        let now = Instant::now();
        let finished = now + Duration::from_secs(4);
        let mut slot = NotificationSlot::default();
        assert!(slot.update(1, true, true, now, ANIMATION).is_some());
        let frame = slot.update(1, false, true, finished, ANIMATION).unwrap();
        assert_eq!(frame.wake, Some(finished + DISPLAY_TIME));
    }
}
