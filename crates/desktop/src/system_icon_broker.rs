//! Bounded asynchronous type-icon cache. UI calls only touch the bounded queue/cache.
use fm_contracts::Cancel;
use fm_platform_windows::system_icons::{IconKey, MAX_RESOURCE_BATCH};
use gpui::RenderImage;
use std::{collections::{HashMap,HashSet,VecDeque},future::poll_fn,
    sync::{Arc,Mutex,Condvar,MutexGuard},task::{Poll,Waker},time::{Duration,Instant}};
const QUEUE:usize=32;
const WORKERS: usize = 2;
const WORKER_IDLE: Duration = Duration::from_secs(30);
const ENTRIES:usize=192;
const BYTES:usize=6*1024*1024;
const SUCCESS_TTL:Duration=super::cache::FRESH;
const FAILURE_TTL:Duration=Duration::from_secs(30);
pub(super) enum Lookup{Ready(Arc<RenderImage>),Pending,Fallback}
struct Cached{image:Option<Arc<RenderImage>>,bytes:usize,touched:u64,expires:Instant}
struct Request {
    generation: u64,
    key: IconKey,
    cancel: Cancel,
    viewport: Option<u64>,
}

#[derive(Default)]
struct State{
    generation:u64,revision:u64,clock:u64,bytes:usize,entries:HashMap<IconKey,Cached>,
    retired:Vec<Arc<RenderImage>>,
    pending:HashSet<(u64,IconKey)>,queue:VecDeque<Request>,wake:Option<Waker>,
    workers: usize,
    busy: usize,
    prime_requested: bool,
    viewport_discarded: u64,
    cancel:Cancel,closed:bool,stopped:bool,active:usize,completed:u64,restored:u64,failed:u64,discarded:u64,
}
impl State{
    fn remove(&mut self, key: &IconKey) {
        if let Some(entry) = self.entries.remove(key) {
            self.bytes -= entry.bytes;
            self.retired.extend(entry.image);
        }
    }
    fn put(&mut self,key:IconKey,image:Option<Arc<RenderImage>>){
        let life = if image.is_some() { SUCCESS_TTL } else { FAILURE_TTL };
        self.put_for(key, image, life);
    }
    fn put_for(&mut self, key: IconKey, image: Option<Arc<RenderImage>>, life: Duration) {
        self.remove(&key);
        let bytes=if image.is_some(){key.pixels as usize*key.pixels as usize*4}else{0};
        while self.entries.len()>=ENTRIES||self.bytes+bytes>BYTES{
            let Some(oldest)=self.entries.iter().min_by_key(|(_,v)|v.touched).map(|(k,_)|k.clone()) else{break;};
            self.remove(&oldest);
        }
        self.clock=self.clock.wrapping_add(1);self.bytes+=bytes;
        let expires=Instant::now()+life;
        self.entries.insert(key,Cached{image,bytes,touched:self.clock,expires});
    }
    fn queue(&mut self, key: IconKey, viewport: Option<u64>) {
        if !self.pending.insert((self.generation, key.clone())) {
            if let Some(request) = self.queue.iter_mut().find(|request| request.key == key)
                && request.viewport != viewport
            {
                // An icon shared by separate surfaces must survive either viewport moving.
                request.viewport = None;
            }
            return;
        }
        self.queue.push_back(Request {
            generation: self.generation,
            key,
            cancel: self.cancel.clone(),
            viewport,
        });
    }
    fn clear_generation(&mut self){
        self.cancel.cancel();self.cancel=Cancel::default();self.generation=self.generation.wrapping_add(1);
        self.queue.clear();self.pending.clear();self.prime_requested=false;
        self.retired.extend(self.entries.drain().filter_map(|(_, entry)| entry.image));
        self.bytes=0;
        self.revision=self.revision.wrapping_add(1);
    }
}
type Extractor=Arc<dyn Fn(&[IconKey],&Cancel)->Option<Vec<Option<Arc<RenderImage>>>>+Send+Sync>;
type Restore=Arc<dyn Fn(&IconKey)->Option<(Arc<RenderImage>, Duration)>+Send+Sync>;
type LoadRecent = Arc<dyn Fn() -> Vec<(IconKey, Arc<RenderImage>, Duration)> + Send + Sync>;

