use super::*;
use fm_contracts::{EntryDetails, Lane, LocatedFile};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

#[test]
fn thumbnail_workers_start_on_demand_and_restart_after_idle() {
    let service = Service::with_idle(Fake::new(), None, Duration::from_millis(25)).unwrap();
    let receiver = service.receiver(1).unwrap();
    assert_eq!(service.0.shared.state.lock().unwrap().workers, [false, false]);

    for (id, extension) in [(100, "png"), (101, "mp4"), (102, "png"), (103, "mp4")] {
        let mut request = request(id, id);
        request.entry.file.path.set_extension(extension);
        assert!(service.submit(vec![request], &[]).is_empty());
        assert!(matches!(receive(&receiver), Event::Image { pixels: Some(_), .. }));

        let deadline = Instant::now() + Duration::from_secs(2);
        while service.0.shared.state.lock().unwrap().workers.iter().any(|running| *running)
            && Instant::now() < deadline
        {
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(service.0.shared.state.lock().unwrap().workers, [false, false]);
    }
}

#[test]
fn a_prefetched_thumbnail_entering_view_moves_ahead_of_new_speculative_work() {
    let fake = Fake::new();
    fake.block.store(true, Ordering::Release);
    let (service, _receiver) = setup(fake.clone());
    assert!(service.submit(vec![request(1, 1)], &[]).is_empty());
    let deadline = Instant::now() + Duration::from_secs(2);
    while !fake.started.load(Ordering::Acquire) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
    assert!(fake.started.load(Ordering::Acquire));

    let pending = request(2, 2);
    assert!(service.submit(vec![pending.clone()], &[]).is_empty());
    assert!(service.submit_prioritized(vec![request(3, 3)], &[], &[pending.token]).is_empty());
    let state = service.0.shared.state.lock().unwrap();
    assert_eq!(state.queue.front().copied(), Some(pending.token));
}

#[test]
fn lifecycle_partial_discovery_publishes_one_stable_manifest() {
    let backend=paged(8,false);
    let service=Service::start(Arc::new(backend.clone())).unwrap();
    let rx=service.receiver(1).unwrap();
    service.submit(vec![folder_request(20,1)],&[]);
    assert!(matches!(receive(&rx),Event::Manifest{candidates,..} if candidates.len()==3));
    for _ in 0..3 { assert!(matches!(receive(&rx),Event::Image{pixels:Some(_),..})); }
    assert!(rx.recv_timeout(Duration::from_millis(30)).is_none(),"no growth invalidation/reopening");
    assert_eq!(backend.begins.load(Ordering::Acquire),1);
    assert_eq!(backend.steps.load(Ordering::Acquire),11);
}

struct InterruptedRead;
impl Backend for InterruptedRead {
    fn current(&self,_:&Entry)->io::Result<bool>{Ok(true)}
    fn discover(&self,e:&Entry,_:&Cancel)->io::Result<Vec<Entry>>{Ok(vec![e.clone()])}
    fn stamp(&self,_:&Entry)->io::Result<u128>{Ok(1)}
    fn decode(&self,_:&Entry,_:u32,cancel:&Cancel)->io::Result<Pixels>{
        // Simulate read-interlock child cancellation without changing the live
        // viewport request, filesystem, ACLs, or user data.
        cancel.cancel();
        Err(io::Error::new(io::ErrorKind::Interrupted,"read paused"))
    }
}
#[test]
fn lifecycle_child_read_interruption_settles_live_file_request() {
    let service=Service::start(Arc::new(InterruptedRead)).unwrap();
    let rx=service.receiver(1).unwrap();
    let req=request(700,1);
    service.submit(vec![req.clone()],&[]);
    let result=rx.recv_timeout(Duration::from_millis(150));
    assert!(!req.cancel.is_cancelled(),"child cancellation must not kill viewport");
    assert!(matches!(result,Some(Event::DiscoveryFailed{token}) if token==req.token),"live view must not stay Pending forever");
}

#[test]
fn lifecycle_folder_read_interruption_settles_published_slots() {
    struct InterruptedFolder(AtomicUsize);
    impl Backend for InterruptedFolder {
        fn current(&self,_:&Entry)->io::Result<bool>{Ok(true)}
        fn discover(&self,_:&Entry,_:&Cancel)->io::Result<Vec<Entry>>{
            Ok(vec![entry(801,false),entry(802,false),entry(803,false)])
        }
        fn stamp(&self,_:&Entry)->io::Result<u128>{Ok(1)}
        fn decode(&self,_:&Entry,edge:u32,cancel:&Cancel)->io::Result<Pixels>{
            if self.0.fetch_add(1,Ordering::AcqRel)==0 {
                Ok(Pixels{width:edge,height:edge,bgra:vec![42;edge as usize*edge as usize*4]})
            } else {
                cancel.cancel();
                Err(io::Error::new(io::ErrorKind::Interrupted,"read paused"))
            }
        }
    }
    let service=Service::start(Arc::new(InterruptedFolder(AtomicUsize::new(0)))).unwrap();
    let rx=service.receiver(1).unwrap();
    let req=folder_request(800,1);
    service.submit(vec![req.clone()],&[]);
    match receive(&rx) {
        Event::Manifest{candidates,..}=>{ assert_eq!(candidates.len(),3); },
        other=>panic!("expected manifest, got {other:?}"),
    }
    match receive(&rx) {
        Event::Image{candidate,pixels:Some(_),..}=>{
            assert_eq!(candidate.file.id.object,801);
        },
        other=>panic!("expected ready image, got {other:?}"),
    }
    let mut settled=vec![];
    for _ in 0..3 {
        match receive(&rx) {
            Event::Image{candidate,pixels:None,..}=>{
                settled.push(candidate.file.id.object);
            },
            other=>panic!("expected per-slot terminal, got {other:?}"),
        }
    }
    assert_eq!(settled,vec![801,802,803]);
    assert!(!req.cancel.is_cancelled());
    assert!(rx.recv_timeout(Duration::from_millis(20)).is_none());
}

fn entry(id: u64, dir: bool) -> Entry {
    Entry {
        details: EntryDetails::default(),
        file: LocatedFile {
            id: FileId {
                volume: 1,
                object: id,
            },
            path: PathBuf::from(format!(
                "E:/thumbnail-fixture/{}.{}",
                id,
                if dir { "folder" } else { "png" }
            )),
        },
        name: format!("{id}"),
        is_dir: dir,
        is_link: false,
        size: 40,
        modified_ms: 1,
    }
}
fn token(id: u64, sequence: u64) -> Token {
    Token {
        owner: 1,
        source_epoch: 1,
        sequence,
        ticket: Ticket {
            session: 1,
            lane: Lane::Directory,
            generation: 1,
        },
        revision: 1,
        query_generation: 1,
        index: id as usize,
        row: RowId(id as i64),
        physical_edge: 10,
    }
}
fn request(id: u64, seq: u64) -> Request {
    Request {
        token: token(id, seq),
        entry: entry(id, false),
        cancel: Cancel::default(),
        limits: Default::default(),
    }
}
struct Fake {
    decodes: AtomicUsize,
    block: AtomicBool,
    started: AtomicBool,
    error: AtomicBool,
    stale: AtomicBool,
    stamp: AtomicUsize,
}
impl Fake {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            decodes: AtomicUsize::new(0),
            block: AtomicBool::new(false),
            started: AtomicBool::new(false),
            error: AtomicBool::new(false),
            stale: AtomicBool::new(false),
            stamp: AtomicUsize::new(1),
        })
    }
}
impl Backend for Fake {
    fn current(&self, _: &Entry) -> io::Result<bool> {
        Ok(!self.stale.load(Ordering::Acquire))
    }
    fn discover(&self, e: &Entry, _: &Cancel) -> io::Result<Vec<Entry>> {
        Ok(vec![e.clone()])
    }
    fn stamp(&self, _: &Entry) -> io::Result<u128> {
        Ok(self.stamp.load(Ordering::Acquire) as u128)
    }
    fn decode(&self, _: &Entry, edge: u32, cancel: &Cancel) -> io::Result<Pixels> {
        self.decodes.fetch_add(1, Ordering::AcqRel);
        self.started.store(true, Ordering::Release);
        while self.block.load(Ordering::Acquire) && !cancel.is_cancelled() {
            thread::park_timeout(Duration::from_millis(1));
        }
        if self.error.load(Ordering::Acquire) {
            return Err(io::Error::other("damaged"));
        }
        Ok(Pixels {
            width: edge,
            height: edge,
            bgra: vec![42; edge as usize * edge as usize * 4],
        })
    }
}
fn setup(fake: Arc<Fake>) -> (Service, Receiver) {
    let service = Service::start(fake).unwrap();
    let receiver = service.receiver(1).unwrap();
    (service, receiver)
}
fn receive(receiver: &Receiver) -> Event {
    receiver
        .recv_timeout(Duration::from_secs(2))
        .expect("completion")
}
fn wait_started(fake: &Fake) {
    let end = Instant::now() + Duration::from_secs(2);
    while !fake.started.load(Ordering::Acquire) {
        assert!(Instant::now() < end);
        thread::park_timeout(Duration::from_millis(1));
    }
}
#[test]
fn duplicate_demand_and_cache_hit_decode_once() {
    let fake = Fake::new();
    let (service, rx) = setup(fake.clone());
    let req = request(1, 1);
    assert!(
        service
            .submit(vec![req.clone(), req.clone()], &[])
            .is_empty()
    );
    assert!(matches!(
        receive(&rx),
        Event::Image {
            pixels: Some(_),
            ..
        }
    ));
    assert!(service.submit(vec![req; MAX_PENDING + 20], &[]).is_empty());
    assert!(rx.recv_timeout(Duration::from_millis(20)).is_none());
    service.submit(vec![request(1, 2)], &[token(1, 1)]);
    assert!(matches!(
        receive(&rx),
        Event::Image {
            pixels: Some(_),
            ..
        }
    ));
    assert_eq!(fake.decodes.load(Ordering::Acquire), 1);
}
#[test]
fn cancellation_and_old_generation_cannot_publish() {
    let fake = Fake::new();
    fake.block.store(true, Ordering::Release);
    let (service, rx) = setup(fake.clone());
    service.submit(vec![request(1, 1)], &[]);
    wait_started(&fake);
    let mut next = request(1, 2);
    next.token.ticket.generation = 2;
    next.token.source_epoch = 2;
    service.submit(vec![next.clone()], &[token(1, 1)]);
    fake.block.store(false, Ordering::Release);
    assert_eq!(receive(&rx).token(), next.token);
    service.submit(vec![request(1, 1)], &[]);
    assert!(rx.recv_timeout(Duration::from_millis(20)).is_none());
    assert_eq!(fake.decodes.load(Ordering::Acquire), 2);
}
#[test]
fn damaged_and_changed_files_degrade_without_pixels() {
    let fake = Fake::new();
    fake.error.store(true, Ordering::Release);
    let (service, rx) = setup(fake.clone());
    service.submit(vec![request(1, 1)], &[]);
    assert!(matches!(receive(&rx), Event::Image { pixels: None, .. }));
    fake.stale.store(true, Ordering::Release);
    service.submit(vec![request(1, 2)], &[]);
    assert!(matches!(receive(&rx), Event::DiscoveryFailed { .. }));
    assert_eq!(service.stats().cache_bytes, 0);
}
#[test]
fn latest_visible_batch_skips_cancelled_middle_and_preserves_order() {
    let fake = Fake::new();
    fake.block.store(true, Ordering::Release);
    let (service, rx) = setup(fake.clone());
    service.submit(vec![request(1, 1)], &[]);
    wait_started(&fake);
    service.submit(vec![request(2, 2), request(3, 3)], &[]);
    service.submit(
        vec![request(4, 4), request(5, 5)],
        &[token(1, 1), token(2, 2), token(3, 3)],
    );
    fake.block.store(false, Ordering::Release);
    assert_eq!(receive(&rx).token(), token(4, 4));
    assert_eq!(receive(&rx).token(), token(5, 5));
    assert_eq!(fake.decodes.load(Ordering::Acquire), 3);
}
#[test]
fn dense_visible_video_page_is_not_cut_off_by_prefetch_limits() {
    let (service, rx) = setup(Fake::new());
    let batch: Vec<_> = (1..=300).map(|id| {
        let mut r = request(id, id);
        r.entry.file.path.set_extension("mp4");
        r
    }).collect();
    let visible: Vec<_> = batch.iter().map(|r| r.token).collect();
    let dropped = service.submit_prioritized(batch, &[], &visible);
    assert_eq!(dropped.len(), 0);
    for expected in &visible {
        assert!(matches!(receive(&rx), Event::Image { token, pixels: Some(_), .. } if token == *expected));
    }
    service.submit(Vec::new(), &visible);
    assert_eq!(service.stats().requests, 0);
}

