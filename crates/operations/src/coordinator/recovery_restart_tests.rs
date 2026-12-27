//! Persistent fault recovery uses a terminated worker and a fresh review process.
use super::*;
use history::RecoveryStatus;

struct Fixture {root:PathBuf,peer:PathBuf,c:Coordinator}
impl Fixture {
    fn new()->Self {
        fn base(name:&str)->PathBuf {
            let base=PathBuf::from(std::env::var_os(name).expect("Explicit v82 fixture base required"));
            let marker:serde_json::Value=serde_json::from_slice(&fs::read(base.join("OWNED-V82-FIXTURE.json")).unwrap()).unwrap();
            assert_eq!(marker["filesmate_v82_owned_fixture"],true);base
        }
        let name=format!("fm-v82-{}-{}",std::process::id(),IDS.fetch_add(1,Ordering::Relaxed));
        let root=base("FM_V82_FIXTURE_ROOT").join(&name);let peer=base("FM_V82_PEER_ROOT").join(&name);
        for path in [&root,&peer]{fs::create_dir(path).unwrap();fs::create_dir(path.join("src")).unwrap();fs::create_dir(path.join("dst")).unwrap();}
        assert_ne!(platform::locate(&root).unwrap().id.volume,platform::locate(&peer).unwrap().id.volume);
        let c=Coordinator::new_for_scope(ExecutionScope::UserCaptured,&root.join("history.jsonl")).unwrap();Self{root,peer,c}
    }
    fn request(&self,command:FileCommand,sources:&[LocatedFile])->FileRequest {
        FileRequest{schema:OPERATION_SCHEMA,command,captured:OperationIntent{id:IDS.fetch_add(1,Ordering::Relaxed),origin:CommandOrigin::Menu,
            kind:OperationKind::Move,sources:sources.to_vec(),target:platform::locate(&self.root).unwrap()}}
    }
    fn source(&self)->LocatedFile {let path=self.root.join("src/owned.txt");fs::write(&path,b"v82 persistent owned payload").unwrap();platform::locate(&path).unwrap()}
    fn run(&mut self,r:&FileRequest)->FileReport{self.c.run(r,&Cancel::default(),|_|{},|_|ConflictChoice::Cancel)}
}
fn complete(report:&FileReport){assert!(!report.items.is_empty());assert!(report.items.iter().all(|i|matches!(i.state,ItemState::Complete)),"{report:?}");}
fn readonly_log(c:&mut Coordinator,journal:PathBuf){c.observation_probe=Some(Box::new(move|file,_|{*file=File::open(&journal).unwrap();}));}
fn dump(path:&Path,value:impl Serialize){fs::write(path,serde_json::to_vec_pretty(&value).unwrap()).unwrap();}

