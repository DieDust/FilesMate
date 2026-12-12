//! The existing Quick window's presentation lifetime, independent of query contents.
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Phase { #[default] Hidden, Showing, Shown, Hiding }

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Visual {
    pub opacity: f32,
    pub offset: f32,
}

const OPEN: Visual = Visual { opacity: 1., offset: 0. };
const ENTER: Visual = Visual { opacity: 0.84, offset: 4. };
const EXIT: Visual = Visual { opacity: 0., offset: 4. };

#[derive(Debug, Default)]
pub(crate) struct State {
    phase: Phase,
    epoch: u64,
    blur_epoch: u64,
    seen_active: bool,
    started: Option<Instant>,
    duration: Duration,
    from: Visual,
    restore: bool,
}
impl State {
    pub(crate) fn hidden(&self) -> bool { self.phase == Phase::Hidden }
    pub(crate) fn hiding(&self) -> bool { self.phase == Phase::Hiding }
    pub(crate) fn interactive(&self) -> bool { matches!(self.phase, Phase::Showing | Phase::Shown) }
    pub(crate) fn visual(&mut self, now: Instant) -> (Visual, bool) {
        match self.phase {
            Phase::Hidden => (EXIT, false),
            Phase::Shown => (OPEN, false),
            phase => {
                let elapsed = self.started.map_or(Duration::ZERO, |start| now.saturating_duration_since(start));
                let p = if self.duration.is_zero() { 1. } else { (elapsed.as_secs_f32() / self.duration.as_secs_f32()).clamp(0., 1.) };
                // Settle the position gently while the search field becomes legible quickly.
                let position = if phase == Phase::Showing { 1. - (1. - p).powi(4) } else { p * p };
                let fade = if phase == Phase::Showing { 1. - (1. - (p * 1.4).min(1.)).powi(3) } else { p * p };
                let target = if phase == Phase::Showing { OPEN } else { EXIT };
                if phase == Phase::Showing && p >= 1. { self.phase = Phase::Shown; }
                (Visual {
                    opacity: self.from.opacity + (target.opacity - self.from.opacity) * fade,
                    offset: self.from.offset + (target.offset - self.from.offset) * position,
                }, p < 1.)
            }
        }
    }
    pub(crate) fn show(&mut self, now: Instant, duration: Duration) -> Option<u64> {
        let epoch = self.epoch.checked_add(1)?;
        let from = if self.hidden() { ENTER } else { self.visual(now).0 };
        self.epoch = epoch;
        self.phase = if duration.is_zero() || from == OPEN { Phase::Shown } else { Phase::Showing };
        self.started = Some(now);
        self.duration = duration;
        self.from = from;
        self.restore = false;
        self.focused();
        Some(epoch)
    }
    pub(crate) fn dismiss(&mut self, now: Instant, duration: Duration, restore: bool) -> Option<u64> {
        if !self.interactive() { return None; }
        let epoch = self.epoch.checked_add(1)?;
        let from = self.visual(now).0;
        self.epoch = epoch;
        self.phase = Phase::Hiding;
        self.started = Some(now);
        self.duration = duration;
        self.from = from;
        self.restore = restore;
        self.focused(); // Invalidate every previously scheduled blur delivery.
        Some(epoch)
    }
    /// Called only after the owning GPUI timer; a reversed transition cannot hide again.
    pub(crate) fn finish_hide(&mut self, epoch: u64) -> Option<bool> {
        if self.epoch != epoch || self.phase != Phase::Hiding { return None; }
        self.phase = Phase::Hidden;
        Some(self.restore)
    }
    pub(crate) fn focused(&mut self) {
        self.blur_epoch = self.blur_epoch.saturating_add(1);
    }
    pub(crate) fn activated(&mut self) { self.seen_active = true; self.focused(); }
    pub(crate) fn blur_ticket(&mut self) -> Option<u64> {
        if !self.seen_active || !self.interactive() { return None; }
        self.blur_epoch = self.blur_epoch.checked_add(1)?;
        Some(self.blur_epoch)
    }
    pub(crate) fn accepts_blur(&self, ticket: u64) -> bool {
        self.interactive() && self.blur_epoch != u64::MAX && self.blur_epoch == ticket
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quick_reversal_keeps_opacity_continuous_and_rejects_old_close() {
        let start=Instant::now();let mut state=State::default();
        state.show(start,Duration::from_millis(120)).unwrap();
        assert!(state.interactive());assert_eq!(state.visual(start).0,ENTER);
        let mid=start+Duration::from_millis(60);
        assert!(state.visual(mid).0.opacity>0.98);
        assert!((0. ..ENTER.offset).contains(&state.visual(mid).0.offset));
        assert!(state.visual(start+Duration::from_millis(30)).0.opacity>0.93);
        let closing=state.dismiss(mid,Duration::from_millis(80),true).unwrap();
        let reverse=mid+Duration::from_millis(40);let visible=state.visual(reverse).0;
        state.show(reverse,Duration::from_millis(120)).unwrap();
        assert_eq!(state.visual(reverse).0,visible);
        assert_eq!(state.finish_hide(closing),None);
        assert_eq!(state.visual(reverse+Duration::from_millis(120)),(OPEN,false));
    }
    #[test]
    fn source_restore_is_one_shot_and_outside_dismiss_never_requests_it() {
        for restore in [false,true] {
            let mut state=State::default();let now=Instant::now();
            state.show(now,Duration::ZERO).unwrap();assert_eq!(state.visual(now),(OPEN,false));
            let close=state.dismiss(now,Duration::ZERO,restore).unwrap();
            assert!(!state.interactive());assert_eq!(state.visual(now),(EXIT,false));
            assert_eq!(state.finish_hide(close),Some(restore));assert!(state.hidden());
            assert_eq!(state.finish_hide(close),None);
        }
    }
    #[test]
    fn regaining_focus_reopening_and_closing_invalidate_delayed_blur() {
        let now=Instant::now();let mut state=State::default();
        assert_eq!(state.blur_ticket(),None);
        state.show(now,Duration::ZERO).unwrap();state.activated();
        let old=state.blur_ticket().unwrap();assert!(state.accepts_blur(old));
        state.activated();assert!(!state.accepts_blur(old));
        let late=state.blur_ticket().unwrap();state.dismiss(now,Duration::ZERO,false).unwrap();
        assert!(!state.accepts_blur(late));state.show(now,Duration::ZERO).unwrap();
        assert!(!state.accepts_blur(late));
    }
}
