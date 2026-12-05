//! The launcher owns source startup and shutdown. The folder UI borrows query endpoints.
use crate::*;
use crate::search_process_index as control;
use fm_application::lertaro_query::{self, EndpointSet, broker};
use fm_settings::profile_paths::{Plan, Request as ProfileRequest, RequestedMode};
use fm_settings::search_preferences::{GlobalSearchMode, LiveResumeIntents, SavedSearchPreference};
use fm_settings::single_instance::profile_channel::{Channel, ClientProcess, Role, Server};
use std::ffi::OsString;
use std::os::windows::process::CommandExt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

const LAUNCHER_FLAG: &str = "--search-launcher-process";
const LAUNCHER_MODE_FILE: &str = "launcher-search-mode-v1.json";
pub(super) const NATIVE_SNAPSHOT_FLAG: &str = "--native-search-snapshot";

pub(super) fn native_snapshot(args: &[String]) -> Result<Option<PathBuf>, String> {
    let mut storage = None;
    for (index, arg) in args.iter().enumerate().skip(1) {
        if arg.split('=').next() != Some(NATIVE_SNAPSHOT_FLAG) { continue; }
        if !cfg!(feature = "experimental-native-filename-index") {
            return Err("This build does not include native filename search".into());
        }
        if arg != NATIVE_SNAPSHOT_FLAG || storage.is_some() {
            return Err("Use one separate --native-search-snapshot flag and directory".into());
        }
        let path = args.get(index + 1).filter(|arg| !arg.starts_with("--"))
            .map(PathBuf::from).ok_or("Native filename snapshot directory is missing")?;
        if !path.is_absolute() || path.components().any(|part| matches!(part, std::path::Component::ParentDir)) {
            return Err("Native filename snapshot requires an absolute directory".into());
        }
        storage = Some(path);
    }
    if storage.is_some() && args.iter().any(|arg| matches!(arg.split('=').next(),
        Some("--search-source-record" | "--lertaro-snapshot-qa" | "--legacy-settings-dir" | "--combined-search-process")))
    {
        return Err("Native filename preview cannot be combined with another search or migration mode".into());
    }
    Ok(storage)
}

static PART: AtomicU8 = AtomicU8::new(0);
static ATTACHED_MANAGER: std::sync::Mutex<Option<Arc<ClientProcess>>> = std::sync::Mutex::new(None);

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Part { Combined = 0, Manager = 1, Launcher = 2 }

impl Part {
    pub(super) fn from_args(args: &[String], supported: bool) -> Self {
        let combined_test = cfg!(feature = "internal-diagnostics")
            && args.iter().any(|arg| arg == "--combined-search-process");
        let part = if supported && !combined_test {
            if args.iter().any(|arg| arg == LAUNCHER_FLAG) { Self::Launcher } else { Self::Manager }
        } else { Self::Combined };
        PART.store(part as u8, Ordering::Release);
        part
    }
}

pub(super) fn manager() -> bool { PART.load(Ordering::Acquire) == Part::Manager as u8 }
pub(super) fn launcher() -> bool { PART.load(Ordering::Acquire) == Part::Launcher as u8 }

pub(super) fn role_label() -> &'static str {
    if manager() { "file_manager" } else if launcher() { "search_launcher" } else { "combined" }
}

#[derive(serde::Serialize, serde::Deserialize)]
enum Command {
    Attach { revision: u64, manager_shown: bool },
    ShowLauncher,
    RestoreManager,
    ShowResults { saved: SavedSearchPreference, directory: Option<fm_contracts::IndexDirectoryScope> },
    OpenPath(PathBuf),
    LocateFile(LocatedFile),
    DocumentSearch { root: Option<PathBuf>, term: String },
    SearchSettings(crate::main_menu::filter_settings::Section),
    Query(broker::Request),
    Index(control::Control),
    ChangeHotkey(Vec<String>),
    ClearQueryHistory,
}

#[derive(serde::Serialize, serde::Deserialize)]
enum Reply {
    Accepted,
    Preparing,
    Error(String),
    State { sources: EndpointSet, index: control::IndexView, intents: Vec<control::ResumeEdit> },
    Query(broker::QueryReply),
    Index(control::Outcome),
    Hotkey(String),
}