#[test]
fn primary_failure_exit_and_new_process_review() {
    const TEST:&str="coordinator::recovery_restart_tests::primary_failure_exit_and_new_process_review";
    if let Some(mode)=std::env::var_os("FM_V82_CHILD_MODE") {
        let root=PathBuf::from(std::env::var_os("FM_V82_CHILD_ROOT").unwrap());
        let base=PathBuf::from(std::env::var_os("FM_V82_FIXTURE_ROOT").unwrap());
        assert_eq!(root.canonicalize().unwrap().parent(),Some(base.canonicalize().unwrap().as_path()));
        assert!(root.file_name().unwrap().to_string_lossy().starts_with("fm-v82-"));
        let expected:LocatedFile=serde_json::from_slice(&fs::read(root.join("CASE-SOURCE.json")).unwrap()).unwrap();
        let journal=root.join("crash-history.jsonl");
        if mode=="fault" {
            let mut c=Coordinator::new_for_scope(ExecutionScope::UserCaptured,&journal).unwrap();readonly_log(&mut c,journal.clone());
            let r=FileRequest{schema:OPERATION_SCHEMA,command:FileCommand::Recycle,captured:OperationIntent{id:8201,origin:CommandOrigin::Menu,kind:OperationKind::Move,
                sources:vec![expected.clone()],target:platform::locate(&root).unwrap()}};
            let report=c.run(&r,&Cancel::default(),|_|{},|_|ConflictChoice::Cancel);
            assert!(!expected.path.exists());assert!(c.uncertain);assert!(report.items.iter().any(|i|matches!(i.state,ItemState::OutcomeUnknown(_))));
            assert!(c.history_snapshot().shell_recovery.last().unwrap().resolved.is_some());
            let primary=fs::read_to_string(&journal).unwrap();assert!(!primary.contains("shell_item_observation")&&!primary.contains("history_commit"));
            // Exit without Coordinator destructors; no test receipt export exists.
            std::process::exit(86);
        }
        assert_eq!(mode,"review");
        let review=Coordinator::review_journal(&journal).unwrap();assert_eq!(review.status,RecoveryStatus::OutcomeUnknown);
        let snapshot=review.snapshot.as_ref().unwrap();assert!(!snapshot.can_undo&&!snapshot.can_redo&&snapshot.outcome_unknown);
        let receipt=snapshot.shell_recovery.iter().find(|v|v.source==expected).unwrap();
        assert!(receipt.frozen&&receipt.observed.is_some()&&receipt.parsing.is_some());let file=receipt.resolved.as_ref().unwrap();
        assert_eq!(file.id,expected.id);platform::verify(file).unwrap();assert_eq!(fs::read(&file.path).unwrap(),b"v82 persistent owned payload");
        assert_eq!(platform::locate(Path::new(receipt.parsing.as_ref().unwrap())).unwrap().id,expected.id);
        assert!(Coordinator::resume_for_scope(ExecutionScope::UserCaptured,&journal).is_err());
        dump(&root.join("RESTART-PRODUCT-REVIEW.json"),&review);return;
    }
    let f=Fixture::new();let source=f.source();dump(&f.root.join("CASE-SOURCE.json"),&source);
    let executable=std::env::current_exe().unwrap();
    let child=|mode:&str|std::process::Command::new(&executable).args(["--exact",TEST,"--nocapture","--test-threads=1"])
        .env("FM_V82_CHILD_MODE",mode).env("FM_V82_CHILD_ROOT",&f.root).status().unwrap();
    assert_eq!(child("fault").code(),Some(86));assert!(!f.root.join("RESTART-PRODUCT-REVIEW.json").exists());
    assert!(child("review").success());
    let review:history::RecoveryReview=serde_json::from_slice(&fs::read(f.root.join("RESTART-PRODUCT-REVIEW.json")).unwrap()).unwrap();
    assert_eq!(review.status,RecoveryStatus::OutcomeUnknown);
}

#[test]
fn both_recovery_stores_fail_freeze_memory_and_restart_reports_unresolved_intent() {
    let mut f=Fixture::new();let source=f.source();let journal=f.root.join("history.jsonl");readonly_log(&mut f.c,journal.clone());
    f.c.recovery_store_probe=Some(Box::new(|path,version|{if version==1{fs::write(path,b"controlled foreign occupant: receipt write must fail create_new").unwrap();}}));
    let r=f.request(FileCommand::Recycle,&[source.clone()]);let report=f.run(&r);let snapshot=f.c.history_snapshot();
    assert!(snapshot.outcome_unknown&&!snapshot.can_undo&&!snapshot.can_redo);let live=snapshot.shell_recovery.last().unwrap();
    assert!(live.frozen&&live.issue.as_ref().unwrap().contains("secondary=")&&live.issue.as_ref().unwrap().contains("primary="));
    let receipt=live.resolved.as_ref().unwrap();assert_eq!(receipt.id,source.id);assert_eq!(fs::read(&receipt.path).unwrap(),b"v82 persistent owned payload");
    // This export retains the owned sample for inspection; it is explicitly NOT
    // the product's durable receipt and is never input to restart reconciliation.
    dump(&f.root.join("TEST-ONLY-VOLATILE-RECEIPT.json"),&snapshot);
    drop(f.c);let review=Coordinator::review_journal(&journal).unwrap();assert_eq!(review.status,RecoveryStatus::OutcomeUnknown);
    let pending=review.snapshot.as_ref().unwrap().shell_recovery.last().unwrap();assert!(pending.observed.is_none()&&pending.resolved.is_none());
    assert!(pending.issue.as_ref().unwrap().contains("no candidate"));assert!(!source.path.exists());
    dump(&f.root.join("BOTH-STORES-FAILED-REVIEW.json"),&serde_json::json!({"report":report,"productReview":review,"exactReceiptPersistenceGuaranteed":false}));
}

