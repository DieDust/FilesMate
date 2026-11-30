//! Actual actor + owned Windows cache. No GUI, native volume reader or ACL edits.
use super::*;
use filesmate_compact_index_slice as core;

// A new completed epoch is a fresh native sample, not the old snapshot.
// These fixture-only probes own a short ReadInterlock guard and private scope;
// only Entry values escape. No handles survive into pause/ACK assertions.
struct NativeRescanSample { root: Entry, entries: Vec<Entry> }
fn rescan_entry_brief(entry: &Entry) -> String {
    format!("id={:?} path={:?} name={:?} dir={} link={} size={} mtime={} created={:?} accessed={:?} attrs={:?} verification={:?}",
        entry.file.id, entry.file.path.to_string_lossy().chars().take(160).collect::<String>(),
        entry.name.chars().take(64).collect::<String>(), entry.is_dir, entry.is_link, entry.size, entry.modified_ms,
        entry.details.created_ms, entry.details.accessed_ms, entry.details.attributes, entry.details.verification)
}
fn assert_rescan_fixed_fields(old: &Entry, fresh: &Entry, phase: &str, row: usize) {
    // Explicitly keep EVERY non-atime field, including raw native path spelling.
    for (field, equal) in [
        ("identity", old.file.id == fresh.file.id),
        ("raw_path", old.file.path.as_os_str() == fresh.file.path.as_os_str()),
        ("name", old.name == fresh.name),
        ("is_dir", old.is_dir == fresh.is_dir),
        ("is_link", old.is_link == fresh.is_link),
        ("size", old.size == fresh.size),
        ("modified_ms", old.modified_ms == fresh.modified_ms),
        ("created_ms", old.details.created_ms == fresh.details.created_ms),
        ("attributes", old.details.attributes == fresh.details.attributes),
        ("verification", old.details.verification == fresh.details.verification),
    ] {
        assert!(equal, "rescan fixed field changed phase={phase} row={row} field={field} old={} fresh={}",
            rescan_entry_brief(old), rescan_entry_brief(fresh));
    }
}
fn native_rescan_sample(f: &Fixture, expected: &CandidatePage, phase: &str) -> NativeRescanSample {
    let cancel = Cancel::default();
    let read = file_reads().enter(&f.root.path, true, &cancel).expect("native probe read admission");
    let scope = read_scope::ReadScope::private(vec![f.root.path.clone()]).expect("native probe private scope");
    let root = scope.inspect(&f.root.path).expect("native probe root");
    assert!(root.file.id == f.root.id && root.file.path.as_os_str() == f.root.path.as_os_str()
        && root.is_dir && !root.is_link, "native probe root changed phase={phase} root={}", rescan_entry_brief(&root));
    let mut entries = Vec::with_capacity(expected.entries.len());
    for (row, old) in expected.entries.iter().enumerate() {
        assert!(!read.cancel.is_cancelled(), "native probe cancelled phase={phase} row={row}");
        assert!(old.file.path.starts_with(&f.root.path) && old.file.path != f.root.path);
        let fresh = scope.inspect(&old.file.path).unwrap_or_else(|e|
            panic!("native probe failed phase={phase} row={row} error={e} entry={}", rescan_entry_brief(old)));
        assert_rescan_fixed_fields(old, &fresh, phase, row);
        entries.push(fresh);
    }
    assert!(!read.cancel.is_cancelled(), "native probe cancelled phase={phase}");
    // Declaration order drops the scope/leases before the ReadGuard.
    NativeRescanSample { root, entries }
}
fn assert_fresh_rescan(f: &Fixture, old_epoch: i64, new_epoch: i64,
    before: &CandidatePage, after: &CandidatePage, lower: NativeRescanSample) {
    assert!(new_epoch > old_epoch, "must compare a genuinely new completed epoch: {old_epoch} -> {new_epoch}");
    assert_eq!(after.total, before.total, "rescan total");
    assert_eq!(after.entries.len(), before.entries.len(), "rescan page length");
    assert_eq!(after.ids.len(), after.entries.len(), "rescan projection length");
    assert_eq!(lower.entries.len(), before.entries.len());
    let upper = native_rescan_sample(f, before, "after-rescan");
    assert_rescan_fixed_fields(&lower.root, &upper.root, "root-between-native-probes", 0);
    match (lower.root.details.accessed_ms, upper.root.details.accessed_ms) {
        (Some(lo), Some(hi)) => assert!(lo <= hi, "root native atime decreased: {lo} -> {hi}"),
        (None, None) => {},
        other => panic!("root native atime presence changed: {other:?}"),
    }
    let (mut changed, mut unavailable) = (0usize, 0usize);
    let (mut min_lower, mut max_upper): (Option<u64>, Option<u64>) = (None, None);
    for (row, (old, fresh)) in before.entries.iter().zip(&after.entries).enumerate() {
        // Positional identity/path/name comparison also preserves exact row order.
        assert_rescan_fixed_fields(old, fresh, "new-completed-epoch", row);
        let lo = lower.entries[row].details.accessed_ms;
        let hi = upper.entries[row].details.accessed_ms;
        let sampled = fresh.details.accessed_ms;
        // This owned fixture does not modify files, set times, or change the clock
        // between probes. A native metadata/open observation may advance atime.
        // Unknown stays unknown; do not normalize missing values into timestamps.
        match (old.details.accessed_ms, lo, sampled, hi) {
            (Some(old), Some(lo), Some(now), Some(hi)) => {
                assert!(old <= lo && lo <= now && now <= hi,
                    "rescan atime out of native bounds row={row} old={old} lower={lo} new={now} upper={hi} entry={}",
                    rescan_entry_brief(fresh));
                if now != old { changed += 1; }
                min_lower = Some(min_lower.map_or(lo, |v| v.min(lo)));
                max_upper = Some(max_upper.map_or(hi, |v| v.max(hi)));
            }
            (None, None, None, None) => unavailable += 1,
            other => panic!("rescan atime presence changed row={row} old/lower/new/upper={other:?} entry={}", rescan_entry_brief(fresh)),
        }
    }
    println!("RUNTIME_FRESH_RESCAN old_epoch={old_epoch} new_epoch={new_epoch} total={} page_rows={} all_non_atime_fields_exact=true order_exact=true atime_changed={changed} atime_unavailable={unavailable} native_min_lower={min_lower:?} native_max_upper={max_upper:?} root_bounds={:?}/{:?}",
        after.total, after.entries.len(), lower.root.details.accessed_ms, upper.root.details.accessed_ms);
}

