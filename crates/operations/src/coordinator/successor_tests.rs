use super::*;
fn fixture()->(PathBuf,PathBuf,Coordinator) {
    let root=std::env::temp_dir().join(format!("fm-successor-{}-{}",std::process::id(),IDS.fetch_add(1,Ordering::Relaxed)));
    fs::create_dir(&root).unwrap();let journal=root.join("history.jsonl");
    let c=Coordinator::new(vec![root.clone()],&journal).unwrap();(root,journal,c)
}
fn request(root:&Path,id:u64,command:FileCommand,sources:Vec<LocatedFile>)->FileRequest {
    FileRequest{schema:OPERATION_SCHEMA,command,captured:OperationIntent{id,origin:CommandOrigin::Keyboard,kind:OperationKind::Move,sources,target:platform::locate(root).unwrap()}}
}
fn complete(report:&FileReport) {
    assert!(!report.items.is_empty() && report.items.iter().all(|i|matches!(i.state,ItemState::Complete)),"{report:?}");
}
fn fill(c:&mut Coordinator) {
    // Bounded complete records, not corrupted or arbitrary injected state.
    for _ in 0..2 {c.log(serde_json::json!({"event":"owned_test_padding","text":"x".repeat(7*1024*1024)})).unwrap();}
    let target=16*1024*1024-65536;
    let used=c.journal.metadata().unwrap().len() as usize;
    let overhead=serde_json::to_vec(&serde_json::json!({"event":"owned_test_padding","text":""})).unwrap().len()+1;
    c.log(serde_json::json!({"event":"owned_test_padding","text":"x".repeat(target-used-overhead)})).unwrap();
    c.external_checkpoint().unwrap();
}
#[test]
fn capacity_stranded_ready_chain_can_continue_without_changing_its_source() {
    let (root,journal,mut c)=fixture();let path=root.join("before.txt");fs::write(&path,b"owned successor rename fixture").unwrap();
    let original=platform::locate(&path).unwrap();
    complete(&c.run(&request(&root,41,FileCommand::Rename{name:"after.txt".into()},vec![original.clone()]),&Cancel::default(),|_|{},|_|ConflictChoice::Cancel));
    fill(&mut c);let before=fs::read(&journal).unwrap();drop(c);
    assert_eq!(Coordinator::review_journal(&journal).unwrap().status,RecoveryStatus::Ready);
    // Explicit preparation preserves the source and admits only its one bound active segment.
    let mut resumed=Coordinator::prepare_isolated_successor(vec![root.clone()],&journal).unwrap();
    let report=resumed.run(&request(&root,42,FileCommand::Undo,vec![]),&Cancel::default(),|_|{},|_|ConflictChoice::Cancel);
    complete(&report);
    assert_eq!(platform::locate(&path).unwrap().id,original.id);
    assert_eq!(fs::read(&journal).unwrap(),before,"source must remain immutable");
}

