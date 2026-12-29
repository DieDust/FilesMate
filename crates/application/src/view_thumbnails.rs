//! A separate, process-shared thumbnail actor. No GPUI types or interactive Preview lane.
pub use fm_preview::thumbnails::{Source, is_cad, is_image, is_video, source};
#[path = "view_thumbnail_discovery.rs"]
mod discovery;
#[path = "poster_stat.rs"]
mod poster_stat;
#[path = "view_thumbnail_cache.rs"]
mod disk_cache;
use fm_contracts::{Cancel, Entry, FileId, RowId, Ticket};
use fm_preview::{Pixels, thumbnails};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    future::Future,
    io,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{Arc, Condvar, Mutex, OnceLock, Weak, atomic::{AtomicBool, Ordering}},
    task::{Context, Poll, Waker},
    thread,
    time::{Duration, Instant},
};

pub const MAX_PENDING: usize = 128;
pub const MAX_REQUESTS: usize = 256;
pub const MAX_EVENTS: usize = 16;
pub const CACHE_BYTES: usize = 8 * 1024 * 1024;
pub const CACHE_ITEMS: usize = 96;
const WORKER_IDLE: Duration = Duration::from_secs(30);
const CACHE_IDLE_GRACE: Duration = Duration::from_secs(3);
static PERSIST_THUMBNAILS: AtomicBool = AtomicBool::new(true);

pub fn persist_thumbnails(enabled: bool) {
    if PERSIST_THUMBNAILS.swap(enabled, Ordering::AcqRel) != enabled
        && let Some(driver) = INSTANCE.get().and_then(|slot| slot.lock().ok()?.upgrade())
    {
        let shared = &driver.shared;
        let mut state = shared.state.lock().unwrap();
        // The photo worker also applies persistence changes when no view is decoding.
        state.disk_settings_changed = true;
        let _ = shared.start(&mut state, false);
        shared.changed.notify_all();
    }
}

/// Lossless mapping of the frozen view Token; all fields participate in identity checks.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct Token {
    pub owner: u64,
    pub source_epoch: u64,
    pub sequence: u64,
    pub ticket: Ticket,
    pub revision: u64,
    pub query_generation: u64,
    pub index: usize,
    pub row: RowId,
    pub physical_edge: u32,
}
#[derive(Clone)]
pub struct Request {
    pub token: Token,
    pub entry: Entry,
    pub cancel: Cancel,
    pub limits: fm_settings::view_preferences::ThumbnailPreferences,
}
pub use fm_preview::thumbnails::{FolderFileTypes, FolderOccupancy};