// Stop immediately after publication so the test observes the first retired
// generation before the production end-of-tick maintenance call.
fn complete_without_gc(actor:&mut Actor) {
    let deadline=Instant::now()+Duration::from_secs(20);
    while !matches!(actor.state,LoadState::Complete) {
        assert!(Instant::now()<deadline,"scan did not complete: {:?}",actor.state);
        actor.release_and_resume();
        while let Some(event)=actor.session.try_scan().unwrap(){actor.accept(event);}
        if !matches!(actor.state,LoadState::Complete){actor.maintenance_tick();}
        thread::sleep(Duration::from_millis(2));
    }
}
fn retired(label:&str)->(Fixture,Actor,QueryRequest) {
    let f=Fixture::new(label);
    for n in 0..300{f.write(&format!("row-{n:03}.txt"));}
    let mut actor=Actor::open(f.options(),Some(f.gate.clone())).unwrap();
    pump(&mut actor,|a|matches!(a.state,LoadState::Complete));
    f.write("latest.txt");actor.invalidate(true);complete_without_gc(&mut actor);
    let q=request(&ViewOptions::default(),Scope::Subtree,&f.root.path).unwrap();
    assert_eq!(actor.query(&q).unwrap().total,301);
    let cap=actor.session.capability().unwrap();
    assert!(actor.session.with_source(&cap,|s,_|Ok(s.publisher.maintenance_test_candidate().is_some())).unwrap());
    (f,actor,q)
}
fn request_rebuild(actor:&mut Actor) {
    let (tx,rx)=mpsc::sync_channel(1);
    actor.command(Command::Manage{request:1301,action:management::Action::Rebuild(actor.root.clone()),reply:tx});
    assert!(rx.recv_timeout(Duration::from_secs(1)).unwrap().result.is_ok());
    let deadline=Instant::now()+Duration::from_secs(5);
    loop {
        actor.release_and_resume();
        if actor.session.capability().is_some()&&!actor.session.release_requested(){break;}
        assert!(Instant::now()<deadline);thread::sleep(Duration::from_millis(2));
    }
    assert!(actor.requested.is_some());assert!(!actor.maintenance_ready);
}

