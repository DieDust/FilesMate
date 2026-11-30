//! R16 actual normal scanner + guarded Publisher + Actor tests.
//! Permission failures are deterministic owned-fixture seams, not ACL edits.
use super::*;
use crate::compact_ordinary_observation::{DeniedChild,Fault};
fn blocked(f:&Fixture)->DeniedChild{
    let p=f.root.path.join("blocked");std::fs::create_dir(&p).unwrap();std::fs::write(p.join("unseen.txt"),b"private fixture").unwrap();
    DeniedChild::new(&f.root.path,&p)
}
fn query(actor:&mut Actor,f:&Fixture)->CandidatePage{let q=request(&ViewOptions::default(),Scope::Subtree,&f.root.path).unwrap();actor.query(&q).unwrap()}
fn terminal(actor:&mut Actor)->Scan{
    let deadline=Instant::now()+Duration::from_secs(20);
    loop{
        assert!(Instant::now()<deadline,"no real scanner terminal");actor.release_and_resume();actor.maintenance_tick();
        while let Some(e)=actor.session.try_scan().unwrap(){if matches!(&e,Scan::End{..}|Scan::ObservedEnd{..}){return e}actor.accept(e)}
        thread::sleep(Duration::from_millis(1));
    }
}
fn observed(actor:&mut Actor)->Scan{let e=terminal(actor);assert!(matches!(&e,Scan::ObservedEnd{issues:1,..}));e}
fn has_observed(actor:&mut Actor)->bool{
    let cap=actor.session.capability().unwrap();actor.session.with_source(&cap,|s,_|Ok(s.publisher.has_observed_for_test())).unwrap()
}
fn released_has_snapshot(actor:&mut Actor)->bool{
    let until=Instant::now()+Duration::from_secs(20);
    loop{
        assert!(Instant::now()<until,"source release did not finish");
        if let Some(receipt)=actor.session.poll_release().unwrap(){
            let Released::Fresh(receipt)=receipt.unwrap() else { panic!("fresh fixture returned registered release state") };
            let mut store=OwnedStore::recover(receipt,actor.disk).unwrap();
            let readable=store.observed_token(1).unwrap().is_some()||store.durable_state(1).unwrap().published.is_some();store.close_with_receipt().unwrap();return readable
        }
        thread::sleep(Duration::from_millis(1));
    }
}
#[test]
fn observed_actor_real_scan_first_partial_has_paged_observed_rows(){
    let f=Fixture::new("r16-pages");for i in 0..260{f.write(&format!("row-{i:03}.txt"))}let _deny=blocked(&f);
    let client=f.client();let (_tx,rx)=search(&client,&f.root,0,RESPONSE_QUEUE);let v=view(&rx,|s|matches!(s,LoadState::Partial(_)));
    assert_eq!((v.total,v.rows,v.issues),(261,200,1));let a=page(&client,&rx,v.revision,0);
    // Preserve the existing 200-row UI window; next window uses query_offset.
    let (_tx2,rx2)=search(&client,&f.root,200,RESPONSE_QUEUE);let v2=view(&rx2,|s|matches!(s,LoadState::Partial(_)));
    assert_eq!((v2.total,v2.rows),(261,61));let b=page(&client,&rx2,v2.revision,0);
    assert_eq!((a.len(),b.len()),(200,61));assert_eq!(a[0].entry.name,"blocked");assert_eq!(b.last().unwrap().entry.name,"row-259.txt");
    assert!(a.iter().chain(&b).all(|r|r.entry.name!="unseen.txt"));assert_eq!(status(&client).roots[0].entries,261);
    println!("R16_OBSERVED real_scan=true child_read_dir=PermissionDenied_seam observed_total=261 complete=false");
}
#[test]
fn observed_actor_zero_rows_with_issues_is_partial_not_empty(){
    let f=Fixture::new("r16-zero");f.write("unreadable.txt");let _deny=Fault::new(&f.root.path,&f.root.path.join("unreadable.txt"),1);
    let mut a=Actor::open(f.options(),None).unwrap();let e=observed(&mut a);a.accept(e);
    assert!(matches!(a.state,LoadState::Partial(_)));assert!(has_observed(&mut a));assert_eq!(query(&mut a,&f).total,0);
}
#[test]
fn observed_actor_replacement_then_complete_clears_observation(){
    let f=Fixture::new("r16-replace");f.write("a.txt");let deny=blocked(&f);let mut a=Actor::open(f.options(),None).unwrap();let e=observed(&mut a);a.accept(e);assert_eq!(query(&mut a,&f).total,2);
    f.write("b.txt");a.invalidate(true);let e=observed(&mut a);a.accept(e);assert_eq!(query(&mut a,&f).total,3);assert!(has_observed(&mut a));
    drop(deny);a.invalidate(true);pump(&mut a,|a|matches!(a.state,LoadState::Complete));assert_eq!(query(&mut a,&f).total,4);assert!(!has_observed(&mut a));
}
#[test]
fn observed_actor_complete_is_preferred_to_later_partial(){
    let f=Fixture::new("r16-priority");f.write("old.txt");let mut a=Actor::open(f.options(),None).unwrap();pump(&mut a,|a|matches!(a.state,LoadState::Complete));
    let _deny=blocked(&f);f.write("new.txt");a.invalidate(true);let e=observed(&mut a);a.accept(e);assert!(matches!(a.state,LoadState::Partial(_)));
    let p=query(&mut a,&f);assert_eq!(p.total,1);assert_eq!(p.entries[0].name,"old.txt");assert!(!has_observed(&mut a));
}
#[test]
fn observed_actor_plain_partial_cannot_consume_real_producer_proof(){
    let f=Fixture::new("r16-forged-end");f.write("a.txt");let _deny=blocked(&f);let mut a=Actor::open(f.options(),None).unwrap();let e=observed(&mut a);
    a.accept(Scan::End{root:f.root.path.clone(),epoch:a.epoch,state:LoadState::Partial("forged ordinary state".into()),issues:1});
    assert!(!has_observed(&mut a));a.accept(e);assert!(!has_observed(&mut a));assert_eq!(query(&mut a,&f).total,0);
}
#[test]
fn observed_actor_cancelled_or_old_epoch_terminal_cannot_seal(){
    let f=Fixture::new("r16-cancel");let _deny=blocked(&f);let mut a=Actor::open(f.options(),None).unwrap();let e=observed(&mut a);
    let cap=a.session.capability().unwrap();a.session.with_source(&cap,|s,_|{s.publisher.cancel().unwrap().cancel();Ok(())}).unwrap();a.accept(e);
    assert!(matches!(a.state,LoadState::Cancelled));assert!(!has_observed(&mut a));assert_eq!(query(&mut a,&f).total,0);
    a.invalidate(true);let e=observed(&mut a);let Scan::ObservedEnd{root,epoch,issues,proof}=e else{unreachable!()};
    a.accept(Scan::ObservedEnd{root,epoch:epoch-1,issues,proof});assert!(!has_observed(&mut a));
}
#[test]
fn observed_actor_root_iterator_abort_has_no_exhaustion_proof(){
    let f=Fixture::new("r16-root-abort");f.write("a.txt");let _fault=Fault::new(&f.root.path,&f.root.path,2);let mut a=Actor::open(f.options(),None).unwrap();
    let e=terminal(&mut a);assert!(matches!(&e,Scan::End{state:LoadState::Partial(_),..}));a.accept(e);assert!(!has_observed(&mut a));assert_eq!(query(&mut a,&f).total,0);
}
#[test]
fn observed_actor_final_queued_normal_change_downgrades_seal(){
    let f=Fixture::new("r16-queue");let _deny=blocked(&f);let mut a=Actor::open(f.options(),None).unwrap();let e=observed(&mut a);
    let tx=a.watch_tx.clone();let path=f.root.path.join("changed.txt");let cap=a.session.capability().unwrap();
    a.session.with_source(&cap,|s,_|{s.publisher.set_before_publish(Box::new(move||{tx.send(Ok(notify::Event::new(notify::EventKind::Modify(notify::event::ModifyKind::Any)).add_path(path))).unwrap()}));Ok(())}).unwrap();
    a.accept(e);assert!(!a.session.release_requested());assert!(a.requested.is_some());
    assert!(matches!(a.state,LoadState::Partial(_)));assert!(has_observed(&mut a));
    assert_eq!(a.issues,2); // one real child read issue, plus one change condition.
}
#[test]
fn observed_actor_final_cache_cancel_prevents_seal(){
    let f=Fixture::new("r16-cache-cancel");let _deny=blocked(&f);let mut a=Actor::open(f.options(),None).unwrap();let e=observed(&mut a);let cap=a.session.capability().unwrap();
    a.session.with_source(&cap,|s,_|{let cancel=s.cache_guard.cancel.clone();s.publisher.set_before_publish(Box::new(move||cancel.cancel()));Ok(())}).unwrap();
    a.accept(e);assert!(a.session.release_requested());
    assert!(!released_has_snapshot(&mut a));
}