#[derive(Clone, Debug)]
pub enum Event {
    FolderNonempty { token: Token },
    Manifest {
        token: Token,
        candidates: Vec<Entry>,
        occupancy: FolderOccupancy,
        file_types: FolderFileTypes,
        folder_poster: Option<Arc<Pixels>>,
    },
    FolderPoster { token: Token, pixels: Option<Arc<Pixels>> },
    Image {
        token: Token,
        candidate: Entry,
        pixels: Option<Arc<Pixels>>,
    },
    DiscoveryFailed {
        token: Token,
    },
    Invalidated {
        token: Token,
    },
}
impl Event {
    pub fn token(&self) -> Token {
        match self {
            Self::FolderNonempty { token }
            | Self::Manifest { token, .. }
            | Self::FolderPoster { token, .. }
            | Self::Image { token, .. }
            | Self::DiscoveryFailed { token }
            | Self::Invalidated { token } => *token,
        }
    }
}
trait Backend: Send + Sync + 'static {
    fn permits_read(&self, _entry: &Entry, _limits: fm_settings::view_preferences::ThumbnailPreferences) -> bool {
        true
    }
    fn current(&self, entry: &Entry) -> io::Result<bool>;
    fn discover(&self, entry: &Entry, cancel: &Cancel) -> io::Result<Vec<Entry>>;
    fn folder_stamp(&self, entry: &Entry) -> io::Result<u128> {
        Ok(entry.modified_ms as u128)
    }
    fn begin_discovery(
        &self,
        entry: &Entry,
        cancel: &Cancel,
    ) -> io::Result<Box<dyn discovery::Scan>> {
        Ok(Box::new(discovery::Complete(self.discover(entry, cancel)?)))
    }
    fn stamp(&self, entry: &Entry) -> io::Result<u128>;
    fn decode(&self, entry: &Entry, edge: u32, cancel: &Cancel) -> io::Result<Pixels>;
}
struct Native;
impl Backend for Native {
    fn permits_read(&self, entry: &Entry, limits: fm_settings::view_preferences::ThumbnailPreferences) -> bool {
        if !thumbnails::can_read(entry) { return false; }
        let path = &entry.file.path;
        let network = fm_platform_windows::thumbnail_preview::network_volume(path);
        if entry.is_dir { return !network; }
        if !limits.permits_size(entry.size, network) { return false; }
        // Unknown extensions never trigger calls into arbitrary providers on remote shares.
        if network && thumbnails::source(path) == Some(Source::Registered) { return false; }
        thumbnails::supports_file(path)
    }
    fn folder_stamp(&self, entry: &Entry) -> io::Result<u128> {
        Ok(std::fs::metadata(&entry.file.path)?
            .modified()?
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos())
    }
    fn current(&self, entry: &Entry) -> io::Result<bool> {
        let current = fm_platform_windows::inspect(&entry.file.path)?;
        Ok(thumbnails::can_read(&current) && thumbnails::same_source(entry, &current))
    }
    fn discover(&self, entry: &Entry, cancel: &Cancel) -> io::Result<Vec<Entry>> {
        if cancel.is_cancelled() { return Err(io::Error::from(io::ErrorKind::Interrupted)); }
        if entry.is_dir { return thumbnails::discover(entry, cancel); }
        Ok((!entry.is_link && thumbnails::supports_file(&entry.file.path))
            .then(|| entry.clone()).into_iter().collect())
    }
    fn begin_discovery(
        &self,
        entry: &Entry,
        cancel: &Cancel,
    ) -> io::Result<Box<dyn discovery::Scan>> {
        Ok(Box::new(thumbnails::DiscoveryCursor::open(entry, cancel)?))
    }
    fn stamp(&self, entry: &Entry) -> io::Result<u128> {
        let source = fm_platform_windows::source_lease(&entry.file.path, false)?;
        if fm_platform_windows::identity(&source)? != entry.file.id {
            return Err(io::Error::other("thumbnail identity changed"));
        }
        let metadata = source.metadata()?;
        if metadata.len() != entry.size {
            return Err(io::Error::other("thumbnail size changed"));
        }
        Ok(metadata
            .modified()?
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos())
    }
    fn decode(&self, entry: &Entry, edge: u32, cancel: &Cancel) -> io::Result<Pixels> {
        thumbnails::read_observed(&entry.file, edge, cancel, &mut crate::observe_decoder)
    }
}
#[derive(Clone, Eq, PartialEq)]
struct Key {
    id: FileId,
    path: PathBuf,
    size: u64,
    modified_ms: u64,
    stamp: u128,
    edge: u32,
}
struct Cached {
    key: Key,
    pixels: Arc<Pixels>,
}
#[derive(Clone)]
struct Work {
    request: Request,
    candidates: Vec<Entry>,
    manifest_sent: bool,
    nonempty_sent: bool,
    folder_video: Option<(Key, PosterState)>,
    discovery_done: bool,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum PosterState { Pending, Requested, Shown }
#[derive(Default)]
struct State {
    closed: bool,
    workers: [bool; 2],
    disk_settings_changed: bool,
    owners: HashSet<u64>,
    active: HashMap<Token, Work>,
    visible: HashSet<Token>,
    queue: VecDeque<Token>,
    events: VecDeque<Event>,
    cache: VecDeque<Cached>,
    bytes: usize,
    idle_since: Option<Instant>,
    wakers: HashMap<u64, Waker>,
    discovery_epoch: u64,
    discovery_stats: (usize, usize, usize),
}
impl State {
    fn live(&self, token: Token) -> bool {
        !self.closed
            && self
                .active
                .get(&token)
                .is_some_and(|w| !w.request.cancel.is_cancelled())
    }
    fn remove(&mut self, token: Token) {
        self.visible.remove(&token);
        if let Some(work) = self.active.remove(&token) {
            work.request.cancel.cancel();
        }
        self.queue.retain(|t| *t != token);
        self.events.retain(|e| e.token() != token);
    }
    fn prune(&mut self) {
        let expired: Vec<_> = self
            .active
            .iter()
            .filter(|(_, w)| w.request.cancel.is_cancelled())
            .map(|(t, _)| *t)
            .collect();
        for token in expired {
            self.remove(token);
        }
    }
    fn cached(&mut self, key: &Key) -> Option<Arc<Pixels>> {
        let index = self.cache.iter().position(|c| c.key == *key)?;
        let cached = self.cache.remove(index)?;
        let pixels = cached.pixels.clone();
        self.cache.push_back(cached);
        Some(pixels)
    }
    fn cached_folder_poster(&mut self, wanted: &Key) -> Option<Arc<Pixels>> {
        let key = self.cache.iter().filter(|item| same_video_version(&item.key, wanted))
            .min_by_key(|item| (item.key.edge < wanted.edge, item.key.edge.abs_diff(wanted.edge)))?.key.clone();
        self.cached(&key)
    }
    fn store(&mut self, key: Key, pixels: Arc<Pixels>) {
        // Expire older content for the same file path, including sub-millisecond changes.
        self.evict(|old| old.id == key.id && old.path == key.path && old.stamp != key.stamp);
        let cost = pixels.bgra.len();
        if cost > CACHE_BYTES {
            return;
        }
        while self.bytes + cost > CACHE_BYTES || self.cache.len() >= CACHE_ITEMS {
            if let Some(old) = self.cache.pop_front() {
                self.bytes -= old.pixels.bgra.len();
            } else {
                break;
            }
        }
        self.bytes += cost;
        self.cache.push_back(Cached { key, pixels });
    }
    fn evict(&mut self, matches: impl Fn(&Key) -> bool) {
        self.cache.retain(|c| !matches(&c.key));
        self.bytes = self.cache.iter().map(|c| c.pixels.bgra.len()).sum();
    }
    fn take_idle_cache(&mut self, now: Instant, immediate: bool) -> Option<VecDeque<Cached>> {
        if !self.active.is_empty()
            || (!immediate && self.cache.is_empty() && self.discovery_stats == (0, 0, 0))
        {
            self.idle_since = None;
            return None;
        }
        let idle_since = *self.idle_since.get_or_insert(now);
        if !immediate && now.saturating_duration_since(idle_since) < CACHE_IDLE_GRACE {
            return None;
        }
        self.idle_since = None;
        self.bytes = 0;
        Some(std::mem::take(&mut self.cache))
    }
}
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    disk: Mutex<DiskState>,
    backend: Arc<dyn Backend>,
    worker_idle: Duration,
}
struct DiskState {
    root: Option<PathBuf>,
    enabled: Option<bool>,
    cache: Option<disk_cache::Cache>,
}

