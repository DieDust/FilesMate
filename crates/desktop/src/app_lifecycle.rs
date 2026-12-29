//! Application-owned close/background/exit policy. No startup registration.
use crate::*;
#[path="activation_target.rs"]
mod activation_target;
#[path="launcher_close_policy.rs"]
mod launcher_close_policy;
#[path = "background_memory.rs"]
mod background_memory;
use fm_platform_windows::tray::{self, Status, Tray};
use fm_settings::runtime_preferences::TrayLeftAction;
use launcher_close_policy::LastWindowClosed;
use std::{collections::BTreeMap, sync::{Arc, OnceLock, atomic::{AtomicBool, Ordering}}};

static NATIVE_STATUS: OnceLock<Arc<Status>> = OnceLock::new();
static EXITING: AtomicBool = AtomicBool::new(false);
// Hand off only a completed exit to main, after the UI has saved its state.
static RESTART_AFTER_IMPORT: AtomicBool = AtomicBool::new(false);
static LAUNCHER_ONLY: AtomicBool = AtomicBool::new(false);
struct Coordinator {
    activation: Option<Arc<fm_settings::single_instance::Primary>>,
    mcp_profile: Option<(std::path::PathBuf, std::path::PathBuf)>,
    mcp_bridge: Option<Arc<crate::mcp::bridge::BridgeServer>>,
    tray: Option<Tray>,
    operations: Entity<OperationHub>,
    windows: BTreeMap<isize, AnyWindowHandle>,
    registered_window: bool,
    review_deadline: Option<Instant>,
    memory_release_at: Option<Instant>,
    next_memory_check: Instant,
    heap_idle: background_memory::HeapIdle,
    was_actively_shown: bool,
    last_visible_trim: Option<Instant>,
    last: Option<isize>,
    exit_started: Option<Instant>,
    restart_after_import: bool,
    observed: Option<(bool, u32, u32)>,
    last_tray_config: Option<(bool, bool, &'static str)>,
    drives: Option<u32>,
    next_drive_check: Instant,
    #[cfg(feature="experimental-compact-index")] compact_failure_reported:bool,
}
impl Global for Coordinator {}
pub(crate) struct DrivesChanged;
impl Global for DrivesChanged {}
fn tray_text() -> tray::Text {

    tray::Text {
        tooltip: "FilesMate",
        restore: fm_settings::localization::tr("恢复 FilesMate"),
        search: fm_settings::localization::tr("全局搜索"),
        exit: fm_settings::localization::tr("退出 FilesMate"),
    }
}
pub(super) fn install(operations: Entity<OperationHub>, activation: Option<Arc<fm_settings::single_instance::Primary>>, review_only:bool, cx: &mut App) {
    // The coordinator can serve tray/hotkey/activation requests with no GPUI windows.
    cx.set_quit_on_last_window_closed(false);
    let show_tray_icon = !review_only && settings::entity(cx).read(cx).prefs.runtime.show_tray_icon;
    let tray = match Tray::start_with_icons(tray_text(), show_tray_icon, Some(crate::ui_icons::tray_menu_mask)) {
        Ok(tray) => { let _ = NATIVE_STATUS.set(tray.status()); Some(tray) }
        Err(error) => { record(serde_json::json!({"event":"tray_start_failed","error":error.to_string()})); None }
    };
    cx.set_global(Coordinator { activation, mcp_profile: None, mcp_bridge: None, tray, operations, windows: BTreeMap::new(),
        review_deadline: review_only.then(||Instant::now()+Duration::from_secs(12)),
        registered_window: review_only, last: None, exit_started: None, restart_after_import: false,
        observed: None, last_tray_config: None, memory_release_at: None,
        next_memory_check: Instant::now() + Duration::from_secs(2),
        heap_idle: background_memory::HeapIdle::startup(Instant::now()),
        was_actively_shown: true,
        last_visible_trim: None,
        drives: None, next_drive_check: Instant::now(),
        #[cfg(feature="experimental-compact-index")] compact_failure_reported:false });
    cx.spawn(async move |cx| loop {
        Timer::after(Duration::from_millis(100)).await;
        if cx.update(poll).is_err() { break; }
    }).detach();
}
pub(crate) fn install_mcp_bridge(settings_dir: &std::path::Path, data_dir: &std::path::Path, cx: &mut App) {
    if cx.try_global::<Coordinator>().is_none() { return; }
    cx.global_mut::<Coordinator>().mcp_profile = Some((settings_dir.to_path_buf(), data_dir.to_path_buf()));
    let enabled = crate::mcp::bridge::bridge_enabled_in_prefs(&settings::entity(cx).read(cx).prefs);
    set_mcp_bridge_enabled(enabled, cx);
    if cx.global::<Coordinator>().review_deadline.is_none() {
        cx.background_executor().spawn(async { crate::mcp::clients::upgrade_managed() }).detach();
    }
}
pub(crate) fn set_mcp_bridge_enabled(enabled: bool, cx: &mut App) {
    let Some(c) = cx.try_global::<Coordinator>() else { return; };
    if !enabled {
        // Tear down the named pipe and worker thread completely -> 0 threads, 0 handles, 0 idle RAM.
        cx.global_mut::<Coordinator>().mcp_bridge = None;
        return;
    }
    if c.mcp_bridge.is_some() {
        if let Some(bridge) = c.mcp_bridge.as_ref() {
            bridge.set_enabled(true);
        }
        return;
    }
    let Some((settings_dir, data_dir)) = c.mcp_profile.clone() else { return; };
    match crate::mcp::bridge::BridgeServer::start(&settings_dir, &data_dir, true) {
        Ok(server) => {
            let pipe = server.pipe_name().to_owned();
            cx.global_mut::<Coordinator>().mcp_bridge = Some(Arc::new(server));
            record(serde_json::json!({"event":"mcp_bridge_started","pipe":pipe,"enabled":true}));
        }
        Err(error) => {
            record(serde_json::json!({"event":"mcp_bridge_start_failed","error":error.to_string()}));
        }
    }
}
pub(crate) fn mcp_bridge_active(cx: &App) -> bool {
    cx.try_global::<Coordinator>()
        .is_some_and(|c| c.mcp_bridge.is_some())
}
pub(crate) fn active_browser_window(cx: &mut App) -> Option<(AnyWindowHandle, Entity<Browser>)> {
    if exiting() || cx.try_global::<Coordinator>().is_none() { return None; }
    let live = cx.windows();
    if let Some(primary) = cx.try_global::<PrimaryWindow>().map(|p| p.0)
        .filter(|h| live.iter().any(|w| w.downcast::<Browser>() == Some(*h)))
    {
        let entity = primary.entity(cx).ok()?;
        return Some((primary.into(), entity));
    }
    let registered = cx.global::<Coordinator>().windows.values().copied().collect::<Vec<_>>();
    let hosts: Vec<_> = registered
        .into_iter()
        .filter(|h| live.contains(h))
        .filter_map(|h| h.downcast::<workspace_host::Host>())
        .collect();
    let active: Vec<_> = hosts
        .iter()
        .map(|h| h.update(cx, |host, w, _| (host.accepts_external_directory(), w.is_window_active())).unwrap_or((false, false)))
        .collect();
    let index = activation_target::choose(&active)?;
    let host = hosts[index];
    let browser = host
        .update(cx, |h, _, _| {
            h.topology
                .panel(h.topology.active)
                .or_else(|| h.topology.panels.first())
                .map(|p| p.content.clone())
        })
        .ok()??;
    Some((host.into(), browser))
}
pub(super) fn native_snapshot() -> Option<tray::Snapshot> { NATIVE_STATUS.get().map(|s|s.snapshot()) }
pub(super) fn exiting() -> bool { EXITING.load(Ordering::Acquire) }
pub(super) fn launcher_only() -> bool { LAUNCHER_ONLY.load(Ordering::Acquire) }
pub(super) fn tray_ready(cx: &App) -> bool {
    !exiting() && cx.try_global::<Coordinator>().and_then(|c|c.tray.as_ref()).is_some_and(Tray::ready)
}
pub(super) fn background_available(cx: &App) -> bool {
    let show_tray_icon = settings::entity(cx).read(cx).prefs.runtime.show_tray_icon;
    !exiting() && cx.try_global::<Coordinator>().is_some_and(|coordinator| {
        launcher_close_policy::can_reopen(show_tray_icon, tray_ready(cx), coordinator.activation.is_some())
    })
}
pub(super) fn register(window: AnyWindowHandle, hwnd: isize, cx: &mut App) {
    if hwnd==0 { return; }
    if cx.try_global::<Coordinator>().is_none() { return; }
    let c = cx.global_mut::<Coordinator>();
    c.windows.insert(hwnd, window);
    c.registered_window = true;
    // A normal activation during a prompt transfers lifetime to the user.
    c.review_deadline=None;
    c.last = Some(hwnd);
    if LAUNCHER_ONLY.swap(false, Ordering::AcqRel) {
        record(serde_json::json!({"event":"launcher_residency_ended","hwnd":hwnd}));
    }
}
fn cull(cx: &mut App) {
    let live=cx.windows();
    if cx.try_global::<Coordinator>().is_some() { let c=cx.global_mut::<Coordinator>();
        c.windows.retain(|_,handle|live.contains(handle));
        if c.last.is_some_and(|hwnd|!c.windows.contains_key(&hwnd)) { c.last=c.windows.keys().next_back().copied(); }
    }
}

fn poll_drives(cx: &mut App) {
    let c = cx.global_mut::<Coordinator>();
    if c.windows.is_empty() { return; }
    let notified = c.tray.as_ref().is_some_and(Tray::take_drive_change);
    let now = Instant::now();
    if !notified && now < c.next_drive_check { return; }
    // A cheap mount-list check also covers changes without a PnP broadcast.
    c.next_drive_check = now + Duration::from_secs(1);
    let Ok(mask) = fm_platform_windows::shell_commands::features::home::logical_drive_mask() else { return; };
    let changed = c.drives.replace(mask).is_some_and(|previous| previous != mask);
    if changed || notified {
        cx.set_global(DrivesChanged);
    }
}
fn restore(cx: &mut App, all: bool) -> bool {
    cull(cx);
    let targets={
        let c=cx.global::<Coordinator>();
        let target=c.last.filter(|hwnd|c.windows.contains_key(hwnd)).or_else(||c.windows.keys().next_back().copied());
        c.windows.iter().filter(|(hwnd,_)|all||Some(**hwnd)==target).map(|(hwnd,h)|(*hwnd,*h)).collect::<Vec<_>>()
    };
    let mut restored=false;
    for (hwnd,handle) in targets {
        if tray::restore_owned_window(hwnd) {
            restored |= handle.update(cx,|_,window,_| {window.activate_window();window.refresh();}).is_ok();
            record(serde_json::json!({"event":"window_restored_from_tray","hwnd":hwnd}));
        }
    }
    lifecycle::refresh_runtime();
    restored
}

fn last_file_window_closed(cx: &App) -> LastWindowClosed {
    launcher_close_policy::last_file_window_closed(
        settings::entity(cx).read(cx).prefs.keep_background_after_close(),
        background_available(cx),
    )
}

fn no_file_windows(cx: &App) -> bool {
    cx.try_global::<Coordinator>()
        .is_some_and(|c| c.registered_window && c.windows.is_empty())
}

/// A Quick action that needs the file manager can reopen it on demand.
pub(crate) fn primary_window(cx: &mut App) -> Option<WindowHandle<Browser>> {
    if exiting() { return None; }
    let live = cx.windows();
    if let Some(handle) = cx.try_global::<PrimaryWindow>().map(|p| p.0)
        .filter(|handle| live.contains(&(*handle).into()))
    {
        return Some(handle);
    }
    if !cx.try_global::<Coordinator>().is_some_and(|c| c.registered_window) {
        return None;
    }
    quick_hotkey::open_file_manager(cx)
}

pub(super) fn restore_or_reopen(cx: &mut App) -> bool {
    let restored = restore(cx, false)
        || (no_file_windows(cx) && primary_window(cx).is_some_and(|handle| restore_exact(handle.into(), cx)));
    if restored && let Some(handle) = cx.try_global::<IndependentSearchWindow>().map(|search| search.0) {
        cx.defer(move |cx| {
            let _ = handle.update(cx, |browser, _, cx| {
                browser.quick_dismiss_with_duration(false, Duration::ZERO, cx);
            });
        });
    }
    restored
}
/// True means this local close must retain the window. Only the global
/// coordinator removes compact business windows after actual Drained.
pub(crate) fn compact_owns_window_close(cx:&mut App)->bool {
    #[cfg(feature="experimental-compact-index")]
    if crate::compact_owner::is_present(cx) {
        if exiting(){return true}
        let business=cx.windows().iter().filter(|h|h.downcast::<Browser>().is_some() || h.downcast::<workspace_host::Host>().is_some()).count();
        if business<=1 && last_file_window_closed(cx)==LastWindowClosed::Exit {request_exit(cx);return true}
    }
    #[cfg(not(feature="experimental-compact-index"))]
    let _=cx;
    false
}
pub(crate) fn request_import_restart(cx: &mut App) {
    if exiting() { return; }
    request_exit(cx);
    if exiting() {
        cx.global_mut::<Coordinator>().restart_after_import = true;
    }
}

pub(super) fn take_import_restart() -> bool {
    RESTART_AFTER_IMPORT.swap(false, Ordering::AcqRel)
}

pub(super) fn request_exit(cx: &mut App) {
    #[cfg(feature="experimental-compact-index")]
    if crate::compact_owner::is_present(cx){
        if let Some(deadline)=crate::compact_owner::shutdown_deadline(cx).or_else(||crate::compact_startup::exit_deadline(cx).ok()){request_exit_until(cx,deadline);}
        else{crate::compact_owner::reject_exit(cx,crate::compact_owner::ExitFailure::MissingDeadline);record(serde_json::json!({"event":"compact_exit_missing_caller_deadline","native_release_confirmed":false}));}
        return;
    }
    request_exit_legacy_boundary(cx);
}
/// Experimental callers supply one absolute cooperative cutoff for the whole
/// boundary. No legacy ten-second cancel/resume policy is imported into it.
#[cfg(feature="experimental-compact-index")]
pub(crate) fn request_exit_until(cx:&mut App,deadline:Instant){
    if !crate::compact_owner::is_present(cx){request_exit_legacy_boundary(cx);return}
    if let Err(error)=crate::compact_owner::arm_shutdown_deadline(cx,deadline){record(serde_json::json!({"event":"compact_exit_admission_failed","error":error}));return}
    if crate::compact_owner::starting(cx){
        EXITING.store(true,Ordering::Release);ui_icons::system::begin_shutdown();
        crate::compact_owner::reject_exit(cx,crate::compact_owner::ExitFailure::StartingCancelled);
        record(serde_json::json!({"event":"compact_startup_cancel_requested","native_release_confirmed":false}));return;
    }
    if cx.try_global::<Coordinator>().is_none(){
        EXITING.store(true,Ordering::Release);
        crate::compact_owner::reject_exit(cx,crate::compact_owner::ExitFailure::Boundary("desktop operation coordinator unavailable".into()));return;
    }
    if exiting(){return}
    request_exit_legacy_boundary(cx);
}
fn request_exit_legacy_boundary(cx: &mut App) {
    if exiting() { return; }
    cull(cx);
    EXITING.store(true,Ordering::Release);
    ui_icons::system::begin_shutdown();
    let operations={let c=cx.global_mut::<Coordinator>();c.exit_started=Some(Instant::now());c.operations.clone()};
    operations.update(cx,|hub,cx| {
        hub.runtime.begin_shutdown();
        for (_,cancel) in hub.system_cancellations.values() {cancel.cancel();}
        hub.shell.controller.close();
        hub.message=fm_settings::localization::tr("正在退出：取消后台任务并保存会话…").into();
        cx.notify();
    });
    // Query/preview/drag work cancels now; directory actors remain until their
    // existing session-memory capture finishes, then Browser::drop closes them.
    for handle in cx.windows() {
        if let Some(handle)=handle.downcast::<Browser>() {
            let _=handle.update(cx,|browser,_,cx|browser.cancel_for_app_exit(cx));
        } else if let Some(handle)=handle.downcast::<workspace_host::Host>() {
            let _=handle.update(cx,|host,_,cx|host.cancel_for_app_exit(cx));
        }
    }
    record(serde_json::json!({"event":"app_exit_requested","windows":cx.windows().len()}));
    lifecycle::refresh_runtime();
}
/// Bootstrap may schedule this without a Coordinator or any Shared entity.
/// Failed/Starting cancellation remains visible; polling never invents a second Store.
#[cfg(feature="experimental-compact-index")]
pub(crate) fn poll_startup(cx:&mut App){crate::compact_owner::poll(cx);}
fn poll(cx: &mut App) {
    #[cfg(feature="experimental-compact-index")]
    poll_startup(cx);
    quick_hotkey::poll(cx);
    if cx.try_global::<Coordinator>().is_none() {return;}
    #[cfg(feature="experimental-compact-index")]
    if crate::compact_owner::is_present(cx)&&!crate::compact_owner::is_installed(cx){return;}
    // Leave requests pending during initial window construction. ACK only a UI
    // restoration of a registered live window, never an arbitrary external HWND.
    cull(cx);
    if !exiting() { poll_drives(cx); }
    // One sequence check per hub on the existing maintenance tick. Never open
    // the clipboard during paint, and wake panes only when ownership changes.
    let operations = &cx.global::<Coordinator>().operations;
    if operations.read(cx).clipboard.as_ref().is_some_and(|published|
        published.sequence != fm_platform_windows::file_clipboard::sequence())
    {
        operations.clone().update(cx, |hub, cx| {
            hub.clipboard = None;
            cx.notify();
        });
    }
    if no_file_windows(cx) && !exiting() {
        shared_preferences::entity(cx).update(cx, |state, cx| state.poll(cx));
    }
    #[cfg(all(windows, feature = "native-search-default"))]
    if !exiting() && crate::native_search_runtime::changed() {
        cx.refresh_windows();
    }
    if exiting() || launcher_only() || !cx.global::<Coordinator>().windows.is_empty() {
        let activation=cx.global::<Coordinator>().activation.clone();
        for _ in 0..2 {
            let Some(request)=activation.as_ref().and_then(|owner|owner.take_request()) else {break;};
            use fm_settings::single_instance::activation_reply::Reply;
            let result=if request.expired(){Reply::Expired}else if exiting(){Reply::Exiting}else{
                use fm_settings::single_instance::Target;
                let (received, target) = match &request.target {
                    Target::Activate => (Reply::Accepted, None),
                    Target::Path(path) => open_folder(path, cx),
                    Target::ThisPc => route_external_target(workspace_policy::ExternalTarget::ThisPc, cx),
                    Target::RecycleBin => route_external_target(workspace_policy::ExternalTarget::RecycleBin, cx),
                };
                if received!=Reply::Accepted {received}else if match target {Some(h)=>restore_exact(h,cx),None=>restore_or_reopen(cx)}{Reply::Accepted}else{Reply::WindowRestore}
            };
            request.complete_reason(result);
        }
    }
    if !exiting() {
        let mcp_bridge = cx.global::<Coordinator>().mcp_bridge.clone();
        for _ in 0..4 {
            let Some(call) = mcp_bridge.as_ref().and_then(|b| b.take_call()) else { break; };
            crate::mcp::dispatch_gui_call(call, cx);
        }
    }
    if let Some(deadline)=cx.global::<Coordinator>().review_deadline && !exiting() {
        if crate::mcp::review::in_progress() || cx.global::<Coordinator>().operations.read(cx).busy {
            cx.global_mut::<Coordinator>().review_deadline=Some(Instant::now()+Duration::from_secs(2));
        } else if Instant::now()>=deadline {
            request_exit(cx);
            return;
        }
    }
    let preferences = &settings::entity(cx).read(cx).prefs;
    let show_tray_icon = cx.global::<Coordinator>().review_deadline.is_none() && preferences.runtime.show_tray_icon;
    let left_action = match preferences.tray_left_action() {
        TrayLeftAction::RestoreWindow => tray::LeftAction::RestoreWindow,
        TrayLeftAction::OpenLauncher => tray::LeftAction::OpenLauncher,
    };
    let tray_restore_label = fm_settings::localization::tr("恢复 FilesMate");
    let next_tray_config = (
        show_tray_icon,
        matches!(left_action, tray::LeftAction::OpenLauncher),
        tray_restore_label,
    );
    let (restore_request,search_request,exit_request,available,changed)={
        let c=cx.global_mut::<Coordinator>();
        let tray_dirty = c.last_tray_config != Some(next_tray_config);
        if tray_dirty {
            c.last_tray_config = Some(next_tray_config);
        }
        let (show,search,exit) = c.tray.as_ref().map_or((false,false,false), |tray| {
            if tray_dirty {
                tray.set_left_action(left_action);
                tray.set_text(tray_text());
                tray.set_visible(show_tray_icon);
            }
            tray.take_requests()
        });
        let snapshot=c.tray.as_ref().map(|t|t.status().snapshot());
        let next=snapshot.as_ref().map(|s|(s.ready,s.registrations,s.taskbar_created));
        let changed=c.observed!=next;c.observed=next;
        (show,search,exit,snapshot.as_ref().is_some_and(|s|s.ready),changed)
    };
    if changed {
        record(serde_json::json!({"event":"tray_status","status":native_snapshot()}));
        // If Explorer/icon recovery fails, hidden windows regain an exit surface.
        if show_tray_icon && !available && !exiting() && !exit_request {
            if launcher_only() {
                if !restore_or_reopen(cx) { request_exit(cx); }
            } else {
                restore(cx,true);
            }
        }
        for handle in cx.windows() {let _=handle.update(cx,|_,window,_|window.refresh());}
        lifecycle::refresh_runtime();
    }
    if exit_request {request_exit(cx);}
    else if search_request&&!exiting() {
        quick_hotkey::open(cx);
        record(serde_json::json!({"event":"quick_opened_from_tray"}));
    }
    else if restore_request&&!exiting() {restore_or_reopen(cx);}
    if !exiting() { quick_hotkey::release_hidden_window(cx); }
    background_memory::poll(cx);
    crate::updates::tick(cx);
    if exiting() {progress_exit(cx);}
}
fn restore_exact(handle:AnyWindowHandle,cx:&mut App)->bool {
    let hwnd=cx.global::<Coordinator>().windows.iter().find_map(|(hwnd,h)|(*h==handle).then_some(*hwnd));
    let Some(hwnd)=hwnd else{return false;};
    if app_lifecycle::exiting(){return false;}
    if let Some(host)=handle.downcast::<workspace_host::Host>() {
        if !host.update(cx,|h,_,_|h.accepts_external_directory()).unwrap_or(false){return false;}
    }
    if !tray::restore_owned_window(hwnd){return false;}
    let restored=handle.update(cx,|_,w,_|{w.activate_window();w.refresh();}).is_ok();
    if restored {cx.global_mut::<Coordinator>().last=Some(hwnd);}
    lifecycle::refresh_runtime();restored
}
pub(super) fn open_captured_location(target: fm_application::input_path::Target, cx: &mut App) -> bool {
    use fm_settings::single_instance::activation_reply::Reply;
    if exiting() || cx.try_global::<Coordinator>().is_none() { return false; }
    let (received, window) = route_external_target(workspace_policy::ExternalTarget::File(target, None), cx);
    received == Reply::Accepted && match window {
        Some(handle) => restore_exact(handle, cx),
        None => restore_or_reopen(cx),
    }
}

fn open_folder(path:&std::path::Path,cx:&mut App)->(fm_settings::single_instance::activation_reply::Reply,Option<AnyWindowHandle>) {
    use fm_settings::single_instance::activation_reply::Reply;
    let file=match fm_application::input_path::resolve_normalized(path){Ok(file)=>file,Err(error)=>{
        record(serde_json::json!({"event":"folder_open_refused","error":error}));return (Reply::DirectoryRejected,None);
    }};
    // A resident instance can answer the Shell while restoring a minimized
    // window or building a new one. Rejected activations drop the listener.
    let selection = if cx.global::<Coordinator>().operations.read(cx).user_operations {
        crate::shell_reveal::PendingSelection::begin(&file)
    } else {
        None
    };
    route_external_target(workspace_policy::ExternalTarget::File(file, selection), cx)
}

fn route_external_target(target: workspace_policy::ExternalTarget, cx: &mut App) -> (fm_settings::single_instance::activation_reply::Reply, Option<AnyWindowHandle>) {
    use fm_settings::single_instance::activation_reply::Reply;
    let live=cx.windows();
    let primary=cx.try_global::<PrimaryWindow>().map(|p|p.0).filter(|h|live.iter().any(|w|w.downcast::<Browser>()==Some(*h)));
    if activation_target::primary_preferred(primary.is_some()) {
        let primary=primary.unwrap();
        // A live original primary retains its prior routing and rejection semantics.
        return (primary.update(cx,move|browser,_,cx|browser.open_external_target(target,cx)).unwrap_or(Reply::WindowUnavailable),None);
    }
    if no_file_windows(cx) {
        let Some(primary) = primary_window(cx) else { return (Reply::WindowUnavailable,None); };
        let reply = primary.update(cx,move|browser,_,cx|browser.open_external_target(target,cx))
            .unwrap_or(Reply::WindowUnavailable);
        return (reply,Some(primary.into()));
    }
    // Only registered file Hosts, never quick-search/preview windows or staged shells.
    let registered=cx.global::<Coordinator>().windows.values().copied().collect::<Vec<_>>();
    let hosts=registered.into_iter().filter(|h|live.contains(h)).filter_map(|h|h.downcast::<workspace_host::Host>()).collect::<Vec<_>>();
    let active=hosts.iter().map(|h|h.update(cx,|host,w,_|(host.accepts_external_directory(),w.is_window_active())).unwrap_or((false,false))).collect::<Vec<_>>();
    let Some(index)=activation_target::choose(&active) else {return (Reply::WindowUnavailable,None);};
    let host = hosts[index];
    let reply = host.update(cx, move |host, _, cx| host.open_external_target_active(target, cx))
        .unwrap_or(Reply::WindowUnavailable);
    (reply, Some(host.into()))
}
fn progress_exit(cx: &mut App) {
    #[cfg(feature="experimental-compact-index")]
    if crate::compact_owner::is_present(cx){progress_compact_exit(cx);return;}
    let (operations,started)={let c=cx.global::<Coordinator>();(c.operations.clone(),c.exit_started)};
    let hub=operations.read(cx);
    let idle=!hub.busy&&hub.system_pending==0&&!hub.recycle.is_busy()&&hub.shell.controller.is_stopped();
    // A local capture or persistence handshake can also prevent window removal.
    // Bound the entire exit sequence, including those gates, not only hub tasks.
    if started.is_some_and(|at|at.elapsed()>=Duration::from_secs(10)) {
            EXITING.store(false,Ordering::Release);
            let coordinator = cx.global_mut::<Coordinator>();
            coordinator.exit_started = None;
            coordinator.restart_after_import = false;
            ui_icons::system::resume_after_shutdown_cancel();
            operations.update(cx,|hub,cx| {
                hub.runtime.resume_after_shutdown_cancel();
                hub.message=fm_settings::localization::tr("后台任务未能及时结束。窗口已恢复，可检查后再次退出。").into();cx.notify();
            });
            for handle in cx.windows() {
                if let Some(handle)=handle.downcast::<Browser>() {
                    let _=handle.update(cx,|s,_,_| {s.session_closing=None;s.session_close_ready=false;s.session_close_hidden=false;});
                }
            }
            restore(cx,true);
            if no_file_windows(cx) && !tray_ready(cx) { restore_or_reopen(cx); }
            record(serde_json::json!({"event":"app_exit_wait_failed_visible","windows":cx.windows().len()}));
            return;
    }
    if !idle {return;}
    for handle in cx.windows() {
        if let Some(handle)=handle.downcast::<Browser>() {
            let _=handle.update(cx,|browser,window,cx| {
                if browser.prepare_session_close(cx) {window.remove_window();}
            });
        } else if let Some(handle)=handle.downcast::<workspace_host::Host>() {
            let _=handle.update(cx,|host,window,cx| {
                if host.prepare_app_exit(cx) {window.remove_window();}
            });
        } else {let _=handle.update(cx,|_,window,_|window.remove_window());}
    }
    if cx.windows().is_empty() {finish(cx);}
}
#[cfg(feature="experimental-compact-index")]
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum CompactExitStep{Wait,Prepare,Finish,Failure}
#[cfg(feature="experimental-compact-index")]
fn compact_exit_step(status:&crate::compact_owner::ExitStatus,idle:bool)->CompactExitStep{
 use crate::compact_owner::ExitStatus;
 match status{ExitStatus::Drained=>CompactExitStep::Finish,ExitStatus::Failed(_)=>CompactExitStep::Failure,
 ExitStatus::Ready if idle=>CompactExitStep::Prepare,_=>CompactExitStep::Wait}
}
#[cfg(feature="experimental-compact-index")]
fn report_compact_exit_failure(cx:&mut App){
 let error=crate::compact_owner::failure(cx).unwrap_or_else(||format!("{:?}",crate::compact_owner::exit_status(cx)));
 let Some(c)=cx.try_global::<Coordinator>()else{record(serde_json::json!({"event":"compact_exit_failed_no_coordinator","error":error}));return};
 if c.compact_failure_reported{return}let operations=c.operations.clone();cx.global_mut::<Coordinator>().compact_failure_reported=true;
 operations.update(cx,|hub,cx|{hub.message=format!("Compact shutdown failed: {error}");cx.notify();});
 // Visibility is restored, NOT producer/actor admission or legacy runtime resume.
 restore(cx,true);record(serde_json::json!({"event":"compact_exit_failed_visible","error":error,"success":false}));
}
#[cfg(feature="experimental-compact-index")]
fn progress_compact_exit(cx:&mut App){
 use crate::compact_owner::{self,ExitFailure,ExitStatus};
 compact_owner::poll(cx);
 let Some(status)=compact_owner::exit_status(cx)else{return};
 let operations=cx.global::<Coordinator>().operations.clone();
 let idle={let hub=operations.read(cx);!hub.busy&&hub.system_pending==0&&!hub.recycle.is_busy()&&hub.shell.controller.is_stopped()};
 match compact_exit_step(&status,idle){
  CompactExitStep::Finish=>{for handle in cx.windows(){let _=handle.update(cx,|_,w,_|w.remove_window());}if cx.windows().is_empty(){finish(cx);}return},
  CompactExitStep::Failure=>{report_compact_exit_failure(cx);return},
  _=>{}
 }
 // After accepted close only the real owner state may decide success/failure.
 // In particular never execute the old ten-second resume branch.
 if matches!(status,ExitStatus::Closing|ExitStatus::Clean|ExitStatus::Draining){return}
 let Some(deadline)=compact_owner::shutdown_deadline(cx)else{compact_owner::reject_exit(cx,ExitFailure::MissingDeadline);report_compact_exit_failure(cx);return};
 if Instant::now()>=deadline{compact_owner::reject_exit(cx,ExitFailure::BoundaryDeadline);report_compact_exit_failure(cx);return}
 if !idle{return}
 let mut ready=true;let mut boundary_error=None;
 for handle in cx.windows(){
  if let Some(handle)=handle.downcast::<Browser>(){
   match handle.update(cx,|browser,_,cx|{let ready=browser.prepare_session_close(cx);(ready,browser.session_close_failed)}){
    Ok((_,true))=>boundary_error=Some("session capture/persistence failed before compact shutdown".to_owned()),
    Ok((value,false))=>ready&=value,Err(_)=>ready=false,
   }
  }else if let Some(handle)=handle.downcast::<workspace_host::Host>(){ready&=handle.update(cx,|host,_,cx|host.prepare_app_exit(cx)).unwrap_or(false);}
 }
 if let Some(error)=boundary_error{compact_owner::reject_exit(cx,ExitFailure::Boundary(error));report_compact_exit_failure(cx);return}
 if !ready{return}
 match compact_owner::try_begin_shutdown(cx,deadline){Ok(true)=>record(serde_json::json!({"event":"compact_shutdown_accepted","success":false})),Ok(false)=>{},Err(_)=>report_compact_exit_failure(cx)}
}
fn finish(cx: &mut App) {
    #[cfg(feature="experimental-compact-index")]
    if crate::compact_owner::is_present(cx)&&!matches!(crate::compact_owner::exit_status(cx),Some(crate::compact_owner::ExitStatus::Drained)){return;}
    quick_hotkey::stop(cx);
    crate::dialog_companion::shutdown(cx);
    crate::transfer_ui::shutdown_shared_service();
    crate::command_palette::flush_frecency(cx);
    LAUNCHER_ONLY.store(false, Ordering::Release);
    ui_icons::system::stop();
    if cx.try_global::<Coordinator>().is_some() { let c=cx.global_mut::<Coordinator>();if let Some(tray)=&mut c.tray {tray.stop();}}
    #[cfg(feature="experimental-compact-index")]
    let compact=crate::compact_owner::is_present(cx);
    #[cfg(not(feature="experimental-compact-index"))]
    let compact=false;
    if !compact {
        settings::entity(cx).update(cx, |state, _| state.flush());
    }
    record(serde_json::json!({"event":"app_exit_native_cleanup","tray":native_snapshot()}));
    if cx.try_global::<Coordinator>().is_some_and(|c| c.restart_after_import) {
        RESTART_AFTER_IMPORT.store(true, Ordering::Release);
    }
    cx.quit();
}
pub(super) fn after_window_closed(cx: &mut App) {
    cull(cx);
    schedule_memory_release(cx);
    let live = cx.windows();
    if cx.try_global::<PrimaryWindow>().is_some_and(|p| !live.contains(&p.0.into())) {
        cx.remove_global::<PrimaryWindow>();
    }
    if cx.try_global::<IndependentSearchWindow>().is_some_and(|p| !live.contains(&p.0.into())) {
        cx.remove_global::<IndependentSearchWindow>();
    }
    if exiting() || !no_file_windows(cx) { return; }
    // The decision may have closed its window before the MCP peer has
    // checked the user's selection or received the operation receipt.
    if cx.global::<Coordinator>().review_deadline.is_some() {return;}
    match last_file_window_closed(cx) {
        LastWindowClosed::KeepBackground => {
            if !LAUNCHER_ONLY.swap(true, Ordering::AcqRel) {
                record(serde_json::json!({"event":"launcher_residency_entered"}));
                lifecycle::refresh_runtime();
            }
        }
        LastWindowClosed::Exit => request_exit(cx),
    }
}

// Keep directory and preview caches hot while the allocator can already
// return freed scan buffers, closed windows and discarded frame storage.
pub(crate) fn schedule_heap_release(cx: &mut App) {
    if !exiting() && cx.has_global::<Coordinator>() {
        cx.global_mut::<Coordinator>().heap_idle.request(Instant::now());
    }
}

pub(crate) fn schedule_memory_release(cx: &mut App) {
    schedule_heap_release(cx);
    if !exiting() && cx.has_global::<Coordinator>() {
        cx.global_mut::<Coordinator>().memory_release_at = Some(Instant::now() + background_memory::GRACE);
    }
}

impl Browser {
    pub(super) fn request_window_close(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.is_picker() {
            self.picker_cancel(None, cx);
            return true;
        }
        if self.session_close_hidden && self.session_closing.is_some() {return false;}
        if compact_owns_window_close(cx){return false;}
        if !workspace_host::panes_close_idle(self,cx) {
            self.operation_error(fm_settings::localization::tr("请完成分栏中的编辑或等待操作结束后关闭").into(),cx);
            return false;
        }
        let ready = self.prepare_session_close(cx);
        if !ready && self.is_primary && self.session_closing.is_some() && tray::visible_owned_window(self.native_handle) {
            self.session_close_hidden = tray::hide_owned_window(self.native_handle);
        }
        ready
    }

    pub(super) fn show_after_incomplete_close(&mut self) {
        if std::mem::take(&mut self.session_close_hidden) {
            tray::restore_owned_window(self.native_handle);
        }
    }
    pub(crate) fn cancel_for_app_exit(&mut self, cx: &mut Context<Self>) {
        self.directory_marquee_cancel(cx);
        workspace_host::cancel_panes(self,cx);
        self.close_file_context(cx);
        self.cancel_tab_transfer(cx);
        self.workspace_transfer=None; // Ownership moves only inside its synchronous commit.
        self.workspace_policy.cancel_rename();self.naming=None;self.cancel_batch_rename();
        self.pending_tab_close=None;
        self.native_drags.cancel_all();
        self.cancel_collection_drop(cx);
        self.cancel_settings_delete(cx);
        self.suspend_view_thumbnails(cx);
        for tab in &mut self.tabs {
            tab.task.cancel();tab.session.cancel(Lane::Query);tab.session.cancel(Lane::Preview);
            if let Some(media)=&tab.media {media.update(cx,|m,cx|m.deactivate(cx));}
            let session=tab.session.id;
            self.operations.update(cx,|hub,_|hub.recycle.cancel(session));
        }
        self.pending_operations.retain(|_,action|!matches!(action,CapturedAction::NativeDrag(_)));
    }
}

#[cfg(all(test,feature="experimental-compact-index"))]
mod compact_exit_tests{
 use super::*;use crate::compact_owner::{ExitStatus,ExitFailure};
 #[test]fn only_real_drained_permits_finish(){
  for status in [ExitStatus::Starting,ExitStatus::Ready,ExitStatus::Closing,ExitStatus::Clean,ExitStatus::Draining]{assert_ne!(compact_exit_step(&status,true),CompactExitStep::Finish);}
  assert_eq!(compact_exit_step(&ExitStatus::Drained,false),CompactExitStep::Finish);
 }
 #[test]fn accepted_close_never_returns_to_prepare_or_resume(){
  for idle in [false,true]{for status in [ExitStatus::Closing,ExitStatus::Clean,ExitStatus::Draining]{assert_eq!(compact_exit_step(&status,idle),CompactExitStep::Wait);}}
  assert_eq!(compact_exit_step(&ExitStatus::Ready,false),CompactExitStep::Wait);assert_eq!(compact_exit_step(&ExitStatus::Ready,true),CompactExitStep::Prepare);
 }
 #[test]fn startup_and_deadline_failures_are_not_success(){
  for failure in [ExitFailure::StartingCancelled,ExitFailure::MissingDeadline,ExitFailure::BoundaryDeadline]{assert_eq!(compact_exit_step(&ExitStatus::Failed(failure),true),CompactExitStep::Failure);}
 }
}