#[test]
fn unpublished_faults_keep_primary_source_and_nonresumable_residue() {
    use successor::Step;
    for step in [Step::BeforeWrite,Step::AfterWrite,Step::BeforeSync,Step::AfterSync,Step::Readback,Step::AfterReadback,Step::Rename] {
        let (root,journal,mut c)=fixture();c.external_checkpoint().unwrap();drop(c);let before=fs::read(&journal).unwrap();
        let mut reached=false;
        let e=Coordinator::prepare_successor_with(vec![root.clone()],&journal,|at| {
            if at==step {reached=true;return Err(io::Error::new(io::ErrorKind::BrokenPipe,"owned injected primary"));}Ok(())
        }).err().expect("fault must propagate");
        assert!(reached && e.kind()==io::ErrorKind::BrokenPipe && e.to_string()=="owned injected primary");
        assert_eq!(fs::read(&journal).unwrap(),before);
        assert!(!successor::destination(&fs::canonicalize(&journal).unwrap()).exists());
        let stage=journal.with_file_name("history.jsonl.successor-v1.staging");
        assert!(stage.exists());
        assert!(Coordinator::resume(vec![root.clone()],&stage).is_err());
        assert!(Coordinator::review_journal(&stage).is_err()||Coordinator::review_journal(&stage).unwrap().status!=RecoveryStatus::Ready);
        assert!(Coordinator::resume(vec![root.clone()],&journal).is_err());
        assert!(Coordinator::prepare_isolated_successor(vec![root],&journal).is_err());
        println!("injected={step:?} primary=BrokenPipe source_unchanged=true unpublished=true");
    }
}
#[test]
fn actual_no_replace_publication_failure_keeps_both_occupant_and_staging() {
    let (root,journal,mut c)=fixture();c.external_checkpoint().unwrap();drop(c);let before=fs::read(&journal).unwrap();
    let target=successor::destination(&fs::canonicalize(&journal).unwrap());let mut reached=false;
    let e=Coordinator::prepare_successor_with(vec![root.clone()],&journal,|step| {
        if step==successor::Step::Rename {reached=true;fs::write(&target,b"owned foreign occupant")?;}Ok(())
    }).err().expect("actual rename must fail");
    assert!(reached && e.kind()==io::ErrorKind::Other); // Windows HRESULT is retained inside io::Error::other by the real adapter.
    assert_eq!(fs::read(&target).unwrap(),b"owned foreign occupant");assert_eq!(fs::read(&journal).unwrap(),before);
    assert!(journal.with_file_name("history.jsonl.successor-v1.staging").exists());
    assert!(Coordinator::resume(vec![root],&target).is_err());println!("actual rename primary={e}");
}
#[test]
fn old_writer_unknown_blocked_and_wrong_root_refuse_before_claim() {
    let (root,journal,mut c)=fixture();c.external_checkpoint().unwrap();
    assert!(Coordinator::prepare_isolated_successor(vec![root.clone()],&journal).is_err());
    assert!(!successor::claim(&journal).unwrap().exists());
    c.uncertain=true;c.external_checkpoint().unwrap();drop(c);
    assert!(Coordinator::prepare_isolated_successor(vec![root],&journal).is_err());assert!(!successor::claim(&journal).unwrap().exists());
    let (root,journal,mut c)=fixture();let p=root.join("before");fs::write(&p,b"owned").unwrap();
    let source=platform::locate(&p).unwrap();complete(&c.run(&request(&root,71,FileCommand::Rename{name:"after".into()},vec![source]),&Cancel::default(),|_|{},|_|ConflictChoice::Cancel));
    c.undo[0].blocked=true;c.external_checkpoint().unwrap();drop(c);
    assert!(Coordinator::prepare_isolated_successor(vec![root.clone()],&journal).is_err());assert!(!successor::claim(&journal).unwrap().exists());
    let other=root.join("other");fs::create_dir(&other).unwrap();
    assert!(Coordinator::prepare_isolated_successor(vec![other],&journal).is_err());assert!(!successor::claim(&journal).unwrap().exists());
}
#[test]
fn concurrent_and_later_preparations_cannot_fork_one_source() {
    let (root,journal,mut c)=fixture();c.external_checkpoint().unwrap();drop(c);
    let barrier=std::sync::Arc::new(std::sync::Barrier::new(4));let mut threads=Vec::new();
    for _ in 0..4 {let root=root.clone();let journal=journal.clone();let b=barrier.clone();threads.push(std::thread::spawn(move|| {b.wait();Coordinator::prepare_isolated_successor(vec![root],&journal).is_ok()}));}
    let winners=threads.into_iter().map(|t|usize::from(t.join().unwrap())).sum::<usize>();assert_eq!(winners,1);
    assert!(Coordinator::prepare_isolated_successor(vec![root.clone()],&journal).is_err());
    assert!(Coordinator::resume(vec![root.clone()],&journal).is_err());
    let target=successor::destination(&fs::canonicalize(&journal).unwrap());
    assert_eq!(Coordinator::review_journal(&target).unwrap().status,RecoveryStatus::Ready);
    let next=Coordinator::resume(vec![root.clone()],&target).unwrap();drop(next);
    assert!(Coordinator::prepare_isolated_successor(vec![root],&target).is_err());
}
fn inert_records(c:&mut Coordinator,root:&Path) {
    let path=root.join("known-record-source");fs::write(&path,b"inert native-receipt fixture; no Shell").unwrap();
    let source=platform::locate(&path).unwrap();let tree=manifest(&source,&Cancel::default()).unwrap();
    c.begin_history(&request(root,81,FileCommand::Recycle,vec![]),None).unwrap();
    let slot=c.reserve_recovery("recycle",&source,&path,None,None,&tree).unwrap();
    let parsing=source.path.to_str().unwrap().to_owned();
    c.own_observation(slot,mutations::ShellObservation{completed:Some(mutations::Recycled{file:source.clone(),parsing:parsing.clone()}),observed:Some((parsing,source.path.clone())),failure:None,recycle_refusal:None});
    c.log_observation(slot).unwrap();c.external_checkpoint().unwrap();
}
#[test]
fn retained_handles_and_restart_reader_reject_source_record_and_mapping_drift() {
    // Synthetic Shell result only; real typed writer/reconcile/reader and actual Windows leases.
    for fault in ["source-bytes","source-id","record-bytes","record-missing","claim-missing","root-id"] {
        let (root,journal,mut c)=fixture();inert_records(&mut c,&root);
        let entry=c.recovery[0].clone();let record=recovery_store::record_path(&journal,&entry,1).unwrap();drop(c);
        let next=Coordinator::prepare_isolated_successor(vec![root.clone()],&journal).unwrap();
        assert!(fs::OpenOptions::new().write(true).open(&journal).is_err());
        assert!(fs::OpenOptions::new().write(true).open(&record).is_err());
        assert!(fs::remove_file(&journal).is_err() && fs::remove_file(&record).is_err());
        let target=next.journal_path.clone();drop(next);
        match fault {
            "source-bytes"=>{let mut b=fs::read(&journal).unwrap();b[0]=b' ';fs::write(&journal,b).unwrap();},
            "source-id"=>{let b=fs::read(&journal).unwrap();fs::rename(&journal,root.join("preserved-source")).unwrap();fs::write(&journal,b).unwrap();},
            "record-bytes"=>{let mut b=fs::read(&record).unwrap();b[0]=b' ';fs::write(&record,b).unwrap();},
            "record-missing"=>{fs::rename(&record,root.join("preserved-record")).unwrap();},
            "claim-missing"=>{fs::rename(&successor::claim(&journal).unwrap(),root.join("preserved-claim")).unwrap();},
            "root-id"=>{ // Source lives outside the selected domain in this dedicated control below.
                let alternate=root.join("wrong-domain");fs::create_dir(&alternate).unwrap();
                assert!(Coordinator::resume(vec![alternate],&target).is_err());continue;
            },_=>unreachable!(),
        }
        let reviewed=Coordinator::review_journal(&target);
        assert!(reviewed.is_err()||reviewed.unwrap().status!=RecoveryStatus::Ready);
        assert!(Coordinator::resume(vec![root],&target).is_err());println!("fresh reader refused {fault}");
    }
}
#[test]
fn root_replacement_and_live_record_addition_refuse_before_admission() {
    let (base,journal,c)=fixture();drop(c);fs::remove_file(&journal).unwrap();let root=base.join("domain");fs::create_dir(&root).unwrap();
    let mut c=Coordinator::new(vec![root.clone()],&journal).unwrap();c.external_checkpoint().unwrap();drop(c);
    let next=Coordinator::prepare_isolated_successor(vec![root.clone()],&journal).unwrap();let target=next.journal_path.clone();
    assert!(fs::rename(&root,base.join("old-domain")).is_err());drop(next);
    fs::rename(&root,base.join("old-domain")).unwrap();fs::create_dir(&root).unwrap();
    assert!(Coordinator::resume(vec![root],&target).is_err());
    let (root,journal,mut c)=fixture();inert_records(&mut c,&root);drop(c);
    let mut next=Coordinator::prepare_isolated_successor(vec![root.clone()],&journal).unwrap();
    let before_seen=next.seen.clone();let dir=recovery_store::directory(&journal);fs::write(dir.join("unexpected.json"),b"owned drift").unwrap();
    let report=next.run(&request(&root,82,FileCommand::Undo,vec![]),&Cancel::default(),|_|{},|_|ConflictChoice::Cancel);
    assert!(matches!(&report.items[0].state,ItemState::Failed(m) if m.contains("inventory drift")));assert_eq!(next.seen,before_seen);
}
#[test]
fn real_capacity_blocked_recycle_successor_restore_preserves_every_owned_identity() {
    let (root,journal,mut c)=fixture();let sample=root.join("owned-tree");fs::create_dir(&sample).unwrap();fs::create_dir(sample.join("sub")).unwrap();
    let backup=root.with_file_name(format!("{}-independent-backup",root.file_name().unwrap().to_string_lossy()));fs::create_dir(&backup).unwrap();
    for (name,bytes) in [("a.txt",b"owned alpha".as_slice()),("sub/b.txt",b"owned beta".as_slice()),("sub/unicode-\u{4e2d}.txt",b"owned unicode".as_slice())] {
        fs::write(sample.join(name),bytes).unwrap();let b=backup.join(name);fs::create_dir_all(b.parent().unwrap()).unwrap();fs::write(b,bytes).unwrap();
    }
    let original=platform::locate(&sample).unwrap();let before_tree=manifest(&original,&Cancel::default()).unwrap();
    let recycle=request(&root,501,FileCommand::Recycle,vec![original.clone()]);
    complete(&c.run(&recycle,&Cancel::default(),|_|{},|_|ConflictChoice::Cancel));assert!(!sample.exists());
    let bin=match &c.undo[0].inverse[0] {Inverse::Restore(s)=>s.shell.file.clone(),_=>panic!("must retain typed Restore")};
    fs::write(root.join("OWNED.BEFORE.json"),serde_json::to_vec(&serde_json::json!({"source":original,"before":before_tree,"bin":bin,"recovery":c.recovery})).unwrap()).unwrap();
    fill(&mut c);let old_seen=c.seen.clone();let source_bytes=fs::read(&journal).unwrap();
    let refused=c.run(&request(&root,502,FileCommand::Undo,vec![]),&Cancel::default(),|_|{},|_|ConflictChoice::Cancel);
    assert!(matches!(&refused.items[0].state,ItemState::Failed(m) if m.contains("insufficient durable history reservation")));
    assert_eq!(c.seen,old_seen);assert_eq!(fs::read(&journal).unwrap(),source_bytes);drop(c);
    let mut next=Coordinator::prepare_isolated_successor(vec![root.clone()],&journal).unwrap();
    let target=next.journal_path.clone();
    // Callback is actual restore staging, not a replacement for Shell or publication.
    let stage_seen=std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));let observed=stage_seen.clone();
    next.restore_stage_probe=Some(Box::new(move|stage|{assert!(stage.parent().unwrap().exists());observed.store(true,Ordering::Relaxed);}));
    complete(&next.run(&request(&root,503,FileCommand::Undo,vec![]),&Cancel::default(),|_|{},|_|ConflictChoice::Cancel));
    assert!(stage_seen.load(Ordering::Relaxed));assert!(!bin.path.exists());
    assert_eq!(platform::locate(&sample).unwrap().id,original.id);
    let after=manifest(&platform::locate(&sample).unwrap(),&Cancel::default()).unwrap();assert!(same_tree(&before_tree,&after,true));
    for s in after.iter().filter(|s|!s.directory) {assert_eq!(fs::read(&s.file.path).unwrap(),fs::read(backup.join(&s.relative.path)).unwrap());}
    assert_eq!(next.recovery.len(),2);assert!(next.seen.contains(&501)&&next.seen.contains(&503)&&!next.seen.contains(&502));
    fs::write(root.join("OWNED.AFTER.json"),serde_json::to_vec(&serde_json::json!({"source":original,"after":after,"consumed":bin,"active":target,"recovery":next.recovery})).unwrap()).unwrap();
    drop(next);assert_eq!(fs::read(&journal).unwrap(),source_bytes);
    assert_eq!(Coordinator::review_journal(&target).unwrap().status,RecoveryStatus::Ready);
    let resumed=Coordinator::resume(vec![root],&target).unwrap();assert!(resumed.redo.len()==1);drop(resumed);
}

