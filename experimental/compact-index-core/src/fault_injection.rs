//! Test harness hooks only. Not compiled into the normal integration feature.
use std::{cell::RefCell,marker::PhantomData,rc::Rc};
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Point {AppendBeforeCommit,PublishBeforeCommit,PublishAfterCommit,JournalAfterMetadata,JournalAfterProvenance,JournalAfterCursor,JournalBeforeCommit,JournalAfterCommit,ReclaimBeforeCommit,ReclaimAfterJournalDelete,ReclaimAfterCommit}
thread_local! {static HOOK:RefCell<Option<Box<dyn Fn(Point)>>>=RefCell::new(None);}
pub struct Guard { _thread:PhantomData<Rc<()>> }
pub fn install(hook:impl Fn(Point)+'static)->std::result::Result<Guard,&'static str>{
 HOOK.with(|h|{
  let mut slot=h.try_borrow_mut().map_err(|_|"hook callback active")?;
  if slot.is_some(){return Err("nested fault hook");}
  *slot=Some(Box::new(hook));Ok(Guard{_thread:PhantomData})
 })
}
impl Drop for Guard {fn drop(&mut self){HOOK.with(|h|{*h.borrow_mut()=None;});}}
pub(super) fn fire(point:Point){HOOK.with(|h|{if let Some(hook)=h.borrow().as_ref(){hook(point)}})}