struct ProfileLaunch {
    exe: PathBuf,
    flags: Vec<OsString>,
}

impl ProfileLaunch {
    fn spawn(&self, launcher: bool) -> std::io::Result<()> {
        let mut command = std::process::Command::new(&self.exe);
        command.args(&self.flags).creation_flags(0x08000000);
        if launcher { command.arg(LAUNCHER_FLAG); }
        command.spawn().map(drop)
    }
}

struct Link {
    channel: Arc<Channel>,
    launch: Arc<ProfileLaunch>,
    listener: Server,
    settings: PathBuf,
    launcher_mode: Option<GlobalSearchMode>,
    native: bool,
    created: Instant,
    manager: Option<Arc<ClientProcess>>,
    manager_shown: Arc<AtomicBool>,
    attached_manager_shown: bool,
    reload_pending: Option<u64>,
    attempted_revision: u64,
    resume: control::ResumeEdits,
    resume_writable: bool,
    resume_saved_revision: Option<u64>,
    received: Arc<std::sync::Mutex<Vec<control::ResumeEdit>>>,
    closed: Arc<AtomicBool>,
    attach_thread: Option<std::thread::Thread>,
    revision: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

impl Global for Link {}
impl Link {
    fn stop(&self) {
        self.closed.store(true, Ordering::Release);
        if let Some(thread) = &self.attach_thread {
            thread.unpark();
        }
    }
}
impl Drop for Link {
    fn drop(&mut self) { self.stop(); }
}

pub(super) fn stop(cx: &App) {
    if let Some(link) = cx.try_global::<Link>() {
        link.stop();
    }
}

type QueryReplyPort = fm_settings::single_instance::profile_channel::Request;

fn query_lane(name: &str, capacity: usize) -> std::io::Result<std::sync::mpsc::SyncSender<(broker::Request, QueryReplyPort)>> {
    let (send, receive) = std::sync::mpsc::sync_channel::<(broker::Request, QueryReplyPort)>(capacity);
    std::thread::Builder::new().name(name.into()).spawn(move || {
        while let Ok((query, request)) = receive.recv() {
            if request.expired() || !request.process.alive() { continue; }
            let result = broker::serve(query, request.cancel());
            let reply = result.map(Reply::Query).unwrap_or_else(Reply::Error);
            let body = serde_json::to_vec(&reply);
            drop(reply);
            if let Ok(body) = body { let _ = request.respond(body); }
        }
    })?;
    Ok(send)
}

pub(super) fn bind(profile: &Plan, part: Part) -> std::io::Result<Option<Server>> {
    let role = match part {
        Part::Combined => return Ok(None),
        Part::Manager => Role::FileManager,
        Part::Launcher => Role::SearchLauncher,
    };
    let channel = Channel::new(profile, role)?;
    if part != Part::Launcher { return channel.serve().map(Some); }
    let interactive = query_lane("fm-search-role-queries", 4)?;
    let documents = query_lane("fm-search-role-documents", 2)?;
    channel.serve_with(Box::new(move |request| {
        let Ok(Command::Query(body)) = serde_json::from_slice(&request.body) else { return Err(request); };
        let admitted = ATTACHED_MANAGER.lock().ok().is_some_and(|manager| manager.as_ref()
            .is_some_and(|manager| manager.alive() && manager.pid() == request.process.pid()));
        if !admitted { return Err(request); }
        let lane = if body.is_document_discovery() { &documents } else { &interactive };
        match lane.try_send((body, request)) {
            Ok(()) => Ok(()),
            Err(std::sync::mpsc::TrySendError::Full((_, request)) | std::sync::mpsc::TrySendError::Disconnected((_, request))) => {
                if let Ok(body) = serde_json::to_vec(&Reply::Error("Search launcher is busy".into())) {
                    let _ = request.respond(body);
                }
                Ok(())
            }
        }
    })).map(Some)
}

pub(super) fn install(profile: &Plan, request: &ProfileRequest, args: &[String], exe: PathBuf, listener: Server, cx: &mut App) -> Result<(), String> {
    let role = if launcher() { Role::FileManager } else { Role::SearchLauncher };
    let channel = Arc::new(Channel::new(profile, role).map_err(|e| e.to_string())?);
    let mut flags = Vec::new();
    match request.mode {
        RequestedMode::Auto => {}
        RequestedMode::Installed => flags.push("--installed".into()),
        RequestedMode::Portable => flags.push("--portable".into()),
    }
    for (flag, path) in [("--settings-dir", &request.settings_override), ("--data-dir", &request.data_override)] {
        if let Some(path) = path {
            flags.push(flag.into());
            flags.push(path.as_os_str().to_owned());
        }
    }
    if let Some(record) = value(args, "--search-source-record") {
        flags.push("--search-source-record".into());
        flags.push(record.into());
    }
    let native = if let Some(storage) = native_snapshot(args)? {
        flags.push(NATIVE_SNAPSHOT_FLAG.into());
        flags.push(storage.into_os_string());
        true
    } else { false };
    #[cfg(feature = "native-search-default")]
    let native = native || crate::native_search_runtime::enabled();
    #[cfg(feature = "internal-diagnostics")]
    if let Some(trace) = TRACE.get() {
        flags.push("--trace".into());
        flags.push(trace.as_os_str().to_owned());
    }
    let launch = Arc::new(ProfileLaunch { exe, flags });
    let revision = Arc::new(std::sync::atomic::AtomicU64::new(settings::entity(cx).read(cx).saved));
    let received = Arc::new(std::sync::Mutex::new(Vec::new()));
    let closed = Arc::new(AtomicBool::new(false));
    let manager_shown = Arc::new(AtomicBool::new(true));
    let attach_thread = if manager() {
        let (channel, launch, revision) = (channel.clone(), launch.clone(), revision.clone());
        let received = received.clone();
        let closed = closed.clone();
        let manager_shown = manager_shown.clone();
        let query_channel = channel.clone();
        broker::install(Arc::new(move |request, cancel| {
            let operation = match &request.query {
                broker::QueryRequest::Status => "status",
                #[cfg(feature = "experimental-native-filename-index")]
                broker::QueryRequest::DocumentStamp { .. } => "document-scope",
                broker::QueryRequest::Verify { .. } => "verify",
                broker::QueryRequest::Directory { .. } => "scope",
                broker::QueryRequest::Search { .. } => "search",
            };
            let started = Instant::now();
            if operation != "status" { record(serde_json::json!({"event":"launcher_rpc_begin","operation":operation})); }
            let bytes = serde_json::to_vec(&Command::Query(request)).map_err(|e| e.to_string())?;
            let reply = query_channel.call_cancellable(&bytes, Duration::from_secs(10), false, || cancel.is_cancelled())
                .map_err(|e| e.to_string()).and_then(|body| body.ok_or("Search launcher exited".into()));
            if operation != "status" {
                record(serde_json::json!({"event":"launcher_rpc_reply","operation":operation,
                    "ms":started.elapsed().as_millis(),"received":reply.as_ref().map(Vec::len),"error":reply.as_ref().err()}));
            }
            let body = reply?;
            match serde_json::from_slice(&body).map_err(|e| e.to_string())? {
                Reply::Query(response) => Ok(response),
                Reply::Error(error) => Err(error),
                _ => Err("Unexpected index reply".into()),
            }
        }))?;
        #[cfg(feature = "experimental-native-filename-index")]
        if native {
            lertaro_query::configure_native_borrower()?;
        }
        // Keep visible index status responsive without polling a hidden window at the same rate.
        let worker = std::thread::Builder::new().name("fm-launcher-link".into()).spawn(move || {
            let mut launch_attempts = 0;
            let mut next_launch = Instant::now();
            let mut shown_before = true;
            let mut last = None;
            let mut reported = None;
            while !closed.load(Ordering::Acquire) {
                let current = revision.load(Ordering::Acquire);
                let shown = manager_shown.load(Ordering::Acquire);
                if shown && !shown_before {
                    launch_attempts = 0;
                    next_launch = Instant::now();
                }
                shown_before = shown;
                match call(&channel, &Command::Attach { revision: current, manager_shown: shown }, false) {
                    Ok(Some(Reply::State { sources, index, intents })) => {
                        launch_attempts = 0;
                        if Some(&sources) != last.as_ref() {
                            match lertaro_query::replace_borrowed_endpoints(sources.clone()) {
                                Ok(()) => {
                                    record(serde_json::json!({"event":"launcher_sources_adopted","count":sources.endpoints.len(),
                                        "owner":sources.owner,"authority":sources.authority}));
                                    last = Some(sources);
                                    reported = None;
                                }
                                Err(error) if reported.as_ref() != Some(&error) => {
                                    diagnostics::append(diagnostics::Log::Index, &error);
                                    reported = Some(error);
                                }
                                Err(_) => {}
                            }
                        }
                        control::adopt(Some(index));
                        if let Ok(mut pending) = received.lock() { *pending = intents; }
                    }
                    Ok(None) => {
                        if last.take().is_some() {
                            let _ = lertaro_query::clear_borrowed_endpoints();
                            control::adopt(None);
                        }
                        if shown && launch_attempts < 2 && Instant::now() >= next_launch && !app_lifecycle::exiting() {
                            launch_attempts += 1;
                            next_launch = Instant::now() + Duration::from_secs(3);
                            if let Err(error) = launch.spawn(true) {
                                diagnostics::append(diagnostics::Log::Index, &error.to_string());
                            }
                        }
                    }
                    _ => {}
                }
                let interval = if shown { Duration::from_millis(500) } else { Duration::from_secs(5) };
                std::thread::park_timeout(interval);
            }
        }).map_err(|e| e.to_string())?;
        Some(worker.thread().clone())
    } else { None };
    let (resume, resume_writable) = if launcher() && !native {
        match control::ResumeEdits::load(&profile.settings_directory) {
            Ok(state) => (state, true),
            Err(error) => {
                diagnostics::append(diagnostics::Log::Index, &error);
                (Default::default(), false)
            }
        }
    } else { (Default::default(), false) };
    let launcher_mode = if launcher() {
        read_launcher_mode(&profile.settings_directory)
    } else { None };
    cx.set_global(Link {
        channel, launch, listener, settings: profile.settings_directory.clone(),
        native, launcher_mode,
        created: Instant::now(), manager: None, reload_pending: None, attempted_revision: 0, revision,
        resume, resume_writable, resume_saved_revision: None, received, closed, attach_thread, manager_shown, attached_manager_shown: false,
    });
    lifecycle::refresh_runtime();
    Ok(())
}

fn read_launcher_mode(settings: &std::path::Path) -> Option<GlobalSearchMode> {
    crate::lertaro_startup::read_small_record(&settings.join(LAUNCHER_MODE_FILE))
        .ok().flatten().and_then(|data| serde_json::from_slice(&data).ok())
}

#[cfg(feature = "native-search-default")]
pub(super) fn migrate_launcher_mode(directory: &std::path::Path, cx: &mut App) {
    const MIGRATED: &str = "search_launcher_mode_migrated_v1";
    let settings = shared_preferences::entity(cx);
    let state = settings.read(cx);
    if state.sidebar_writable() && !state.prefs.extensions.contains_key(MIGRATED)
        && let Some(mode) = read_launcher_mode(directory)
    {
        settings.update(cx, |state, cx| state.change(|prefs| {
            prefs.search.global_mode = mode;
            prefs.extensions.insert(MIGRATED.into(), true.into());
        }, cx));
    }
}

pub(super) fn launcher_mode(cx: &App) -> Option<GlobalSearchMode> {
    cx.try_global::<Link>().and_then(|link| link.launcher_mode)
}

pub(super) fn remember_launcher_mode(mode: GlobalSearchMode, cx: &mut App) -> bool {
    if !launcher() || cx.try_global::<Link>().is_none() { return false; }
    // The launcher observes the manager's settings and owns only this scoped choice.
    // A launcher selection stays available while the file manager is closed.
    let link = cx.global_mut::<Link>();
    link.launcher_mode = Some(mode);
    let saved = serde_json::to_vec(&mode).map_err(|error| error.to_string())
        .and_then(|bytes| crate::lertaro_startup::write_small(&link.settings.join(LAUNCHER_MODE_FILE), &bytes));
    if let Err(error) = saved {
        diagnostics::append(diagnostics::Log::Runtime, &format!("Launcher search mode could not be saved ({error})"));
    }
    true
}

fn call(channel: &Channel, command: &Command, foreground: bool) -> Result<Option<Reply>, String> {
    let payload = serde_json::to_vec(command).map_err(|e| e.to_string())?;
    channel.call(&payload, Duration::from_secs(2), foreground).map_err(|e| e.to_string())?
        .map(|reply| serde_json::from_slice(&reply).map_err(|e| e.to_string())).transpose()
}

fn request(command: Command, cx: &App) -> Option<Task<Result<(), String>>> {
    let link = cx.try_global::<Link>()?;
    let channel = link.channel.clone();
    let launch = link.launch.clone();
    let target_launcher = manager();
    Some(cx.background_executor().spawn(async move {
        let mut spawned = false;
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match call(&channel, &command, true)? {
                Some(Reply::Accepted) => return Ok(()),
                Some(Reply::Error(error)) => return Err(error),
                None if !spawned => {
                    launch.spawn(target_launcher).map_err(|e| e.to_string())?;
                    spawned = true;
                }
                Some(Reply::Preparing) | None => {}
                _ => return Err("Unexpected FilesMate companion reply".into()),
            }
            if Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(80));
            } else {
                return Err("FilesMate companion process is unavailable".into());
            }
        }
    }))
}

