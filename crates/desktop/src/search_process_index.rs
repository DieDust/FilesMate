use crate::{lertaro_approved_launcher::{ApprovalBatch, index_access}, lertaro_live_setup as setup,
    lertaro_live_ui as live, lertaro_startup as startup};
use fm_settings::search_preferences::LiveResumeIntents;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::{Path, PathBuf}, sync::Mutex};

pub(super) type ResumeEdit = (u8, String, bool);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ResumeEdits {
    schema: u8,
    edits: Vec<ResumeEdit>,
}

impl Default for ResumeEdits {
    fn default() -> Self { Self { schema: 1, edits: Vec::new() } }
}

impl ResumeEdits {
    fn path(settings: &Path) -> PathBuf { settings.join("search-live-resume-pending.json") }

    pub(super) fn load(settings: &Path) -> Result<Self, String> {
        let Some(bytes) = startup::read_small_record(&Self::path(settings))? else { return Ok(Self::default()); };
        let state: Self = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
        if state.schema != 1 || state.edits.len() > 26 || state.edits.iter().enumerate().any(|(index, (letter, key, _))| {
            !letter.is_ascii_uppercase() || key.len() != 64
                || !key.bytes().all(|value| value.is_ascii_digit() || matches!(value, b'a'..=b'f'))
                || state.edits[..index].iter().any(|(previous, _, _)| previous == letter)
        }) { return Err("Pending index settings are invalid".into()); }
        Ok(state)
    }

    pub(super) fn save(&self, settings: &Path) -> Result<(), String> {
        let bytes = serde_json::to_vec(self).map_err(|error| error.to_string())?;
        startup::write_small(&Self::path(settings), &bytes)
    }

    pub(super) fn record(&mut self, letter: u8, key: String, remember: bool) {
        self.edits.retain(|(previous, _, _)| *previous != letter);
        self.edits.push((letter, key, remember));
        self.edits.sort_by_key(|(letter, _, _)| *letter);
    }

    pub(super) fn outstanding(&mut self, saved: &LiveResumeIntents) {
        self.edits.retain(|(letter, key, remember)| saved.contains(*letter, key) != *remember);
    }

    pub(super) fn apply(&self, mut saved: LiveResumeIntents) -> LiveResumeIntents {
        for (letter, key, remember) in &self.edits { saved.set(*letter, key, *remember); }
        saved
    }