#[test]
fn same_source_rename_cannot_obtain_a_second_one_shot_slot() {
    let (root,journal,mut c)=fixture();c.external_checkpoint().unwrap();drop(c);
    let next=Coordinator::prepare_isolated_successor(vec![root.clone()],&journal).unwrap();drop(next);
    let moved=root.join("renamed-source.jsonl");fs::rename(&journal,&moved).unwrap();
    assert!(Coordinator::prepare_isolated_successor(vec![root],&moved).is_err(),"renaming the same source identity forked its successor");
}
#[test]
fn restricted_successor_cannot_admit_an_external_shell_verb() {
    let (root,journal,mut c)=fixture();let path=root.join("owned");fs::write(&path,b"owned").unwrap();
    c.external_checkpoint().unwrap();drop(c);let mut next=Coordinator::prepare_isolated_successor(vec![root.clone()],&journal).unwrap();
    let before=fs::read(&next.journal_path).unwrap();let seen=next.seen.clone();
    assert!(next.prepare_external(9,&[platform::locate(&path).unwrap()]).is_err(),"external admission escaped the restricted successor");
    assert_eq!(next.seen,seen);assert_eq!(fs::read(&next.journal_path).unwrap(),before);
}
#[test]
fn restricted_successor_cannot_redo_an_undo_shaped_request() {
    let (root,journal,mut c)=fixture();let path=root.join("before");fs::write(&path,b"owned").unwrap();
    complete(&c.run(&request(&root,91,FileCommand::Rename{name:"after".into()},vec![platform::locate(&path).unwrap()]),&Cancel::default(),|_|{},|_|ConflictChoice::Cancel));drop(c);
    let mut next=Coordinator::prepare_isolated_successor(vec![root.clone()],&journal).unwrap();
    complete(&next.run(&request(&root,92,FileCommand::Undo,vec![]),&Cancel::default(),|_|{},|_|ConflictChoice::Cancel));
    let seen=next.seen.clone();let before=fs::read(&next.journal_path).unwrap();
    let report=next.redo(&request(&root,93,FileCommand::Undo,vec![]),&Cancel::default(),|_|{});
    assert!(matches!(report.items[0].state,ItemState::Failed(_)),"Redo bypassed the restricted admission direction");
    assert_eq!(next.seen,seen);assert_eq!(fs::read(&next.journal_path).unwrap(),before);
}

