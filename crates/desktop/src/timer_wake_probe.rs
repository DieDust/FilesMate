//! Opt-in timer wake diagnostics. No IO/JSON in wake, poll, or record.
use std::{future::{Future, poll_fn}, pin::pin,
    sync::{Arc, Mutex, OnceLock, atomic::{AtomicU64, Ordering}},
    task::{Context, Wake, Waker}, time::{Duration, Instant, SystemTime, UNIX_EPOCH}};

/// Keep the same 25 ms overrun allowance for both the interactive
/// and idle timer. The scheduled idle interval is itself not a delay.
pub(crate) fn late_drain(requested: Duration, elapsed: Duration) -> bool {
    elapsed.saturating_sub(requested) >= Duration::from_millis(25)
}

const LIMIT: u64 = 8192;
static ENABLED: OnceLock<bool> = OnceLock::new();
static NEXT: AtomicU64 = AtomicU64::new(0);
static RECORDS: OnceLock<Mutex<Vec<Record>>> = OnceLock::new();

struct Clock {
    start: Instant,
    // Zero means absent; stored microseconds are offset by one.
    first_poll: AtomicU64,
    first_wake: AtomicU64,
    first_resume: AtomicU64,
    wakes: AtomicU64,
}
impl Clock {
    fn us(&self) -> u64 { self.start.elapsed().as_micros().min((u64::MAX-1) as u128) as u64 }
    fn wake(&self) {
        let _ = self.first_wake.compare_exchange(0, self.us()+1, Ordering::Release, Ordering::Relaxed);
        self.wakes.fetch_add(1, Ordering::Relaxed);
    }
}
struct Forward { clock: Arc<Clock>, upstream: Waker }
impl Wake for Forward {
    fn wake(self: Arc<Self>) { self.wake_by_ref(); }
    fn wake_by_ref(self: &Arc<Self>) {
        self.clock.wake();
        self.upstream.wake_by_ref();
    }
}
pub(crate) struct Probe { id: u64, utc_us: u128, common_origin_us: Option<u64>, requested_us: u64, clock: Arc<Clock> }
pub(crate) struct Sample { probe: Probe, ready_us: u64 }
impl Sample { pub(crate) fn elapsed_us(&self) -> u64 { self.probe.clock.us() } }

pub(crate) fn begin(requested: Duration) -> Option<Probe> {
    if !*ENABLED.get_or_init(|| fm_contracts::diagnostic_env("FILESMATE_TIMER_WAKE_PROBE")
        .is_some_and(|v| v == "1")) { return None; }
    // Allocate the bounded store before the measured interval begins.
    RECORDS.get_or_init(|| Mutex::new(Vec::with_capacity(LIMIT as usize)));
    let id = NEXT.fetch_update(Ordering::Relaxed, Ordering::Relaxed,
        |n| (n < LIMIT).then_some(n+1)).ok()? + 1;
    let utc_us = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_micros();
    let common_origin = gpui::ui_interval_probe_origin();
    let start = Instant::now();
    let common_origin_us = common_origin.map(|origin| start.duration_since(origin).as_micros() as u64);
    Some(Probe { id, utc_us, common_origin_us, requested_us: requested.as_micros().min(u64::MAX as u128) as u64,
        clock: Arc::new(Clock { start, first_poll: AtomicU64::new(0),
            first_wake: AtomicU64::new(0), first_resume: AtomicU64::new(0), wakes: AtomicU64::new(0) }) })
}

pub(crate) async fn observe<F: Future>(future: F, probe: Option<Probe>) -> (F::Output, Option<Sample>) {
    let Some(probe) = probe else { return (future.await, None); };
    let mut future = pin!(future);
    let mut forwarding: Option<(Waker, Waker)> = None;
    let output = poll_fn(|cx| {
        let _ = probe.clock.first_poll.compare_exchange(0, probe.clock.us()+1,
            Ordering::Release, Ordering::Relaxed);
        if probe.clock.first_wake.load(Ordering::Acquire) != 0 {
            let _ = probe.clock.first_resume.compare_exchange(0, probe.clock.us()+1,
                Ordering::Release, Ordering::Relaxed);
        }
        // Preserve an updated executor waker if the task moves between executors.
        if forwarding.as_ref().is_none_or(|(old, _)| !old.will_wake(cx.waker())) {
            forwarding = Some((cx.waker().clone(), Waker::from(Arc::new(Forward {
                clock: probe.clock.clone(), upstream: cx.waker().clone() }))));
        }
        future.as_mut().poll(&mut Context::from_waker(&forwarding.as_ref().unwrap().1))
    }).await;
    let ready_us = probe.clock.us();
    (output, Some(Sample { probe, ready_us }))
}