    pub(super) fn edits(&self) -> &[ResumeEdit] { &self.edits }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct IndexView {
    pub drives: BTreeMap<PathBuf, Drive>,
    pub output_parent: Option<PathBuf>,
    pub approval_enabled: bool,
    pub approval_busy: bool,
    pub approval_feedback: Option<String>,
    pub hotkey: Option<fm_platform_windows::quick_hotkey::Snapshot>,
    #[cfg(feature = "native-search-default")]
    #[serde(default)]
    pub native: Option<crate::native_search_runtime::View>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Drive {
    pub live: live::Snapshot,
    pub installed: bool,
    pub retry_closed: bool,
    pub queued: bool,
    pub busy: bool,
    pub prepare_message: String,
    pub output: Option<PathBuf>,
    pub static_source: bool,
    pub summary: Option<startup::VerifiedSummary>,
}

static VIEW: Mutex<Option<IndexView>> = Mutex::new(None);
static CHANGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(super) fn adopt(view: Option<IndexView>) {
    if let Ok(mut current) = VIEW.lock() && *current != view {
        *current = view;
        CHANGED.store(true, std::sync::atomic::Ordering::Release);
    }
}

pub(super) fn changed() -> bool { CHANGED.swap(false, std::sync::atomic::Ordering::AcqRel) }

pub(super) fn observe<T>(read: impl FnOnce(&IndexView) -> T) -> T {
    let view = VIEW.lock().unwrap_or_else(|error| error.into_inner());
    match view.as_ref() { Some(view) => read(view), None => read(&IndexView::default()) }
}

pub(super) fn drive(path: &Path) -> Drive {
    observe(|view| view.drives.get(path).cloned()).unwrap_or_default()
}

pub(super) fn snapshot(sources: &fm_application::lertaro_query::EndpointSet) -> IndexView {
    #[cfg(feature = "native-search-default")]
    if crate::native_search_runtime::enabled() {
        return IndexView {
            hotkey: crate::quick_hotkey::snapshot(),
            native: Some(crate::native_search_runtime::status()),
            ..IndexView::default()
        };
    }
    if sources.endpoints.iter().any(|source| source.is_native()) {
        let drives = sources.endpoints.iter().filter(|source| source.is_native())
            .map(|source| (source.config.root.path.clone(), Drive {
                prepare_message: "Rust 文件名索引 · 快照已打开".into(),
                ..Drive::default()
            })).collect();
        return IndexView { drives, hotkey: crate::quick_hotkey::snapshot(), ..IndexView::default() };
    }
    let mut roots = live::roots();
    roots.extend(setup::roots());
    roots.extend(sources.endpoints.iter().map(|source| source.config.root.path.clone()));
    roots.sort();
    roots.dedup();
    let drives = roots.into_iter().map(|root| {
        let state = Drive {
            live: live::snapshot_for(&root), installed: live::installed_for(&root),
            retry_closed: live::retry_closed_for(&root), queued: setup::queued_for(&root),
            busy: setup::busy_for(&root), prepare_message: setup::message_for(&root),
            output: setup::output_path_for(&root),
            static_source: sources.endpoints.iter().any(|source| source.config.root.path == root && source.live.is_none()),
            summary: startup::verified_summary_for(&root),
        };
        (root, state)
    }).collect();
    let approval = index_access::status();
    IndexView { drives, output_parent: live::output_preference::saved(),
        approval_enabled: approval.enabled(), approval_busy: approval.busy(),
        approval_feedback: approval.feedback().map(str::to_owned), hotkey: crate::quick_hotkey::snapshot(),
        ..IndexView::default() }
}

#[derive(Serialize, Deserialize)]
pub(super) enum Control {
    #[cfg(feature = "native-search-default")]
    NativeRebuild(PathBuf),
    #[cfg(feature = "native-search-default")]
    NativeRetry(PathBuf),
    #[cfg(feature = "native-search-default")]
    NativeSetLocation(PathBuf),
    Start { entries: Vec<(PathBuf, bool, Option<String>)>, protection: setup::SnapshotProtection, output: PathBuf },
    Rebuild { roots: Vec<PathBuf>, protection: setup::SnapshotProtection, output: PathBuf },
    Action { root: PathBuf, action: live::Action },
    CancelQueued(Option<PathBuf>),
    SetOutput(PathBuf),
    SelectSource(PathBuf),
    AllowCounts { root: PathBuf, allow: bool },
    Approval(bool),
    Prepare { root: Option<PathBuf>, protection: setup::SnapshotProtection },
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Outcome {
    pub batch: Vec<(PathBuf, Result<(), String>)>,
    pub cancelled: Option<usize>,
    pub stopped: Option<(u8, String)>,
}

pub(super) fn apply(command: Control, intents: LiveResumeIntents) -> Result<Outcome, String> {
    let mut outcome = Outcome::default();
    match command {
        #[cfg(feature = "native-search-default")]
        Control::NativeRebuild(_) | Control::NativeRetry(_) | Control::NativeSetLocation(_) =>
            return Err("内建索引当前不可用".into()),
        Control::Start { entries, protection, output } => {
            if entries.len() > 26 { return Err("Too many drives".into()); }
            let automatic = index_access::status().enabled();
            let approval = ApprovalBatch::new(entries.iter().filter(|(_, resume, _)| !*resume || !automatic).map(|(root, _, _)| root.as_path()))?;
            let automatic_approval = ApprovalBatch::for_automatic(entries.iter().filter(|(_, resume, _)| *resume && automatic).map(|(root, _, _)| root.as_path()))?;
            for (root, resume, identity) in entries {
                let preferred = if live::installed_for(&root) && !live::retry_closed_for(&root) {
                    Ok(None)
                } else if resume {
                    startup::resume_output_parent(&root, Some(&output)).map(Some).ok_or("Saved index location is unavailable")
                } else { Ok(Some(output.clone())) };
                let grant = if resume && automatic { automatic_approval.clone() } else { approval.clone() };
                let result = preferred.map_err(str::to_owned).and_then(|path| setup::enqueue_batch_at(
                    root.clone(), protection, path, resume, identity, grant,
                ));
                outcome.batch.push((root, result));
            }
        }
        Control::Rebuild { roots, protection, output } => {
            if roots.len() > 26 { return Err("Too many drives".into()); }
            live::output_preference::check(&output)?;
            let approval = ApprovalBatch::new(roots.iter().map(PathBuf::as_path))?;
            for root in roots {
                let result = setup::enqueue_rebuild_at(root.clone(), protection, output.clone(), approval.clone());
                outcome.batch.push((root, result));
            }
        }
        Control::Action { root, action } => {
            if !matches!(action, live::Action::Cancel | live::Action::Stop) {
                return Err("Invalid index control action".into());
            }
            if action == live::Action::Cancel && setup::busy_for(&root) {
                setup::cancel_for(&root);
            } else {
                let key = live::owner_intent_key(&root);
                live::submit_for(&root, action)?;
                if action == live::Action::Stop {
                    if let Some(key) = &key { live::discard_established_intent(key); }
                    outcome.stopped = key;
                }
            }
        }
        Control::CancelQueued(root) => {
            outcome.cancelled = Some(match root {
                Some(root) => usize::from(setup::cancel_queued_for(&root)),
                None => setup::cancel_queued_all(),
            });
        }
        Control::SetOutput(path) => {
            if setup::busy() || live::installed() { return Err("An index operation is active".into()); }
            live::output_preference::set(&path)?;
        }
        Control::SelectSource(path) => startup::save_selection(path)?,
        Control::AllowCounts { root, allow } => {
            let seed = startup::active_verified_v1_seed_for(&root).ok_or("Current snapshot changed")?;
            if allow { startup::allow_snapshot_counts_for_verified_source(&seed)?; }
            else { startup::revoke_snapshot_counts_for_verified_source(&seed)?; }
        }
        Control::Approval(enable) => {
            if index_access::status().busy() { return Err("Index approval is already changing".into()); }
            if enable { index_access::grant(intents); } else { index_access::revoke(); }
        }
        Control::Prepare { root, protection } => {
            if setup::busy() || live::installed() { return Err("An index operation is active".into()); }
            if let Some(root) = root { setup::prepare_new(root, protection)?; }
            else {
                let seed = startup::active_verified_v1_seed().ok_or("Current snapshot changed")?;
                setup::prepare_compound(seed, protection)?;
            }
        }
    }
    Ok(outcome)
}
