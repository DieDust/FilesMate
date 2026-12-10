//! One bounded writer follows local folders with the account's usual access.
mod baseline;
mod directory_listing;
pub(super) mod io_budget;
mod journal;
mod legacy;
mod mft_baseline;
mod ntfs_usn;
mod overlay;
mod pacing;
mod store;
#[cfg(test)]
mod tests;
mod watch;

use super::*;
pub use baseline::MemoryBaseline;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Component, Prefix},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Instant,
};

const WATCH_INTERVAL: Duration = Duration::from_millis(80);
const WRITER_WAIT: Duration = Duration::from_millis(250);
const WATCH_RETRY: Duration = Duration::from_secs(15);
const RESCAN_DELAY: Duration = Duration::from_secs(3);
const DEGRADED_RESCAN_MIN: Duration = Duration::from_secs(60);
const DEGRADED_RESCAN_MAX: Duration = Duration::from_secs(600);
const NETWORK_OFFLINE_RETRY: Duration = Duration::from_secs(600);
const MAX_ROOTS: usize = 64;
const MAX_WRITERS: usize = 2;
const MAX_PENDING_PATHS: usize = 512;
const MAX_PENDING_UNITS: usize = 64 * 1024;
const MAX_PENDING_DIRECTORIES: usize = 128;
const POSTING_MERGE_DELAY: Duration = Duration::from_secs(6 * 3600);
const POSTING_MERGE_INTERVAL: Duration = Duration::from_secs(300);
const POSTING_MERGE_PRESSURE_INTERVAL: Duration = Duration::from_secs(30);
const POSTING_MERGE_START: usize = 65_536;
const POSTING_MERGE_RETAIN: usize = 4_096;
const POSTING_MERGE_PRESSURE: usize = 131_072;

