use super::*;
use crate::preferences::Preferences;

struct Fixture { root: PathBuf, peer: Option<PathBuf>, coordinator: Option<Coordinator> }
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("fm-production-ops-{}-{}", std::process::id(), IDS.fetch_add(1, Ordering::Relaxed)));
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir(root.join("dst")).unwrap();
        let c = Coordinator::new_for_scope(ExecutionScope::UserCaptured, &root.join("history.jsonl")).unwrap();
        Self { root, peer: None, coordinator: Some(c) }
    }
    fn c(&mut self) -> &mut Coordinator { self.coordinator.as_mut().unwrap() }
    fn request(&self, command: FileCommand, files: &[PathBuf], parent: &Path) -> FileRequest {
        FileRequest { schema: OPERATION_SCHEMA, command,
            captured: OperationIntent { id: IDS.fetch_add(1, Ordering::Relaxed), origin: CommandOrigin::Menu,
                kind: OperationKind::Copy, sources: files.iter().map(|p| platform::locate(p).unwrap()).collect(),
                target: platform::locate(parent).unwrap() } }
    }
    fn run(&mut self, r: &FileRequest) -> FileReport {
        self.c().run(r, &Cancel::default(), |_| {}, |_| ConflictChoice::Cancel)
    }
    fn history(&mut self, command: FileCommand) -> FileReport {
        let r = self.request(command, &[], &self.root);
        self.run(&r)
    }
    fn cross_source(&mut self) -> PathBuf {
        let base = PathBuf::from(std::env::var_os("FM_OPERATION_CROSS_FIXTURES").expect("Explicit second-volume fixture directory required"));
        assert!(base.is_absolute());
        let peer = base.join(format!("fm-production-ops-{}-{}", std::process::id(), IDS.fetch_add(1, Ordering::Relaxed)));
        fs::create_dir_all(&peer).unwrap();
        assert_ne!(platform::locate(&peer).unwrap().id.volume, platform::locate(&self.root).unwrap().id.volume);
        let source = peer.join("cross.bin"); fs::write(&source, vec![73; 1024 * 1024]).unwrap();
        self.peer = Some(peer); source
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        // Keep all fixture directories/evidence. Restore only exact recycle receipts
        // created by these tests; never enumerate/empty the user's recycle bin.
        if let Some(c) = self.coordinator.take() {
            let mut seen = BTreeSet::new();
            let saved: Vec<_> = c.undo.iter().chain(&c.redo).chain(&c.preserved)
                .flat_map(|t| t.inverse.iter().chain(&t.completed)).filter_map(|a| match a {
                    Inverse::Restore(s) if seen.insert((s.shell.file.id.volume, s.shell.file.id.object)) => Some(s.shell.clone()),
                    _ => None,
                }).collect();
            drop(c);
            for (i, saved) in saved.iter().enumerate() {
                if platform::verify(&saved.file).is_ok() {
                    let parent = if saved.file.id.volume == platform::locate(&self.root).unwrap().id.volume {
                        &self.root
                    } else { self.peer.as_ref().expect("Known peer receipt") };
                    mutations::restore_recycled(saved, &parent.join(format!("restored-receipt-{i}")), &Cancel::default()).unwrap();
                }
            }
        }
    }
}
fn complete(report: &FileReport) {
    assert!(!report.items.is_empty());
    assert!(report.items.iter().all(|i| matches!(i.state, ItemState::Complete)), "{report:?}");
}
fn digest(path: &Path) -> [u8; 32] {
    fingerprint(&mut File::open(path).unwrap(), &Cancel::default(), &mut Vec::new()).unwrap()
}

