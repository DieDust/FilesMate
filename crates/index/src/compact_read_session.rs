//! Actor-owned compact source lifetime. A read-pause ACK is handle release, not
//! merely cancellation. Poll `poll_release` even while the scan queue is full.
//!
//! This module never opens a native volume. The original Ordinary authority is
//! retained, but every activation opens a new, narrow metadata scope. No private
//! scope, native reader, scan lease, or writer may escape the controlled owner or
//! the joined scan worker. Storage leases are NOT source authority and must be
//! closed too if their ancestor pins overlap a possible paused operation.
use crate::{Cancel, Entry, LocatedFile, ReadScope, Scan};
use fm_contracts::{ReadGuard, ReadInterlock};
use std::sync::{Arc, mpsc::{self, Receiver, SyncSender, TryRecvError}};
use std::thread::{self, JoinHandle};

/// Implementations are restricted to this crate's controlled runtime owners.
/// `Retained` is inert values/receipts only, NOT an unguarded OwnedStore, File,
/// ReadScope, ReadLease, NativeReader, writer, or another source-capable object.
/// In particular, a cache sibling can still pin a common source ancestor.
pub(super) trait SourceOwner {
    type Retained;
    /// Stop publication and revoke generation/journal capabilities before join.
    fn revoke_source(&mut self);
    /// Consume ALL handle-bearing state, including overlapping storage pins.
    fn release_source(self) -> Self::Retained;
}

/// A connection-local admission identity, not a durable publication receipt.
#[derive(Clone)]
pub(super) struct SessionCapability {
    identity: Arc<()>,
    cancel: Cancel,
}
#[cfg(feature="experimental-compact-hot-display")]
#[derive(Clone)]
pub(crate) struct SessionIdentity{identity:Arc<()>}
#[cfg(feature="experimental-compact-hot-display")]
impl SessionIdentity{#[cfg(test)] pub(crate) fn new_for_test()->Self{Self{identity:Arc::new(())}} pub(crate) fn same_instance(&self,other:&Self)->bool{Arc::ptr_eq(&self.identity,&other.identity)}}
impl SessionCapability {
 #[cfg(feature="experimental-compact-hot-display")]
 pub(crate) fn identity_stamp(&self)->SessionIdentity{SessionIdentity{identity:self.identity.clone()}}
    pub(super) fn is_cancelled(&self) -> bool { self.cancel.is_cancelled() }
}

struct ScanWorker {
    cancel: Cancel,
    receiver: Option<Receiver<Scan>>,
    worker: Option<JoinHandle<()>>,
}
impl ScanWorker {
    fn cancel_and_disconnect(&mut self) {
        self.cancel.cancel();
        // A producer may be inside SyncSender::send with a full queue. The
        // actor owns the ONLY receiver, and dropping it wakes that producer.
        self.receiver.take();
    }
    fn finished(&self) -> bool { self.worker.as_ref().is_none_or(JoinHandle::is_finished) }
    fn join(&mut self) -> bool {
        self.worker.take().is_some_and(|worker| worker.join().is_err())
    }
}
impl Drop for ScanWorker {
    fn drop(&mut self) {
        self.cancel_and_disconnect();
        // Shutdown may wait, but never detach a source reader and claim ACK.
        self.join();
    }
}

struct Active<P: SourceOwner> {
    owner: Option<P>,
    scope: Option<ReadScope>,
    scan: Option<ScanWorker>,
    capability: SessionCapability,
    releasing: bool,
    // Last even during unwinding: all source handles must precede ReadGuard.
    guard: Option<ReadGuard>,
}
impl<P: SourceOwner> Drop for Active<P> {
    fn drop(&mut self) {
        self.capability.cancel.cancel();
        if let Some(scan) = self.scan.as_mut() { scan.cancel_and_disconnect(); }
        self.scan.take(); // joins before dropping any admission guard
        self.owner.take();
        self.scope.take();
        self.guard.take();
    }
}

pub(super) struct SourceSession<P: SourceOwner> {
    authority: ReadScope,
    root: LocatedFile,
    policy: Vec<u8>,
    interlock: Arc<ReadInterlock>,
    parent_cancel: Cancel,
    active: Option<Active<P>>,
    release_warning: Option<String>,
}
impl<P: SourceOwner> SourceSession<P> {
    pub(super) fn open(
        authority: ReadScope, root: LocatedFile, policy: Vec<u8>,
        interlock: Arc<ReadInterlock>, parent_cancel: Cancel,
        factory: impl FnOnce(ReadScope, Entry, Cancel) -> Result<P, String>,
    ) -> Result<Self, String> {
        // Never reconstruct Ordinary authority from a narrowed/storage binding.
        if !authority.volume_allowed() || authority.inspect_only() {
            return Err("Compact read session requires original Ordinary authority".into());
        }
        if policy.is_empty() || policy.len() > 65536 {
            return Err("Compact source policy must be a bounded complete snapshot".into());
        }
        let mut session = Self { authority, root, policy, interlock, parent_cancel,
            active: None, release_warning: None };
        session.activate(factory)?;
        Ok(session)
    }

