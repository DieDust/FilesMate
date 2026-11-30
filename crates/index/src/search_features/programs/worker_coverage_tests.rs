//! Actual Worker receive/publish path; synthetic channel, in-memory SQLite, fake clock.
//! No native program discovery, profiles, registry, files, or elapsed-time sleeps.
use super::*;
use fm_platform_windows::program_catalog::{Candidate,Source};
use fm_contracts::{Entry,LocatedFile,FileId};
fn db()->Connection {
    let db=Connection::open_in_memory().unwrap();
    db.execute_batch("PRAGMA temp_store=MEMORY; CREATE TABLE entry(id INTEGER PRIMARY KEY,path BLOB,parent BLOB,root BLOB,epoch INTEGER,json TEXT,namekey TEXT,pathkey TEXT,scopepath TEXT,ext TEXT,dir INTEGER,size INTEGER,modified INTEGER,identity TEXT,refresh INTEGER,pathtext TEXT); CREATE TABLE roots(path BLOB,epoch INTEGER);").unwrap();
    install(&db).unwrap();db
}
fn candidate(path_id:u64,identity:u64)->Candidate {
    Candidate{entry:Entry{file:LocatedFile{id:FileId{volume:7,object:identity},path:format!(r"C:\Synthetic\{path_id}.exe").into()},name:format!("{path_id}.exe"),is_dir:false,is_link:false,size:1,modified_ms:1,details:Default::default()},source:Source::UserPrograms,launch:None,aliases:vec![],hidden_parent:false}
}
fn report(entries:&[(u64,u64)],scan_incomplete:bool,entry_error:bool)->Report {
    let mut r=Report::default();r.entries=entries.iter().map(|&(p,i)|candidate(p,i)).collect();
    if scan_incomplete {r.scan_issue("Synthetic frontier deadline");}
    if entry_error {r.issue("Synthetic per-entry invalid_quotes");}r
}
fn enqueue(worker:&mut Worker,r:Report,cancelled:bool) {
    assert!(worker.job.is_none());worker.generation=worker.generation.wrapping_add(1);
    let (tx,rx)=mpsc::sync_channel(1);tx.send(r).unwrap();drop(tx);
    let cancel=Cancel::default();if cancelled {cancel.cancel();}
    worker.job=Some((rx,std::thread::spawn(||{}),cancel));
}
fn publish(worker:&mut Worker,db:&Connection,r:Report,at:Instant) {
    enqueue(worker,r,false);assert!(worker.tick_with_clock(db,false,||at));assert!(worker.job.is_none());
}
fn rows(db:&Connection)->Vec<(i64,u64)> {
    db.prepare("SELECT id,json FROM program_entry ORDER BY pathtext").unwrap().query_map([],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?))).unwrap()
        .map(|r|{let(id,json)=r.unwrap();(id,serde_json::from_str::<Entry>(&json).unwrap().file.id.object)}).collect()
}
fn has_kind(worker:&Worker,kind:&str)->bool {worker.diagnostics.iter().any(|(_,s)|serde_json::from_str::<serde_json::Value>(s).ok().is_some_and(|v|v.get("kind").and_then(|v|v.as_str())==Some(kind)))}
fn partial(worker:&Worker){assert!(matches!(worker.state(LoadState::Complete,0,true,99).0,LoadState::Partial(_)));}
#[test]
fn first_truncated_generation_publishes_successes_as_partial() {
    let db=db();let mut w=Worker::default();let at=Instant::now();publish(&mut w,&db,report(&[(1,1)],true,false),at);
    assert_eq!(rows(&db).len(),1);assert_eq!(w.published_at,Some(at));assert_eq!(w.published_generation,Some(1));assert!(w.pending_incomplete.is_none());partial(&w);
}
#[test]
fn deadline_report_retains_rows_without_count_ranking_and_notifies_status_change() {
    let db=db();let mut w=Worker::default();let at=Instant::now();publish(&mut w,&db,report(&[(1,1),(2,2)],false,false),at);let old=rows(&db);
    // More rows is also not evidence of better coverage: it must not replace/merge.
    publish(&mut w,&db,report(&[(3,3),(4,4),(5,5)],true,false),at+Duration::from_secs(10));
    assert_eq!(rows(&db),old);assert_eq!(w.published_at,Some(at));assert_eq!(w.published_generation,Some(1));assert_eq!(w.generation,2);assert!(has_kind(&w,"snapshot_retained"));partial(&w);
    let generations:Vec<String>=db.prepare("SELECT DISTINCT generation FROM program_diagnostic").unwrap().query_map([],|r|r.get(0)).unwrap().map(Result::unwrap).collect();assert_eq!(generations,vec!["2"]);
}
#[test]
fn repeated_retention_does_not_renew_age_and_expires_without_another_scan() {
    let db=db();let mut w=Worker::default();let at=Instant::now();publish(&mut w,&db,report(&[(1,1),(2,2)],false,false),at);
    publish(&mut w,&db,report(&[(3,3)],true,false),at+REFRESH_INTERVAL);
    publish(&mut w,&db,report(&[(4,4)],true,false),at+MAX_SNAPSHOT_AGE-Duration::from_secs(1));
    assert_eq!(w.published_at,Some(at));assert!(!w.tick_with_clock(&db,false,||at+MAX_SNAPSHOT_AGE-Duration::from_millis(1)));
    assert!(w.tick_with_clock(&db,false,||at+MAX_SNAPSHOT_AGE));
    assert_eq!(rows(&db).iter().map(|v|v.1).collect::<Vec<_>>(),vec![4]);assert_eq!(w.published_generation,Some(3));assert_eq!(w.published_at,Some(at+MAX_SNAPSHOT_AGE));assert!(w.pending_incomplete.is_none());assert!(has_kind(&w,"snapshot_expired_partial_replacement"));partial(&w);
}
#[test]
fn expired_replacement_can_be_empty_but_is_not_complete_or_deletion_proof() {
    let db=db();let mut w=Worker::default();let at=Instant::now();publish(&mut w,&db,report(&[(1,1)],false,false),at);
    publish(&mut w,&db,report(&[],true,false),at+MAX_SNAPSHOT_AGE);
    assert!(rows(&db).is_empty());partial(&w);assert!(has_kind(&w,"snapshot_expired_partial_replacement"));
    assert!(w.diagnostics.iter().any(|(_,s)|s.contains("incomplete_not_deletion_proof")));
}
#[test]
fn full_scan_with_entry_error_deletes_removed_rows_and_replaces_changed_target_identity() {
    let db=db();let mut w=Worker::default();let at=Instant::now();publish(&mut w,&db,report(&[(1,1),(2,2)],false,false),at);let old=rows(&db);
    publish(&mut w,&db,report(&[(1,100)],false,true),at+Duration::from_secs(1));let current=rows(&db);
    assert_eq!(current.len(),1);assert_eq!(current[0].1,100);assert_ne!(current[0].0,old[0].0);assert_eq!(w.published_generation,Some(2));assert_eq!(w.published_at,Some(at+Duration::from_secs(1)));assert!(w.pending_incomplete.is_none());assert!(!has_kind(&w,"snapshot_retained"));partial(&w);
}
#[test]
fn full_scan_with_only_failed_entries_authoritatively_updates_to_empty_partial() {
    let db=db();let mut w=Worker::default();let at=Instant::now();publish(&mut w,&db,report(&[(1,1)],false,false),at);
    publish(&mut w,&db,report(&[],false,true),at+Duration::from_secs(1));assert!(rows(&db).is_empty());partial(&w);assert_eq!(w.published_generation,Some(2));
}
#[test]
fn publication_failure_rolls_back_rows_does_not_renew_age_or_claim_expiry_success() {
    let db=db();let mut w=Worker::default();let at=Instant::now();publish(&mut w,&db,report(&[(1,1)],false,false),at);let old=rows(&db);
    let mut invalid=report(&[(2,2)],false,false);invalid.entries[0].aliases=vec!["synthetic".into();17];publish(&mut w,&db,invalid,at+Duration::from_secs(1));
    assert_eq!(rows(&db),old);assert_eq!(w.published_at,Some(at));assert_eq!(w.published_generation,Some(1));assert!(has_kind(&w,"publication_failed"));assert!(!has_kind(&w,"snapshot_expired_partial_replacement"));partial(&w);
}
#[test]
fn expiry_publication_failure_rolls_back_and_retry_is_bounded() {
    let db=db();let mut w=Worker::default();let at=Instant::now();publish(&mut w,&db,report(&[(1,1)],false,false),at);let old=rows(&db);
    publish(&mut w,&db,report(&[(2,2)],true,false),at+Duration::from_secs(1));
    db.execute_batch("CREATE TEMP TRIGGER reject_candidate BEFORE INSERT ON program_entry BEGIN SELECT RAISE(ABORT,'synthetic publication failure'); END;").unwrap();
    assert!(w.tick_with_clock(&db,false,||at+MAX_SNAPSHOT_AGE));assert_eq!(rows(&db),old);assert_eq!(w.published_at,Some(at));assert!(w.pending_incomplete.is_some());assert!(!has_kind(&w,"snapshot_expired_partial_replacement"));partial(&w);
    assert!(!w.tick_with_clock(&db,false,||at+MAX_SNAPSHOT_AGE+Duration::from_secs(1)));
    db.execute_batch("DROP TRIGGER reject_candidate;").unwrap();assert!(w.tick_with_clock(&db,false,||at+MAX_SNAPSHOT_AGE+REFRESH_INTERVAL));assert_eq!(rows(&db).iter().map(|v|v.1).collect::<Vec<_>>(),vec![2]);
}
#[test]
fn cancellation_never_publishes_received_report_as_a_complete_generation() {
    let db=db();let mut w=Worker::default();let at=Instant::now();publish(&mut w,&db,report(&[(1,1)],false,false),at);let old=rows(&db);
    publish(&mut w,&db,report(&[(2,2)],true,false),at+Duration::from_millis(1));assert!(w.pending_incomplete.is_some());
    enqueue(&mut w,report(&[(3,3)],false,false),true);assert!(w.tick_with_clock(&db,false,||at+Duration::from_secs(1)));assert_eq!(rows(&db),old);assert!(w.pending_incomplete.is_none());assert!(!w.tick_with_clock(&db,false,||at+MAX_SNAPSHOT_AGE));partial(&w);
    assert!(matches!(w.state(LoadState::Cancelled,0,true,1).0,LoadState::Cancelled));
}
#[test]
fn disconnected_worker_is_unfinished_scan_not_authoritative_empty() {
    let db=db();let mut w=Worker::default();let at=Instant::now();publish(&mut w,&db,report(&[(1,1)],false,false),at);let old=rows(&db);
    let(tx,rx)=mpsc::sync_channel(1);drop(tx);w.generation+=1;w.job=Some((rx,std::thread::spawn(||{}),Cancel::default()));assert!(w.tick_with_clock(&db,false,||at+Duration::from_secs(1)));
    assert_eq!(rows(&db),old);assert!(w.pending_incomplete.as_ref().unwrap().1.scan_incomplete);partial(&w);
}
#[test]
fn refresh_during_job_keeps_row_generation_separate_from_next_attempt() {
    let db=db();let mut w=Worker::default();let at=Instant::now();enqueue(&mut w,report(&[(1,1)],false,false),false);w.refresh();
    assert!(w.tick_with_clock(&db,true,||at));assert_eq!(w.published_generation,Some(1));assert_eq!(w.generation,2);assert!(w.job.is_some());assert!(!w.refresh_pending);assert!(matches!(w.state(LoadState::Complete,0,true,1).0,LoadState::Partial(_)));
    let cancel=w.job.as_ref().unwrap().2.clone();drop(w);assert!(cancel.is_cancelled());
}
#[test]
fn expiry_during_next_job_preserves_its_ownership_and_latest_status_generation() {
    let db=db();let mut w=Worker::default();let at=Instant::now();publish(&mut w,&db,report(&[(1,1)],false,false),at);publish(&mut w,&db,report(&[(2,2)],true,false),at+Duration::from_secs(1));
    let(tx,rx)=mpsc::sync_channel(1);w.generation+=1;w.job=Some((rx,std::thread::spawn(||{}),Cancel::default()));assert!(w.tick_with_clock(&db,false,||at+MAX_SNAPSHOT_AGE));assert!(w.job.is_some());assert_eq!(w.published_generation,Some(2));assert_eq!(w.generation,3);assert_eq!(w.diagnostics_generation,2);assert!(matches!(w.state(LoadState::Complete,0,true,1).0,LoadState::Partial(ref reason) if reason=="PROGRAM_CATALOG_LOADING"));
    let generations:Vec<String>=db.prepare("SELECT DISTINCT generation FROM program_diagnostic").unwrap().query_map([],|r|r.get(0)).unwrap().map(Result::unwrap).collect();assert_eq!(generations,vec!["2"]);drop(tx);
}
#[test]
fn diagnostics_budget_can_hold_full_report_and_snapshot_status() {
    let db=db();let mut w=Worker::default();let at=Instant::now();publish(&mut w,&db,report(&[(1,1)],false,false),at);
    let mut r=report(&[],true,false);while r.issues.len()<16{r.issue("synthetic issue");}r.notes=vec!["synthetic note".into();16];publish(&mut w,&db,r,at+Duration::from_secs(1));
    assert_eq!(w.diagnostics.len(),33);assert!(has_kind(&w,"snapshot_retained"));assert!(!has_kind(&w,"publication_failed"));assert_eq!(db.query_row("SELECT COUNT(*) FROM program_diagnostic",[],|r|r.get::<_,usize>(0)).unwrap(),33);
}
#[test]
fn published_age_is_captured_after_successful_transaction_not_receive_time() {
    let db=db();let mut w=Worker::default();let start=Instant::now();enqueue(&mut w,report(&[(1,1)],false,false),false);
    let steps=std::cell::Cell::new(0u64);assert!(w.tick_with_clock(&db,false,||{let n=steps.get();steps.set(n+1);start+Duration::from_secs(n)}));assert!(w.published_at.unwrap()>w.last.unwrap());
}

