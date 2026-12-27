//! Read-only queries and user-directed actions on the resulting process instances.
mod cancel_identity;
mod live_recycle;
mod modules;
pub(crate) mod native;
mod path_policy;
mod process;
pub(crate) mod recycle;
mod report_copy;
mod row236;
mod view;
mod volume236_model;
mod volume236_native;
mod worker;

#[cfg(feature = "alt204-diagnostic")]
pub(crate) use row236::diagnostic236;

use crate::*;
use std::{collections::BTreeSet, path::Path, rc::Rc};

type ProcessKey = (u32, u64);

struct QueryLifetime(Cancel);
impl Drop for QueryLifetime {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

#[derive(Clone)]
struct EndRequest {
    token: u64,
    owners: BTreeSet<ProcessKey>,
}

pub struct State {
    expanded: BTreeSet<ProcessKey>,
    chosen: BTreeSet<ProcessKey>,
    has_result: bool,
    copied_item: Option<(u64, std::time::Instant)>,
    confirm_end: Option<EndRequest>,
    recycle: Option<FileRequest>,
    acting: bool,
    action_note: String,
    show_diagnostics: bool,
    generation: u64,
    files: Vec<LocatedFile>,
    drive: Option<PathBuf>,
    first_is_folder: Option<bool>,
    report: Option<native::Report>,
    report_serial: u64,
    resources: Vec<Vec<row236::Resource>>,
    busy: bool,
    error: String,
    lifetime: Rc<QueryLifetime>,
    scroll: ScrollHandle,
    scroll_grab: Rc<std::cell::Cell<Option<f32>>>,
}

impl State {
    fn new(files: Vec<LocatedFile>, drive: Option<PathBuf>) -> Self {
        Self {
            expanded: BTreeSet::new(),
            chosen: BTreeSet::new(),
            has_result: false,
            copied_item: None,
            confirm_end: None,
            recycle: None,
            acting: false,
            action_note: String::new(),
            show_diagnostics: false,
            generation: 0,
            files,
            drive,
            first_is_folder: None,
            report: None,
            report_serial: 0,
            resources: Vec::new(),
            busy: false,
            error: String::new(),
            lifetime: Rc::new(QueryLifetime(Cancel::default())),
            scroll: ScrollHandle::new(),
            scroll_grab: Default::default(),
        }
    }

    fn owners(&self) -> &[native::Owner] {
        if !self.error.is_empty() { return &[]; }
        self.report.as_ref().map_or(&[], |report| report.owners.as_slice())
    }

    fn ready(&self, generation: u64) -> bool {
        self.generation == generation && !self.busy && !self.acting && self.error.is_empty()
            && self.report.as_ref().is_some_and(|report| !report.cancelled)
    }

    fn selected(&self) -> impl Iterator<Item = &native::Owner> {
        self.owners().iter().filter(|owner| owner.can_end && self.chosen.contains(&owner.key()))
    }

    fn fail_query(&mut self, error: String) {
        self.report_serial += 1;
        // A later retry clears the error before it starts. Never show stale
        // processes during that retry, and free any cached paths immediately.
        self.copied_item = None;
        self.report = None;
        self.resources.clear();
        self.confirm_end = None;
        self.error = error;
    }

