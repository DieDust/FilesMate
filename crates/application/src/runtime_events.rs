//! Wake the UI when the existing bounded Runtime queue changes.
//!
//! This is a notification side channel, not a second event queue. Consumers keep
//! using `Runtime::rx.try_recv()` and must drain it after each `Activity` wake.
//! Notifications coalesce; a wake may also mean that a cancelled worker exited.
use super::Event;
use std::{
    collections::HashMap,
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, SendError, SyncSender, TrySendError, sync_channel},
    },
    task::{Context, Poll, Waker},
};

#[derive(Default)]
struct State {
    revision: u64,
    closed: bool,
    next_waiter: u64,
    waiters: HashMap<u64, Waker>,
}

/// A cheap, thread-safe wake handle. It never sends or consumes an Event.
///
/// Native callbacks can hold this handle without retaining the Runtime or UI.
#[derive(Clone, Default)]
pub struct RuntimeWakeHandle(Arc<Mutex<State>>);

impl RuntimeWakeHandle {
    /// Request a drain/state check. Calls after Runtime shutdown are ignored.
    /// This is useful when another queue or an explicit cancellation changes.
    pub fn notify(&self) {
        let waiters = {
            let mut state = self.0.lock().unwrap();
            if state.closed {
                return;
            }
            state.revision = state.revision.wrapping_add(1);
            std::mem::take(&mut state.waiters)
        };
        // Never run executor callbacks while holding the registration lock.
        for waker in waiters.into_values() {
            waker.wake();
        }
    }

    pub(super) fn close(&self) {
        let waiters = {
            let mut state = self.0.lock().unwrap();
            state.closed = true;
            std::mem::take(&mut state.waiters)
        };
        for waker in waiters.into_values() {
            waker.wake();
        }
    }

    pub(super) fn listener(&self) -> RuntimeEventListener {
        // Start before the first notification, so already-queued events cannot
        // be missed even when the UI subscribes after submitting work.
        RuntimeEventListener {
            signal: self.clone(),
            observed: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RuntimeWake {
    /// Drain the event queue and recheck local cancellation state.
    Activity,
    /// The Runtime was dropped, or a send observed its receiver disconnected.
    Closed,
}

/// An owned notification cursor, safe to move into a UI executor task.
///
/// Typical loop: `while listener.wait().await == RuntimeWake::Activity { ... }`
/// then drain `runtime.rx` until Empty in the UI update. Create the listener once
/// per task. Recreating it repeatedly would replay the initial Activity hint.
pub struct RuntimeEventListener {
    signal: RuntimeWakeHandle,
    observed: u64,
}

impl RuntimeEventListener {
    /// Wait without a timer. Registration and version checking use the same
    /// lock as notify, including the drain-to-wait race. Multiple events merge
    /// into one Activity. Dropping this future removes its registered waker.
    pub fn wait(&mut self) -> RuntimeEventWait<'_> {
        RuntimeEventWait {
            listener: self,
            registration: None,
        }
    }
}

pub struct RuntimeEventWait<'a> {
    listener: &'a mut RuntimeEventListener,
    registration: Option<u64>,
}

impl Future for RuntimeEventWait<'_> {
    type Output = RuntimeWake;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        let mut state = this.listener.signal.0.lock().unwrap();
        let result = if state.closed {
            Some(RuntimeWake::Closed)
        } else if state.revision != this.listener.observed {
            this.listener.observed = state.revision;
            Some(RuntimeWake::Activity)
        } else {
            None
        };
        if let Some(result) = result {
            if let Some(id) = this.registration.take() {
                state.waiters.remove(&id);
            }
            return Poll::Ready(result);
        }
        let id = *this.registration.get_or_insert_with(|| {
            let id = state.next_waiter;
            state.next_waiter = state
                .next_waiter
                .checked_add(1)
                .expect("waiter id exhausted");
            id
        });
        if state
            .waiters
            .get(&id)
            .is_none_or(|old| !old.will_wake(cx.waker()))
        {
            state.waiters.insert(id, cx.waker().clone());
        }
        Poll::Pending
    }
}

impl Drop for RuntimeEventWait<'_> {
    fn drop(&mut self) {
        if let Some(id) = self.registration.take() {
            self.listener.signal.0.lock().unwrap().waiters.remove(&id);
        }
    }
}

/// All Runtime producer paths use this wrapper, retaining SyncSender's bounded
/// blocking/try_send behavior and original error values. It is private so a new
/// producer cannot accidentally bypass notification via the raw sender.
#[derive(Clone)]
pub(super) struct RuntimeEventSender {
    tx: SyncSender<Event>,
    signal: RuntimeWakeHandle,
}