#[test]
fn successful_new_report_clears_pending_before_old_snapshot_can_expire() {
    let db=db();let mut w=Worker::default();let at=Instant::now();publish(&mut w,&db,report(&[(1,1)],false,false),at);
    publish(&mut w,&db,report(&[(2,2)],true,false),at+Duration::from_secs(1));assert!(w.pending_incomplete.is_some());
    publish(&mut w,&db,report(&[(3,3)],false,false),at+Duration::from_secs(2));assert!(w.pending_incomplete.is_none());assert_eq!(w.published_generation,Some(3));
    assert!(!w.tick_with_clock(&db,false,||at+MAX_SNAPSHOT_AGE+Duration::from_secs(10)));assert_eq!(rows(&db).iter().map(|v|v.1).collect::<Vec<_>>(),vec![3]);assert!(matches!(w.state(LoadState::Complete,0,true,1).0,LoadState::Complete));
}
#[test]
fn dropping_worker_with_pending_report_cancels_its_job_without_late_publication() {
    let db=db();let mut w=Worker::default();let at=Instant::now();publish(&mut w,&db,report(&[(1,1)],false,false),at);let old=rows(&db);publish(&mut w,&db,report(&[(2,2)],true,false),at+Duration::from_secs(1));
    let(tx,rx)=mpsc::sync_channel(1);let cancel=Cancel::default();w.job=Some((rx,std::thread::spawn(||{}),cancel.clone()));drop(w);assert!(cancel.is_cancelled());assert_eq!(rows(&db),old);drop(tx);
}