fn rewrite_current_checkpoint(path:&Path,mut change:impl FnMut(&mut DurableState)) {
    let mut f=fs::OpenOptions::new().read(true).share_mode(1).open(path).unwrap();
    let (_,state)=read_state(&mut f).unwrap();let mut state=state.unwrap();drop(f);change(&mut state);
    let digest=format!("{:x}",Sha256::digest(serde_json::to_vec(&state).unwrap()));
    let mut bytes=serde_json::to_vec(&serde_json::json!({"event":"history_commit","sha256":digest,"state":state})).unwrap();bytes.push(b'\n');fs::write(path,bytes).unwrap();
}
#[test]
fn fresh_reader_rejects_rechecksummed_missing_seen_expected_key_and_copied_file() {
    for fault in ["seen","expected","durable-key","copied-file"] {
        let (root,journal,mut c)=fixture();inert_records(&mut c,&root);drop(c);
        let next=Coordinator::prepare_isolated_successor(vec![root.clone()],&journal).unwrap();let mut target=next.journal_path.clone();drop(next);
        if fault=="copied-file" {let copy=root.join("renamed-active.jsonl");fs::copy(&target,&copy).unwrap();target=copy;}
        else {rewrite_current_checkpoint(&target,|s|match fault {
            "seen"=>{s.seen.clear();},"expected"=>{s.shell_recovery[0].expected[0].digest[0]^=1;},
            "durable-key"=>{s.shell_recovery[0].view.durable_key=Some("fm-shell-foreign".into());},_=>unreachable!(),
        });}
        let review=Coordinator::review_journal(&target);assert!(review.is_err()||review.unwrap().status!=RecoveryStatus::Ready);
        assert!(Coordinator::resume(vec![root],&target).is_err());println!("rechecksummed reader refused {fault}");
    }
}
#[test]
fn occupied_or_changed_receipt_refuses_before_successor_publication() {
    for fault in ["occupied","changed"] {
        let (root,journal,mut c)=fixture();let p=root.join("before");fs::write(&p,b"owned immutable bytes").unwrap();
        complete(&c.run(&request(&root,61,FileCommand::Rename{name:"after".into()},vec![platform::locate(&p).unwrap()]),&Cancel::default(),|_|{},|_|ConflictChoice::Cancel));drop(c);
        let before=fs::read(&journal).unwrap();
        if fault=="occupied"{fs::write(&p,b"owned occupant").unwrap();}else{fs::write(root.join("after"),b"owned changed bytes").unwrap();}
        assert!(Coordinator::prepare_isolated_successor(vec![root],&journal).is_err());
        assert!(!successor::claim(&journal).unwrap().exists());assert_eq!(fs::read(&journal).unwrap(),before);
    }
}