#[test]
fn queue_and_event_pressure_remain_bounded_and_close_releases_resources() {
    let fake = Fake::new();
    fake.block.store(true, Ordering::Release);
    let (service, rx) = setup(fake.clone());
    service.submit(vec![request(1, 1)], &[]);
    wait_started(&fake);
    let rejected = service.submit((2..160).map(|i| request(i, i)).collect(), &[]);
    assert_eq!(rejected.len(), 158 - MAX_PENDING);
    assert!(service.stats().pending <= MAX_PENDING);
    fake.block.store(false, Ordering::Release);
    let end = Instant::now() + Duration::from_secs(2);
    while service.stats().events < MAX_EVENTS {
        assert!(Instant::now() < end);
        thread::park_timeout(Duration::from_millis(1));
    }
    assert_eq!(service.stats().events, MAX_EVENTS);
    service.close_owner(1);
    assert!(rx.is_closed());
    let stats = service.stats();
    assert_eq!(
        stats.requests + stats.pending + stats.events + stats.cache_bytes,
        0
    );
    drop(service);
    assert!(rx.recv_timeout(Duration::from_millis(10)).is_none());
}
#[test]
fn cached_submillisecond_change_and_watch_invalidation_redecode() {
    let fake = Fake::new();
    let (service, rx) = setup(fake.clone());
    service.submit(vec![request(1, 1)], &[]);
    receive(&rx);
    fake.stamp.store(2, Ordering::Release);
    service.submit(vec![request(1, 2)], &[]);
    receive(&rx);
    assert_eq!(fake.decodes.load(Ordering::Acquire), 2);
    assert_eq!(service.stats().cache_items, 1);
    let invalidated = service.invalidate_paths(&[entry(1, false).file.path]);
    assert_eq!(invalidated, vec![token(1, 2)]);
    assert_eq!(service.stats().cache_bytes, 0);
    service.submit(vec![request(1, 3)], &[]);
    receive(&rx);
    assert_eq!(fake.decodes.load(Ordering::Acquire), 3);
}
#[test]
fn byte_and_item_cache_limits_evict_oldest() {
    let mut state = State::default();
    for i in 0..40 {
        let pixels = Arc::new(Pixels {
            width: 500,
            height: 500,
            bgra: vec![0; 1_000_000],
        });
        let key = Key {
            id: FileId {
                volume: 1,
                object: i,
            },
            path: PathBuf::from(format!("{i}.png")),
            size: 1,
            modified_ms: 1,
            stamp: 1,
            edge: 500,
        };
        state.store(key, pixels);
        assert!(state.bytes <= CACHE_BYTES);
        assert!(state.cache.len() <= CACHE_ITEMS);
    }
    assert_eq!(state.cache.len(), CACHE_BYTES / 1_000_000);
    for i in 40..200 {
        let key = Key {
            id: FileId {
                volume: 1,
                object: i,
            },
            path: PathBuf::from(format!("{i}.png")),
            size: 1,
            modified_ms: 1,
            stamp: 1,
            edge: 1,
        };
        state.store(
            key,
            Arc::new(Pixels {
                width: 1,
                height: 1,
                bgra: vec![0; 4],
            }),
        );
    }
    assert_eq!(state.cache.len(), CACHE_ITEMS);
    assert!(state.bytes <= CACHE_BYTES);
}
#[test]
fn decoded_cache_expires_after_viewport_leases_end() {
    let now = Instant::now();
    let mut state = State::default();
    let request = request(1, 1);
    let token = request.token;
    state.store(
        Key {
            id: request.entry.file.id,
            path: request.entry.file.path.clone(),
            size: 1,
            modified_ms: 1,
            stamp: 1,
            edge: token.physical_edge,
        },
        Arc::new(Pixels { width: 1, height: 1, bgra: vec![0; 4] }),
    );
    state.active.insert(token, Work {
        request,
        candidates: Vec::new(),
        manifest_sent: false,
        nonempty_sent: false,
        folder_video: None,
        discovery_done: true,
    });

    assert!(state.take_idle_cache(now, true).is_none());
    assert!(state.take_idle_cache(now, false).is_none());
    state.remove(token);

    assert!(state.take_idle_cache(now, false).is_none());
    assert!(state.take_idle_cache(now + CACHE_IDLE_GRACE / 2, false).is_none());
    assert_eq!(state.bytes, 4);
    let retired = state.take_idle_cache(now + CACHE_IDLE_GRACE, false).unwrap();
    assert_eq!(retired.len(), 1);
    assert_eq!(state.bytes, 0);
    assert!(state.take_idle_cache(now + CACHE_IDLE_GRACE * 2, false).is_none());
}

