//! Per-editor caret lifetime. Old timer ticks cannot revive a blurred editor.
use std::time::{Duration, Instant};
#[derive(Default)]
pub(super) struct Blink {
    pub(super) visible: bool,
    generation: u64,
    running: bool,
    deadline: Option<Instant>,
    period: Duration,
}
impl Blink {
    pub(super) fn start(&mut self, now: Instant, period: Duration) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.running = true;
        self.visible = true;
        self.period = period;
        self.deadline = Some(now + period);
        self.generation
    }
    pub(super) fn stop(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.running = false;
        self.visible = false;
        self.deadline = None;
    }
    pub(super) fn reset(&mut self, now: Instant) {
        if self.running { self.visible = true; self.deadline = Some(now + self.period); }
    }
    pub(super) fn delay(&self, generation: u64, now: Instant) -> Option<Duration> {
        if !self.running || generation != self.generation { return None; }
        Some(self.deadline?.saturating_duration_since(now))
    }
    pub(super) fn tick(&mut self, generation: u64, now: Instant) -> Option<bool> {
        if !self.running || generation != self.generation { return None; }
        if now < self.deadline? { return Some(false); }
        self.visible = !self.visible;
        self.deadline = Some(now + self.period);
        Some(true)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn focus_starts_visible_then_alternates() {
        let mut b=Blink::default();let now=Instant::now();let p=Duration::from_millis(500);
        let g=b.start(now,p);assert!(b.visible);
        assert_eq!(b.tick(g,now+p),Some(true));assert!(!b.visible);
        assert_eq!(b.tick(g,now+p*2),Some(true));assert!(b.visible);
    }
    #[test] fn blur_rejects_already_queued_tick() {
        let mut b=Blink::default();let now=Instant::now();let g=b.start(now,Duration::from_millis(500));
        b.stop();b.reset(now);assert_eq!(b.tick(g,now),None);assert!(!b.visible);assert!(b.delay(g,now).is_none());
    }
    #[test] fn refocus_never_accepts_previous_lifetime() {
        let mut b=Blink::default();let now=Instant::now();let p=Duration::from_millis(500);
        let old=b.start(now,p);b.stop();let new=b.start(now,p);
        assert_eq!(b.tick(old,now+p),None);assert!(b.visible);assert_eq!(b.tick(new,now+p),Some(true));
    }
    #[test] fn editing_restores_visible_caret() {
        let mut b=Blink::default();let now=Instant::now();let p=Duration::from_millis(500);
        let g=b.start(now,p);b.tick(g,now+p);b.reset(now+p);assert!(b.visible);
    }
    #[test] fn edit_just_before_tick_gets_a_full_visible_interval() {
        let mut b=Blink::default();let now=Instant::now();let p=Duration::from_millis(500);let g=b.start(now,p);
        b.reset(now+Duration::from_millis(499));
        assert_eq!(b.tick(g,now+p),Some(false));assert!(b.visible);
        assert_eq!(b.delay(g,now+p),Some(Duration::from_millis(499)));
        assert_eq!(b.tick(g,now+Duration::from_millis(999)),Some(true));assert!(!b.visible);
    }
}