pub(super) fn request_launcher(cx: &App) -> bool {
    if !manager() { return false; }
    if let Some(task) = request(Command::ShowLauncher, cx) { task.detach(); }
    true
}

pub(super) fn restore_manager(cx: &App) -> bool {
    if !launcher() { return false; }
    if let Some(task) = request(Command::RestoreManager, cx) { task.detach(); }
    true
}

pub(super) fn open_results(search: &fm_query::suggestions::SavedSearch, directory: Option<fm_contracts::IndexDirectoryScope>,
    cx: &App) -> Option<Task<Result<(), String>>> {
    if !launcher() { return None; }
    request(Command::ShowResults { saved: SavedSearchPreference::from(search), directory }, cx)
}

pub(super) fn open_path(path: PathBuf, cx: &App) -> Option<Task<Result<(), String>>> {
    if !launcher() { return None; }
    request(Command::OpenPath(path), cx)
}

pub(super) fn locate_file(file: LocatedFile, cx: &App) -> Option<Task<Result<(), String>>> {
    if !launcher() { return None; }
    request(Command::LocateFile(file), cx)
}

fn answer_location(request: fm_settings::single_instance::profile_channel::Request, file: LocatedFile, cx: &mut App) {
    let target = cx.background_executor().spawn(async move { fm_application::input_path::resolve_reveal(&file) });
    cx.spawn(async move |cx| {
        let result = target.await;
        if request.expired() || !request.process.alive() { return; }
        let _ = cx.update(|cx| {
            let reply = match result {
                Ok(target) => {
                    if app_lifecycle::open_captured_location(target, cx) { Reply::Accepted }
                    else { Reply::Error(fm_settings::localization::tr("主窗口暂时不能打开路径").into()) }
                }
                Err(error) => Reply::Error(error),
            };
            if let Ok(body) = serde_json::to_vec(&reply) { let _ = request.respond(body); }
        });
    }).detach();
}