#[test]
fn release_last_service_cancels_blocked_decode_and_disconnects_receiver() {
    let fake = Fake::new();
    fake.block.store(true, Ordering::Release);
    let (service, rx) = setup(fake.clone());
    service.submit(vec![request(1, 1)], &[]);
    wait_started(&fake);
    drop(service);
    assert!(rx.is_closed());
    assert!(rx.recv_timeout(Duration::from_millis(20)).is_none());
}
#[test]
fn pixels_reject_oversize_and_mismatched_lengths() {
    assert!(
        thumbnails::validate_pixels(
            &Pixels {
                width: 501,
                height: 1,
                bgra: vec![0; 2004]
            },
            500
        )
        .is_err()
    );
    assert!(
        thumbnails::validate_pixels(
            &Pixels {
                width: 1,
                height: 1,
                bgra: vec![0; 3]
            },
            1
        )
        .is_err()
    );
}

#[test]
fn change_during_decode_discards_pixels_and_cache() {
    let fake = Fake::new();
    fake.block.store(true, Ordering::Release);
    let (service, rx) = setup(fake.clone());
    service.submit(vec![request(1, 1)], &[]);
    wait_started(&fake);
    fake.stamp.store(2, Ordering::Release);
    fake.block.store(false, Ordering::Release);
    assert!(matches!(receive(&rx), Event::Invalidated { .. }));
    assert_eq!(service.stats().cache_bytes, 0);
}