#[test]
fn observed_actor_complete_terminal_also_rechecks_final_queue(){
    let f=Fixture::new("r16-complete-queue");f.write("a.txt");let mut a=Actor::open(f.options(),None).unwrap();let e=terminal(&mut a);
    assert!(matches!(&e,Scan::ObservedEnd{issues:0,..}));let tx=a.watch_tx.clone();let cap=a.session.capability().unwrap();
    a.session.with_source(&cap,|s,_|{s.publisher.set_before_publish(Box::new(move||{tx.send(Err(notify::Error::generic("R16 queued native loss"))).unwrap()}));Ok(())}).unwrap();
    a.accept(e);assert!(a.session.release_requested());assert_eq!(a.published_entries,0);assert!(!released_has_snapshot(&mut a));
}

fn empty_path_at_terminal(partial:bool){
    let f=Fixture::new(if partial{"r16-empty-partial"}else{"r16-empty-complete"});f.write("a.txt");
    let _deny=partial.then(||blocked(&f));let mut a=Actor::open(f.options(),None).unwrap();let e=terminal(&mut a);
    assert!(matches!(&e,Scan::ObservedEnd{issues,..} if *issues==usize::from(partial)));let tx=a.watch_tx.clone();let cap=a.session.capability().unwrap();
    a.session.with_source(&cap,|s,_|{s.publisher.set_before_publish(Box::new(move||{tx.send(Ok(notify::Event::new(notify::EventKind::Any))).unwrap()}));Ok(())}).unwrap();
    a.accept(e);assert!(a.session.release_requested());assert_eq!(a.published_entries,0);assert!(!released_has_snapshot(&mut a));
}
#[test]
fn observed_actor_empty_path_change_blocks_observed_terminal(){empty_path_at_terminal(true)}
#[test]
fn observed_actor_empty_path_change_blocks_complete_terminal(){empty_path_at_terminal(false)}
#[test]
fn observed_actor_failed_latch_rejects_late_typed_proof(){
    let f=Fixture::new("r16-failed");let _deny=blocked(&f);let mut a=Actor::open(f.options(),None).unwrap();let e=observed(&mut a);
    a.accept(Scan::End{root:f.root.path.clone(),epoch:a.epoch,state:LoadState::Failed("explicit root failure fixture".into()),issues:1});
    a.accept(e);assert!(matches!(a.state,LoadState::Failed(_)));assert!(!has_observed(&mut a));assert_eq!(query(&mut a,&f).total,0);
    a.command(Command::NotificationGap);assert!(matches!(a.state,LoadState::Failed(_)));assert!(a.requested.is_none());
}