#[test]
fn production_tree_receipt_handles_4096_files_and_legacy_restart() {
    let mut f=Fixture::new();
    let source=f.root.join("src/long-parent-directory-for-realistic-path-budget/tree");
    fs::create_dir_all(&source).unwrap();
    for i in 0..4096 { fs::write(source.join(format!("file-{i:05}.txt")),format!("fixture {i}")).unwrap(); }
    // Match real development-profile path lengths; short TEMP paths hid the
    // recovery-only reservation failure after Undo/Redo of this directory.
    let target=f.root.join("dst").join("x".repeat(190usize.saturating_sub(f.root.to_string_lossy().len())));
    fs::create_dir_all(&target).unwrap();
    let request=f.request(FileCommand::Transfer(OperationKind::Copy),&[source.clone()],&target);
    complete(&f.run(&request));
    for i in 0..4096 { let name=format!("file-{i:05}.txt");assert_eq!(fs::read(source.join(&name)).unwrap(),fs::read(target.join("tree").join(name)).unwrap()); }
    let journal=f.c().journal_path.clone();f.coordinator=None;
    assert_eq!(Coordinator::review_journal(&journal).unwrap().status,history::RecoveryStatus::Ready);
    f.coordinator=Some(Coordinator::resume_for_scope(ExecutionScope::UserCaptured,&journal).unwrap());
    assert!(f.c().history_snapshot().can_undo);
    complete(&f.history(FileCommand::Undo));
    complete(&f.history(FileCommand::Redo));
    let state=f.c().durable_state().unwrap();
    let legacy=stamp_receipt::legacy_recovery_bytes(&state).unwrap();
    let mut recovery_only:serde_json::Value=serde_json::from_slice(&legacy).unwrap();
    for field in ["undo","redo","preserved","recent"] { recovery_only[field]=serde_json::json!([]); }
    assert!(serde_json::to_vec(&recovery_only).unwrap().len()*4+MAX_FRAME_BYTES*2+4096>16*1024*1024,
        "fixture must reproduce the old recovery-only admission limit");
    let recovery_before=f.c().recovery.len();
    assert_eq!(recovery_before,2);
    for (name,bytes) in [("intermediate",legacy),("legacy",stamp_receipt::legacy_bytes(&state).unwrap())] {
        let path=f.root.join(format!("{name}-recovery-checkpoint.jsonl"));
        let digest=format!("{:x}",Sha256::digest(&bytes));
        let state:serde_json::Value=serde_json::from_slice(&bytes).unwrap();
        let mut record=serde_json::json!({"event":"history_commit","sha256":digest,"state":state});
        fs::write(&path,format!("{record}\n")).unwrap();
        assert_eq!(Coordinator::review_journal(&path).unwrap().status,history::RecoveryStatus::Ready);
        record["state"]["retained"]=999999.into();
        fs::write(&path,format!("{record}\n")).unwrap();
        assert_eq!(Coordinator::review_journal(&path).unwrap().status,history::RecoveryStatus::OutcomeUnknown);
    }
    let next_source=f.root.join("src/after-large-redo.txt");
    fs::write(&next_source,b"next independent copy").unwrap();
    let next_request=f.request(FileCommand::Transfer(OperationKind::Copy),&[next_source],&target);
    complete(&f.run(&next_request));
    assert_eq!(fs::read(target.join("after-large-redo.txt")).unwrap(),b"next independent copy");
    assert_eq!(f.c().recovery.len(),recovery_before,"no recovery evidence may be discarded");
}

#[test]
fn production_legacy_stamp_checkpoint_remains_verified_and_tampering_rejected() {
    let mut f=Fixture::new();let source=f.root.join("src/old.txt");fs::write(&source,b"legacy").unwrap();
    let target=f.root.join("dst");let r=f.request(FileCommand::Transfer(OperationKind::Copy),&[source],&target);complete(&f.run(&r));
    let state=f.c().durable_state().unwrap();let encoded=stamp_receipt::legacy_bytes(&state).unwrap();
    let digest=format!("{:x}",Sha256::digest(&encoded));let value:serde_json::Value=serde_json::from_slice(&encoded).unwrap();
    let journal=f.root.join("legacy-checkpoint.jsonl");
    let record=serde_json::json!({"event":"history_commit","sha256":digest,"state":value});
    fs::write(&journal,format!("{record}\n")).unwrap();
    assert_eq!(Coordinator::review_journal(&journal).unwrap().status,history::RecoveryStatus::Ready);
    let mut bad=record;bad["state"]["retained"]=999.into();fs::write(&journal,format!("{bad}\n")).unwrap();
    assert_eq!(Coordinator::review_journal(&journal).unwrap().status,history::RecoveryStatus::OutcomeUnknown);
}

