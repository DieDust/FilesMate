//! Logical sidebar width. Retarget from the sampled value so reversal never jumps.
use std::time::{Duration, Instant};
use crate::ui_style::motion::Spring;
pub const COLLAPSED: f32 = 28.;
#[derive(Default)]
pub(crate) struct Motion {
    value: Option<f32>,
    spring: Option<Spring>,
    animating: bool,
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
        duration: Duration,
        now: Instant,
    ) -> bool {
        let target = if retracted { COLLAPSED } else { expanded };
        let changed = self.retracted.is_some_and(|old| old != retracted);
        let animate = std::mem::take(&mut self.toggle_requested);
        let allow_motion = (changed && animate) || (!changed && self.animating);
        let spring = self.spring.get_or_insert_with(|| Spring::new(target, now));
        let sample = spring.retarget(target, if allow_motion { duration } else { Duration::ZERO }, now);
        self.value = Some(sample.value.max(COLLAPSED));
        self.animating = sample.active;
        self.retracted = Some(retracted);
        self.animating
    }
}
