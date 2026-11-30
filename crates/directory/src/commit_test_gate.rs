//! Test-only deterministic rendezvous. This module is absent from production builds.
use std::{path::{Path,PathBuf},sync::{Mutex,OnceLock,mpsc},time::Duration};
#[derive(Clone,Copy,Debug,PartialEq,Eq)]pub(crate) enum Point{BeforeApply,BeforeCommit,AfterCommit,ProducerBeforeCommit}
#[derive(Debug)]pub(crate) struct Entered{pub point:Point,pub stage:PathBuf,pub in_transaction:bool}
struct Gate{path:PathBuf,point:Point,entered:mpsc::SyncSender<Entered>,release:mpsc::Receiver<()>}
static SLOT:OnceLock<Mutex<Option<Gate>>>=OnceLock::new();
pub(crate) struct Release(Option<mpsc::SyncSender<()>>);
impl Release{pub fn release(&mut self){if let Some(tx)=self.0.take(){let _=tx.send(());}}}
impl Drop for Release{fn drop(&mut self){self.release();}}
pub(crate) fn install(path:&Path,point:Point)->(mpsc::Receiver<Entered>,Release){
 let(tx,rx)=mpsc::sync_channel(1);let(release,gate)=mpsc::sync_channel(1);
 let mut slot=SLOT.get_or_init(Default::default).lock().unwrap();assert!(slot.is_none());
 *slot=Some(Gate{path:path.into(),point,entered:tx,release:gate});(rx,Release(Some(release)))
}
pub(crate) fn hit(path:&Path,stage:&Path,point:Point,in_transaction:bool){
 let gate={let mut slot=SLOT.get_or_init(Default::default).lock().unwrap();
  if slot.as_ref().is_some_and(|g|g.path==path&&g.point==point){slot.take()}else{None}};
 if let Some(g)=gate{let _=g.entered.send(Entered{point,stage:stage.into(),in_transaction});
  assert!(g.release.recv_timeout(Duration::from_secs(5)).is_ok(),"CURRENT146_TEST_BARRIER release deadline");}
}
