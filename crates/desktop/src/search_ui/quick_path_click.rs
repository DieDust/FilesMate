use fm_contracts::item_interaction::ClickTiming;
use std::time::{Duration, Instant};

pub(super) const LONG_PRESS_MS: u64 = 420;

fn close(a: [f32; 2], b: [f32; 2], timing: ClickTiming) -> bool {
    (a[0] - b[0]).abs() <= timing.tolerance_x.max(8.)
        && (a[1] - b[1]).abs() <= timing.tolerance_y.max(8.)
}

struct Hold<Key> {
    key: Key,
    depth: usize,
    token: u64,
    started_at: Instant,
    origin: [f32; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ClickOutcome {
    ConsumedByLongPress,
    SelectRow,
    Open,
}

pub(super) struct State<Key> {
    hold: Option<Hold<Key>>,
    consumed_key: Option<Key>,
    sequence: u64,
}

impl<Key> Default for State<Key> {
    fn default() -> Self {
        Self {
            hold: None,
            consumed_key: None,
            sequence: 0,
        }
    }
}

impl<Key: Clone + PartialEq> State<Key> {
    pub(super) fn cancel(&mut self) -> bool {
        let had = self.hold.take().is_some();
        self.consumed_key = None;
        had
    }

    pub(super) fn begin_hold(
        &mut self,
        key: Key,
        depth: usize,
        origin: [f32; 2],
        at: Instant,
    ) -> (u64, Duration) {
        self.consumed_key = None;
        self.sequence = self.sequence.wrapping_add(1);
        let token = self.sequence;
        self.hold = Some(Hold {
            key,
            depth,
            token,
            started_at: at,
            origin,
        });
        (token, Duration::from_millis(LONG_PRESS_MS))
    }

    pub(super) fn move_pointer(&mut self, pos: [f32; 2], timing: ClickTiming) -> bool {
        if let Some(hold) = &self.hold
            && !close(hold.origin, pos, timing)
        {
            self.hold = None;
            return true;
        }
        false
    }

    pub(super) fn release_pointer(&mut self) -> bool {
        self.hold.take().is_some()
    }

    pub(super) fn finish_hold(&mut self, token: u64) -> Option<(Key, usize)> {
        if self.hold.as_ref()?.token != token {
            return None;
        }
        let hold = self.hold.take()?;
        self.consumed_key = Some(hold.key.clone());
        Some((hold.key, hold.depth))
    }

    pub(super) fn take_click_action(&mut self, key: &Key, click_count: usize) -> ClickOutcome {
        if self.consumed_key.as_ref() == Some(key) {
            self.consumed_key = None;
            return ClickOutcome::ConsumedByLongPress;
        }
        if click_count >= 2 {
            ClickOutcome::Open
        } else {
            ClickOutcome::SelectRow
        }
    }

    pub(super) fn hold_progress(&self, key: &Key, depth: usize, now: Instant) -> Option<f32> {
        let hold = self.hold.as_ref()?;
        if hold.key == *key && hold.depth == depth {
            let elapsed = now.saturating_duration_since(hold.started_at).as_secs_f32();
            Some((elapsed / (LONG_PRESS_MS as f32 / 1000.)).clamp(0.0, 1.0))
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_click_selects_row_without_locking_folder_scope() {
        let mut state = State::default();
        let at = Instant::now();
        let (token, delay) = state.begin_hold("row-a", 0, [20., 10.], at);
        assert_eq!(delay, Duration::from_millis(LONG_PRESS_MS));
        assert!(state.release_pointer());
        assert_eq!(state.finish_hold(token), None);
        assert_eq!(state.take_click_action(&"row-a", 1), ClickOutcome::SelectRow);
    }

    #[test]
    fn double_click_on_path_opens_item() {
        let mut state = State::default();
        let at = Instant::now();
        let _ = state.begin_hold("row-a", 0, [20., 10.], at);
        state.release_pointer();
        assert_eq!(state.take_click_action(&"row-a", 2), ClickOutcome::Open);
    }

    #[test]
    fn holding_past_threshold_locks_clicked_level_and_consumes_release() {
        let mut state = State::default();
        let at = Instant::now();
        let (token, _) = state.begin_hold("row-a", 2, [20., 10.], at);
        let mid = state.hold_progress(&"row-a", 2, at + Duration::from_millis(210));
        assert!(mid.is_some_and(|p| p > 0.45 && p < 0.55));
        assert_eq!(state.finish_hold(token), Some(("row-a", 2)));
        assert_eq!(state.finish_hold(token), None);
        assert_eq!(
            state.take_click_action(&"row-a", 1),
            ClickOutcome::ConsumedByLongPress
        );
    }

    #[test]
    fn dragging_away_cancels_long_press_before_threshold() {
        let mut state = State::default();
        let at = Instant::now();
        let timing = ClickTiming::default();
        let (token, _) = state.begin_hold("row-a", 1, [20., 10.], at);
        assert!(state.move_pointer([48., 10.], timing));
        assert_eq!(state.finish_hold(token), None);
    }
}
