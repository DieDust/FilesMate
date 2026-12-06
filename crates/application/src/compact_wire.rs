//! Private ticket translation only. This object grants no read or routing authority.
//! Runtime must validate its exact live lease/cap/epoch before invoking it.
use crate::DirectoryCommand;
use fm_contracts::{DirectoryUpdate,Lane,Ticket};

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub(super) enum MapError { ForeignTicket, SeparateProtocol, InvalidBinding, PreviewConflict }

pub(super) struct Mapping { logical:Ticket, wire:Ticket, preview:Option<Ticket>, preview_highwater:Option<u64> }
impl Mapping {
 pub(super) fn new(logical:Ticket,wire:Ticket)->Result<Self,MapError>{
  if logical.lane!=Lane::Directory||wire.lane!=Lane::Directory||logical.session==wire.session {
   return Err(MapError::InvalidBinding)
  }
  Ok(Self{logical,wire,preview:None,preview_highwater:None})
 }
 /// Call before enqueue, on a trial mapping; commit preview association only
 /// when enqueue succeeds. No capture terminal credit is allocated for Details.
 pub(super) fn command(&mut self,c:&mut DirectoryCommand)->Result<(),MapError>{
  let t=match c {
   DirectoryCommand::Open{..}|DirectoryCommand::Close(_)|DirectoryCommand::Rebind{..}|DirectoryCommand::FileOperationChanged{..}
   |DirectoryCommand::FolderSizeOrder{..}|DirectoryCommand::FolderSizeCandidates{..}|DirectoryCommand::FolderSizeValidatePending{..}=>return Err(MapError::SeparateProtocol),
   DirectoryCommand::Details{ticket,preview,..}=>{
    if *ticket!=self.logical{return Err(MapError::ForeignTicket)}
    if preview.session!=self.logical.session||preview.lane!=Lane::Preview {
     return Err(MapError::ForeignTicket)
    }
    if self.preview_highwater.is_some_and(|old|preview.generation<=old){return Err(MapError::PreviewConflict)}
    self.preview_highwater=Some(preview.generation);self.preview=Some(*preview);ticket
   },
   DirectoryCommand::AlphabetJump{ticket,..}|DirectoryCommand::Diagnostics{ticket,..}|DirectoryCommand::Refresh{ticket,..}
   |DirectoryCommand::Compare{ticket,..}
   |DirectoryCommand::Options{ticket,..}|DirectoryCommand::ExpandObserved{ticket,..}
   |DirectoryCommand::Expand{ticket,..}|DirectoryCommand::Page{ticket,..}
   |DirectoryCommand::Anchor{ticket,..}|DirectoryCommand::Select{ticket,..}|DirectoryCommand::FocusFile{ticket,..}
   |DirectoryCommand::SelectVisibleRow{ticket,..}|DirectoryCommand::ToggleVisibleRow{ticket,..}
   |DirectoryCommand::CaptureMemory{ticket,..}|DirectoryCommand::RestoreSelectionMemory{ticket,..}
   |DirectoryCommand::RestoreMemory{ticket,..}|DirectoryCommand::Capture{ticket,..}
   |DirectoryCommand::CaptureOpenDirectory{ticket,..}|DirectoryCommand::CaptureSelection{ticket,..}=>ticket,
  };
  if *t!=self.logical{return Err(MapError::ForeignTicket)}
  *t=self.wire;Ok(())
 }
 /// Every public update variant is explicit. Adding one requires a compiler
 /// review here. Provenance is the route-private receiver, not DTO equality.
 pub(super) fn update(&self,e:&mut DirectoryUpdate)->Result<(),MapError>{
  let t=match e {
   DirectoryUpdate::Details{ticket,..}=>return if self.preview==Some(*ticket){Ok(())}else{Err(MapError::ForeignTicket)},
   DirectoryUpdate::ScanProgress(p)=>&mut p.ticket,
   DirectoryUpdate::View(v)=>&mut v.ticket,
   DirectoryUpdate::Diagnostics{ticket,..}|DirectoryUpdate::OrderingPending{ticket,..}
   |DirectoryUpdate::Metadata{ticket,..}|DirectoryUpdate::PageDeferred{ticket,..}
   |DirectoryUpdate::IndexBackend{ticket,..}|DirectoryUpdate::Page{ticket,..}
   |DirectoryUpdate::ProvisionalRows{ticket,..}|DirectoryUpdate::MemoryCaptured{ticket,..}
   |DirectoryUpdate::MemoryRestored{ticket,..}|DirectoryUpdate::Captured{ticket,..}
   |DirectoryUpdate::Rejected{ticket,..}|DirectoryUpdate::Error{ticket,..}=>ticket,
  };
  if *t!=self.wire{return Err(MapError::ForeignTicket)}
  *t=self.logical;Ok(())
 }
 pub(super) fn trial(&self)->Self{Self{logical:self.logical,wire:self.wire,preview:self.preview,preview_highwater:self.preview_highwater}}
 pub(super) fn invalidate_preview(&mut self){self.preview=None;}
}