struct Record {
    id: u64, utc_us: u128, common_origin_us: Option<u64>, requested_us: u64, hwnd: isize, session: u64, generation: Option<u64>,
    first_poll_us: Option<u64>, first_wake_us: Option<u64>, first_resume_us: Option<u64>, wakes: u64, ready_us: u64,
    closure_us: u64, drain_enter_us: u64, drain_end_us: u64,
}
pub(crate) fn record(sample: Sample, hwnd: isize, session: u64, generation: Option<u64>,
    closure_us: u64, drain_enter_us: u64) {
    let clock = &sample.probe.clock;
    let record = Record { id: sample.probe.id, utc_us: sample.probe.utc_us, common_origin_us: sample.probe.common_origin_us,
        requested_us: sample.probe.requested_us, hwnd, session, generation,
        first_poll_us: clock.first_poll.load(Ordering::Acquire).checked_sub(1),
        first_wake_us: clock.first_wake.load(Ordering::Acquire).checked_sub(1),
        first_resume_us: clock.first_resume.load(Ordering::Acquire).checked_sub(1),
        wakes: clock.wakes.load(Ordering::Relaxed), ready_us: sample.ready_us,
        closure_us, drain_enter_us, drain_end_us: clock.us() };
    // Only the foreground task records; wake callbacks never take this mutex.
    if let Some(store) = RECORDS.get() {
        if let Ok(mut records) = store.lock() {
            if records.len() < LIMIT as usize { records.push(record); }
        }
    }
}

/// Called once AFTER App::run returns, never in a window close or measured drain.
/// Abnormal termination can lose buffered samples and must be reported as such.
pub(crate) fn flush() {
    let Some(store) = RECORDS.get() else { return; };
    use std::io::Write;
    let stderr=std::io::stderr();
    let mut output=std::io::BufWriter::with_capacity(65536,stderr.lock());
    let records = match store.lock() { Ok(mut records) => std::mem::take(&mut *records), Err(_) => return };
    let optional = |n: Option<u64>| n.map_or_else(|| "null".into(), |n| n.to_string());
    for r in &records {
        let _ = writeln!(output,"{{\"phase\":\"timer_wake_probe\",\"wait_id\":{},\"origin_utc_us\":{},\"common_origin_us\":{},\"requested_us\":{},\"hwnd\":{},\"session\":{},\"generation\":{},\"first_poll_us\":{},\"first_wake_us\":{},\"first_resume_us\":{},\"wake_count\":{},\"ready_us\":{},\"closure_us\":{},\"drain_enter_us\":{},\"drain_end_us\":{},\"clock\":\"monotonic_offsets_from_origin\"}}",
            r.id,r.utc_us,optional(r.common_origin_us),r.requested_us,r.hwnd,r.session,optional(r.generation),
            optional(r.first_poll_us),optional(r.first_wake_us),optional(r.first_resume_us),r.wakes,r.ready_us,
            r.closure_us,r.drain_enter_us,r.drain_end_us);
    }
    let _ = writeln!(output,"{{\"phase\":\"timer_wake_probe_summary\",\"reserved\":{},\"completed_records\":{},\"limit\":{},\"limit_reached\":{},\"flushed_after_app_run\":true}}",
        NEXT.load(Ordering::Relaxed),records.len(),LIMIT,NEXT.load(Ordering::Relaxed)>=LIMIT);
}

#[cfg(test)]
mod tests {
    #[test]
    fn late_drain_tracks_the_scheduled_interval() {
        let ms = std::time::Duration::from_millis;
        for requested in [25, 250, 500] {
            for tolerance in [0, 14, 24] {
                assert!(!super::late_drain(ms(requested), ms(requested + tolerance)));
            }
            assert!(super::late_drain(ms(requested), ms(requested + 25)));
            assert!(super::late_drain(ms(requested), ms(requested + 1000)));
            assert!(!super::late_drain(ms(requested), ms(1)));
        }
    }