#[test]
fn intent_write_failure_refuses_before_native_recycle() {
    let mut f=Fixture::new();let source=f.source();
    f.c.recovery_store_probe=Some(Box::new(|path,version|{if version==0{fs::create_dir_all(path.parent().unwrap()).unwrap();fs::write(path,b"controlled occupied intent path").unwrap();}}));
    let r=f.request(FileCommand::Recycle,&[source.clone()]);let report=f.run(&r);
    assert_eq!(platform::locate(&source.path).unwrap(),source);assert!(f.c.uncertain);
    assert!(report.items.iter().all(|i|!matches!(i.state,ItemState::Complete)));assert!(f.c.history_snapshot().shell_recovery.iter().all(|v|v.observed.is_none()));
}

#[test]
fn restore_staging_name_collision_preserves_foreign_and_original_recycle_object() {
    let mut f=Fixture::new();let source=f.source();let r=f.request(FileCommand::Recycle,&[source.clone()]);complete(&f.run(&r));
    let saved=match f.c.undo.last().unwrap().inverse.last().unwrap(){Inverse::Restore(s)=>s.clone(),_=>panic!()};
    f.c.restore_stage_probe=Some(Box::new(|path|{fs::write(path,b"foreign stage occupant").unwrap();}));
    let r=f.request(FileCommand::Undo,&[]);let report=f.run(&r);assert!(f.c.uncertain);assert!(!source.path.exists());platform::verify(&saved.shell.file).unwrap();
    let view=f.c.history_snapshot().shell_recovery.last().unwrap().clone();let stage=view.staging.as_ref().unwrap();
    assert_eq!(fs::read(stage).unwrap(),b"foreign stage occupant");assert_ne!(platform::locate(stage).unwrap().id,source.id);
    let review=Coordinator::review_journal(&f.root.join("history.jsonl")).unwrap();assert_eq!(review.status,RecoveryStatus::OutcomeUnknown);
    let reconciled=review.snapshot.as_ref().unwrap().shell_recovery.iter().find(|v|v.durable_key==view.durable_key).unwrap();
    assert_eq!(reconciled.resolved.as_ref().unwrap(),&saved.shell.file);assert_eq!(reconciled.parsing.as_deref(),Some(saved.shell.parsing.as_str()));
    dump(&f.root.join("RESTORE-STAGE-COLLISION.json"),&serde_json::json!({"report":report,"review":review}));
}

#[test]
fn legacy_cross_checkpoint_undo_allowed_but_all_redo_entrypoints_refuse_before_admission() {
    let mut f=Fixture::new();let original=f.source();let destination=f.peer.join("dst/owned.txt");fs::copy(&original.path,&destination).unwrap();
    let target=platform::locate(&destination).unwrap();let source_stamp=manifest(&original,&Cancel::default()).unwrap();
    let retired=mutations::recycle(&original,&Cancel::default()).unwrap();
    let saved=Saved{pair:None,stamp:manifest(&retired.file,&Cancel::default()).unwrap(),shell:retired,original:original.path.clone(),parent:platform::locate(original.path.parent().unwrap()).unwrap()};
    let id=IDS.fetch_add(1,Ordering::Relaxed);let bytes=source_stamp.iter().map(|s|s.size).sum::<u64>()*2;
    // Exact pre-v82 schema-1 shape: two same-volume actions implement one old
    // cross-volume MOVE. No unsafe coordinator MOVE is executed to build it.
    f.c.undo.push(Transaction{cross_moves: Vec::new(), authority:vec![platform::locate(original.path.parent().unwrap()).unwrap(),platform::locate(destination.parent().unwrap()).unwrap()],
        relocations:vec![history::HistoryRelocation{source:original.clone(),destination:target.clone()}],command:FileCommand::Transfer(OperationKind::Move),
        completed:vec![],batch:false,id,inverse:vec![Inverse::Remove{file:target.clone(),stamp:manifest(&target,&Cancel::default()).unwrap()},Inverse::Restore(saved)],retained:bytes,blocked:false});
    f.c.seen.insert(id);f.c.retained=bytes;f.c.external_checkpoint().unwrap();
    let journal=f.root.join("history.jsonl");drop(f.c);f.c=Coordinator::resume_for_scope(ExecutionScope::UserCaptured,&journal).unwrap();
    let undo=f.request(FileCommand::Undo,&[]);complete(&f.run(&undo));assert_eq!(platform::locate(&original.path).unwrap(),original);assert!(!destination.exists());
    // Strip the optional observation extension and recompute its typed digest,
    // yielding a valid legacy Redo checkpoint, not a modern successful log test.
    let mut json=serde_json::to_value(f.c.durable_state().unwrap()).unwrap();json.as_object_mut().unwrap().remove("shell_recovery");
    let legacy:history::DurableState=serde_json::from_value(json.clone()).unwrap();let digest=format!("{:x}",Sha256::digest(serde_json::to_vec(&legacy).unwrap()));
    let legacy_path=f.root.join("legacy-redo.jsonl");let mut line=serde_json::to_vec(&serde_json::json!({"event":"history_commit","state":json,"sha256":digest})).unwrap();line.push(b'\n');fs::write(&legacy_path,line).unwrap();
    drop(f.c);f.c=Coordinator::resume_for_scope(ExecutionScope::UserCaptured,&legacy_path).unwrap();
    let before=fs::read(&legacy_path).unwrap();let locations=f.c.history_snapshot().redo.last().unwrap().locations.clone();
    for entrypoint in 0..3 {
        let r=f.request(FileCommand::Redo,&[]);let report=match entrypoint {
            0=>f.c.redo(&r,&Cancel::default(),|_|panic!("no Redo progress")),
            1=>f.run(&r),
            _=>{let mut p=crate::preferences::Preferences::default();p.file_backup.enabled=true;f.c.run_with_preferences(&r,&p,None,&Cancel::default(),|_|panic!(),|_|panic!()).report}
        };
        assert!(matches!(&report.items[0].state,ItemState::Failed(m) if m.contains("entire legacy Redo")),"{report:?}");
        assert_eq!(fs::read(&legacy_path).unwrap(),before);assert_eq!(platform::locate(&original.path).unwrap(),original);assert!(!destination.exists());
        assert_eq!(f.c.history_snapshot().redo.last().unwrap().locations,locations);for file in &locations{platform::verify(file).unwrap();}
    }
    dump(&f.root.join("LEGACY-REDO-REFUSED.json"),&f.c.history_snapshot());
}