struct Shared {
    state: Mutex<State>,
    work: Condvar,
    extract: Extractor,
    restore: Restore,
    load_recent: LoadRecent,
    idle: Duration,
}

enum Task {
    Prime { generation: u64 },
    Icons { generation: u64, keys: Vec<IconKey>, cancel: Cancel, read_cache: bool },
}

impl Shared {
    fn start_workers(self: &Arc<Self>, state: &mut State) -> bool {
        let demand = state.queue.len() + usize::from(state.prime_requested);
        let wanted = (state.busy + demand).min(WORKERS);
        while state.workers < wanted {
            let shared = self.clone();
            if std::thread::Builder::new().name("fm-type-icon".into())
                .spawn(move || shared.run()).is_err()
            {
                break;
            }
            state.workers += 1;
        }
        if state.workers == 0 {
            state.pending.clear();
            state.queue.clear();
            state.prime_requested = false;
            return false;
        }
        self.work.notify_all();
        true
    }

    fn next(&self, batch_after: Instant) -> Option<Task> {
        let deadline = Instant::now() + self.idle;
        let mut state = self.state.lock().unwrap();
        loop {
            if state.closed || state.stopped {
                break;
            }
            if std::mem::take(&mut state.prime_requested) {
                state.busy += 1;
                return Some(Task::Prime { generation: state.generation });
            }
            if let Some(first) = state.queue.pop_front() {
                let Request { generation, key, cancel, .. } = first;
                let read_cache = !key.is_resource() && !state.entries.contains_key(&key);
                let batch = key.is_resource() && Instant::now() >= batch_after;
                let mut keys = vec![key];
                while batch && keys.len() < MAX_RESOURCE_BATCH
                    && state.queue.front().is_some_and(|request| {
                        request.generation == generation && request.key.is_resource()
                    })
                {
                    keys.push(state.queue.pop_front().unwrap().key);
                }
                state.busy += 1;
                state.active += keys.len();
                return Some(Task::Icons { generation, keys, cancel, read_cache });
            }
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            state = self.work.wait_timeout(state, deadline - now).unwrap().0;
        }
        // The worker and the producer update the worker count with the same lock.
        // A request arriving at the deadline either wakes this worker or starts a new one.
        state.workers -= 1;
        self.work.notify_all();
        None
    }

    fn run(&self) {
        let _ = fm_platform_windows::thumbnail_preview::lower_background_priority();
        let mut batch_after = Instant::now();
        while let Some(task) = self.next(batch_after) {
            let Task::Icons { generation, keys, cancel, read_cache } = task else {
                let Task::Prime { generation } = task else { unreachable!() };
                let icons = (self.load_recent)();
                let mut state = self.state.lock().unwrap();
                state.busy -= 1;
                let before = state.restored;
                if generation == state.generation && !state.closed {
                    // Insert most recently saved entries last to preserve their LRU order.
                    for (key, image, fresh_for) in icons.into_iter().rev() {
                        if !state.entries.contains_key(&key) {
                            state.put_for(key, Some(image), fresh_for);
                            state.restored += 1;
                        }
                    }
                }
                if state.restored != before {
                    Self::publish(state);
                }
                continue;
            };
            if read_cache && !cancel.is_cancelled()
                && let Some((image, fresh_for)) = (self.restore)(&keys[0])
            {
                let ready = !fresh_for.is_zero();
                let mut state = self.state.lock().unwrap();
                if generation == state.generation && !state.closed && !cancel.is_cancelled() {
                    state.put_for(keys[0].clone(), Some(image), fresh_for);
                    state.restored += 1;
                    if ready {
                        state.pending.remove(&(generation, keys[0].clone()));
                    }
                    if ready {
                        state.active -= 1;
                        state.busy -= 1;
                    }
                    Self::publish(state);
                } else if ready {
                    state.active -= 1;
                    state.busy -= 1;
                }
                if ready {
                    continue;
                }
            }
            // Extraction and frame construction never hold the UI-visible lock.
            let images = if cancel.is_cancelled() {
                None
            } else {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    (self.extract)(&keys, &cancel)
                })).unwrap_or(None)
            };
            let retry_singly = keys.len() > 1 && images.as_ref().is_none_or(|images| images.len() != keys.len());
            if retry_singly {
                batch_after = Instant::now() + Duration::from_secs(2);
            }
            let mut state = self.state.lock().unwrap();
            state.busy -= 1;
            state.active -= keys.len();
            let mut images = images.into_iter().flatten();
            for key in keys {
                state.pending.remove(&(generation, key.clone()));
                if generation == state.generation && !state.closed && !cancel.is_cancelled() {
                    if retry_singly {
                        continue; // A failed batch does not poison unrelated icon keys.
                    }
                    let image = images.next().flatten();
                    if image.is_some() { state.completed += 1; } else { state.failed += 1; }
                    state.put(key, image);
                } else {
                    state.discarded += 1;
                }
            }
            Self::publish(state);
        }
    }

    fn publish(mut state: MutexGuard<'_, State>) {
        state.revision = state.revision.wrapping_add(1);
        let wake = state.wake.take();
        drop(state);
        if let Some(wake) = wake {
            wake.wake();
        }
    }
}

