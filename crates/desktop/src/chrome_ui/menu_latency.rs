//! Opt-in pointer-to-paint diagnostics. No timers or per-event queues.
use std::{sync::OnceLock, time::Instant};
pub(super) fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| fm_contracts::diagnostic_env("FILESMATE_MENU_TIMING").is_some_and(|v| v == "1"))
}
#[derive(Clone, Copy)]
pub(super) struct Sample { pub item: u64, pub count: u64, first: Instant, last: Instant }
impl Sample {
    pub fn first_elapsed_ms(&self, now: Instant) -> f64 { now.saturating_duration_since(self.first).as_secs_f64() * 1000. }
    pub fn last_elapsed_ms(&self, now: Instant) -> f64 { now.saturating_duration_since(self.last).as_secs_f64() * 1000. }
}
#[derive(Default)]
pub(super) struct Pending(Option<Sample>);
impl Pending {
    pub fn push(&mut self, item: u64, now: Instant) {
        match &mut self.0 {
            Some(sample) => { sample.item = item; sample.last = now; sample.count = sample.count.saturating_add(1); }
            None => self.0 = Some(Sample { item, count: 1, first: now, last: now }),
        }
    }
    pub fn take(&mut self) -> Option<Sample> { self.0.take() }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    #[test]
    fn rapid_hover_keeps_latest_target_without_unbounded_queue() {
        let start = Instant::now(); let mut pending = Pending::default();
        for i in 0..10000 { pending.push(i, start + Duration::from_micros(i)); }
        let sample = pending.take().unwrap();
        assert_eq!(sample.item, 9999); assert_eq!(sample.count, 10000);
        let paint = start + Duration::from_millis(10);
        assert_eq!(sample.first_elapsed_ms(paint), 10.);
        assert!((sample.last_elapsed_ms(paint) - 0.001).abs() < 0.000001);
        assert!(pending.take().is_none());
    }
    #[test]
    fn next_frame_starts_a_fresh_sample() {
        let start = Instant::now(); let mut pending = Pending::default();
        pending.push(1, start); pending.take();
        pending.push(2, start + Duration::from_millis(20));
        let sample = pending.take().unwrap();
        assert_eq!(sample.count, 1); assert_eq!(sample.item, 2);
        assert_eq!(sample.first_elapsed_ms(start + Duration::from_millis(21)), 1.);
    }
}