pub(super) fn document_search(root: Option<PathBuf>, term: String, cx: &App) -> Option<Task<Result<(), String>>> {
    if !launcher() { return None; }
    request(Command::DocumentSearch { root, term }, cx)
}

pub(super) fn search_settings(section: crate::main_menu::filter_settings::Section, cx: &App) -> bool {
    if !launcher() { return false; }
    if let Some(task) = request(Command::SearchSettings(section), cx) { task.detach(); }
    true
}

pub(super) fn clear_query_history(cx: &App) -> Option<Task<Result<(), String>>> {
    if !launcher() { return None; }
    let channel = cx.try_global::<Link>()?.channel.clone();
    Some(cx.background_executor().spawn(async move {
        match call(&channel, &Command::ClearQueryHistory, false)? {
            Some(Reply::Accepted) => Ok(()),
            Some(Reply::Error(error)) => Err(error),
            _ => Err(fm_settings::localization::tr("search.history.settings_unavailable").into()),
        }
    }))
}

fn answer_query_history_clear(request: fm_settings::single_instance::profile_channel::Request, cx: &mut App) {
    let settings = settings::entity(cx);
    let queued = settings.update(cx, |state, cx| state.clear_query_history(cx));
    cx.spawn(async move |cx| {
        let reply = match queued {
            Err(error) => Reply::Error(error),
            Ok(revision) => loop {
                if request.expired() || !request.process.alive() { return; }
                let Some(outcome) = cx.update(|cx| {
                    let state = settings.read(cx);
                    if state.saved >= revision {
                        Some(Reply::Accepted)
                    } else {
                        state.last_save_failure.as_ref().filter(|(failed, _)| *failed >= revision)
                            .map(|(_, error)| Reply::Error(error.clone()))
                    }
                }).ok() else { return; };
                if let Some(reply) = outcome { break reply; }
                Timer::after(Duration::from_millis(25)).await;
            },
        };
        if let Ok(body) = serde_json::to_vec(&reply) { let _ = request.respond(body); }
    }).detach();
}

