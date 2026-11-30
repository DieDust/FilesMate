//! One-shot, thread-safe receipt for an asynchronous, target-owned native move.
//! No COM object crosses into the application's file worker.
use std::{path::PathBuf, sync::{Arc, atomic::{AtomicBool, AtomicU8, Ordering}}};

#[derive(Clone, Debug, PartialEq, Eq)]
/// File identity captured by the native source adapter before accepting MOVE.
pub struct ExternalFileIdentity {
    /// Original absolute source path.
    pub path: PathBuf,
    /// Native volume serial number.
    pub volume: u64,
    /// Native file index on that volume.
    pub object: u64,
}

#[derive(Debug)]
struct State {
    requested: AtomicBool,
    claimed: AtomicBool,
    cancelled: AtomicBool,
    result: AtomicU8,
    acknowledgement: AtomicU8,
}

#[derive(Clone, Debug)]
/// Shared offer, cancellation and terminal state for one incoming native MOVE.
pub struct ExternalMove {
    sources: Arc<[ExternalFileIdentity]>,
    state: Arc<State>,
}

impl ExternalMove {
    /// Creates a fresh unrequested offer bound to native source identities.
    pub fn new(sources: Vec<ExternalFileIdentity>) -> Self {
        Self { sources: sources.into(), state: Arc::new(State {
            requested: AtomicBool::new(false), claimed: AtomicBool::new(false),
            cancelled: AtomicBool::new(false), result: AtomicU8::new(0), acknowledgement: AtomicU8::new(0),
        }) }
    }
    /// Returns the source identities bound at native DragEnter.
    pub fn sources(&self) -> &[ExternalFileIdentity] { &self.sources }
    /// Updates the native explicit MOVE modifier negotiation.
    pub fn set_requested(&self, requested: bool) { self.state.requested.store(requested, Ordering::Release); }
    /// Whether the current native effect is an explicit negotiated MOVE.
    pub fn is_requested(&self) -> bool { self.state.requested.load(Ordering::Acquire) }
    /// Claims the offer once, before submitting any file operation.
    pub fn claim(&self) -> Option<ExternalMoveCompletion> {
        if !self.is_requested() || self.sources.is_empty() || self.cancel_requested()
            || self.result().is_some() || self.state.claimed.compare_exchange(false,true,Ordering::AcqRel,Ordering::Acquire).is_err() {
            return None;
        }
        Some(ExternalMoveCompletion { transfer: self.clone() })
    }
    /// Whether an application receiver has claimed this offer.
    pub fn is_claimed(&self) -> bool { self.state.claimed.load(Ordering::Acquire) }
    /// Requests coordinator cancellation without inventing a terminal result.
    pub fn request_cancel(&self) { self.state.cancelled.store(true, Ordering::Release); }
    /// Whether cancellation has been requested.
    pub fn cancel_requested(&self) -> bool { self.state.cancelled.load(Ordering::Acquire) }
    /// Returns the coordinator result, separately from the COM acknowledgement.
    pub fn result(&self) -> Option<bool> {
        match self.state.result.load(Ordering::Acquire) { 1 => Some(true), 2 => Some(false), _ => None }
    }
    /// Whether the source accepted the terminal COM receipt, when known.
    pub fn acknowledgement(&self) -> Option<bool> {
        match self.state.acknowledgement.load(Ordering::Acquire) {1=>Some(true),2=>Some(false),_=>None}
    }
    pub(crate) fn acknowledge(&self, success:bool) {
        let _=self.state.acknowledgement.compare_exchange(0,if success{1}else{2},Ordering::AcqRel,Ordering::Acquire);
    }
    fn complete(&self, success: bool) {
        let value = if success && !self.cancel_requested() { 1 } else { 2 };
        let _ = self.state.result.compare_exchange(0,value,Ordering::AcqRel,Ordering::Acquire);
    }
}

#[derive(Debug)]
/// Sole application completion owner; dropping it rejects the native offer.
pub struct ExternalMoveCompletion { transfer: ExternalMove }
impl ExternalMoveCompletion {
    /// Whether the coordinator should cancel its admitted operation.
    pub fn cancel_requested(&self) -> bool { self.transfer.cancel_requested() }
    /// Publishes the proven coordinator result and returns a receipt observer.
    pub fn finish(self, success: bool) -> ExternalMove { self.transfer.complete(success);self.transfer.clone() }
}
impl Drop for ExternalMoveCompletion {
    fn drop(&mut self) { self.transfer.complete(false); }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn transfer() -> ExternalMove {
        ExternalMove::new(vec![ExternalFileIdentity { path: PathBuf::from("owned"),volume:1,object:2 }])
    }
    #[test] fn move_requires_explicit_request_and_one_claim() {
        let t=transfer(); assert_eq!(t.sources().len(),1);assert!(!t.is_claimed());assert!(t.claim().is_none()); t.set_requested(true);
        let guard=t.claim().unwrap(); assert!(t.is_claimed());assert!(t.clone().claim().is_none()); assert_eq!(t.result(),None);
        guard.finish(true); assert_eq!(t.result(),Some(true)); assert!(t.claim().is_none());
    }
    #[test] fn dropped_claim_rejects_without_success() {
        let t=transfer();t.set_requested(true);drop(t.claim().unwrap());assert_eq!(t.result(),Some(false));
    }
    #[test] fn cancellation_cannot_be_upgraded_by_late_success() {
        let t=transfer();t.set_requested(true);let guard=t.claim().unwrap();t.request_cancel();
        assert!(guard.cancel_requested());guard.finish(true);assert_eq!(t.result(),Some(false));assert!(t.claim().is_none());
    }
    #[test] fn empty_and_cancelled_transfers_are_never_admitted() {
        let t=ExternalMove::new(vec![]);t.set_requested(true);assert!(t.claim().is_none());
        let t=transfer();t.set_requested(true);t.request_cancel();assert!(t.claim().is_none());
    }
    #[test] fn coordinator_success_is_distinct_from_source_acknowledgement() {
        let t=transfer();t.set_requested(true);let observer=t.claim().unwrap().finish(true);
        assert_eq!(observer.result(),Some(true));assert_eq!(observer.acknowledgement(),None);
        t.acknowledge(false);t.acknowledge(true);assert_eq!(observer.acknowledgement(),Some(false));
    }
}