    fn activate(&mut self, factory: impl FnOnce(ReadScope, Entry, Cancel) -> Result<P, String>)
        -> Result<SessionCapability, String>
    {
        if self.active.is_some() { return Err("Previous source has not released".into()); }
        if self.parent_cancel.is_cancelled() { return Err("Compact session cancelled".into()); }
        if !self.authority.volume_allowed() { return Err("Original authority unavailable".into()); }
        // IMPORTANT: admission precedes every root pin, inspect, or factory call.
        // Recursive=true makes a child mutation cancel the root-owned session.
        let guard = self.interlock.enter(&self.root.path, true, &self.parent_cancel)?;
        let scope = ReadScope::compact_source(self.root.path.clone())?;
        let entry = scope.inspect(&self.root.path).map_err(|e| e.to_string())?;
        if entry.file != self.root || !entry.is_dir || entry.is_link
            || entry.details.attributes.unwrap_or(0) & 0x400 != 0 {
            return Err("RebuildRequired: fresh source identity/path/type differs".into());
        }
        if guard.cancel.is_cancelled() { return Err("Source admission was cancelled".into()); }
        let capability = SessionCapability { identity: Arc::new(()), cancel: guard.cancel.clone() };
        let mut owner = factory(scope.clone(), entry, guard.cancel.clone())?;
        if guard.cancel.is_cancelled() {
            owner.revoke_source();
            // The factory may have returned just as a pause arrived. Destroy all
            // resources before the local guard drops; never publish this owner.
            drop(owner.release_source());
            return Err("Source admission was cancelled".into());
        }
        self.active = Some(Active { owner: Some(owner), scope: Some(scope), scan: None,
            capability: capability.clone(), releasing: false, guard: Some(guard) });
        self.release_warning = None;
        Ok(capability)
    }

    pub(super) fn capability(&self) -> Option<SessionCapability> {
        self.active.as_ref().filter(|a| !a.releasing && !a.capability.is_cancelled())
            .map(|a| a.capability.clone())
    }
    pub(super) fn is_released(&self) -> bool { self.active.is_none() }
    pub(super) fn release_requested(&self) -> bool {
        self.active.as_ref().is_some_and(|a| a.releasing || a.capability.is_cancelled())
    }
    pub(super) fn is_paused(&self) -> bool { self.interlock.paused(&self.root.path, true) }
    pub(super) fn release_warning(&self) -> Option<&str> { self.release_warning.as_deref() }

    fn admitted(&mut self, capability: &SessionCapability) -> Result<&mut Active<P>, String> {
        let active = self.active.as_mut().ok_or("Compact source is released")?;
        if active.releasing || active.capability.is_cancelled() || capability.is_cancelled()
            || !Arc::ptr_eq(&active.capability.identity, &capability.identity) {
            return Err("Compact source capability is cancelled, paused, or stale".into());
        }
        Ok(active)
    }
    /// Operations may borrow the owner; they must never return source handles,
    /// scopes or writers. The cancellation passed here is the interlock child.
    pub(super) fn with_source<T>(&mut self, capability: &SessionCapability,
        operation: impl FnOnce(&mut P, &Cancel) -> Result<T, String>) -> Result<T, String>
    {
        let active = self.admitted(capability)?;
        operation(active.owner.as_mut().expect("active owner"), &active.capability.cancel)
    }

