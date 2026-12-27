//! Merge a one-shot permission retry into its original history row. This is
//! display evidence only. No administrative operation adds an undo authority.
use super::*;
use history::HistoryEntry;
use platform::elevation::{ElevatedOp, ElevatedOutcome};
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant, SystemTime},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum State {
    Complete,
    Retained,
    Unconfirmed,
}

pub struct PermissionUpdate {
    operation: u64,
    command: FileCommand,
    items: Vec<(LocatedFile, State)>,
}

fn command(op: &ElevatedOp) -> Option<FileCommand> {
    match op {
        ElevatedOp::Copy { .. } => Some(FileCommand::Transfer(OperationKind::Copy)),
        ElevatedOp::Move { .. } => Some(FileCommand::Transfer(OperationKind::Move)),
        ElevatedOp::Recycle { .. } => Some(FileCommand::Recycle),
        ElevatedOp::DeletePermanent { .. } => Some(FileCommand::DeletePermanent),
        _ => None,
    }
}

// Every failure must identify a *distinct* member of this exact retry.
// Worker errors, truncated batches and unrelated paths prove no success.
fn accepted_failures<'a>(
    receipt: &'a ElevatedOutcome,
    sources: &[LocatedFile],
) -> Option<HashSet<&'a str>> {
    if receipt.succeeded.checked_add(receipt.failed.len()) != Some(sources.len()) {
        return None;
    }
    let failed: HashSet<_> = receipt.failed.iter().map(String::as_str).collect();
    (failed.len() == receipt.failed.len()
        && sources
            .iter()
            .filter(|s| s.path.to_str().is_some_and(|p| failed.contains(p)))
            .count()
            == failed.len())
    .then_some(failed)
}

fn filetime(t: SystemTime) -> Option<u64> {
    let ticks = t.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_nanos() / 100;
    u64::try_from(ticks)
        .ok()?
        .checked_add(116_444_736_000_000_000)
}

