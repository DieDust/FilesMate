//! Receipt-based Undo/Redo and conservative restart reconciliation.
//! Redo never replays a captured forward request.
use super::*;
use std::io::{Seek, SeekFrom};
use std::os::windows::fs::OpenOptionsExt;

#[cfg(test)]
#[path = "lifecycle_tests.rs"]
mod lifecycle_tests;
#[cfg(test)]
#[path = "successor_tests.rs"]
mod successor_tests;
#[path = "successor.rs"]
pub(super) mod successor;

const HISTORY_SCHEMA: u16 = 1;
const JOURNAL_LIMIT: u64 = 16 * 1024 * 1024;
const RECORD_LIMIT: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HistoryDirection {
    Undo,
    Redo,
}
impl HistoryDirection {
    pub(super) fn opposite(self) -> Self {
        match self {
            Self::Undo => Self::Redo,
            Self::Redo => Self::Undo,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HistoryRelocation {
    pub source: LocatedFile,
    pub destination: LocatedFile,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub direction: Option<HistoryDirection>,
    /// Confirmed logical relocations, independent of recycle-bin intermediate steps.
    /// The application owner merges these before per-step invalidations.
    pub relocations: Vec<HistoryRelocation>,
    pub report: FileReport,
    /// When the worker produced this receipt. Legacy checkpoints omit this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recorded_at_ms: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HistoryTransaction {
    pub operation: u64,
    pub command: FileCommand,
    pub remaining_actions: usize,
    pub completed_actions: usize,
    pub blocked: bool,
    pub locations: Vec<LocatedFile>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HistorySnapshot {
    /// Ephemeral display hints; restart/execution always revalidate.
    #[serde(skip)]
    pub checks: super::history_availability::HistoryChecks,
    /// Live worker proof, deliberately absent from serialized/reviewed history.
    #[serde(skip)]
    pub completed_move: Option<move_completion::MoveProof>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shell_recovery: Vec<recovery_state::ShellRecoveryObservation>,
    /// The shared command allocator must advance to at least this value on resume.
    pub next_operation_id: Option<u64>,
    pub undo: Vec<HistoryTransaction>,
    pub redo: Vec<HistoryTransaction>,
    /// Discarded Redo branches retain their receipt locations for manual inspection.
    pub preserved: Vec<HistoryTransaction>,
    pub recent: Vec<HistoryEntry>,
    pub retained_bytes: u64,
    pub can_undo: bool,
    pub can_redo: bool,
    pub outcome_unknown: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RecoveryStatus {
    Ready,
    OutcomeUnknown,
    Legacy,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecoveryReview {
    pub status: RecoveryStatus,
    pub notice: String,
    pub snapshot: Option<HistorySnapshot>,
}
/// Identifies one recycle service request admitted to the durable history.
pub struct RecycleReceipt {
    operation: u64,
    command: FileCommand,
}
impl RecycleReceipt {
    pub fn operation(&self) -> u64 {
        self.operation
    }
}

fn zero(value: &u64) -> bool { *value == 0 }
fn disabled(value: &bool) -> bool { !*value }
#[derive(Serialize, Deserialize)]
pub(super) struct DurableState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    successor: Option<successor::Binding>,
    #[serde(default, skip_serializing_if = "disabled")]
    user_captured: bool,
    #[serde(default, skip_serializing_if = "zero")]
    archived_transactions: u64,
    schema: u16,
    roots: Vec<LocatedFile>,
    undo: Vec<Transaction>,
    redo: Vec<Transaction>,
    preserved: Vec<Transaction>,
    recent: VecDeque<HistoryEntry>,
    seen: BTreeSet<u64>,
    retained: u64,
    uncertain: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    shell_recovery: Vec<recovery_state::Entry>,
}
pub(super) mod recycled_receipt {
    use super::*;
    #[derive(Serialize, Deserialize)]
    struct Receipt {
        parsing: String,
        file: LocatedFile,
    }
    pub fn serialize<S: serde::Serializer>(
        value: &mutations::Recycled,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        Receipt {
            parsing: value.parsing.clone(),
            file: value.file.clone(),
        }
        .serialize(serializer)
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<mutations::Recycled, D::Error> {
        let value = Receipt::deserialize(deserializer)?;
        Ok(mutations::Recycled {
            parsing: value.parsing,
            file: value.file,
        })
    }
}
fn valid_direct_recycle_receipt(user_captured: bool, tx: &Transaction, original: &LocatedFile, parent: &LocatedFile) -> bool {
    user_captured && !tx.batch && matches!(tx.command, FileCommand::Recycle | FileCommand::DeleteNetwork { .. })
        && original.path.is_absolute() && original.id.volume == parent.id.volume
        && original.path.parent() == Some(parent.path.as_path())
        && tx.authority.iter().any(|captured| captured == parent)
}

fn current(inverse: &Inverse) -> (&LocatedFile, &[Stamp]) {
    match inverse {
        Inverse::Remove { file, stamp } | Inverse::MoveBack { file, stamp, .. } => (file, stamp),
        Inverse::MoveBackIdentity { file, .. } | Inverse::RecycleIdentity { file, .. } => (file, &[]),
        Inverse::RestoreDirect { record, .. } => (&record.item, &[]),
        Inverse::Restore(saved) => (&saved.shell.file, &saved.stamp),
    }
}
fn describe(tx: &Transaction) -> HistoryTransaction {
    HistoryTransaction {
        operation: tx.id,
        command: tx.command.clone(),
        remaining_actions: tx.inverse.len(),
        completed_actions: tx.completed.len(),
        blocked: tx.blocked,
        locations: tx
            .inverse
            .iter()
            .chain(&tx.completed)
            .map(|a| current(a).0.clone())
            .collect(),
    }
}
fn snapshot(state: &DurableState) -> HistorySnapshot {
    HistorySnapshot {
        checks: Default::default(),
        next_operation_id: state.seen.last().copied().unwrap_or(0).checked_add(1),
        undo: state.undo.iter().map(describe).collect(),
        redo: state.redo.iter().map(describe).collect(),
        preserved: state.preserved.iter().map(describe).collect(),
        recent: state.recent.iter().cloned().collect(),
        retained_bytes: state.retained,
        can_undo: !state.uncertain
            && state.undo.last().is_some_and(|tx| !tx.blocked)
            && !state.redo.iter().any(|tx| !tx.completed.is_empty()),
        can_redo: !state.uncertain
            && state.redo.last().is_some_and(|tx| !tx.blocked && cross_admission::redo(Some(tx)).is_ok())
            && !state.undo.iter().any(|tx| !tx.completed.is_empty()),
        outcome_unknown: state.uncertain,
        completed_move: None,
        shell_recovery: state.shell_recovery.iter().map(|e| e.view.clone()).collect(),
    }
}
fn read_state(file: &mut File) -> io::Result<(RecoveryReview, Option<DurableState>)> {
    read_state_mode(file,false)
}
fn read_state_mode(file: &mut File, prepared: bool) -> io::Result<(RecoveryReview, Option<DurableState>)> {
    file.seek(SeekFrom::Start(0))?;
    let mut bytes = Vec::new();
    std::io::Read::by_ref(file).take(JOURNAL_LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > JOURNAL_LIMIT {
        return Err(error("journal exceeds 16 MiB; no truncation"));
    }
    let mut state = None;
    let mut checkpoint_last = false;
    let mut archived = false;
    let mut invalid = !bytes.ends_with(b"\n");
    for line in bytes.split(|b| *b == b'\n').filter(|line| !line.is_empty()) {
        if line.len() > RECORD_LIMIT {
            invalid = true;
            break;
        }
        let record: serde_json::Value = match serde_json::from_slice(line) {
            Ok(record) => record,
            Err(_) => {
                invalid = true;
                break;
            }
        };
        checkpoint_last = false;
        archived = record["event"] == "history_archive";
        if record["event"] == "history_commit" {
            let candidate: DurableState = match serde_json::from_value(record["state"].clone()) {
                Ok(state) => state,
                Err(_) => {
                    invalid = true;
                    break;
                }
            };
            let digest = format!(
                "{:x}",
                Sha256::digest(serde_json::to_vec(&candidate).map_err(io::Error::other)?)
            );
            // Older checkpoints hashed the full array representation. Verify that
            // exact typed encoding as well; never waive the checksum on migration.
            let matches = record["sha256"].as_str() == Some(&digest)
                || record["sha256"].as_str() == Some(&format!("{:x}", Sha256::digest(
                    stamp_receipt::compact_v1_bytes(&candidate).map_err(io::Error::other)?)))
                || record["sha256"].as_str() == Some(&format!("{:x}", Sha256::digest(
                    stamp_receipt::legacy_recovery_bytes(&candidate).map_err(io::Error::other)?)))
                || record["sha256"].as_str() == Some(&format!("{:x}", Sha256::digest(
                    stamp_receipt::legacy_bytes(&candidate).map_err(io::Error::other)?)));
            if candidate.schema != if candidate.successor.is_some() {2}else{HISTORY_SCHEMA} || !matches {
                invalid = true;
                break;
            }
            state = Some(candidate);
            checkpoint_last = true;
        }
    }
    let status = if archived && !invalid { RecoveryStatus::Legacy } else if invalid
        || !checkpoint_last && state.is_some()
        || state.as_ref().is_some_and(|s| s.uncertain)
    {
        RecoveryStatus::OutcomeUnknown
    } else if state.is_none() {
        RecoveryStatus::Legacy
    } else {
        RecoveryStatus::Ready
    };
    if status == RecoveryStatus::Ready {
        if let Some(state) = &state { successor::validate(file,state,prepared)?; }
    }
    let mut view = state.as_ref().map(snapshot);
    if status != RecoveryStatus::Ready {
        if let Some(view) = &mut view {
            view.outcome_unknown = true;
            view.can_undo = false;
            view.can_redo = false;
        }
    }
    let notice = match status {
        RecoveryStatus::Ready => "Confirmed checkpoint found; identities and content still require preflight before any explicit action.",
        RecoveryStatus::OutcomeUnknown => "Interrupted, damaged or unconfirmed journal: inspect locations; automatic replay and resume are prohibited.",
        RecoveryStatus::Legacy if archived => "Archived/superseded receipts are read-only. Retained objects were not deleted; this segment cannot be resumed.",
        RecoveryStatus::Legacy => "No complete history checkpoint: legacy receipts may be inspected but cannot reconstruct safe Undo/Redo.",
    }.into();
    Ok((
        RecoveryReview {
            status,
            notice,
            snapshot: view,
        },
        state,
    ))
}
impl Coordinator {
    pub(super) fn external_checkpoint(&mut self) -> io::Result<()> {
        let state = self.durable_state()?;
        let digest = format!("{:x}", Sha256::digest(serde_json::to_vec(&state).map_err(io::Error::other)?));
        self.log(serde_json::json!({"event":"history_commit","sha256":digest,"state":state}))
    }
    pub(super) fn checkpoint_size(&self) -> io::Result<usize> {
        serde_json::to_vec(&self.durable_state()?)
            .map(|bytes| bytes.len())
            .map_err(io::Error::other)
    }
    pub(super) fn durable_state(&self) -> io::Result<DurableState> {
        Ok(DurableState {
            successor: self.provenance.as_ref().map(|g|g.binding.clone()),
            user_captured: self.user_captured, archived_transactions: self.archived_transactions,
            schema: if self.provenance.is_some() {2}else{HISTORY_SCHEMA},
            roots: self
                .roots
                .iter()
                .map(|p| platform::locate(p))
                .collect::<io::Result<_>>()?,
            undo: self.undo.clone(),
            redo: self.redo.clone(),
            preserved: self.preserved.clone(),
            recent: self.recent.clone(),
            seen: self.seen.clone(),
            retained: self.retained,
            uncertain: self.uncertain,
            shell_recovery: self.recovery.clone(),
        })
    }
    pub fn history_snapshot(&self) -> HistorySnapshot {
        // Root identity I/O belongs only to checkpoint/resume, never the UI thread.
        HistorySnapshot {
            checks: Default::default(),
            next_operation_id: self.seen.last().copied().unwrap_or(0).checked_add(1),
            undo: self.undo.iter().map(describe).collect(),
            redo: self.redo.iter().map(describe).collect(),
            preserved: self.preserved.iter().map(describe).collect(),
            recent: self.recent.iter().cloned().collect(),
            retained_bytes: self.retained,
            can_undo: !self.uncertain
                && self.undo.last().is_some_and(|tx| !tx.blocked)
                && !self.redo.iter().any(|tx| !tx.completed.is_empty()),
            can_redo: !self.uncertain
                && self.redo.last().is_some_and(|tx| !tx.blocked && cross_admission::redo(Some(tx)).is_ok())
                && !self.undo.iter().any(|tx| !tx.completed.is_empty()),
            outcome_unknown: self.uncertain,
            completed_move: self.completed_move.clone(),
            shell_recovery: self.recovery.iter().map(|e| e.view.clone()).collect(),
        }
    }
    pub fn redo_depth(&self) -> usize {
        self.redo.len()
    }

    /// Read-only review. No filesystem actions, cleanup, or automatic replay.
    pub fn review_journal(path: &Path) -> io::Result<RecoveryReview> {
        let main=(|| {let mut file=fs::OpenOptions::new().read(true).share_mode(1).open(path)?;
            read_state(&mut file).map(|(review,_)|review)})();
        let mut review=match main {
            Ok(review)=>review,
            Err(e) if recovery_store::directory(path).try_exists().unwrap_or(false)=>recovery_store::unavailable(e),
            Err(e)=>return Err(e),
        };
        recovery_store::reconcile(path,&mut review);
        Ok(review)
    }
    /// Explicitly reopen a confirmed checkpoint. Does not perform an Undo or Redo.
    /// The existing journal must be unlocked and roots must retain their identities.
    pub fn resume(roots: Vec<PathBuf>, path: &Path) -> io::Result<Self> {
        Self::resume_for_scope(ExecutionScope::Isolated(roots), path)
    }
    pub fn resume_for_scope(scope: ExecutionScope, path: &Path) -> io::Result<Self> {
        if successor::retired(path)? {
            return Err(error("source identity retired by successor domain/publication/residue; no original writer"));
        }
        let file=fs::OpenOptions::new().read(true).write(true).share_mode(1).open(path)?;
        Self::resume_file(scope,path,file,false)
    }
    fn resume_file(scope: ExecutionScope, path: &Path, mut file: File, prepared: bool) -> io::Result<Self> {
        let (roots, user_captured) = match scope {
            ExecutionScope::Isolated(roots) => (roots, false),
            ExecutionScope::UserCaptured => (Vec::new(), true),
        };
        if !user_captured && (roots.is_empty() || roots.len() > 2) {
            return Err(error("one or two explicit sample roots required"));
        }
        let roots = roots
            .iter()
            .map(fs::canonicalize)
            .collect::<io::Result<Vec<_>>>()?;
        let (mut review, state) = read_state_mode(&mut file,prepared)?;
        recovery_store::reconcile(path,&mut review);
        if review.status != RecoveryStatus::Ready {
            return Err(error(review.notice));
        }
        let state = state.ok_or_else(|| error("checkpoint missing"))?;
        let provenance=successor::validate(&file,&state,prepared)?;
        let actual = roots
            .iter()
            .map(|p| platform::locate(p))
            .collect::<io::Result<Vec<_>>>()?;
        if user_captured != state.user_captured || actual != state.roots {
            return Err(error("sample root path/identity changed; no resume"));
        }
        if state.undo.len() + state.redo.len() + state.preserved.len() > UNDO_LIMIT
            || !user_captured && state.retained > RETAIN_LIMIT
            || state.recent.len() > UNDO_LIMIT
            || state.seen.len() > ENTRY_LIMIT
        {
            return Err(error("checkpoint exceeds history budgets"));
        }
        let mut metadata = 0usize;
        let mut retained = 0u64;
        for tx in state.undo.iter().chain(&state.redo).chain(&state.preserved) {
            if user_captured { authorization::Capture::history(tx)?; }
            if !state.seen.contains(&tx.id) {
                return Err(error("transaction id missing from durable admission set"));
            }
            if tx.relocations.len() > DIRECTORY_OPERATION_LIMIT {
                return Err(error("relocation receipt budget exceeded"));
            }
            for relocation in &tx.relocations {
                for file in [&relocation.source, &relocation.destination] {
                    let parent = fs::canonicalize(
                        file.path
                            .parent()
                            .ok_or_else(|| error("relocation parent missing"))?,
                    )?;
                    let authorized = if user_captured { tx.authority.iter().any(|a| fs::canonicalize(&a.path).is_ok_and(|a| a == parent)) }
                        else { roots.iter().any(|r| parent.starts_with(r)) };
                    if !authorized
                        || !tx
                            .inverse
                            .iter()
                            .chain(&tx.completed)
                            .any(|a| current(a).0.id == file.id)
                    {
                        return Err(error(
                            "relocation provenance escaped transaction/sample boundary",
                        ));
                    }
                }
            }
            retained = retained
                .checked_add(tx.retained)
                .ok_or_else(|| error("retention overflow"))?;
            if tx.inverse.is_empty() {
                return Err(error("empty transaction receipt"));
            }
            for action in tx.inverse.iter().chain(&tx.completed) {
                let (object, stamp) = current(action);
                let identity_only = matches!(action, Inverse::MoveBackIdentity { .. } | Inverse::RecycleIdentity { .. } | Inverse::RestoreDirect { .. });
                if (!identity_only && stamp.is_empty()) || stamp.len() > ENTRY_LIMIT {
                    return Err(error("invalid tree receipt"));
                }
                if !identity_only && (!stamp
                    .iter()
                    .any(|s| s.relative.path.as_os_str().is_empty() && s.file.id == object.id)
                    || stamp.iter().any(|s| {
                        s.file.path != tree_path(&object.path, &s.relative.path)
                            || s.file.id != s.relative.id
                    }))
                {
                    return Err(error("manifest location/identity mismatch"));
                }
                metadata = metadata.saturating_add(action.metadata_len()?);
                let original = match action {
                    Inverse::Remove { file, .. } => &file.path,
                    Inverse::MoveBack {
                        original, parent, ..
                    } => {
                        if original.parent() != Some(parent.path.as_path()) {
                            return Err(error("receipt parent mismatch"));
                        }
                        original
                    }
                    Inverse::MoveBackIdentity { file, original, parent } => {
                        if !user_captured || tx.batch || !matches!(tx.command, FileCommand::Transfer(OperationKind::Move))
                            || !file.path.is_absolute() || !original.is_absolute()
                            || path_key(&file.path) == path_key(original)
                            || file.path.file_name() != original.file_name()
                            || file.id.volume != parent.id.volume
                            || original.parent() != Some(parent.path.as_path())
                            || !tx.authority.iter().any(|a| a == parent)
                            || !file.path.parent().is_some_and(|p| tx.authority.iter().any(|a| path_key(p) == path_key(&a.path)))
                        {
                            return Err(error("rename identity receipt escaped its captured parents"));
                        }
                        original
                    }
                    Inverse::Restore(saved) => {
                        if saved.original.parent() != Some(saved.parent.path.as_path())
                            || !saved.shell.file.path.components().any(|c| {
                                c.as_os_str()
                                    .to_string_lossy()
                                    .eq_ignore_ascii_case("$RECYCLE.BIN")
                            })
                            || platform::locate(Path::new(&saved.shell.parsing))?.id != object.id
                        {
                            return Err(error("recycle receipt parsing identity mismatch"));
                        }
                        &saved.original
                    }
                    Inverse::RestoreDirect { record, parent } => {
                        if !valid_direct_recycle_receipt(user_captured, tx, &record.source, parent) || !record.valid() {
                            return Err(error("direct recycle receipt escaped its captured parent"));
                        }
                        &record.source.path
                    }
                    Inverse::RecycleIdentity { file, parent } => {
                        if !valid_direct_recycle_receipt(user_captured, tx, file, parent) {
                            return Err(error("direct recycle redo escaped its captured parent"));
                        }
                        &file.path
                    }
                };
                let original_parent = fs::canonicalize(
                    original
                        .parent()
                        .ok_or_else(|| error("receipt parent missing"))?,
                )?;
                let authorized = if user_captured { tx.authority.iter().any(|a| fs::canonicalize(&a.path).is_ok_and(|a| a == original_parent)) }
                    else { roots.iter().any(|r| original_parent.starts_with(r)) };
                if !authorized
                    || original.file_name().is_none()
                {
                    return Err(error("receipt escaped explicit samples"));
                }
                // Never accept absolute/parent-relative manifest entries from disk.
                if stamp.iter().any(|s| {
                    s.relative
                        .path
                        .components()
                        .any(|c| !matches!(c, std::path::Component::Normal(_)))
                }) {
                    return Err(error("invalid relative receipt path"));
                }
            }
        }
        if metadata > UNDO_METADATA_LIMIT || retained != state.retained {
            return Err(error("receipt budget/accounting mismatch"));
        }
        file.seek(SeekFrom::End(0))?;
        Ok(Self {
            provenance,
            #[cfg(test)]
            available_space: None,
            #[cfg(test)]
            shell_failure_after_receipt: false,
            #[cfg(test)]
            direct_recycle_test_enabled: false,
            #[cfg(test)]
            exercise_cross_move: None,
            #[cfg(test)]
            terminal_probe: None,
            user_captured, capture: None, journal_path: path.to_owned(),
            archived_transactions: state.archived_transactions, history_notice: None, active_history_limit: UNDO_LIMIT,
            #[cfg(test)]
            observation_probe: None,
            #[cfg(test)]
            restore_publish_probe: None,
            #[cfg(test)]
            recovery_store_probe: None,
            #[cfg(test)]
            restore_stage_probe: None,
            recovery: state.shell_recovery, active_operation: None,
            backup_run: None,
            backup_ledger: path.parent().ok_or_else(||error("Journal parent missing"))?.join(backup::LEDGER_DIRECTORY),
            roots,
            journal: file,
            undo: state.undo,
            redo: state.redo,
            preserved: state.preserved,
            recent: state.recent,
            seen: state.seen,
            history_relocations: Vec::new(),
            completed_move: None,
            retained: state.retained,
            uncertain: false,
        })
    }
    fn history_failure(&self, request: &FileRequest, failure: io::Error) -> FileReport {
        FileReport {
            operation: request.captured.id,
            command: request.command.clone(),
            items: vec![ItemReceipt {
                item: 0,
                source: None,
                destination: None,
                state: if self.uncertain {
                    ItemState::OutcomeUnknown(failure.to_string())
                } else if failure.kind() == io::ErrorKind::Interrupted {
                    ItemState::Cancelled
                } else {
                    ItemState::Failed(failure.to_string())
                },
                source_removed: false,
                undoable: false,
            }],
            undo_depth: self.undo.len(),
            changed: vec![],
        }
    }
    /// A session pause does not make an unadmitted, fresh request's outcome unknown.
    /// Reusing the unresolved operation's id still reports its original uncertainty.
    pub(super) fn admission_failure(&self, request: &FileRequest, failure: io::Error) -> FileReport {
        let unresolved_id = self.recent.iter().any(|entry| {
            entry.report.operation == request.captured.id
                && entry
                    .report
                    .items
                    .iter()
                    .any(|item| matches!(item.state, ItemState::OutcomeUnknown(_)))
        });
        let mut report = self.history_failure(request, failure);
        if !unresolved_id {
            for item in &mut report.items {
                if let ItemState::OutcomeUnknown(message) = &item.state {
                    item.state = ItemState::Failed(format!(
                        "request rejected before admission; no file mutation: {message}"
                    ));
                }
            }
        }
        report
    }
    fn reserve_history_space(&mut self) -> io::Result<()> {
        if self.seen.len() >= ENTRY_LIMIT {
            return Err(error("durable admission id budget reached; no eviction"));
        }
        let checkpoint = self.checkpoint_size()?;
        if self.user_captured && self.journal.metadata()?.len().saturating_add((checkpoint * 3 + MAX_FRAME_BYTES * 2 + 8192) as u64) > JOURNAL_LIMIT { self.rotate_journal()?; }
        if checkpoint > RECORD_LIMIT
            || self
                .journal
                .metadata()?
                .len()
                .saturating_add((checkpoint.saturating_mul(3) + MAX_FRAME_BYTES * 2 + 4096) as u64)
                > JOURNAL_LIMIT
        {
            return Err(error(
                "insufficient durable history reservation; no mutation",
            ));
        }
        Ok(())
    }

    pub fn begin_recycle_receipt(
        &mut self,
        operation: u64,
        command: FileCommand,
    ) -> io::Result<RecycleReceipt> {
        if !command.is_recycle_receipt()
            || operation == 0
            || self.active_operation.is_some()
            || self.uncertain
            || self.provenance.is_some()
            || self.seen.contains(&operation)
            || self.user_captured && self.seen.last().is_some_and(|id| operation <= *id)
        {
            return Err(error("Recycle operation is not admissible"));
        }
        self.reserve_history_space()?;
        self.history_relocations.clear();
        self.completed_move = None;
        self.log(serde_json::json!({"event":"recycle_pending","operation":operation,"command":command}))?;
        self.seen.insert(operation);
        self.uncertain = true;
        self.external_checkpoint()?;
        self.active_operation = Some(operation);
        Ok(RecycleReceipt { operation, command })
    }

    pub fn finish_recycle_receipt(
        &mut self,
        receipt: RecycleReceipt,
        items: Vec<ItemReceipt>,
    ) -> io::Result<FileReport> {
        if self.active_operation != Some(receipt.operation) || !self.uncertain
            || items.is_empty() || items.iter().any(|item| item.undoable)
        {
            return Err(error("Recycle result has no active history reservation"));
        }
        self.uncertain = items.iter().any(|item| matches!(item.state, ItemState::OutcomeUnknown(_)));
        let report = FileReport {
            operation: receipt.operation,
            command: receipt.command,
            items,
            undo_depth: self.undo.len(),
            changed: Vec::new(),
        };
        Ok(self.finish_history(None, report))
    }

    fn begin_history(
        &mut self,
        request: &FileRequest,
        direction: Option<HistoryDirection>,
    ) -> io::Result<()> {
        self.begin_with_moves(request, direction, &Cancel::default()).map(|_| ())
    }

    fn begin_with_moves(
        &mut self, request: &FileRequest, direction: Option<HistoryDirection>, cancel: &Cancel,
    ) -> io::Result<cross_move::Plan> {
        self.history_relocations.clear();
        self.completed_move=None;
        if let Some(guard)=&self.provenance {
            guard.revalidate()?;
            if direction!=Some(HistoryDirection::Undo) || !matches!(request.command,FileCommand::Undo) || request.captured.id<=self.seen.last().copied().unwrap_or(0) {
                return Err(error("restricted successor requires a fresh high-water explicit Undo"));
            }
        }
        if self.uncertain {
            self.history_relocations.clear();
            return Err(error(
                "coordinator paused after unknown outcome; no automatic replay",
            ));
        }
        if request.schema != OPERATION_SCHEMA
            || serde_json::to_vec(request).map_err(io::Error::other)?.len() > MAX_FRAME_BYTES
        {
            return Err(error("unsupported or oversized history capture"));
        }
        self.authorize(request, direction)?;
        if direction.is_some() {
            if !request.captured.sources.is_empty() {
                return Err(error("history capture must not contain forward sources"));
            }
            if !self.user_captured { let _target = self.target(&request.captured.target)?; }
        }
        if self.seen.contains(&request.captured.id) || self.user_captured && self.seen.last().is_some_and(|id| request.captured.id <= *id) {
            return Err(error(
                "duplicate operation id rejected; never replay a request",
            ));
        }
        // Authorize all endpoints before traversing any selected tree. No history,
        // backup or conflict action may precede the whole-batch safety check.
        let moves = self.plan_moves(request, cancel)?;
        if direction.is_none() { self.prepare_active_history(self.active_history_limit)?; }
        self.reserve_history_space()?;
        if direction.is_none() {
            self.prepare_recycle_journal(request)?;
        }
        self.log(serde_json::json!({"event":"history_begin","schema":HISTORY_SCHEMA,"request":request,"direction":direction}))?;
        self.seen.insert(request.captured.id);
        self.active_operation = Some(request.captured.id);
        Ok(moves)
    }
    fn finish_history(
        &mut self,
        direction: Option<HistoryDirection>,
        mut report: FileReport,
    ) -> FileReport {
        if self.uncertain {
            self.freeze_active_recovery("operation frozen after an uncertain outcome");
            self.history_relocations.clear();
            for tx in self.undo.iter_mut().chain(&mut self.redo) {
                tx.blocked = true;
            }
            if !report
                .items
                .iter()
                .any(|r| matches!(r.state, ItemState::OutcomeUnknown(_)))
            {
                report.items.push(ItemReceipt {
                    item: report.items.len(),
                    source: None,
                    destination: None,
                    state: ItemState::OutcomeUnknown(
                        "durable receipt unavailable; no automatic retry".into(),
                    ),
                    source_removed: false,
                    undoable: false,
                });
            }
        }
        self.recent.push_back(HistoryEntry {
            direction,
            relocations: std::mem::take(&mut self.history_relocations),
            report: report.clone(),
            recorded_at_ms: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .ok()
                .and_then(|elapsed| u64::try_from(elapsed.as_millis()).ok()),
        });
        while self.recent.len() > UNDO_LIMIT {
            self.recent.pop_front();
        }
        let commit = self.durable_state().and_then(|state| {
            let digest = format!(
                "{:x}",
                Sha256::digest(serde_json::to_vec(&state).map_err(io::Error::other)?)
            );
            self.log(serde_json::json!({"event":"history_commit","sha256":digest,"state":state}))
        });
        if let Err(e) = commit {
            self.uncertain = true;
            self.freeze_active_recovery(&format!("history checkpoint failed: {e}"));
            report.items.push(ItemReceipt {
                item: report.items.len(),
                source: None,
                destination: None,
                state: ItemState::OutcomeUnknown(format!("checkpoint failed: {e}; no retry")),
                source_removed: false,
                undoable: false,
            });
            if let Some(entry) = self.recent.back_mut() {
                entry.relocations.clear();
                entry.report = report.clone();
            }
        }
        self.active_operation = None;
        report
    }
    pub fn run(
        &mut self,
        request: &FileRequest,
        cancel: &Cancel,
        progress: impl FnMut(OperationProgress),
        conflict: impl FnMut(FileConflict) -> ConflictChoice,
    ) -> FileReport {
        self.run_with_content(request, None, cancel, progress, conflict)
    }

    pub(super) fn run_with_content(
        &mut self,
        request: &FileRequest,
        content: Option<&[u8]>,
        cancel: &Cancel,
        progress: impl FnMut(OperationProgress),
        conflict: impl FnMut(FileConflict) -> ConflictChoice,
    ) -> FileReport {
        if matches!(request.command, FileCommand::DeleteNetwork { .. } | FileCommand::DeletePermanent) {
            return self.admission_failure(request, error("Permanent deletion requires explicit confirmation"));
        }
        self.run_admitted(request, content, cancel, progress, conflict)
    }

    pub(super) fn run_admitted(
        &mut self,
        request: &FileRequest,
        content: Option<&[u8]>,
        cancel: &Cancel,
        progress: impl FnMut(OperationProgress),
        conflict: impl FnMut(FileConflict) -> ConflictChoice,
    ) -> FileReport {
        self.completed_move = None;
        if request.command.is_recycle_receipt() {
            return self.admission_failure(request, error("Recycle receipts cannot be executed"));
        }
        if let Some(bytes) = content
            && (!matches!(request.command, FileCommand::Create { directory: false, .. })
                || !request.captured.sources.is_empty() || bytes.is_empty()
                || bytes.len() > platform::file_clipboard::MAX_CONTENT_BYTES)
        {
            return self.admission_failure(request, error("Invalid clipboard file payload"));
        }
        if matches!(request.command, FileCommand::Redo) {
            return self.redo(request, cancel, progress);
        }
        let direction =
            matches!(request.command, FileCommand::Undo).then_some(HistoryDirection::Undo);
        let moves = match self.begin_with_moves(request, direction, cancel) {
            Ok(plan) => plan,
            Err(e) => {
                self.capture = None;
                return self.admission_failure(request, e);
            }
        };
        let mut report = self.run_inner(request, content, cancel, progress, conflict, moves);
        #[cfg(test)]
        if let Some(probe)=self.terminal_probe.as_mut(){probe(&report);}
        let proof=match self.checked_move_proof(request,&report,cancel) {
            Ok(proof)=>proof,
            Err(error)=>{
                report.items.push(ItemReceipt {item:report.items.len(),source:None,destination:None,
                    state:if error.kind()==io::ErrorKind::Interrupted {ItemState::Cancelled}else{ItemState::Failed(format!("Move terminal verification failed: {error}; recovery receipts retained"))},
                    source_removed:false,undoable:false});
                None
            }
        };
        // The terminal record includes worker integrity verification, never
        // the earlier execution-only success before that verification.
        if !matches!(request.command,FileCommand::Undo|FileCommand::BatchRename{..}) {
            if let Err(e) = self.log(serde_json::json!({"event":"terminal","report":report})) {
                self.uncertain = true;
                report.items.push(ItemReceipt {
                    item: report.items.len(),
                    source: None,
                    destination: None,
                    state: ItemState::OutcomeUnknown(format!("durable receipt failed: {e}")),
                    source_removed: false,
                    undoable: false,
                });
            }
        }
        let report = self.finish_history(direction, report);
        self.completed_move=if self.uncertain {None}else{proof};
        self.capture = None;
        report
    }
    /// Baseline bridge: pass an Undo-shaped FileRequest. The shared Redo variant and
    /// report label are added by the integrator patch; receipts already use common
    /// reversible location-change semantics.
    pub fn redo(
        &mut self,
        request: &FileRequest,
        cancel: &Cancel,
        mut progress: impl FnMut(OperationProgress),
    ) -> FileReport {
        if !matches!(request.command, FileCommand::Undo | FileCommand::Redo) {
            return self
                .admission_failure(request, error("Redo requires a dedicated history capture"));
        }
        self.completed_move=None;
        if let Err(e)=cross_admission::redo(self.redo.last()) {
            return self.admission_failure(request,e);
        }
        if let Err(e) = self.begin_history(request, Some(HistoryDirection::Redo)) {
            self.capture = None;
            return self.admission_failure(request, e);
        }
        let report = match file_reads().pause(&self.history_read_scope(), cancel) {
            Ok(_pause) => {
                self.apply_history(HistoryDirection::Redo, request, cancel, &mut progress)
            }
            Err(e) => self.history_failure(request, error(e)),
        };
        let report = self.finish_history(Some(HistoryDirection::Redo), report);
        self.capture = None;
        report
    }
    pub(super) fn history_stack(&mut self, direction: HistoryDirection) -> &mut Vec<Transaction> {
        match direction {
            HistoryDirection::Undo => &mut self.undo,
            HistoryDirection::Redo => &mut self.redo,
        }
    }
    pub(super) fn preflight_history(&self, tx: &Transaction, cancel: &Cancel) -> io::Result<()> {
        check(cancel)?;
        if self.uncertain || tx.blocked {
            return Err(error(
                "transaction requires manual recovery; no blind history action",
            ));
        }
        for action in tx.inverse.iter().chain(&tx.completed) {
            let (file, stamp) = current(action);
            if let Some(proof) = cross_move::Receipt::find(tx, file.id) {
                proof.check_metadata(file.id, stamp, matches!(action, Inverse::Restore(_)), cancel)?;
            }
            if !matches!(action, Inverse::MoveBackIdentity { .. } | Inverse::RecycleIdentity { .. } | Inverse::RestoreDirect { .. })
                && !verify_receipt(file, stamp, cancel, None)? {
                return Err(error(
                    "history object changed/replaced; no mutation performed",
                ));
            }
            match action {
                Inverse::MoveBack { file, parent, .. } | Inverse::MoveBackIdentity { file, parent, .. } => {
                    self.sample(file)?;
                    let _ = self.target(parent)?;
                }
                Inverse::Restore(s) => {
                    if platform::locate(Path::new(&s.shell.parsing))?.id != s.shell.file.id {
                        return Err(error("recycle parsing identity changed; no mutation"));
                    }
                    if let Some(pair) = &s.pair {
                        let proof = cross_move::Receipt::find(tx, file.id)
                            .ok_or_else(|| error(cross_move::HISTORY))?;
                        if pair.item != s.shell.file || pair.source.path != s.original {
                            return Err(error(cross_move::HISTORY));
                        }
                        proof.verify(file.id, stamp, cancel)?;
                        pair.verify()?;
                    }
                    let _ = self.target(&s.parent)?;
                }
                Inverse::RestoreDirect { record, parent } => {
                    let _ = self.target(parent)?;
                    record.verify()?;
                }
                Inverse::RecycleIdentity { file, parent } => {
                    self.recycle_sample(file)?;
                    let _ = self.target(parent)?;
                }
                Inverse::Remove { file, .. } => self.sample(file)?,
            }
        }
        for action in &tx.inverse {
            let original = match action {
                Inverse::MoveBack { original, .. } | Inverse::MoveBackIdentity { original, .. } => Some(original),
                Inverse::Restore(s) => Some(&s.original),
                Inverse::RestoreDirect { record, .. } => Some(&record.source.path),
                _ => None,
            };
            if let Some(original) = original {
                if path_occupied(original)? && !matches!(action, Inverse::MoveBack {file,..} if case_alias(file,original))
                    && !tx.inverse.iter().any(|a| matches!(a, Inverse::Remove{file,..} | Inverse::MoveBack{file,..}
                        | Inverse::MoveBackIdentity{file,..} | Inverse::RecycleIdentity { file, .. } if file.path == *original)) {
                    return Err(error("history original path occupied; no overwrite"));
                }
            }
        }
        Ok(())
    }
    fn inverse(&mut self, request: &FileRequest, tx: &Transaction, action: &Inverse, cancel: &Cancel) -> io::Result<(LocatedFile, Inverse, Option<String>)> {
        match action {
            Inverse::Remove { file, stamp } => {
                self.sample(file)?;
                // Preserves a verified reciprocal receipt rather than losing Undo's result.
                let retired = if let Some(proof) = cross_move::Receipt::find(tx, file.id) {
                    self.saved_guarded(file, stamp.clone(), cancel, |tree| {
                        proof.guard_retirement(tx, file.id, tree, cancel)
                    })?
                } else {
                    self.saved(file, stamp.clone(), cancel)?
                };
                Ok((retired.saved.shell.file.clone(), Inverse::Restore(retired.saved), retired.failure))
            }
            Inverse::MoveBack {
                file,
                stamp,
                original,
                parent,
            } => {
                self.sample(file)?;
                if original.try_exists()? && !case_alias(file, original) {
                    return Err(error("history path became occupied"));
                }
                let _target = self.target(parent)?;
                let old_parent =
                    platform::locate(file.path.parent().ok_or_else(|| error("parent missing"))?)?;
                let lease = mutations::batch_lease(&file.path)?;
                if platform::identity(&lease)? != file.id
                    || !same_tree(stamp, &manifest_owned(file, cancel, Some(&lease))?, true)
                {
                    return Err(error("history source changed before owned rename"));
                }
                self.log(serde_json::json!({"event":"before_history_rename","source":file,"destination":original}))?;
                if let Err(e) = mutations::rename_leased(&lease, original) {
                    let known_unchanged = platform::path_of_handle(&lease).is_ok_and(|actual| {
                        actual.file_name() == file.path.file_name()
                            && actual
                                .parent()
                                .zip(file.path.parent())
                                .is_some_and(|(a, b)| path_key(a) == path_key(b))
                    });
                    if !known_unchanged {
                        self.uncertain = true;
                    }
                    return Err(e);
                }
                let restored = self.renamed_file(&lease, file, original.clone())?;
                let stamp = rename_manifest(stamp, &restored);
                if !manifest_owned(&restored, &Cancel::default(), Some(&lease))
                    .is_ok_and(|current| same_tree(&stamp, &current, true))
                {
                    self.uncertain = true;
                    return Err(error("history renamed content changed; no retry"));
                }
                Ok((
                    restored.clone(),
                    Inverse::MoveBack {
                        file: restored.clone(),
                        stamp,
                        original: file.path.clone(),
                        parent: old_parent,
                    },
                    None,
                ))
            }
            Inverse::MoveBackIdentity { file, original, parent } => {
                self.sample(file)?;
                let _target = self.target(parent)?;
                let old = platform::locate(file.path.parent().ok_or_else(|| error("parent missing"))?)?;
                let lease = self.rename_identity(file, original, cancel, "before_history_rename")?;
                let restored = self.renamed_file(&lease, file, original.clone())?;
                let inverse = Inverse::MoveBackIdentity { file: restored.clone(), original: file.path.clone(), parent: old };
                Ok((restored, inverse, None))
            }
            Inverse::Restore(saved) => {
                let _target = self.target(&saved.parent)?;
                if !verify_receipt(&saved.shell.file, &saved.stamp, cancel, None)?
                    || platform::locate(Path::new(&saved.shell.parsing))?.id != saved.shell.file.id
                {
                    return Err(error("recycle receipt changed; retained"));
                }
                self.log(serde_json::json!({"event":"before_history_restore","file":saved.shell.file,"destination":saved.original}))?;
                let proof = cross_move::Receipt::find(tx, saved.shell.file.id);
                let meta = proof.map(|p| {
                    p.check_metadata(saved.shell.file.id, &saved.stamp, true, cancel)?;
                    platform::move_metadata::read(&saved.shell.file)
                }).transpose()?;
                // A second trip through the Shell can re-inherit, reorder or merge
                // permissions. A verified same-volume rename preserves them as-is.
                let (restored,stamp,mut failure) = if let Some(pair) = &saved.pair {
                    let proof = proof.ok_or_else(|| error(cross_move::HISTORY))?;
                    proof.verify(saved.shell.file.id, &saved.stamp, cancel)?;
                    if pair.source.path != saved.original || pair.item != saved.shell.file
                        || pair.source.id != saved.shell.file.id {
                        return Err(error(cross_move::HISTORY));
                    }
                    let (file, _, failure) = self.restore_direct(pair, &saved.parent, cancel)?;
                    let stamp = relocate_manifest(&saved.stamp, &file);
                    (file, stamp, failure)
                } else {
                    self.restore_saved(saved, cancel)?
                };
                if let (Some(meta), Some(proof)) = (meta, proof) {
                    // Restore the exact creation time if NTFS reused the old
                    // occupant's value. Never apply the recycle bin's ACL.
                    let verify = || -> io::Result<()> {
                        platform::move_metadata::restore_created(&restored, meta.created)?;
                        if !verify_receipt(&restored, &stamp, &Cancel::default(), None)? {
                            return Err(error(cross_move::HISTORY));
                        }
                        proof.verify(restored.id, &stamp, &Cancel::default())
                    };
                    if verify().is_err() {
                        // Keep the reciprocal action even on a post-restore mismatch.
                        failure = Some(cross_move::HISTORY.into());
                    }
                }
                Ok((restored.clone(), Inverse::Remove {file:restored,stamp}, failure))
            }
            Inverse::RestoreDirect { record, parent } => self.restore_direct(record, parent, cancel),
            Inverse::RecycleIdentity { file, parent } => {
                self.recycle_sample(file)?;
                let _ = self.target(parent)?;
                if let Some(retired) = self.recycle_direct(request, tx, file, cancel)? {
                    let destination = retired.record.item.clone();
                    return Ok((destination, Inverse::RestoreDirect { record: retired.record, parent: retired.parent }, None));
                }
                let reader = tree_manifest::Reader::for_tree(file, &file.path);
                let stamp = reader.recycle(file, cancel, None)?;
                self.recycle_lifecycle_budget(request, tx, metadata_bytes(&stamp)?)?;
                let retired = self.saved_with_proof(file, stamp, None, reader, cancel)?;
                Ok((retired.saved.shell.file.clone(), Inverse::Restore(retired.saved), retired.failure))
            }
        }
    }
    pub(super) fn apply_history(
        &mut self,
        direction: HistoryDirection,
        request: &FileRequest,
        cancel: &Cancel,
        progress: &mut impl FnMut(OperationProgress),
    ) -> FileReport {
        if self
            .history_stack(direction.opposite())
            .iter()
            .any(|tx| !tx.completed.is_empty())
        {
            return self.history_failure(
                request,
                error("finish the interrupted action in its original direction"),
            );
        }
        let Some(mut tx) = self.history_stack(direction).pop() else {
            return self.history_failure(request, error("history stack is empty"));
        };
        if tx.batch {
            return self.history_batch(direction, request, tx, cancel, progress);
        }
        let mut report = FileReport {
            operation: request.captured.id,
            command: request.command.clone(),
            items: vec![],
            undo_depth: self.undo.len(),
            changed: vec![],
        };
        let mut failure = self.preflight_history(&tx, cancel).err();
        while failure.is_none() && !tx.inverse.is_empty() {
            let action = tx.inverse.last().unwrap().clone();
            let source = current(&action).0.clone();
            progress(OperationProgress {
                operation: request.captured.id,
                detail: Some(OperationProgressDetail::Steps { completed: tx.completed.len() as u64, total: (tx.completed.len() + tx.inverse.len()) as u64, source: Some(source.clone()) }),
                completed_bytes: tx.completed.len() as u64,
                total_bytes: (tx.completed.len() + tx.inverse.len()) as u64,
                phase: match direction {
                    HistoryDirection::Undo => "undo",
                    HistoryDirection::Redo => "redo",
                }
                .into(),
            });
            if let Err(e) = check(cancel) {
                failure = Some(e);
                break;
            }
            match self.inverse(request, &tx, &action, cancel) {
                Ok((file, reciprocal, warning)) => {
                    report.changed.extend([source.clone(), file.clone()]);
                    report.items.push(ItemReceipt {
                        item: report.items.len(),
                        source: Some(source),
                        destination: Some(file),
                        state: warning.as_ref().map_or(ItemState::Complete,|message|ItemState::Failed(message.clone())),
                        source_removed: !matches!(action, Inverse::Remove { .. }),
                        undoable: direction == HistoryDirection::Redo,
                    });
                    tx.completed.push(reciprocal);
                    tx.inverse.pop();
                    if let Err(e) = self.log(serde_json::json!({"event":"history_step","operation":request.captured.id,"direction":direction,"receipt":report.items.last()})) {
                        self.uncertain = true; failure = Some(e);
                    }
                    if let Some(message)=warning {failure=Some(error(message));}
                }
                Err(e) => {
                    if platform::verify(&source).is_err() {
                        self.uncertain = true;
                        report.changed.push(source);
                    }
                    failure = Some(e);
                }
            }
        }
        if let Some(e) = failure {
            // A terminal failure follows already-completed history steps. Keep
            // receipt identities unique so reducers cannot replace step zero.
            for mut receipt in self.history_failure(request, e).items {
                receipt.item = report.items.len();
                report.items.push(receipt);
            }
        }
        tx.blocked |= self.uncertain;
        if tx.inverse.is_empty() {
            if !self.uncertain {
                self.history_relocations = tx
                    .relocations
                    .iter()
                    .map(|r| match direction {
                        HistoryDirection::Undo => HistoryRelocation {
                            source: r.destination.clone(),
                            destination: r.source.clone(),
                        },
                        HistoryDirection::Redo => r.clone(),
                    })
                    .collect();
            }
            tx.inverse = std::mem::take(&mut tx.completed);
            self.history_stack(direction.opposite()).push(tx);
        } else {
            self.history_stack(direction).push(tx);
        }
        report.undo_depth = self.undo.len();
        report
    }
}