impl DiskState {
    fn release_page_cache(&self) {
        if let Some(cache) = self.cache.as_ref() {
            cache.release_page_cache();
        }
    }
}

impl Shared {
    fn start(self: &Arc<Self>, state: &mut State, video: bool) -> io::Result<()> {
        let slot = usize::from(video);
        if state.closed || state.workers[slot] {
            return Ok(());
        }
        let name = if video { "view-video-thumbnails" } else { "view-photo-thumbnails" };
        let shared = self.clone();
        thread::Builder::new().name(name.into()).spawn(move || run(shared, video))?;
        state.workers[slot] = true;
        Ok(())
    }

    fn maintain_disk(&self) {
        let enabled = PERSIST_THUMBNAILS.load(Ordering::Acquire);
        let mut disk = self.disk.lock().unwrap();
        if disk.enabled == Some(enabled) { return; }
        disk.enabled = Some(enabled);
        disk.cache = None;
        if let Some(root) = &disk.root {
            if enabled { disk.cache = disk_cache::Cache::open(root).ok(); }
            else { let _ = disk_cache::remove(root); }
        }
    }
}
struct Driver {
    shared: Arc<Shared>,
}
static INSTANCE: OnceLock<Mutex<Weak<Driver>>> = OnceLock::new();
impl Drop for Driver {
    fn drop(&mut self) {
        let mut state = self.shared.state.lock().unwrap();
        state.closed = true;
        let tokens: Vec<_> = state.active.keys().copied().collect();
        for token in tokens {
            state.remove(token);
        }
        state.cache.clear();
        state.bytes = 0;
        let wakers: Vec<_> = state.wakers.drain().map(|(_, w)| w).collect();
        drop(state);
        self.shared.changed.notify_all();
        for waker in wakers {
            waker.wake();
        }
        // No join on the UI thread. Cancellation kills and reaps the owned decoder child.
    }
}
#[derive(Clone)]
pub struct Service(Arc<Driver>);
pub struct Receiver {
    shared: Arc<Shared>,
    owner: u64,
}
pub struct Next(Arc<Receiver>);
#[derive(Clone, Copy, Debug)]
pub struct Stats {
    pub requests: usize,
    pub pending: usize,
    pub events: usize,
    pub cache_items: usize,
    pub cache_bytes: usize,
    pub discovery_items: usize,
    pub discovery_bytes: usize,
    pub discovery_cursors: usize,
}
impl Service {
    pub fn shared() -> io::Result<Self> {
        let mut instance = INSTANCE
            .get_or_init(|| Mutex::new(Weak::new()))
            .lock()
            .unwrap();
        if let Some(driver) = instance.upgrade() {
            return Ok(Self(driver));
        }
        let service = Self::start_worker(Arc::new(Native), crate::data_paths::configured_directory())?;
        *instance = Arc::downgrade(&service.0);
        Ok(service)
    }
    /// Release decoded pixels once view demand has been cancelled. The disk cache
    /// remains available to refill the next visible view.
    pub fn release_idle_cache() {
        let Some(driver) = INSTANCE.get().and_then(|slot| slot.lock().ok()?.upgrade()) else { return; };
        let retired = {
            let mut state = driver.shared.state.lock().unwrap();
            state.prune();
            state.take_idle_cache(Instant::now(), true)
        };
        if let Some(retired) = retired {
            drop(retired);
            if let Ok(disk) = driver.shared.disk.try_lock() {
                disk.release_page_cache();
            }
        }
    }
    #[cfg(test)]
    fn start(backend: Arc<dyn Backend>) -> io::Result<Self> {
        Self::start_worker(backend, None)
    }
    fn start_worker(backend: Arc<dyn Backend>, cache_root: Option<PathBuf>) -> io::Result<Self> {
        Self::with_idle(backend, cache_root, WORKER_IDLE)
    }

    fn with_idle(backend: Arc<dyn Backend>, cache_root: Option<PathBuf>, worker_idle: Duration) -> io::Result<Self> {
        let shared = Arc::new(Shared {
            state: Mutex::new(State::default()),
            changed: Condvar::new(),
            disk: Mutex::new(DiskState { root: cache_root, enabled: None, cache: None }),
            backend,
            worker_idle,
        });
        if !PERSIST_THUMBNAILS.load(Ordering::Acquire) {
            shared.start(&mut shared.state.lock().unwrap(), false)?;
        }
        Ok(Self(Arc::new(Driver { shared })))
    }
    pub fn receiver(&self, owner: u64) -> io::Result<Receiver> {
        let mut state = self.0.shared.state.lock().unwrap();
        if state.owners.len() >= fm_contracts::DIRECTORY_PANELS {
            return Err(io::Error::other("thumbnail owner budget exceeded"));
        }
        if !state.owners.insert(owner) {
            return Err(io::Error::other("thumbnail owner already attached"));
        }
        Ok(Receiver {
            shared: self.0.shared.clone(),
            owner,
        })
    }
    /// Nonblocking admission. Caller must fail returned tokens through the view receiver.
    /// `start` is ordered nearest-visible first; this batch takes precedence over old queued work.
    pub fn submit(&self, start: Vec<Request>, cancel: &[Token]) -> Vec<Token> {
        self.submit_prioritized(start, cancel, &[])
    }

