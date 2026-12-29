//! Bounded active history. Retiring receipts never deletes user/recycle/backup objects.
use super::*;
impl Coordinator {
    fn segment_path(&self, label: &str) -> io::Result<PathBuf> {
        let parent = self.journal_path.parent().ok_or_else(|| error("Journal parent missing"))?;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
            .map_err(io::Error::other)?.as_nanos();
        Ok(parent.join(format!("process-{}-{now}-{label}.jsonl", std::process::id())))
    }
    fn archive_file(&self, label: &str) -> io::Result<(PathBuf, File)> {
        let path = self.segment_path(label)?;
        let file = fs::OpenOptions::new().create_new(true).write(true).share_mode(1).open(&path)?;
        Ok((path, file))
    }

    /// Start an independent history after a stopped, uncertain operation.
    /// The previous journal and its recovery objects remain available for review.
    pub fn continue_with_new_journal(&self) -> io::Result<Self> {
        if self.provenance.is_some() || !self.uncertain || self.active_operation.is_some() {
            return Err(error("Only stopped, uncertain file operations can start a new history"));
        }
        let path = self.segment_path("continued")?;
        let mut next = Self::create(self.roots.clone(), self.user_captured, &path)?;
        if let Some(id) = self.seen.last().copied() {
            next.seen.insert(id);
        }
        next.external_checkpoint()?;
        Ok(next)
    }
    fn write_checkpoint(state: &history::DurableState, file: &mut File, archive: bool) -> io::Result<()> {
        let digest = format!("{:x}", Sha256::digest(serde_json::to_vec(state).map_err(io::Error::other)?));
        let data = serde_json::to_vec(&serde_json::json!({"event":"history_commit","sha256":digest,"state":state})).map_err(io::Error::other)?;
        if data.len() > 8 * 1024 * 1024 { return Err(error("Checkpoint exceeds record budget")); }
        file.write_all(&data)?; file.write_all(b"\n")?;
        if archive { file.write_all(b"{\"event\":\"history_archive\"}\n")?; }
        file.sync_all()
    }
    pub(super) fn rotate_journal(&mut self) -> io::Result<()> {
        self.rotate_to(self.durable_state()?)
    }

    // Do not change in-memory history until the successor is durable and the
    // previous segment is sealed. Its independent recovery store stays beside it.
    fn rotate_to(&mut self, state: history::DurableState) -> io::Result<()> {
        if !self.user_captured || self.uncertain || self.provenance.is_some() || self.active_operation.is_some() {
            return Err(error("Cannot rotate unresolved or isolated journal"));
        }
        let (path, mut file) = self.archive_file("active")?;
        Self::write_checkpoint(&state, &mut file, false)?;
        self.log(serde_json::json!({"event":"history_archive","successor":path}))?;
        self.journal = file;
        self.journal_path = path;
        self.recent = state.recent;
        self.recovery = state.shell_recovery;
        Ok(())
    }

    pub(super) fn prepare_recycle_segment(
        &mut self, log_pressure: bool, mut bytes: usize, mut slots: usize,
    ) -> io::Result<()> {
        let mut next = self.durable_state()?;
        // Prefer archiving old display-only feedback to retiring an Undo.
        // An already undone operation has an independent Redo transaction.
        // Never archive an unresolved report or one still available for Undo.
        if bytes > 0 {
            let mut retained = std::collections::VecDeque::new();
            for entry in next.recent {
                let undone = self.redo.iter().any(|tx| tx.id == entry.report.operation
                    && tx.completed.is_empty() && !tx.blocked);
                if bytes > 0 && entry.report.items.iter().all(|item| {
                    (undone || !item.undoable) && !matches!(item.state, ItemState::OutcomeUnknown(_))
                }) {
                    let len = serde_json::to_vec(&entry).map_err(io::Error::other)?.len();
                    bytes = bytes.saturating_sub(len);
                } else {
                    retained.push_back(entry);
                }
            }
            next.recent = retained;
        }
        // Old observations are diagnostic copies. Undo, Redo and preserved
        // transactions own their own proofs. Keep all three stacks intact.
        // Never prune the current segment in place: restart reconciliation
        // needs every key that has been written to its independent store.
        if bytes > 0 || slots > 0 {
            let mut retained = Vec::with_capacity(next.shell_recovery.len());
            for entry in next.shell_recovery {
                if (bytes > 0 || slots > 0) && entry.view.can_archive() {
                    let len = serde_json::to_vec(&entry).map_err(io::Error::other)?.len();
                    bytes = bytes.saturating_sub(len);
                    slots = slots.saturating_sub(1);
                } else {
                    retained.push(entry);
                }
            }
            next.shell_recovery = retained;
        }
        if next.shell_recovery.len() != self.recovery.len() || next.recent.len() != self.recent.len()
            || log_pressure
        {
            self.rotate_to(next)?;
        }
        Ok(())
    }

    pub(super) fn prepare_active_history(&mut self, limit: usize, request: Option<&FileRequest>) -> io::Result<()> {
        if !self.user_captured { return Ok(()); }
        if self.uncertain || self.undo.iter().chain(&self.redo).chain(&self.preserved).any(|t| !t.completed.is_empty()) {
            return Err(error("Resolve interrupted history before retiring receipts"));
        }
        if let Some(request) = request {
            self.prepare_recycle_journal(request)?;
        }
        let checkpoint = self.checkpoint_size()?;
        if self.journal.metadata()?.len().saturating_add((checkpoint * 3 + MAX_FRAME_BYTES * 2 + 8192) as u64) > 16 * 1024 * 1024 {
            self.rotate_journal()?;
        }
        let count = self.undo.len() + self.redo.len() + self.preserved.len();
        if count >= limit || checkpoint > 2 * 1024 * 1024 {
            let (path, mut archive) = self.archive_file("retired")?;
            Self::write_checkpoint(&self.durable_state()?, &mut archive, true)?;
            self.log(serde_json::json!({"event":"history_retirement","archive":path,"retained_objects_deleted":false}))?;
            while self.undo.len() + self.redo.len() + self.preserved.len() >= limit || self.checkpoint_size()? > 2 * 1024 * 1024 {
                let retired = if !self.preserved.is_empty() { self.preserved.remove(0) }
                    else if !self.undo.is_empty() { self.undo.remove(0) }
                    else if !self.redo.is_empty() { self.redo.remove(0) }
                    else { break; };
                self.retained = self.retained.checked_sub(retired.retained).ok_or_else(|| error("History byte accounting mismatch"))?;
                self.archived_transactions = self.archived_transactions.saturating_add(1);
                for entry in &mut self.recent {
                    if entry.report.operation == retired.id {
                        for item in &mut entry.report.items { item.undoable = false; }
                    }
                }
            }
            while self.checkpoint_size()? > 2 * 1024 * 1024 && !self.recent.is_empty() {
                self.recent.pop_front();
            }
            self.history_notice = Some(format!("较早的撤销/重做记录已归档至 {}。活动历史保留最近 {limit} 笔；原文件、回收站对象和备份未删除。", path.display()));
        }
        // Production IDs are monotonic. Keep active provenance and the high-water ID,
        // rather than making the lifetime of the application a 65536-operation limit.
        let highest = self.seen.last().copied();
        self.seen = self.undo.iter().chain(&self.redo).chain(&self.preserved).map(|tx| tx.id).collect();
        if let Some(highest) = highest { self.seen.insert(highest); }
        Ok(())
    }
}