pub(super) fn channel(capacity: usize) -> (RuntimeEventSender, Receiver<Event>) {
    let (tx, rx) = sync_channel(capacity);
    (
        RuntimeEventSender {
            tx,
            signal: RuntimeWakeHandle::default(),
        },
        rx,
    )
}

impl RuntimeEventSender {
    pub(super) fn wake_handle(&self) -> RuntimeWakeHandle {
        self.signal.clone()
    }

    pub(super) fn send(&self, event: Event) -> Result<(), SendError<Event>> {
        let result = self.tx.send(event);
        if result.is_ok() {
            self.signal.notify();
        } else {
            self.signal.close();
        }
        result
    }

    pub(super) fn try_send(&self, event: Event) -> Result<(), TrySendError<Event>> {
        let result = self.tx.try_send(event);
        match &result {
            Ok(()) => self.signal.notify(),
            Err(TrySendError::Disconnected(_)) => self.signal.close(),
            Err(TrySendError::Full(_)) => {}
        }
        result
    }
}

impl Drop for RuntimeEventSender {
    fn drop(&mut self) {
        // A cancelled worker can exit without publishing an Event. Each worker
        // owns a cloned sender; releasing it wakes cancellation/state checks.
        // Clone itself is silent, and no worker drop closes the Runtime.
        self.signal.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::{
            Barrier,
            atomic::{AtomicUsize, Ordering},
        },
        task::Wake,
        thread,
    };

    #[derive(Default)]
    struct Counter(AtomicUsize);
    impl Wake for Counter {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    fn poll(wait: &mut RuntimeEventWait<'_>, counter: &Arc<Counter>) -> Poll<RuntimeWake> {
        let waker = Waker::from(counter.clone());
        Pin::new(wait).poll(&mut Context::from_waker(&waker))
    }
    fn event(id: u64) -> Event {
        Event::Operation {
            id,
            results: vec![],
        }
    }
    fn event_id(event: Event) -> u64 {
        match event {
            Event::Operation { id, .. } => id,
            _ => panic!("unexpected event"),
        }
    }

