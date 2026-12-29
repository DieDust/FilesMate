//! Reserve the durable forward result and a segment that can admit the next Undo.
//! This is a conservative upper bound, not the current forward-only metadata estimate.
use super::*;

// A Windows path has at most 32768 UTF-16 units. Six JSON bytes per unit also
// bounds escaping and UTF-8; the quotes are included. Never budget string.chars().
const PATH_JSON: usize = 32768 * 6 + 2;
const ENVELOPES: usize = 8192;
const JOURNAL_LIMIT: u64 = 16 * 1024 * 1024;
const RECORD_LIMIT: usize = 8 * 1024 * 1024;
const CHECKPOINT_ENVELOPE: usize = 128;
const INVERSE_ENVELOPE: usize = MAX_FRAME_BYTES * 2 + 4096;
const FRESH_CHECKPOINT_LIMIT: usize =
    (JOURNAL_LIMIT as usize - CHECKPOINT_ENVELOPE - INVERSE_ENVELOPE) / 4;

fn encoded_len<T: Serialize + ?Sized>(value: &T) -> io::Result<usize> {
    serde_json::to_vec(value).map(|bytes| bytes.len()).map_err(io::Error::other)
}

const LIFECYCLE_REFUSED: &str =
    "complete Recycle/Undo lifecycle exceeds durable history reservation; no recycling";

pub(super) struct Reservation {
    pub checkpoint: usize,
    pub forward: usize,
    pub inverse: usize,
}
impl Reservation {
    pub fn required(&self) -> u64 {
        self.forward.saturating_add(self.inverse) as u64
    }
    pub fn check(&self, used:u64) -> io::Result<()> {
        // Include the actual history_commit envelope and newline as well as state.
        if self.checkpoint.saturating_add(CHECKPOINT_ENVELOPE) > RECORD_LIMIT
            || used.saturating_add(self.required()) > JOURNAL_LIMIT
        {
            return Err(error(LIFECYCLE_REFUSED));
        }
        Ok(())
    }

    fn check_rotatable(&self, used: u64, undo_checkpoint: usize) -> io::Result<()> {
        let checkpoint_record = self.checkpoint.saturating_add(CHECKPOINT_ENVELOPE);
        // Product histories can start Undo in a fresh segment. That segment still
        // has to contain the durable forward checkpoint as well as the inverse.
        if checkpoint_record > RECORD_LIMIT
            || used.saturating_add(self.forward as u64) > JOURNAL_LIMIT
            || (undo_checkpoint.saturating_add(CHECKPOINT_ENVELOPE) as u64)
                .saturating_add(self.inverse as u64) > JOURNAL_LIMIT
        {
            return Err(error(LIFECYCLE_REFUSED));
        }
        Ok(())
    }
}
impl Coordinator {
    pub(super) fn recycle_reservation(&self, request:&FileRequest, tx:&Transaction, tree:usize) -> io::Result<Reservation> {
        let checkpoint=self.checkpoint_size()?;
        let pending=serde_json::to_vec(tx).map_err(io::Error::other)?.len();
        let capture=serde_json::to_vec(request).map_err(io::Error::other)?.len();
        // Existing state is retained unchanged. Pending transaction locations can
        // occur again in the terminal/recent report. A new recycle retains TWO
        // trees: Inverse::Restore and recovery_state::Entry::expected.
        // Ten new variable path occurrences cover Saved/compact-root, recovery
        // observation, and the new recent item/changed locations. Captured names
        // can recur in item, changed and report projections (bounded by 8 copies).
        let post=checkpoint.saturating_add(pending.saturating_mul(2))
            .saturating_add(tree.saturating_mul(2))
            .saturating_add(capture.saturating_mul(8))
            .saturating_add(PATH_JSON*10+ENVELOPES);
        // before_recycle and recycled use Receipt, not repeated full absolute
        // roots per entry. The other forward events contain views/receipts, not
        // an additional expected tree. Include their path occurrences, terminal
        // capture/report copies, the final typed commit envelope and newlines.
        let forward=post.saturating_add(tree.saturating_mul(2))
            .saturating_add(capture.saturating_mul(8))
            .saturating_add(pending.saturating_mul(2))
            .saturating_add(PATH_JSON*12+ENVELOPES);
        // This is the SAME admission reservation as begin_history, evaluated at
        // the future checkpoint, not at the empty/pre-operation checkpoint.
        // It also bounds an unchanged transaction's inverse: one reciprocal tree
        // and one additional recovery tree, step/view events and final checkpoint.
        let inverse=post.saturating_mul(3).saturating_add(INVERSE_ENVELOPE);
        Ok(Reservation{checkpoint:post,forward,inverse})
    }
    pub(super) fn prepare_recycle_journal(&mut self, request: &FileRequest) -> io::Result<()> {
        if !self.user_captured || !match &request.command {
            FileCommand::Recycle => true,
            FileCommand::DeleteNetwork { permanent } => permanent.len() < request.captured.sources.len(),
            _ => false,
        } {
            return Ok(());
        }
        let tx = Transaction {
            cross_moves: Vec::new(),
            id: request.captured.id,
            command: request.command.clone(),
            authority: self.captured_authority(),
            relocations: Vec::new(),
            inverse: Vec::new(),
            completed: Vec::new(),
            retained: 0,
            blocked: false,
            batch: false,
        };
        // This is only a rollover hint. The per-item checks below still use
        // actual manifests, pending actions, journal bytes and recovery slots.
        // Previously this projected an empty transaction, so a nearly full
        // segment could accept a prefix and then strand the rest of a batch.
        let reservation = self.recycle_reservation(request, &tx, 0)?;
        let capture = serde_json::to_vec(request).map_err(io::Error::other)?.len();
        let count = request.captured.sources.len();
        let admission = capture.saturating_mul(2).saturating_add(ENVELOPES);
        // Allow one observation and its inverse per selection, including the
        // repeated source/parent paths. Account for both log and checkpoint
        // copies. Never reject a request on the basis of this estimate.
        let growth = count.saturating_mul(ENVELOPES).saturating_add(capture.saturating_mul(4));
        let used = self.journal.metadata()?.len();
        let forward = admission.saturating_add(reservation.forward)
            .saturating_add(growth.saturating_mul(2));
        let log_pressure = used.saturating_add(forward as u64) > JOURNAL_LIMIT
            && used > self.checkpoint_size()?.saturating_add(CHECKPOINT_ENVELOPE) as u64;

        let bytes = reservation.checkpoint.saturating_add(growth)
            .saturating_sub(FRESH_CHECKPOINT_LIMIT);
        let slots = self.recovery.len().saturating_add(count.saturating_mul(2))
            .saturating_sub(recovery_state::RECOVERY_LIMIT);
        if log_pressure || bytes != 0 || slots != 0 {
            self.prepare_recycle_segment(log_pressure, bytes, slots)?;
        }
        Ok(())
    }