    use super::*;
    use std::{future::{pending, ready}, sync::atomic::AtomicUsize, task::Poll};
    #[derive(Default)] struct Count(AtomicUsize);
    impl Wake for Count {
        fn wake(self: Arc<Self>) { self.wake_by_ref(); }
        fn wake_by_ref(self: &Arc<Self>) { self.0.fetch_add(1,Ordering::Relaxed); }
    }
    fn probe() -> Probe {
        Probe { id:1,utc_us:0,common_origin_us:None,requested_us:25000,clock:Arc::new(Clock { start:Instant::now(),
            first_poll:AtomicU64::new(0),first_wake:AtomicU64::new(0),first_resume:AtomicU64::new(0),wakes:AtomicU64::new(0) }) }
    }
    #[test] fn ready_without_wake_is_reported_as_absent_not_zero_latency() {
        let count=Arc::new(Count::default()); let w=Waker::from(count);
        let mut f=pin!(observe(ready(7),Some(probe())));
        let Poll::Ready((7,Some(s)))=f.as_mut().poll(&mut Context::from_waker(&w)) else {panic!()};
        assert_eq!(s.probe.clock.first_wake.load(Ordering::Acquire),0);
        assert!(s.probe.clock.first_poll.load(Ordering::Acquire)>0);
    }
    struct Manual { slot: Arc<Mutex<Option<Waker>>>, ready: Arc<std::sync::atomic::AtomicBool> }
    impl Future for Manual {
        type Output=();
        fn poll(self:std::pin::Pin<&mut Self>,cx:&mut Context<'_>)->Poll<()> {
            if self.ready.load(Ordering::Acquire){Poll::Ready(())}
            else {*self.slot.lock().unwrap()=Some(cx.waker().clone());Poll::Pending}
        }
    }
    #[test] fn wake_forwarded_and_same_clock_measures_before_foreground_ready() {
        let slot=Arc::new(Mutex::new(None)); let ready=Arc::new(std::sync::atomic::AtomicBool::new(false));
        let count=Arc::new(Count::default());let w=Waker::from(count.clone());
        let mut f=pin!(observe(Manual{slot:slot.clone(),ready:ready.clone()},Some(probe())));
        assert!(f.as_mut().poll(&mut Context::from_waker(&w)).is_pending());
        ready.store(true,Ordering::Release);slot.lock().unwrap().as_ref().unwrap().wake_by_ref();
        assert_eq!(count.0.load(Ordering::Relaxed),1);
        let Poll::Ready(((),Some(s)))=f.as_mut().poll(&mut Context::from_waker(&w)) else {panic!()};
        assert!(s.probe.clock.first_wake.load(Ordering::Acquire)-1<=s.ready_us);
        assert_eq!(s.probe.clock.wakes.load(Ordering::Relaxed),1);
        let resumed=s.probe.clock.first_resume.load(Ordering::Acquire).checked_sub(1).unwrap();
        assert!(s.probe.clock.first_wake.load(Ordering::Acquire)-1<=resumed);
        assert!(resumed<=s.ready_us);
    }
    #[test] fn disabled_path_keeps_future_pending_without_probing() {
        let count=Arc::new(Count::default());let w=Waker::from(count.clone());
        let mut f=pin!(observe(pending::<()>(),None));
        assert!(f.as_mut().poll(&mut Context::from_waker(&w)).is_pending());
        assert_eq!(count.0.load(Ordering::Relaxed),0);
    }
    #[test] fn changed_executor_waker_is_not_stale() {
        let slot=Arc::new(Mutex::new(None));let ready=Arc::new(std::sync::atomic::AtomicBool::new(false));
        let a=Arc::new(Count::default());let b=Arc::new(Count::default());
        let wa=Waker::from(a.clone());let wb=Waker::from(b.clone());
        let mut f=pin!(observe(Manual{slot:slot.clone(),ready},Some(probe())));
        assert!(f.as_mut().poll(&mut Context::from_waker(&wa)).is_pending());
        assert!(f.as_mut().poll(&mut Context::from_waker(&wb)).is_pending());
        slot.lock().unwrap().as_ref().unwrap().wake_by_ref();
        assert_eq!(a.0.load(Ordering::Relaxed),0);assert_eq!(b.0.load(Ordering::Relaxed),1);
    }
}
