//! Monotonic, per-rail idle policy. A settled rail needs no frames or timers.
use std::time::{Duration, Instant};
pub const IDLE: Duration = Duration::from_millis(900);
pub const FADE: Duration = Duration::from_millis(160);
#[derive(Default)]
pub(crate) struct Visibility {
    previous: Option<(f32, f32)>,
    held: bool,
    activity: Option<Instant>,
}
#[derive(Debug)]
pub(crate) struct Sample {
    pub alpha: f32,
    pub wake_at: Option<Instant>,
    pub animating: bool,
}
impl Visibility {
    pub fn sample(&mut self, offset: f32, maximum: f32, held: bool, reduce_motion: bool, now: Instant) -> Sample {
        if !offset.is_finite() || !maximum.is_finite() || maximum <= 0. {
            *self=Self::default();
            return Sample { alpha: 0., wake_at: None, animating: false };
        }
        let value=(offset,maximum);
        if held || self.held != held || self.previous != Some(value) {
            self.activity = Some(now);
        }
        self.previous=Some(value);self.held=held;
        if held {return Sample {alpha:1.,wake_at:None,animating:false};}
        after_activity(self.activity, reduce_motion, now)
    }
}

pub(crate) fn after_activity(activity: Option<Instant>, reduce_motion: bool, now: Instant) -> Sample {
    let Some(activity) = activity else {
        return Sample { alpha: 0., wake_at: None, animating: false };
    };
    let deadline = activity + IDLE;
    if now < deadline { return Sample { alpha: 1., wake_at: Some(deadline), animating: false }; }
    let elapsed = now.saturating_duration_since(deadline);
    let alpha = if reduce_motion { 0. } else { (1. - elapsed.as_secs_f32() / FADE.as_secs_f32()).clamp(0., 1.) };
    Sample { alpha, wake_at: None, animating: alpha > 0. }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn menu_rail_is_quiet_until_pointer_scroll() {
        let now = Instant::now();
        let hidden = after_activity(None, false, now);
        assert_eq!(hidden.alpha, 0.);
        assert_eq!(hidden.wake_at, None);
        assert_eq!(after_activity(Some(now), false, now).alpha, 1.);
        assert_eq!(after_activity(Some(now), false, now + IDLE + FADE).alpha, 0.);
    }

    #[test]
    fn inactivity_fades_to_zero_and_stops_all_scheduling() {
        let t=Instant::now();let mut v=Visibility::default();
        let shown=v.sample(0.,100.,false,false,t);assert_eq!(shown.alpha,1.);assert_eq!(shown.wake_at,Some(t+IDLE));assert!(!shown.animating);
        let middle=v.sample(0.,100.,false,false,t+IDLE+FADE/2);assert!((middle.alpha-0.5).abs()<0.001);assert!(middle.animating);assert_eq!(middle.wake_at,None);
        for delta in [IDLE+FADE,Duration::from_secs(60)] {
            let hidden=v.sample(0.,100.,false,false,t+delta);assert_eq!(hidden.alpha,0.);assert!(!hidden.animating);assert_eq!(hidden.wake_at,None);
        }
    }
    #[test]
    fn unrelated_repaints_do_not_extend_deadline_but_scroll_and_resize_do() {
        let t=Instant::now();let mut v=Visibility::default();v.sample(0.,100.,false,false,t);
        assert_eq!(v.sample(0.,100.,false,false,t+IDLE/2).wake_at,Some(t+IDLE));
        let later=t+Duration::from_secs(2);
        assert_eq!(v.sample(20.,100.,false,false,later).wake_at,Some(later+IDLE));
        assert_eq!(v.sample(20.,200.,false,false,later+IDLE).wake_at,Some(later+IDLE*2));
    }
    #[test]
    fn hover_or_drag_keeps_visible_and_release_gets_a_full_grace_period() {
        let t=Instant::now();let mut v=Visibility::default();v.sample(0.,100.,false,false,t);
        let shown=v.sample(0.,100.,true,false,t+Duration::from_secs(5));assert_eq!(shown.alpha,1.);assert!(!shown.animating);assert_eq!(shown.wake_at,None);
        let held=v.sample(0.,100.,true,false,t+Duration::from_secs(20));assert_eq!(held.alpha,1.);
        let released=v.sample(0.,100.,false,false,t+Duration::from_secs(21));assert_eq!(released.wake_at,Some(t+Duration::from_secs(21)+IDLE));
    }
    #[test]
    fn scrolling_during_fade_restores_visibility_without_old_deadline() {
        let t=Instant::now();let mut v=Visibility::default();v.sample(0.,100.,false,false,t);
        let now=t+IDLE+FADE/2;assert!(v.sample(0.,100.,false,false,now).alpha<1.);
        let changed=v.sample(1.,100.,false,false,now);assert_eq!(changed.alpha,1.);assert!(!changed.animating);assert_eq!(changed.wake_at,Some(now+IDLE));
    }
    #[test]
    fn reduced_motion_hides_at_deadline_without_animation_frames() {
        let t=Instant::now();let mut v=Visibility::default();assert_eq!(v.sample(0.,100.,false,true,t).alpha,1.);
        let hidden=v.sample(0.,100.,false,true,t+IDLE);assert_eq!(hidden.alpha,0.);assert!(!hidden.animating);assert_eq!(hidden.wake_at,None);
    }
    #[test]
    fn a_late_old_wake_cannot_hide_activity_with_a_new_deadline() {
        let t=Instant::now();let mut v=Visibility::default();v.sample(0.,100.,false,false,t);
        v.sample(10.,100.,false,false,t+IDLE/2);
        let stale_wake=v.sample(10.,100.,false,false,t+IDLE);
        assert_eq!(stale_wake.alpha,1.);assert!(!stale_wake.animating);
        assert_eq!(stale_wake.wake_at,Some(t+IDLE/2+IDLE));
    }
    #[test]
    fn invalid_geometry_resets_and_independent_rails_do_not_share_activity() {
        let t=Instant::now();let mut a=Visibility::default();let mut b=Visibility::default();
        a.sample(0.,100.,false,false,t);b.sample(0.,100.,false,false,t);
        let later=t+Duration::from_secs(5);a.sample(1.,100.,false,false,later);
        assert_eq!(b.sample(0.,100.,false,false,later).alpha,0.);
        for (offset,max) in [(0.,0.),(0.,-1.),(f32::NAN,10.),(0.,f32::INFINITY)] {
            let hidden=a.sample(offset,max,true,false,later);assert_eq!(hidden.alpha,0.);assert_eq!(hidden.wake_at,None);assert!(!hidden.animating);
        }
        assert_eq!(a.sample(0.,100.,false,false,later).alpha,1.);
    }
}