fn redo_proof_legacy(mut f:Fixture,name:&str)->Fixture {
    let mut value=serde_json::to_value(f.c.durable_state().unwrap()).unwrap();value.as_object_mut().unwrap().remove("shell_recovery");
    let typed:history::DurableState=serde_json::from_value(value.clone()).unwrap();
    let digest=format!("{:x}",Sha256::digest(serde_json::to_vec(&typed).unwrap()));
    let path=f.root.join(name);let mut bytes=serde_json::to_vec(&serde_json::json!({"event":"history_commit","sha256":digest,"state":value})).unwrap();bytes.push(b'\n');
    let mut file=fs::OpenOptions::new().write(true).create_new(true).open(&path).unwrap();file.write_all(&bytes).unwrap();file.sync_all().unwrap();drop(file);
    let scope=if f.c.user_captured{ExecutionScope::UserCaptured}else{ExecutionScope::Isolated(f.c.roots.clone())};
    drop(f.c);f.c=Coordinator::resume_for_scope(scope,&path).unwrap();f
}
fn redo_proof_request(f:&Fixture,command:FileCommand)->FileRequest{f.request(command,&[])}
fn redo_proof_refused_everywhere(f:&mut Fixture,label:&str) {
    let journal=f.c.journal_path.clone();let before=fs::read(&journal).unwrap();let state=serde_json::to_vec(&f.c.durable_state().unwrap()).unwrap();
    let mut known=Vec::new();
    for action in f.c.redo.last().unwrap().inverse.iter().chain(&f.c.redo.last().unwrap().completed) {
        let file=match action{Inverse::Remove{file,..}|Inverse::MoveBack{file,..}|Inverse::MoveBackIdentity{file,..}|Inverse::RecycleIdentity{file,..}=>file,Inverse::Restore(s)=>&s.shell.file,
            Inverse::RestoreDirect { record, .. } => &record.item};
        known.push((file.clone(),fs::read(&file.path).unwrap()));
    }
    let original_source=f.root.join("src/owned.txt");let source_before=platform::locate(&original_source).ok().map(|f|(f,fs::read(&original_source).unwrap()));
    let mut reports=Vec::new();
    for entrypoint in 0..3 {
        let request=redo_proof_request(f,FileCommand::Redo);
        let report=match entrypoint {
            0=>f.c.redo(&request,&Cancel::default(),|_|panic!("{label}: unproven Redo must not report progress")),
            1=>f.c.run(&request,&Cancel::default(),|_|panic!(),|_|panic!()),
            _=>{let mut p=crate::preferences::Preferences::default();p.file_backup.enabled=true;
                f.c.run_with_preferences(&request,&p,None,&Cancel::default(),|_|panic!(),|_|panic!()).report}
        };
        assert!(matches!(&report.items[0].state,ItemState::Failed(m) if m.contains("entire legacy Redo")&&m.contains("provenance unproven")),"{label}: {report:?}");
        assert!(report.changed.is_empty()&&report.items.iter().all(|i|!i.source_removed&&!i.undoable));
        assert_eq!(fs::read(&journal).unwrap(),before);assert_eq!(serde_json::to_vec(&f.c.durable_state().unwrap()).unwrap(),state);
        for (file,bytes) in &known{assert_eq!(platform::locate(&file.path).unwrap(),*file);assert_eq!(fs::read(&file.path).unwrap(),*bytes);}
        if let Some((file,bytes))=&source_before{assert_eq!(platform::locate(&original_source).unwrap(),*file);assert_eq!(fs::read(&original_source).unwrap(),*bytes);}
        else{assert!(!original_source.exists());}
        assert!(!f.root.join(backup::DIRECTORY).exists());assert!(!f.peer.join("dst").join(backup::DIRECTORY).exists());
        reports.push(report);
    }
    assert!(!f.c.history_snapshot().can_redo);dump(&f.root.join(format!("REDO-PROOF-{label}.json")),&serde_json::json!({"reports":reports,"snapshot":f.c.history_snapshot(),"journalUnchanged":true,"stateUnchanged":true,"knownFilesUnchanged":true}));
}
fn redo_proof_cross_fixture()->(Fixture,Transaction) {
    let f=Fixture::new();let source=f.source();let destination=f.peer.join("dst/owned.txt");fs::copy(&source.path,&destination).unwrap();
    let dest=platform::locate(&destination).unwrap();let receipt=mutations::recycle(&dest,&Cancel::default()).unwrap();
    let saved=Saved{pair:None,stamp:manifest(&receipt.file,&Cancel::default()).unwrap(),shell:receipt,original:destination.clone(),parent:platform::locate(destination.parent().unwrap()).unwrap()};
    let stamp=manifest(&source,&Cancel::default()).unwrap();let retained=tree_bytes(&stamp);
    let tx=Transaction{cross_moves: Vec::new(), authority:vec![platform::locate(destination.parent().unwrap()).unwrap(),platform::locate(source.path.parent().unwrap()).unwrap()],
        relocations:vec![],command:FileCommand::Transfer(OperationKind::Move),completed:vec![],batch:false,id:IDS.fetch_add(1,Ordering::Relaxed),
        inverse:vec![Inverse::Remove{file:source,stamp},Inverse::Restore(saved)],retained,blocked:false};(f,tx)
}
fn redo_proof_install(mut f:Fixture,tx:Transaction,name:&str)->Fixture {
    f.c.seen.insert(tx.id);f.c.retained=tx.retained;f.c.redo.push(tx);redo_proof_legacy(f,name)
}

