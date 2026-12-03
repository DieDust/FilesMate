use fm_contracts::item_interaction::ClickTiming;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Pointer {
    pub(super) position: [f32; 2],
    pub(super) count: usize,
}

fn close(a: [f32; 2], b: [f32; 2], timing: ClickTiming) -> bool {
    (a[0] - b[0]).abs() <= timing.tolerance_x && (a[1] - b[1]).abs() <= timing.tolerance_y
}

struct Waiting<Key> {
    key: Key,
    depth: usize,
    token: u64,
    deadline: Instant,
    down: Pointer,
    up: [f32; 2],
}

struct Press<Key> {
    pointer: Pointer,
    at: Instant,
    earlier: Option<Waiting<Key>>,
}

pub(super) enum Decision {
    Ignore,
    Wait { token: u64, delay: Duration },
    Open,
}

pub(super) struct State<Key> {
    waiting: Option<Waiting<Key>>,
    press: Option<Press<Key>>,
    sequence: u64,
}

impl<Key> Default for State<Key> {
    fn default() -> Self { Self { waiting: None, press: None, sequence: 0 } }
}

impl<Key: PartialEq> State<Key> {
    pub(super) fn cancel(&mut self) {
        self.waiting = None;
        self.press = None;
    }

    pub(super) fn press(&mut self, pointer: Option<Pointer>, at: Instant, timing: ClickTiming) {
        let waiting = self.waiting.take();
        // Disarm the timer before a second press can be held longer than the
        // click interval. Only a completed click on the same path row may open.
        self.press = pointer.map(|pointer| Press {
            pointer, at,
            earlier: waiting.filter(|first| pointer.count == 2 && at < first.deadline
                && close(first.down.position, pointer.position, timing)),
        });
    }

    pub(super) fn click(&mut self, key: Key, depth: usize, down: Pointer, up: [f32; 2],
        at: Instant, timing: ClickTiming) -> Decision {
        let Some(press) = self.press.take().filter(|press| press.pointer == down) else {
            return Decision::Ignore;
        };
        if !(1..=2).contains(&down.count) || !close(down.position, up, timing) {
            return Decision::Ignore;
        }
        if let Some(first) = press.earlier.filter(|first| first.key == key) {
            return if close(first.up, up, timing) { Decision::Open } else { Decision::Ignore };
        }
        self.sequence = self.sequence.wrapping_add(1);
        let deadline = press.at + Duration::from_millis(timing.interval_ms.saturating_add(1));
        self.waiting = Some(Waiting { key, depth, token: self.sequence, deadline, down, up });
        Decision::Wait { token: self.sequence, delay: deadline.saturating_duration_since(at) }
    }

    pub(super) fn finish(&mut self, token: u64) -> Option<(Key, usize)> {
        if self.waiting.as_ref()?.token != token { return None; }
        self.waiting.take().map(|waiting| (waiting.key, waiting.depth))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn click(x: f32, count: usize) -> Pointer { Pointer { position: [x, 9.], count } }

    fn scheduled(decision: Decision) -> (u64, Duration) {
        let Decision::Wait { token, delay } = decision else { panic!("expected a deferred scope action") };
        (token, delay)
    }

    #[test]
    fn location_single_preserves_the_clicked_level_and_uses_the_native_interval() {
        let mut state = State::default();
        let at = Instant::now();
        let timing = ClickTiming { interval_ms: 740, ..Default::default() };
        for depth in [0, 3] {
            let down = click(20., 1);
            state.press(Some(down), at, timing);
            let (token, delay) = scheduled(state.click("same file", depth, down, down.position,
                at + Duration::from_millis(75), timing));
            assert_eq!(delay, Duration::from_millis(666));
            assert_eq!(state.finish(token), Some(("same file", depth)));
            assert_eq!(state.finish(token), None);
        }
    }

    #[test]
    fn second_press_disarms_scope_before_double_release_even_when_held() {
        let mut state = State::default();
        let at = Instant::now();
        let timing = ClickTiming::default();
        let first = click(20., 1);
        let second = click(22., 2);
        state.press(Some(first), at, timing);
        let (token, _) = scheduled(state.click("row", 0, first, first.position, at, timing));
        state.press(Some(second), at + Duration::from_millis(450), timing);
        assert_eq!(state.finish(token), None);
        assert!(matches!(state.click("row", 3, second, second.position,
            at + Duration::from_secs(1), timing), Decision::Open));
        let triple = click(22., 3);
        state.press(Some(triple), at + Duration::from_secs(1), timing);
        assert!(matches!(state.click("row", 0, triple, triple.position,
            at + Duration::from_secs(1), timing), Decision::Ignore));
    }

    #[test]
    fn a_different_result_or_outside_the_native_rectangle_never_pairs() {
        let at = Instant::now();
        let timing = ClickTiming::default();
        for (row, second) in [("other row", click(21., 2)), ("row", click(25., 2)), ("row", click(21., 1))] {
            let mut state = State::default();
            let first = click(20., 1);
            state.press(Some(first), at, timing);
            let (old_token, _) = scheduled(state.click("row", 0, first, first.position, at, timing));
            let at = at + Duration::from_millis(100);
            state.press(Some(second), at, timing);
            let (new_token, _) = scheduled(state.click(row, 1, second, second.position, at, timing));
            assert_eq!(state.finish(old_token), None);
            assert_eq!(state.finish(new_token), Some((row, 1)));
        }
    }

    #[test]
    fn a_drag_non_path_press_or_context_change_cannot_apply_an_old_scope() {
        let mut state = State::default();
        let at = Instant::now();
        let timing = ClickTiming::default();
        let first = click(20., 1);
        state.press(Some(first), at, timing);
        assert!(matches!(state.click("row", 0, first, [40., 9.], at, timing), Decision::Ignore));
        state.press(Some(first), at, timing);
        let (token, _) = scheduled(state.click("row", 0, first, first.position, at, timing));
        state.press(None, at, timing);
        assert_eq!(state.finish(token), None);
        state.press(Some(first), at, timing);
        let (token, _) = scheduled(state.click("row", 0, first, first.position, at, timing));
        state.cancel();
        assert_eq!(state.finish(token), None);
    }
}