fn matches_bin(
    id: &fm_recycle_bin::RecycleIdentity,
    src: &LocatedFile,
    start: u64,
    end: u64,
) -> bool {
    let dos = |p: &Path| {
        p.to_str()
            .map(|s| s.strip_prefix(r"\\?\").unwrap_or(s).to_owned())
    };
    // The Shell may round deletion times to the second.
    const SECOND: u64 = 10_000_000;
    id.validate().is_ok()
        && id.file_id == src.id
        && dos(&id.original_path)
            .zip(dos(&src.path))
            .is_some_and(|(a, b)| a.eq_ignore_ascii_case(&b))
        && (start / SECOND..=end / SECOND).contains(&(id.deleted_filetime / SECOND))
}

fn absent(file: &LocatedFile) -> bool {
    matches!(fs::symlink_metadata(&file.path), Err(e) if e.kind() == io::ErrorKind::NotFound)
}

// A missing path, an old namesake or a success count alone is insufficient.
// Scan the current user's Shell namespace at most once on the background
// worker, and only for missing originals without a conclusive receipt.
fn verify_recycled(items: &mut [(LocatedFile, State)], start: SystemTime) {
    use fm_recycle_bin::{Provider, WindowsProvider};
    let mut pending: HashMap<_, _> = items
        .iter()
        .enumerate()
        .filter(|(_, (f, state))| *state == State::Unconfirmed && absent(f))
        .map(|(i, (f, _))| (f.id, i))
        .collect();
    if pending.is_empty() {
        return;
    }
    let Some((from, to)) = filetime(start).zip(filetime(SystemTime::now())) else {
        return;
    };
    let Ok(mut bin) = WindowsProvider::new() else {
        return;
    };
    let timer = Instant::now();
    let mut seen = 0;
    let _ = bin.enumerate(&Cancel::default(), &mut |entry| {
        if let Some(id) = entry.identity
            && let Some(&index) = pending.get(&id.file_id)
            && matches_bin(&id, &items[index].0, from, to)
            && absent(&items[index].0)
        {
            items[index].1 = State::Complete;
            pending.remove(&id.file_id);
        }
        seen += 1;
        !pending.is_empty()
            && seen < fm_recycle_bin::MAX_ENTRIES
            && timer.elapsed() < Duration::from_secs(4)
    });
}

impl PermissionUpdate {
    /// Run off the UI thread after the helper exits. Produce the same final
    /// receipt for the banner, clipboard, journal and in-memory history.
    pub fn resolve(
        operation: u64,
        op: &ElevatedOp,
        result: &mut Result<ElevatedOutcome, String>,
        start: SystemTime,
    ) -> Option<Self> {
        let command = command(op)?;
        let sources = op.batch()?;
        if !op.valid_capture()
            || matches!(result, Err(error) if matches!(error.as_str(),
            "已取消管理员授权" | "operation.permission.unavailable"))
        {
            return None;
        }
        let failed = result
            .as_ref()
            .ok()
            .and_then(|r| accepted_failures(r, sources));
        let mut items: Vec<_> = sources
            .iter()
            .map(|file| {
                let state = if failed
                    .as_ref()
                    .is_some_and(|paths| file.path.to_str().is_some_and(|p| !paths.contains(p)))
                {
                    State::Complete
                } else if matches!(command, FileCommand::Recycle | FileCommand::DeletePermanent)
                    && platform::verify(file).is_ok()
                {
                    State::Retained
                } else {
                    State::Unconfirmed
                };
                (file.clone(), state)
            })
            .collect();
        if matches!(command, FileCommand::Recycle) {
            verify_recycled(&mut items, start);
        }
        let failed: Vec<_> = items
            .iter()
            .filter(|(_, state)| *state != State::Complete)
            .map(|(file, _)| file.path.display().to_string())
            .collect();
        *result = Ok(ElevatedOutcome {
            succeeded: items.len() - failed.len(),
            failed,
        });
        Some(Self {
            operation,
            command,
            items,
        })
    }

    pub fn has_unconfirmed(&self) -> bool {
        self.items.iter().any(|(_, s)| *s == State::Unconfirmed)
    }

    fn matches(&self, entry: &HistoryEntry) -> bool {
        let report = &entry.report;
        let same = match (&report.command, &self.command) {
            (FileCommand::Transfer(a), FileCommand::Transfer(b)) => a == b,
            (FileCommand::Recycle, FileCommand::Recycle)
            | (FileCommand::DeletePermanent, FileCommand::DeletePermanent) => true,
            _ => false,
        };
        if entry.direction.is_some() || report.operation != self.operation || !same {
            return false;
        }
        let mut expected = self.items.iter();
        for (index, item) in report.items.iter().enumerate() {
            if index != item.item {
                return false;
            }
            if !denied(item, &self.command) {
                continue;
            }
            if item.source_removed
                || item.undoable
                || item.destination.is_some()
                || expected
                    .next()
                    .is_none_or(|(file, _)| item.source.as_ref() != Some(file))
            {
                return false;
            }
        }
        expected.next().is_none()
    }

    fn apply(&self, entry: &mut HistoryEntry) -> bool {
        if !self.matches(entry) {
            return false;
        }
        let denied = entry
            .report
            .items
            .iter_mut()
            .filter(|r| denied(r, &self.command));
        for (row, (_, state)) in denied.zip(&self.items) {
            match state {
                State::Complete => {
                    row.state = ItemState::Complete;
                    row.source_removed =
                        !matches!(self.command, FileCommand::Transfer(OperationKind::Copy));
                }
                State::Retained => row.state = ItemState::Failed(RETRY_RETAINED.into()),
                State::Unconfirmed => row.state = ItemState::OutcomeUnknown(RETRY_UNKNOWN.into()),
            }
        }
        true
    }

    pub fn update_view(&self, history: &mut history::HistorySnapshot) -> bool {
        history
            .recent
            .iter_mut()
            .rev()
            .find(|e| e.report.operation == self.operation)
            .is_some_and(|entry| self.apply(entry))
    }
}

pub const RETRY_UNKNOWN: &str = "operation.permission.unconfirmed";
pub const RETRY_RETAINED: &str = "operation.permission.retained";

pub fn denied(item: &ItemReceipt, command: &FileCommand) -> bool {
    matches!(&item.state, ItemState::Failed(error) if error == mutations::FILE_ACCESS_DENIED
        || (matches!(command, FileCommand::Recycle) && error == mutations::RECYCLE_ACCESS_DENIED))
}

impl Coordinator {
    pub fn record_permission_update(&mut self, update: &PermissionUpdate) -> io::Result<()> {
        if self.uncertain
            || self.active_operation.is_some()
            || self.provenance.is_some()
            || !self.seen.contains(&update.operation)
        {
            return Err(error("no matching permission retry history"));
        }
        let Some(entry) = self
            .recent
            .iter_mut()
            .rev()
            .find(|e| e.report.operation == update.operation)
        else {
            return Err(error("permission retry entry expired"));
        };
        if !update.apply(entry) {
            return Err(error("permission retry entry changed"));
        }
        self.external_checkpoint()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(n: u64) -> LocatedFile {
        LocatedFile {
            path: format!(r"C:\fixture-{}.txt", n).into(),
            id: FileId {
                volume: 7,
                object: n,
            },
        }
    }

    #[test]
    fn permission_retry_only_matching_bin_item_from_this_attempt_counts() {
        let src = sample(1);
        let mut receipt = fm_recycle_bin::RecycleIdentity {
            parsing_name: vec![65],
            file_id: src.id,
            deleted_filetime: 20_000_000,
            original_path: r"\\?\C:\fixture-1.txt".into(),
        };
        assert!(matches_bin(&receipt, &src, 20_000_001, 25_000_000));
        assert!(!matches_bin(&receipt, &src, 30_000_000, 35_000_000));
        assert!(!matches_bin(&receipt, &src, 0, 10_000_000));
        receipt.original_path = sample(2).path;
        assert!(!matches_bin(&receipt, &src, 20_000_001, 25_000_000));
        receipt.original_path = src.path.clone();
        receipt.file_id.object += 1;
        assert!(!matches_bin(&receipt, &src, 20_000_001, 25_000_000));
    }

    #[test]
    fn permission_retry_partial_receipts_are_bound_to_the_exact_unresolved_set() {
        let sources = vec![sample(1), sample(2), sample(3)];
        let name = |i| sample(i).path.display().to_string();
        let mut receipt = ElevatedOutcome {
            succeeded: 1,
            failed: vec![name(2), name(3)],
        };
        assert!(accepted_failures(&receipt, &sources).is_some());
        for invalid in [
            vec![name(2)],
            vec![name(2), name(2)],
            vec![name(2), name(4)],
        ] {
            receipt.failed = invalid;
            assert!(accepted_failures(&receipt, &sources).is_none());
        }
    }

    #[test]
    fn permission_retry_reconciles_only_denials_and_never_adopts_undo() {
        let files = [sample(1), sample(2), sample(3)];
        let mut history = HistoryEntry {
            recorded_at_ms: Some(33),
            direction: None,
            relocations: vec![],
            report: FileReport {
                operation: 55,
                command: FileCommand::Recycle,
                undo_depth: 1,
                changed: vec![],
                items: files
                    .iter()
                    .enumerate()
                    .map(|(i, f)| ItemReceipt {
                        item: i,
                        source: Some(f.clone()),
                        destination: None,
                        state: if i == 1 {
                            ItemState::Complete
                        } else {
                            ItemState::Failed(mutations::RECYCLE_ACCESS_DENIED.into())
                        },
                        undoable: i == 1,
                        source_removed: i == 1,
                    })
                    .collect(),
            },
        };
        let mut update = PermissionUpdate {
            operation: 54,
            command: FileCommand::Recycle,
            items: vec![
                (files[0].clone(), State::Complete),
                (files[2].clone(), State::Unconfirmed),
            ],
        };
        assert!(!update.apply(&mut history));
        update.operation = 55;
        update.command = FileCommand::DeletePermanent;
        assert!(!update.apply(&mut history));
        update.command = FileCommand::Recycle;
        update.items[1].0.id.object = 123;
        assert!(!update.apply(&mut history));
        assert!(matches!(
            history.report.items[0].state,
            ItemState::Failed(_)
        ));
        update.items[1].0 = files[2].clone();
        assert!(update.apply(&mut history));
        assert!(!update.apply(&mut history));
        assert_eq!(history.report.undo_depth, 1);
        assert_eq!(history.recorded_at_ms, Some(33));
        let items = &history.report.items;
        assert!(
            matches!(items[0].state, ItemState::Complete)
                && items[0].source_removed
                && !items[0].undoable
        );
        assert!(
            matches!(items[1].state, ItemState::Complete)
                && items[1].source_removed
                && items[1].undoable
        );
        assert!(
            matches!(items[2].state, ItemState::OutcomeUnknown(_))
                && !items[2].source_removed
                && !items[2].undoable
        );
    }
}