#[test]
fn redo_proof_real_v80_failed_move_shape_keeps_undo_and_rejects_all_redo_routes() {
    let actual_path=PathBuf::from(std::env::var_os("FM_V83_LEGACY_LOG").expect("Explicit read-only v80 evidence required"));
    let original_log=fs::read(&actual_path).unwrap();let line=std::str::from_utf8(&original_log).unwrap().lines().nth(17).unwrap();
    let record:serde_json::Value=serde_json::from_str(line).unwrap();let actual:Transaction=serde_json::from_value(record["state"]["redo"][0].clone()).unwrap();
    assert!(matches!(actual.command,FileCommand::Transfer(OperationKind::Move)));assert!(actual.relocations.is_empty()&&actual.completed.is_empty());
    assert!(matches!(&actual.inverse[..],[Inverse::Remove{file,..},Inverse::Restore(s)] if file.id.volume!=s.shell.file.id.volume));
    assert!(cross_admission::redo(Some(&actual)).is_err());
    // Reconstruct the failed forward state in new owned fixtures; the original
    // v80 journal/objects are read-only and are never replayed.
    let mut f=Fixture::new();let source=f.source();let destination=f.peer.join("dst/owned.txt");fs::copy(&source.path,&destination).unwrap();let target=platform::locate(&destination).unwrap();
    let receipt=mutations::recycle(&source,&Cancel::default()).unwrap();let retained=fs::metadata(&destination).unwrap().len();
    let saved=Saved{pair:None,stamp:manifest(&receipt.file,&Cancel::default()).unwrap(),shell:receipt,original:source.path.clone(),parent:platform::locate(source.path.parent().unwrap()).unwrap()};
    let id=IDS.fetch_add(1,Ordering::Relaxed);f.c.undo.push(Transaction{cross_moves: Vec::new(), authority:vec![platform::locate(destination.parent().unwrap()).unwrap(),platform::locate(source.path.parent().unwrap()).unwrap()],
        relocations:vec![],command:FileCommand::Transfer(OperationKind::Move),completed:vec![],batch:false,id,
        inverse:vec![Inverse::Remove{file:target.clone(),stamp:manifest(&target,&Cancel::default()).unwrap()},Inverse::Restore(saved)],retained,blocked:false});
    f.c.seen.insert(id);f.c.retained=retained;let mut f=redo_proof_legacy(f,"legacy-failed-undo.jsonl");assert!(f.c.history_snapshot().can_undo);
    let undo=redo_proof_request(&f,FileCommand::Undo);complete(&f.run(&undo));assert_eq!(platform::locate(&source.path).unwrap(),source);assert!(!destination.exists());
    assert!(f.c.redo.last().unwrap().relocations.is_empty());let mut f=redo_proof_legacy(f,"legacy-failed-redo.jsonl");
    redo_proof_refused_everywhere(&mut f,"actual-empty-relocations");assert!(!destination.exists());
    assert_eq!(fs::read(&actual_path).unwrap(),original_log);
    dump(&f.root.join("REAL-V80-REFERENCE.json"),&serde_json::json!({"path":actual_path,"line":18,"lineSha256":format!("{:x}",Sha256::digest(line.as_bytes())),"wholeLogSha256":format!("{:x}",Sha256::digest(&original_log)),"replayed":false,"shape":"Transfer(Move), relocations=[], inverse=[Remove(E),Restore(D)]"}));
}