#[test]
fn snapshot_reasons_do_not_mask_file_errors_but_apps_ignore_unrelated_roots() {
    let db=db();let mut w=Worker::default();let at=Instant::now();publish(&mut w,&db,report(&[(1,1)],false,false),at);publish(&mut w,&db,report(&[(2,2)],true,false),at+Duration::from_secs(1));
    for expected in ["PROGRAM_CATALOG_RETAINED","PROGRAM_CATALOG_EXPIRED_PARTIAL"] {
        if expected=="PROGRAM_CATALOG_EXPIRED_PARTIAL" {assert!(w.tick_with_clock(&db,false,||at+MAX_SNAPSHOT_AGE));}
        assert!(matches!(w.state(LoadState::Complete,7,false,1).0,LoadState::Partial(ref reason) if reason==expected));
        for error in [LoadState::Failed("FILE_SCAN_FAILED".into()),LoadState::Partial("FILE_SCAN_INCOMPLETE".into())] {let got=w.state(error.clone(),7,false,1);assert_eq!(got.0,error);assert_eq!(got.1,7+w.issues);}
        assert!(matches!(w.state(LoadState::Failed("FILE_SCAN_FAILED".into()),0,true,1).0,LoadState::Partial(ref reason) if reason==expected));
    }
}

#[test]
fn failed_complete_publication_preserves_pending_age_and_retained_notice_until_commit() {
    let db=db();let mut w=Worker::default();let at=Instant::now();
    publish(&mut w,&db,report(&[(1,1)],false,false),at);let old=rows(&db);
    publish(&mut w,&db,report(&[(2,2)],true,false),at+Duration::from_secs(1));
    db.execute_batch("CREATE TEMP TRIGGER reject_complete BEFORE INSERT ON program_entry BEGIN SELECT RAISE(ABORT,'synthetic SQL failure'); END;").unwrap();
    publish(&mut w,&db,report(&[(3,3)],false,false),at+MAX_SNAPSHOT_AGE);
    assert_eq!(rows(&db),old);assert_eq!(w.published_at,Some(at));assert_eq!(w.published_generation,Some(1));
    assert_eq!(w.pending_incomplete.as_ref().unwrap().0,2);assert_eq!(w.snapshot_notice,Some("PROGRAM_CATALOG_RETAINED"));
    assert!(has_kind(&w,"publication_failed"));assert!(has_kind(&w,"snapshot_retained"));assert!(!has_kind(&w,"snapshot_expired_partial_replacement"));
    assert!(!w.tick_with_clock(&db,false,||at+MAX_SNAPSHOT_AGE+Duration::from_secs(1)));
    db.execute_batch("DROP TRIGGER reject_complete;").unwrap();
    assert!(w.tick_with_clock(&db,false,||at+MAX_SNAPSHOT_AGE+REFRESH_INTERVAL));
    assert_eq!(rows(&db).iter().map(|v|v.1).collect::<Vec<_>>(),vec![2]);assert_eq!(w.published_generation,Some(2));partial(&w);
}
#[test]
fn empty_unfinished_complete_empty_and_no_snapshot_remain_distinct() {
    let db=db();let mut w=Worker::default();let at=Instant::now();
    assert!(!w.ready);assert!(w.published_at.is_none());
    assert!(matches!(w.state(LoadState::Empty,0,true,0).0,LoadState::Partial(ref s) if s=="PROGRAM_CATALOG_LOADING"));
    publish(&mut w,&db,report(&[],true,false),at);
    assert!(w.ready);assert!(rows(&db).is_empty());assert_eq!(w.published_at,Some(at));partial(&w);
    publish(&mut w,&db,report(&[],false,false),at+Duration::from_secs(1));
    assert!(rows(&db).is_empty());assert!(matches!(w.state(LoadState::Empty,0,true,0).0,LoadState::Empty));assert!(w.pending_incomplete.is_none());assert!(w.snapshot_notice.is_none());
    publish(&mut w,&db,report(&[(1,1)],false,false),at+Duration::from_secs(2));
    publish(&mut w,&db,report(&[],true,false),at+Duration::from_secs(3));
    assert_eq!(rows(&db).len(),1);assert!(w.pending_incomplete.is_some());partial(&w);
    publish(&mut w,&db,report(&[],false,false),at+Duration::from_secs(4));
    assert!(rows(&db).is_empty());assert!(w.pending_incomplete.is_none());assert!(matches!(w.state(LoadState::Empty,0,true,0).0,LoadState::Empty));
}