#[test]
fn missing_claim_cannot_readmit_the_retired_original_writer() {
    let (root,journal,mut c)=fixture();c.external_checkpoint().unwrap();drop(c);
    let next=Coordinator::prepare_isolated_successor(vec![root.clone()],&journal).unwrap();let target=next.journal_path.clone();drop(next);
    fs::rename(successor::claim(&journal).unwrap(),root.join("preserved-missing-claim")).unwrap();
    assert!(Coordinator::resume(vec![root.clone()],&target).is_err());
    assert!(Coordinator::resume(vec![root],&journal).is_err(),"missing mapping re-admitted the retired source writer");
}

#[test]
fn complete_source_transaction_inventory_rejects_rechecksummed_stack_and_id_edits() {
    let (root,journal,mut c)=fixture();let p=root.join("before-p1");fs::write(&p,b"owned P1 transaction").unwrap();
    complete(&c.run(&request(&root,41,FileCommand::Rename{name:"after-p1".into()},vec![platform::locate(&p).unwrap()]),&Cancel::default(),|_|{},|_|ConflictChoice::Cancel));drop(c);
    let mut next=Coordinator::prepare_isolated_successor(vec![root.clone()],&journal).unwrap();
    complete(&next.run(&request(&root,42,FileCommand::Undo,vec![]),&Cancel::default(),|_|{},|_|ConflictChoice::Cancel));
    let target=next.journal_path.clone();drop(next);
    let normal=fs::read(&target).unwrap();let source=fs::read(&journal).unwrap();let id=platform::locate(&target).unwrap().id;
    let mut file=File::open(&target).unwrap();let (_,s)=read_state(&mut file).unwrap();drop(file);let s=s.unwrap();
    assert_eq!(s.redo.len(),1);assert!(s.undo.is_empty());assert!(s.seen.contains(&41)&&s.seen.contains(&42));
    // Verify the actual typed Rust checksum BEFORE mutations, not a JSON projection.
    let record:serde_json::Value=serde_json::from_slice(normal.split(|b|*b==b'\n').filter(|l|!l.is_empty()).last().unwrap()).unwrap();
    assert_eq!(record["sha256"].as_str().unwrap(),format!("{:x}",Sha256::digest(serde_json::to_vec(&s).unwrap())));
    let mut refused=Vec::new();
    for fault in ["drop-redo","promote-redo","seen-id"] {
        fs::write(&target,&normal).unwrap();
        rewrite_current_checkpoint(&target,|s|match fault {
            "drop-redo"=>s.redo.clear(),"promote-redo"=>s.undo.push(s.redo[0].clone()),"seen-id"=>s.redo[0].id=42,_=>unreachable!(),
        });
        let bad=fs::read(&target).unwrap();fs::write(root.join(format!("P1-{fault}.raw")),&bad).unwrap();
        let view=Coordinator::review_journal(&target);let reader_refused=view.as_ref().map_or(true,|v|v.status!=RecoveryStatus::Ready);
        let resume=Coordinator::resume(vec![root.clone()],&target);let resume_refused=resume.is_err();
        let why=resume.as_ref().err().map(ToString::to_string).unwrap_or_default();drop(resume);
        assert_eq!(platform::locate(&target).unwrap().id,id);assert_eq!(fs::read(&journal).unwrap(),source);
        println!("P1 {fault}: reader_refused={reader_refused} resume_refused={resume_refused} reason={why}");
        refused.push(reader_refused&&resume_refused);
    }
    fs::write(&target,&normal).unwrap();fs::write(root.join("P1-NORMAL.raw"),&normal).unwrap();
    assert_eq!(Coordinator::review_journal(&target).unwrap().status,RecoveryStatus::Ready);
    drop(Coordinator::resume(vec![root],&target).unwrap());
    assert!(refused.iter().all(|v|*v),"source-complete transaction lineage admitted rechecksummed deletion/promotion/id reassociation");
}