#[test]
fn redo_proof_incomplete_relocation_cannot_hide_cross_volume_inverse_actions() {
    let (mut f,mut tx)=redo_proof_cross_fixture();let path=f.peer.join("src/extra.txt");fs::write(&path,b"owned same-volume extra item").unwrap();
    let source=platform::locate(&path).unwrap();let destination=LocatedFile{id:source.id,path:f.peer.join("dst/extra.txt")};
    tx.authority.push(platform::locate(path.parent().unwrap()).unwrap());let stamp=manifest(&source,&Cancel::default()).unwrap();tx.retained+=tree_bytes(&stamp);
    tx.inverse.push(Inverse::MoveBack{file:source.clone(),stamp,original:destination.path.clone(),parent:platform::locate(destination.path.parent().unwrap()).unwrap()});
    tx.relocations.push(history::HistoryRelocation{source,destination});
    // The only relocation looks safe; the failed cross-volume item's actions
    // remain outside that success-only vector, as in the real failure path.
    assert!(tx.relocations.iter().all(|r|r.source.id.volume==r.destination.id.volume));
    f=redo_proof_install(f,tx,"legacy-incomplete-relocation.jsonl");redo_proof_refused_everywhere(&mut f,"incomplete-relocation");
}

#[test]
fn redo_proof_unknown_origins_and_inconsistent_parent_or_relocation_evidence_are_refused() {
    for case in 0..5 {
        let (mut f,mut tx)=redo_proof_cross_fixture();
        match case {
            0=>{tx.authority.clear();tx.inverse.remove(0);}, // single observed D volume is not a certificate
            1=>{tx.completed=tx.inverse.drain(..1).collect();}, // copy/restore reciprocal already completed
            2=>{tx.authority.pop();}, // incomplete captured parents cannot hide E inverse evidence
            3=>{tx.relocations.push(history::HistoryRelocation{source:match &tx.inverse[0]{Inverse::Remove{file,..}=>file.clone(),_=>panic!()},
                destination:LocatedFile{id:match &tx.inverse[0]{Inverse::Remove{file,..}=>file.id,_=>panic!()},path:f.root.join("dst/owned.txt")}});},
            _=>{tx.inverse.remove(1);}, // authority still records the unrepresented cross-volume source/target
        }
        f.c.seen.insert(tx.id);f.c.retained=tx.retained;f.c.redo.push(tx);f.c.external_checkpoint().unwrap();
        redo_proof_refused_everywhere(&mut f,&format!("insufficient-{case}"));
    }
    // A same-volume rename receipt also requires its destination parent and
    // every supplied relocation to agree, even when all volume numbers match.
    for case in 0..3 {
        let mut f=Fixture::new();let source=f.source();let r=f.request(FileCommand::Transfer(OperationKind::Move),&[source]);complete(&f.run(&r));
        let undo=redo_proof_request(&f,FileCommand::Undo);complete(&f.run(&undo));
        let tx=f.c.redo.last_mut().unwrap();
        match case {
            0=>match &mut tx.inverse[0] {
                Inverse::MoveBack{parent,..}|Inverse::MoveBackIdentity{parent,..}=>{
                    assert_ne!(path_key(&parent.path),path_key(&f.root.join("dst")));
                    parent.path=f.root.join("dst");
                }
                _=>panic!("expected a same-volume rename receipt"),
            },
            1=>{tx.authority.retain(|p|path_key(&p.path)==path_key(&f.root));},
            _=>{tx.relocations[0].destination.path=f.root.join("other.txt");},
        }
        redo_proof_refused_everywhere(&mut f,&format!("inconsistent-{case}"));
    }
}

