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

    fn check_rotatable(&self, used: u64) -> io::Result<()> {
        let checkpoint_record = self.checkpoint.saturating_add(CHECKPOINT_ENVELOPE);
        // Product histories can start Undo in a fresh segment. That segment still
        // has to contain the durable forward checkpoint as well as the inverse.
        if checkpoint_record > RECORD_LIMIT
            || used.saturating_add(self.forward as u64) > JOURNAL_LIMIT
            || (checkpoint_record as u64).saturating_add(self.inverse as u64) > JOURNAL_LIMIT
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
        let inverse=post.saturating_mul(3).saturating_add(MAX_FRAME_BYTES*2+4096);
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
        let reservation = self.recycle_reservation(request, &tx, 0)?;
        let capture = serde_json::to_vec(request).map_err(io::Error::other)?.len();
        let admission = capture.saturating_mul(2).saturating_add(ENVELOPES) as u64;
        let used = self.journal.metadata()?.len().saturating_add(admission);
        let rotated = self.checkpoint_size()?.saturating_add(CHECKPOINT_ENVELOPE) as u64;
        if reservation.check_rotatable(used).is_err()
            && reservation.check_rotatable(rotated.saturating_add(admission)).is_ok()
        {
            // Rotate before history_begin owns a new operation or the first
            // item is touched. Old segments and recovery records remain intact.
            self.rotate_journal()?;
        }
        Ok(())
    }

    pub(super) fn recycle_lifecycle_budget(&self, request:&FileRequest, tx:&Transaction, tree:usize) -> io::Result<()> {
        let reservation=self.recycle_reservation(request,tx,tree)?;
        let used = self.journal.metadata()?.len();
        if self.user_captured {
            reservation.check_rotatable(used)?;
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
        if self.recovery.len().saturating_add(actions).saturating_add(2)>4096 || metadata>UNDO_METADATA_LIMIT {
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
