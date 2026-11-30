//! Wake the existing OperationHub drain; the timer still runs all maintenance.
//! This is a future race over one notification cursor, never another event queue.
use fm_application::{RuntimeEventListener, RuntimeWake};
use std::{future::Future, task::Poll};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Wake {
    Activity,
    Maintenance,
    Closed,
}

/// Keep one listener for the entire hub task. A maintenance timeout cancels only
/// this registration; the listener's unobserved revision survives the next wait.
pub(crate) async fn wait<T: Future>(listener: &mut RuntimeEventListener, maintenance: T) -> Wake {
    let mut activity = std::pin::pin!(listener.wait());
    let mut maintenance = std::pin::pin!(maintenance);
    std::future::poll_fn(|cx| {
        // Closure and queued activity win when both are ready. Every non-closed
        // result runs the same drain AND maintenance body, so neither can starve.
        match activity.as_mut().poll(cx) {
            Poll::Ready(RuntimeWake::Closed) => return Poll::Ready(Wake::Closed),
            Poll::Ready(RuntimeWake::Activity) => return Poll::Ready(Wake::Activity),
            Poll::Pending => {}
        }
        match maintenance.as_mut().poll(cx) {
            Poll::Ready(_) => Poll::Ready(Wake::Maintenance),
            Poll::Pending => Poll::Pending,
        }
    }).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_application::{Runtime, RuntimeWakeHandle};
    use std::{
        future::{pending, ready},
        pin::Pin,
        sync::{Arc, Barrier, atomic::{AtomicUsize, Ordering}},
        task::{Context, Wake as TaskWake, Waker},
    };

    #[derive(Default)]
    struct Counter(AtomicUsize);
    impl TaskWake for Counter {
        fn wake(self: Arc<Self>) { self.0.fetch_add(1, Ordering::SeqCst); }
        fn wake_by_ref(self: &Arc<Self>) { self.0.fetch_add(1, Ordering::SeqCst); }
    }
    fn poll<F: Future>(future: Pin<&mut F>, counter: &Arc<Counter>) -> Poll<F::Output> {
        let waker=Waker::from(counter.clone());
        future.poll(&mut Context::from_waker(&waker))
    }
    struct ReadyTimer(Arc<AtomicUsize>);
    impl Future for ReadyTimer {
        type Output = std::time::Instant;
        fn poll(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Self::Output> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Poll::Ready(std::time::Instant::now())
        }
    }
    struct NotifyDuringTimer(RuntimeWakeHandle);
    impl Future for NotifyDuringTimer {
        type Output = ();
        fn poll(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<()> {
            self.0.notify();
            Poll::Ready(())
        }
    }

    #[test]
    fn notification_before_listener_registration_needs_no_maintenance_delay() {
        let runtime=Runtime::new();let signal=runtime.wake_handle();
        signal.notify();signal.notify();
        let mut listener=runtime.event_listener();let counter=Arc::new(Counter::default());
        let mut wait=std::pin::pin!(wait(&mut listener,pending::<()>()));
        assert_eq!(poll(wait.as_mut(),&counter),Poll::Ready(Wake::Activity));
        // Notification is separate from the bounded payload queue.
        assert!(runtime.rx.try_recv().is_err());
    }
    #[test]
    fn simultaneous_runtime_activity_and_timer_choose_one_drain() {
        let runtime=Runtime::new();let mut listener=runtime.event_listener();
        runtime.wake_handle().notify();
        let counter=Arc::new(Counter::default());let timer_polls=Arc::new(AtomicUsize::new(0));
        {
            let mut wait=std::pin::pin!(wait(&mut listener,ReadyTimer(timer_polls.clone())));
            assert_eq!(poll(wait.as_mut(),&counter),Poll::Ready(Wake::Activity));
        }
        assert_eq!(timer_polls.load(Ordering::SeqCst),0);
        let mut next=std::pin::pin!(wait(&mut listener,pending::<()>()));
        assert_eq!(poll(next.as_mut(),&counter),Poll::Pending);
    }
    #[test]
    fn notification_during_timer_poll_remains_visible_after_the_timeout() {
        let runtime=Runtime::new();let mut listener=runtime.event_listener();
        let counter=Arc::new(Counter::default());
        {
            let mut wait=std::pin::pin!(wait(&mut listener,NotifyDuringTimer(runtime.wake_handle())));
            assert_eq!(poll(wait.as_mut(),&counter),Poll::Ready(Wake::Maintenance));
        }
        let mut next=std::pin::pin!(wait(&mut listener,pending::<()>()));
        assert_eq!(poll(next.as_mut(),&counter),Poll::Ready(Wake::Activity));
    }
    #[test]
    fn dropping_pending_wait_unregisters_without_consuming_the_next_notification() {
        let runtime=Runtime::new();let mut listener=runtime.event_listener();
        let counter=Arc::new(Counter::default());
        {
            let mut wait=std::pin::pin!(wait(&mut listener,pending::<()>()));
            assert_eq!(poll(wait.as_mut(),&counter),Poll::Pending);
        }
        runtime.wake_handle().notify();
        assert_eq!(counter.0.load(Ordering::SeqCst),0,"dropped registration retained a waker");
        let mut next=std::pin::pin!(wait(&mut listener,pending::<()>()));
        assert_eq!(poll(next.as_mut(),&counter),Poll::Ready(Wake::Activity));
    }
    #[test]
    fn shutdown_wins_over_a_ready_maintenance_timer() {
        let runtime=Runtime::new();let mut listener=runtime.event_listener();drop(runtime);
        let counter=Arc::new(Counter::default());let timer_polls=Arc::new(AtomicUsize::new(0));
        let mut wait=std::pin::pin!(wait(&mut listener,ReadyTimer(timer_polls.clone())));
        assert_eq!(poll(wait.as_mut(),&counter),Poll::Ready(Wake::Closed));
        assert_eq!(timer_polls.load(Ordering::SeqCst),0);
    }
    #[test]
    fn shutdown_wakes_an_already_registered_pending_wait() {
        let runtime=Runtime::new();let mut listener=runtime.event_listener();
        let counter=Arc::new(Counter::default());
        let mut wait=std::pin::pin!(wait(&mut listener,pending::<()>()));
        assert_eq!(poll(wait.as_mut(),&counter),Poll::Pending);
        drop(runtime);
        assert!(counter.0.load(Ordering::SeqCst)>0);
        assert_eq!(poll(wait.as_mut(),&counter),Poll::Ready(Wake::Closed));
    }
    #[test]
    fn quiet_runtime_and_timer_do_not_schedule_themselves() {
        let runtime=Runtime::new();let mut listener=runtime.event_listener();
        let counter=Arc::new(Counter::default());
        let mut wait=std::pin::pin!(wait(&mut listener,pending::<()>()));
        assert_eq!(poll(wait.as_mut(),&counter),Poll::Pending);
        assert_eq!(poll(wait.as_mut(),&counter),Poll::Pending);
        assert_eq!(counter.0.load(Ordering::SeqCst),0);
    }
    #[test]
    fn racing_registration_yields_activity_or_a_woken_pending_wait() {
        for _ in 0..64 {
            let runtime=Runtime::new();let mut listener=runtime.event_listener();
            let signal=runtime.wake_handle();let barrier=Arc::new(Barrier::new(2));
            let worker_barrier=barrier.clone();
            let worker=std::thread::spawn(move || {worker_barrier.wait();signal.notify();});
            let counter=Arc::new(Counter::default());
            {
                let mut wait=std::pin::pin!(wait(&mut listener,pending::<()>()));
                barrier.wait();let first=poll(wait.as_mut(),&counter);worker.join().unwrap();
                if first.is_pending() {
                    assert!(counter.0.load(Ordering::SeqCst)>0);
                    assert_eq!(poll(wait.as_mut(),&counter),Poll::Ready(Wake::Activity));
                } else {assert_eq!(first,Poll::Ready(Wake::Activity));}
            }
            let mut next=std::pin::pin!(wait(&mut listener,pending::<()>()));
            assert_eq!(poll(next.as_mut(),&counter),Poll::Pending,"listener was recreated or activity replayed");
        }
    }
    #[test]
    fn timer_output_type_is_unconstrained_and_still_performs_maintenance() {
        let runtime=Runtime::new();let mut listener=runtime.event_listener();
        let counter=Arc::new(Counter::default());
        let mut wait=std::pin::pin!(wait(&mut listener,ready(std::time::Instant::now())));
        assert_eq!(poll(wait.as_mut(),&counter),Poll::Ready(Wake::Maintenance));
    }
}
