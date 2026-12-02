//! Bounded, wall-clock frame selection. `plays == 0` is the file's infinite loop.
//! No decoder, UI timer, I/O or frame allocation lives in this state machine.
pub(super) const SEEK_FRACTION_STEP: f32 = 0.05;

#[derive(Clone,Debug,Default)]
pub(crate) struct Playback {
 pub playing:bool,pub looping:bool,pub position_ms:u64,pub duration_ms:u64,
 pub completed_plays:u64,pub total_plays:Option<u32>,ends:Vec<u64>,
}
impl Playback {
 pub fn new(delays:impl IntoIterator<Item=u64>)->Self{Self::with_plays(delays,0)}
 pub fn with_plays(delays:impl IntoIterator<Item=u64>,plays:u32)->Self{
  let mut duration_ms=0u64;let mut ends=Vec::new();
  for delay in delays.into_iter().take(240){duration_ms=duration_ms.saturating_add(delay.max(1));ends.push(duration_ms);}
  Self{playing:ends.len()>1,looping:plays!=1,position_ms:0,duration_ms,completed_plays:0,total_plays:(plays!=0).then_some(plays),ends}
 }
 pub fn advance(&mut self,milliseconds:u64){
  if !self.playing||self.duration_ms==0{return;}
  let next=u128::from(self.position_ms)+u128::from(milliseconds);let crossed=next/u128::from(self.duration_ms);
  let limit=if self.looping{self.total_plays.map(u64::from)}else{Some(self.completed_plays.saturating_add(1))};
  if limit.is_some_and(|n|u128::from(self.completed_plays)+crossed>=u128::from(n)){
   self.completed_plays=limit.unwrap();self.position_ms=self.duration_ms;self.playing=false;
  }else{self.completed_plays=self.completed_plays.saturating_add(crossed.min(u128::from(u64::MAX))as u64);self.position_ms=(next%u128::from(self.duration_ms))as u64;}
 }
 pub fn seek(&mut self,fraction:f32){if fraction.is_finite()&&self.duration_ms>0{self.position_ms=(self.duration_ms as f64*f64::from(fraction.clamp(0.,1.))).round()as u64;}}
 pub fn toggle_playing(&mut self){if !self.playing{if self.position_ms>=self.duration_ms{self.position_ms=0;self.completed_plays=0;}else if self.total_plays.is_some_and(|n|self.completed_plays>=u64::from(n)){self.completed_plays=0;}}self.playing=!self.playing&&self.ends.len()>1;}
 pub fn toggle_loop(&mut self){self.looping=!self.looping;if self.looping{self.total_plays=None;}}
 pub fn frame(&self)->usize{self.ends.partition_point(|end|*end<=self.position_ms).min(self.ends.len().saturating_sub(1))}
 pub fn frame_count(&self) -> usize { self.ends.len() }
 pub fn step_frame(&mut self, forward: bool) {
    if self.ends.is_empty() { return; }
    self.playing = false;
    let frame = self.frame();
    let next = if forward { (frame + 1).min(self.ends.len() - 1) } else { frame.saturating_sub(1) };
    self.position_ms = next.checked_sub(1).map_or(0, |previous| self.ends[previous]);
 }
 pub fn next_delay_ms(&self)->u64{self.ends.get(self.frame()).copied().unwrap_or(250).saturating_sub(self.position_ms).clamp(16,250)}
}
#[cfg(test)]mod tests{
 use super::*;
 #[test]fn distinct_frame_durations_and_finite_end_are_exact(){let mut p=Playback::with_plays([40,90,210],2);for(ms,index)in[(39,0),(1,1),(89,1),(1,2),(209,2),(1,0)]{p.advance(ms);assert_eq!(p.frame(),index);}assert_eq!(p.completed_plays,1);p.advance(340);assert!(!p.playing);assert_eq!(p.frame(),2);assert_eq!(p.completed_plays,2);}
 #[test]fn absent_gif_loop_is_once_and_infinite_is_explicit(){let mut once=Playback::with_plays([50,100],1);once.advance(150);assert!(!once.playing);let mut forever=Playback::with_plays([50,100],0);forever.advance(150*900+70);assert!(forever.playing);assert_eq!(forever.completed_plays,900);assert_eq!(forever.frame(),1);}
 #[test]fn pause_seek_resume_and_restart_keep_state(){let mut p=Playback::with_plays([100,200],1);p.advance(120);p.toggle_playing();p.advance(1000);assert_eq!(p.position_ms,120);p.seek(0.9);assert_eq!(p.frame(),1);p.toggle_playing();p.advance(31);assert!(!p.playing);p.toggle_playing();assert_eq!(p.completed_plays,0);assert_eq!(p.position_ms,0);}
 #[test]fn long_delays_are_not_truncated_and_timer_is_bounded(){let mut p=Playback::with_plays([20_000,80],1);assert_eq!(p.duration_ms,20_080);assert_eq!(p.next_delay_ms(),250);p.advance(19_999);assert_eq!(p.frame(),0);p.advance(1);assert_eq!(p.frame(),1);}
 #[test]fn toggle_loop_is_user_override_not_file_metadata_rewrite(){let mut p=Playback::with_plays([20,40],2);p.toggle_loop();p.advance(60);assert!(!p.playing);p.toggle_loop();p.toggle_playing();p.advance(60*99);assert!(p.playing);assert_eq!(p.total_plays,None);}
 #[test]fn huge_elapsed_and_invalid_seek_do_not_overflow(){let mut p=Playback::with_plays([1,1],2);p.advance(u64::MAX);assert!(!p.playing);assert_eq!(p.position_ms,2);let before=p.position_ms;p.seek(f32::NAN);assert_eq!(p.position_ms,before);}
 #[test]fn singleton_has_no_running_timer(){let p=Playback::with_plays([100],0);assert!(!p.playing);assert_eq!(p.frame(),0);}
 #[test]fn seek_after_finite_end_restarts_count_at_requested_position(){let mut p=Playback::with_plays([40,90,210],3);p.advance(1020);assert!(!p.playing);assert_eq!(p.completed_plays,3);p.seek(0.5);p.toggle_playing();assert_eq!(p.position_ms,170);assert_eq!(p.completed_plays,0);p.advance(50);assert!(p.playing);assert_eq!(p.position_ms,220);}
}
