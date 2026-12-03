//! Own the persistent filename index in the launcher process.
use fm_application::lertaro_query;
use fm_index::native_filename_index::{LiveCheck, LiveIndex, LiveJournalProgress, LivePhase, LiveRoot};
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

const NAMESPACE: &str = "native-filenames-v1";
const ROOTS_PREFERENCE: &str = "native_filename_roots_v1";
const QUICK_LIMIT: u32 = crate::search_ui::QUICK_FILE_LIMIT as u32 + 1;
const STORAGE_USAGE_INTERVAL: Duration = Duration::from_secs(3);
const STORAGE_USAGE_IDLE_INTERVAL: Duration = Duration::from_secs(30);
const RETIRED_INDEX_DIRECTORIES: [&str; 3] = ["compact-product-v1", "search-v4", "search-v4-fresh-r08"];
static ENABLED: AtomicBool = AtomicBool::new(false);
static CHANGED: AtomicBool = AtomicBool::new(false);
static VIEW: Mutex<View> = Mutex::new(View::new());
static COMMANDS: OnceLock<SyncSender<Command>> = OnceLock::new();
static PREFERENCES_RELOAD: Mutex<Option<IndexPreferences>> = Mutex::new(None);

struct IndexPreferences {
    roots: Option<serde_json::Value>,
}

impl IndexPreferences {
    fn read(preferences: &fm_settings::Preferences) -> Self {
        Self {
            roots: preferences.extensions.get(ROOTS_PREFERENCE).cloned(),
        }
    }
}

enum Command {
    Rebuild(PathBuf),
    Retry(PathBuf),
    SetLocation(PathBuf),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct View {
    pub sources: Vec<Source>,
    #[serde(default)]
    pub drives: Vec<PathBuf>,
    #[serde(default)]
    pub roots: Vec<PathBuf>,
    pub location: Option<PathBuf>,
    #[serde(default)]
    pub storage_parent: Option<PathBuf>,
    pub started: bool,
    pub error: Option<String>,
}

impl View {
    const fn new() -> Self {
        Self {
            sources: Vec::new(),
            drives: Vec::new(),
            roots: Vec::new(),
            location: None,
            storage_parent: None,
            started: false,
            error: None,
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
    pub journal_progress: Option<LiveJournalProgress>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Logical file lengths of the database and its sidecars.
    pub storage_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage_allocated_bytes: Option<u64>,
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

pub(super) fn unavailable(error: String) {
    crate::diagnostics::append(crate::diagnostics::Log::Index, &error);
    publish_view(View {
        started: true,
        error: Some(error),
        ..View::default()
    });
}

pub(super) fn status() -> View {
    if crate::search_process::manager() {
        return crate::search_process_index::observe(|view| view.native.clone())
            .unwrap_or_default();
    }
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
    let scanning = !view.started || view.sources.iter().any(|source| source.scanning && source.phase != LivePhase::Retrying);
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
        let _ = self.thread.join();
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
            crate::lertaro_live_ui::output_preference::init(&settings);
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

pub(super) fn set_location(path: PathBuf) -> Result<(), String> {
    send(Command::SetLocation(path))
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

fn run(
    mut preferences: IndexPreferences,
    pending: &Receiver<Command>,
    stop: &AtomicBool,
    settings: &Path,
    data: &Path,
) {
    use crate::lertaro_live_ui::output_preference;
    let mut parent = output_preference::saved();
    let mut view = View::default();
    let mut live: Option<LiveIndex> = None;
    let mut unavailable = Vec::new();
    let mut apply = true;
    let mut published = Vec::new();
    let mut coverage = false;
    let mut next_usage = Instant::now();
    let mut retired_cleanup_started = false;
    let mut measured_usage = BTreeMap::new();
    while !stop.load(Ordering::Acquire) {
        let changed = PREFERENCES_RELOAD.lock().unwrap_or_else(|error| error.into_inner()).take();
        if let Some(changed) = changed {
            apply |= preferences.roots != changed.roots;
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
            view = View { location: Some(location.clone()), storage_parent: parent.clone(), ..View::default() };
            publish_view(view.clone());
            let result = (|| {
                view.drives = fm_platform_windows::shell_commands::features::home::local_fixed_drives()?;
                view.roots = match preferences.roots.clone() {
                    Some(value) => serde_json::from_value(value).map_err(|error| error.to_string())?,
                    None => view.drives.clone(),
                };
                output_preference::check(parent.as_deref().unwrap_or(data))?;
                let (sources, missing) = prepare_sources(&view.roots, &view.drives, settings, data, &location)?;
                unavailable = missing;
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
                next_usage = Instant::now() + if status.iter().any(|source| source.scanning) {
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
                && status.iter().all(|source| source.ready && source.watching && !source.scanning);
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
                    detail: source.detail,
                    phase: source.phase,
                    entries: source.entries,
                    skipped: source.skipped,
                    watching: source.watching,
                    indexed_entries: source.indexed_entries,
                    check: source.check,
                    journal_progress: source.journal_progress,
                    storage_bytes: usage.logical,
                    storage_allocated_bytes: usage.allocated,
                }
            }).chain(unavailable.iter().cloned()).collect();
        }
        publish_view(view.clone());
        for command in pending.try_iter() {
            let result = match command {
                Command::Rebuild(root) => live.as_ref().ok_or_else(|| "索引暂不可用".to_owned())
                    .and_then(|index| index.rebuild(&root).map_err(|error| error.to_string())),
                Command::Retry(root) => live.as_ref().ok_or_else(|| "索引尚未就绪".to_owned())
                    .and_then(|index| index.retry(&root).map_err(|error| error.to_string())),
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
            };
            view.error = result.err();
            if let Some(error) = &view.error {
                crate::diagnostics::append(crate::diagnostics::Log::Index, error);
            }
        }
        thread::park_timeout(Duration::from_millis(200));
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
    let excluded = vec![settings.to_owned(), data.to_owned(), location.to_owned()];
    let mut seen = BTreeSet::new();
    let mut sources = Vec::new();
    let mut unavailable = Vec::new();
    for root in roots {
        if !root.is_absolute()
            || root
                .components()
                .any(|part| matches!(part, std::path::Component::ParentDir))
            || !fixed.iter().any(|drive| contains(drive, root))
            || excluded.iter().any(|directory| contains(directory, root))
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
        sources.push(LiveRoot {
            root: entry.file.path,
            storage,
            exclude: excluded.clone(),
        });
    }
    Ok((sources, unavailable))
}

fn unavailable_source(root: &Path) -> Source {
    Source { root: root.to_owned(), ready: false, memory_ready: false, scanning: false, can_rebuild: false,
        detail: None, phase: LivePhase::Retrying, entries: 0, skipped: 0, watching: false,
        indexed_entries: None, check: None, journal_progress: None,
        storage_bytes: None, storage_allocated_bytes: None }
}

fn path_key(path: &Path) -> String {
    let display = crate::ui_elided_label::directory_label::display(&path.to_string_lossy());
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
                return Err(format!("索引数据目录无效：{}", ancestor.display()));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    Err(format!("索引数据目录无效：{}", path.display()))
}