    /// Promote visible leases even when they were queued as nearby work in an earlier frame.
    pub fn submit_prioritized(&self, start: Vec<Request>, cancel: &[Token], visible: &[Token]) -> Vec<Token> {
        let shared = &self.0.shared;
        let mut state = shared.state.lock().unwrap();
        for token in cancel {
            state.remove(*token);
        }
        state.prune();
        // Reserve one lease per on-screen row, independently for each live
        // pane. Only metadata is queued; pixel delivery still uses MAX_EVENTS.
        if let Some(first) = visible.first().filter(|t| state.owners.contains(&t.owner)) {
            state.visible.retain(|t| t.owner != first.owner);
            let rows = fm_contracts::DIRECTORY_PAGE * fm_contracts::DIRECTORY_UI_PAGES;
            state.visible.extend(visible.iter().filter(|t| t.owner == first.owner).take(rows));
        }
        let pending_limit = MAX_PENDING + state.visible.len();
        let request_limit = MAX_REQUESTS + state.visible.len();
        let mut failed = vec![];
        let mut admitted = vec![];
        for mut request in start {
            let token = request.token;
            if request.cancel.is_cancelled() {
                continue;
            }
            if state.closed
                || request.entry.is_link
                || !(1..=500).contains(&token.physical_edge)
                || !state.owners.contains(&token.owner)
            {
                failed.push(token);
                continue;
            }
            if state.active.contains_key(&token) {
                continue;
            }
            if admitted.len() >= pending_limit {
                failed.push(token);
                continue;
            }
            let previous = state
                .active
                .keys()
                .find(|t| t.owner == token.owner && t.row == token.row)
                .copied();
            if let Some(previous) = previous {
                if (previous.source_epoch, previous.sequence)
                    >= (token.source_epoch, token.sequence)
                {
                    continue;
                }
                state.remove(previous);
            }
            if state.queue.len() >= pending_limit
                && let Some(old) = state.queue.iter().rev().find(|t| !state.visible.contains(t)).copied()
            {
                state.remove(old);
                failed.push(old);
            }
            if state.active.len() >= request_limit {
                failed.push(token);
                continue;
            }
            request.cancel = request.cancel.child();
            state.active.insert(
                token,
                Work {
                    request,
                    candidates: vec![],
                    manifest_sent: false,
                    nonempty_sent: false,
                    folder_video: None,
                    discovery_done: false,
                },
            );
            let entry = &state.active[&token].request.entry;
            let video = !entry.is_dir && thumbnails::is_video(&entry.file.path);
            if shared.start(&mut state, video).is_err() {
                state.remove(token);
                failed.push(token);
                continue;
            }
            state.queue.push_front(token);
            admitted.push(token);
        }
        // Preserve caller's near-to-far order within the newest batch.
        state.queue.retain(|t| !admitted.contains(t));
        for token in admitted.into_iter().rev() {
            if state.active.contains_key(&token) {
                state.queue.push_front(token);
            }
        }
        if !state.visible.is_empty() {
            let State { visible, queue, active, .. } = &mut *state;
            visible.retain(|token| active.contains_key(token));
            queue.make_contiguous().sort_by_key(|token| !visible.contains(token));
        }
        if !state.active.is_empty() {
            state.idle_since = None;
        }
        shared.changed.notify_all();
        failed
    }
    pub fn close_owner(&self, owner: u64) {
        close_owner(&self.0.shared, owner);
    }
    /// Call for watched content changes. Folder covers also invalidate when a child changes.
    /// Returned tokens are delivered synchronously by the host, avoiding an unbounded control queue.
    pub fn invalidate_paths(&self, paths: &[PathBuf]) -> Vec<Token> {
        let shared = &self.0.shared;
        let mut state = shared.state.lock().unwrap();
        state.discovery_epoch = state.discovery_epoch.wrapping_add(1);
        let affected: Vec<_> = state
            .active
            .iter()
            .filter(|(_, w)| {
                paths.iter().any(|p| {
                    related(p, &w.request.entry.file.path)
                        || w.candidates.iter().any(|c| related(p, &c.file.path))
                })
            })
            .map(|(t, _)| *t)
            .collect();
        for token in &affected {
            state.remove(*token);
        }
        state.evict(|k| paths.iter().any(|p| related(p, &k.path)));
        shared.changed.notify_all();
        affected
    }
    pub fn stats(&self) -> Stats {
        let s = self.0.shared.state.lock().unwrap();
        Stats {
            requests: s.active.len(),
            pending: s.queue.len(),
            events: s.events.len(),
            cache_items: s.cache.len(),
            cache_bytes: s.bytes,
            discovery_items: s.discovery_stats.0,
            discovery_bytes: s.discovery_stats.1,
            discovery_cursors: s.discovery_stats.2,
        }
    }
}
fn related(a: &Path, b: &Path) -> bool {
    let a = fm_contracts::path_key(a);
    let b = fm_contracts::path_key(b);
    a == b
        || a.strip_prefix(&b).is_some_and(|s| s.starts_with("005c"))
        || b.strip_prefix(&a).is_some_and(|s| s.starts_with("005c"))
}
fn close_owner(shared: &Shared, owner: u64) {
    let mut state = shared.state.lock().unwrap();
    state.owners.remove(&owner);
    let tokens: Vec<_> = state
        .active
        .keys()
        .filter(|t| t.owner == owner)
        .copied()
        .collect();
    for token in tokens {
        state.remove(token);
    }
    if state.owners.is_empty() {
        state.cache.clear();
        state.bytes = 0;
    }
    let waker = state.wakers.remove(&owner);
    drop(state);
    shared.changed.notify_all();
    if let Some(waker) = waker {
        waker.wake();
    }
}
impl Receiver {
    /// One async consumer per owner. Registering a waker performs no file IO.
    pub fn next(self: &Arc<Self>) -> Next {
        Next(self.clone())
    }
    /// Blocking only on a background executor; never call from the UI thread.
    pub fn recv_timeout(&self, timeout: Duration) -> Option<Event> {
        let end = Instant::now() + timeout;
        let mut state = self.shared.state.lock().unwrap();
        loop {
            state.prune();
            if let Some(index) = state
                .events
                .iter()
                .position(|e| e.token().owner == self.owner)
            {
                let event = state.events.remove(index);
                self.shared.changed.notify_all();
                return event;
            }
            if state.closed || !state.owners.contains(&self.owner) || Instant::now() >= end {
                return None;
            }
            state = self
                .shared
                .changed
                .wait_timeout(state, end.saturating_duration_since(Instant::now()))
                .unwrap()
                .0;
        }
    }
    pub fn is_closed(&self) -> bool {
        let state = self.shared.state.lock().unwrap();
        state.closed || !state.owners.contains(&self.owner)
    }
}
impl Future for Next {
    type Output = Option<Event>;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let receiver = &self.0;
        let mut state = receiver.shared.state.lock().unwrap();
        state.prune();
        if let Some(index) = state
            .events
            .iter()
            .position(|e| e.token().owner == receiver.owner)
        {
            let event = state.events.remove(index);
            state.wakers.remove(&receiver.owner);
            receiver.shared.changed.notify_all();
            return Poll::Ready(event);
        }
        if state.closed || !state.owners.contains(&receiver.owner) {
            return Poll::Ready(None);
        }
        state.wakers.insert(receiver.owner, cx.waker().clone());
        Poll::Pending
    }
}
impl Drop for Receiver {
    fn drop(&mut self) {
        close_owner(&self.shared, self.owner);
    }
}
fn emit(shared: &Shared, event: Event, cancel: &Cancel) -> bool {
    let token = event.token();
    let mut state = shared.state.lock().unwrap();
    loop {
        if cancel.is_cancelled() || !state.live(token) {
            return false;
        }
        if state.events.len() < MAX_EVENTS {
            state.events.push_back(event);
            let waker = state.wakers.remove(&token.owner);
            drop(state);
            shared.changed.notify_all();
            if let Some(waker) = waker {
                waker.wake();
            }
            return true;
        }
        state = shared
            .changed
            .wait_timeout(state, Duration::from_millis(20))
            .unwrap()
            .0;
        state.prune();
    }
}
fn run(shared: Arc<Shared>, video: bool) {
    let _ = fm_platform_windows::thumbnail_preview::lower_background_priority();
    let mut folders = discovery::Store::default();
    let mut deadline = Instant::now() + shared.worker_idle;
    loop {
        if !video {
            shared.state.lock().unwrap().disk_settings_changed = false;
        }
        shared.maintain_disk();
        let (owners, epoch, retired) = {
            let mut state = shared.state.lock().unwrap();
            let retired = if !video || !state.workers[0] {
                state.take_idle_cache(Instant::now(), false)
            } else {
                None
            };
            ((!video).then(|| state.owners.clone()), state.discovery_epoch, retired)
        };
        if let Some(retired) = retired {
            drop(retired);
            folders = discovery::Store::default();
            if let Ok(disk) = shared.disk.lock() {
                disk.release_page_cache();
            }
        }
        if let Some(owners) = owners {
            folders.maintain(&owners, epoch);
            shared.state.lock().unwrap().discovery_stats = folders.stats();
        }
        let work = {
            let mut state = shared.state.lock().unwrap();
            state.prune();
            if state.closed {
                state.workers[usize::from(video)] = false;
                return;
            }
            let next = state.queue.iter().position(|token| {
                let entry = &state.active[token].request.entry;
                (!entry.is_dir && thumbnails::is_video(&entry.file.path)) == video
            });
            let queued = next.and_then(|index| state.queue.remove(index))
                .and_then(|token| state.active.get(&token).cloned());
            let work = queued.or_else(|| {
                if video {
                    // Visible standalone videos win. Each live folder has at most
                    // one remaining poster request, using the same decoder lane.
                    let token = state.active.iter()
                        .filter(|(_, w)| matches!(w.folder_video, Some((_, PosterState::Pending))))
                        .max_by_key(|(t, _)| (state.visible.contains(t), t.sequence))
                        .map(|(&t, _)| t)?;
                    let work = state.active.get_mut(&token)?;
                    work.folder_video.as_mut()?.1 = PosterState::Requested;
                    return Some(work.clone());
                }
                state.active.values().filter(|work| {
                    work.request.entry.is_dir && !work.discovery_done
                        && !work.request.cancel.is_cancelled()
                }).max_by_key(|work| work.request.token.sequence).cloned()
            });
            if work.is_none() {
                if !video && state.disk_settings_changed {
                    continue;
                }
                let now = Instant::now();
                if now >= deadline {
                    state.workers[usize::from(video)] = false;
                    if !video { state.discovery_stats = (0, 0, 0); }
                    return;
                }
                let mut wait = deadline - now;
                if (!video || !state.workers[0]) && let Some(idle_since) = state.idle_since {
                    wait = wait.min((idle_since + CACHE_IDLE_GRACE).saturating_duration_since(now));
                }
                drop(shared.changed.wait_timeout(state, wait).unwrap());
            }
            work
        };
        let Some(work) = work else {
            continue;
        };
        let token = work.request.token;
        if video && work.request.entry.is_dir {
            // A failed or unsupported video leaves the existing badge in place.
            let _ = process_folder_poster(&shared, &work);
            deadline = Instant::now() + shared.worker_idle;
            continue;
        }
        let result = process(&shared, shared.backend.as_ref(), &work, &mut folders);
        deadline = Instant::now() + shared.worker_idle;
        if !video { shared.state.lock().unwrap().discovery_stats = folders.stats(); }
        if result.is_err() {
            settle_failed(&shared, token);
        }
    }
}
/// A read-interlock child may stop while the viewport lease stays live. Every
/// remaining slot still needs a terminal reply; a cancelled/replaced viewport
/// is filtered by live/emit and must receive nothing.
fn settle_failed(shared: &Shared, token: Token) {
    let work = {
        let mut state = shared.state.lock().unwrap();
        if !state.live(token) { return; }
        let work = state.active.get_mut(&token).unwrap();
        work.discovery_done = true;
        work.clone()
    };
    if work.manifest_sent {
        // The view's manifest is immutable. DiscoveryFailed cannot replace a
        // nonempty manifest; duplicate terminals for Ready slots are ignored.
        for candidate in work.candidates {
            if !emit(shared, Event::Image { token, candidate, pixels: None }, &work.request.cancel) {
                break;
            }
        }
    } else {
        emit(shared, Event::DiscoveryFailed { token }, &work.request.cancel);
    }
}
fn continue_discovery(shared: &Shared, token: Token, complete: bool) {
    let mut state = shared.state.lock().unwrap();
    if !state.live(token) {
        return;
    }
    state.active.get_mut(&token).unwrap().discovery_done = complete;
    // A full queue defers this low-priority continuation in its already-bounded lease.
    // The actor picks unfinished leases when queued visible work has drained.
    if !complete && state.queue.len() < MAX_PENDING && !state.queue.contains(&token) {
        state.queue.push_back(token);
    }
    shared.changed.notify_all();
}
fn process(
    shared: &Arc<Shared>,
    backend: &dyn Backend,
    work: &Work,
    folders: &mut discovery::Store,
) -> io::Result<()> {
    let request = &work.request;
    let guard = fm_contracts::file_reads()
        .enter(
            &request.entry.file.path,
            request.entry.is_dir,
            &request.cancel,
        )
        .map_err(io::Error::other)?;
    let result = process_with_cancel(shared, backend, work, folders, &guard.cancel);
    if guard.cancel.is_cancelled() {
        Err(io::Error::new(io::ErrorKind::Interrupted, "thumbnail read interrupted"))
    } else {
        result
    }
}
// Only inspect the immediate child selected for a visible cover slot.
fn folder_registration(shared: &Shared, request: &Request, path: &Path) -> Option<(Key,Option<Arc<Pixels>>)> {
    if !request.entry.is_dir || !request.limits.folders || !request.limits.videos
        || path.parent() != Some(&request.entry.file.path) || !thumbnails::is_video(path)
        || request.cancel.is_cancelled() { return None; }
    let edge = request.token.physical_edge;
    let (id,size,stamp) = poster_stat::version(path).or_else(|| {
        // Older Windows versions do not export GetFileInformationByName.
        let entry = fm_platform_windows::inspect(path).ok()?;
        if entry.is_dir || entry.is_link || !shared.backend.permits_read(&entry, request.limits) { return None; }
        Some((entry.file.id, entry.size, shared.backend.stamp(&entry).ok()?))
    })?;
    if !request.limits.permits_size(size, false) { return None; }
    let wanted = Key { id,path:path.to_owned(),size,stamp,modified_ms:(stamp/1_000_000) as u64,edge };
    let pixels = shared.state.lock().unwrap().cached_folder_poster(&wanted);
    Some((wanted,pixels))
}