pub(super) fn index_command(command: control::Control, cx: &App) -> Option<Task<Result<control::Outcome, String>>> {
    if !manager() { return None; }
    let channel = cx.try_global::<Link>()?.channel.clone();
    Some(cx.background_executor().spawn(async move {
        match call(&channel, &Command::Index(command), false)? {
            Some(Reply::Index(outcome)) => Ok(outcome),
            Some(Reply::Error(error)) => Err(error),
            _ => Err("Search launcher is unavailable".into()),
        }
    }))
}

pub(super) fn change_hotkey(labels: Vec<String>, cx: &App) -> Option<Task<Result<String, String>>> {
    if !manager() { return None; }
    let channel = cx.try_global::<Link>()?.channel.clone();
    Some(cx.background_executor().spawn(async move {
        match call(&channel, &Command::ChangeHotkey(labels), false)? {
            Some(Reply::Hotkey(binding)) => Ok(binding),
            Some(Reply::Error(error)) => Err(error),
            _ => Err("Search launcher is unavailable".into()),
        }
    }))
}

pub(super) fn tick(cx: &mut App) {
    if cx.try_global::<Link>().is_none() || app_lifecycle::exiting() { return; }
    #[cfg(feature = "native-search-default")]
    if launcher() && crate::native_search_runtime::changed() {
        cx.refresh_windows();
    }
    let saved = settings::entity(cx).read(cx).saved;
    remember_intents(cx);
    for _ in 0..4 {
        let Some(request) = cx.global::<Link>().listener.take() else { break; };
        if request.expired() || !request.process.alive() { continue; }
        let reply = match serde_json::from_slice::<Command>(&request.body) {
            Ok(Command::Attach { revision, manager_shown }) if launcher() => {
                let link = cx.global_mut::<Link>();
                link.manager = Some(request.process.clone());
                link.attached_manager_shown = manager_shown;
                if let Ok(mut manager) = ATTACHED_MANAGER.lock() { *manager = Some(request.process.clone()); }
                if revision > saved && revision > cx.global::<Link>().attempted_revision
                    && cx.global::<Link>().reload_pending.is_none()
                {
                    let directory = cx.global::<Link>().settings.clone();
                    let link = cx.global_mut::<Link>();
                    link.reload_pending = Some(revision);
                    link.attempted_revision = revision;
                    let task = cx.background_executor().spawn(async move { fm_settings::Store::read_snapshot(&directory) });
                    cx.spawn(async move |cx| {
                        let snapshot = task.await;
                        let _ = cx.update(|cx| {
                            cx.global_mut::<Link>().reload_pending = None;
                            if let Ok(snapshot) = snapshot {
                                #[cfg(feature = "native-search-default")]
                                crate::native_search_runtime::reload_preferences(&snapshot.preferences);
                                settings::entity(cx).update(cx, |settings, cx| settings.update_observed(snapshot, cx));
                                cx.refresh_windows();
                            }
                        });
                    }).detach();
                }
                let sources = lertaro_query::endpoint_set();
                let index = control::snapshot(&sources);
                let intents = cx.global::<Link>().resume.edits().to_vec();
                Reply::State { sources, index, intents }
            }
            Ok(Command::Index(command)) if launcher()
                && cx.global::<Link>().manager.as_ref().is_some_and(|manager| manager.alive() && manager.pid() == request.process.pid()) =>
            {
                #[cfg(feature = "native-search-default")]
                if crate::native_search_runtime::enabled() {
                    match command {
                        control::Control::NativeRebuild(root) => {
                            let reply = crate::native_search_runtime::request_scan(root, false)
                                .map(|()| Reply::Index(control::Outcome::default())).unwrap_or_else(Reply::Error);
                            if let Ok(body) = serde_json::to_vec(&reply) { let _ = request.respond(body); }
                            continue;
                        }
                        control::Control::NativeRetry(root) => {
                            let reply = crate::native_search_runtime::request_scan(root, true)
                                .map(|()| Reply::Index(control::Outcome::default())).unwrap_or_else(Reply::Error);
                            if let Ok(body) = serde_json::to_vec(&reply) { let _ = request.respond(body); }
                            continue;
                        }
                        control::Control::NativeSetLocation(path) => {
                            let reply = crate::native_search_runtime::set_location(path)
                                .map(|()| Reply::Index(control::Outcome::default())).unwrap_or_else(Reply::Error);
                            if let Ok(body) = serde_json::to_vec(&reply) { let _ = request.respond(body); }
                            continue;
                        }
                        _ => {}
                    }
                }
                if cx.global::<Link>().native {
                    let reply = Reply::Error("原生索引预览通过独立索引工具管理快照".into());
                    if let Ok(body) = serde_json::to_vec(&reply) { let _ = request.respond(body); }
                    continue;
                }
                let intents = restore_intents(settings::entity(cx).read(cx).prefs.search.live_resume_intents.clone(), cx);
                let task = cx.background_executor().spawn(async move {
                    if request.expired() || !request.process.alive() { return None; }
                    Some((control::apply(command, intents), request))
                });
                cx.spawn(async move |cx| {
                    let Some((result, request)) = task.await else { return; };
                    let _ = cx.update(|cx| {
                        if let Ok(outcome) = &result && let Some(key) = &outcome.stopped {
                            update_resume(cx.global_mut::<Link>(), |resume| resume.record(key.0, key.1.clone(), false));
                        }
                        let reply = result.map(Reply::Index).unwrap_or_else(Reply::Error);
                        if let Ok(body) = serde_json::to_vec(&reply) { let _ = request.respond(body); }
                    });
                }).detach();
                continue;
            }
            Ok(Command::ChangeHotkey(labels)) if launcher()
                && cx.global::<Link>().manager.as_ref().is_some_and(|manager| manager.alive() && manager.pid() == request.process.pid()) =>
            {
                quick_hotkey::stage_remote_binding(labels, cx).map(Reply::Hotkey).unwrap_or_else(Reply::Error)
            }
            Ok(Command::ClearQueryHistory) if manager() => {
                answer_query_history_clear(request, cx);
                continue;
            }
            Ok(Command::ShowLauncher) if launcher()
                && quick_hotkey::launcher_enabled(&settings::entity(cx).read(cx).prefs) => {
                quick_hotkey::open(cx);
                Reply::Accepted
            }
            Ok(Command::RestoreManager) if manager() && app_lifecycle::restore_or_reopen(cx) => Reply::Accepted,
            Ok(Command::ShowResults { saved, directory }) if manager() => {
                open_manager_results(saved, directory, cx)
            }
            Ok(Command::OpenPath(path)) if manager() && app_lifecycle::open_companion_path(&path, cx) => Reply::Accepted,
            Ok(Command::LocateFile(file)) if manager() => {
                answer_location(request, file, cx);
                continue;
            }
            Ok(Command::SearchSettings(section)) if manager() => with_manager(cx, |host, cx| {
                crate::main_menu::filter_settings::open(host, section, cx);
            }),
            Ok(Command::DocumentSearch { root, term }) if manager() => with_manager(cx, |host, cx| {
                host.open_document_search_entry(root, term, cx);
            }),
            _ => Reply::Error("FilesMate role request rejected".into()),
        };
        if let Ok(bytes) = serde_json::to_vec(&reply) { let _ = request.respond(bytes); }
    }
    let link = cx.global::<Link>();
    let settings_changed = link.revision.swap(saved, Ordering::AcqRel) != saved;
    if manager() {
        let shown = app_lifecycle::has_shown_file_window(cx);
        let visibility_changed = link.manager_shown.swap(shown, Ordering::AcqRel) != shown;
        if (settings_changed || visibility_changed) && let Some(thread) = &link.attach_thread {
            thread.unpark();
        }
    }
    if launcher() {
        let prefs = &settings::entity(cx).read(cx).prefs;
        let enabled = quick_hotkey::launcher_enabled(prefs);
        let can_stop = link.manager.as_ref().map_or(link.created.elapsed() >= Duration::from_secs(12), |manager| {
            !manager.alive() || (enabled && !link.attached_manager_shown)
        });
        if (!enabled || !prefs.keep_background_after_close()) && can_stop && quick_hotkey::idle(cx) {
            app_lifecycle::request_exit(cx);
        }
    }
}

