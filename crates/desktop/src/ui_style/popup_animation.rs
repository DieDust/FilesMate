//! An entry animation belongs to an explicit opening, not semantic/render updates.
//! Owners remove their surface on close; this type never retains an exit overlay.
#[derive(Clone, Copy, Debug, Default)]
pub struct PopupAnimation(u64);
impl PopupAnimation {
    /// Call only at an opening boundary, including replacing one popup with another.
    /// Background publications, focus, typing and submenu navigation keep this ID.
    pub fn begin(&mut self) {
        self.0 = self.0.wrapping_add(1);
    }
    pub fn id(&self, surface: &'static str) -> (&'static str, u64) {
        (surface, self.0)
    }
}

/// A bounded, one-shot secondary-surface entry. The movement settles ahead of the fade.
pub fn entry_sample(progress: f32, above_anchor: bool) -> (f32, f32) {
    let p = if progress.is_finite() { progress.clamp(0., 1.) } else { 1. };
    let opacity = 0.45 + 0.55 * (1. - (1. - p).powi(3));
    let offset = (1. - p).powi(4) * if above_anchor { 7. } else { -7. };
    (opacity, offset)
}
#[cfg(test)] mod tests {
    use super::*;
    #[test] fn secondary_entry_is_bounded_monotonic_and_settles() {
        for above in [false, true] {
            let mut last = 0.;
            for i in 0..=100 { let (alpha, offset)=entry_sample(i as f32 / 100.,above);
                assert!(alpha >= last && alpha <= 1. && offset.abs() <= 7.); last=alpha;
            }
            assert_eq!(entry_sample(1.,above),(1.,0.));
            assert_eq!(entry_sample(f32::NAN,above),(1.,0.));
        }
        assert!(entry_sample(0.,true).1 > 0.);
        assert!(entry_sample(0.,false).1 < 0.);
    }
    #[test] fn publications_keep_the_opening_identity() {
        let mut state=PopupAnimation::default(); state.begin();
        let first=state.id("popup"); assert_eq!(first,state.id("popup"));
        state.begin(); assert_ne!(first,state.id("popup"));
    }
}