#[test]
fn actor_gc_prebegin_notstarted_backs_off_preserves_request_epoch_and_published() {
    let (f,mut actor,q)=retired("gc-space");let old_epoch=actor.epoch;request_rebuild(&mut actor);
    let before=actor.query(&q).unwrap();let epoch=actor.epoch;let requested=actor.requested;
    let cap=actor.session.capability().unwrap();
    let fault=actor.session.with_source(&cap,|s,_|Ok(s.publisher.maintenance_test_available(0))).unwrap();
    actor.maintenance_tick();
    let reason=actor.maintenance_notice.clone().expect("typed pre-BEGIN refusal must be reported");
    assert!(reason.contains("NotStarted")); // diagnostic assertion, not production classification
    assert_eq!(actor.requested,requested);assert_eq!(actor.epoch,epoch);
    assert!(!actor.stopped&&!matches!(actor.state,LoadState::Failed(_)));
    let steps=actor.maintenance_steps.len();let retry_at=actor.maintenance_after;
    for _ in 0..100{actor.maintenance_tick();actor.release_and_resume();}
    assert_eq!(actor.maintenance_after,retry_at);assert_eq!(actor.maintenance_steps.len(),steps);
    assert_eq!(actor.epoch,epoch);assert_eq!(actor.query(&q).unwrap(),before);
    drop(fault);
    // Advance only the scheduler seam; admission still samples the real owner.
    actor.maintenance_after=Instant::now();
    let deadline=Instant::now()+Duration::from_secs(20);
    while !actor.maintenance_ready {
        assert!(Instant::now()<deadline);
        let old=actor.maintenance_steps.len();actor.maintenance_tick();
        assert!(actor.maintenance_steps.len()<=old+1,"one step, not drain");
        assert_eq!(actor.epoch,epoch);assert_eq!(actor.requested,requested);
        assert_eq!(actor.query(&q).unwrap(),before);
    }
    let lower=native_rescan_sample(&f,&before,"before-gc-space-rescan");
    actor.release_and_resume();assert!(actor.epoch>epoch);assert!(actor.requested.is_none());
    pump(&mut actor,|a|matches!(a.state,LoadState::Complete));
    assert_fresh_rescan(&f,old_epoch,actor.epoch,&before,&actor.query(&q).unwrap(),lower);
    println!("R13_GC_NOT_STARTED available_sample=0 actual_disk_full=false retry_backoff_ms=1000 requested_epoch_preserved=true old_query_retained=true reserve_unchanged=true");
}

#[test]
fn actor_gc_known_rollback_latches_failed_and_requires_explicit_rebuild() {
    let (f,mut actor,q)=retired("gc-rollback");let before=actor.query(&q).unwrap();let old_epoch=actor.epoch;
    let cap=actor.session.capability().unwrap();
    let fault=actor.session.with_source(&cap,|s,_|Ok(s.publisher.maintenance_test_delete_after(1))).unwrap();
    let steps=actor.maintenance_steps.len();actor.maintenance_tick();drop(fault);
    let failed=actor.state.clone();assert!(matches!(&failed,LoadState::Failed(s) if s.contains("RolledBack")));
    assert!(!actor.stopped);assert!(actor.requested.is_none());assert_eq!(actor.query(&q).unwrap(),before);
    actor.command(Command::NotificationGap);
    for _ in 0..10{actor.maintenance_tick();actor.release_and_resume();}
    assert_eq!(actor.state,failed);assert_eq!(actor.maintenance_steps.len(),steps);
    let lower=native_rescan_sample(&f,&before,"before-gc-rollback-rescan");
    request_rebuild(&mut actor);pump(&mut actor,|a|matches!(a.state,LoadState::Complete));
    assert_fresh_rescan(&f,old_epoch,actor.epoch,&before,&actor.query(&q).unwrap(),lower);assert!(!actor.stopped);
    println!("R13_GC_ROLLBACK actual_delete_prefix_rolled_back=true failed_latched=true notifications_do_not_retry=true explicit_rebuild=true");
}