pub(super) fn restore_intents(saved: LiveResumeIntents, cx: &App) -> LiveResumeIntents {
    match cx.try_global::<Link>() {
        Some(link) if launcher() && link.resume_writable => link.resume.apply(saved),
        Some(_) if launcher() => LiveResumeIntents::default(),
        _ => saved,
    }
}

fn update_resume(link: &mut Link, edit: impl FnOnce(&mut control::ResumeEdits)) {
    let previous = link.resume.clone();
    edit(&mut link.resume);
    if link.resume != previous && link.resume_writable && let Err(error) = link.resume.save(&link.settings) {
        diagnostics::append(diagnostics::Log::Index, &error);
    }
}

pub(super) fn remember_intents(cx: &mut App) {
    if cx.try_global::<Link>().is_none_or(|link| link.native) { return; }
    let settings = settings::entity(cx);
    if launcher() {
        let established = crate::lertaro_live_ui::take_established_intents();
        let saved = settings.read(cx).saved;
        if established.is_empty() && Some(saved) == cx.global::<Link>().resume_saved_revision { return; }
        let intents = &settings.read(cx).prefs.search.live_resume_intents;
        let intents = intents.clone();
        let link = cx.global_mut::<Link>();
        link.resume_saved_revision = Some(saved);
        update_resume(link, |resume| {
            for (letter, key) in established { resume.record(letter, key, true); }
            resume.outstanding(&intents);
        });
    } else {
        let pending = cx.global::<Link>().received.lock()
            .map(|mut pending| std::mem::take(&mut *pending)).unwrap_or_default();
        if !pending.iter().any(|(letter, key, remember)| settings.read(cx).prefs.search.live_resume_intents.contains(*letter, key) != *remember) {
            return;
        }
        settings.update(cx, |state, cx| state.change(|prefs| {
            for (letter, key, remember) in pending {
                prefs.search.live_resume_intents.set(letter, &key, remember);
            }
        }, cx));
    }
}