#[test]
fn async_receiver_wakes_for_completion_and_owner_close() {
    struct WakeCount(AtomicUsize);
    impl std::task::Wake for WakeCount {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::AcqRel);
        }
    }
    let fake = Fake::new();
    fake.block.store(true, Ordering::Release);
    let (service, rx) = setup(fake.clone());
    let rx = Arc::new(rx);
    let wake = Arc::new(WakeCount(AtomicUsize::new(0)));
    let waker = Waker::from(wake.clone());
    let mut cx = Context::from_waker(&waker);
    let mut next = Box::pin(rx.next());
    assert!(next.as_mut().poll(&mut cx).is_pending());
    service.submit(vec![request(1, 1)], &[]);
    wait_started(&fake);
    fake.block.store(false, Ordering::Release);
    let end = Instant::now() + Duration::from_secs(2);
    while wake.0.load(Ordering::Acquire) == 0 {
        assert!(Instant::now() < end);
        thread::park_timeout(Duration::from_millis(1));
    }
    assert!(matches!(
        next.as_mut().poll(&mut cx),
        Poll::Ready(Some(Event::Image { .. }))
    ));
    let mut next = Box::pin(rx.next());
    assert!(next.as_mut().poll(&mut cx).is_pending());
    service.close_owner(1);
    assert!(wake.0.load(Ordering::Acquire) >= 2);
    assert!(matches!(next.as_mut().poll(&mut cx), Poll::Ready(None)));
}