pub(super) struct Broker {
    shared: Arc<Shared>,
}
impl Broker {
    pub(super) fn new(extract: Extractor, restore: Restore, load_recent: LoadRecent) -> Arc<Self> {
        Self::with_idle(extract, restore, load_recent, WORKER_IDLE)
    }

    fn with_idle(extract: Extractor, restore: Restore, load_recent: LoadRecent, idle: Duration) -> Arc<Self> {
        Arc::new(Self {
            shared: Arc::new(Shared {
                state: Mutex::new(State::default()),
                work: Condvar::new(),
                extract,
                restore,
                load_recent,
                idle,
            })
        })
    }

    pub(super) fn prime(&self) {
        let mut state = self.shared.state.lock().unwrap();
        if !state.closed && !state.stopped {
            state.prime_requested = true;
            self.shared.start_workers(&mut state);
        }
    }

    pub(super) fn available(&self)->bool{
        let s=self.shared.state.lock().unwrap();!s.closed&&!s.stopped
    }
    pub(super) fn cached(&self, key: &IconKey) -> Lookup {
        let state = self.shared.state.lock().unwrap();
        state.entries.get(key)
            .filter(|entry| !key.is_resource() || entry.expires > Instant::now())
            .and_then(|entry| entry.image.clone())
            .map_or(Lookup::Fallback, Lookup::Ready)
    }

    pub(super) fn lookup(&self, key: IconKey, viewport: Option<u64>)->Lookup{
        let mut s=self.shared.state.lock().unwrap();if s.closed||s.stopped{return Lookup::Fallback;}
        s.clock=s.clock.wrapping_add(1);let clock=s.clock;
        let mut current = None;
        if let Some(entry)=s.entries.get_mut(&key){
            if entry.expires>Instant::now(){entry.touched=clock;return entry.image.clone().map(Lookup::Ready).unwrap_or(Lookup::Fallback);}
            if !key.is_resource() { current = entry.image.clone(); }
            if current.is_some() { entry.touched = clock; } else { s.remove(&key); }
        }
        if s.pending.len() < QUEUE || s.pending.contains(&(s.generation, key.clone())) {
            s.queue(key, viewport);
            if !s.queue.is_empty() && !self.shared.start_workers(&mut s) {
                return current.map_or(Lookup::Fallback, Lookup::Ready);
            }
        }
        current.map_or(Lookup::Pending, Lookup::Ready)
    }

