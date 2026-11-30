//! Only an accepted same-root visibility query starts a finite reveal.
use fm_contracts::{FileId,Ticket,ViewSummary};
use std::time::{Duration,Instant};
const REVEAL:Duration=Duration::from_millis(100);
#[derive(Default)]
pub(crate) struct Transition {pending:Option<Request>,reveal:Option<(Ticket,u64,Instant)>,anchor:Option<Anchor>}
struct Request {ticket:Option<Ticket>,query:u64,root:Option<FileId>,show:bool}
impl Transition {
 pub(crate) fn request(&mut self,ticket:Option<Ticket>,query:u64,root:Option<FileId>,show:bool){
  self.pending=Some(Request{ticket,query,root,show});self.reveal=None;
 }
 pub(crate) fn accept(&mut self,view:&ViewSummary)->bool {
  let Some(request)=self.pending.as_ref() else{return false};
  if request.ticket!=Some(view.ticket)||request.query!=view.query_generation{return false;}
  let valid=request.root.is_some()&&request.root==view.root_file.as_ref().map(|file|file.id);
  let show=request.show;self.pending=None;
  self.reveal=if valid&&show{Some((view.ticket,view.query_generation,Instant::now()+REVEAL))}else{None};
  valid
 }
 pub(crate) fn deadline(&self,ticket:Ticket,query:u64)->Option<Instant>{
  self.reveal.filter(|(owner,generation,_)|*owner==ticket&&*generation==query).map(|(_,_,until)|until)
 }
 pub(crate) fn alpha(&self,ticket:Ticket,query:u64,now:Instant)->f32 {
  self.deadline(ticket,query).map_or(1.,|until|1.-until.saturating_duration_since(now).as_secs_f32().min(REVEAL.as_secs_f32())/REVEAL.as_secs_f32())
 }
}
#[cfg(test)]mod tests {
 use super::*;use fm_contracts::Lane;
 fn t(g:u64)->Ticket{Ticket{session:41,lane:Lane::Directory,generation:g}}
 #[test]fn no_restart_when_the_same_row_remounts(){
  let until=Instant::now()+REVEAL;let value=Transition{pending:None,reveal:Some((t(1),9,until)),anchor:None};
  assert_eq!(value.alpha(t(1),9,until+Duration::from_secs(1)),1.);
  assert_eq!(value.alpha(t(1),9,until+Duration::from_secs(2)),1.);
 }
 #[test]fn fade_is_bounded_and_bound_to_the_accepted_query(){
  let until=Instant::now()+REVEAL;let value=Transition{pending:None,reveal:Some((t(1),9,until)),anchor:None};
  assert!((value.alpha(t(1),9,until-Duration::from_millis(50))-0.5).abs()<0.001);
  assert_eq!(value.alpha(t(2),9,until),1.);assert_eq!(value.alpha(t(1),10,until),1.);
 }
 #[test]fn a_newer_visibility_intent_revokes_an_old_reveal(){
  let mut value=Transition{pending:None,reveal:Some((t(1),9,Instant::now()+REVEAL)),anchor:None};
  value.request(Some(t(1)),10,Some(FileId{volume:1,object:2}),false);
  assert_eq!(value.alpha(t(1),9,Instant::now()),1.);
 }
}


#[derive(Clone,Copy)]
struct Anchor {ticket:Ticket,root:FileId,query:u64,row:fm_contracts::RowId,index:usize}
impl Transition {
 // A grid must quantize its paint offset to a band. Do not promote that
 // quantized first cell into a new logical anchor on a visibility round trip.
 pub(crate) fn retain_anchor(&mut self,ticket:Option<Ticket>,root:Option<FileId>,from:u64,to:u64,
     row:Option<fm_contracts::RowId>,index:usize)->Option<(fm_contracts::RowId,usize)> {
  let (Some(ticket),Some(root))=(ticket,root) else{self.anchor=None;return None};
  let retained=self.anchor.filter(|a|a.ticket==ticket&&a.root==root&&a.query==from);
  let (row,index)=if let Some(a)=retained{(a.row,a.index)}else{(row?,index)};
  self.anchor=Some(Anchor{ticket,root,query:to,row,index});Some((row,index))
 }
 pub(crate) fn release_anchor(&mut self){self.anchor=None;}
}
#[cfg(test)]mod anchor_tests {
 use super::*;use fm_contracts::Lane;
 fn t()->Ticket{Ticket{session:74,lane:Lane::Directory,generation:1}}
 fn r()->FileId{FileId{volume:1,object:7400}}
 #[test]fn grid_round_trip_does_not_adopt_quantized_cell(){
  let mut p=Transition::default();
  assert_eq!(p.retain_anchor(Some(t()),Some(r()),0,1,Some(fm_contracts::RowId(62)),60),Some((fm_contracts::RowId(62),60)));
  // Nine earlier Hidden rows disappear: logical62 is at51, paint band50 is row61.
  assert_eq!(p.retain_anchor(Some(t()),Some(r()),1,2,Some(fm_contracts::RowId(61)),50),Some((fm_contracts::RowId(62),60)));
  assert_eq!(p.retain_anchor(Some(t()),Some(r()),2,3,Some(fm_contracts::RowId(62)),60),Some((fm_contracts::RowId(62),60)));
 }
 #[test]fn real_viewport_takeover_retires_the_old_anchor(){
  let mut p=Transition::default();p.retain_anchor(Some(t()),Some(r()),0,1,Some(fm_contracts::RowId(62)),60);
  p.release_anchor();assert_eq!(p.retain_anchor(Some(t()),Some(r()),1,2,Some(fm_contracts::RowId(92)),80),Some((fm_contracts::RowId(92),80)));
 }
 #[test]fn intervening_query_or_root_cannot_reuse_an_old_anchor(){
  let mut p=Transition::default();p.retain_anchor(Some(t()),Some(r()),0,1,Some(fm_contracts::RowId(62)),60);
  assert_eq!(p.retain_anchor(Some(t()),Some(r()),9,10,Some(fm_contracts::RowId(92)),80),Some((fm_contracts::RowId(92),80)));
  assert_eq!(p.retain_anchor(Some(t()),Some(FileId{volume:2,object:99}),10,11,Some(fm_contracts::RowId(12)),4),Some((fm_contracts::RowId(12),4)));
  let mut other=t();other.generation+=1;
  assert_eq!(p.retain_anchor(Some(other),Some(r()),11,12,Some(fm_contracts::RowId(15)),7),Some((fm_contracts::RowId(15),7)));
 }
 #[test]fn unknown_root_cannot_be_a_verified_anchor_binding(){
  let mut p=Transition::default();assert_eq!(p.retain_anchor(Some(t()),None,0,1,Some(fm_contracts::RowId(62)),60),None);
  assert!(p.anchor.is_none());
 }
}
