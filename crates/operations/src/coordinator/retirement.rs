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
    fn write_checkpoint(&self, file: &mut File, archive: bool) -> io::Result<()> {
        let state = self.durable_state()?;
        let digest = format!("{:x}", Sha256::digest(serde_json::to_vec(&state).map_err(io::Error::other)?));
        let data = serde_json::to_vec(&serde_json::json!({"event":"history_commit","sha256":digest,"state":state})).map_err(io::Error::other)?;
        if data.len() > 8 * 1024 * 1024 { return Err(error("Checkpoint exceeds record budget")); }
        file.write_all(&data)?; file.write_all(b"\n")?;
        if archive { file.write_all(b"{\"event\":\"history_archive\"}\n")?; }
        file.sync_all()
    }
    pub(super) fn rotate_journal(&mut self) -> io::Result<()> {
        if !self.user_captured || self.uncertain { return Err(error("Cannot rotate unresolved or isolated journal")); }
        let (path, mut file) = self.archive_file("active")?;
        self.write_checkpoint(&mut file, false)?;
        // Seal the previous segment for inspection only. No truncate, rename or delete.
        self.log(serde_json::json!({"event":"history_archive","successor":path}))?;
        self.journal = file; self.journal_path = path;
        Ok(())
    }
    pub(super) fn prepare_active_history(&mut self, limit: usize) -> io::Result<()> {
        if !self.user_captured { return Ok(()); }
        if self.uncertain || self.undo.iter().chain(&self.redo).chain(&self.preserved).any(|t| !t.completed.is_empty()) {
            return Err(error("Resolve interrupted history before retiring receipts"));
        }
        let checkpoint = self.checkpoint_size()?;
        if self.journal.metadata()?.len().saturating_add((checkpoint * 3 + MAX_FRAME_BYTES * 2 + 8192) as u64) > 16 * 1024 * 1024 {
            self.rotate_journal()?;
        }
        let count = self.undo.len() + self.redo.len() + self.preserved.len();
        if count >= limit || checkpoint > 2 * 1024 * 1024 {
            let (path, mut archive) = self.archive_file("retired")?;
            self.write_checkpoint(&mut archive, true)?;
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