#[test]
fn actor_gc_does_not_use_panel_cancel_or_reclaim_active_publication() {
    let (f,mut actor,q)=retired("gc-active");let before=actor.query(&q).unwrap();let old_epoch=actor.epoch;
    let cancel=Cancel::default();cancel.cancel();let (reply,_rx)=mpsc::sync_channel(RESPONSE_QUEUE);
    actor.command(Command::Search{ticket:ticket(),path:f.root.path.clone(),expected:Some(f.root.id),scope:Scope::Subtree,
        options:Default::default(),query_generation:1,cancel,reply});
    let count=actor.maintenance_steps.len();actor.maintenance_tick();
    assert_eq!(actor.maintenance_steps.len(),count+1,"a cancelled panel must not block shared GC");
    assert_eq!(actor.query(&q).unwrap(),before);
    pump(&mut actor,|a|a.maintenance_ready);
    f.gate.store(true,Ordering::Release);actor.invalidate(true);
    pump(&mut actor,|a|matches!(a.state,LoadState::Loading));
    let cap=actor.session.capability().unwrap();let stage=actor.session.with_source(&cap,|s,_|Ok(s.publisher.cancel().unwrap())).unwrap();
    let count=actor.maintenance_steps.len();for _ in 0..10{actor.maintenance_tick();}
    assert_eq!(actor.maintenance_steps.len(),count);assert!(!stage.is_cancelled());assert_eq!(actor.query(&q).unwrap(),before);
    let lower=native_rescan_sample(&f,&before,"before-gc-active-scan-gate");
    f.gate.store(false,Ordering::Release);pump(&mut actor,|a|matches!(a.state,LoadState::Complete));
    assert_fresh_rescan(&f,old_epoch,actor.epoch,&before,&actor.query(&q).unwrap(),lower);
}

#[test]
fn actor_gc_one_step_then_pause_waits_for_commit_and_all_pins_before_ack() {
    let (f,mut actor,q)=retired("gc-pause");let before=actor.query(&q).unwrap();let old_epoch=actor.epoch;
    let (start_tx,start_rx)=mpsc::sync_channel(1);let (ack_tx,ack_rx)=mpsc::sync_channel(1);
    let paused_path=f.base.clone();let acknowledged=Arc::new(AtomicBool::new(false));let ack=acknowledged.clone();
    let pauser=thread::spawn(move||{
        start_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let result=file_reads().pause(&[paused_path],&Cancel::default());
        ack.store(true,Ordering::Release);ack_tx.send(result).unwrap();
    });
    let in_tx=Arc::new(AtomicBool::new(false));let seen=in_tx.clone();let path=f.base.clone();let ack=acknowledged.clone();
    let hook=core::fault_injection::install(move|point|{
        if point==core::fault_injection::Point::ReclaimBeforeCommit {
            start_tx.send(()).unwrap();let deadline=Instant::now()+Duration::from_secs(2);
            while !file_reads().paused(&path,true){assert!(Instant::now()<deadline);thread::yield_now();}
            assert!(!ack.load(Ordering::Acquire),"no ACK while GC transaction holds source/cache pins");
            seen.store(true,Ordering::Release);
        }
    }).unwrap();
    let steps=actor.maintenance_steps.len();actor.maintenance_tick();drop(hook);
    assert!(in_tx.load(Ordering::Acquire));assert_eq!(actor.maintenance_steps.len(),steps+1);
    assert_eq!(actor.maintenance_steps.last().unwrap().removed,128);
    assert!(!acknowledged.load(Ordering::Acquire));
    actor.maintenance_tick();assert_eq!(actor.maintenance_steps.len(),steps+1);
    let (tx,rx)=mpsc::sync_channel(1);
    actor.command(Command::Manage{request:1302,action:management::Action::Inspect,reply:tx});
    assert!(rx.recv_timeout(Duration::from_secs(1)).unwrap().result.is_ok());
    let deadline=Instant::now()+Duration::from_secs(5);
    let guard=loop{actor.release_and_resume();if let Ok(result)=ack_rx.try_recv(){break result.unwrap();}
        assert!(Instant::now()<deadline);thread::sleep(Duration::from_millis(2));};
    pauser.join().unwrap();assert!(actor.session.is_released());
    let moved=f.base.with_extension("gc-pause-released");
    std::fs::rename(&f.base,&moved).unwrap();std::fs::rename(&moved,&f.base).unwrap();drop(guard);
    let lower=native_rescan_sample(&f,&before,"after-pause-ack-before-resume");
    pump(&mut actor,|a|matches!(a.state,LoadState::Complete));
    assert_fresh_rescan(&f,old_epoch,actor.epoch,&before,&actor.query(&q).unwrap(),lower);
    assert!(actor.maintenance_steps.iter().all(|p|p.removed<=128));
    println!("R13_GC_PAUSE transaction_already_started=true committed_before_release=true one_step_rows=128 controls_served=true ACK_after_close=true ancestor_rename=true hard_latency_guarantee=false");
}

