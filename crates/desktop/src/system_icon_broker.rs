//! Bounded asynchronous type-icon cache. UI calls only touch the bounded queue/cache.
use fm_contracts::Cancel;
use fm_platform_windows::system_icons::{IconKey, MAX_RESOURCE_BATCH};
use gpui::RenderImage;
use std::{collections::{HashMap,HashSet,VecDeque},future::poll_fn,
    sync::{Arc,Mutex,Condvar,atomic::{AtomicUsize,Ordering}},task::{Poll,Waker},time::{Duration,Instant}};
const QUEUE:usize=32;
const ENTRIES:usize=192;
const BYTES:usize=6*1024*1024;
const SUCCESS_TTL:Duration=super::cache::FRESH;
const FAILURE_TTL:Duration=Duration::from_secs(30);
pub(super) enum Lookup{Ready(Arc<RenderImage>),Pending,Fallback}
struct Cached{image:Option<Arc<RenderImage>>,bytes:usize,touched:u64,expires:Instant}
#[derive(Default)]
struct State{
    generation:u64,revision:u64,clock:u64,bytes:usize,entries:HashMap<IconKey,Cached>,
    retired:Vec<Arc<RenderImage>>,
    pending:HashSet<(u64,IconKey)>,queue:VecDeque<(u64,IconKey,Cancel)>,wake:Option<Waker>,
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
    fn clear_generation(&mut self){
        self.cancel.cancel();self.cancel=Cancel::default();self.generation=self.generation.wrapping_add(1);
        self.queue.clear();self.pending.clear();
        self.retired.extend(self.entries.drain().filter_map(|(_, entry)| entry.image));
        self.bytes=0;
        self.revision=self.revision.wrapping_add(1);
    }
}
type Extractor=Arc<dyn Fn(&[IconKey],&Cancel)->Option<Vec<Option<Arc<RenderImage>>>>+Send+Sync>;
type Restore=Arc<dyn Fn(&IconKey)->Option<(Arc<RenderImage>, Duration)>+Send+Sync>;
pub(super) struct Broker{state:Arc<Mutex<State>>,work:Arc<Condvar>,workers:Arc<AtomicUsize>}
impl Broker{
    pub(super) fn new(extract:Extractor, restore: Restore)->Arc<Self>{
        let broker=Arc::new(Self{state:Arc::new(Mutex::new(State::default())),work:Arc::new(Condvar::new()),workers:Arc::new(AtomicUsize::new(0))});
        for index in 0..2{
            let state=broker.state.clone();let work=broker.work.clone();let workers=broker.workers.clone();let extract=extract.clone();
            let restore = restore.clone();
            workers.fetch_add(1,Ordering::AcqRel);
            let started=std::thread::Builder::new().name(format!("fm-type-icon-{index}")).spawn(move||{
                struct Worker(Arc<AtomicUsize>);impl Drop for Worker{fn drop(&mut self){self.0.fetch_sub(1,Ordering::AcqRel);}}
                let _worker=Worker(workers);
                let mut batch_after = Instant::now();
                loop{
                    let (generation,keys,cancel,read_cache)={
                        let mut s=state.lock().unwrap();
                        while s.queue.is_empty()&&!s.stopped{s=work.wait(s).unwrap();}
                        if s.stopped{break;}
                        let (generation, first, cancel) = s.queue.pop_front().unwrap();
                        let read_cache = !first.is_resource() && !s.entries.contains_key(&first);
                        let batch = first.is_resource() && Instant::now() >= batch_after;
                        let mut keys = vec![first];
                        while batch && keys.len() < MAX_RESOURCE_BATCH
                            && s.queue.front().is_some_and(|(current, key, _)| *current == generation && key.is_resource())
                        {
                            keys.push(s.queue.pop_front().unwrap().1);
                        }
                        s.active += keys.len();
                        (generation, keys, cancel, read_cache)
                    };
                    if read_cache && !cancel.is_cancelled() && let Some((image, fresh_for)) = restore(&keys[0]) {
                        let ready = !fresh_for.is_zero();
                        let wake = {
                            let mut s = state.lock().unwrap();
                            if generation == s.generation && !s.closed && !s.stopped && !cancel.is_cancelled() {
                                s.put_for(keys[0].clone(), Some(image), fresh_for);
                                s.restored += 1;
                                if ready { s.pending.remove(&(generation, keys[0].clone())); }
                                s.revision = s.revision.wrapping_add(1);
                                s.wake.take()
                            } else { None }
                        };
                        if let Some(wake) = wake { wake.wake(); }
                        if ready {
                            state.lock().unwrap().active -= 1;
                            continue;
                        }
                    }
                    // Extraction and frame construction never hold the UI-visible lock.
                    let images=if cancel.is_cancelled(){None}else{
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(||extract(&keys,&cancel))).unwrap_or(None)
                    };
                    let retry_singly = keys.len() > 1 && images.as_ref().is_none_or(|images| images.len() != keys.len());
                    if retry_singly { batch_after = Instant::now() + Duration::from_secs(2); }
                    let wake = {
                        let mut s = state.lock().unwrap();
                        s.active -= keys.len();
                        let mut images = images.into_iter().flatten();
                        for key in keys {
                            s.pending.remove(&(generation, key.clone()));
                            if generation == s.generation && !s.closed && !s.stopped && !cancel.is_cancelled() {
                                if retry_singly { continue; } // A failed batch does not poison unrelated icon keys.
                                let image = images.next().flatten();
                                if image.is_some() { s.completed += 1; } else { s.failed += 1; }
                                s.put(key, image);
                            } else { s.discarded += 1; }
                        }
                        s.revision = s.revision.wrapping_add(1);
                        s.wake.take()
                    };
                    if let Some(wake)=wake{wake.wake();}
                }
            });
            if started.is_err(){broker.workers.fetch_sub(1,Ordering::AcqRel);}
        }
        broker
    }
    pub(super) fn available(&self)->bool{
        if self.workers.load(Ordering::Acquire)==0{return false;}
        let s=self.state.lock().unwrap();!s.closed&&!s.stopped
    }
    pub(super) fn lookup(&self,key:IconKey)->Lookup{
        if self.workers.load(Ordering::Acquire)==0{return Lookup::Fallback;}
        let mut s=self.state.lock().unwrap();if s.closed||s.stopped{return Lookup::Fallback;}
        s.clock=s.clock.wrapping_add(1);let clock=s.clock;
        let mut current = None;
        if let Some(entry)=s.entries.get_mut(&key){
            if entry.expires>Instant::now(){entry.touched=clock;return entry.image.clone().map(Lookup::Ready).unwrap_or(Lookup::Fallback);}
            if !key.is_resource() { current = entry.image.clone(); }
            if current.is_some() { entry.touched = clock; } else { s.remove(&key); }
        }
        let generation=s.generation;
        if s.pending.contains(&(generation,key.clone())) || s.pending.len()>=QUEUE {
            return current.map_or(Lookup::Pending, Lookup::Ready);
        }
        let cancel=s.cancel.clone();s.queue.push_back((generation,key.clone(),cancel));s.pending.insert((generation,key));
        self.work.notify_one();current.map_or(Lookup::Pending, Lookup::Ready)
    }
    /// Replace queued file work with the current paint demand. Running batches
    /// can finish into the bounded cache, and type-association icons keep their queue.
    pub(super) fn prioritize(&self, keys: Vec<IconKey>) {
        if self.workers.load(Ordering::Acquire) == 0 { return; }
        let mut s = self.state.lock().unwrap();
        if s.closed || s.stopped { return; }
        let generation = s.generation;
        let cancel = s.cancel.clone();
        let mut other = VecDeque::new();
        while let Some(request) = s.queue.pop_front() {
            if request.1.is_resource() { s.pending.remove(&(request.0, request.1)); }
            else { other.push_back(request); }
        }
        let now = Instant::now();
        for key in keys {
            if s.pending.len() >= QUEUE { break; }
            if s.entries.get(&key).is_some_and(|entry| entry.expires > now) { continue; }
            if s.pending.insert((generation, key.clone())) {
                s.queue.push_back((generation, key, cancel.clone()));
            }
        }
        s.queue.append(&mut other);
        if !s.queue.is_empty() { self.work.notify_all(); }
    }
    pub(super) fn invalidate(&self){self.reset(false,false);}
    pub(super) fn take_retired(&self) -> Vec<Arc<RenderImage>> {
        std::mem::take(&mut self.state.lock().unwrap().retired)
    }
    pub(super) fn begin_shutdown(&self){self.reset(true,false);}
    pub(super) fn resume(&self){
        let wake={let mut s=self.state.lock().unwrap();if s.stopped{return;}s.clear_generation();s.closed=false;s.wake.take()};
        if let Some(wake)=wake{wake.wake();}
    }
    pub(super) fn stop(&self){self.reset(true,true);}
    fn reset(&self,closed:bool,stopped:bool){
        let wake={let mut s=self.state.lock().unwrap();s.clear_generation();s.closed|=closed;s.stopped|=stopped;s.wake.take()};
        self.work.notify_all();if let Some(wake)=wake{wake.wake();}
    }
    pub(super) fn wait_stopped(&self,timeout:Duration)->bool{
        let deadline=Instant::now()+timeout;
        while self.workers.load(Ordering::Acquire)!=0&&Instant::now()<deadline{std::thread::park_timeout(Duration::from_millis(5));}
        self.workers.load(Ordering::Acquire)==0
    }
    pub(super) fn snapshot(&self)->serde_json::Value{
        let s=self.state.lock().unwrap();
        let keys:Vec<_>=s.entries.iter().filter(|(_,v)|v.image.is_some()).map(|(k,_)|serde_json::json!({"directory":k.directory,"extension":k.extension,"pixels":k.pixels})).collect();
        serde_json::json!({"generation":s.generation,"revision":s.revision,"entries":s.entries.len(),"bytes":s.bytes,
            "pending":s.pending.len(),"queued":s.queue.len(),"active":s.active,"workers":self.workers.load(Ordering::Acquire),
            "closed":s.closed,"stopped":s.stopped,"completed":s.completed,"restored":s.restored,"failed":s.failed,"discarded":s.discarded,"ready_keys":keys})
    }
    pub(super) async fn changed(&self,revision:u64)->u64{
        poll_fn(|cx|{let mut s=self.state.lock().unwrap();if s.revision!=revision{Poll::Ready(s.revision)}else{s.wake=Some(cx.waker().clone());Poll::Pending}}).await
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
        Broker::new(Arc::new(move |keys, cancel| Some(keys.iter().map(|key| extract(key, cancel)).collect())), Arc::new(|_| None))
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
        assert!(matches!(broker.lookup(key.clone()), Lookup::Pending));
        entered_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        for _ in 0..100 {
            assert!(matches!(broker.lookup(key.clone()), Lookup::Pending));
        }
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        broker.invalidate();
        release_tx.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(1);
        while broker.state.lock().unwrap().revision < 2 && Instant::now() < deadline {
            std::thread::yield_now();
        }
        assert!(broker.state.lock().unwrap().entries.is_empty());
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
        for name in ["f.a","f.b"]{assert!(matches!(broker.lookup(IconKey::for_name(name,false,16.,1.)),Lookup::Pending));}
        for _ in 0..2{rx.recv_timeout(Duration::from_secs(1)).unwrap();}
        for index in 0..10{assert!(matches!(broker.lookup(IconKey::for_name(&format!("f.queue{index}"),false,16.,1.)),Lookup::Pending));}
        broker.begin_shutdown();assert!(matches!(broker.lookup(IconKey::for_name("f.new",false,16.,1.)),Lookup::Fallback));
        broker.stop();assert!(broker.wait_stopped(Duration::from_secs(1)));assert_eq!(calls.load(Ordering::Acquire),2);assert_eq!(observed.load(Ordering::Acquire),2);
        let s=broker.state.lock().unwrap();assert_eq!(s.active,0);assert!(s.pending.is_empty()&&s.queue.is_empty()&&s.entries.is_empty());
    }
    #[test]
    fn negative_cache_retries_after_expiry_and_shutdown_can_resume() {
        let calls=Arc::new(AtomicUsize::new(0));let counted=calls.clone();
        let broker=test_broker(move|_,_|{counted.fetch_add(1,Ordering::AcqRel);None});
        let key=IconKey::for_name("f.unknown",false,16.,1.);assert!(matches!(broker.lookup(key.clone()),Lookup::Pending));
        let deadline=Instant::now()+Duration::from_secs(1);
        while broker.state.lock().unwrap().entries.is_empty()&&Instant::now()<deadline{std::thread::yield_now();}
        assert!(matches!(broker.lookup(key.clone()),Lookup::Fallback));assert_eq!(calls.load(Ordering::Acquire),1);
        broker.state.lock().unwrap().entries.get_mut(&key).unwrap().expires=Instant::now()-Duration::from_millis(1);
        assert!(matches!(broker.lookup(key),Lookup::Pending));
        let deadline=Instant::now()+Duration::from_secs(1);while calls.load(Ordering::Acquire)<2&&Instant::now()<deadline{std::thread::yield_now();}
        assert_eq!(calls.load(Ordering::Acquire),2);broker.begin_shutdown();assert!(!broker.available());broker.resume();assert!(broker.available());broker.stop();assert!(broker.wait_stopped(Duration::from_secs(1)));
    }
}