fn open_manager_results(saved: SavedSearchPreference, directory: Option<fm_contracts::IndexDirectoryScope>, cx: &mut App) -> Reply {
    if !lertaro_query::source_ready() { return Reply::Preparing; }
    let directory = match directory.map(lertaro_query::borrow_directory_scope).transpose() {
        Ok(directory) => directory,
        Err(error) => return Reply::Error(error),
    };
    let Ok(search) = saved.value() else { return Reply::Error("Invalid search request".into()); };
    let Some(primary) = app_lifecycle::primary_window(cx) else { return Reply::Preparing; };
    if !app_lifecycle::restore_or_reopen(cx) { return Reply::Preparing; }
    match primary.update(cx, |host, window, cx| {
        let request = search_ui::PageOpenRequest::Query(search);
        let accepted = host.open_search_page_with_body(request, None, directory, cx).is_some();
        if accepted { window.activate_window(); }
        accepted
    }) {
        Ok(true) => Reply::Accepted,
        _ => Reply::Error("Unable to open search results".into()),
    }
}

fn with_manager(cx: &mut App, action: impl FnOnce(&mut Browser, &mut Context<Browser>)) -> Reply {
    let Some(primary) = app_lifecycle::primary_window(cx) else { return Reply::Preparing; };
    if !app_lifecycle::restore_or_reopen(cx) { return Reply::Preparing; }
    match primary.update(cx, |host, window, cx| {
        if host.session_closing.is_some() { return false; }
        action(host, cx);
        window.activate_window();
        true
    }) {
        Ok(true) => Reply::Accepted,
        _ => Reply::Preparing,
    }
}
