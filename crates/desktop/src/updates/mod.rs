//! FilesMate's GitHub release channel and in-app installation coordinator.
mod release;
mod mirrors;
mod windows_proxy;
mod transfer;
mod showcase;
mod showcase_ui;
mod ui;
pub(crate) use release::{current_notes, current_raw_section};
pub(crate) use showcase::{TryAction, VisualScene};
pub(crate) use showcase_ui::{render_visual_scene, reset_showcase};
pub(crate) use ui::structured_notes_view;

use crate::{app_lifecycle, diagnostics, settings, App, Browser, Duration, Global, Instant, OperationHub};
use fm_settings::{profile_paths, Preferences};
use gpui::Entity;
use release::Available;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Child,
    sync::{Arc, atomic::{AtomicU64, Ordering}},
};
use transfer::{Downloaded, Receipt};

const PRODUCT: &str = "FilesMate.TestBeta.StartupP0";
const PREF_KEY: &str = "filesmate_update_v1";

#[derive(Clone)]
pub(super) struct Owner {
    target: PathBuf,
    updates: PathBuf,
}

pub(crate) fn owner(exe: &Path, profile: &profile_paths::Plan) -> Option<Owner> {
    if profile.mode != profile_paths::Mode::TestInstalled { return None; }
    // Startup has already validated the same marker against the channel profile.
    let marker = exe.parent()?.join(profile_paths::TEST_INSTALL_OWNER_FILE);
    let bytes = fs::read(marker).ok()?;
    if bytes.len() > 256 * 1024 { return None; }
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    if value["product_id"].as_str()? != PRODUCT || value["version"].as_str()? != diagnostics::VERSION {
        return None;
    }
    let target = PathBuf::from(value["install_root"].as_str()?);
    let root = PathBuf::from(value["profile_root"].as_str()?);
    (root.join("data") == profile.data_directory && root.join("settings-v1") == profile.settings_directory)
        .then(|| Owner { target, updates: root.join("data").join("updates-v1") })
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(default)]
struct Policy {
    auto_check: bool,
    auto_install: bool,
}

impl Default for Policy {
    fn default() -> Self { Self { auto_check: true, auto_install: false } }
}

