//! Own the persistent filename index in the launcher process.
use fm_application::lertaro_query;

#[path = "live_output_preference.rs"]
mod output_preference;
use fm_index::native_filename_index::{
    LiveBuildMethod, LiveCheck, LiveIndex, LiveJournalProgress, LivePhase, LiveRoot,
    NtfsIndexMode, RefreshPolicy,
};
use fm_platform_windows::{
    ntfs_service::{self, ServiceStatus},
    shell_commands::features::home::NetworkDrive,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

mod storage_usage;
mod service_probe;
pub(super) use service_probe::SetupOutcome;
use service_probe::ServiceProbe;

const NAMESPACE: &str = "native-filenames-v1";
const ROOTS_PREFERENCE: &str = "native_filename_roots_v1";
const NETWORK_ROOTS_PREFERENCE: &str = "native_network_roots_v1";
const EXCLUDED_PATHS_PREFERENCE: &str = "native_excluded_paths_v1";
const WHITELIST_PATHS_PREFERENCE: &str = "native_whitelist_paths_v1";
const MAX_TOTAL_ROOTS: usize = 64;
const MAX_FILTER_PATHS: usize = 128;
const QUICK_LIMIT: u32 = crate::search_ui::QUICK_FILE_LIMIT as u32 + 1;
const STORAGE_USAGE_INTERVAL: Duration = Duration::from_secs(3);
const STORAGE_USAGE_IDLE_INTERVAL: Duration = Duration::from_secs(300);
const NTFS_PROBE_INTERVAL: Duration = Duration::from_secs(60);
const RETIRED_INDEX_DIRECTORIES: [&str; 3] = ["compact-product-v1", "search-v4", "search-v4-fresh-r08"];
static ENABLED: AtomicBool = AtomicBool::new(false);
static CHANGED: AtomicBool = AtomicBool::new(false);
static REFRESH_NETWORK_DRIVES: AtomicBool = AtomicBool::new(false);
static VIEW: Mutex<View> = Mutex::new(View::new());
static COMMANDS: OnceLock<SyncSender<Command>> = OnceLock::new();
static PREFERENCES_RELOAD: Mutex<Option<IndexPreferences>> = Mutex::new(None);
static NTFS_CTL_BUSY: AtomicBool = AtomicBool::new(false);
static NTFS_CTL_ERROR: Mutex<Option<String>> = Mutex::new(None);
static NTFS_PROBE_NOW: AtomicBool = AtomicBool::new(false);

fn default_network_policy() -> RefreshPolicy {
    RefreshPolicy::NetworkEvery6Hours
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct NetworkRootConfig {
    pub path: PathBuf,
    #[serde(default = "default_network_policy")]
    pub refresh_policy: RefreshPolicy,
}

struct IndexPreferences {
    roots: Option<serde_json::Value>,
    network_roots: Option<serde_json::Value>,
    excluded_paths: Option<serde_json::Value>,
    whitelist_paths: Option<serde_json::Value>,
}

impl IndexPreferences {
    fn read(preferences: &fm_settings::Preferences) -> Self {
        Self {
            roots: preferences.extensions.get(ROOTS_PREFERENCE).cloned(),
            network_roots: preferences.extensions.get(NETWORK_ROOTS_PREFERENCE).cloned(),
            excluded_paths: preferences.extensions.get(EXCLUDED_PATHS_PREFERENCE).cloned(),
            whitelist_paths: preferences.extensions.get(WHITELIST_PATHS_PREFERENCE).cloned(),
        }
    }
}

enum Command {
    Rebuild(PathBuf),
    RebuildNtfs(PathBuf, isize),
    Retry(PathBuf),
    UnmuteDir(PathBuf, PathBuf),
    SetLocation(PathBuf),
    ReloadNtfsService,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum NtfsServiceMode {
    DirectAdmin,
    Running,
    Stopped,
    NotInstalled,
    Unavailable,
    #[default]
    Checking,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct NtfsServiceView {
    pub mode: NtfsServiceMode,
    #[serde(default)]
    pub setup: SetupOutcome,
    pub busy: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl NtfsServiceView {
    const fn new() -> Self {
        Self {
            mode: NtfsServiceMode::Checking,
            setup: SetupOutcome::Unknown,
            busy: false,
            service_pid: None,
            error: None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct View {
    pub sources: Vec<Source>,
    #[serde(default)]
    pub drives: Vec<PathBuf>,
    #[serde(default)]
    pub roots: Vec<PathBuf>,
    #[serde(default)]
    pub network_drives: Vec<NetworkDrive>,
    #[serde(default)]
    pub network_roots: Vec<NetworkRootConfig>,
    #[serde(default)]
    pub excluded_paths: Vec<PathBuf>,
    #[serde(default)]
    pub whitelist_paths: Vec<PathBuf>,
    pub location: Option<PathBuf>,
    #[serde(default)]
    pub storage_parent: Option<PathBuf>,
    pub started: bool,
    pub error: Option<String>,
    #[serde(default)]
    pub ntfs_service: NtfsServiceView,
}

impl View {
    const fn new() -> Self {
        Self {
            sources: Vec::new(),
            drives: Vec::new(),
            roots: Vec::new(),
            network_drives: Vec::new(),
            network_roots: Vec::new(),
            excluded_paths: Vec::new(),
            whitelist_paths: Vec::new(),
            location: None,
            storage_parent: None,
            started: false,
            error: None,
            ntfs_service: NtfsServiceView::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Source {
    pub root: PathBuf,
    pub ready: bool,
    #[serde(default)]
    pub memory_ready: bool,
    pub scanning: bool,
    pub can_rebuild: bool,
    #[serde(default)]
    pub ntfs_volume: bool,
    #[serde(default)]
    pub ntfs_requested: bool,
    pub detail: Option<String>,
    #[serde(default)]
    pub phase: LivePhase,
    #[serde(default)]
    pub entries: u64,
    #[serde(default)]
    pub skipped: u64,
    #[serde(default)]
    pub watching: bool,
    #[serde(default)]
    pub indexed_entries: Option<u64>,
    #[serde(default)]
    pub check: Option<LiveCheck>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_method: Option<LiveBuildMethod>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub journal_progress: Option<LiveJournalProgress>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Logical file lengths of the database and its sidecars.
    pub storage_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage_allocated_bytes: Option<u64>,
    #[serde(default)]
    pub network: bool,
    #[serde(default)]
    pub offline: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_synced_unix_ms: Option<u64>,
    #[serde(default)]
    pub refresh_policy: RefreshPolicy,
    #[serde(default)]
    pub ntfs_mode: NtfsIndexMode,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub auto_muted_dirs: Vec<PathBuf>,
}

pub(super) fn enable() {
    ENABLED.store(true, Ordering::Release);
}

pub(super) fn enabled() -> bool {
    ENABLED.load(Ordering::Acquire)
}

fn publish_view(view: View) {
    let mut current = VIEW.lock().unwrap_or_else(|error| error.into_inner());
    if *current != view {
        *current = view;
        CHANGED.store(true, Ordering::Release);
    }
}

pub(super) fn changed() -> bool {
    CHANGED.swap(false, Ordering::AcqRel)
}

pub(crate) fn refresh_network_drives() {
    REFRESH_NETWORK_DRIVES.store(true, Ordering::Release);
}

pub(super) fn unavailable(error: String) {
    crate::diagnostics::append(crate::diagnostics::Log::Index, &error);
    publish_view(View {
        started: true,
        error: Some(error),
        ..View::default()
    });
}

pub(super) fn status() -> View {
    VIEW.lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone()
}

pub(super) fn progress() -> crate::search_ui::QuickIndexProgress {
    use crate::search_ui::QuickIndexProgress::*;
    if !enabled() {
        return Ready;
    }
    let view = status();
    let ready = view.sources.iter().any(|source| source.ready);
    let scanning = !view.started
        || view.sources.iter().any(|source| {
            !source.network && source.scanning && source.phase != LivePhase::Retrying
        });
    match (ready, scanning) {
        (true, false) => Ready,
        (true, true) => Updating,
        (false, true) => Building,
        (false, false) => Unavailable,
    }
}

pub(super) struct Runtime {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

impl Runtime {
    pub(super) fn shutdown(self) {
        self.stop.store(true, Ordering::Release);
        self.thread.thread().unpark();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !self.thread.is_finished() && Instant::now() < deadline {
            self.thread.thread().unpark();
            thread::sleep(Duration::from_millis(20));
        }
        if self.thread.is_finished() {
            let _ = self.thread.join();
        }
    }
}

pub(super) fn start(
    profile: &fm_settings::profile_paths::Plan,
    preferences: &fm_settings::Preferences,
) -> Result<Runtime, String> {
    let preferences = IndexPreferences::read(preferences);
    let settings = profile.settings_directory.clone();
    let data = profile.data_directory.clone();
    let stop = Arc::new(AtomicBool::new(false));
    let stopping = stop.clone();
    let (commands, pending) = mpsc::sync_channel(32);
    COMMANDS
        .set(commands)
        .map_err(|_| "Native index already started")?;
    lertaro_query::set_native_coverage_complete(false);
    lertaro_query::publish_native_snapshots(&[], QUICK_LIMIT)?;
    let thread = thread::Builder::new()
        .name("fm-native-index-coordinator".into())
        .spawn(move || {
            output_preference::init(&settings);
            run(preferences, &pending, &stopping, &settings, &data);
        })
        .map_err(|error| error.to_string())?;
    Ok(Runtime { stop, thread })
}

pub(super) fn request_scan(root: PathBuf, retry: bool) -> Result<(), String> {
    let view = status();
    view.sources.iter().find(|source| source.root == root && source.can_rebuild
        && (retry || matches!(source.phase, LivePhase::Ready | LivePhase::Retrying)))
        .ok_or("所选索引位置不可用或正在扫描")?;
    if retry {
        send(Command::Retry(root))
    } else {
        send(Command::Rebuild(root))
    }
}

pub(super) fn request_ntfs_scan(root: PathBuf, owner: isize) -> Result<(), String> {
    status().sources.iter().find(|source| source.root == root && source.ntfs_volume
        && !source.ntfs_requested && source.can_rebuild)
        .ok_or("所选位置暂不能使用 NTFS 快速索引")?;
    send(Command::RebuildNtfs(root, owner))
}

pub(super) fn set_location(path: PathBuf) -> Result<(), String> {
    send(Command::SetLocation(path))
}

pub(super) fn unmute_dir(root: PathBuf, dir: PathBuf) -> Result<(), String> {
    send(Command::UnmuteDir(root, dir))
}

/// Trigger one-time UAC elevation to install & start `FilesMateNtfsService` in the background.
pub(super) fn enable_ntfs_service(owner_hwnd: isize) -> Result<(), String> {
    run_ntfs_service_control(owner_hwnd, true)
}

/// Trigger one-time UAC elevation to stop & uninstall `FilesMateNtfsService` in the background.
pub(super) fn disable_ntfs_service(owner_hwnd: isize) -> Result<(), String> {
    run_ntfs_service_control(owner_hwnd, false)
}

pub(super) fn ntfs_control_complete() -> Option<bool> {
    if NTFS_CTL_BUSY.load(Ordering::Acquire) {
        return None;
    }
    Some(NTFS_CTL_ERROR.lock().unwrap_or_else(|e| e.into_inner()).is_none())
}

fn run_ntfs_service_control(owner_hwnd: isize, enable: bool) -> Result<(), String> {
    if NTFS_CTL_BUSY
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return Err("NTFS 服务操作正在进行中，请稍候".into());
    }
    *NTFS_CTL_ERROR.lock().unwrap_or_else(|e| e.into_inner()) = None;
    {
        let mut cur = VIEW.lock().unwrap_or_else(|e| e.into_inner());
        cur.ntfs_service.busy = true;
        cur.ntfs_service.error = None;
    }
    CHANGED.store(true, Ordering::Release);
    thread::Builder::new()
        .name("fm-ntfs-service-ctl".into())
        .spawn(move || {
            let outcome = if enable {
                ntfs_service::install_and_start_elevated(owner_hwnd)
            } else {
                ntfs_service::uninstall_elevated(owner_hwnd)
            };
            let err = outcome.err();
            if let Some(msg) = &err {
                crate::diagnostics::append(crate::diagnostics::Log::Index, msg);
            }
            *NTFS_CTL_ERROR.lock().unwrap_or_else(|e| e.into_inner()) = err;
            NTFS_CTL_BUSY.store(false, Ordering::Release);
            NTFS_PROBE_NOW.store(true, Ordering::Release);
            if enable {
                let _ = send(Command::ReloadNtfsService);
            }
        })
        .map_err(|e| {
            NTFS_CTL_BUSY.store(false, Ordering::Release);
            fm_settings::localization::format("无法启动 NTFS 服务控制线程：{e}", &[("e", e.to_string())])
        })?;
    Ok(())
}

fn current_ntfs_service_view() -> NtfsServiceView {
    let status = ntfs_service::probe_status();
    let (mode, service_pid) = match status {
        ServiceStatus::DirectAdmin => (NtfsServiceMode::DirectAdmin, None),
        ServiceStatus::Running { pid } => (NtfsServiceMode::Running, (pid != 0).then_some(pid)),
        ServiceStatus::Unavailable => (NtfsServiceMode::Unavailable, None),
        ServiceStatus::Stopped => (NtfsServiceMode::Stopped, None),
        ServiceStatus::NotInstalled => (NtfsServiceMode::NotInstalled, None),
    };
    NtfsServiceView {
        mode,
        setup: SetupOutcome::Unknown,
        busy: NTFS_CTL_BUSY.load(Ordering::Acquire),
        service_pid,
        error: NTFS_CTL_ERROR
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone(),
    }
}

fn send(command: Command) -> Result<(), String> {
    COMMANDS
        .get()
        .ok_or("索引尚未启动")?
        .try_send(command)
        .map_err(|_| "索引正忙，请稍后重试".into())
}

pub(super) fn reload_preferences(preferences: &fm_settings::Preferences) {
    if enabled() {
        *PREFERENCES_RELOAD.lock().unwrap_or_else(|error| error.into_inner()) =
            Some(IndexPreferences::read(preferences));
    }
}

pub(super) fn save_roots(preferences: &mut fm_settings::Preferences, roots: &[PathBuf]) {
    if let Ok(value) = serde_json::to_value(roots) {
        preferences.extensions.insert(ROOTS_PREFERENCE.into(), value);
    }
}

pub(super) fn configured_roots(preferences: &fm_settings::Preferences) -> Option<Vec<PathBuf>> {
    serde_json::from_value(preferences.extensions.get(ROOTS_PREFERENCE)?.clone()).ok()
}

pub(super) fn save_network_roots(
    preferences: &mut fm_settings::Preferences,
    roots: &[NetworkRootConfig],
) {
    if let Ok(value) = serde_json::to_value(roots) {
        preferences
            .extensions
            .insert(NETWORK_ROOTS_PREFERENCE.into(), value);
    }
}

pub(super) fn configured_network_roots(
    preferences: &fm_settings::Preferences,
) -> Vec<NetworkRootConfig> {
    preferences
        .extensions
        .get(NETWORK_ROOTS_PREFERENCE)
        .and_then(|value| serde_json::from_value(value.clone()).ok())
        .unwrap_or_default()
}

pub(super) fn save_excluded_paths(preferences: &mut fm_settings::Preferences, paths: &[PathBuf]) {
    if let Ok(value) = serde_json::to_value(paths) {
        preferences
            .extensions
            .insert(EXCLUDED_PATHS_PREFERENCE.into(), value);
    }
}

pub(super) fn configured_excluded_paths(preferences: &fm_settings::Preferences) -> Vec<PathBuf> {
    preferences
        .extensions
        .get(EXCLUDED_PATHS_PREFERENCE)
        .and_then(|value| serde_json::from_value(value.clone()).ok())
        .unwrap_or_default()
}

pub(super) fn save_whitelist_paths(preferences: &mut fm_settings::Preferences, paths: &[PathBuf]) {
    if let Ok(value) = serde_json::to_value(paths) {
        preferences
            .extensions
            .insert(WHITELIST_PATHS_PREFERENCE.into(), value);
    }
}

pub(super) fn configured_whitelist_paths(preferences: &fm_settings::Preferences) -> Vec<PathBuf> {
    preferences
        .extensions
        .get(WHITELIST_PATHS_PREFERENCE)
        .and_then(|value| serde_json::from_value(value.clone()).ok())
        .unwrap_or_default()
}

/// Normalize and validate a user-entered NAS / SMB UNC path (`\\192.168.1.88\share`) or mapped network drive (`Z:\`).
pub(super) fn normalize_network_path(raw: &str) -> Result<PathBuf, String> {
    use std::path::{Component, Prefix};
    let trimmed = raw.trim().trim_matches('"').trim();
    if trimmed.is_empty() {
        return Err(fm_settings::localization::tr("请输入 NAS 共享路径（如 \\\\192.168.1.88\\Media 或 Z:\\）").into());
    }
    let normalized = trimmed.replace('/', "\\");
    let path = PathBuf::from(&normalized);
    if !path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, Component::ParentDir))
    {
        return Err(fm_settings::localization::tr("请输入完整的网络路径（如 \\\\NAS\\共享名 或映射盘符 Z:\\）").into());
    }
    let mut parts = path.components();
    match parts.next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
                if server.is_empty() || share.is_empty() {
                    return Err(fm_settings::localization::tr("UNC 路径需包含主机名与共享名（如 \\\\192.168.1.88\\Media）").into());
                }
                let clean = normalized.trim_end_matches('\\');
                Ok(PathBuf::from(clean))
            }
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
                let tail_has_normal = parts.any(|p| matches!(p, Component::Normal(_)));
                if tail_has_normal {
                    Ok(PathBuf::from(normalized.trim_end_matches('\\')))
                } else {
                    Ok(PathBuf::from(format!("{}:\\", (letter as char).to_ascii_uppercase())))
                }
            }
            _ => Err(fm_settings::localization::tr("不支持的路径前缀，请使用 \\\\主机\\共享 或映射盘符").into()),
        },
        _ => Err(fm_settings::localization::tr("请输入完整的网络路径（如 \\\\NAS\\共享名 或映射盘符 Z:\\）").into()),
    }
}

fn run(
    mut preferences: IndexPreferences,
    pending: &Receiver<Command>,
    stop: &AtomicBool,
    settings: &Path,
    data: &Path,
) {
    let mut parent = output_preference::saved();
    let mut view = View::default();
    let mut live: Option<LiveIndex> = None;
    let mut unavailable = Vec::new();
    let mut apply = true;
    let mut published = Vec::new();
    let mut coverage = false;
    let mut next_usage = Instant::now();
    let mut next_ntfs_probe = Instant::now();
    let mut service_probe = ServiceProbe::new(data);
    let mut cached_ntfs_view = NtfsServiceView::new();
    let mut retired_cleanup_started = false;
    let mut measured_usage = BTreeMap::new();
    let mut was_scanning = false;
    let mut last_storage_epoch = fm_index::native_filename_index::storage_usage_epoch();
    while !stop.load(Ordering::Acquire) {
        if REFRESH_NETWORK_DRIVES.swap(false, Ordering::AcqRel)
            && let Ok(drives) = fm_platform_windows::shell_commands::features::home::network_drives()
        {
            view.network_drives = drives;
            publish_view(view.clone());
        }
        if NTFS_PROBE_NOW.swap(false, Ordering::AcqRel) || Instant::now() >= next_ntfs_probe {
            let prev_mode = cached_ntfs_view.mode;
            cached_ntfs_view = service_probe.sample(current_ntfs_service_view());
            next_ntfs_probe = Instant::now() + service_probe.interval();
            if !matches!(prev_mode, NtfsServiceMode::Running | NtfsServiceMode::DirectAdmin)
                && matches!(
                    cached_ntfs_view.mode,
                    NtfsServiceMode::Running | NtfsServiceMode::DirectAdmin
                )
            {
                apply = true;
            }
        } else {
            cached_ntfs_view.busy = NTFS_CTL_BUSY.load(Ordering::Acquire);
            cached_ntfs_view.error = NTFS_CTL_ERROR
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
        }
        view.ntfs_service = cached_ntfs_view.clone();
        let changed = PREFERENCES_RELOAD.lock().unwrap_or_else(|error| error.into_inner()).take();
        if let Some(changed) = changed {
            apply |= preferences.roots != changed.roots
                || preferences.network_roots != changed.network_roots
                || preferences.excluded_paths != changed.excluded_paths
                || preferences.whitelist_paths != changed.whitelist_paths;
            preferences = changed;
        }
        if apply {
            apply = false;
            lertaro_query::set_native_coverage_complete(false);
            coverage = false;
            let _ = lertaro_query::publish_native_snapshots(&[], QUICK_LIMIT);
            published.clear();
            // Dropping the old writer stops it before opening the same stores again.
            drop(live.take());
            measured_usage.clear();
            next_usage = Instant::now();
            let location = storage_location(parent.as_deref(), settings, data);
            view = View {
                location: Some(location.clone()),
                storage_parent: parent.clone(),
                ntfs_service: cached_ntfs_view.clone(),
                ..View::default()
            };
            publish_view(view.clone());
            let result = (|| {
                view.drives = fm_platform_windows::shell_commands::features::home::local_fixed_drives()?;
                view.network_drives = fm_platform_windows::shell_commands::features::home::network_drives().unwrap_or_default();
                view.roots = match preferences.roots.clone() {
                    Some(value) => serde_json::from_value(value).map_err(|error| error.to_string())?,
                    None => view.drives.clone(),
                };
                view.network_roots = match preferences.network_roots.clone() {
                    Some(value) => serde_json::from_value(value).unwrap_or_default(),
                    None => Vec::new(),
                };
                view.excluded_paths = match preferences.excluded_paths.clone() {
                    Some(value) => serde_json::from_value(value).unwrap_or_default(),
                    None => Vec::new(),
                };
                view.whitelist_paths = match preferences.whitelist_paths.clone() {
                    Some(value) => serde_json::from_value(value).unwrap_or_default(),
                    None => Vec::new(),
                };
                output_preference::check(parent.as_deref().unwrap_or(data))?;
                let (mut sources, mut missing) = prepare_sources(
                    &view.roots,
                    &view.drives,
                    &view.excluded_paths,
                    &view.whitelist_paths,
                    settings,
                    data,
                    &location,
                )?;
                let (net_sources, net_missing) = prepare_network_sources(
                    &view.network_roots,
                    sources.len(),
                    &view.excluded_paths,
                    settings,
                    data,
                    &location,
                )?;
                sources.extend(net_sources);
                missing.extend(net_missing);
                unavailable = missing;
                // Delete any obsolete pre-v8 native filename stores immediately before starting
                // so upgrading users reclaim hundreds of MB right away and build fresh v8 cleanly.
                remove_obsolete_native_stores(&location);
                let index = LiveIndex::start(sources).map_err(|error| error.to_string())?;
                live = Some(index);
                if !retired_cleanup_started {
                    let (data, settings, location) = (data.to_owned(), settings.to_owned(), location.clone());
                    retired_cleanup_started = thread::Builder::new().name("fm-retire-old-search-index".into())
                        .spawn(move || remove_retired_indexes(&data, &settings, &location)).is_ok();
                }
                Ok::<(), String>(())
            })();
            view.started = true;
            view.error = result.err();
            if let Some(error) = &view.error {
                crate::diagnostics::append(crate::diagnostics::Log::Index, error);
            }
        }
        if let Some(live) = &live {
            let status = live.status();
            let now_scanning = status.iter().any(|source| source.scanning);
            let storage_epoch = fm_index::native_filename_index::storage_usage_epoch();
            if (was_scanning && !now_scanning) || storage_epoch != last_storage_epoch {
                next_usage = Instant::now();
                last_storage_epoch = storage_epoch;
            }
            was_scanning = now_scanning;
            if Instant::now() >= next_usage {
                let released = lertaro_query::release_idle_native_readers();
                if released > 0 {
                    crate::record(serde_json::json!({
                        "event": "native_filename_read_caches_released", "sources": released,
                    }));
                }
                measured_usage = status.iter().map(|source| {
                    (source.storage.clone(), storage_usage::store_bytes(&source.storage))
                }).collect();
                next_usage = Instant::now() + if now_scanning {
                    STORAGE_USAGE_INTERVAL
                } else {
                    STORAGE_USAGE_IDLE_INTERVAL
                };
            }
            let mut searchable: Vec<_> = status.iter().filter(|source| source.ready || source.memory_ready)
                .map(|source| source.storage.clone()).collect();
            searchable.sort_unstable();
            if searchable != published {
                match lertaro_query::publish_native_sources(&searchable, QUICK_LIMIT, Some(live)) {
                    Ok(()) => published = searchable,
                    Err(error) => view.error = Some(error),
                }
            }
            let complete = unavailable.is_empty()
                && !status.is_empty()
                && published.len() == status.len()
                && status.iter().all(|source| {
                    source.ready && !source.scanning && (source.network || source.watching)
                });
            if coverage != complete {
                lertaro_query::set_native_coverage_complete(complete);
                coverage = complete;
            }
            view.sources = status.into_iter().map(|source| {
                let usage = measured_usage.get(&source.storage).copied().unwrap_or_default();
                let attached = published.binary_search(&source.storage).is_ok();
                Source {
                    ready: (source.ready || source.memory_ready) && attached,
                    memory_ready: source.memory_ready && attached,
                    root: source.root,
                    scanning: source.scanning,
                    can_rebuild: true,
                    ntfs_volume: source.ntfs_volume,
                    ntfs_requested: source.ntfs_requested,
                    detail: source.detail,
                    phase: source.phase,
                    entries: source.entries,
                    skipped: source.skipped,
                    watching: source.watching,
                    indexed_entries: source.indexed_entries,
                    check: source.check,
                    build_method: source.build_method,
                    journal_progress: source.journal_progress,
                    storage_bytes: usage.logical,
                    storage_allocated_bytes: usage.allocated,
                    network: source.network,
                    offline: source.offline,
                    last_synced_unix_ms: source.last_synced_unix_ms,
                    refresh_policy: source.refresh_policy,
                    ntfs_mode: source.ntfs_mode,
                    auto_muted_dirs: source.auto_muted_dirs,
                }
            }).chain(unavailable.iter().cloned()).collect();
        }
        publish_view(view.clone());
        for command in pending.try_iter() {
            let result = match command {
                Command::Rebuild(root) => live.as_ref().ok_or_else(|| "索引暂不可用".to_owned())
                    .and_then(|index| index.rebuild(&root).map_err(|error| error.to_string())),
                Command::RebuildNtfs(root, owner) => live.as_ref().ok_or_else(|| "索引暂不可用".to_owned())
                    .and_then(|index| index.rebuild_ntfs(&root, owner).map_err(|error| error.to_string())),
                Command::Retry(root) => live.as_ref().ok_or_else(|| "索引尚未就绪".to_owned())
                    .and_then(|index| index.retry(&root).map_err(|error| error.to_string())),
                Command::UnmuteDir(root, dir) => live.as_ref().ok_or_else(|| "索引暂不可用".to_owned())
                    .and_then(|index| index.unmute_dir(&root, &dir).map_err(|error| error.to_string())),
                Command::SetLocation(path) => (|| {
                    if !view.drives.iter().any(|drive| contains(drive, &path))
                        || !fs::symlink_metadata(&path).is_ok_and(|entry| entry.is_dir())
                        || path.components().any(|part| matches!(part, std::path::Component::ParentDir)) {
                        return Err("请选择现有的本地索引保存目录".into());
                    }
                    let location = storage_location(Some(&path), settings, data);
                    if RETIRED_INDEX_DIRECTORIES.iter().any(|name| contains(&data.join(name), &location)) {
                        return Err("请选择其他索引保存位置".into());
                    }
                    check_storage(&path)?;
                    create_storage(&location)?;
                    output_preference::set(&path)?;
                    apply |= view.location.as_ref() != Some(&location) || live.is_none();
                    view.storage_parent = Some(path.clone());
                    parent = Some(path);
                    Ok(())
                })(),
                Command::ReloadNtfsService => {
                    service_probe.restart();
                    cached_ntfs_view = service_probe.sample(current_ntfs_service_view());
                    next_ntfs_probe = Instant::now() + service_probe.interval();
                    view.ntfs_service = cached_ntfs_view.clone();
                    if matches!(
                        cached_ntfs_view.mode,
                        NtfsServiceMode::Running | NtfsServiceMode::DirectAdmin
                    ) {
                        apply = true;
                    }
                    Ok(())
                }
            };
            view.error = result.err();
            if let Some(error) = &view.error {
                crate::diagnostics::append(crate::diagnostics::Log::Index, error);
            }
        }
        thread::park_timeout(Duration::from_millis(200));
    }
}

const NATIVE_INDEX_APP_ID: i32 = 0x464d_4e49; // "FMNI"
const CURRENT_NATIVE_FORMAT_VERSION: i32 = 9;

/// Immediately delete any obsolete (`user_version < 8`) FilesMate filename index databases
/// and their WAL/SHM/journal sidecars inside `location` before starting `LiveIndex`.
fn remove_obsolete_native_stores(location: &Path) {
    use std::io::Read as _;
    use std::os::windows::fs::OpenOptionsExt as _;

    if check_storage(location).is_err() {
        return;
    }
    let Ok(entries) = fs::read_dir(location) else {
        return;
    };
    const SQLITE_MAGIC: &[u8; 16] = b"SQLite format 3\0";
    const COMPANIONS: [&str; 3] = [
        "filenames.sqlite-wal",
        "filenames.sqlite-shm",
        "filenames.sqlite-journal",
    ];
    for entry in entries.flatten() {
        let dir = entry.path();
        if !fs::symlink_metadata(&dir)
            .is_ok_and(|meta| meta.is_dir() && meta.file_attributes() & 0x400 == 0)
            || check_storage(&dir).is_err()
        {
            continue;
        }
        let db_path = dir.join("filenames.sqlite");
        let Ok(meta) = fs::symlink_metadata(&db_path) else {
            continue;
        };
        if !meta.is_file() || meta.file_attributes() & 0x400 != 0 {
            continue;
        }
        // Open exclusively (share_mode = 0) so we never touch a DB currently in use.
        let Ok(mut file) = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .custom_flags(0x0020_0000) // FILE_FLAG_OPEN_REPARSE_POINT
            .open(&db_path)
        else {
            continue;
        };
        let mut header = [0u8; 100];
        let is_obsolete = if file.read_exact(&mut header).is_ok() {
            let magic_ok = &header[0..16] == SQLITE_MAGIC;
            let user_version = i32::from_be_bytes([header[60], header[61], header[62], header[63]]);
            let app_id = i32::from_be_bytes([header[68], header[69], header[70], header[71]]);
            magic_ok && app_id == NATIVE_INDEX_APP_ID && user_version < CURRENT_NATIVE_FORMAT_VERSION
        } else {
            false
        };
        drop(file);
        if !is_obsolete {
            continue;
        }
        let mut removed_all = true;
        for name in COMPANIONS {
            let sidecar = dir.join(name);
            if let Ok(sm) = fs::symlink_metadata(&sidecar)
                && sm.is_file()
                && sm.file_attributes() & 0x400 == 0
                && let Err(err) = fs::remove_file(&sidecar)
                && err.kind() != std::io::ErrorKind::NotFound
            {
                removed_all = false;
            }
        }
        if let Err(err) = fs::remove_file(&db_path)
            && err.kind() != std::io::ErrorKind::NotFound
        {
            removed_all = false;
            crate::diagnostics::append(
                crate::diagnostics::Log::Index,
                &format!("Could not remove obsolete index {}: {err}", db_path.display()),
            );
        }
        if removed_all {
            let _ = fs::remove_dir(&dir);
        }
    }
}

fn remove_retired_indexes(data: &Path, settings: &Path, location: &Path) {
    if check_storage(data).is_err() { return; }
    for name in RETIRED_INDEX_DIRECTORIES {
        let retired = data.join(name);
        if contains(&retired, location) || contains(&retired, settings)
            || !fs::symlink_metadata(&retired).is_ok_and(|meta| meta.is_dir() && meta.file_attributes() & 0x400 == 0)
            || check_storage(&retired).is_err()
        {
            continue;
        }
        // Windows remove_dir_all does not traverse directory links within the retired tree.
        if let Err(error) = fs::remove_dir_all(&retired) && error.kind() != std::io::ErrorKind::NotFound {
            crate::diagnostics::append(crate::diagnostics::Log::Index,
                &format!("Could not remove retired index {}: {error}", retired.display()));
        }
    }
}

/// Read only the stores owned by this profile. Never start the live indexer from MCP.
pub(crate) fn search_stores(settings: &Path, data: &Path) -> Vec<PathBuf> {
    output_preference::init(settings);
    let parent = output_preference::saved();
    if output_preference::check(parent.as_deref().unwrap_or(data)).is_err() {
        return Vec::new();
    }
    let location = storage_location(parent.as_deref(), settings, data);
    if check_storage(&location).is_err() { return Vec::new(); }
    fs::read_dir(location).into_iter().flatten().flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path()).filter(|p| check_storage(p).is_ok()).collect()
}

fn storage_location(parent: Option<&Path>, settings: &Path, data: &Path) -> PathBuf {
    let Some(parent) = parent.filter(|path| path_key(path) != path_key(data)) else {
        return data.join(NAMESPACE);
    };
    let key = format!("{:x}", Sha256::digest(path_key(settings).as_bytes()));
    parent.join(NAMESPACE).join(&key[..16])
}

fn create_storage(path: &Path) -> Result<(), String> {
    check_storage(path)?;
    fs::create_dir_all(path).map_err(|error| error.to_string())?;
    check_storage(path)
}

fn prepare_sources(
    roots: &[PathBuf],
    fixed: &[PathBuf],
    user_excluded: &[PathBuf],
    user_whitelist: &[PathBuf],
    settings: &Path,
    data: &Path,
    location: &Path,
) -> Result<(Vec<LiveRoot>, Vec<Source>), String> {
    if roots.len() > 26 {
        return Err("最多选择 26 个索引位置".into());
    }
    // The profile namespace is private to this index; never follow a junction
    // placed where an owned directory is expected.
    create_storage(location)?;
    let system_excluded = vec![settings.to_owned(), data.to_owned(), location.to_owned()];
    let mut seen = BTreeSet::new();
    let mut sources = Vec::new();
    let mut unavailable = Vec::new();
    for root in roots {
        if !root.is_absolute()
            || root
                .components()
                .any(|part| matches!(part, std::path::Component::ParentDir))
            || !fixed.iter().any(|drive| contains(drive, root))
            || system_excluded.iter().any(|directory| contains(directory, root))
        {
            unavailable.push(unavailable_source(root));
            continue;
        }
        if roots.iter().any(|other| path_key(other) != path_key(root) && contains(other, root)) {
            continue;
        }
        let entry = match fm_application::ReadScope::ordinary().inspect(root) {
            Ok(entry) if entry.is_dir && !entry.is_link => entry,
            _ => {
                unavailable.push(unavailable_source(root));
                continue;
            }
        };
        if !seen.insert((entry.file.id.volume, entry.file.id.object)) {
            continue;
        }
        let key = Sha256::digest(path_key(&entry.file.path).as_bytes());
        let storage = location.join(format!(
            "{:x}-{:x}-{key:x}",
            entry.file.id.volume, entry.file.id.object
        ));
        check_storage(&storage)?;
        let mut root_excluded = system_excluded.clone();
        for path in user_excluded.iter().take(MAX_FILTER_PATHS) {
            if path.is_absolute()
                && !path.components().any(|part| matches!(part, std::path::Component::ParentDir))
                && contains(&entry.file.path, path)
                && !contains(path, &entry.file.path)
            {
                root_excluded.push(path.clone());
            }
        }
        let root_whitelist: Vec<PathBuf> = user_whitelist
            .iter()
            .take(MAX_FILTER_PATHS)
            .filter(|path| {
                path.is_absolute()
                    && !path.components().any(|part| matches!(part, std::path::Component::ParentDir))
                    && contains(&entry.file.path, path)
            })
            .cloned()
            .collect();
        sources.push(
            LiveRoot::local(entry.file.path, storage, root_excluded)
                .with_auto_mute_whitelist(root_whitelist),
        );
    }
    Ok((sources, unavailable))
}

fn prepare_network_sources(
    configs: &[NetworkRootConfig],
    existing_count: usize,
    user_excluded: &[PathBuf],
    settings: &Path,
    data: &Path,
    location: &Path,
) -> Result<(Vec<LiveRoot>, Vec<Source>), String> {
    if existing_count + configs.len() > MAX_TOTAL_ROOTS {
        return Err(fm_settings::localization::format("最多选择 {MAX_TOTAL_ROOTS} 个索引位置", &[("MAX_TOTAL_ROOTS", MAX_TOTAL_ROOTS.to_string())]));
    }
    let system_excluded = vec![settings.to_owned(), data.to_owned(), location.to_owned()];
    let mut seen_keys = BTreeSet::new();
    let mut sources = Vec::new();
    let mut unavailable = Vec::new();
    for cfg in configs {
        let Ok(clean) = normalize_network_path(&cfg.path.to_string_lossy()) else {
            unavailable.push(unavailable_network_source(&cfg.path, cfg.refresh_policy));
            continue;
        };
        let norm_key = path_key(&clean);
        if !seen_keys.insert(norm_key.clone()) {
            continue;
        }
        if configs.iter().any(|other| {
            let other_key = path_key(&other.path);
            other_key != norm_key && contains(&other.path, &clean)
        }) {
            continue;
        }
        let digest = format!("{:x}", Sha256::digest(norm_key.as_bytes()));
        let storage = location.join(format!("net-{}", &digest[..24]));
        check_storage(&storage)?;
        let policy = if cfg.refresh_policy.is_network() {
            cfg.refresh_policy
        } else {
            RefreshPolicy::NetworkEvery6Hours
        };
        let mut root_excluded = system_excluded.clone();
        for path in user_excluded.iter().take(MAX_FILTER_PATHS) {
            if path.is_absolute()
                && !path.components().any(|part| matches!(part, std::path::Component::ParentDir))
                && contains(&clean, path)
                && !contains(path, &clean)
            {
                root_excluded.push(path.clone());
            }
        }
        sources.push(LiveRoot::network(clean, storage, root_excluded, policy));
    }
    Ok((sources, unavailable))
}

fn unavailable_source(root: &Path) -> Source {
    Source { root: root.to_owned(), ready: false, memory_ready: false, scanning: false, can_rebuild: false,
        ntfs_volume: false, ntfs_requested: false,
        detail: None, phase: LivePhase::Retrying, entries: 0, skipped: 0, watching: false,
        indexed_entries: None, check: None, build_method: None, journal_progress: None,
        storage_bytes: None, storage_allocated_bytes: None,
        network: false, offline: false, last_synced_unix_ms: None,
        refresh_policy: RefreshPolicy::LocalRealtime, ntfs_mode: NtfsIndexMode::Standard,
        auto_muted_dirs: Vec::new() }
}

fn unavailable_network_source(root: &Path, policy: RefreshPolicy) -> Source {
    Source { root: root.to_owned(), ready: false, memory_ready: false, scanning: false, can_rebuild: false,
        ntfs_volume: false, ntfs_requested: false,
        detail: Some("无效的网络共享路径".into()), phase: LivePhase::Retrying, entries: 0, skipped: 0, watching: false,
        indexed_entries: None, check: None, build_method: None, journal_progress: None,
        storage_bytes: None, storage_allocated_bytes: None,
        network: true, offline: true, last_synced_unix_ms: None,
        refresh_policy: if policy.is_network() { policy } else { RefreshPolicy::NetworkEvery6Hours },
        ntfs_mode: NtfsIndexMode::Standard,
        auto_muted_dirs: Vec::new() }
}

fn path_key(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('/', "\\");
    let display = if let Some(rest) = raw
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| raw.strip_prefix(r"\\?\unc\"))
    {
        format!(r"\\{rest}")
    } else {
        crate::ui_elided_label::directory_label::display(&raw)
    };
    display.trim_end_matches('\\').to_lowercase()
}

pub(super) fn contains(base: &Path, candidate: &Path) -> bool {
    let base = path_key(base);
    let candidate = path_key(candidate);
    candidate == base
        || candidate
            .strip_prefix(&base)
            .is_some_and(|suffix| suffix.starts_with('\\'))
}

fn check_storage(path: &Path) -> Result<(), String> {
    for ancestor in path.ancestors().filter(|p| !p.as_os_str().is_empty()) {
        match fs::symlink_metadata(ancestor) {
            Ok(metadata) => {
                if metadata.is_dir() && metadata.file_attributes() & 0x400 == 0
                    && fs::canonicalize(ancestor).is_ok_and(|physical| path_key(&physical) == path_key(ancestor)) {
                    return Ok(());
                }
                return Err(fm_settings::localization::format("索引数据目录无效：{}", &[("0", (ancestor.display()).to_string())]));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    Err(fm_settings::localization::format("索引数据目录无效：{}", &[("0", (path.display()).to_string())]))
}