    /// The forward log retains every observation. A later Undo may open a
    /// fresh segment with just the live proofs and the reports. Count the
    /// actual completed prefix once, not the full selection for every item.
    fn batch_reservation(
        &self, request: &FileRequest, tx: &Transaction, tree: usize, report: &FileReport,
    ) -> io::Result<(Reservation, usize)> {
        let mut state = self.durable_state()?;
        let current = encoded_len(&state)?;
        let pending = encoded_len(tx)?;
        let recorded = encoded_len(report)?;
        let remaining = match request.command {
            // Redo already owns the entire unprocessed suffix in tx.inverse.
            // Only the current file can add a receipt before the next check.
            FileCommand::Redo => match tx.inverse.last() {
                Some(Inverse::RecycleIdentity { file, .. }) => std::slice::from_ref(file),
                _ => return Err(error("invalid recycle history action")),
            },
            _ => request.captured.sources.get(report.items.len()..)
                .ok_or_else(|| error("invalid recycle report prefix"))?,
        };
        // A final report may still need a retained/skipped receipt for each
        // remaining source. Successful new actions are budgeted before use.
        let tail = encoded_len(remaining)?.saturating_add(encoded_len(&request.captured.target)?)
            .saturating_mul(8).saturating_add(remaining.len().saturating_mul(256));
        let report_bound = recorded.saturating_add(tail).saturating_add(ENVELOPES);
        let growth = pending.saturating_add(report_bound).saturating_add(tree.saturating_mul(2));
        let checkpoint = current.saturating_add(growth).saturating_add(PATH_JSON * 10 + ENVELOPES);
        let forward = checkpoint.saturating_add(report_bound).saturating_add(tree.saturating_mul(2))
            .saturating_add(PATH_JSON * 12 + ENVELOPES);

        // Only settled diagnostic copies can stay in the sealed journal. All
        // inverse actions, active reports and unresolved evidence carry over.
        // Six variable paths cover the current Saved/compact root, the report
        // destination and changed location, plus a spare. The source, parent
        // and target are already charged in tail. Keep both tree allowances.
        let undo_checkpoint = if checkpoint > FRESH_CHECKPOINT_LIMIT {
            state.shell_recovery.retain(|entry| !entry.view.can_archive());
            encoded_len(&state)?.saturating_add(growth).saturating_add(PATH_JSON * 6 + ENVELOPES)
        } else {
            checkpoint
        };
        let inverse = undo_checkpoint.saturating_mul(3).saturating_add(INVERSE_ENVELOPE);
        Ok((Reservation { checkpoint, forward, inverse }, undo_checkpoint))
    }