    pub(super) fn spawn_scan(&mut self, capability: &SessionCapability,
        scan: impl FnOnce(ReadScope, Cancel, SyncSender<Scan>) + Send + 'static) -> Result<(), String>
    {
        let active = self.admitted(capability)?;
        if active.scan.is_some() { return Err("Previous scan worker has not joined".into()); }
        let scope = active.scope.as_ref().expect("active scope").clone();
        let cancel = active.capability.cancel.child();
        let worker_cancel = cancel.clone();
        let (sender, receiver) = mpsc::sync_channel(4);
        let worker = thread::Builder::new().name("fm-compact-source-scan".into())
            .spawn(move || scan(scope, worker_cancel, sender)).map_err(|e| e.to_string())?;
        active.scan = Some(ScanWorker { cancel, receiver: Some(receiver), worker: Some(worker) });
        Ok(())
    }

    pub(super) fn try_scan(&mut self) -> Result<Option<Scan>, String> {
        let Some(active) = self.active.as_mut() else { return Ok(None); };
        if active.releasing || active.capability.is_cancelled() { return Ok(None); }
        let Some(scan) = active.scan.as_mut() else { return Ok(None); };
        match scan.receiver.as_ref().expect("active receiver").try_recv() {
            Ok(event) => Ok(Some(event)),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => {
                if scan.finished() {
                    let panicked = scan.join();
                    active.scan.take();
                    if panicked { return Err("Compact scan worker panicked; rebuild required".into()); }
                }
                Ok(None)
            },
        }
    }
    /// After consuming a terminal event, poll until true before starting another
    /// scan. Discards only the caller's now-obsolete queue; never blocks the actor.
    pub(super) fn join_finished_scan(&mut self) -> Result<bool, String> {
        let Some(active) = self.active.as_mut() else { return Ok(true); };
        let Some(scan) = active.scan.as_mut() else { return Ok(true); };
        if !scan.finished() { return Ok(false); }
        let panicked = scan.join();
        active.scan.take();
        if panicked { return Err("Compact scan worker panicked; rebuild required".into()); }
        Ok(true)
    }

    pub(super) fn request_release(&mut self) {
        if let Some(active) = self.active.as_mut() { active.capability.cancel.cancel(); }
    }
    /// Never waits for an unfinished scan worker. The controlled owner's final
    /// checkpoint/close is synchronous and can still take time; the guard stays
    /// held throughout it. None means no release requested OR a worker still
    /// owns handles. The interlock keeps waiting (or times out without ACK).
    pub(super) fn poll_release(&mut self) -> Result<Option<P::Retained>, String> {
        let Some(active) = self.active.as_mut() else { return Ok(None); };
        if !active.releasing && !active.capability.is_cancelled() { return Ok(None); }
        if !active.releasing {
            active.releasing = true; // reject all subsequent source admissions
            active.owner.as_mut().expect("active owner").revoke_source();
            if let Some(scan) = active.scan.as_mut() { scan.cancel_and_disconnect(); }
        }
        if active.scan.as_ref().is_some_and(|scan| !scan.finished()) { return Ok(None); }
        if let Some(scan) = active.scan.as_mut() {
            if scan.join() { self.release_warning = Some("Compact scan panicked during release; rebuild required".into()); }
        }
        active.scan.take();
        let retained = active.owner.take().expect("active owner").release_source();
        active.scope.take();
        // This is the only successful ACK path, after worker join + every pin.
        active.guard.take();
        self.active.take();
        Ok(Some(retained))
    }

    /// Resume is fresh admission, never restoration of a saved writer. A changed
    /// root or policy requires a newly constructed, explicitly rebuilt session.
    pub(super) fn resume(&mut self, root: LocatedFile, policy: &[u8],
        factory: impl FnOnce(ReadScope, Entry, Cancel) -> Result<P, String>) -> Result<SessionCapability, String>
    {
        if root != self.root || policy != self.policy.as_slice() {
            return Err("RebuildRequired: captured source identity/path/policy changed".into());
        }
        self.activate(factory)
    }
}

#[cfg(test)]
#[path = "compact_read_session_tests.rs"]
mod tests;