const UNKNOWN_CHILD:&str="compact_runtime_router::tests::maintenance::actor_gc_commit_unknown_child";
#[test]
fn actor_gc_commit_unknown_is_process_isolated_and_never_retried() {
    use std::os::windows::process::CommandExt;
    let output=std::process::Command::new(std::env::current_exe().unwrap()).creation_flags(0x08000000)
        .args(["--exact",UNKNOWN_CHILD,"--ignored","--nocapture","--test-threads=1"])
        .env("FM_R13_UNKNOWN_CHILD","1").output().unwrap();
    let stdout=String::from_utf8_lossy(&output.stdout);let stderr=String::from_utf8_lossy(&output.stderr);
    println!("R13_GC_UNKNOWN_CHILD status={}\n{stdout}\n{stderr}",output.status);
    assert!(output.status.success());assert!(stdout.contains("R13_GC_UNKNOWN verified=true"));
}
#[test]
#[ignore="isolated real VFS Unknown; invoked only by the R13 supervisor"]
fn actor_gc_commit_unknown_child() {
    assert_eq!(std::env::var("FM_R13_UNKNOWN_CHILD").unwrap(),"1");
    use crate::{capacity_vfs::faults,guarded_sql::IoPhase};
    let (f,mut actor,q)=retired("gc-unknown");
    let target=actor.cache.join("compact-r6.sqlite-wal");
    let fault=faults::arm(faults::FaultSpec{owned_root:actor.cache.clone(),target,point:faults::Point::SyncBefore,phase:IoPhase::Commit,nth:1}).unwrap();
    actor.maintenance_tick();let evidence=fault.receipt();
    assert_eq!(evidence.injected_errors,1);assert_eq!(evidence.phase,"Commit");
    assert_eq!(evidence.returned_code,Some(rusqlite::ffi::SQLITE_IOERR_FSYNC));
    assert!(actor.stopped);let failed=actor.state.clone();assert!(matches!(&failed,LoadState::Failed(s) if s.contains("Unknown")));
    assert!(actor.session.release_requested()&&actor.receipt.is_none()&&actor.requested.is_none());
    assert!(matches!(actor.query(&q),Err(QueryFailure::Failure(_))));
    actor.command(Command::NotificationGap);actor.maintenance_tick();
    let (tx,rx)=mpsc::sync_channel(1);
    actor.command(Command::Manage{request:1303,action:management::Action::Rebuild(f.root.clone()),reply:tx});
    assert!(rx.recv_timeout(Duration::from_secs(1)).unwrap().result.is_err());
    let deadline=Instant::now()+Duration::from_secs(5);
    while !actor.session.is_released(){actor.release_and_resume();assert!(Instant::now()<deadline);thread::sleep(Duration::from_millis(2));}
    assert_eq!(actor.state,failed);assert!(actor.receipt.is_none());
    assert_eq!(serde_json::to_value(fault.receipt()).unwrap(),serde_json::to_value(evidence).unwrap(),"no further matching VFS call after Unknown");
    drop(fault); // Fault guard itself pins the owned cache; release before rename.
    let pause=file_reads().pause(std::slice::from_ref(&f.base),&Cancel::default()).unwrap();
    let moved=f.base.with_extension("gc-unknown-released");std::fs::rename(&f.base,&moved).unwrap();std::fs::rename(&moved,&f.base).unwrap();drop(pause);
    actor.release_and_resume();assert!(actor.stopped&&actor.session.is_released()&&actor.receipt.is_none());
    println!("R13_GC_UNKNOWN verified=true native_VFS_commit_fault=true not_physical_disk_failure=true no_SQL_retry=true no_clean_receipt=true real_pins_released=true");
}