#[test]
fn production_large_copy_streams_above_undo_byte_budget_and_resumes() {
    let mut f = Fixture::new(); let source = f.root.join("src/large.bin");
    let mut file = fs::OpenOptions::new().create_new(true).write(true).open(&source).unwrap();
    file.set_len(257 * 1024 * 1024 + 19).unwrap(); file.write_all(b"bounded streaming fixture").unwrap(); file.sync_all().unwrap(); drop(file);
    let before = digest(&source); let target = f.root.join("dst");
    let r = f.request(FileCommand::Transfer(OperationKind::Copy), &[source.clone()], &target);
    let mut max_progress = 0; let mut total = 0;
    let report = f.c().run(&r, &Cancel::default(), |p| { max_progress = max_progress.max(p.completed_bytes); total = total.max(p.total_bytes); }, |_| ConflictChoice::Cancel);
    complete(&report); assert_eq!(digest(&source), before); assert_eq!(digest(&target.join("large.bin")), before);
    assert_eq!(max_progress, fs::metadata(&source).unwrap().len()); assert_eq!(max_progress, total);
    assert!(f.c().retained > RETAIN_LIMIT); assert!(f.c().history_snapshot().can_undo);
    let journal = f.c().journal_path.clone(); f.coordinator = None;
    assert_eq!(Coordinator::review_journal(&journal).unwrap().status, history::RecoveryStatus::Ready);
    assert!(Coordinator::resume(vec![f.root.clone()], &journal).is_err());
    f.coordinator = Some(Coordinator::resume_for_scope(ExecutionScope::UserCaptured, &journal).unwrap());
    assert!(f.c().history_snapshot().can_undo);
}

#[test]
fn production_active_history_retires_and_continues_without_deleting_files() {
    let mut f = Fixture::new(); let target = f.root.join("dst"); let mut first = None;
    for i in 0..36 {
        let r = f.request(FileCommand::Create { name: format!("item-{i}.txt"), directory: false }, &[], &target);
        if first.is_none() { first = Some(r.clone()); } complete(&f.run(&r));
    }
    assert_eq!(f.c().undo_depth(), 32); assert_eq!(f.c().archived_transactions, 4);
    for i in 0..36 { assert!(target.join(format!("item-{i}.txt")).is_file()); }
    let archived = fs::read_dir(&f.root).unwrap().filter_map(Result::ok).map(|e| e.path()).filter(|p| p.to_string_lossy().ends_with("-retired.jsonl")).collect::<Vec<_>>();
    assert_eq!(archived.len(), 4);
    for path in archived { assert_eq!(Coordinator::review_journal(&path).unwrap().status, history::RecoveryStatus::Legacy); assert!(Coordinator::resume_for_scope(ExecutionScope::UserCaptured, &path).is_err()); }
    let before = f.c().archived_transactions;
    assert!(matches!(f.run(&first.unwrap()).items[0].state, ItemState::Failed(_)));
    assert_eq!(f.c().archived_transactions, before);
    complete(&f.history(FileCommand::Undo)); assert!(!target.join("item-35.txt").exists());
    complete(&f.history(FileCommand::Redo)); assert!(target.join("item-35.txt").exists());
}

#[test]
fn production_configured_history_limit_archives_with_mandatory_notice() {
    let mut f = Fixture::new(); let target = f.root.join("dst");
    let mut prefs = Preferences::default(); prefs.operations.history_limit = 1; prefs.operations.notify = false;
    for i in 0..3 {
        let r = f.request(FileCommand::Create { name: format!("limited-{i}.txt"), directory: false }, &[], &target);
        let o = f.c().run_with_preferences(&r, &prefs, None, &Cancel::default(), |_| {}, |_| ConflictChoice::Cancel);
        complete(&o.report); assert_eq!(o.history.undo.len(), 1);
        if i > 0 { assert!(!o.effects.attention.is_empty()); }
    }
    assert_eq!(fs::read_dir(&target).unwrap().count(), 3);
}

#[test]
fn production_low_space_refuses_before_conflict_or_replacement() {
    let mut f = Fixture::new(); let source = f.root.join("src/a.txt"); let target = f.root.join("dst");
    fs::write(&source, b"new bytes").unwrap(); fs::write(target.join("a.txt"), b"old bytes").unwrap();
    let r = f.request(FileCommand::Transfer(OperationKind::Copy), &[source.clone()], &target);
    f.c().available_space = Some(0); let mut asked = 0;
    let report = f.c().run(&r, &Cancel::default(), |_| {}, |_| { asked += 1; ConflictChoice::Replace });
    assert!(matches!(&report.items[0].state, ItemState::Failed(e) if e.contains("Insufficient destination space")));
    assert_eq!(asked, 0); assert_eq!(fs::read(&source).unwrap(), b"new bytes"); assert_eq!(fs::read(target.join("a.txt")).unwrap(), b"old bytes");
    assert_eq!(fs::read_dir(&target).unwrap().count(), 1);
}