fn policy(prefs: &Preferences) -> Policy {
    let Some(value) = prefs.extensions.get(PREF_KEY) else { return Policy::default(); };
    let mut result: Policy = serde_json::from_value(value.clone()).unwrap_or_default();
    // Keep an older opt-out from automatic reminders when it did not also enable installation.
    if value["notify"] == false && !result.auto_install { result.auto_check = false; }
    result
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode { Manual, Automatic }

enum Phase {
    Idle,
    Checking { manual: bool },
    Current,
    Available,
    Downloading { progress: Arc<AtomicU64>, shown_percent: u64 },
    Staged { package: Downloaded, mode: Mode },
    Starting,
    Installing { package: Downloaded, child: Child, mode: Mode, authorized: bool },
    Failed(String),
}

impl Phase {
    fn can_check(&self) -> bool {
        matches!(self, Self::Idle | Self::Current | Self::Available | Self::Failed(_))
    }

    fn manual_action(&self, installed: bool, has_release: bool) -> Option<&'static str> {
        if !installed || !has_release { return None; }
        match self {
            Self::Available | Self::Staged { mode: Mode::Automatic, .. } => Some("立即更新"),
            Self::Failed(_) => Some("重试下载"),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Panel { Offer, Receipt }

struct State {
    owner: Option<Owner>,
    operations: Entity<OperationHub>,
    phase: Phase,
    panel: Option<Panel>,
    available: Option<Available>,
    skipped: Option<String>,
    receipt: Option<Receipt>,
    next_check: Instant,
    next_tick: Instant,
}
impl Global for State {}

pub(super) fn install(owner: Option<Owner>, operations: Entity<OperationHub>, cx: &mut App) {
    let applied = owner.as_ref().and_then(|owner| transfer::receipt(&owner.updates));
    let now = Instant::now();
    cx.set_global(State {
        owner, operations, phase: Phase::Idle,
        panel: applied.as_ref().filter(|(_, fresh)| *fresh).map(|_| Panel::Receipt),
        available: None, skipped: None, receipt: applied.map(|(receipt, _)| receipt),
        next_check: now + Duration::from_secs(8), next_tick: now,
    });
}

fn refresh(cx: &mut App) {
    for handle in cx.windows() { let _ = handle.update(cx, |_, w, _| w.refresh()); }
}

fn check(cx: &mut App, manual: bool) {
    let state = cx.global_mut::<State>();
    if !state.phase.can_check() { return; }
    if manual && state.panel == Some(Panel::Offer) { state.panel = None; }
    state.phase = Phase::Checking { manual };
    state.next_check = Instant::now() + Duration::from_secs(12 * 60 * 60);
    let task = cx.background_executor().spawn(async { transfer::check(diagnostics::VERSION) });
    cx.spawn(async move |cx| {
        let result = task.await;
        let _ = cx.update(|cx| {
            let prefs = policy(&settings::entity(cx).read(cx).prefs);
            let state = cx.global_mut::<State>();
            let Phase::Checking { manual } = state.phase else { return; };
            match result {
                Ok(Some(available)) => {
                    // Manual checks report inline. Only a background check needs a reminder.
                    if !manual && prefs.auto_check && !prefs.auto_install
                        && state.skipped.as_ref() != Some(&available.version) && state.panel != Some(Panel::Receipt) {
                        state.panel = Some(Panel::Offer);
                    }
                    state.available = Some(available);
                    state.phase = Phase::Available;
                }
                Ok(None) => {
                    state.available = None;
                    state.phase = Phase::Current;
                    if state.panel == Some(Panel::Offer) { state.panel = None; }
                }
                Err(error) => {
                    // A failed check must not turn an old offer into a download retry.
                    state.available = None;
                    if state.panel == Some(Panel::Offer) { state.panel = None; }
                    state.phase = Phase::Failed(error);
                }
            }
            refresh(cx);
        });
    }).detach();
}

fn download(cx: &mut App, mode: Mode) {
    let state = cx.global_mut::<State>();
    // Keep the initiating surface. Settings shows progress inline and an open
    // reminder keeps its own progress bar.
    if let Phase::Staged { mode: staged_mode, .. } = &mut state.phase {
        if mode == Mode::Manual { *staged_mode = mode; }
        return;
    }
    if !matches!(state.phase, Phase::Available | Phase::Failed(_)) { return; }
    let (Some(owner), Some(available)) = (state.owner.clone(), state.available.clone()) else { return; };
    let progress = Arc::new(AtomicU64::new(0));
    state.phase = Phase::Downloading { progress: progress.clone(), shown_percent: 0 };
    let task = cx.background_executor().spawn(async move { transfer::download(owner, available, progress) });
    cx.spawn(async move |cx| {
        let result = task.await;
        let _ = cx.update(|cx| {
            let state = cx.global_mut::<State>();
            state.phase = match result {
                Ok(package) => Phase::Staged { package, mode },
                Err(error) => Phase::Failed(error),
            };
            refresh(cx);
        });
    }).detach();
}

fn start_installer(cx: &mut App, package: Downloaded, mode: Mode) {
    cx.global_mut::<State>().phase = Phase::Starting;
    let task = cx.background_executor().spawn(async move {
        let child = package.launch();
        (package, child)
    });
    cx.spawn(async move |cx| {
        let (package, child) = task.await;
        let _ = cx.update(|cx| {
            let state = cx.global_mut::<State>();
            state.phase = match child {
                Ok(child) => Phase::Installing { package, child, mode, authorized: false },
                Err(error) => {
                    package.clean();
                    Phase::Failed(error)
                }
            };
            refresh(cx);
        });
    }).detach();
}

#[repr(C)]
struct LastInput { size: u32, tick: u32 }
#[link(name = "user32")]
unsafe extern "system" { fn GetLastInputInfo(input: *mut LastInput) -> i32; }
#[link(name = "kernel32")]
unsafe extern "system" { fn GetTickCount() -> u32; }

fn input_idle() -> bool {
    let mut input = LastInput { size: std::mem::size_of::<LastInput>() as u32, tick: 0 };
    unsafe { GetLastInputInfo(&mut input) != 0 && GetTickCount().wrapping_sub(input.tick) >= 90_000 }
}

fn installation_safe(cx: &mut App, mode: Mode, prefs: Policy) -> bool {
    if app_lifecycle::exiting() { return false; }
    if mode == Mode::Automatic && (automatic_paused(cx.global::<State>(), prefs) || !input_idle()) { return false; }
    let hub = cx.global::<State>().operations.read(cx);
    if !hub.settings_delete_available() || hub.operation_policy.pending_delete().is_some()
        || hub.history_pending.is_some() { return false; }
    for window in cx.windows() {
        if let Some(browser) = window.downcast::<Browser>() {
            if browser.update(cx, |b, _, _| b.naming.is_some() || b.batch_rename.is_some()
                || b.lock_owners.is_some() || b.inline_create_visible() || b.tag_selection_visible()).unwrap_or(true) {
                return false;
            }
        }
    }
    true
}

fn automatic_paused(state: &State, prefs: Policy) -> bool {
    !prefs.auto_install || state.available.as_ref().is_some_and(|r| state.skipped.as_ref() == Some(&r.version))
}

pub(super) fn tick(cx: &mut App) {
    let Some(state) = cx.try_global::<State>() else { return; };
    let now = Instant::now();
    if now < state.next_tick || app_lifecycle::exiting() { return; }
    cx.global_mut::<State>().next_tick = now + Duration::from_secs(1);
    let prefs = policy(&settings::entity(cx).read(cx).prefs);
    let state = cx.global::<State>();
    let allow_automatic_work = !app_lifecycle::launcher_only();
    if allow_automatic_work && state.phase.can_check()
        && prefs.auto_check && now >= state.next_check {
        check(cx, false);
        return;
    }
    if allow_automatic_work && matches!(state.phase, Phase::Available) && state.owner.is_some() && prefs.auto_install
        && state.available.as_ref().is_some_and(|r| state.skipped.as_ref() != Some(&r.version)) {
        download(cx, Mode::Automatic);
        return;
    }
    let candidate = match &state.phase {
        Phase::Staged { mode, .. } if allow_automatic_work || *mode == Mode::Manual => Some((*mode, false)),
        Phase::Installing { package, mode, authorized: false, .. } if package.ready_to_close() => Some((*mode, true)),
        _ => None,
    };
    if let Some((mode, authorize)) = candidate {
        if installation_safe(cx, mode, prefs) {
            let phase = &mut cx.global_mut::<State>().phase;
            if authorize {
                if let Phase::Installing { package, authorized, .. } = phase {
                    *authorized = package.allow_close().is_ok();
                }
            } else if let Phase::Staged { package, .. } = phase {
                let package = package.clone();
                start_installer(cx, package, mode);
                refresh(cx);
                return;
            }
        }
    }
    let paused = automatic_paused(cx.global::<State>(), prefs);
    let state = cx.global_mut::<State>();
    let changed = match &mut state.phase {
        Phase::Downloading { progress, shown_percent, .. } => {
            let percent = progress.load(Ordering::Acquire) * 100 / state.available.as_ref().map_or(1, |r| r.bytes);
            let changed = *shown_percent != percent;
            *shown_percent = percent;
            changed
        }
        Phase::Installing { package, child, mode, authorized } => {
            if *mode == Mode::Automatic && paused && !*authorized {
                let _ = package.cancel_close();
            }
            if matches!(child.try_wait(), Ok(None)) { false } else {
                if *mode == Mode::Automatic && paused && !*authorized {
                    state.phase = Phase::Staged { package: package.reset_handshake(), mode: *mode };
                } else {
                    package.clean();
                    state.phase = Phase::Failed(fm_settings::localization::tr("更新未完成。可以重新检查并重试。").into());
                }
                true
            }
        }
        _ => false,
    };
    if changed { refresh(cx); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_update_requires_an_installed_copy_and_a_known_release() {
        assert_eq!(Phase::Available.manual_action(true, true), Some("立即更新"));
        assert_eq!(Phase::Available.manual_action(false, true), None);
        assert_eq!(Phase::Available.manual_action(true, false), None);
        let failed = Phase::Failed(String::new());
        assert_eq!(failed.manual_action(true, true), Some("重试下载"));
        assert_eq!(failed.manual_action(true, false), None);
        assert_eq!(failed.manual_action(false, true), None);
    }

    #[test]
    fn no_duplicate_actions_while_busy() {
        for phase in [Phase::Checking { manual: true }, Phase::Checking { manual: false },
                      Phase::Downloading { progress: Arc::default(), shown_percent: 0 }, Phase::Starting] {
            assert!(!phase.can_check());
            assert_eq!(phase.manual_action(true, true), None);
        }
        for phase in [Phase::Idle, Phase::Current] {
            assert!(phase.can_check());
            assert_eq!(phase.manual_action(true, false), None);
        }
    }
}