fn same_video_version(a:&Key,b:&Key) -> bool {
    a.path==b.path && a.id==b.id && a.size==b.size && a.stamp==b.stamp
}

fn process_folder_poster(shared: &Shared, work: &Work) -> Option<()> {
    let (key, _) = work.folder_video.as_ref()?;
    let request = &work.request;
    let guard = fm_contracts::file_reads().enter(&key.path, false, &request.cancel).ok()?;
    let cancel = &guard.cancel;
    let backend = shared.backend.as_ref();
    if cancel.is_cancelled() || !shared.state.lock().unwrap().live(request.token)
        || !backend.current(&request.entry).ok()? { return None; }
    let child = fm_platform_windows::inspect(&key.path).ok()?;
    if child.is_dir || child.is_link || child.file.id != key.id || child.size != key.size
        || !backend.permits_read(&child, request.limits) || backend.stamp(&child).ok()? != key.stamp
        || cancel.is_cancelled() { return None; }
    let (pixels, save) = read_pixels(shared, backend, &child, key, cancel);
    let pixels = pixels?;
    if cancel.is_cancelled() || !backend.current(&child).ok()? || backend.stamp(&child).ok()? != key.stamp
        || !backend.current(&request.entry).ok()? { return None; }
    {
        let mut state = shared.state.lock().unwrap();
        if !state.live(request.token) || cancel.is_cancelled() { return None; }
        if state.cached(key).is_none() { state.store(key.clone(), pixels.clone()); }
    }
    publish_folder_poster(shared, &key.path, Some(key), Some(&pixels));
    if save { save_pixels(shared, key, &pixels, cancel); }
    Some(())
}