#[test]
fn redo_proof_supported_same_volume_rename_and_replacement_survive_missing_relocations() {
    for isolated in [false,true] {for entrypoint in 0..3 {
        let mut f=Fixture::new();
        if isolated{f.c=Coordinator::new(vec![f.root.clone()],&f.root.join("isolated.jsonl")).unwrap();}
        let source=f.source();fs::write(f.root.join("owned.txt"),b"owned prior target").unwrap();
        let request=f.request(FileCommand::Transfer(OperationKind::Move),&[source.clone()]);
        let moved=f.c.run(&request,&Cancel::default(),|_|{},|_|ConflictChoice::Replace);complete(&moved);
        let undo=redo_proof_request(&f,FileCommand::Undo);complete(&f.run(&undo));assert_eq!(platform::locate(&source.path).unwrap(),source);
        f.c.redo.last_mut().unwrap().relocations.clear();let mut f=redo_proof_legacy(f,"legacy-same-volume.jsonl");assert!(f.c.history_snapshot().can_redo);
        let redo=redo_proof_request(&f,FileCommand::Redo);let report=match entrypoint {
            0=>f.c.redo(&redo,&Cancel::default(),|_|{}),1=>f.run(&redo),
            _=>f.c.run_with_preferences(&redo,&crate::preferences::Preferences::default(),None,&Cancel::default(),|_|{},|_|ConflictChoice::Cancel).report};
        complete(&report);assert!(!source.path.exists());assert_eq!(fs::read(f.root.join("owned.txt")).unwrap(),b"v82 persistent owned payload");
        dump(&f.root.join("REDO-PROOF-SAME-VOLUME-PASSED.json"),&f.c.history_snapshot());
    }}
}

#[test]
fn redo_proof_completed_conflict_receipt_allows_same_volume_partial_redo_resume() {
    let mut f=Fixture::new();let source=f.source();fs::write(f.root.join("owned.txt"),b"owned prior target").unwrap();
    let request=f.request(FileCommand::Transfer(OperationKind::Move),&[source.clone()]);complete(&f.c.run(&request,&Cancel::default(),|_|{},|_|ConflictChoice::Replace));
    let undo=redo_proof_request(&f,FileCommand::Undo);complete(&f.run(&undo));f.c.redo.last_mut().unwrap().relocations.clear();
    let request=redo_proof_request(&f,FileCommand::Redo);let cancel=Cancel::default();let signal=cancel.clone();
    let partial=f.c.redo(&request,&cancel,|p|if p.completed_bytes==1{signal.cancel();});assert!(partial.items.iter().any(|i|matches!(i.state,ItemState::Cancelled)));
    assert!(matches!(f.c.redo.last().unwrap().completed.last(),Some(Inverse::Restore(_))));assert!(f.c.history_snapshot().can_redo);
    let request=redo_proof_request(&f,FileCommand::Redo);complete(&f.c.redo(&request,&Cancel::default(),|_|{}));
    assert!(!source.path.exists());assert_eq!(fs::read(f.root.join("owned.txt")).unwrap(),b"v82 persistent owned payload");
}