#[test]
fn public_second_prepare_and_original_writer_refuse_after_same_fileid_parent_move() {
    let (root,journal,mut c)=fixture();c.external_checkpoint().unwrap();drop(c);
    let before=fs::read(&journal).unwrap();let id=platform::locate(&journal).unwrap().id;
    let next=Coordinator::prepare_isolated_successor(vec![root.clone()],&journal).unwrap();drop(next);
    let claim=successor::claim(&journal).unwrap();let claim_bytes=fs::read(&claim).unwrap();
    let parent=root.join("new-owned-parent");fs::create_dir(&parent).unwrap();let moved=parent.join("moved-history.jsonl");
    fs::rename(&journal,&moved).unwrap();assert_eq!(platform::locate(&moved).unwrap().id,id);assert_eq!(fs::read(&moved).unwrap(),before);
    let old=Coordinator::resume(vec![root.clone()],&moved);let writer_refused=old.is_err();let writer_reason=old.as_ref().err().map(ToString::to_string).unwrap_or_default();drop(old);
    let second=Coordinator::prepare_isolated_successor(vec![root.clone()],&moved);let second_refused=second.is_err();let second_reason=second.as_ref().err().map(ToString::to_string).unwrap_or_default();drop(second);
    assert_eq!(fs::read(&claim).unwrap(),claim_bytes);assert_eq!(fs::read(&moved).unwrap(),before);
    fs::rename(&moved,&journal).unwrap();assert_eq!(platform::locate(&journal).unwrap().id,id);
    println!("P2 actual_second_prepare=true guard_dropped=true same_FileID=true writer_refused={writer_refused} second_refused={second_refused} writer_reason={writer_reason} second_reason={second_reason}");
    assert!(writer_refused&&second_refused,"same-FileID parent move re-admitted retired writer/second public preparation");
}