#[path="compact_runtime_convergence_tests.rs"]
mod convergence_tests;

#[test]
fn scan_progress_real_batches_precede_publication_and_ignore_stale_events(){
    let f=Fixture::new("progress-batches");for i in 0..260{f.write(&format!("row-{i:03}.txt"));}
    let mut a=Actor::open(f.options(),None).unwrap();
    let end=terminal(&mut a); // Real scanner, every accepted Batch, EOF not yet published.
    let before=a.status_with_sample(0,false).roots.remove(0);
    assert_eq!(before.entries,0);assert!(matches!(before.state,LoadState::Loading));
    let progress=before.scan_progress.unwrap();assert_eq!(progress.accepted_entries,260);assert!(progress.last_progress_unix_ms.is_some());
    let entry=fm_platform_windows::inspect(&f.root.path.join("row-000.txt")).unwrap();
    a.accept(Scan::Batch{root:f.root.path.clone(),epoch:a.epoch-1,entries:vec![entry]});
    assert_eq!(a.scan_progress.as_ref(),Some(&progress));
    for _ in 0..10 {assert_eq!(a.status_with_sample(0,false).roots[0].scan_progress.as_ref(),Some(&progress));}
    a.accept(end);assert_eq!(a.published_entries,260);assert_eq!(a.scan_progress.as_ref(),Some(&progress));
}
#[test]
fn scan_progress_partial_retains_accepted_count_not_completeness(){
    let f=Fixture::new("progress-partial");f.write("visible.txt");let _deny=blocked(&f);
    let mut a=Actor::open(f.options(),None).unwrap();let end=observed(&mut a);
    let p=a.scan_progress.clone().unwrap();assert_eq!(p.accepted_entries,2);assert_eq!(a.published_entries,0);
    a.accept(end);assert!(matches!(a.state,LoadState::Partial(_)));assert_eq!(a.scan_progress,Some(p));
    assert_eq!(a.published_entries,2); // observed searchable rows remain explicitly Partial.
}
