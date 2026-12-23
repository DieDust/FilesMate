//! The OLE gesture and the target's optional asynchronous acknowledgement have
//! different lifetimes. Only the gesture owns mouse input. Keep every receiver
//! until it completes, even if a later drop finishes first.
use super::{Handoff, Outcome};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    mpsc::TryRecvError,
};

pub(super) const DRAGGING: u32 = 0;
pub(super) const WAITING: u32 = 1;
pub(super) const RELEASED: u32 = 2;

// Each asynchronous data object needs its STA to service COM callbacks. If a
// target repeatedly omits EndOperation, offer ordinary synchronous data on
// subsequent drags instead of accumulating unbounded waiting workers.
static ASYNC_SOURCES: AtomicUsize = AtomicUsize::new(0);
const MAX_ASYNC_SOURCES: usize = 16;

pub(super) struct AsyncSlot(&'static AtomicUsize);
impl AsyncSlot {
    pub(super) fn acquire() -> Option<Self> {
        Self::reserve(&ASYNC_SOURCES)
    }

    fn reserve(count: &'static AtomicUsize) -> Option<Self> {
        count
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < MAX_ASYNC_SOURCES).then_some(n + 1)
            })
            .ok()
            .map(|_| Self(count))
    }
}
impl Drop for AsyncSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}

#[derive(Default)]
pub struct Handoffs {
    tasks: Vec<Handoff>,
}

impl Handoffs {
    pub fn push(&mut self, task: Handoff) {
        self.tasks.push(task);
    }

    pub fn is_empty(&self) -> bool {
        self.tasks.is_empty()
    }

    pub fn dragging(&self) -> bool {
        self.tasks
            .iter()
            .any(|task| task.phase.load(Ordering::Acquire) == DRAGGING)
    }

    pub fn waiting(&self) -> bool {
        self.tasks
            .iter()
            .any(|task| task.phase.load(Ordering::Acquire) == WAITING)
    }

    pub fn cancel_all(&self) {
        for task in &self.tasks {
            task.cancel();
        }
    }

    /// Never wait for another receiver to unblock, and never lose a disconnected worker.
    pub fn drain_ready(&mut self) -> Vec<Result<Outcome, String>> {
        let mut ready = Vec::new();
        self.tasks.retain(|task| {
            ready.push(match task.rx.try_recv() {
                Ok(outcome) => outcome,
                Err(TryRecvError::Empty) => return true,
                Err(TryRecvError::Disconnected) => Err("原生拖出工作线程异常退出；结果需核验".into()),
            });
            false
        });
        ready
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_contracts::Cancel;
    use std::sync::{Arc, atomic::AtomicU32, mpsc};

    fn start(group: &mut Handoffs) -> (Arc<AtomicU32>, mpsc::Sender<Result<Outcome, String>>, Cancel) {
        let (tx, rx) = mpsc::channel();
        let phase = Arc::new(AtomicU32::new(DRAGGING));
        let cancel = Cancel::default();
        group.push(Handoff {
            rx,
            phase: phase.clone(),
            cancel: cancel.clone(),
            thread: Arc::new(AtomicU32::new(0)),
        });
        (phase, tx, cancel)
    }

    #[test]
    fn another_drop_can_finish_while_explorer_still_owns_its_receipt() {
        let mut group = Handoffs::default();
        let (first, explorer, cancelled) = start(&mut group);
        assert!(group.dragging());
        first.store(WAITING, Ordering::Release);
        assert!(group.waiting() && !group.dragging());
        let (next, chat, _) = start(&mut group);
        assert!(group.dragging());
        next.store(RELEASED, Ordering::Release);
        chat.send(Err("chat".into())).unwrap();
        assert!(!group.dragging());
        assert_eq!(group.drain_ready().pop().unwrap().err().as_deref(), Some("chat"));
        assert!(group.waiting() && !cancelled.is_cancelled());
        assert!(group.drain_ready().is_empty());
        explorer.send(Err("explorer".into())).unwrap();
        assert_eq!(
            group.drain_ready().pop().unwrap().err().as_deref(),
            Some("explorer")
        );
        assert!(group.is_empty());
    }

    #[test]
    fn one_late_result_neither_finishes_nor_cancels_a_new_drag() {
        let mut group = Handoffs::default();
        let (first, a, _) = start(&mut group);
        first.store(WAITING, Ordering::Release);
        let (second, b, cancel_b) = start(&mut group);
        drop(a);
        let disconnected = group.drain_ready();
        assert_eq!(disconnected.len(), 1);
        assert!(disconnected[0].is_err() && group.dragging() && !cancel_b.is_cancelled());
        second.store(WAITING, Ordering::Release);
        let (_, c, cancel_c) = start(&mut group);
        group.cancel_all();
        assert!(cancel_c.is_cancelled() && cancel_b.is_cancelled());
        drop((b, c));
        assert_eq!(group.drain_ready().len(), 2);
        assert!(group.is_empty() && group.drain_ready().is_empty());
    }

    #[test]
    fn async_slot_budget_is_returned_and_does_not_hold_the_input_gate() {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let mut leases: Vec<_> = (0..MAX_ASYNC_SOURCES)
            .map(|_| AsyncSlot::reserve(&COUNT).unwrap())
            .collect();
        assert!(AsyncSlot::reserve(&COUNT).is_none());
        leases.pop();
        assert!(AsyncSlot::reserve(&COUNT).is_some());
        drop(leases);
        assert_eq!(COUNT.load(Ordering::Acquire), 0);
    }
}