struct Paged {
    begins: AtomicUsize,
    steps: AtomicUsize,
    max_retained: AtomicUsize,
    empty_slices: usize,
    full: bool,
    root_stamp: AtomicUsize,
}
struct Pages {
    backend: Arc<Paged>,
    step: usize,
    candidates: Vec<Entry>,
}
impl discovery::Scan for Pages {
    fn step(&mut self, cancel: &Cancel) -> io::Result<thumbnails::DiscoveryBatch> {
        if cancel.is_cancelled() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        self.step += 1;
        self.backend.steps.fetch_add(1, Ordering::AcqRel);
        if self.step > self.backend.empty_slices {
            let count = if self.backend.full {
                3
            } else {
                (self.step - self.backend.empty_slices).min(3)
            };
            self.candidates = (0..count).map(|i| entry(1000 + i as u64, false)).collect();
        }
        self.backend
            .max_retained
            .fetch_max(self.candidates.len(), Ordering::AcqRel);
        Ok(thumbnails::DiscoveryBatch {
            candidates: self.candidates.clone(),
            complete: self.candidates.len() == 3,
            scanned: self.step * 256,
            file_types: FolderFileTypes::default(),
            folder_video: None,
            occupancy: FolderOccupancy::Unknown, // this fixture supplies a media manifest only
        })
    }
}
impl Backend for Arc<Paged> {
    fn folder_stamp(&self, _: &Entry) -> io::Result<u128> {
        Ok(self.root_stamp.load(Ordering::Acquire) as u128)
    }
    fn current(&self, _: &Entry) -> io::Result<bool> {
        Ok(true)
    }
    fn discover(&self, e: &Entry, _: &Cancel) -> io::Result<Vec<Entry>> {
        Ok(vec![e.clone()])
    }
    fn begin_discovery(&self, _: &Entry, _: &Cancel) -> io::Result<Box<dyn discovery::Scan>> {
        self.begins.fetch_add(1, Ordering::AcqRel);
        Ok(Box::new(Pages {
            backend: self.clone(),
            step: 0,
            candidates: vec![],
        }))
    }
    fn stamp(&self, _: &Entry) -> io::Result<u128> {
        Ok(1)
    }
    fn decode(&self, _: &Entry, edge: u32, cancel: &Cancel) -> io::Result<Pixels> {
        if cancel.is_cancelled() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        Ok(Pixels {
            width: edge,
            height: edge,
            bgra: vec![7; edge as usize * edge as usize * 4],
        })
    }
}
fn paged(empty_slices: usize, full: bool) -> Arc<Paged> {
    Arc::new(Paged {
        begins: AtomicUsize::new(0),
        steps: AtomicUsize::new(0),
        max_retained: AtomicUsize::new(0),
        empty_slices,
        full,
        root_stamp: AtomicUsize::new(1),
    })
}
fn folder_request(id: u64, seq: u64) -> Request {
    let mut r = request(id, seq);
    r.entry = entry(id, true);
    r
}
#[test]
fn directory_after_2048_publishes_settled_cover_and_reuses_one_cursor() {
    let backend = paged(8, false);
    let service = Service::start(Arc::new(backend.clone())).unwrap();
    let rx = service.receiver(1).unwrap();
    let req = folder_request(20, 1);
    assert!(service.submit(vec![req.clone(),req],&[]).is_empty());
    assert!(matches!(receive(&rx),Event::Manifest {candidates,..} if candidates.len()==3));
    for _ in 0..3 {
        assert!(matches!(receive(&rx),Event::Image {pixels:Some(_),..}));
    }
    assert!(rx.recv_timeout(Duration::from_millis(20)).is_none());
    assert_eq!(backend.begins.load(Ordering::Acquire), 1);
    assert_eq!(backend.steps.load(Ordering::Acquire), 11);
    assert_eq!(backend.max_retained.load(Ordering::Acquire), 3);
    let stats = service.stats();
    assert!(stats.discovery_items <= discovery::ITEMS);
    assert!(stats.discovery_bytes <= discovery::BYTES);
    // A new scroll lease reuses the completed candidate snapshot without enumeration.
    service.submit(vec![folder_request(20, 4)], &[]);
    assert!(matches!(receive(&rx),Event::Manifest {candidates,..} if candidates.len()==3));
    for _ in 0..3 {
        receive(&rx);
    }
    assert_eq!(backend.begins.load(Ordering::Acquire), 1);
    assert_eq!(backend.steps.load(Ordering::Acquire), 11);
}
#[test]
fn discovery_cancellation_stops_background_work_and_latest_file_finishes() {
    let backend = paged(100_000, false);
    let service = Service::start(Arc::new(backend.clone())).unwrap();
    let rx = service.receiver(1).unwrap();
    let old = folder_request(20, 1);
    service.submit(vec![old.clone(), old.clone()], &[]);
    let end = Instant::now() + Duration::from_secs(2);
    while backend.steps.load(Ordering::Acquire) < 2 {
        assert!(Instant::now() < end);
        thread::park_timeout(Duration::from_millis(1));
    }
    let file = request(21, 2);
    service.submit(vec![file.clone()], &[old.token]);
    assert_eq!(receive(&rx).token(), file.token);
    let steps = backend.steps.load(Ordering::Acquire);
    thread::park_timeout(Duration::from_millis(20));
    assert_eq!(backend.steps.load(Ordering::Acquire), steps);
    assert_eq!(backend.begins.load(Ordering::Acquire), 1);
    assert!(service.stats().pending <= MAX_PENDING);
    service.close_owner(1);
    let end = Instant::now() + Duration::from_secs(2);
    while service.stats().discovery_cursors != 0 {
        assert!(Instant::now() < end);
        thread::park_timeout(Duration::from_millis(1));
    }
    assert_eq!(service.stats().discovery_items, 0);
}
#[test]
fn discovery_snapshot_item_byte_and_open_cursor_limits() {
    let complete = paged(0, true);
    let mut store = discovery::Store::default();
    for i in 1..=200 {
        let req = folder_request(i, i);
        let work = Work {
            request: req,
            candidates: vec![],
            manifest_sent: false,
            nonempty_sent: false,
            folder_video: None,
            discovery_done: false,
        };
        let batch = store
            .next(&complete, &work, &[], &Cancel::default())
            .unwrap()
            .unwrap();
        assert!(batch.complete);
        let stats = store.stats();
        assert!(stats.0 <= discovery::ITEMS);
        assert!(stats.1 <= discovery::BYTES);
        assert!(stats.2 <= discovery::CURSORS);
    }
    assert_eq!(store.stats().0, discovery::ITEMS);
    for i in 201..=220 {
        let mut req = folder_request(i, i);
        req.entry.name = "x".repeat(64 * 1024);
        let work = Work {
            request: req,
            candidates: vec![],
            manifest_sent: false,
            nonempty_sent: false,
            folder_video: None,
            discovery_done: false,
        };
        store
            .next(&complete, &work, &[], &Cancel::default())
            .unwrap();
        assert!(store.stats().1 <= discovery::BYTES);
    }
    assert!(
        store.stats().0 < discovery::ITEMS,
        "metadata byte pressure must evict before item cap"
    );
    let incomplete = paged(100_000, false);
    let mut store = discovery::Store::default();
    let mut live = vec![];
    for i in 1..=40 {
        let req = folder_request(i, i);
        live.push((req.token, req.entry.clone()));
        let work = Work {
            request: req,
            candidates: vec![],
            manifest_sent: false,
            nonempty_sent: false,
            folder_video: None,
            discovery_done: false,
        };
        store
            .next(&incomplete, &work, &live, &Cancel::default())
            .unwrap();
        assert!(store.stats().2 <= discovery::CURSORS);
    }
    assert_eq!(store.stats().2, discovery::CURSORS);
    assert_eq!(
        incomplete.begins.load(Ordering::Acquire),
        discovery::CURSORS
    );
    store.maintain(&HashSet::new(), 0);
    assert_eq!(store.stats(), (0, 0, 0));
}

