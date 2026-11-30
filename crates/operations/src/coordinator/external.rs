//! Durable admission barrier for externally executed Shell verbs.
//! Existing receipts are retained, never reinterpreted as an external undo.
use super::*;
impl Coordinator {
    pub fn prepare_external(&mut self, id: u64, files: &[LocatedFile]) -> io::Result<history::HistorySnapshot> {
        if self.provenance.is_some() || self.uncertain || self.active_operation.is_some() || id == 0 || self.seen.contains(&id) || files.is_empty() {
            return Err(error("External operation is not admissible"));
        }
        if self.user_captured {
            self.prepare_active_history(UNDO_LIMIT)?;
            self.capture = Some(authorization::Capture::external(files)?);
        }
        for file in files { self.sample(file)?; }
        self.seen.insert(id);
        self.uncertain = true;
        self.log(serde_json::json!({"event":"external_pending","operation":id,"files":files}))?;
        self.external_checkpoint()?;
        // Only a durably prepared, still-active external operation may finish.
        self.active_operation = Some(id);
        Ok(self.history_snapshot())
    }
    pub fn finish_external(&mut self, id: u64, invoked: bool, unknown: bool) -> io::Result<history::HistorySnapshot> {
        if self.active_operation != Some(id) || !self.seen.contains(&id) || !self.uncertain {
            return Err(error("External operation has no durable admission"));
        }
        // Consume the completion capability even when its durable write fails.
        // A late/duplicate success must never clear an earlier unknown outcome.
        self.active_operation = None;
        // A Shell extension can act beyond its selected item (e.g. a containing folder).
        // Retain every prior receipt, but stop offering it as an executable Undo/Redo.
        if invoked {
            for tx in self.undo.iter_mut().chain(self.redo.iter_mut()).chain(self.preserved.iter_mut()) {
                tx.blocked = true;
            }
        }
        self.uncertain = unknown;
        self.capture = None;
        if let Err(e)=self.log(serde_json::json!({"event":"external_terminal","operation":id,"invocation_submitted":invoked,"outcome_unknown":unknown})).and_then(|_|self.external_checkpoint()) {
            self.uncertain=true;return Err(e);
        }
        Ok(self.history_snapshot())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (PathBuf,Coordinator,LocatedFile) {
        let root=std::env::temp_dir().join(format!("fm-shell-history-{}-{}",std::process::id(),IDS.fetch_add(1,Ordering::Relaxed)));
        fs::create_dir(&root).unwrap();
        let source=root.join("selected.txt");fs::write(&source,b"owned Shell fixture").unwrap();
        let file=platform::locate(&source).unwrap();
        let mut c=Coordinator::new(vec![root.clone()],&root.join("history.jsonl")).unwrap();
        let request=FileRequest {schema:OPERATION_SCHEMA,
            captured:OperationIntent{id:1,origin:CommandOrigin::Menu,kind:OperationKind::Copy,
                sources:vec![],target:platform::locate(&root).unwrap()},
            command:FileCommand::Create{name:"before".into(),directory:true}};
        let report=c.run(&request,&Cancel::default(),|_|{},|_|ConflictChoice::Cancel);
        assert!(report.items.iter().all(|i|matches!(i.state,ItemState::Complete)));
        assert!(c.history_snapshot().can_undo);
        (root,c,file)
    }
    #[test]
    fn external_cancel_retains_exact_undo_receipts_and_durable_ready_state() {
        let (root,mut c,file)=fixture();let before=c.history_snapshot();
        assert!(c.prepare_external(2,&[file.clone()]).unwrap().outcome_unknown);
        let after=c.finish_external(2,false,false).unwrap();
        assert!(after.can_undo);assert!(!after.outcome_unknown);
        assert_eq!(serde_json::to_value(&before.undo).unwrap(),serde_json::to_value(&after.undo).unwrap());
        assert_eq!(before.recent.len(),after.recent.len());
        drop(c);
        assert_eq!(Coordinator::review_journal(&root.join("history.jsonl")).unwrap().status,history::RecoveryStatus::Ready);
        assert_eq!(fs::read(&file.path).unwrap(),b"owned Shell fixture");
    }
    #[test]
    fn external_submitted_blocks_prior_receipts_without_inventing_undo_or_mutation() {
        let (root,mut c,file)=fixture();let before=c.history_snapshot();
        c.prepare_external(2,&[file.clone()]).unwrap();
        let after=c.finish_external(2,true,false).unwrap();
        assert!(!after.can_undo && !after.can_redo && !after.outcome_unknown);
        assert!(after.undo.iter().all(|t|t.blocked));
        assert_eq!(before.undo.len(),after.undo.len());assert_eq!(before.recent.len(),after.recent.len());
        drop(c);
        let review=Coordinator::review_journal(&root.join("history.jsonl")).unwrap();
        assert_eq!(review.status,history::RecoveryStatus::Ready);
        assert!(!review.snapshot.unwrap().can_undo);
        assert_eq!(fs::read(&file.path).unwrap(),b"owned Shell fixture");
    }
    #[test]
    fn external_unknown_preserves_receipts_and_refuses_resume() {
        let (root,mut c,file)=fixture();
        c.prepare_external(2,&[file]).unwrap();
        let history=c.finish_external(2,true,true).unwrap();
        assert!(history.outcome_unknown);assert!(!history.can_undo && !history.can_redo);
        drop(c);
        assert_eq!(Coordinator::review_journal(&root.join("history.jsonl")).unwrap().status,history::RecoveryStatus::OutcomeUnknown);
        assert!(Coordinator::resume(vec![root.clone()],&root.join("history.jsonl")).is_err());
    }
    #[test]
    fn external_interrupted_after_admission_cannot_resume_as_confirmed() {
        let (root,mut c,file)=fixture();
        c.prepare_external(2,&[file]).unwrap();drop(c);
        assert_eq!(Coordinator::review_journal(&root.join("history.jsonl")).unwrap().status,history::RecoveryStatus::OutcomeUnknown);
        assert!(Coordinator::resume(vec![root.clone()],&root.join("history.jsonl")).is_err());
    }
    #[test]
    fn external_unknown_cannot_be_cleared_by_a_duplicate_finish() {
        let (root,mut c,file)=fixture();
        c.prepare_external(2,&[file]).unwrap();
        assert!(c.finish_external(2,false,true).unwrap().outcome_unknown);
        assert!(c.finish_external(2,false,false).is_err());
        assert!(c.history_snapshot().outcome_unknown);
        drop(c);
        assert_eq!(Coordinator::review_journal(&root.join("history.jsonl")).unwrap().status,history::RecoveryStatus::OutcomeUnknown);
    }
    #[test]
    fn external_finish_requires_the_current_admission_not_any_seen_id() {
        let (_root,mut c,file)=fixture();
        c.prepare_external(2,&[file.clone()]).unwrap();
        c.finish_external(2,false,false).unwrap();
        c.prepare_external(3,&[file]).unwrap();
        assert!(c.finish_external(2,false,false).is_err());
        assert!(c.history_snapshot().outcome_unknown);
        assert!(!c.finish_external(3,false,false).unwrap().outcome_unknown);
        assert!(c.finish_external(3,false,false).is_err());
    }

}