// Update only living folder leases registered for this exact file version.
fn publish_folder_poster(shared:&Shared,path:&Path,version:Option<&Key>,pixels:Option<&Arc<Pixels>>) {
    let mut updates=Vec::new();
    {
        let mut state=shared.state.lock().unwrap();
        for (&token,work) in &mut state.active {
            if work.request.cancel.is_cancelled() { continue; }
            let Some((wanted,status)) = &mut work.folder_video else { continue };
            if wanted.path != path { continue; }
            let exact=version.is_some_and(|key| same_video_version(key,wanted));
            let shown = *status == PosterState::Shown;
            let next = if exact && !shown && pixels.is_some() { pixels.cloned() }
                else if !exact && shown { None } else { continue };
            *status = if next.is_some() { PosterState::Shown } else { PosterState::Requested };
            updates.push((token,work.request.cancel.clone(),next));
        }
    }
    for (token,cancel,pixels) in updates {
        emit(shared,Event::FolderPoster{token,pixels},&cancel);
    }
}

fn read_pixels(shared: &Shared, backend: &dyn Backend, candidate: &Entry, key: &Key, cancel: &Cancel)
    -> (Option<Arc<Pixels>>, bool) {
    let allow_disk = disk_cache::eligible(candidate) && PERSIST_THUMBNAILS.load(Ordering::Acquire);
    let cached = shared.state.lock().unwrap().cached(key);
    let cached = cached.or_else(|| {
        if !allow_disk { return None; }
        shared.disk.lock().unwrap().cache.as_ref().and_then(|cache| cache.get(key)).map(Arc::new)
    });
    let save = allow_disk && cached.is_none();
    let pixels = cached.or_else(|| {
        if cancel.is_cancelled() { return None; }
        backend.decode(candidate, key.edge, cancel).ok()
            .filter(|p| thumbnails::validate_pixels(p, key.edge).is_ok()).map(Arc::new)
    });
    (pixels, save)
}