#[test]
fn candidate_cache_reopens_for_submillisecond_root_changes() {
    let backend = paged(0, true);
    let mut store = discovery::Store::default();
    let work = Work {
        request: folder_request(20, 1),
        candidates: vec![],
        manifest_sent: false,
        nonempty_sent: false,
            folder_video: None,
        discovery_done: false,
    };
    store
        .next(&backend, &work, &[], &Cancel::default())
        .unwrap();
    store
        .next(&backend, &work, &[], &Cancel::default())
        .unwrap();
    assert_eq!(backend.begins.load(Ordering::Acquire), 1);
    backend.root_stamp.store(2, Ordering::Release);
    store
        .next(&backend, &work, &[], &Cancel::default())
        .unwrap();
    assert_eq!(backend.begins.load(Ordering::Acquire), 2);
    assert_eq!(store.stats().0, 1);
}

#[test]
fn metadata_pressure_defers_new_scans_without_restarting_active_progress() {
    let backend = paged(3, true);
    let mut store = discovery::Store::default();
    let mut live = vec![];
    let mut works = vec![];
    for i in 1..=10 {
        let mut req = folder_request(i, i);
        req.entry.file.path = PathBuf::from(format!("E:/{}/{i}", "node/".repeat(3000)));
        live.push((req.token, req.entry.clone()));
        works.push(Work {
            request: req,
            candidates: vec![],
            manifest_sent: false,
            nonempty_sent: false,
            folder_video: None,
            discovery_done: false,
        });
    }
    let mut admitted = 0;
    for work in &works {
        if store
            .next(&backend, work, &live, &Cancel::default())
            .unwrap()
            .is_some()
        {
            admitted += 1;
        }
        assert!(store.stats().1 <= discovery::BYTES);
    }
    assert!(admitted > 0 && admitted < works.len());
    assert_eq!(backend.begins.load(Ordering::Acquire), admitted);
    for _ in 0..3 {
        store
            .next(&backend, &works[0], &live, &Cancel::default())
            .unwrap()
            .unwrap();
    }
    assert_eq!(
        backend.begins.load(Ordering::Acquire),
        admitted,
        "an active cursor must retain its position under pressure"
    );
    assert!(
        store
            .next(&backend, &works[admitted], &live, &Cancel::default())
            .unwrap()
            .is_some()
    );
    assert_eq!(backend.begins.load(Ordering::Acquire), admitted + 1);
}