#[test]
fn source_redo_preserved_and_continuous_undo_survive_successor_restarts() {
    let (root,journal,mut c)=fixture();
    for (id,name) in [(100,"d"),(101,"a"),(103,"b"),(104,"c")] {
        let p=root.join(name);fs::write(&p,b"owned normal inventory").unwrap();
        complete(&c.run(&request(&root,id,FileCommand::Rename{name:format!("{name}-after")},vec![platform::locate(&p).unwrap()]),&Cancel::default(),|_|{},|_|ConflictChoice::Cancel));
        if id==101 {complete(&c.run(&request(&root,102,FileCommand::Undo,vec![]),&Cancel::default(),|_|{},|_|ConflictChoice::Cancel));}
    }
    complete(&c.run(&request(&root,105,FileCommand::Undo,vec![]),&Cancel::default(),|_|{},|_|ConflictChoice::Cancel));
    assert_eq!((c.undo.len(),c.redo.len(),c.preserved.len()),(2,1,1));drop(c);
    let before=fs::read(&journal).unwrap();let mut next=Coordinator::prepare_isolated_successor(vec![root.clone()],&journal).unwrap();let target=next.journal_path.clone();
    complete(&next.run(&request(&root,106,FileCommand::Undo,vec![]),&Cancel::default(),|_|{},|_|ConflictChoice::Cancel));drop(next);
    assert_eq!(Coordinator::review_journal(&target).unwrap().status,RecoveryStatus::Ready);
    let mut next=Coordinator::resume(vec![root.clone()],&target).unwrap();assert_eq!((next.undo.len(),next.redo.len(),next.preserved.len()),(1,2,1));
    complete(&next.run(&request(&root,107,FileCommand::Undo,vec![]),&Cancel::default(),|_|{},|_|ConflictChoice::Cancel));drop(next);
    assert_eq!(Coordinator::review_journal(&target).unwrap().status,RecoveryStatus::Ready);
    let next=Coordinator::resume(vec![root.clone()],&target).unwrap();assert_eq!((next.undo.len(),next.redo.len(),next.preserved.len()),(0,3,1));drop(next);
    assert_eq!(fs::read(&journal).unwrap(),before);
}
#[test]
fn successor_partial_and_cancelled_undo_keep_reciprocals_across_real_restart() {
    let (root,journal,mut c)=fixture();let dst=root.join("dst");fs::create_dir(&dst).unwrap();
    let mut sources=Vec::new();for name in ["part-a","part-b"] {let p=root.join(name);fs::write(&p,name.as_bytes()).unwrap();sources.push(platform::locate(&p).unwrap());}
    let mut forward=request(&root,201,FileCommand::Transfer(OperationKind::Move),sources);forward.captured.target=platform::locate(&dst).unwrap();
    complete(&c.run(&forward,&Cancel::default(),|_|{},|_|ConflictChoice::Cancel));drop(c);
    let before=fs::read(&journal).unwrap();let mut next=Coordinator::prepare_isolated_successor(vec![root.clone()],&journal).unwrap();let target=next.journal_path.clone();
    let cancel=Cancel::default();let report=next.run(&request(&root,202,FileCommand::Undo,vec![]),&cancel,|p|if p.completed_bytes==1{cancel.cancel()},|_|ConflictChoice::Cancel);
    assert_eq!(report.items.iter().filter(|r|matches!(r.state,ItemState::Complete)).count(),1);
    assert!(report.items.iter().any(|r|matches!(r.state,ItemState::Cancelled)));
    assert_eq!((next.undo[0].inverse.len(),next.undo[0].completed.len()),(1,1));drop(next);
    assert_eq!(Coordinator::review_journal(&target).unwrap().status,RecoveryStatus::Ready);
    let mut next=Coordinator::resume(vec![root.clone()],&target).unwrap();
    let cancel=Cancel::default();cancel.cancel();
    let cancelled=next.run(&request(&root,203,FileCommand::Undo,vec![]),&cancel,|_|{},|_|ConflictChoice::Cancel);
    assert!(cancelled.items.iter().any(|r|matches!(r.state,ItemState::Cancelled)));drop(next);
    let mut next=Coordinator::resume(vec![root.clone()],&target).unwrap();
    complete(&next.run(&request(&root,204,FileCommand::Undo,vec![]),&Cancel::default(),|_|{},|_|ConflictChoice::Cancel));
    assert_eq!(next.redo[0].inverse.len(),2);assert!(next.redo[0].completed.is_empty());drop(next);
    assert_eq!(Coordinator::review_journal(&target).unwrap().status,RecoveryStatus::Ready);
    let mut next=Coordinator::resume(vec![root],&target).unwrap();next.uncertain=true;next.external_checkpoint().unwrap();drop(next);
    assert_eq!(Coordinator::review_journal(&target).unwrap().status,RecoveryStatus::OutcomeUnknown);
    assert_eq!(fs::read(&journal).unwrap(),before);
}
#[test]
fn transaction_lineage_faults_with_original_event_prefix_refuse_at_same_boundary() {
    let (root,journal,mut c)=fixture();let p=root.join("prefix-before");fs::write(&p,b"owned exact-prefix").unwrap();
    complete(&c.run(&request(&root,301,FileCommand::Rename{name:"prefix-after".into()},vec![platform::locate(&p).unwrap()]),&Cancel::default(),|_|{},|_|ConflictChoice::Cancel));drop(c);
    let mut next=Coordinator::prepare_isolated_successor(vec![root.clone()],&journal).unwrap();complete(&next.run(&request(&root,302,FileCommand::Undo,vec![]),&Cancel::default(),|_|{},|_|ConflictChoice::Cancel));
    let target=next.journal_path.clone();drop(next);let normal=fs::read(&target).unwrap();
    let start=normal[..normal.len()-1].iter().rposition(|b|*b==b'\n').map_or(0,|i|i+1);
    for fault in ["drop-redo","promote-redo","seen-id","action-expected","command"] {
        fs::write(&target,&normal).unwrap();
        rewrite_current_checkpoint(&target,|s|match fault {
            "drop-redo"=>s.redo.clear(),"promote-redo"=>s.undo.push(s.redo[0].clone()),"seen-id"=>s.redo[0].id=302,
            "action-expected"=>{if let Inverse::MoveBack{stamp,..}=&mut s.redo[0].inverse[0]{stamp[0].digest[0]^=1;}else{panic!("expected MoveBack")}},
            "command"=>s.redo[0].command=FileCommand::Undo,_=>unreachable!(),
        });
        let replacement=fs::read(&target).unwrap();let mut all=normal[..start].to_vec();all.extend(replacement);fs::write(&target,&all).unwrap();
        fs::write(root.join(format!("P1-PREFIX-{fault}.raw")),&all).unwrap();
        let e=Coordinator::resume(vec![root.clone()],&target).err().expect("source transaction mutation admitted");
        assert!(e.to_string().contains("successor transaction lineage"),"wrong rejection boundary: {e}");
        let view=Coordinator::review_journal(&target);assert!(view.as_ref().map_or(true,|v|v.status!=RecoveryStatus::Ready));
        println!("full-prefix {fault}: lineage refusal");
    }
    fs::write(&target,&normal).unwrap();fs::write(root.join("P1-PREFIX-NORMAL.raw"),&normal).unwrap();
    assert_eq!(Coordinator::review_journal(&target).unwrap().status,RecoveryStatus::Ready);drop(Coordinator::resume(vec![root],&target).unwrap());
}