#[test]
fn production_stream_cancel_removes_only_owned_stage_and_retains_source() {
    let mut f = Fixture::new(); let source = f.root.join("src/cancel.bin"); let target = f.root.join("dst");
    fs::write(&source, vec![51; 2 * 1024 * 1024]).unwrap(); let before = digest(&source);
    let r = f.request(FileCommand::Transfer(OperationKind::Copy), &[source.clone()], &target);
    let cancel = Cancel::default(); let signal = cancel.clone();
    let report = f.c().run(&r, &cancel, |p| { if p.completed_bytes >= 512 * 1024 { signal.cancel(); } }, |_| ConflictChoice::Cancel);
    assert!(matches!(report.items[0].state, ItemState::Cancelled)); assert_eq!(digest(&source), before);
    assert_eq!(fs::read_dir(&target).unwrap().count(), 0); assert!(!f.c().uncertain);
}

#[test]
fn production_cross_volume_move_refused_before_recycle() {

    let mut f=Fixture::new();let source=f.cross_source();let before=digest(&source);let target=f.root.join("dst");
    let r=f.request(FileCommand::Transfer(OperationKind::Move),&[source.clone()],&target);let original=r.captured.sources[0].clone();
    let report=f.c().run(&r,&Cancel::default(),|_|panic!("no admitted progress"),|_|panic!("no conflict"));
    assert!(matches!(&report.items[0].state,ItemState::Failed(m) if m.contains("Cross-volume MOVE disabled")));
    assert_eq!(platform::locate(&source).unwrap(),original);assert_eq!(digest(&source),before);assert!(!target.join("cross.bin").exists());assert!(f.c().seen.is_empty());

}

#[test]
fn production_cross_volume_move_refused_before_progress() {

    let mut f=Fixture::new();let source=f.cross_source();let before=digest(&source);let target=f.root.join("dst");
    let r=f.request(FileCommand::Transfer(OperationKind::Move),&[source.clone()],&target);let original=r.captured.sources[0].clone();
    let report=f.c().run(&r,&Cancel::default(),|_|panic!("no admitted progress"),|_|panic!("no conflict"));
    assert!(matches!(&report.items[0].state,ItemState::Failed(m) if m.contains("Cross-volume MOVE disabled")));
    assert_eq!(platform::locate(&source).unwrap(),original);assert_eq!(digest(&source),before);assert!(!target.join("cross.bin").exists());assert!(f.c().seen.is_empty());

}

#[test]
fn production_partial_conflict_cancel_keeps_completed_receipt_and_old_target() {
    let mut f = Fixture::new(); let a = f.root.join("src/a.txt"); let b = f.root.join("src/b.txt"); let target = f.root.join("dst");
    fs::write(&a,b"first").unwrap(); fs::write(&b,b"second").unwrap(); fs::write(target.join("b.txt"),b"old").unwrap();
    let r = f.request(FileCommand::Transfer(OperationKind::Copy), &[a.clone(),b.clone()], &target);
    let report = f.run(&r); assert!(matches!(report.items[0].state,ItemState::Complete)); assert!(matches!(report.items[1].state,ItemState::Cancelled));
    assert_eq!(fs::read(target.join("a.txt")).unwrap(),b"first"); assert_eq!(fs::read(target.join("b.txt")).unwrap(),b"old");
    complete(&f.history(FileCommand::Undo)); assert!(!target.join("a.txt").exists()); assert_eq!(fs::read(target.join("b.txt")).unwrap(),b"old"); assert!(a.exists() && b.exists());
}

#[test]
fn production_capture_identity_and_lifetime_are_not_unrestricted_authority() {
    let mut f=Fixture::new(); let source=f.root.join("src/a"); let target=f.root.join("dst"); fs::write(&source,b"owned").unwrap();
    let mut r=f.request(FileCommand::Transfer(OperationKind::Copy), &[source.clone()], &target);
    r.captured.target.id.object+=1; assert!(matches!(f.run(&r).items[0].state,ItemState::Failed(_))); assert_eq!(fs::read_dir(&target).unwrap().count(),0);
    let mut r=f.request(FileCommand::Transfer(OperationKind::Copy), &[source.clone()], &target);
    r.captured.sources[0].id.object+=1; assert!(matches!(f.run(&r).items[0].state,ItemState::Failed(_))); assert_eq!(fs::read_dir(&target).unwrap().count(),0);
    assert!(f.c().capture.is_none()); assert!(f.c().target(&platform::locate(&target).unwrap()).is_err());
}

