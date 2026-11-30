//! Background hints never acquire the operation gate or hold its mutex during I/O.
use crate::*;
use fm_operations::coordinator::history_availability::{Availability, HistoryChecks, ProbeCache};
use std::sync::{Mutex, atomic::AtomicBool};
pub(super) struct State {
    pub epoch:u64,
    last_started:Option<std::time::Instant>,
    visible_owners:std::collections::BTreeSet<u64>,
    active:Arc<AtomicBool>,
    checking:Arc<AtomicBool>,
    cache:Arc<Mutex<ProbeCache>>,
}
impl Default for State {
    fn default()->Self {Self{epoch:0,last_started:None,visible_owners:Default::default(),active:Arc::new(AtomicBool::new(false)),checking:Arc::new(AtomicBool::new(true)),cache:Arc::new(Mutex::new(ProbeCache::default()))}}
}
struct Active(Arc<AtomicBool>);
impl Drop for Active {fn drop(&mut self){self.0.store(false,Ordering::Release);}}
impl Runtime {
    pub(super) fn invalidate_history_checks(&mut self) {
        let epoch=self.history_probe.epoch.wrapping_add(1);
        let owners=std::mem::take(&mut self.history_probe.visible_owners);
        self.history_probe=State::default();self.history_probe.epoch=epoch;self.history_probe.visible_owners=owners;
    }
    pub fn history_checks_current(&self,epoch:u64)->bool {self.operation.is_none()&&!self.shutting_down&&epoch==self.history_probe.epoch}
    /// Visibility changes preserve proofs; reopening requests a fresh probe without blanking cards.
    pub fn set_history_checks_visible(&mut self,owner:u64,visible:bool) {
        if visible {
            if self.history_probe.visible_owners.insert(owner) {self.history_probe.last_started=None;}
        } else {self.history_probe.visible_owners.remove(&owner);}
    }
    /// Cheap polling entry point: no filesystem access and no coordinator lock on the UI thread.
    pub fn poll_history_checks(&mut self)->bool {
        let now=std::time::Instant::now();
        let interval=std::time::Duration::from_millis(if self.history_probe.checking.load(Ordering::Acquire){100}
            else if self.history_probe.visible_owners.is_empty(){15000}else{2000});
        if self.operation.is_some()||self.shutting_down||self.history_probe.last_started.is_some_and(|last|now.duration_since(last)<interval) {return false;}
        let Some(coordinator)=self.coordinator.clone() else{return false;};
        if self.history_probe.active.compare_exchange(false,true,Ordering::AcqRel,Ordering::Acquire).is_err(){return false;}
        let Some(permit)=self.permit() else{self.history_probe.active.store(false,Ordering::Release);return false;};
        self.history_probe.last_started=Some(now);
        let active=self.history_probe.active.clone();let checking=self.history_probe.checking.clone();let cache=self.history_probe.cache.clone();
        let epoch=self.history_probe.epoch;let tx=self.tx.clone();
        if let Err(_)=thread::Builder::new().name("fm-history-check".into()).spawn(move||{
            let _permit=permit;let _active=Active(active);
            let probe=match coordinator.try_lock(){Ok(coordinator)=>coordinator.history_probe(),Err(_)=>return};
            let (checks,_stats)=cache.lock().unwrap_or_else(|e|e.into_inner()).check(probe);
            checking.store(checks.transactions.iter().any(|c|c.state==Availability::Unchecked),Ordering::Release);
            let _=tx.try_send(Event::HistoryChecked{epoch,checks});
        }) {self.history_probe.active.store(false,Ordering::Release);return false;}
        true
    }
}