#[cfg(test)] mod tests {
 use super::*;use fm_contracts::*;
 fn ticket(session:u64)->Ticket{Ticket{session,lane:Lane::Directory,generation:7}}
 #[test]fn wire_mapping_rejects_foreign_without_mutating_payload(){
  let mut m=Mapping::new(ticket(1),ticket(2)).unwrap();
  let mut c=DirectoryCommand::Page{ticket:ticket(9),revision:44,start:128};
  assert_eq!(m.command(&mut c),Err(MapError::ForeignTicket));
  let DirectoryCommand::Page{ticket:t,revision,start}=c else{panic!()};assert_eq!(t,ticket(9));assert_eq!((revision,start),(44,128));
  let mut e=DirectoryUpdate::Page{ticket:ticket(9),revision:44,query_generation:12,start:128,rows:vec![]};
  assert_eq!(m.update(&mut e),Err(MapError::ForeignTicket));
  let DirectoryUpdate::Page{ticket:t,revision,query_generation,start,..}=e else{panic!()};assert_eq!(t,ticket(9));assert_eq!((revision,query_generation,start),(44,12,128));
 }
 #[test]fn wire_mapping_preserves_capture_result_and_selection_revision(){
  let mut m=Mapping::new(ticket(1),ticket(2)).unwrap();let(tx,rx)=std::sync::mpsc::sync_channel(1);
  let mut c=DirectoryCommand::CaptureSelection{ticket:ticket(1),revision:8,expected_selection_revision:91,request:42,one:Some(RowId(19)),reply:tx};
  m.command(&mut c).unwrap();let DirectoryCommand::CaptureSelection{ticket:t,revision,expected_selection_revision,request,one,reply}=c else{panic!()};
  assert_eq!(t,ticket(2));assert_eq!((revision,expected_selection_revision,request,one),(8,91,42,Some(RowId(19))));
  reply.try_send(DirectoryUpdate::Captured{ticket:t,request,result:Err("first native error".into())}).unwrap();
  let mut e=rx.try_recv().unwrap();m.update(&mut e).unwrap();let DirectoryUpdate::Captured{ticket:t,request,result}=e else{panic!()};assert_eq!(t,ticket(1));assert_eq!(request,42);assert_eq!(result.unwrap_err(),"first native error");
 }
 #[test]fn wire_preview_is_separate_bounded_replaceable_nonterminal_association(){
  let mut m=Mapping::new(ticket(1),ticket(2)).unwrap();let p=Ticket{session:1,lane:Lane::Preview,generation:9};
  let mut c=DirectoryCommand::Details{ticket:ticket(1),preview:p,row:RowId(3)};
  let mut trial=m.trial();trial.command(&mut c).unwrap();
  let mut e=DirectoryUpdate::Details{ticket:p,text:"old".into()};assert_eq!(m.update(&mut e),Err(MapError::ForeignTicket));
  m=trial;assert!(m.update(&mut e).is_ok());
  let mut duplicate=DirectoryCommand::Details{ticket:ticket(1),preview:p,row:RowId(4)};assert_eq!(m.command(&mut duplicate),Err(MapError::PreviewConflict));
  let newer=Ticket{generation:10,..p};let mut next=DirectoryCommand::Details{ticket:ticket(1),preview:newer,row:RowId(4)};m.command(&mut next).unwrap();assert_eq!(m.update(&mut e),Err(MapError::ForeignTicket));
  m.invalidate_preview();let mut e=DirectoryUpdate::Details{ticket:newer,text:"late".into()};assert_eq!(m.update(&mut e),Err(MapError::ForeignTicket));
  let mut replay=DirectoryCommand::Details{ticket:ticket(1),preview:newer,row:RowId(4)};assert_eq!(m.command(&mut replay),Err(MapError::PreviewConflict));
 }
 #[test]fn wire_mapping_refuses_lifecycle_commands_and_invalid_binding(){
  assert!(matches!(Mapping::new(ticket(1),ticket(1)),Err(MapError::InvalidBinding)));
  let mut m=Mapping::new(ticket(1),ticket(2)).unwrap();assert_eq!(m.command(&mut DirectoryCommand::Close(1)),Err(MapError::SeparateProtocol));
  let(tx,_rx)=std::sync::mpsc::sync_channel(1);let mut c=DirectoryCommand::Open{ticket:ticket(1),path:"C:/owned".into(),expected:None,cancel:Cancel::default(),reply:tx};assert_eq!(m.command(&mut c),Err(MapError::SeparateProtocol));
 }
}
