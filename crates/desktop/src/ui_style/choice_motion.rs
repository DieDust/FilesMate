//! Selection motion has no timer, input routing, or dependency on GPUI.
use std::{collections::BTreeMap, time::{Duration, Instant}};
use super::motion::Spring;

pub type Rect = [f32; 4];
pub fn segment_duration(animation_ms: u16, reduce_motion: bool) -> Duration {
    if reduce_motion || animation_ms == 0 { return Duration::ZERO; }
    Duration::from_millis((u64::from(animation_ms) + 60).clamp(160, 220))
}
#[derive(Default)]
pub struct Motion {
    selected: Option<u64>,
    layout: BTreeMap<u64, Rect>,
    transition: Option<Transition>,
}
struct Transition { springs: [Spring; 4], from: Rect, to: Rect, start: Instant, duration: Duration }
impl Transition {
    fn new(from: Rect, speed: Rect, to: Rect, duration: Duration, start: Instant) -> Self {
        let springs = std::array::from_fn(|i| {
            let mut spring = Spring::new(from[i], start);
            spring.restart(from[i], speed[i], to[i], duration, start);
            spring
        });
        Self { springs, from, to, start, duration }
    }

    fn sample(&self, now: Instant) -> (Rect, Rect, bool) {
        let progress = if self.duration.is_zero() { 1. } else {
            (now.saturating_duration_since(self.start).as_secs_f32() / self.duration.as_secs_f32()).min(1.)
        };
        let samples = self.springs.each_ref().map(|spring| spring.sample(now));
        let mut rect = samples.map(|sample| sample.value);
        let speed = samples.map(|sample| sample.speed);
        let horizontal = self.to[0] - self.from[0];
        if horizontal.abs() >= 8. && (self.to[1] - self.from[1]).abs() < 1. && progress < 1. {
            // Stretch the leading edge briefly while the trailing edge catches up.
            let stretch = 4. * progress * (1. - progress) * (horizontal.abs() * 0.12).min(9.);
            let stretch = if horizontal > 0. {
                stretch.min((self.to[0] + self.to[2] - rect[0] - rect[2]).max(0.))
            } else {
                stretch.min((rect[0] - self.to[0]).max(0.))
            };
            if horizontal < 0. { rect[0] -= stretch; }
            rect[2] += stretch;
        }
        (rect, speed, samples.iter().any(|sample| sample.active))
    }
}
impl Motion {
    pub fn update(&mut self, selected: Option<u64>, layout: &BTreeMap<u64, Rect>,
                  duration: Duration, now: Instant) -> Option<(Rect, bool)> {
        let target = selected.and_then(|key| layout.get(&key).copied());
        let previous = self.transition.as_ref().map(|t| t.sample(now));
        let changed_layout = self.layout != *layout;
        if let Some(to) = target {
            if changed_layout || duration.is_zero() || previous.is_none() || self.selected.is_none() {
                self.transition = Some(Transition::new(to, [0.; 4], to, Duration::ZERO, now));
            } else if selected != self.selected {
                let (from, speed, _) = previous.unwrap();
                self.transition = Some(Transition::new(from, speed, to, duration, now));
            }
        } else {
            // A removed/virtualized item must not leave a background behind.
            self.transition = None;
        }
        self.selected = selected;
        if changed_layout { self.layout.clone_from(layout); }
        self.transition.as_ref().map(|t| {
            let (rect, _, moving) = t.sample(now);
            (rect, moving)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn segment_duration_honors_theme_and_reduced_motion() {
        assert_eq!(segment_duration(120,false),Duration::from_millis(180));
        assert_eq!(segment_duration(1,false),Duration::from_millis(160));
        assert_eq!(segment_duration(1000,false),Duration::from_millis(220));
        assert_eq!(segment_duration(0,false),Duration::ZERO);
        assert_eq!(segment_duration(120,true),Duration::ZERO);
    }
    #[test]
    fn segment_forward_reverse_and_quick_return_are_continuous() {
        let now=Instant::now();let d=segment_duration(120,false);let l=layout();let mut m=Motion::default();
        m.update(Some(1),&l,d,now);m.update(Some(2),&l,d,now);
        let reverse=now+Duration::from_millis(55);let shown=m.update(Some(2),&l,d,reverse).unwrap().0;
        assert!(shown[0]>0. && shown[0]<90.);
        assert_eq!(m.update(Some(1),&l,d,reverse),Some((shown,true)));
        let again=reverse+Duration::from_millis(25);let shown=m.update(Some(1),&l,d,again).unwrap().0;
        assert_eq!(m.update(Some(2),&l,d,again),Some((shown,true)));
        assert_eq!(m.update(Some(2),&l,d,again+d),Some((l[&2],false)));
    }
    #[test]
    fn horizontal_indicator_stretches_then_returns_to_its_target_width() {
        let now = Instant::now();
        let span = Duration::from_millis(180);
        let layout = layout();
        let mut motion = Motion::default();
        motion.update(Some(1), &layout, span, now);
        motion.update(Some(2), &layout, span, now);
        let (moving, active) = motion.update(Some(2), &layout, span, now + span / 3).unwrap();
        assert!(active && moving[2] > 80. && moving[0] + moving[2] <= 170.);
        assert_eq!(motion.update(Some(2), &layout, span, now + span), Some((layout[&2], false)));
    }
    fn layout() -> BTreeMap<u64, Rect> {
        [(1,[0.,0.,80.,32.]),(2,[90.,0.,80.,32.]),(3,[180.,0.,80.,32.])].into()
    }
    #[test]
    fn interrupted_selection_starts_at_the_displayed_position() {
        let now=Instant::now(); let duration=Duration::from_millis(150);
        let mut m=Motion::default(); let l=layout();
        assert_eq!(m.update(Some(1),&l,duration,now),Some((l[&1],false)));
        assert_eq!(m.update(Some(2),&l,duration,now),Some((l[&1],true)));
        let later=now+Duration::from_millis(45);
        let current=m.update(Some(2),&l,duration,later).unwrap().0;
        assert!(current[0]>0. && current[0]<90.);
        assert_eq!(m.update(Some(3),&l,duration,later),Some((current,true)));
        assert_eq!(m.update(Some(3),&l,duration,later+duration),Some((l[&3],false)));
    }
    #[test]
    fn reduced_motion_and_relayout_snap_without_extra_frames() {
        let now=Instant::now(); let d=Duration::from_millis(150); let mut l=layout();
        let mut m=Motion::default(); m.update(Some(1),&l,d,now); m.update(Some(2),&l,d,now);
        assert_eq!(m.update(Some(2),&l,Duration::ZERO,now),Some((l[&2],false)));
        m.update(Some(1),&l,d,now); l.get_mut(&1).unwrap()[1]=40.;
        assert_eq!(m.update(Some(1),&l,d,now),Some((l[&1],false)));
    }
    #[test]
    fn removed_selection_never_animates_from_stale_geometry() {
        let now=Instant::now(); let d=Duration::from_millis(150); let l=layout();
        let mut m=Motion::default(); m.update(Some(1),&l,d,now);
        assert_eq!(m.update(Some(99),&l,d,now),None);
        assert_eq!(m.update(Some(2),&l,d,now),Some((l[&2],false)));
        assert_eq!(m.update(None,&l,d,now),None);
    }
    #[test]
    fn vertical_rows_and_horizontal_segments_share_the_same_interruptible_motion() {
        let now=Instant::now();let d=Duration::from_millis(150);
        let l=BTreeMap::from([(1,[8.,8.,200.,30.]),(2,[8.,44.,200.,30.]),(3,[112.,80.,96.,30.])]);
        let mut m=Motion::default();m.update(Some(1),&l,d,now);m.update(Some(2),&l,d,now);
        let middle=now+d/2;let shown=m.update(Some(2),&l,d,middle).unwrap().0;
        assert!(shown[1]>8.&&shown[1]<44.);
        assert_eq!(m.update(Some(3),&l,d,middle),Some((shown,true)));
        assert_eq!(m.update(Some(3),&l,d,middle+d),Some((l[&3],false)));
    }
    #[test]
    fn unchanged_target_does_not_restart_or_request_idle_frames() {
        let now=Instant::now();let d=Duration::from_millis(150);let l=layout();let mut m=Motion::default();
        m.update(Some(1),&l,d,now);m.update(Some(2),&l,d,now);
        m.update(Some(2),&l,d,now+d/2);
        assert_eq!(m.update(Some(2),&l,d,now+d),Some((l[&2],false)));
        assert_eq!(m.update(Some(2),&l,d,now+d*4),Some((l[&2],false)));
        let same=BTreeMap::from([(1,l[&1]),(2,l[&1])]);
        m.update(Some(1),&same,d,now);assert_eq!(m.update(Some(2),&same,d,now),Some((same[&2],false)));
    }
}