    fn set_report(&mut self, report: native::Report) {
        self.report_serial += 1;
        self.error.clear();
        self.copied_item = None;
        let keys: BTreeSet<_> = report.owners.iter().map(native::Owner::key).collect();
        self.expanded.retain(|key| keys.contains(key));
        // Only the first successful query preselects eligible owners. A
        // refresh must not add a process to a pending user choice, including
        // a new process with the same PID but a different creation time.
        self.confirm_end = None;
        if !report.cancelled {
            self.chosen = report.owners.iter()
                .filter(|owner| owner.can_end && (self.chosen.contains(&owner.key())
                    || (!self.has_result && (self.recycle.is_none() || report.owners.len() == 1))))
                .map(native::Owner::key)
                .collect();
            self.has_result = true;
        }
        if self.owners().is_empty() && report.owners.len() == 1 {
            self.expanded.insert(report.owners[0].key());
        }
        if !report.targets.is_empty() {
            self.files.clone_from(&report.targets);
        }
        record(serde_json::json!({
            "event": "lock_owner_report", "generation": self.generation,
            "cancelled": report.cancelled, "scanned": report.scanned, "partial": report.partial,
            "notices": report.notices, "volume": report.coverage.volume,
            "checked_processes": report.coverage.processes_checked,
            "restricted_processes": report.coverage.processes_restricted,
            "unresolved_handles": report.coverage.unresolved_handles,
            "pids": report.owners.iter().map(|owner| owner.pid).collect::<Vec<_>>(),
        }));
        self.resources = report.owners.iter().map(row236::resources).collect();
        self.report = Some(report);
    }
}

fn query_scope(files: &[LocatedFile], drive: Option<&Path>, cancel: &Cancel) -> Result<native::Report, String> {
    // A drive query also returns a captured root. Rechecks must stay bound to
    // that identity if the drive letter has since been reused.
    match (files.is_empty(), drive) {
        (true, Some(drive)) => worker::query_drive(drive, cancel),
        _ => worker::query(files, cancel),
    }
}

struct ActionReport {
    touched: usize,
    pending: usize,
    no_window: usize,
    failed: usize,
    first_error: Option<String>,
    previously_selected: BTreeSet<ProcessKey>,
    after: Result<native::Report, String>,
}

impl ActionReport {
    fn describe(&self) -> String {
        let tr = fm_settings::localization::tr;
        let fmt = fm_settings::localization::format;
        let Ok(report) = &self.after else {
            return tr("lock.owner.followup_failed").to_owned();
        };
        let still_used = report.owners.iter()
            .filter(|owner| self.previously_selected.contains(&owner.key())).count();
        if self.failed > 0 {
            return fmt("lock.owner.batch_failed", &[
                ("count", self.failed.to_string()),
                ("reason", self.first_error.clone().unwrap_or_default()),
            ]);
        }
        if self.no_window > 0 && still_used > 0 {
            return fmt("lock.owner.batch_no_window", &[("count", self.no_window.to_string())]);
        }
        if self.pending > 0 && still_used > 0 {
            return tr("lock.owner.close_pending").to_owned();
        }
        if self.touched == 0 {
            return tr("lock.owner.no_longer_seen").to_owned();
        }
        if still_used == 0 && !report.partial && report.owners.is_empty() {
            return tr("lock.owner.released").to_owned();
        }
        fmt("lock.owner.batch_remaining", &[("count", report.owners.len().to_string())])
    }
}

fn action_error(error: std::io::Error) -> String {
    let tr = fm_settings::localization::tr;
    if error.raw_os_error() == Some(5) {
        return tr("lock.owner.process_restricted").to_owned();
    }
    let message = error.to_string();
    match message.as_str() {
        "lock.owner.process_changed" => tr("lock.owner.process_changed").to_owned(),
        "lock.owner.process_restricted" => tr("lock.owner.process_restricted").to_owned(),
        "lock.owner.close_denied" => tr("lock.owner.close_denied").to_owned(),
        _ => message,
    }
}

fn act_on_scope(
    files: &[LocatedFile],
    drive: Option<&Path>,
    captured: BTreeSet<ProcessKey>,
    action: process::Action,
    cancel: &Cancel,
) -> Result<ActionReport, String> {
    // Apply the command only to the selected process instances that still
    // appear in a new query of the same target identities.
    let before = query_scope(files, drive, cancel)?;
    if before.cancelled || cancel.is_cancelled() {
        return Err(fm_settings::localization::tr("查询已取消").to_owned());
    }
    let owners: Vec<_> = before.owners.into_iter()
        .filter(|owner| owner.can_end && captured.contains(&owner.key()))
        .collect();
    if cancel.is_cancelled() {
        return Err(fm_settings::localization::tr("查询已取消").to_owned());
    }
    let results = process::act_many(&owners, action);
    let mut pending = 0;
    let mut no_window = 0;
    let mut failed = 0;
    let mut first_error = None;
    for result in results {
        match result {
            Ok(process::Status::Exited) => {}
            Ok(process::Status::Pending) => pending += 1,
            Ok(process::Status::NoWindow) => no_window += 1,
            Err(error) => {
                failed += 1;
                first_error.get_or_insert_with(|| action_error(error));
            }
        }
    }
    Ok(ActionReport {
        touched: owners.len(),
        pending,
        no_window,
        failed,
        first_error,
        previously_selected: captured,
        after: query_scope(files, drive, cancel),
    })
}

impl Browser {
    pub(crate) fn dismiss_lock_owners(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(state) = self.lock_owners.as_mut() else { return false; };
        if state.confirm_end.take().is_some() {
            window.focus(&self.semantic_focus(71605, cx));
        } else {
            self.lock_owners = None;
            window.focus(&self.focus);
        }
        cx.notify();
        true
    }