#[test]
fn fixed_retirement_domain_survives_rename_parent_move_and_missing_claim_combinations() {
    for rename in [false,true] {for move_parent in [false,true] {for missing in [false,true] {for small in [false,true] {
        let (root,journal,mut c)=fixture();
        if small {
            let p=root.join("lineage-source");fs::write(&p,b"owned P2 normal Rename").unwrap();
            complete(&c.run(&request(&root,401,FileCommand::Rename{name:"lineage-result".into()},vec![platform::locate(&p).unwrap()]),&Cancel::default(),|_|{},|_|ConflictChoice::Cancel));
        }else{c.external_checkpoint().unwrap();}
        drop(c);let before=fs::read(&journal).unwrap();let source_id=platform::locate(&journal).unwrap().id;
        let next=Coordinator::prepare_isolated_successor(vec![root.clone()],&journal).unwrap();let target=next.journal_path.clone();drop(next);
        let claim=successor::claim(&journal).unwrap();let claim_bytes=fs::read(&claim).unwrap();
        if missing{fs::rename(&claim,root.join("kept-claim-mapping")).unwrap();}
        let parent=if move_parent {let p=root.join("stable-owned-parent");fs::create_dir(&p).unwrap();p}else{root.clone()};
        let moved=parent.join(if rename{"different-history-name"}else{"history.jsonl"});
        if moved!=journal{fs::rename(&journal,&moved).unwrap();}
        assert_eq!(platform::locate(&moved).unwrap().id,source_id);assert_eq!(fs::read(&moved).unwrap(),before);
        assert_eq!(successor::claim(&moved).unwrap(),claim,"source parent/name changed the retirement namespace");
        let writer=Coordinator::resume(vec![root.clone()],&moved).err().expect("retired source writer readmitted");
        assert!(writer.to_string().contains("source identity retired"),"wrong writer boundary: {writer}");
        let second=Coordinator::prepare_isolated_successor(vec![root.clone()],&moved).err().expect("second public preparation admitted");
        assert!(second.to_string().contains("source identity already retired"),"wrong second-prepare boundary: {second}");
        if !missing{assert_eq!(fs::read(&claim).unwrap(),claim_bytes);}else{assert_eq!(fs::read(root.join("kept-claim-mapping")).unwrap(),claim_bytes);assert!(Coordinator::resume(vec![root.clone()],&target).is_err());}
        if moved!=journal{fs::rename(&moved,&journal).unwrap();}
        assert_eq!(platform::locate(&journal).unwrap().id,source_id);assert_eq!(fs::read(&journal).unwrap(),before);
        if !missing{assert_eq!(Coordinator::review_journal(&target).unwrap().status,RecoveryStatus::Ready);drop(Coordinator::resume(vec![root],&target).unwrap());}
        println!("retired same_FileID rename={rename} moved_parent={move_parent} missing_mapping={missing} small_Rename={small}: exact domain refusals");
    }}}}
}

#[test]
fn successor_atomic_batch_undo_keeps_source_transaction_and_reciprocals_on_restart() {
    let (root,journal,mut c)=fixture();let mut sources=Vec::new();
    for name in ["batch-a.txt","batch-b.txt"] {let p=root.join(name);fs::write(&p,name.as_bytes()).unwrap();sources.push(platform::locate(&p).unwrap());}
    let rule=RenameRule{prefix:"renamed-".into(),..Default::default()};
    let plan=crate::batch::preview(&sources,rule.clone(),&Cancel::default()).unwrap();
    complete(&c.run(&request(&root,601,FileCommand::BatchRename{rule,targets:plan.targets},sources),&Cancel::default(),|_|{},|_|ConflictChoice::Cancel));drop(c);
    let before=fs::read(&journal).unwrap();let mut next=Coordinator::prepare_isolated_successor(vec![root.clone()],&journal).unwrap();let target=next.journal_path.clone();
    complete(&next.run(&request(&root,602,FileCommand::Undo,vec![]),&Cancel::default(),|_|{},|_|ConflictChoice::Cancel));drop(next);
    assert_eq!(Coordinator::review_journal(&target).unwrap().status,RecoveryStatus::Ready);
    let next=Coordinator::resume(vec![root],&target).unwrap();assert!(next.undo.is_empty()&&next.redo.len()==1&&next.redo[0].batch);drop(next);
    assert_eq!(fs::read(&journal).unwrap(),before);
}