fn save_pixels(shared: &Shared, key: &Key, pixels: &Pixels, cancel: &Cancel) {
    if !cancel.is_cancelled() && PERSIST_THUMBNAILS.load(Ordering::Acquire)
        && let Some(cache) = shared.disk.lock().unwrap().cache.as_mut() {
        let _ = cache.put(key, pixels);
    }
}

fn process_with_cancel(
    shared: &Arc<Shared>,
    backend: &dyn Backend,
    work: &Work,
    folders: &mut discovery::Store,
    cancel: &Cancel,
) -> io::Result<()> {
    let request = &work.request;
    let token = request.token;
    if !backend.permits_read(&request.entry, request.limits) {
        emit(shared, Event::DiscoveryFailed { token }, cancel);
        continue_discovery(shared, token, true);
        return Ok(());
    }
    if !backend.current(&request.entry)? {
        // Retrying an obsolete captured root would spin until the directory watch updates it.
        emit(shared, Event::DiscoveryFailed { token }, cancel);
        continue_discovery(shared, token, true);
        return Ok(());
    }
    let (candidates, complete, occupancy, file_types, folder_video) = if request.entry.is_dir {
        let live = {
            let state = shared.state.lock().unwrap();
            state
                .active
                .iter()
                .filter(|(t, w)| state.live(**t) && w.request.entry.is_dir && !w.discovery_done)
                .map(|(t, w)| (*t, w.request.entry.clone()))
                .collect::<Vec<_>>()
        };
        let Some(batch) = folders.next(backend, work, &live, cancel)? else {
            continue_discovery(shared, token, false);
            thread::park_timeout(Duration::from_millis(1));
            return Ok(());
        };
        if !batch.complete {
            // One early positive fact, never an early empty or a partial media manifest.
            if batch.occupancy == FolderOccupancy::Nonempty && !work.nonempty_sent {
                {
                    let mut state = shared.state.lock().unwrap();
                    if !state.live(token) { return Ok(()); }
                    state.active.get_mut(&token).unwrap().nonempty_sent = true;
                }
                if !emit(shared, Event::FolderNonempty { token }, cancel) { return Ok(()); }
            }
            // An immutable manifest must describe the final bounded candidate
            // set. Publishing each partial set repeatedly invalidates the view
            // lease, discards ready photos and restarts the folder animation.
            continue_discovery(shared, token, false);
            thread::park_timeout(Duration::from_millis(1));
            return Ok(());
        }
        if work.manifest_sent {
            if work.candidates.len() != batch.candidates.len()
                || work
                    .candidates
                    .iter()
                    .zip(&batch.candidates)
                    .any(|(a, b)| !thumbnails::same_entry(a, b))
            {
                // The frozen view manifest is immutable. Cache progress and request a fresh
                // lease; the next demand paints the grown snapshot without starting over.
                continue_discovery(shared, token, true);
                emit(shared, Event::Invalidated { token }, cancel);
            } else {
                continue_discovery(shared, token, batch.complete);
            }
            thread::park_timeout(Duration::from_millis(1));
            return Ok(());
        }
        (batch.candidates, batch.complete, batch.occupancy, batch.file_types, batch.folder_video)
    } else {
        (backend.discover(&request.entry, cancel)?, true, FolderOccupancy::Unknown, FolderFileTypes::default(), None)
    };
    if candidates.len() > if request.entry.is_dir { 3 } else { 1 }
        || candidates
            .iter()
            .any(|c| c.is_dir || c.is_link || !thumbnails::supports_file(&c.file.path))
    {
        return Err(io::Error::other("thumbnail discovery violated contract"));
    }
    let registration = folder_video.as_deref().filter(|_| {
        file_types.entries().take(3 - candidates.len()).any(|(dir, suffix)|
            !dir && thumbnails::bundled_file_kind(suffix) == "video")
    }).and_then(|p| folder_registration(shared, request, p));
    let folder_poster=registration.as_ref().and_then(|(_,p)|p.clone());
    {
        let mut state = shared.state.lock().unwrap();
        if !state.live(token) {
            return Ok(());
        }
        let current = state.active.get_mut(&token).unwrap();
        current.candidates = candidates.clone();
        current.manifest_sent = request.entry.is_dir;
    }
    if request.entry.is_dir
        && !emit(
            shared,
            Event::Manifest {
                token,
                candidates: candidates.clone(),
                occupancy,
                file_types,
                folder_poster,
            },
            cancel,
        )
    {
        return Ok(());
    }
    if let Some((key, poster)) = registration {
        // A parallel video completion must follow the folder manifest in the event queue.
        let late_poster = {
            let mut state = shared.state.lock().unwrap();
            if !state.live(token) { return Ok(()); }
            let late = if poster.is_none() { state.cached_folder_poster(&key) } else { None };
            let shown = poster.is_some() || late.is_some();
            let status = if shown { PosterState::Shown } else { PosterState::Pending };
            state.active.get_mut(&token).unwrap().folder_video = Some((key, status));
            if !shown {
                let _ = shared.start(&mut state, true);
                shared.changed.notify_all();
            }
            late
        };
        if let Some(pixels) = late_poster {
            emit(shared, Event::FolderPoster { token, pixels: Some(pixels) }, cancel);
        }
    }
    if candidates.is_empty() && !request.entry.is_dir {
        emit(
            shared,
            Event::Image {
                token,
                candidate: request.entry.clone(),
                pixels: None,
            },
            cancel,
        );
    }
    for candidate in candidates {
        if cancel.is_cancelled() {
            return Ok(());
        }
        let verified_source = candidate == request.entry;
        if !verified_source && !backend.permits_read(&candidate, request.limits) {
            emit(shared, Event::Image { token, candidate, pixels: None }, cancel);
            continue;
        }
        // Defensive boundary for custom backends as well as native discovery.
        if request.entry.is_dir && thumbnails::is_video(&candidate.file.path) {
            return Err(io::Error::other("folder video must use the video worker"));
        }
        match if verified_source { Ok(true) } else { backend.current(&candidate) } {
            Ok(true) => {}
            Ok(false) => {
                folders.remove(&request.entry);
                continue_discovery(shared, token, true);
                emit(shared, Event::Invalidated { token }, cancel);
                return Ok(());
            }
            Err(_) => {
                emit(
                    shared,
                    Event::Image {
                        token,
                        candidate,
                        pixels: None,
                    },
                    cancel,
                );
                continue;
            }
        }
        let stamp = match backend.stamp(&candidate) {
            Ok(stamp) => stamp,
            Err(_) => {
                emit(
                    shared,
                    Event::Image {
                        token,
                        candidate,
                        pixels: None,
                    },
                    cancel,
                );
                continue;
            }
        };
        let key = Key {
            id: candidate.file.id,
            path: candidate.file.path.clone(),
            size: candidate.size,
            modified_ms: candidate.modified_ms,
            stamp,
            edge: token.physical_edge,
        };
        let standalone_video=!request.entry.is_dir && thumbnails::is_video(&candidate.file.path);
        if standalone_video { publish_folder_poster(shared,&key.path,Some(&key),None); }
        let (pixels, save) = read_pixels(shared, backend, &candidate, &key, cancel);
        if cancel.is_cancelled() {
            return Ok(());
        }
        if !backend.current(&candidate).unwrap_or(false)
            || backend.stamp(&candidate).ok() != Some(stamp)
        {
            if standalone_video { publish_folder_poster(shared,&key.path,None,None); }
            folders.remove(&request.entry);
            continue_discovery(shared, token, true);
            shared
                .state
                .lock()
                .unwrap()
                .evict(|k| k.id == candidate.file.id && k.path == candidate.file.path);
            emit(shared, Event::Invalidated { token }, cancel);
            return Ok(());
        }
        if let Some(pixels) = &pixels {
            let mut state = shared.state.lock().unwrap();
            if !state.live(token) {
                return Ok(());
            }
            if state.cached(&key).is_none() {
                state.store(key.clone(), pixels.clone());
            }
            drop(state);
            if standalone_video { publish_folder_poster(shared,&key.path,Some(&key),Some(pixels)); }
        }
        if !emit(
            shared,
            Event::Image {
                token,
                candidate,
                pixels: pixels.clone(),
            },
            cancel,
        ) {
            return Ok(());
        }
        if save && let Some(pixels) = pixels { save_pixels(shared, &key, &pixels, cancel); }
    }
    continue_discovery(shared, token, complete);
    Ok(())
}

#[cfg(test)]
#[path = "view_thumbnails_tests.rs"]
mod tests;