#[test]
fn standalone_video_reaches_thumbnail_decoder() {
    struct VideoCover;
    impl Backend for VideoCover {
        fn current(&self, _: &Entry) -> io::Result<bool> { Ok(true) }
        fn stamp(&self, _: &Entry) -> io::Result<u128> { Ok(1) }
        fn discover(&self, _: &Entry, _: &Cancel) -> io::Result<Vec<Entry>> {
            let mut clip = entry(80, false);
            clip.file.path.set_extension("mp4");
            clip.name = "owned-video.mp4".into();
            Ok(vec![clip])
        }
        fn decode(&self, clip: &Entry, edge: u32, _: &Cancel) -> io::Result<Pixels> {
            assert!(thumbnails::is_video(&clip.file.path));
            Ok(Pixels { width: edge, height: edge, bgra: vec![42; edge as usize * edge as usize * 4] })
        }
    }
    let service = Service::start(Arc::new(VideoCover)).unwrap();
    let rx = service.receiver(1).unwrap();
    let mut req = request(20, 1);
    req.entry.file.path.set_extension("mp4");
    assert!(service.submit(vec![req.clone()], &[]).is_empty());
    assert!(matches!(receive(&rx), Event::Image {token, pixels: Some(_), ..} if token == req.token));
}

#[test]
fn a_busy_video_decoder_does_not_delay_photo_requests() {
    struct BusyVideo(std::sync::mpsc::SyncSender<()>);
    impl Backend for BusyVideo {
        fn current(&self, _: &Entry) -> io::Result<bool> { Ok(true) }
        fn stamp(&self, _: &Entry) -> io::Result<u128> { Ok(1) }
        fn discover(&self, entry: &Entry, _: &Cancel) -> io::Result<Vec<Entry>> {
            Ok(vec![entry.clone()])
        }
        fn decode(&self, entry: &Entry, edge: u32, cancel: &Cancel) -> io::Result<Pixels> {
            if thumbnails::is_video(&entry.file.path) {
                let _ = self.0.send(());
                while !cancel.is_cancelled() {
                    thread::park_timeout(Duration::from_millis(1));
                }
                return Err(io::ErrorKind::Interrupted.into());
            }
            Ok(Pixels { width: edge, height: edge, bgra: vec![42; edge as usize * edge as usize * 4] })
        }
    }
    let (started, video_running) = std::sync::mpsc::sync_channel(1);
    let service = Service::start(Arc::new(BusyVideo(started))).unwrap();
    let rx = service.receiver(1).unwrap();
    let mut video = request(100, 1);
    video.entry.file.path.set_extension("mp4");
    let photo = request(101, 2);
    assert!(service.submit(vec![video.clone()], &[]).is_empty());
    video_running.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(service.submit(vec![photo.clone()], &[]).is_empty());
    assert!(matches!(receive(&rx), Event::Image { token, pixels: Some(_), .. } if token == photo.token));
    service.submit(vec![], &[video.token]);
}

#[test]
fn cross_owner_admission_returns_evicted_owner_without_cancelling_its_view_lease() {
    let fake = Fake::new();
    fake.block.store(true, Ordering::Release);
    let (service, old_rx) = setup(fake.clone());
    let new_rx = service.receiver(2).unwrap();
    assert!(service.submit(vec![request(1, 1)], &[]).is_empty());
    wait_started(&fake);
    let queued: Vec<_> = (2..2 + MAX_PENDING as u64).map(|i| request(i, i)).collect();
    let victim = queued.last().unwrap().clone();
    assert!(service.submit(queued, &[]).is_empty());
    assert_eq!(service.stats().pending, MAX_PENDING);
    let child = service.0.shared.state.lock().unwrap()
        .active[&victim.token].request.cancel.clone();
    let mut fresh = request(1000, 1);
    fresh.token.owner = 2;
    let returned = service.submit(vec![fresh.clone()], &[]);
    assert_eq!(returned, vec![victim.token]);
    assert_eq!(returned[0].owner, 1, "failure belongs to the evicted owner");
    assert!(child.is_cancelled(), "evicted service work is cancelled");
    assert!(!victim.cancel.is_cancelled(), "host must settle the still-live view lease");
    {
        let state = service.0.shared.state.lock().unwrap();
        assert!(!state.active.contains_key(&victim.token));
        assert!(!state.queue.contains(&victim.token));
        assert!(!state.events.iter().any(|e| e.token() == victim.token));
        assert!(state.live(fresh.token), "new owner token is not a failed admission");
    }
    assert_eq!(service.stats().pending, MAX_PENDING);
    service.close_owner(1);
    assert!(old_rx.is_closed());
    fake.block.store(false, Ordering::Release);
    assert!(matches!(receive(&new_rx), Event::Image { token, pixels: Some(_), .. }
        if token == fresh.token));
    service.close_owner(2);
    let stats = service.stats();
    assert_eq!(stats.requests + stats.pending + stats.events + stats.cache_bytes, 0);
    assert!(new_rx.is_closed());
}