#[test]
fn diagnostic_save_failure_preserves_committed_rows_and_in_memory_errors_until_recovery() {
    let db=db();let mut w=Worker::default();let at=Instant::now();
    publish(&mut w,&db,report(&[(1,1)],false,true),at);
    db.execute_batch("CREATE TEMP TRIGGER reject_diagnostic BEFORE INSERT ON program_diagnostic BEGIN SELECT RAISE(ABORT,'synthetic diagnostic save failure'); END;").unwrap();
    publish(&mut w,&db,report(&[(2,2)],false,true),at+Duration::from_secs(1));
    assert_eq!(rows(&db).iter().map(|v|v.1).collect::<Vec<_>>(),vec![2]);
    assert_eq!(w.published_generation,Some(2));assert_eq!(w.published_at,Some(at+Duration::from_secs(1)));assert_eq!(w.diagnostics_generation,2);
    assert!(w.diagnostics.iter().any(|(severity,detail)|severity=="issue" && detail=="Synthetic per-entry invalid_quotes"));
    assert!(w.diagnostics.iter().any(|(_,detail)|serde_json::from_str::<serde_json::Value>(detail).ok().is_some_and(|v|v.get("stage").and_then(|v|v.as_str())==Some("diagnostic_publish") && v.get("kind").and_then(|v|v.as_str())==Some("publication_failed"))));partial(&w);
    assert_eq!(db.query_row("SELECT DISTINCT generation FROM program_diagnostic",[],|r|r.get::<_,String>(0)).unwrap(),"1");
    db.execute_batch("DROP TRIGGER reject_diagnostic;").unwrap();
    publish(&mut w,&db,report(&[(3,3)],false,false),at+Duration::from_secs(2));
    assert_eq!(rows(&db).iter().map(|v|v.1).collect::<Vec<_>>(),vec![3]);assert_eq!(w.published_generation,Some(3));assert_eq!(w.published_at,Some(at+Duration::from_secs(2)));
    assert!(w.diagnostics.is_empty());assert_eq!(w.issues,0);assert_eq!(db.query_row("SELECT COUNT(*) FROM program_diagnostic",[],|r|r.get::<_,usize>(0)).unwrap(),0);assert!(matches!(w.state(LoadState::Complete,0,true,1).0,LoadState::Complete));
}