    #[test]
    fn queued_events_before_subscription_coalesce_without_consuming_payloads() {
        let (tx, rx) = channel(4);
        assert!(tx.try_send(event(1)).is_ok());
        assert!(tx.send(event(2)).is_ok());
        let mut listener = tx.wake_handle().listener();
        let counter = Arc::new(Counter::default());
        assert_eq!(
            poll(&mut listener.wait(), &counter),
            Poll::Ready(RuntimeWake::Activity)
        );
        assert_eq!(event_id(rx.try_recv().unwrap()), 1);
        assert_eq!(event_id(rx.try_recv().unwrap()), 2);
        assert!(rx.try_recv().is_err());
        assert_eq!(poll(&mut listener.wait(), &counter), Poll::Pending);
        assert_eq!(counter.0.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn notify_racing_registration_cannot_leave_a_pending_unwoken_wait() {
        for _ in 0..128 {
            let signal = RuntimeWakeHandle::default();
            let mut listener = signal.listener();
            let barrier = Arc::new(Barrier::new(2));
            let worker_barrier = barrier.clone();
            let worker = thread::spawn(move || {
                worker_barrier.wait();
                signal.notify();
            });
            let counter = Arc::new(Counter::default());
            let mut wait = listener.wait();
            barrier.wait();
            let first = poll(&mut wait, &counter);
            worker.join().unwrap();
            if first.is_pending() {
                assert_eq!(counter.0.load(Ordering::SeqCst), 1);
                assert_eq!(
                    poll(&mut wait, &counter),
                    Poll::Ready(RuntimeWake::Activity)
                );
            } else {
                assert_eq!(first, Poll::Ready(RuntimeWake::Activity));
            }
        }
    }

    #[test]
    fn wait_cancellation_unregisters_and_subscribers_do_not_steal_wakes() {
        let signal = RuntimeWakeHandle::default();
        let mut a = signal.listener();
        let mut b = signal.listener();
        let counter_a = Arc::new(Counter::default());
        let counter_b = Arc::new(Counter::default());
        let mut cancelled = a.wait();
        assert_eq!(poll(&mut cancelled, &counter_a), Poll::Pending);
        drop(cancelled);
        assert!(signal.0.lock().unwrap().waiters.is_empty());
        let mut wait_a = a.wait();
        let mut wait_b = b.wait();
        assert_eq!(poll(&mut wait_a, &counter_a), Poll::Pending);
        assert_eq!(poll(&mut wait_b, &counter_b), Poll::Pending);
        signal.notify();
        signal.notify();
        assert_eq!(counter_a.0.load(Ordering::SeqCst), 1);
        assert_eq!(counter_b.0.load(Ordering::SeqCst), 1);
        assert_eq!(
            poll(&mut wait_a, &counter_a),
            Poll::Ready(RuntimeWake::Activity)
        );
        assert_eq!(
            poll(&mut wait_b, &counter_b),
            Poll::Ready(RuntimeWake::Activity)
        );
    }

    #[test]
    fn sender_clone_is_silent_but_worker_drop_wakes_without_closing() {
        let runtime = crate::Runtime::new();
        let mut listener = runtime.event_listener();
        let counter = Arc::new(Counter::default());
        let mut wait = listener.wait();
        assert_eq!(poll(&mut wait, &counter), Poll::Pending);
        let worker = runtime.tx.clone();
        assert_eq!(counter.0.load(Ordering::SeqCst), 0);
        drop(worker);
        assert_eq!(counter.0.load(Ordering::SeqCst), 1);
        assert_eq!(
            poll(&mut wait, &counter),
            Poll::Ready(RuntimeWake::Activity)
        );
        drop(wait);
        assert!(runtime.rx.try_recv().is_err());
        let mut wait = listener.wait();
        assert_eq!(poll(&mut wait, &counter), Poll::Pending);
        drop(runtime);
        assert_eq!(poll(&mut wait, &counter), Poll::Ready(RuntimeWake::Closed));
    }

    #[test]
    fn bounded_send_still_blocks_and_full_try_send_creates_no_false_activity() {
        let (tx, rx) = channel(1);
        let mut listener = tx.wake_handle().listener();
        let counter = Arc::new(Counter::default());
        assert!(tx.send(event(1)).is_ok());
        assert_eq!(
            poll(&mut listener.wait(), &counter),
            Poll::Ready(RuntimeWake::Activity)
        );
        assert!(matches!(tx.try_send(event(2)), Err(TrySendError::Full(_))));
        let mut wait = listener.wait();
        assert_eq!(poll(&mut wait, &counter), Poll::Pending);
        let worker_tx = tx.clone();
        let barrier = Arc::new(Barrier::new(2));
        let worker_barrier = barrier.clone();
        let worker = thread::spawn(move || {
            worker_barrier.wait();
            assert!(worker_tx.send(event(3)).is_ok());
        });
        barrier.wait();
        assert_eq!(event_id(rx.recv().unwrap()), 1);
        worker.join().unwrap();
        assert_eq!(
            poll(&mut wait, &counter),
            Poll::Ready(RuntimeWake::Activity)
        );
        assert_eq!(event_id(rx.try_recv().unwrap()), 3);
    }

    #[test]
    fn receiver_disconnect_wakes_waiters_and_returns_original_send_error() {
        let (tx, rx) = channel(1);
        let mut listener = tx.wake_handle().listener();
        let counter = Arc::new(Counter::default());
        let mut wait = listener.wait();
        assert_eq!(poll(&mut wait, &counter), Poll::Pending);
        drop(rx);
        assert!(matches!(
            tx.try_send(event(9)),
            Err(TrySendError::Disconnected(_))
        ));
        assert_eq!(counter.0.load(Ordering::SeqCst), 1);
        assert_eq!(poll(&mut wait, &counter), Poll::Ready(RuntimeWake::Closed));
        assert!(tx.send(event(10)).is_err());
        tx.wake_handle().notify();
        assert_eq!(counter.0.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn cancelled_worker_with_no_terminal_event_still_wakes_on_exit() {
        let runtime = crate::Runtime::new();
        let worker_tx = runtime.tx.clone();
        let cancel = fm_contracts::Cancel::default();
        cancel.cancel();
        let mut listener = runtime.event_listener();
        let counter = Arc::new(Counter::default());
        let mut wait = listener.wait();
        assert_eq!(poll(&mut wait, &counter), Poll::Pending);
        thread::spawn(move || {
            assert!(!crate::send(&worker_tx, event(1), &cancel));
        })
        .join()
        .unwrap();
        assert_eq!(counter.0.load(Ordering::SeqCst), 1);
        assert_eq!(
            poll(&mut wait, &counter),
            Poll::Ready(RuntimeWake::Activity)
        );
        assert!(matches!(
            runtime.rx.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Empty)
        ));
    }
}