    /// Replace obsolete jobs from this viewport, leaving other surfaces and running
    /// extractions alone. The same icon key is shared across every pane and window.
    pub(super) fn prioritize(&self, owner: u64, keys: Vec<IconKey>, focused: bool) {
        let mut s = self.shared.state.lock().unwrap();
        if s.closed || s.stopped { return; }
        let desired: HashSet<_> = keys.iter().collect();
        let mut other = VecDeque::new();
        let mut queued = HashMap::new();
        while let Some(request) = s.queue.pop_front() {
            if focused && desired.contains(&request.key) {
                queued.insert(request.key.clone(), request);
            } else if request.viewport == Some(owner) && !desired.contains(&request.key) {
                s.pending.remove(&(request.generation, request.key));
                s.viewport_discarded += 1;
            } else {
                other.push_back(request);
            }
        }
        if !focused {
            std::mem::swap(&mut s.queue, &mut other);
        }
        let now = Instant::now();
        // Rebuild in view order. A queued item entering the viewport now
        // precedes nearby work left over from the last scroll position.
        for key in keys {
            let ready = s.entries.get(&key).is_some_and(|entry| entry.expires > now);
            if let Some(mut request) = queued.remove(&key) {
                if ready {
                    s.pending.remove(&(request.generation, request.key));
                } else {
                    if request.viewport != Some(owner) { request.viewport = None; }
                    s.queue.push_back(request);
                }
            } else if !ready && (s.pending.len() < QUEUE || s.pending.contains(&(s.generation, key.clone()))) {
                s.queue(key, Some(owner));
            }
        }
        s.queue.append(&mut other);
        if !s.queue.is_empty() {
            self.shared.start_workers(&mut s);
        }
    }
    pub(super) fn invalidate(&self){self.reset(false,false);}
    pub(super) fn take_retired(&self) -> Vec<Arc<RenderImage>> {
        std::mem::take(&mut self.shared.state.lock().unwrap().retired)
    }
    pub(super) fn begin_shutdown(&self){self.reset(true,false);}
    pub(super) fn resume(&self){
        let wake={let mut s=self.shared.state.lock().unwrap();if s.stopped{return;}s.clear_generation();s.closed=false;s.wake.take()};
        if let Some(wake)=wake{wake.wake();}
    }
    pub(super) fn stop(&self){self.reset(true,true);}
    fn reset(&self,closed:bool,stopped:bool){
        let wake={let mut s=self.shared.state.lock().unwrap();s.clear_generation();s.closed|=closed;s.stopped|=stopped;s.wake.take()};
        self.shared.work.notify_all();if let Some(wake)=wake{wake.wake();}
    }
    pub(super) fn wait_stopped(&self,timeout:Duration)->bool{
        let state = self.shared.state.lock().unwrap();
        self.shared.work.wait_timeout_while(state, timeout, |state| state.workers != 0)
            .unwrap().0.workers == 0
    }
    pub(super) fn snapshot(&self)->serde_json::Value{
        let s=self.shared.state.lock().unwrap();
        let keys:Vec<_>=s.entries.iter().filter(|(_,v)|v.image.is_some()).map(|(k,_)|serde_json::json!({"directory":k.directory,"extension":k.extension,"pixels":k.pixels})).collect();
        serde_json::json!({"generation":s.generation,"revision":s.revision,"entries":s.entries.len(),"bytes":s.bytes,
            "pending":s.pending.len(),"queued":s.queue.len(),"active":s.active,"workers":s.workers,"viewport_discarded":s.viewport_discarded,
            "closed":s.closed,"stopped":s.stopped,"completed":s.completed,"restored":s.restored,"failed":s.failed,"discarded":s.discarded,"ready_keys":keys})
    }
    pub(super) async fn changed(&self,revision:u64)->u64{
        poll_fn(|cx|{let mut s=self.shared.state.lock().unwrap();if s.revision!=revision{Poll::Ready(s.revision)}else{s.wake=Some(cx.waker().clone());Poll::Pending}}).await
    }
}
impl Drop for Broker{fn drop(&mut self){self.stop();}}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{atomic::{AtomicUsize, Ordering},mpsc};
    fn fixture(edge: u16) -> Arc<RenderImage> {
        let buffer =
            image::RgbaImage::from_raw(edge as u32, edge as u32, vec![0; edge as usize * edge as usize * 4]).unwrap();
        Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]))
    }
    fn test_broker(extract: impl Fn(&IconKey, &Cancel) -> Option<Arc<RenderImage>> + Send + Sync + 'static) -> Arc<Broker> {
        Broker::new(Arc::new(move |keys, cancel| Some(keys.iter().map(|key| extract(key, cancel)).collect())), Arc::new(|_| None), Arc::new(Vec::new))
    }
    #[test]
    fn recent_type_is_ready_before_lookup_and_worker_restarts_after_idle() {
        let pdf = IconKey::for_name("file.pdf", false, 24., 1.);
        let hot = pdf.clone();
        let broker = Broker::with_idle(
            Arc::new(|keys, _| Some(keys.iter().map(|key| Some(fixture(key.pixels))).collect())),
            Arc::new(|_| None),
            Arc::new(move || vec![(hot.clone(), fixture(24), SUCCESS_TTL)]),
            Duration::from_millis(20),
        );
        broker.prime();
        assert!(broker.wait_stopped(Duration::from_secs(2)));
        assert!(broker.available());
        assert!(matches!(broker.lookup(pdf, None), Lookup::Ready(_)));
        let doc = IconKey::for_name("file.docx", false, 24., 1.);
        assert!(matches!(broker.lookup(doc.clone(), None), Lookup::Pending));
        assert!(broker.wait_stopped(Duration::from_secs(2)));
        assert!(matches!(broker.lookup(doc, None), Lookup::Ready(_)));
    }

    #[test]
    fn viewport_replacement_drops_its_obsolete_queue_and_preserves_other_demands() {
        let (started, observed) = mpsc::sync_channel(2);
        let broker = test_broker(move |_, cancel| {
            let _ = started.send(());
            let deadline = Instant::now() + Duration::from_secs(2);
            while !cancel.is_cancelled() && Instant::now() < deadline {
                std::thread::park_timeout(Duration::from_millis(1));
            }
            None
        });
        let key = |suffix| IconKey::for_name(&format!("file.{suffix}"), false, 24., 1.);
        for name in ["busy1", "busy2"] {
            broker.lookup(key(name), None);
        }
        for _ in 0..2 {
            observed.recv_timeout(Duration::from_secs(1)).unwrap();
        }
        broker.prioritize(1, vec![key("old"), key("shared")], true);
        broker.lookup(key("shared"), None);
        broker.lookup(key("other"), Some(2));
        broker.prioritize(1, vec![key("current"), key("old")], true);
        assert_eq!(
            broker.shared.state.lock().unwrap().queue.front().unwrap().key,
            key("current")
        );
        broker.prioritize(1, vec![key("current")], true);

        let state = broker.shared.state.lock().unwrap();
        assert_eq!(state.viewport_discarded, 1);
        assert_eq!(state.queue.iter().map(|task| task.key.extension.as_str()).collect::<Vec<_>>(),
            ["current", "shared", "other"]);
        assert!(!state.pending.contains(&(state.generation, key("old"))));
        drop(state);
        broker.stop();
        assert!(broker.wait_stopped(Duration::from_secs(2)));
    }

    #[test]
    fn fixture_cache_enforces_byte_and_entry_budgets() {
        let mut state = State::default();
        for index in 0..300 {
            state.put(
                IconKey::for_name(&format!("f.e{index}"), false, 256., 1.),
                Some(fixture(256)),
            );
        }
        assert!(state.bytes <= BYTES);
        assert!(state.entries.len() <= ENTRIES);
        for index in 0..300 {
            state.put(IconKey::for_name(&format!("f.bad{index}"), false, 16., 1.), None);
        }
        assert!(state.bytes <= BYTES);
        assert!(state.entries.len() <= ENTRIES);
    }
    #[test]
    fn fixture_coalesces_duplicate_demands_and_discards_old_generation() {
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = calls.clone();
        let (entered_tx, entered_rx) = mpsc::sync_channel(1);
        let (release_tx, release_rx) = mpsc::sync_channel(1);
        let release = Mutex::new(release_rx);
        let broker = test_broker(move |key,_cancel| {
            counted.fetch_add(1, Ordering::Relaxed);
            let _ = entered_tx.send(());
            let _ = release.lock().unwrap().recv_timeout(Duration::from_secs(1));
            Some(fixture(key.pixels))
        });
        let key = IconKey::for_name("f.pdf", false, 16., 1.);
        assert!(matches!(broker.lookup(key.clone(), None), Lookup::Pending));
        entered_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        for _ in 0..100 {
            assert!(matches!(broker.lookup(key.clone(), None), Lookup::Pending));
        }
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        broker.invalidate();
        release_tx.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(1);
        while broker.shared.state.lock().unwrap().revision < 2 && Instant::now() < deadline {
            std::thread::yield_now();
        }
        assert!(broker.shared.state.lock().unwrap().entries.is_empty());
    }

    #[test]
    fn shutdown_cancels_active_extractors_and_never_runs_queued_demands() {
        let calls=Arc::new(AtomicUsize::new(0));let counted=calls.clone();let observed=Arc::new(AtomicUsize::new(0));let cancelled=observed.clone();let (tx,rx)=mpsc::sync_channel(2);
        let broker=test_broker(move|_,cancel| {
            counted.fetch_add(1,Ordering::AcqRel);tx.send(()).unwrap();
            let deadline=Instant::now()+Duration::from_secs(1);
            while !cancel.is_cancelled()&&Instant::now()<deadline{std::thread::yield_now();}
            if cancel.is_cancelled(){cancelled.fetch_add(1,Ordering::AcqRel);}None
        });
        for name in ["f.a","f.b"]{assert!(matches!(broker.lookup(IconKey::for_name(name,false,16.,1.), None),Lookup::Pending));}
        for _ in 0..2{rx.recv_timeout(Duration::from_secs(1)).unwrap();}
        for index in 0..10{assert!(matches!(broker.lookup(IconKey::for_name(&format!("f.queue{index}"),false,16.,1.), None),Lookup::Pending));}
        broker.begin_shutdown();assert!(matches!(broker.lookup(IconKey::for_name("f.new",false,16.,1.), None),Lookup::Fallback));
        broker.stop();assert!(broker.wait_stopped(Duration::from_secs(1)));assert_eq!(calls.load(Ordering::Acquire),2);assert_eq!(observed.load(Ordering::Acquire),2);
        let s=broker.shared.state.lock().unwrap();assert_eq!(s.active,0);assert!(s.pending.is_empty()&&s.queue.is_empty()&&s.entries.is_empty());
    }
    #[test]
    fn negative_cache_retries_after_expiry_and_shutdown_can_resume() {
        let calls=Arc::new(AtomicUsize::new(0));let counted=calls.clone();
        let broker=test_broker(move|_,_|{counted.fetch_add(1,Ordering::AcqRel);None});
        let key=IconKey::for_name("f.unknown",false,16.,1.);assert!(matches!(broker.lookup(key.clone(), None),Lookup::Pending));
        let deadline=Instant::now()+Duration::from_secs(1);
        while broker.shared.state.lock().unwrap().entries.is_empty()&&Instant::now()<deadline{std::thread::yield_now();}
        assert!(matches!(broker.lookup(key.clone(), None),Lookup::Fallback));assert_eq!(calls.load(Ordering::Acquire),1);
        broker.shared.state.lock().unwrap().entries.get_mut(&key).unwrap().expires=Instant::now()-Duration::from_millis(1);
        assert!(matches!(broker.lookup(key, None),Lookup::Pending));
        let deadline=Instant::now()+Duration::from_secs(1);while calls.load(Ordering::Acquire)<2&&Instant::now()<deadline{std::thread::yield_now();}
        assert_eq!(calls.load(Ordering::Acquire),2);broker.begin_shutdown();assert!(!broker.available());broker.resume();assert!(broker.available());broker.stop();assert!(broker.wait_stopped(Duration::from_secs(1)));
    }
}