#[test]
fn cold_folder_poster_follows_manifest_and_reuses_verified_frame() {
    struct Cover(Arc<Fake>);
    impl Backend for Cover {
        fn current(&self, entry:&Entry) -> io::Result<bool> { Native.current(entry) }
        fn discover(&self, entry:&Entry, cancel:&Cancel) -> io::Result<Vec<Entry>> { Native.discover(entry,cancel) }
        fn begin_discovery(&self, entry:&Entry, cancel:&Cancel) -> io::Result<Box<dyn discovery::Scan>> {
            Native.begin_discovery(entry, cancel)
        }
        fn stamp(&self, entry:&Entry) -> io::Result<u128> { Native.stamp(entry) }
        fn decode(&self, entry:&Entry, edge:u32, cancel:&Cancel) -> io::Result<Pixels> {
            assert!(thumbnails::is_video(&entry.file.path));
            assert_eq!(thread::current().name(), Some("view-video-thumbnails"));
            self.0.decode(entry, edge, cancel)
        }
    }
    let root = std::env::temp_dir().join(format!("cold-cover-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let video = root.join("fixture.mp4");
    std::fs::write(&video,b"one frame").unwrap();
    let fake = Fake::new();
    let service = Service::start(Arc::new(Cover(fake.clone()))).unwrap();
    let rx = service.receiver(1).unwrap();
    let make = |serial| {
        let mut req = folder_request(400,serial);
        req.entry = fm_platform_windows::inspect(&root).unwrap();
        req
    };
    let mut disabled = make(1);
    disabled.limits.videos = false;
    let mut too_large = make(2);
    too_large.limits.local_max_mib = 0;
    for req in [disabled, too_large] {
        assert!(service.submit(vec![req], &[]).is_empty());
        assert!(matches!(receive(&rx), Event::Manifest {folder_poster:None,..}));
        assert!(rx.recv_timeout(Duration::from_millis(30)).is_none());
    }
    assert_eq!(fake.decodes.load(Ordering::Acquire),0);
    assert!(service.submit(vec![make(3)], &[]).is_empty());
    assert!(matches!(receive(&rx), Event::Manifest {folder_poster:None,candidates,..} if candidates.is_empty()));
    assert!(matches!(receive(&rx), Event::FolderPoster {pixels:Some(_),..}));
    assert!(service.submit(vec![make(4)], &[]).is_empty());
    assert!(matches!(receive(&rx), Event::Manifest {folder_poster:Some(_),..}));
    assert_eq!(fake.decodes.load(Ordering::Acquire),1);
    std::fs::write(&video,b"changed video file").unwrap();
    fake.block.store(true, Ordering::Release);
    let pending = make(5);
    assert!(service.submit(vec![pending.clone()], &[]).is_empty());
    assert!(matches!(receive(&rx), Event::Manifest {folder_poster:None,..}));
    let deadline = Instant::now()+Duration::from_secs(2);
    while fake.decodes.load(Ordering::Acquire) < 2 && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(2));
    }
    pending.cancel.cancel();
    fake.block.store(false, Ordering::Release);
    assert_eq!(fake.decodes.load(Ordering::Acquire),2);
    assert!(rx.recv_timeout(Duration::from_millis(30)).is_none());
    std::fs::remove_file(video).unwrap();
    std::fs::remove_dir(root).unwrap();
}

#[test]
fn native_folder_occupancy_uses_one_early_fact_and_verified_final_manifest() {
    let root = std::env::temp_dir().join(format!("actor-occupancy-{}", std::process::id()));
    std::fs::create_dir_all(root.join("empty")).unwrap();
    std::fs::create_dir_all(root.join("text")).unwrap();
    for i in 0..(thumbnails::DISCOVERY_SLICE_ENTRIES + 16) {
        std::fs::write(root.join("text").join(format!("{i}.txt")), b"fixture").unwrap();
    }
    let service = Service::start(Arc::new(Native)).unwrap();
    let rx = service.receiver(1).unwrap();
    let make = |serial, name| {
        let mut req = folder_request(serial, serial);
        req.entry = fm_platform_windows::inspect(&root.join(name)).unwrap();
        req
    };
    let nonempty = make(301, "text");
    service.submit(vec![nonempty.clone()], &[]);
    assert!(matches!(receive(&rx), Event::FolderNonempty {token} if token == nonempty.token));
    assert!(matches!(receive(&rx), Event::Manifest {token, candidates, occupancy: FolderOccupancy::Nonempty, ..}
        if token == nonempty.token && candidates.is_empty()));
    let empty = make(302, "empty");
    service.submit(vec![empty.clone()], &[]);
    assert!(matches!(receive(&rx), Event::Manifest {token, candidates, occupancy: FolderOccupancy::Empty, ..}
        if token == empty.token && candidates.is_empty()));
    assert!(rx.recv_timeout(Duration::from_millis(20)).is_none());
}