fn physical_directory(attributes: u32) -> bool {
    attributes & (DIRECTORY | REPARSE_POINT) == DIRECTORY
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefreshPolicy {
    #[default]
    LocalRealtime,
    NetworkManual,
    NetworkHourly,
    NetworkEvery6Hours,
    NetworkDaily,
    NetworkWatchPeriodic,
}

impl RefreshPolicy {
    pub fn is_network(self) -> bool {
        !matches!(self, Self::LocalRealtime)
    }

    pub fn uses_watcher(self) -> bool {
        matches!(self, Self::LocalRealtime | Self::NetworkWatchPeriodic)
    }

    pub fn interval(self) -> Option<Duration> {
        match self {
            Self::LocalRealtime | Self::NetworkManual => None,
            Self::NetworkHourly => Some(Duration::from_secs(3_600)),
            Self::NetworkEvery6Hours => Some(Duration::from_secs(6 * 3_600)),
            Self::NetworkDaily => Some(Duration::from_secs(24 * 3_600)),
            Self::NetworkWatchPeriodic => Some(Duration::from_secs(30 * 60)),
        }
    }

    pub fn cycle_network(self) -> Self {
        match self {
            Self::NetworkManual => Self::NetworkHourly,
            Self::NetworkHourly => Self::NetworkEvery6Hours,
            Self::NetworkEvery6Hours => Self::NetworkDaily,
            Self::NetworkDaily => Self::NetworkWatchPeriodic,
            Self::NetworkWatchPeriodic | Self::LocalRealtime => Self::NetworkManual,
        }
    }
}

pub(super) fn now_unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

/// Deterministic root identity for NAS / network shares so cached snapshots remain
/// compatible across Samba/NAS reboots and offline startups without colliding with NTFS volumes.
pub fn deterministic_network_root_id(path: &Path) -> FileId {
    let k = key(path);
    let mut h1: u64 = 0xcbf29ce484222325;
    let mut h2: u64 = 0x84222325cbf29ce4;
    for &b in k.as_bytes() {
        h1 ^= u64::from(b);
        h1 = h1.wrapping_mul(0x100000001b3);
        h2 ^= u64::from(b).wrapping_add(0x9e);
        h2 = h2.wrapping_mul(0x00000100000001b3);
    }
    FileId {
        volume: h1 | (1u64 << 63),
        object: h2.max(1),
    }
}

#[derive(Clone, Debug)]
pub struct LiveRoot {
    pub root: PathBuf,
    pub storage: PathBuf,
    pub exclude: Vec<PathBuf>,
    pub auto_mute_whitelist: Vec<PathBuf>,
    pub refresh_policy: RefreshPolicy,
}

impl LiveRoot {
    pub fn local(root: PathBuf, storage: PathBuf, exclude: Vec<PathBuf>) -> Self {
        Self {
            root,
            storage,
            exclude,
            auto_mute_whitelist: Vec::new(),
            refresh_policy: RefreshPolicy::LocalRealtime,
        }
    }

    pub fn network(
        root: PathBuf,
        storage: PathBuf,
        exclude: Vec<PathBuf>,
        refresh_policy: RefreshPolicy,
    ) -> Self {
        let policy = if refresh_policy.is_network() {
            refresh_policy
        } else {
            RefreshPolicy::NetworkEvery6Hours
        };
        Self {
            root,
            storage,
            exclude,
            auto_mute_whitelist: Vec::new(),
            refresh_policy: policy,
        }
    }

    pub fn with_auto_mute_whitelist(mut self, paths: Vec<PathBuf>) -> Self {
        self.auto_mute_whitelist = paths;
        self
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NtfsIndexMode {
    #[default]
    Standard,
    ServiceUsn,
    DirectAdminUsn,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveStatus {
    pub root: PathBuf,
    pub storage: PathBuf,
    pub ready: bool,
    pub memory_ready: bool,
    pub scanning: bool,
    pub detail: Option<String>,
    pub phase: LivePhase,
    pub entries: u64,
    pub skipped: u64,
    pub watching: bool,
    pub indexed_entries: Option<u64>,
    pub check: Option<LiveCheck>,
    pub build_method: Option<LiveBuildMethod>,
    pub ntfs_volume: bool,
    pub ntfs_requested: bool,
    pub journal_progress: Option<LiveJournalProgress>,
    pub network: bool,
    pub offline: bool,
    pub last_synced_unix_ms: Option<u64>,
    pub refresh_policy: RefreshPolicy,
    pub ntfs_mode: NtfsIndexMode,
    pub auto_muted_dirs: Vec<PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LiveCheck {
    Incremental,
    Full,
    JournalGap,
    VolumeLayout,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LiveBuildMethod {
    Directories,
    NtfsVolume,
    DirectoriesVolumeAccessDenied,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveJournalProgress {
    pub stage: LiveJournalStage,
    pub processed_bytes: u64,
    pub total_bytes: u64,
}

impl LiveJournalProgress {
    pub fn percent(&self) -> Option<u8> {
        (self.total_bytes != 0).then(|| {
            (u128::from(self.processed_bytes.min(self.total_bytes)) * 100 / u128::from(self.total_bytes)) as u8
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LiveJournalStage {
    WaitingForBatch,
    ReadingJournal,
    ResolvingPaths,
    UpdatingFiles,
    CheckingDirectories,
    SavingIndex,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LivePhase {
    #[default]
    Queued,
    Enumerating,
    Finalizing,
    Ready,
    Retrying,
}

/// Owns the streaming scan and watcher threads of one installed profile.
pub struct LiveIndex {
    shared: Arc<Shared>,
    threads: Vec<JoinHandle<()>>,
}

impl LiveIndex {
    pub fn start(roots: Vec<LiveRoot>) -> Result<Self> {
        if roots.len() > MAX_ROOTS {
            return Err("Too many native index sources".into());
        }
        let mut stores = HashSet::new();
        let mut source_keys = HashSet::new();
        for root in &roots {
            validate_source_path(&root.root, root.refresh_policy.is_network())?;
            validate_path_shape(&root.storage)?;
            if !source_keys.insert(key(&root.root)) || !stores.insert(key(&root.storage)) {
                return Err("Each native index source needs its own root and storage".into());
            }
        }
        let scopes = Arc::new(
            roots
                .into_iter()
                .map(|root| Scope::new(root, &stores))
                .collect::<Result<Vec<_>>>()?,
        );
        let shared = Arc::new(Shared {
            stop: AtomicBool::new(false),
            wake: Condvar::new(),
            state: Mutex::new(scopes.iter().map(|scope| {
                let mut mail = Mailbox::new(scope);
                mail.bootstrap = Bootstrap::Inspecting;
                mail
            }).collect()),
        });
        let mut live = Self {
            shared,
            threads: Vec::new(),
        };
        if !scopes.is_empty() {
            let sources = scopes.clone();
            let shared = live.shared.clone();
            live.threads.push(
                thread::Builder::new()
                    .name("fm-native-index-watch".into())
                    .spawn(move || watch_roots(&sources, &shared))?,
            );
            let sources = scopes.clone();
            let shared = live.shared.clone();
            live.threads.push(
                thread::Builder::new()
                    .name("fm-native-index-baseline".into())
                    .spawn(move || collect_baselines(&sources, &shared))?,
            );
            for (worker, indices) in writer_groups(&scopes).into_iter().enumerate() {
                let shared = live.shared.clone();
                let scopes = scopes.clone();
                live.threads.push(
                    thread::Builder::new()
                        .name(format!("fm-native-index-write-{worker}"))
                        .spawn(move || scan_roots(&scopes, &indices, &shared))?,
                );
            }
            for (index, scope) in scopes.iter().enumerate() {
                if let Some(drive) = mft_baseline::whole_drive_letter(scope) {
                    let shared = live.shared.clone();
                    let scopes = scopes.clone();
                    live.threads.push(
                        thread::Builder::new()
                            .name(format!("fm-ntfs-usn-{drive}"))
                            .spawn(move || ntfs_usn::run_drive_usn_watcher(index, &scopes[index], &shared))?,
                    );
                }
            }
        }
        Ok(live)
    }

    pub fn status(&self) -> Vec<LiveStatus> {
        self.shared
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .iter()
            .map(|mail| mail.status.clone())
            .collect()
    }

    pub fn changes_for(&self, storage: &Path) -> Option<LiveChanges> {
        let state = self.shared.state.lock().unwrap_or_else(|error| error.into_inner());
        let index = state.iter().position(|mail| mail.status.storage == storage)?;
        Some(LiveChanges { shared: self.shared.clone(), index })
    }

    pub fn rebuild(&self, root: &Path) -> Result<()> {
        self.request_check(root, true, None)
    }

    pub fn rebuild_ntfs(&self, root: &Path, owner: isize) -> Result<()> {
        self.request_check(root, true, Some(owner))
    }

    pub fn retry(&self, root: &Path) -> Result<()> {
        self.request_check(root, false, None)
    }

    /// Resume real-time tracking for an auto-muted high-churn leaf directory and queue a clean rescan.
    pub fn unmute_dir(&self, root: &Path, dir: &Path) -> Result<()> {
        let wanted = key(root);
        let now = Instant::now();
        self.shared.edit(|mailboxes| {
            let mailbox = mailboxes
                .iter_mut()
                .find(|mail| key(&mail.status.root) == wanted)
                .ok_or("Unknown native index source")?;
            let scope = Scope::new(
                LiveRoot::local(
                    mailbox.status.root.clone(),
                    mailbox.status.storage.clone(),
                    Vec::new(),
                ),
                &HashSet::new(),
            )?;
            if mailbox.overlay.unmute_dir(&scope, dir, now) {
                mailbox.status.auto_muted_dirs = mailbox.overlay.auto_muted_dirs();
            }
            Ok(())
        })
    }

    fn request_check(&self, root: &Path, force_full: bool, ntfs_owner: Option<isize>) -> Result<()> {
        let wanted = key(root);
        self.shared.edit(|mailboxes| {
            let mailbox = mailboxes
                .iter_mut()
                .find(|mail| key(&mail.status.root) == wanted)
                .ok_or("Unknown native index source")?;
            if let Some(owner) = ntfs_owner {
                if !mailbox.status.ntfs_volume || mailbox.status.ntfs_requested {
                    return Err("所选位置暂不能使用 NTFS 快速索引".into());
                }
                mailbox.ntfs_owner = Some(owner);
                mailbox.status.ntfs_requested = true;
                if let Some(scan) = &mailbox.active_scan { scan.cancel(); }
            }
            mailbox.require_rescan();
            mailbox.immediate = true;
            mailbox.force_full |= force_full;
            mailbox.requested = true;
            Ok(())
        })
    }

    pub fn shutdown(&mut self) -> Result<()> {
        self.shared.stop.store(true, Ordering::Release);
        // Holding the mailbox lock orders the notification against going to sleep.
        self.shared.edit(|_| ());
        let mut pending = std::mem::take(&mut self.threads);
        for thread in &pending {
            thread.thread().unpark();
            #[cfg(windows)]
            let _ = fm_platform_windows::cancel_thread_io(thread);
        }
        // Interrupt threads blocked in synchronous named-pipe `ReadFile` (e.g. quiet NTFS
        // drives waiting on `OP_READ_USN`) and bound the shutdown wait so app exit and
        // installer upgrades can never hang indefinitely holding `owner.lock`.
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut panicked = false;
        while !pending.is_empty() && Instant::now() < deadline {
            let mut still_running = Vec::new();
            for thread in pending {
                if thread.is_finished() {
                    panicked |= thread.join().is_err();
                } else {
                    thread.thread().unpark();
                    #[cfg(windows)]
                    let _ = fm_platform_windows::cancel_thread_io(&thread);
                    still_running.push(thread);
                }
            }
            pending = still_running;
            if !pending.is_empty() {
                thread::sleep(Duration::from_millis(20));
            }
        }
        // Detach any thread still wedged inside an uninterruptible driver call.
        drop(pending);
        if panicked {
            return Err("Native index worker stopped unexpectedly".into());
        }
        Ok(())
    }
}

/// The watcher's source-local view of paths that are waiting to be committed.
#[derive(Clone)]
pub struct LiveChanges {
    shared: Arc<Shared>,
    index: usize,
}

pub struct LiveChangeView {
    pub revision: u64,
    pub paths: BTreeMap<PathBuf, bool>,
    pub moved_dirs: Vec<(PathBuf, PathBuf)>,
    pub complete: bool,
    pub memory: Option<Arc<MemoryBaseline>>,
}

impl LiveChanges {
    pub fn same_source(&self, other: &Self) -> bool {
        self.index == other.index && Arc::ptr_eq(&self.shared, &other.shared)
    }

    pub fn revision(&self) -> u64 {
        self.shared.state.lock().unwrap_or_else(|error| error.into_inner())[self.index].revision
    }

    pub fn memory_baseline(&self) -> Option<Arc<MemoryBaseline>> {
        let state = self.shared.state.lock().unwrap_or_else(|error| error.into_inner());
        state[self.index].bootstrap.memory().cloned()
    }

    pub fn view(&self) -> LiveChangeView {
        let state = self.shared.state.lock().unwrap_or_else(|error| error.into_inner());
        let mail = &state[self.index];
        let active = match mail.in_flight.as_deref() {
            Some(Batch::Paths(paths)) => Some(paths),
            _ => None,
        };
        let mut paths: BTreeMap<PathBuf, bool> = active.into_iter().flatten().chain(&mail.pending)
            .filter_map(|(path, change)| change.present.map(|present| (path.clone(), present)))
            .collect();
        let mut moved_dirs = Vec::new();
        if let Some(flushing) = &mail.in_flight_overlay {
            for mv in &flushing.moved_dirs {
                moved_dirs.push((mv.from.clone(), mv.to.clone()));
            }
            for (path, op) in &flushing.paths {
                paths.insert(path.clone(), op.is_present());
            }
        }
        mail.overlay.export_view(&mut paths, &mut moved_dirs);
        LiveChangeView {
            revision: mail.revision,
            paths,
            moved_dirs,
            complete: (mail.overlay.active
                || (mail.pending_directories.is_none()
                    && !matches!(mail.in_flight.as_deref(), Some(Batch::Directories(_)))))
                && (!mail.status.memory_ready || !mail.rescan && mail.status.watching),
            memory: mail.bootstrap.memory().cloned(),
        }
    }
}

fn writer_groups(scopes: &[Scope]) -> Vec<Vec<usize>> {
    let mut by_drive = BTreeMap::<u8, Vec<usize>>::new();
    let mut network = Vec::new();
    for (index, scope) in scopes.iter().enumerate() {
        if scope.is_network() {
            network.push(index);
            continue;
        }
        // The SQLite database and WAL are written to storage. Separate indexed
        // volumes often share the same destination disk.
        let drive = match scope.root.storage.components().next() {
            Some(Component::Prefix(prefix)) => match prefix.kind() {
                Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => letter.to_ascii_uppercase(),
                _ => 0,
            },
            _ => 0,
        };
        by_drive.entry(drive).or_default().push(index);
    }
    let workers = by_drive.len().min(MAX_WRITERS);
    let mut groups = vec![Vec::new(); workers];
    for (index, indices) in by_drive.into_values().enumerate() {
        groups[index % workers].extend(indices);
    }
    // Keep network/NAS sources on a dedicated writer thread so slow or offline
    // SMB shares never delay local fixed-drive indexing.
    if !network.is_empty() {
        groups.push(network);
    }
    groups
}

impl Drop for LiveIndex {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

struct Scope {
    root: LiveRoot,
    root_key: String,
    excluded: Vec<String>,
    auto_mute_whitelist: Vec<String>,
    sqlite_temp: Option<String>,
}

impl Scope {
    fn new(root: LiveRoot, stores: &HashSet<String>) -> Result<Self> {
        let root_key = key(&root.root);
        let mut excluded = root
            .exclude
            .iter()
            .map(|path| {
                validate_path_shape(path)?;
                Ok(key(path))
            })
            .collect::<Result<Vec<_>>>()?;
        excluded.extend(stores.iter().cloned());
        if excluded.iter().any(|path| contains(path, &root_key)) {
            return Err("An index store or exclusion contains the entire source root".into());
        }
        excluded.retain(|path| contains(&root_key, path));
        excluded.sort_unstable();
        excluded.dedup();
        let mut auto_mute_whitelist = root
            .auto_mute_whitelist
            .iter()
            .filter_map(|path| validate_path_shape(path).ok().map(|()| key(path)))
            .filter(|path| contains(&root_key, path))
            .collect::<Vec<_>>();
        auto_mute_whitelist.sort_unstable();
        auto_mute_whitelist.dedup();
        let temp = key(&std::env::temp_dir());
        let sqlite_temp = contains(&root_key, &temp).then_some(temp);
        Ok(Self {
            root,
            root_key,
            excluded,
            auto_mute_whitelist,
            sqlite_temp,
        })
    }

    pub(super) fn auto_mute_whitelisted(&self, path: &Path) -> bool {
        if self.auto_mute_whitelist.is_empty() {
            return false;
        }
        let path = key(path);
        self.auto_mute_whitelist
            .iter()
            .any(|allowed| contains(allowed, &path))
    }

    fn excluded(&self, path: &Path) -> bool {
        let path = key(path);
        self.excluded.iter().any(|root| contains(root, &path))
            || self.sqlite_temp.as_ref().is_some_and(|temp| {
                path.rsplit_once('\\')
                    .is_some_and(|(parent, name)| parent == temp && name.starts_with("etilqs_"))
            })
    }

    fn excludes_below(&self, path: &Path) -> bool {
        let path = key(path);
        self.excluded
            .iter()
            .any(|excluded| contains(&path, excluded))
            || self
                .sqlite_temp
                .as_ref()
                .is_some_and(|temp| contains(&path, temp))
    }

    pub(super) fn is_network(&self) -> bool {
        self.root.refresh_policy.is_network()
    }

    fn is_whole_drive(&self) -> bool {
        if self.is_network() { return false; }
        let mut parts = self.root.root.components();
        matches!(parts.next(), Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
            && parts.next() == Some(Component::RootDir)
            && parts.next().is_none()
    }

    fn inspect_root(&self) -> Result<FileId> {
        if self.is_network() {
            let entry = fm_platform_windows::inspect(&self.root.root)?;
            if !entry.is_dir || entry.is_link {
                return Err("Network index roots must be reachable directories".into());
            }
            return Ok(deterministic_network_root_id(&self.root.root));
        }
        let resolved = fs::canonicalize(&self.root.root)?;
        if key(&resolved) != self.root_key {
            return Err("Native index roots must be physical directories".into());
        }
        let entry = fm_platform_windows::inspect(&self.root.root)?;
        if !entry.is_dir
            || entry.is_link
            || entry
                .details
                .attributes
                .is_some_and(|attr| attr & REPARSE_POINT != 0)
        {
            return Err("Native index roots must be physical directories".into());
        }
        Ok(entry.file.id)
    }

    fn volume_work(&self) -> Option<io_budget::VolumeWork> {
        if self.is_network() {
            io_budget::VolumeWork::enter_storage_only(&self.root.storage)
        } else {
            io_budget::VolumeWork::enter(&self.root.root, &self.root.storage)
        }
    }
}

fn validate_source_path(path: &Path, allow_network: bool) -> Result<()> {
    let mut parts = path.components();
    let prefix_ok = match parts.next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::Disk(_) | Prefix::VerbatimDisk(_) => true,
            Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) if allow_network => {
                !server.is_empty() && !share.is_empty()
            }
            _ => false,
        },
        _ => false,
    };
    if !path.is_absolute()
        || !prefix_ok
        || parts.any(|part| {
            !matches!(part, Component::RootDir)
                && !matches!(part, Component::Normal(name) if validate_name(name).is_ok())
        })
    {
        return Err(if allow_network {
            "Network index roots must use absolute UNC (\\\\server\\share) or drive paths"
        } else {
            "Native index sources and stores must use absolute local drive paths"
        }
        .into());
    }
    Ok(())
}

fn validate_path_shape(path: &Path) -> Result<()> {
    validate_source_path(path, false)
}

fn key(path: &Path) -> String {
    let value = path.to_string_lossy().replace('/', "\\");
    let stripped = if let Some(rest) = value
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| value.strip_prefix(r"\\?\unc\"))
    {
        format!(r"\\{rest}")
    } else {
        value.strip_prefix(r"\\?\").unwrap_or(&value).to_owned()
    };
    fold(stripped.trim_end_matches('\\'))
}

fn contains(parent: &str, path: &str) -> bool {
    path == parent
        || path
            .strip_prefix(parent)
            .is_some_and(|tail| tail.starts_with('\\'))
}

struct Shared {
    stop: AtomicBool,
    state: Mutex<Vec<Mailbox>>,
    wake: Condvar,
}

impl Shared {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    fn interrupted(&self) -> bool {
        self.stopped() || io_budget::volume_cancelled()
    }

    fn checkpoint(&self) -> Result<()> {
        if self.interrupted() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "Native index stopped").into());
        }
        Ok(())
    }

    fn edit<T>(&self, f: impl FnOnce(&mut [Mailbox]) -> T) -> T {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        let value = f(&mut state);
        self.wake.notify_all();
        value
    }
}

struct Mailbox {
    status: LiveStatus,
    bootstrap: Bootstrap,
    watching: Option<bool>,
    rescan: bool,
    immediate: bool,
    force_full: bool,
    ntfs_owner: Option<isize>,
    active_scan: Option<fm_contracts::Cancel>,
    requested: bool,
    next_network_sync: Option<Instant>,
    wal: pacing::WalSchedule,
    revision: u64,
    pending: BTreeMap<PathBuf, Change>,
    pending_directories: Option<DirtyDirectories>,
    pending_since: Option<Instant>,
    units: usize,
    in_flight: Option<Arc<Batch>>,
    overlay: overlay::LiveOverlay,
    in_flight_overlay: Option<Arc<overlay::OverlayFlush>>,
    overlay_pressure: bool,
    posting_backlog: usize,
    posting_merge_at: Option<Instant>,
}

enum Bootstrap {
    Inspecting,
    Collecting,
    Staged(Arc<MemoryBaseline>),
    Complete,
}

impl Bootstrap {
    fn memory(&self) -> Option<&Arc<MemoryBaseline>> {
        match self {
            Self::Staged(memory) => Some(memory),
            _ => None,
        }
    }
}

impl Mailbox {
    fn new(scope: &Scope) -> Self {
        Self {
            status: LiveStatus {
                root: scope.root.root.clone(),
                storage: scope.root.storage.clone(),
                ready: false,
                memory_ready: false,
                scanning: true,
                detail: None,
                phase: LivePhase::Queued,
                entries: 0,
                skipped: 0,
                watching: false,
                indexed_entries: None,
                check: None,
                build_method: None,
                ntfs_volume: scope.is_whole_drive() && fm_platform_windows::ntfs::volume(&scope.root.root)
                    .is_ok_and(|volume| volume.filesystem.eq_ignore_ascii_case("NTFS")
                        && key(&volume.mount) == scope.root_key),
                ntfs_requested: false,
                journal_progress: None,
                network: scope.is_network(),
                offline: false,
                last_synced_unix_ms: None,
                refresh_policy: scope.root.refresh_policy,
                ntfs_mode: NtfsIndexMode::Standard,
                auto_muted_dirs: Vec::new(),
            },
            bootstrap: Bootstrap::Complete,
            watching: None,
            rescan: true,
            immediate: true,
            force_full: false,
            ntfs_owner: None,
            active_scan: None,
            requested: false,
            next_network_sync: None,
            wal: pacing::WalSchedule::default(),
            revision: 0,
            pending: BTreeMap::new(),
            pending_directories: None,
            pending_since: None,
            units: 0,
            in_flight: None,
            overlay: overlay::LiveOverlay::default(),
            in_flight_overlay: None,
            overlay_pressure: false,
            posting_backlog: 0,
            posting_merge_at: None,
        }
    }

    fn can_defer_full(&self) -> bool {
        self.status.ready && !self.requested
    }

    fn wants_reconcile(&self, continuing: bool, schedule: &ReconcileSchedule, now: Instant) -> bool {
        if self.status.network {
            if self.immediate || self.requested || continuing {
                return self.watching.is_some() || self.status.ready;
            }
            if !self.status.ready {
                return self.watching.is_some() && now >= schedule.next;
            }
            if let Some(due) = self.next_network_sync {
                return now >= due;
            }
            return self.rescan && now >= schedule.next;
        }
        (self.watching.is_some() || self.status.ready && !self.force_full)
            && (self.immediate || continuing
                || (self.rescan || self.watching != Some(true)) && now >= schedule.next)
    }

    fn require_rescan(&mut self) {
        self.rescan = true;
        self.status.scanning = true;
        if self.status.phase == LivePhase::Ready {
            self.status.phase = LivePhase::Queued;
        }
        self.clear_pending();
    }

    fn clear_pending(&mut self) {
        if self.pending_since.is_some() {
            self.revision += 1;
        }
        self.pending.clear();
        self.pending_directories = None;
        self.pending_since = None;
        self.units = 0;
    }

    fn set_posting_backlog(&mut self, backlog: usize, now: Instant) {
        let previous = std::mem::replace(&mut self.posting_backlog, backlog);
        // Pending additions are already searchable. Keep small deltas available
        // so a file created and removed shortly after never dirties packed pages.
        if backlog <= POSTING_MERGE_RETAIN {
            self.posting_merge_at = None;
        } else if backlog >= POSTING_MERGE_PRESSURE && previous < POSTING_MERGE_PRESSURE {
            self.posting_merge_at = Some(now + POSTING_MERGE_PRESSURE_INTERVAL);
        } else if backlog >= POSTING_MERGE_START {
            self.posting_merge_at.get_or_insert(now + POSTING_MERGE_DELAY);
        }
    }

    fn merge_due(&self, now: Instant) -> bool {
        self.status.ready && !self.rescan && self.wal.allow_merge()
            && self.posting_merge_at.is_some_and(|at| now >= at)
            && (self.pending_since.is_none() || self.posting_backlog >= POSTING_MERGE_PRESSURE)
    }

    fn record(&mut self, paths: Vec<(PathBuf, Change)>) {
        let tracks_baseline = matches!(self.bootstrap, Bootstrap::Collecting | Bootstrap::Staged(_));
        if paths.is_empty() || self.rescan && !self.status.ready && !tracks_baseline {
            return;
        }
        self.revision += 1;
        for (path, change) in paths {
            if let Some(directories) = &mut self.pending_directories {
                if !directories.record(&self.status.root, &path, change) {
                    self.require_rescan();
                    return;
                }
                continue;
            }
            if let Some(existing) = self.pending.get_mut(&path) {
                existing.moved_in |= change.moved_in;
                existing.metadata |= change.metadata;
                existing.structural |= change.structural;
                existing.present = change.present.or(existing.present);
                continue;
            }
            self.units += path.as_os_str().encode_wide().count();
            if self.pending.len() >= MAX_PENDING_PATHS || self.units > MAX_PENDING_UNITS {
                let mut directories = DirtyDirectories::default();
                if !self
                    .pending
                    .iter()
                    .map(|(path, change)| (path, *change))
                    .chain(std::iter::once((&path, change)))
                    .all(|(path, change)| directories.record(&self.status.root, path, change))
                {
                    self.require_rescan();
                    return;
                }
                self.pending.clear();
                self.units = 0;
                self.pending_directories = Some(directories);
            } else {
                self.pending.insert(path, change);
            }
            self.pending_since.get_or_insert_with(Instant::now);
        }
    }

    fn take_batch(&mut self) -> Option<Arc<Batch>> {
        self.pending_since.take()?;
        self.units = 0;
        let batch = Arc::new(match self.pending_directories.take() {
            Some(directories) => Batch::Directories(directories),
            None => Batch::Paths(std::mem::take(&mut self.pending)),
        });
        self.in_flight = Some(batch.clone());
        Some(batch)
    }
}

#[derive(Default)]
struct DirtyDirectories {
    paths: BTreeSet<PathBuf>,
    units: usize,
    root_metadata: bool,
}

impl DirtyDirectories {
    /// Retain the exact affected subtrees when a busy directory exhausts
    /// the file-event budget. A kernel gap still has no known scope.
    fn record(&mut self, root: &Path, path: &Path, change: Change) -> bool {
        let Some(parent) = path.parent() else {
            return false;
        };
        if parent == root {
            // A change to a top-level file's size or timestamps need not
            // turn a burst in another folder into a whole-drive repair.
            if change.metadata && !change.structural {
                self.root_metadata = true;
                return true;
            }
            return false;
        }
        if !parent.starts_with(root) {
            return false;
        }
        if self.paths.iter().any(|known| parent.starts_with(known)) {
            return true;
        }
        self.paths.retain(|known| {
            if known.starts_with(parent) {
                self.units -= known.as_os_str().encode_wide().count();
                false
            } else {
                true
            }
        });
        let units = parent.as_os_str().encode_wide().count();
        if self.paths.len() >= MAX_PENDING_DIRECTORIES || self.units + units > MAX_PENDING_UNITS {
            return false;
        }
        self.paths.insert(parent.to_path_buf());
        self.units += units;
        true
    }
}

struct WatchedRoot {
    // Drop the overlapped I/O and directory handle before releasing admission.
    watch: watch::Watch,
    directory: FileId,
    read: fm_contracts::ReadGuard,
}

fn watch_roots(scopes: &[Scope], shared: &Shared) {
    let mut watchers = scopes
        .iter()
        .map(|_| (None::<WatchedRoot>, Instant::now()))
        .collect::<Vec<_>>();
    while !shared.stopped() {
        for (index, (watch, retry_at)) in watchers.iter_mut().enumerate() {
            let scope = &scopes[index];
            // Network shares with scheduled or manual policies must NOT open SMB handles
            // or run 15-second pings, so sleeping NAS drives can stay spun down.
            if !scope.root.refresh_policy.uses_watcher() {
                if watch.is_some() {
                    *watch = None;
                }
                let initialized = shared.state.lock().unwrap_or_else(|e| e.into_inner())[index]
                    .watching
                    .is_some();
                if !initialized {
                    shared.edit(|mail| {
                        mail[index].watching = Some(false);
                        mail[index].status.watching = false;
                    });
                }
                continue;
            }
            // Whole NTFS drives exclusively use the fast MFT + USN watcher (`ntfs_usn.rs`),
            // never legacy `ReadDirectoryChangesW` handles — avoid polling the Named Pipe every 80ms!
            // Still initialize `watching = Some(false)` once so fresh whole-drive MFT builds do not
            // wait forever on `watcher_initialized` before `ntfs_usn` activates after baseline ready.
            let (ntfs_usn_active, ntfs_volume, watching_initialized) = {
                let guard = shared.state.lock().unwrap_or_else(|e| e.into_inner());
                let mail = &guard[index];
                (mail.overlay.active, mail.status.ntfs_volume, mail.watching.is_some())
            };
            if ntfs_usn_active || (scope.is_whole_drive() && ntfs_volume) {
                if watch.is_some() {
                    *watch = None;
                }
                if !ntfs_usn_active && !watching_initialized {
                    shared.edit(|mail| {
                        if mail[index].watching.is_none() {
                            mail[index].watching = Some(false);
                            mail[index].status.watching = false;
                        }
                    });
                }
                continue;
            }
            if let Some(active) = watch {
                if active.read.cancel.is_cancelled() {
                    *watch = None;
                    *retry_at = Instant::now();
                    shared.edit(|mail| {
                        mail[index].watching = Some(false);
                        mail[index].status.watching = false;
                        mail[index].require_rescan();
                    });
                    continue;
                }
                if Instant::now() >= *retry_at {
                    *retry_at = Instant::now() + WATCH_RETRY;
                    if scope.inspect_root().ok() != Some(active.directory) {
                        *watch = None;
                        shared.edit(|mail| {
                            mail[index].status.ready = false;
                            mail[index].watching = Some(false);
                            mail[index].status.watching = false;
                            mail[index].require_rescan();
                        });
                        continue;
                    }
                }
                match active.watch.poll() {
                    Ok(watch::Poll::Pending) => {}
                    Ok(watch::Poll::Rescan) => shared.edit(|mail| mail[index].require_rescan()),
                    Ok(watch::Poll::Changes(paths)) => {
                        let paths = paths
                            .into_iter()
                            .map(|event| {
                                (
                                    scope.root.root.join(event.path),
                                    Change {
                                        moved_in: event.moved_in,
                                        metadata: event.metadata,
                                        structural: !event.metadata,
                                        present: event.present,
                                    },
                                )
                            })
                            .filter(|(path, _)| !scope.excluded(path))
                            .collect::<Vec<_>>();
                        if !paths.is_empty() {
                            shared.edit(|mail| mail[index].record(paths));
                        }
                    }
                    Err(_) => {
                        *watch = None;
                        *retry_at = Instant::now() + WATCH_RETRY;
                        shared.edit(|mail| {
                            mail[index].watching = Some(false);
                            mail[index].status.watching = false;
                            mail[index].require_rescan();
                        });
                    }
                }
            } else if Instant::now() >= *retry_at {
                let Ok(read) = fm_contracts::volume_reads().enter(
                    &scope.root.root, true, &fm_contracts::Cancel::default(),
                ) else { continue; };
                *retry_at = Instant::now() + WATCH_RETRY;
                *watch = scope.inspect_root().ok().and_then(|directory| {
                    watch::Watch::open(&scope.root.root)
                        .ok()
                        .map(|watch| WatchedRoot { watch, directory, read })
                });
                shared.edit(|mail| {
                    let changed = mail[index].watching != Some(watch.is_some());
                    mail[index].watching = Some(watch.is_some());
                    mail[index].status.watching = watch.is_some();
                    if changed {
                        mail[index].require_rescan();
                        // Refresh the uncovered interval when a watch returns,
                        // even if periodic polling is currently backed off.
                        mail[index].immediate |= watch.is_some();
                    }
                });
            }
        }
        watch::wait_for_change(
            watchers
                .iter()
                .filter_map(|(slot, _)| slot.as_ref().map(|root| &root.watch)),
            WATCH_INTERVAL,
        );
    }
}

enum Job {
    Full,
    Rebuild(Option<isize>),
    RecoverJournalGap,
    Baseline(Arc<MemoryBaseline>),
    Changes(Arc<Batch>),
    Journal(journal::Repair),
}

enum Batch {
    Paths(BTreeMap<PathBuf, Change>),
    Directories(DirtyDirectories),
}

enum Work {
    Update(Arc<Batch>, bool),
    FlushOverlay(Arc<overlay::OverlayFlush>),
    Reconcile {
        mode: journal::Reconcile,
        watcher_initialized: bool,
        defer_full: bool,
        first_local_build: bool,
    },
    MergePostings,
    Checkpoint,
    SaveBaseline(Arc<MemoryBaseline>),
}

#[derive(Clone, Copy, Default)]
struct Change {
    moved_in: bool,
    metadata: bool,
    structural: bool,
    present: Option<bool>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Coverage {
    Current,
    NoWatcher,
    GapDuringScan,
    GapWithJournal,
    Failed,
}

struct ReconcileSchedule {
    next: Instant,
    backoff: Option<Duration>,
}

impl ReconcileSchedule {
    fn new() -> Self {
        Self {
            next: Instant::now(),
            backoff: None,
        }
    }

    fn complete(&mut self, coverage: Coverage, elapsed: Duration) {
        if coverage == Coverage::GapWithJournal {
            // A notification overflow with a usable checkpoint only needs
            // another journal pass. Do not inherit an enumeration backoff.
            self.backoff = None;
            self.next = Instant::now() + RESCAN_DELAY;
            return;
        }
        let first = match coverage {
            Coverage::Current => None,
            Coverage::NoWatcher => Some(DEGRADED_RESCAN_MIN.max(elapsed)),
            Coverage::GapDuringScan => Some(RESCAN_DELAY),
            Coverage::GapWithJournal => unreachable!(),
            Coverage::Failed => Some(WATCH_RETRY.max(elapsed)),
        };
        self.backoff = first.map(|first| {
            self.backoff
                .map_or(first, |last| {
                    last.saturating_mul(2).max(DEGRADED_RESCAN_MIN).max(elapsed)
                })
                .min(DEGRADED_RESCAN_MAX)
        });
        self.next = Instant::now() + self.backoff.unwrap_or(RESCAN_DELAY);
    }
}

fn collect_baselines(scopes: &[Scope], shared: &Arc<Shared>) {
    pacing::enter_background();
    let mut cold = Vec::new();
    // Read every existing snapshot before beginning any slow filesystem work.
    for (index, scope) in scopes.iter().enumerate() {
        if shared.stopped() { return; }
        let Some(_volume) = scope.volume_work() else {
            shared.edit(|mail| mail[index].bootstrap = Bootstrap::Complete);
            continue;
        };
        if let Ok(Some((saved, has_frn_index))) = store::reusable_with_frn_index(scope) {
            let backlog = store::posting_backlog(scope).unwrap_or_default();
            let has_wal = store::has_wal(scope);
            let synced_at = match &saved.source {
                Source::Live { last_synced_unix_ms, .. } => *last_synced_unix_ms,
                _ => None,
            };
            // When a reusable whole-drive v9 snapshot already has `dir_frn_blocks` + a saved USN
            // cursor and privileged NTFS access (FilesMateNtfsService / Admin) is available, hand
            // off startup catch-up directly to `ntfs_usn`! This completely bypasses slow
            // unprivileged `journal::Recovery` (`BASIC_INFO`/`OpenFileById`/`ReadDir` per folder)
            // so reopening FilesMate catches up in milliseconds to ~1s instead of minutes.
            let fast_ntfs_handoff = if !scope.is_network()
                && scope.is_whole_drive()
                && has_frn_index
                && store::saved_cursor(&saved).is_some()
            {
                mft_baseline::ntfs_fast_available(scope).map(|(_, mode)| mode)
            } else {
                None
            };
            shared.edit(|mail| {
                let mail = &mut mail[index];
                mail.bootstrap = Bootstrap::Complete;
                mail.status.ready = true;
                mail.status.indexed_entries = saved.indexed_entries;
                mail.status.last_synced_unix_ms = synced_at;
                let now = Instant::now();
                if let Some(ntfs_mode) = fast_ntfs_handoff {
                    mail.rescan = false;
                    mail.immediate = false;
                    mail.status.scanning = false;
                    mail.status.phase = LivePhase::Ready;
                    mail.status.ntfs_mode = ntfs_mode;
                    mail.watching = Some(true);
                    mail.status.watching = true;
                } else if scope.is_network() {
                    let policy = scope.root.refresh_policy;
                    match policy.interval() {
                        None => {
                            // Manual zero-wakeup mode: keep cached snapshot ready without touching NAS.
                            mail.rescan = false;
                            mail.immediate = false;
                            mail.status.scanning = false;
                            mail.status.phase = LivePhase::Ready;
                            mail.next_network_sync = None;
                        }
                        Some(interval) => {
                            let elapsed_ms = synced_at
                                .map(|ts| now_unix_ms().saturating_sub(ts))
                                .unwrap_or(u64::MAX);
                            let interval_ms = interval.as_millis() as u64;
                            if elapsed_ms < interval_ms {
                                let remaining = Duration::from_millis(interval_ms - elapsed_ms);
                                mail.rescan = false;
                                mail.immediate = false;
                                mail.status.scanning = false;
                                mail.status.phase = LivePhase::Ready;
                                mail.next_network_sync = Some(now + remaining);
                            } else {
                                mail.rescan = true;
                                mail.immediate = true;
                                mail.next_network_sync = Some(now);
                            }
                        }
                    }
                }
                mail.set_posting_backlog(backlog, now);
                if has_wal { mail.wal.inherit(now); }
            });
        } else if !scope.is_network()
            && !scope.is_whole_drive()
            && store::can_capture(scope)
            && mft_baseline::ntfs_fast_available(scope).is_none()
        {
            // A folder can publish a bounded in-memory snapshot quickly.
            // Whole drives stream to storage from the first record.
            cold.push(index);
        } else {
            shared.edit(|mail| mail[index].bootstrap = Bootstrap::Complete);
        }
    }

    let budget = baseline::memory_budget();
    for index in cold {
        let scope = &scopes[index];
        let free = {
            let mut mail = shared.state.lock().unwrap_or_else(|error| error.into_inner());
            while mail[index].watching.is_none() && !shared.stopped() {
                mail = shared.wake.wait_timeout(mail, WRITER_WAIT)
                    .unwrap_or_else(|error| error.into_inner()).0;
            }
            if shared.stopped() { return; }
            let used = mail.iter().filter_map(|slot| slot.bootstrap.memory())
                .map(|snapshot| snapshot.memory_bytes()).sum::<usize>();
            let start = &mut mail[index];
            start.bootstrap = Bootstrap::Collecting;
            start.rescan = false;
            start.immediate = false;
            start.status.phase = LivePhase::Enumerating;
            start.status.check = Some(LiveCheck::Full);
            start.status.build_method = Some(LiveBuildMethod::Directories);
            budget.saturating_sub(used)
        };
        let captured = if let Some(_volume) = scope.volume_work() {
            baseline::collect(scope, shared, free, |entries, skipped| {
                shared.edit(|mail| {
                    mail[index].status.entries = entries;
                    mail[index].status.skipped = skipped;
                });
            })
        } else {
            Err("Native index volume is paused for removal".into())
        };
        if shared.stopped() { return; }
        shared.edit(|mail| {
            let mail = &mut mail[index];
            match captured {
                Ok(snapshot) => {
                    mail.status.entries = snapshot.len();
                    mail.status.skipped = snapshot.skipped;
                    mail.status.indexed_entries = Some(snapshot.len());
                    mail.status.memory_ready = true;
                    mail.status.phase = LivePhase::Finalizing;
                    mail.bootstrap = Bootstrap::Staged(Arc::new(snapshot));
                    mail.revision += 1;
                }
                Err(_) => {
                    mail.bootstrap = Bootstrap::Complete;
                    mail.require_rescan();
                    mail.immediate = true;
                    mail.status.phase = LivePhase::Queued;
                }
            }
        });
    }
}

fn scan_roots(scopes: &[Scope], indices: &[usize], shared: &Arc<Shared>) {
    pacing::enter_background();
    let _io_budget = io_budget::enter(shared.clone());
    let mut schedules = scopes
        .iter()
        .map(|_| ReconcileSchedule::new())
        .collect::<Vec<_>>();
    let mut recovery = scopes
        .iter()
        .map(|_| journal::Recovery::default())
        .collect::<Vec<_>>();
    let mut scan_skips = vec![0u64; scopes.len()];
    let mut ntfs_fast_retry_at = vec![Instant::now(); scopes.len()];
    let mut activity = None;
    let mut storage_available = Instant::now();
    let mut first_source = 0;
    'scan: while !shared.stopped() {
        let mut worked = false;
        let now = Instant::now();
        if now >= storage_available {
            // A volume can fill its USN journal even when there are no
            // filename notifications or while its next replay is scheduled later.
            // Skip redundant unprivileged volume handle opens when privileged
            // real-time USN overlay is already monitoring this drive!
            let active_overlays: Vec<bool> = {
                let state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
                indices.iter().map(|&idx| state[idx].overlay.active).collect()
            };
            for (&index, &overlay_active) in indices.iter().zip(&active_overlays) {
                if !overlay_active && let Some(_volume) = scopes[index].volume_work() {
                    recovery[index].refresh_pressure(&scopes[index], now);
                }
            }
        }
        let sample_disk = now >= storage_available && {
            let state = shared.state.lock().unwrap_or_else(|error| error.into_inner());
            indices.iter().any(|&index| {
                let mail = &state[index];
                mail.status.scanning || mail.pending_since.is_some() || mail.merge_due(now)
                    || mail.wal.due(now)
                    || (mail.overlay.active && mail.overlay.should_flush(now, mail.overlay_pressure))
                    || (!mail.overlay.active && mail.status.ready && recovery[index].periodic_due(now, false))
            })
        };
        let disk_busy = sample_disk
            && activity.get_or_insert_with(|| pacing::DiskActivity::start(now)).busy(now);
        if !sample_disk && now >= storage_available {
            activity = None;
        }
        let start = first_source;
        for offset in 0..indices.len() {
            if Instant::now() < storage_available {
                break;
            }
            let slot = (start + offset) % indices.len();
            let index = indices[slot];
            let scope = &scopes[index];
            if shared.stopped() {
                break 'scan;
            }
            let Some(_volume) = scope.volume_work() else { continue; };
            let capacity_pressure = recovery[index].under_pressure();
            let job = (|| {
                let mut mailboxes = shared.state.lock().unwrap_or_else(|error| error.into_inner());
                let now = Instant::now();
                let defer_full = mailboxes[index].can_defer_full() && indices.iter().copied().any(|peer| {
                    let other = &mailboxes[peer];
                    peer != index && other.status.ready && !other.force_full
                        && !recovery[peer].waiting_for_full()
                        && (other.wants_reconcile(recovery[peer].pending(), &schedules[peer], now)
                            || !other.rescan && other.watching == Some(true)
                                && recovery[peer].periodic_due(now, true))
                });
                let mail = &mut mailboxes[index];
                match &mail.bootstrap {
                    Bootstrap::Inspecting | Bootstrap::Collecting => return None,
                    Bootstrap::Staged(snapshot) => return Some(Work::SaveBaseline(snapshot.clone())),
                    Bootstrap::Complete => {}
                }
                let watches = mail.watching == Some(true);
                if !disk_busy && !capacity_pressure && mail.wal.due(now) {
                    return Some(Work::Checkpoint);
                }
                let continuing = recovery[index].pending() && !mail.force_full;
                let watcher_initialized = mail.watching.is_some();
                let first_local_build = !mail.status.ready && !scope.is_network();
                // Whole NTFS volumes exclusively use the fast MFT + USN engine — never fall back
                // to slow unprivileged ReadDir crawling when the NTFS service is awaiting authorization.
                // Skip probing the Named Pipe completely once the real-time overlay is active, and
                // throttle authorization wait probes to once per 10s instead of every 250ms!
                if !mail.overlay.active
                    && scope.is_whole_drive()
                    && mail.status.ntfs_volume
                    && (mail.wants_reconcile(continuing, &schedules[index], now) || !mail.status.ready)
                {
                    if now < ntfs_fast_retry_at[index] {
                        return None;
                    }
                    if mft_baseline::ntfs_fast_available(scope).is_none() {
                        ntfs_fast_retry_at[index] = now + Duration::from_secs(10);
                        if !mail.status.ready {
                            mail.status.scanning = false;
                            mail.status.phase = LivePhase::Retrying;
                            mail.status.detail =
                                Some("需要授权启用 NTFS 极速索引服务以建立全盘索引".into());
                        }
                        return None;
                    }
                }
                if mail.wants_reconcile(continuing, &schedules[index], now) {
                    if defer_full && recovery[index].waiting_for_full() {
                        return None;
                    }
                    // A validated journal pass keeps yielding between bounded
                    // slices. Apply the longer busy-disk policy when starting it.
                    if !continuing && !pacing::reconcile_due(disk_busy, mail.status.ready,
                        capacity_pressure || mail.requested, now.saturating_duration_since(schedules[index].next))
                    {
                        return None;
                    }
                    schedules[index].next = now;
                    if continuing {
                        return Some(Work::Reconcile {
                            mode: journal::Reconcile::Required, watcher_initialized, defer_full, first_local_build,
                        });
                    }
                    mail.immediate = false;
                    mail.requested = false;
                    mail.rescan = false;
                    mail.status.scanning = true;
                    mail.status.phase = LivePhase::Enumerating;
                    mail.status.entries = 0;
                    mail.status.skipped = 0;
                    mail.status.detail = None;
                    mail.status.journal_progress = None;
                    mail.clear_pending();
                    mail.overlay.reset();
                    mail.overlay_pressure = false;
                    let mode = if std::mem::take(&mut mail.force_full) {
                        journal::Reconcile::Forced(mail.ntfs_owner.take())
                    } else {
                        journal::Reconcile::Required
                    };
                    if mail.status.ntfs_volume {
                        mail.active_scan = Some(fm_contracts::Cancel::default());
                    }
                    return Some(Work::Reconcile { mode, watcher_initialized, defer_full, first_local_build });
                }
                if mail.overlay.active {
                    let urgent_flush = mail.overlay.is_urgent_flush(mail.overlay_pressure);
                    if (!disk_busy || urgent_flush)
                        && mail.overlay.should_flush(now, mail.overlay_pressure)
                    {
                        if let Some(flush) = mail.overlay.take_flush() {
                            let flush = Arc::new(flush);
                            mail.in_flight_overlay = Some(flush.clone());
                            return Some(Work::FlushOverlay(flush));
                        }
                    }
                    if !disk_busy && mail.merge_due(now) {
                        return Some(Work::MergePostings);
                    }
                    return None;
                }
                if mail.status.ready && watches && !mail.rescan
                    && recovery[index].periodic_due(now, disk_busy)
                {
                    if let Some(batch) = mail.take_batch() {
                        return Some(Work::Update(batch, true));
                    }
                    return Some(Work::Reconcile {
                        mode: journal::Reconcile::Periodic, watcher_initialized, defer_full: false, first_local_build: false,
                    });
                }
                let names = mail.pending_directories.is_some()
                    || mail.pending.values().any(|change| change.structural);
                if (!mail.rescan || mail.status.ready && watches)
                    && mail
                        .pending_since
                        .is_some_and(|at| capacity_pressure
                            || pacing::batch_due(now.duration_since(at), names, disk_busy))
                {
                    return mail.take_batch().map(|batch| Work::Update(batch, capacity_pressure));
                }
                if !disk_busy && mail.merge_due(now) {
                    return Some(Work::MergePostings);
                }
                None
            })();
            let Some(job) = job else {
                continue;
            };
            worked = true;
            first_source = (slot + 1) % indices.len();
            let saved_baseline = matches!(&job, Work::SaveBaseline(_));
            let first_local_build = saved_baseline || matches!(&job, Work::Reconcile { first_local_build: true, .. });
            let full = saved_baseline || matches!(&job, Work::Reconcile { .. });
            let forced = matches!(&job, Work::Reconcile { mode: journal::Reconcile::Forced(_), .. });
            let active_scan = shared.state.lock().unwrap_or_else(|error| error.into_inner())[index].active_scan.clone();
            let _scan = io_budget::with_scan_cancel(active_scan);
            let started = Instant::now();
            let mut replay_pending = false;
            store::take_wal_pages();
            let completed = (|| Some(match job {
                Work::SaveBaseline(snapshot) => {
                    let checkpoint = snapshot.checkpoint.clone();
                    let result = store::publish(scope, Job::Baseline(snapshot), index, shared.clone(), checkpoint, true);
                    if let Ok(publication) = &result {
                        recovery[index].note_baseline(publication, Duration::ZERO);
                    }
                    result.map(|publication| publication.skipped)
                }
                Work::Update(batch, true) => {
                    let result = recovery[index].update(scope, index, shared, batch);
                    replay_pending = result.is_ok() && recovery[index].under_pressure();
                    result
                }
                Work::Update(batch, false) => store::update(scope, Job::Changes(batch), index, shared.clone()),
                Work::FlushOverlay(flush) => {
                    if flush.rescan_overflow {
                        shared.edit(|mailboxes| {
                            let mail = &mut mailboxes[index];
                            mail.in_flight_overlay = None;
                            mail.overlay.reset();
                            mail.overlay_pressure = false;
                            mail.force_full = true;
                            mail.require_rescan();
                            mail.immediate = true;
                        });
                        return None;
                    }
                    let result = store::flush_overlay(scope, index, shared, &flush);
                    let interrupted = shared.interrupted();
                    let finished_at = Instant::now();
                    shared.edit(|mailboxes| {
                        let mail = &mut mailboxes[index];
                        mail.in_flight_overlay = None;
                        match result {
                            Ok(outcome) => {
                                mail.overlay.commit_flush(
                                    flush.cursor.clone(),
                                    finished_at,
                                    outcome.changed,
                                );
                                if !outcome.failed_rescan_dirs.is_empty() {
                                    mail.overlay.requeue_failed_rescan_dirs(
                                        scope,
                                        outcome.failed_rescan_dirs,
                                        finished_at,
                                    );
                                }
                                mail.overlay_pressure = false;
                            }
                            Err(_) if !interrupted => {
                                mail.overlay.reset();
                                mail.overlay_pressure = false;
                                mail.require_rescan();
                            }
                            Err(_) => {}
                        }
                    });
                    return None;
                }
                Work::Checkpoint => {
                    let done = store::checkpoint_wal(scope, shared).unwrap_or(false);
                    shared.edit(|mail| mail[index].wal.complete(done, Instant::now()));
                    return None;
                }
                Work::MergePostings => {
                    let merged = store::merge_postings(scope, shared);
                    release_idle_heap_pages();
                    shared.edit(|mail| {
                        let mail = &mut mail[index];
                        if let Ok(remaining) = merged {
                            mail.posting_backlog = remaining;
                        }
                        let interval = if merged.is_err() { POSTING_MERGE_DELAY }
                            else if mail.posting_backlog >= POSTING_MERGE_PRESSURE {
                                POSTING_MERGE_PRESSURE_INTERVAL
                            } else { POSTING_MERGE_INTERVAL };
                        mail.posting_merge_at = (mail.posting_backlog > POSTING_MERGE_RETAIN)
                            .then(|| Instant::now() + interval);
                    });
                    return None;
                }
                Work::Reconcile { mode, watcher_initialized, defer_full, .. } => {
                    use journal::Outcome;
                    match recovery[index].run(scope, index, shared, mode, watcher_initialized, defer_full) {
                        Outcome::Complete(result) => result,
                        Outcome::Pending => {
                            replay_pending = true;
                            return None;
                        }
                        Outcome::Idle => return None,
                        Outcome::DeferredFull => {
                            shared.edit(|mail| {
                                let mail = &mut mail[index];
                                mail.rescan = true;
                                mail.immediate = true;
                                mail.status.phase = LivePhase::Queued;
                                mail.status.check = None;
                                mail.status.journal_progress = None;
                                mail.status.entries = 0;
                                mail.status.skipped = 0;
                            });
                            return None;
                        }
                        Outcome::Gap => {
                            shared.edit(|mail| {
                                mail[index].require_rescan();
                                mail[index].immediate = true;
                            });
                            return None;
                        }
                        Outcome::WaitForWatcher => {
                            schedules[index].next = Instant::now() + WATCH_INTERVAL;
                            shared.edit(|mail| {
                                mail[index].status.phase = LivePhase::Queued;
                                mail[index].status.journal_progress = None;
                                mail[index].rescan = true;
                                if let journal::Reconcile::Forced(owner) = mode {
                                    mail[index].force_full = true;
                                    mail[index].ntfs_owner = mail[index].ntfs_owner.or(owner);
                                }
                            });
                            return None;
                        }
                    }
                }
            }))();
            if full {
                shared.edit(|mailboxes| {
                    let mail = &mut mailboxes[index];
                    mail.active_scan = None;
                    mail.status.ntfs_requested = mail.ntfs_owner.is_some();
                });
            }
            let now = Instant::now();
            let wal_pages = store::take_wal_pages();
            if wal_pages > 0 {
                shared.edit(|mail| mail[index].wal.record(wal_pages, now));
            }
            let cooldown = if replay_pending {
                pacing::replay_delay(disk_busy)
            } else if first_local_build && completed.as_ref().is_some_and(Result::is_ok) {
                // Continue the initial queue on the same background writer.
                Duration::ZERO
            } else {
                pacing::io_delay(now.duration_since(started), capacity_pressure)
            };
            storage_available = now + cooldown;
            if io_budget::volume_cancelled() {
                shared.edit(|mail| {
                    let slot = &mut mail[index];
                    slot.in_flight.take();
                    slot.require_rescan();
                    slot.status.scanning = false;
                    slot.status.phase = LivePhase::Queued;
                    slot.status.journal_progress = None;
                    slot.force_full |= forced;
                });
                continue;
            }
            let Some(completed) = completed else { continue; };
            if shared.stopped() {
                break 'scan;
            }
            let ready = completed.is_ok() || store::reusable(scope).is_ok_and(|state| state.is_some());
            shared.edit(|mailboxes| {
                let mail = &mut mailboxes[index];
                let in_flight = mail.in_flight.take();
                if matches!(in_flight.as_deref(), Some(Batch::Directories(_)))
                    || in_flight.is_some() && completed.is_err()
                {
                    mail.revision += 1;
                }
                mail.status.ready = ready;
                if saved_baseline {
                    mail.bootstrap = Bootstrap::Complete;
                    mail.status.memory_ready = false;
                    if !ready { mail.status.indexed_entries = None; }
                    mail.revision += 1;
                }
                if !full && completed.is_ok() && mail.rescan && mail.status.phase == LivePhase::Retrying {
                    // Applying known watcher events does not complete a failed reconciliation.
                    return;
                }
                let watchers_available = mail.watching == Some(true);
                if full && let Ok(skipped) = &completed {
                    scan_skips[index] = *skipped;
                }
                let failed = completed.is_err();
                if scope.is_network() {
                    if failed {
                        if ready {
                            // Keep cached NAS snapshot 100% searchable while NAS is offline or sleeping!
                            mail.status.offline = true;
                            mail.rescan = false;
                            mail.status.scanning = false;
                            mail.status.phase = LivePhase::Ready;
                            mail.status.journal_progress = None;
                            mail.status.detail = Some(
                                "NAS 离线或暂不可达，继续使用已缓存快照。".into(),
                            );
                            mail.next_network_sync = scope
                                .root
                                .refresh_policy
                                .interval()
                                .map(|iv| Instant::now() + iv.min(NETWORK_OFFLINE_RETRY));
                            schedules[index].next = Instant::now() + NETWORK_OFFLINE_RETRY;
                        } else {
                            mail.status.offline = true;
                            mail.rescan = true;
                            mail.status.scanning = false;
                            mail.status.phase = LivePhase::Retrying;
                            mail.status.journal_progress = None;
                            mail.status.detail = completed.err().map(|e| e.to_string());
                            mail.next_network_sync = None;
                            schedules[index].next = Instant::now() + NETWORK_OFFLINE_RETRY;
                        }
                        return;
                    }
                    mail.status.offline = false;
                    mail.rescan = false;
                    mail.status.scanning = false;
                    mail.status.journal_progress = None;
                    mail.status.phase = LivePhase::Ready;
                    mail.next_network_sync = scope
                        .root
                        .refresh_policy
                        .interval()
                        .map(|iv| Instant::now() + iv);
                    if let Ok(skipped) = completed {
                        mail.status.detail = (skipped > 0 || scan_skips[index] > 0)
                            .then(|| "部分无权限或临时变化的目录已跳过。".into());
                    }
                    return;
                }
                if full || failed && !mail.rescan {
                    let coverage = if failed {
                        Coverage::Failed
                    } else if mail.rescan && !mail.immediate {
                        if recovery[index].has_checkpoint() {
                            Coverage::GapWithJournal
                        } else {
                            Coverage::GapDuringScan
                        }
                    } else if !watchers_available {
                        Coverage::NoWatcher
                    } else {
                        Coverage::Current
                    };
                    schedules[index].complete(coverage, started.elapsed());
                }
                mail.status.detail = match completed {
                    Ok(_) if !watchers_available => Some(
                        "Change notifications are unavailable. The source is checked periodically."
                            .into(),
                    ),
                    Ok(skipped) => (skipped > 0 || scan_skips[index] > 0)
                        .then(|| "Some inaccessible or changed directories were skipped.".into()),
                    Err(error) => {
                        mail.rescan = true;
                        mail.force_full |= forced;
                        Some(error.to_string())
                    }
                };
                mail.status.scanning = mail.rescan;
                mail.status.journal_progress = None;
                mail.status.phase = if failed {
                    LivePhase::Retrying
                } else if mail.rescan {
                    LivePhase::Queued
                } else {
                    LivePhase::Ready
                };
            });
            if saved_baseline || full {
                release_idle_heap_pages();
            }
        }
        if !worked {
            let state = shared
                .state
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if !shared.stopped() {
                let _guard = shared.wake.wait_timeout(state, WRITER_WAIT);
            }
        }
    }
    // Clean shutdown: persist any dirty real-time overlay + cursor in one single
    // transaction and truncate the WAL back to 0 bytes so idle disk footprint stays minimal.
    let shutdown_shared = Shared {
        stop: AtomicBool::new(false),
        state: Mutex::new(Vec::new()),
        wake: Condvar::new(),
    };
    for &index in indices {
        if let Some(_volume) = scopes[index].volume_work() {
            let pending_flush = shared.edit(|mailboxes| {
                mailboxes[index].overlay.take_flush().map(Arc::new)
            });
            if let Some(flush) = pending_flush {
                if let Ok(outcome) =
                    store::flush_overlay(&scopes[index], index, &shutdown_shared, &flush)
                {
                    let now = Instant::now();
                    shared.edit(|mailboxes| {
                        mailboxes[index].overlay.commit_flush(
                            flush.cursor.clone(),
                            now,
                            outcome.changed,
                        );
                    });
                }
            } else {
                // A clean exit preserves any already verified, cursor-only progress.
                let _ = recovery[index].save_position(&scopes[index]);
            }
            if store::has_wal(&scopes[index]) {
                let _ = store::checkpoint_wal(&scopes[index], &shutdown_shared);
            }
        }
    }
}

#[cfg(windows)]
fn release_idle_heap_pages() {
    #[repr(C)]
    struct HeapOptimizeResourcesInformation {
        version: u32,
        flags: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn HeapSetInformation(
            heap_handle: *mut std::ffi::c_void,
            information_class: i32,
            information: *const std::ffi::c_void,
            information_length: usize,
        ) -> i32;
    }
    const HEAP_OPTIMIZE_RESOURCES: i32 = 3;
    let info = HeapOptimizeResourcesInformation { version: 1, flags: 0 };
    unsafe {
        let _ = HeapSetInformation(
            std::ptr::null_mut(),
            HEAP_OPTIMIZE_RESOURCES,
            std::ptr::from_ref(&info).cast(),
            std::mem::size_of_val(&info),
        );
    }
}

#[cfg(not(windows))]
fn release_idle_heap_pages() {}
