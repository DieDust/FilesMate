//! Volatile cooperative pause for the existing copy worker, never cancel/restart.
//! No checkpoint wait holds this state mutex. The coordinator retains exclusive
//! mutation ownership and its source/stage leases; UI controls never acquire it.
use fm_contracts::Cancel;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyPausePhase {
    Preparing,
    Copying,
    OutsideCopy,
    Finished,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CopyPauseSnapshot {
    pub phase: CopyPausePhase,
    pub requested: bool,
    pub acknowledged: bool,
    pub resume_pending: bool,
    pub revision: u64,
}
#[derive(Clone)]
pub struct CopyControl(Arc<Shared>);
struct Shared {
    state: Mutex<CopyPauseSnapshot>,
    wake: Condvar,
}
impl Default for CopyControl {
    fn default() -> Self {
        Self::new()
    }
}
impl CopyControl {
    pub fn new() -> Self {
        Self(Arc::new(Shared {
            state: Mutex::new(CopyPauseSnapshot {
                phase: CopyPausePhase::Preparing,
                requested: false,
                acknowledged: false,
                resume_pending: false,
                revision: 1,
            }),
            wake: Condvar::new(),
        }))
    }
    pub fn snapshot(&self) -> CopyPauseSnapshot {
        *self.0.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// Queues a request during preparation or copying. It does not claim a stop.
    pub fn request_pause(&self) -> Result<(), &'static str> {
        let mut s = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        if !matches!(s.phase, CopyPausePhase::Preparing | CopyPausePhase::Copying) {
            return Err("Copy pause is unavailable outside the staging phase");
        }
        if s.requested || s.acknowledged || s.resume_pending {
            return Err("A pause or resume request is already pending");
        }
        s.requested = true;
        s.revision = s.revision.saturating_add(1);
        Ok(())
    }
    /// Withdraw a pending pause, or wake the same paused worker and hash/offset.
    pub fn request_resume(&self) -> Result<(), &'static str> {
        let mut s = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        if !s.requested || s.resume_pending {
            return Err("Copy is not paused or awaiting pause");
        }
        s.requested = false;
        s.resume_pending = s.acknowledged;
        s.revision = s.revision.saturating_add(1);
        self.0.wake.notify_all();
        Ok(())
    }
    pub fn wake(&self) {
        self.0.wake.notify_all();
    }
    pub(crate) fn prepare_item(&self) {
        let mut s = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        if s.phase == CopyPausePhase::OutsideCopy {
            s.phase = CopyPausePhase::Preparing;
            s.revision = s.revision.saturating_add(1);
        }
    }
    /// Called only by the worker after a complete chunk or before a tree entry.
    /// Condvar releases the control lock; direct Cancel users need no notification.
    pub(crate) fn checkpoint(&self, cancel: &Cancel) {
        let mut s = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        if s.phase == CopyPausePhase::Finished {
            return;
        }
        if s.phase != CopyPausePhase::Copying {
            s.phase = CopyPausePhase::Copying;
            s.revision = s.revision.saturating_add(1);
        }
        loop {
            if cancel.is_cancelled() {
                s.phase = CopyPausePhase::OutsideCopy;
                s.requested = false;
                s.acknowledged = false;
                s.resume_pending = false;
                s.revision = s.revision.saturating_add(1);
                return;
            }
            if !s.requested {
                if s.acknowledged || s.resume_pending {
                    s.acknowledged = false;
                    s.resume_pending = false;
                    s.revision = s.revision.saturating_add(1);
                }
                return;
            }
            if !s.acknowledged {
                s.acknowledged = true;
                s.revision = s.revision.saturating_add(1);
            }
            s = self
                .0
                .wake
                .wait_timeout(s, Duration::from_millis(20))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }
    pub(crate) fn leave_copy_phase(&self) {
        let mut s = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        s.phase = CopyPausePhase::OutsideCopy;
        s.requested = false;
        s.acknowledged = false;
        s.resume_pending = false;
        s.revision = s.revision.saturating_add(1);
        self.0.wake.notify_all();
    }
    pub fn finish(&self) {
        let mut s = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        s.phase = CopyPausePhase::Finished;
        s.requested = false;
        s.acknowledged = false;
        s.resume_pending = false;
        s.revision = s.revision.saturating_add(1);
        self.0.wake.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{thread, time::Instant};
    fn paused(c: &CopyControl) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while !c.snapshot().acknowledged {
            assert!(Instant::now() < deadline, "pause acknowledgement timeout");
            thread::yield_now();
        }
    }
    #[test]
    fn copy_pause_control_keeps_same_worker_and_handles_repeated_resume() {
        let c = CopyControl::new();
        c.request_pause().unwrap();
        assert!(!c.snapshot().acknowledged);
        let worker = c.clone();
        let (ready, rx) = std::sync::mpsc::channel();
        let cancel = Cancel::default();
        let h = thread::spawn(move || {
            for i in 0..3 {
                worker.checkpoint(&cancel);
                ready.send((i, thread::current().id())).unwrap();
                if i < 2 {
                    worker.request_pause().unwrap();
                }
            }
            worker.finish();
        });
        let mut thread_id = None;
        for i in 0..3 {
            paused(&c);
            let before = c.snapshot();
            assert_eq!(before.phase, CopyPausePhase::Copying);
            c.request_resume().unwrap();
            let (actual, id) = rx.recv_timeout(Duration::from_secs(3)).unwrap();
            assert_eq!(actual, i);
            if let Some(old) = thread_id {
                assert_eq!(old, id);
            }
            thread_id = Some(id);
        }
        h.join().unwrap();
        assert_eq!(c.snapshot().phase, CopyPausePhase::Finished);
        assert!(c.request_pause().is_err());
    }
    #[test]
    fn copy_pause_control_cancel_wakes_a_paused_worker_without_resume() {
        for notify in [false, true] {
            let c = CopyControl::new();
            let cancel = Cancel::default();
            c.request_pause().unwrap();
            let worker = c.clone();
            let token = cancel.clone();
            let h = thread::spawn(move || {
                worker.checkpoint(&token);
                assert!(token.is_cancelled());
                worker.finish();
            });
            paused(&c);
            cancel.cancel();
            if notify {
                c.wake();
            }
            h.join().unwrap();
            assert_eq!(c.snapshot().phase, CopyPausePhase::Finished);
        }
    }
    #[test]
    fn copy_pause_control_pending_withdrawal_and_closed_phases_are_explicit() {
        let c = CopyControl::new();
        c.request_pause().unwrap();
        c.request_resume().unwrap();
        assert!(!c.snapshot().requested);
        assert!(!c.snapshot().acknowledged);
        c.leave_copy_phase();
        assert!(c.request_pause().is_err());
        assert!(c.request_resume().is_err());
        c.prepare_item();
        assert_eq!(c.snapshot().phase, CopyPausePhase::Preparing);
        c.request_pause().unwrap();
        let cancel = Cancel::default();
        cancel.cancel();
        c.checkpoint(&cancel);
        assert!(!c.snapshot().acknowledged);
        assert_eq!(c.snapshot().phase, CopyPausePhase::OutsideCopy);
    }
}