#[test]
fn production_capture_leases_block_parent_and_ancestor_rename_until_release() {
    let mut f=Fixture::new(); let source=f.root.join("src/a");fs::write(&source,b"leased source").unwrap();
    let target=f.root.join("dst");let r=f.request(FileCommand::Transfer(OperationKind::Copy),&[source.clone()],&target);
    f.c().authorize(&r,None).unwrap();
    assert!(fs::rename(&target,f.root.join("moved-dst")).is_err(),"target parent must be frozen");
    assert!(fs::rename(f.root.join("src"),f.root.join("moved-src")).is_err(),"source parent must be frozen");
    let ancestor=f.root.with_file_name(format!("leased-ancestor-{}",IDS.fetch_add(1,Ordering::Relaxed)));
    assert!(fs::rename(&f.root,&ancestor).is_err(),"ancestor must be frozen");
    f.c().capture=None;
    fs::rename(&target,f.root.join("moved-dst")).unwrap();fs::rename(f.root.join("moved-dst"),&target).unwrap();
    complete(&f.run(&r));assert_eq!(fs::read(target.join("a")).unwrap(),b"leased source");
}

#[test]
fn production_isolated_roots_still_reject_external_sources_and_keep_strict_limit() {
    let f=Fixture::new(); let outside=f.root.join("src/a"); fs::write(&outside,b"outside").unwrap(); let isolated=f.root.join("dst");
    let mut c=Coordinator::new(vec![isolated.clone()], &isolated.join("isolated.jsonl")).unwrap();
    let r=f.request(FileCommand::Transfer(OperationKind::Copy), &[outside.clone()], &isolated);
    assert!(matches!(c.run(&r,&Cancel::default(),|_|{},|_|ConflictChoice::Cancel).items[0].state,ItemState::Failed(_)));
    assert_eq!(fs::read(outside).unwrap(),b"outside"); assert!(c.budget(RETAIN_LIMIT+1).is_err());
}

#[test]
fn production_retirement_keeps_recycle_object_and_unknown_blocks_new_writes() {
    let mut f=Fixture::new(); let source=f.root.join("src/recycled"); fs::write(&source,b"retained original").unwrap();
    let r=f.request(FileCommand::Recycle,&[source.clone()],&f.root.join("src")); complete(&f.run(&r));
    let saved=match &f.c().undo[0].inverse[0] { Inverse::Restore(s)=>s.clone(), _=>panic!() };
    for i in 0..32 { let r=f.request(FileCommand::Create{name:format!("next-{i}"),directory:false},&[],&f.root.join("dst"));complete(&f.run(&r)); }
    assert!(f.c().archived_transactions>0); platform::verify(&saved.shell.file).unwrap();
    mutations::restore_recycled(&saved.shell,&source,&Cancel::default()).unwrap(); assert_eq!(fs::read(&source).unwrap(),b"retained original");
    f.c().uncertain=true; let archived=f.c().archived_transactions;
    let r=f.request(FileCommand::Create{name:"must-not-exist".into(),directory:false},&[],&f.root.join("dst"));
    assert!(matches!(f.run(&r).items[0].state,ItemState::Failed(_))); assert_eq!(f.c().archived_transactions,archived); assert!(!f.root.join("dst/must-not-exist").exists());
}

#[test]
fn production_journal_rollover_seals_old_segment_and_latest_resumes() {
    let mut f=Fixture::new(); let r=f.request(FileCommand::Create{name:"before".into(),directory:false},&[],&f.root.join("dst")); complete(&f.run(&r));
    let old=f.c().journal_path.clone(); f.c().rotate_journal().unwrap(); let latest=f.c().journal_path.clone(); assert_ne!(old,latest);
    assert_eq!(Coordinator::review_journal(&old).unwrap().status,history::RecoveryStatus::Legacy);
    let r=f.request(FileCommand::Create{name:"after".into(),directory:false},&[],&f.root.join("dst")); complete(&f.run(&r)); f.coordinator=None;
    assert!(Coordinator::resume_for_scope(ExecutionScope::UserCaptured,&old).is_err());
    f.coordinator=Some(Coordinator::resume_for_scope(ExecutionScope::UserCaptured,&latest).unwrap()); assert_eq!(f.c().undo_depth(),2);
}