    pub(super) fn prepare_history_segment(&mut self, request: &FileRequest) -> io::Result<()> {
        if !self.user_captured || self.provenance.is_some() { return Ok(()); }
        // A Redo of a direct recycle must reserve another Undo. Its source
        // list lives in the transaction, not the (empty) history request.
        let redo = self.redo.last().filter(|tx| matches!(request.command, FileCommand::Redo)
            && matches!(tx.command, FileCommand::Recycle) && tx.inverse.len() > 1
            && tx.inverse.iter().all(|a| matches!(a, Inverse::RecycleIdentity { .. })));
        let growth = redo.map_or(0, |tx| tx.inverse.len().saturating_mul(ENVELOPES)
            .saturating_add(PATH_JSON * 10));
        let slots = self.recovery.len().saturating_add(redo.map_or(0, |tx| tx.inverse.len() * 2))
            .saturating_sub(recovery_state::RECOVERY_LIMIT);
        let bytes = self.checkpoint_size()?.saturating_add(growth).saturating_sub(FRESH_CHECKPOINT_LIMIT);
        if bytes > 0 || slots > 0 {
            self.prepare_recycle_segment(false, bytes, slots)?;
        }
        Ok(())
    }

    pub(super) fn recycle_lifecycle_budget(&self, request:&FileRequest, tx:&Transaction, tree:usize) -> io::Result<()> {
        self.recycle_item_budget(request, tx, tree, None)
    }

    pub(super) fn recycle_item_budget(
        &self, request: &FileRequest, tx: &Transaction, tree: usize, report: Option<&FileReport>,
    ) -> io::Result<()> {
        let (reservation, undo_checkpoint) = if self.user_captured
            && (matches!(request.command, FileCommand::Recycle) && request.captured.sources.len() > 1
                || matches!(request.command, FileCommand::Redo) && matches!(tx.command, FileCommand::Recycle)
                    && tx.inverse.len() + tx.completed.len() > 1)
            && let Some(report) = report
        {
            self.batch_reservation(request, tx, tree, report)?
        } else {
            let reservation = self.recycle_reservation(request, tx, tree)?;
            let checkpoint = reservation.checkpoint;
            (reservation, checkpoint)
        };
        let used = self.journal.metadata()?.len();
        if self.user_captured {
            reservation.check_rotatable(used, undo_checkpoint)?;
        } else {
            reservation.check(used)?;
        }
        // The reciprocal restore also needs a new recovery slot/tree; do not
        // accept a forward mutation at the last free slot or metadata byte.
        let actions=tx.inverse.len().saturating_add(tx.completed.len());
        let metadata=tx.inverse.iter().chain(&tx.completed).try_fold(
            self.recovery.iter().try_fold(tree.saturating_mul(2),|n,e|
                e.metadata_len().map(|m|n.saturating_add(m)))?,|n,inverse| {
                inverse.metadata_len().map(|m|n.saturating_add(m))
            })?;
        if self.recovery.len().saturating_add(actions).saturating_add(2)>recovery_state::RECOVERY_LIMIT || metadata>UNDO_METADATA_LIMIT {
            return Err(error("complete Recycle/Undo recovery reservation exhausted; no recycling"));
        }
        recovery_store::reserve_lifecycle(&self.journal_path,reservation.checkpoint,actions.saturating_add(2).saturating_mul(3))
    }
    pub(super) fn log_recycle_before(&mut self,file:&LocatedFile,tree:&[Stamp])->io::Result<()> {
        self.log(serde_json::json!({"event":"before_recycle","file":file,"stamp":stamp_receipt::Receipt(tree)}))
    }
    pub(super) fn log_recycled(&mut self,file:&LocatedFile,shell:&mutations::Recycled,tree:&[Stamp],failure:&Option<String>)->io::Result<()> {
        self.log(serde_json::json!({"event":"recycled","source":file,"parsing":shell.parsing,
            "file":shell.file,"stamp":stamp_receipt::Receipt(tree),"aggregate_failure":failure}))
    }
}
