//! Logical sidebar width. Retarget from the sampled value so reversal never jumps.
use std::time::{Duration, Instant};
pub const COLLAPSED: f32 = 28.;
const DURATION: Duration = Duration::from_millis(160);
#[derive(Default)]
pub(crate) struct Motion {
    value: Option<f32>,
    from: f32,
    target: f32,
    started: Option<Instant>,
    retracted: Option<bool>,
    toggle_requested: bool,
}
impl Motion {
    pub fn request_toggle(&mut self) {
        self.toggle_requested = true;
    }
    pub fn value(&self, fallback: f32) -> f32 {
        self.value.unwrap_or(fallback)
    }
    pub fn advance(
        &mut self,
        expanded: f32,
        retracted: bool,
        immediate: bool,
        now: Instant,
    ) -> bool {
        if let Some(start) = self.started {
            let p = (now.saturating_duration_since(start).as_secs_f32() / DURATION.as_secs_f32())
                .clamp(0., 1.);
            self.value = Some(self.from + (self.target - self.from) * (1. - (1. - p).powi(3)));
            if p >= 1. {
                self.started = None;
            }
        }
        let target = if retracted { COLLAPSED } else { expanded };
        let changed = self.retracted.is_some_and(|old| old != retracted);
        let animate = std::mem::take(&mut self.toggle_requested);
        if self.value.is_none() || immediate || (changed && !animate) || (!changed && self.started.is_none()) {
            self.value = Some(target);
            self.target = target;
            self.started = None;
        } else if changed || (self.target - target).abs() > 0.5 {
            self.from = self.value.unwrap_or(target);
            self.target = target;
            self.started = Some(now);
        }
        self.retracted = Some(retracted);
        self.started.is_some()
    }
}