    pub(crate) fn open_lock_owners(&mut self, files: Vec<LocatedFile>, cx: &mut Context<Self>) {
        if files.is_empty() || files.len() > 64 {
            return;
        }
        // Resolve the first icon from the captured row without touching the filesystem.
        let mut state = State::new(files, None);
        let first = &state.files[0];
        state.first_is_folder = self.tabs.get(self.active).and_then(|tab| {
            if tab.session.directory == first.path {
                return Some(true);
            }
            tab.cache.values().find(|row| row.available && &row.entry.file == first)
                .map(|row| row.entry.is_dir)
        });
        self.lock_owners = Some(state);
        self.refresh_lock_owners(cx);
    }

    pub(crate) fn open_drive_lock_owners(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.lock_owners = Some(State::new(vec![], Some(path)));
        self.refresh_lock_owners(cx);
    }

    fn refresh_lock_owners(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.lock_owners.as_mut().filter(|state| !state.busy && !state.acting) else { return; };
        state.busy = true;
        state.copied_item = None;
        state.error.clear();
        state.action_note.clear();
        state.confirm_end = None;
        state.generation = next();
        state.lifetime = Rc::new(QueryLifetime(Cancel::default()));
        let (generation, files, drive, cancel) = (state.generation, state.files.clone(), state.drive.clone(), state.lifetime.0.clone());
        record(serde_json::json!({
            "event": "lock_owner_query_started", "generation": generation,
            "files": files, "drive": drive, "read_only": true,
        }));
        let task = cx.background_executor().spawn(async move { query_scope(&files, drive.as_deref(), &cancel) });
        cx.spawn(async move |host, cx| {
            let result = task.await;
            let _ = host.update(cx, |host, cx| {
                let Some(state) = host.lock_owners.as_mut().filter(|state| state.generation == generation) else { return; };
                state.busy = false;
                if state.lifetime.0.is_cancelled() {
                    state.set_report(native::Report { partial: true, cancelled: true, ..Default::default() });
                } else {
                    match result {
                        Ok(report) => state.set_report(report),
                        Err(error) => {
                            record(serde_json::json!({"event":"lock_owner_query_error","generation":generation,"error":error}));
                            state.fail_query(error);
                        }
                    }
                }
                host.sync_recycle_lock(cx);
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    fn toggle_lock_owner_selection(&mut self, generation: u64, key: ProcessKey, cx: &mut Context<Self>) {
        let Some(state) = self.lock_owners.as_mut().filter(|state| state.ready(generation)) else { return; };
        if state.owners().iter().any(|owner| owner.key() == key && owner.can_end) {
            if !state.chosen.remove(&key) {
                state.chosen.insert(key);
            }
            state.confirm_end = None;
            cx.notify();
        }
    }

    fn toggle_all_lock_owners(&mut self, generation: u64, cx: &mut Context<Self>) {
        let Some(state) = self.lock_owners.as_mut().filter(|state| state.ready(generation)) else { return; };
        let eligible: BTreeSet<_> = state.owners().iter()
            .filter(|owner| owner.can_end).map(native::Owner::key).collect();
        if state.chosen == eligible {
            state.chosen.clear();
        } else {
            state.chosen = eligible;
        }
        state.confirm_end = None;
        cx.notify();
    }

    fn request_lock_owner_end(&mut self, generation: u64, cx: &mut Context<Self>) {
        let Some(state) = self.lock_owners.as_mut().filter(|state| state.ready(generation)) else { return; };
        if state.recycle.is_some() { return; }
        let owners: BTreeSet<_> = state.selected().map(native::Owner::key).collect();
        if !owners.is_empty() {
            state.confirm_end = Some(EndRequest { token: next(), owners });
            state.action_note.clear();
            cx.notify();
        }
    }

    fn run_lock_owner_action(&mut self, generation: u64, action: process::Action, confirmation: Option<u64>, cx: &mut Context<Self>) {
        let Some(state) = self.lock_owners.as_mut().filter(|state| state.ready(generation)) else { return; };
        if let Some(request) = state.recycle.as_ref() {
            if action != process::Action::Release { return; }
            if !self.operations.read(cx).allows_recycle_retry(request, cx) {
                state.action_note = fm_settings::localization::tr("lock.recycle.unavailable").into();
                cx.notify();
                return;
            }
        }
        let captured: BTreeSet<_> = match action {
            process::Action::Release if state.confirm_end.is_none() => state.selected().map(native::Owner::key).collect(),
            process::Action::End => {
                let Some(confirm) = state.confirm_end.take_if(|request| Some(request.token) == confirmation) else { return; };
                confirm.owners
            }
            _ => return,
        };
        if captured.is_empty() {
            return;
        }
        state.acting = true;
        state.action_note = fm_settings::localization::tr("lock.owner.closing").to_owned();
        let (files, drive, cancel) = (state.files.clone(), state.drive.clone(), state.lifetime.0.clone());
        let task = cx.background_executor().spawn(async move {
            act_on_scope(&files, drive.as_deref(), captured, action, &cancel)
        });
        cx.spawn(async move |host, cx| {
            let result = task.await;
            let _ = host.update(cx, |host, cx| {
                let Some(state) = host.lock_owners.as_mut().filter(|state| state.generation == generation && state.acting) else { return; };
                state.acting = false;
                // Dismissal drops the query lifetime. A late result, failed close or
                // incomplete follow-up must never trigger a recycle.
                if action == process::Action::Release && !state.lifetime.0.is_cancelled()
                    && let (Some(request), Ok(done)) = (&state.recycle, &result)
                    && done.released_for_recycle(request)
                {
                    host.retry_locked_recycle(generation, cx);
                    return;
                }
                match result {
                    Ok(result) => {
                        state.action_note = result.describe();
                        match result.after {
                            Ok(report) => state.set_report(report),
                            Err(error) => state.fail_query(error),
                        }
                    }
                    Err(error) => {
                        state.fail_query(error);
                        state.action_note = fm_settings::localization::tr("lock.owner.action_recheck_failed").to_owned();
                    }
                }
                host.sync_recycle_lock(cx);
                cx.notify();
            });
        }).detach();
        cx.notify();
    }
}

pub(crate) fn worker_entry() -> i32 {
    worker::entry()
}

pub(crate) fn drive_query_path(path: &Path) -> Result<PathBuf, String> {
    let (path, root) = path_policy::normalize(path)?;
    if !root {
        return Err("Expected an explicit local drive root".into());
    }
    Ok(path)
}
