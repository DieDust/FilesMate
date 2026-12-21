use super::*;
use std::fs;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

struct Sample { base: PathBuf }
impl Sample {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let base=std::env::temp_dir().join(format!("fm-p0-resolution-{}-{}",std::process::id(),NEXT.fetch_add(1,AtomicOrdering::Relaxed)));
        assert!(!base.exists());
        fs::create_dir_all(base.join("root")).unwrap();
        fs::write(base.join("root/a.txt"),b"sample").unwrap();
        Self{base}
    }
}
impl Drop for Sample { fn drop(&mut self) { assert_eq!(self.base.parent(),Some(std::env::temp_dir().as_path())); let _=fs::remove_dir_all(&self.base); } }
fn fixture(s:&Sample)->(Catalog,HashMap<u64,Panel>,Reads,RowId,Entry) {
    let mut c=Catalog::open(&s.base.join("catalog.sqlite")).unwrap();
    let root=c.open_panel(1,&s.base.join("root")).unwrap();
    c.scan(root,&Cancel::default()).unwrap();
    c.project(1,&ViewOptions::default(),None,0).unwrap();
    let row=c.page(1,0).unwrap().remove(0);
    let (reply,_)=mpsc::sync_channel(RESPONSE_QUEUE);
    let p=Panel {
        file_focus: None,
        published_branch_stamp: None,
        branch_projection: None,
        browse_ready: None,
        first_content_notified: false,
        disclosure:None,
        cache_epoch: 1,metadata:Default::default(),empty_check:None,scan_epoch:1,sort_waiting:false,
        ticket:Ticket{session:1,lane:Lane::Directory,generation:1},root,path:s.base.join("root"),reply,cancel:Cancel::default(),options:ViewOptions::default(),revision:1,selection_revision:0,memory_revision:0,refresh_revision:0,recent_pages:Default::default(),query_generation:0,anchor:None,index:0,dirty:false,page_preempt_spent:Arc::new(AtomicBool::new(false)),projection_dirty:false,projected_total:1,unknown:0,running:true,state:LoadState::Loading,issues:0,preview_changed:false,last_publish:Instant::now(),publish_urgent:false,pending:None,primary:None,dead:false,exhaustive:false,restore:None,task_error:None,inflight:HashMap::new(),reuse_expansion:false,first_structure:false,watch_recursive:false,presentation_visible:true,foreground_view_sent:false,has_cached_content:false,coalescing:false,publication_budget:Default::default(),last_scan_progress:Instant::now(),coverage:Default::default(),lease_coverage:Default::default(),provisional:None,provisional_active:false,provisional_publish_pending:false,provisional_watch_generation:None};
    let reads=Reads {browse_ready:None,alphabet:Default::default(),resolution:Default::default(),pool:IoPool::new(),opens:HashMap::new(),provisional_opens:HashMap::new(),waiting:Default::default(),lease:Arc::new(CacheLease::open(&s.base.join("cache")).unwrap()),cache:s.base.join("cache"),next_stage:0};
    (c,HashMap::from([(1,p)]),reads,row.id,row.entry)
}
#[test]
fn p0_metadata_completes_while_scan_revision_and_epoch_advance() {
    let s=Sample::new();let(mut c,mut panels,mut reads,row,expected)=fixture(&s);
    let task=Task::new(&panels[&1],vec![(row,expected.clone())],Purpose::Page(0));
    let mut exact=expected.clone();exact.size+=19;
    let p=panels.get_mut(&1).unwrap();p.revision+=3;p.scan_epoch+=4;
    reads.resolution.complete.push_back(Completion{task,outcome:Outcome::Resolved(Ok(vec![Ok(exact.clone())]))});
    pump(&mut c,&mut panels,&mut reads);
    assert_eq!(c.entry(row).unwrap().size,exact.size,"unrelated scan progress must not discard valid row metadata");
}
#[test]
fn p0_cancelled_read_cannot_publish_into_restarted_same_ticket() {
    let s=Sample::new();let(mut c,mut panels,mut reads,row,expected)=fixture(&s);
    let task=Task::new(&panels[&1],vec![(row,expected.clone())],Purpose::Page(0));
    let p=panels.get_mut(&1).unwrap();p.cancel.cancel();p.cancel=Cancel::default();
    let mut exact=expected.clone();exact.size+=19;
    reads.resolution.complete.push_back(Completion{task,outcome:Outcome::Resolved(Ok(vec![Ok(exact)]))});
    pump(&mut c,&mut panels,&mut reads);
    assert_eq!(c.entry(row).unwrap(),expected,"cancelled job remains cancelled even after panel token replacement");
}
#[test]
fn p0_navigation_generation_rejects_old_metadata() {
    let s=Sample::new();let(mut c,mut panels,mut reads,row,expected)=fixture(&s);
    let task=Task::new(&panels[&1],vec![(row,expected.clone())],Purpose::Page(0));
    panels.get_mut(&1).unwrap().ticket.generation+=1;
    let mut exact=expected.clone();exact.size+=19;
    reads.resolution.complete.push_back(Completion{task,outcome:Outcome::Resolved(Ok(vec![Ok(exact)]))});
    pump(&mut c,&mut panels,&mut reads);
    assert_eq!(c.entry(row).unwrap(),expected);
}
#[test]
fn p0_late_metadata_does_not_replace_newer_file_version() {
    let s=Sample::new();let(mut c,mut panels,mut reads,row,expected)=fixture(&s);
    let task=Task::new(&panels[&1],vec![(row,expected.clone())],Purpose::Page(0));
    let mut newer=expected.clone();newer.size+=29;newer.modified_ms+=10;
    c.apply_metadata(row,&expected,Ok(newer.clone())).unwrap();
    let mut stale=expected.clone();stale.size+=19;
    reads.resolution.complete.push_back(Completion{task,outcome:Outcome::Resolved(Ok(vec![Ok(stale)]))});
    pump(&mut c,&mut panels,&mut reads);
    assert_eq!(c.entry(row).unwrap(),newer);
}
#[test]
fn p0_passive_snapshot_preserves_terminal_metadata_for_same_file_version() {
    let s=Sample::new();let(mut c,panels,_reads,row,expected)=fixture(&s);
    c.apply_metadata(row,&expected,Err("supplemental access denied".into())).unwrap();
    let root=panels[&1].root;
    let stage=crate::catalog::prepare_scan_for_view(c.entry(root).unwrap(),s.base.join("passive.sqlite"),&Cancel::default(),true).unwrap();
    c.apply_scan(root,stage,&Cancel::default()).unwrap();
    let retained=c.entry(row).unwrap();
    assert!(matches!(retained.details.verification,EntryVerification::Failed(_)));
    assert_eq!(retained.size,expected.size);
    assert_eq!(c.metadata_status(1).unwrap().pending,0);
    assert!(c.page(1,0).unwrap().remove(0).available, "supplemental denial must retain the enumerated record");
    let stage=crate::catalog::prepare_scan_for_view(c.entry(root).unwrap(),s.base.join("second-passive.sqlite"),&Cancel::default(),true).unwrap();
    assert!(!c.apply_scan(root,stage,&Cancel::default()).unwrap(), "unchanged terminal failures must not churn the view revision");
    assert!(matches!(c.entry(row).unwrap().details.verification,EntryVerification::Failed(_)));
    assert_eq!(c.metadata_status(1).unwrap().pending,0);
    assert!(c.page(1,0).unwrap().remove(0).available);
    let report=c.diagnostics(1,root).unwrap();
    assert_eq!((report.files,report.folders,report.metadata.failed),(1,0,1));
    assert_eq!(report.problems[0].path,expected.file.path);
    assert_eq!(report.problems[0].reason,"supplemental access denied");
}
#[test]
fn p0_capture_remains_strict_during_scan_progress() {
    let s=Sample::new();let(mut c,mut panels,mut reads,row,expected)=fixture(&s);
    let(reply,rx)=mpsc::sync_channel(1);
    let task=Task::new(&panels[&1],vec![(row,expected.clone())],Purpose::Capture{request:77,reply});
    panels.get_mut(&1).unwrap().scan_epoch+=1;
    reads.resolution.complete.push_back(Completion{task,outcome:Outcome::Resolved(Ok(vec![Ok(expected)]))});
    pump(&mut c,&mut panels,&mut reads);
    assert!(matches!(rx.try_recv().unwrap(),DirectoryUpdate::Captured{result:Err(_),..}));
}

#[test]
fn confirmed_selection_survives_scan_progress_through_capture_completion() {
    let sample = Sample::new();
    let (mut catalog, mut panels, mut reads, row, entry) = fixture(&sample);
    catalog.select(1, SelectionCommand::One { row, toggle: false }).unwrap();
    let panel = panels.get_mut(&1).unwrap();
    panel.selection_revision = 7;
    let scope = CaptureScope::Selection { root: panel.root, selection_revision: 7 };
    let (reply, result) = mpsc::sync_channel(1);
    capture(&mut reads, panel, catalog.capture_entries(1, None).unwrap(), scope, 77, reply);

    // The actor can publish other files both before starting the native read
    // and while that read is in flight.
    panel.scan_epoch += 1;
    panel.revision += 1;
    let task = reads.resolution.queued.pop_front().unwrap();
    assert!(task.matches(panel));
    panel.scan_epoch += 1;
    panel.revision += 1;
    reads.resolution.complete.push_back(Completion {
        task, outcome: Outcome::Resolved(Ok(vec![Ok(entry.clone())])),
    });

    pump(&mut catalog, &mut panels, &mut reads);
    assert!(matches!(result.try_recv().unwrap(),
        DirectoryUpdate::Captured { request: 77, result: Ok(files), .. } if files == vec![entry.file]));
}

#[test]
fn selected_capture_rejects_replaced_file_versions_and_new_members() {
    for replace_member in [false, true] {
        let sample = Sample::new();
        fs::write(sample.base.join("root/b.txt"), b"unrelated").unwrap();
        let (mut catalog, mut panels, mut reads, row, entry) = fixture(&sample);
        catalog.select(1, SelectionCommand::One { row, toggle: false }).unwrap();
        let panel = panels.get_mut(&1).unwrap();
        let scope = CaptureScope::Selection { root: panel.root, selection_revision: panel.selection_revision };
        let (reply, result) = mpsc::sync_channel(1);
        capture(&mut reads, panel, catalog.capture_entries(1, None).unwrap(), scope, 78, reply);
        let task = reads.resolution.queued.pop_front().unwrap();
        if replace_member {
            let other = catalog.page(1, 0).unwrap().into_iter().find(|entry| entry.id != row).unwrap();
            catalog.select(1, SelectionCommand::One { row: other.id, toggle: false }).unwrap();
        } else {
            let mut newer = entry.clone();
            newer.size += 9;
            catalog.apply_metadata(row, &entry, Ok(newer)).unwrap();
        }
        panel.scan_epoch += 1;
        panel.revision += 1;
        reads.resolution.complete.push_back(Completion {
            task, outcome: Outcome::Resolved(Ok(vec![Ok(entry)])),
        });
        pump(&mut catalog, &mut panels, &mut reads);
        assert!(matches!(result.try_recv().unwrap(), DirectoryUpdate::Captured {
            request: 78, result: Err(error), ..
        } if error == "captured source selection changed; no partial operation"));
    }
}
#[test]
fn p0_native_metadata_finishes_during_membership_scan_and_selection() {
    let s=Sample::new();let(_,mut panels,mut reads,_,_)=fixture(&s);
    let mut c=Catalog::open(&s.base.join("fast.sqlite")).unwrap();
    let root=c.open_panel(1,&s.base.join("root")).unwrap();
    let scan=crate::catalog::prepare_scan_for_view(c.entry(root).unwrap(),s.base.join("initial.sqlite"),&Cancel::default(),true).unwrap();
    c.apply_scan(root,scan,&Cancel::default()).unwrap();
    c.project(1,&ViewOptions::default(),None,0).unwrap();
    let row=c.page(1,0).unwrap().remove(0);assert!(row.entry.details.verification.pending());
    panels.get_mut(&1).unwrap().root=root;
    let(started,gate)=crate::io_pool::block_test_root(row.entry.file.path.clone());
    struct Release(Arc<(std::sync::Mutex<bool>,std::sync::Condvar)>);
    impl Drop for Release {fn drop(&mut self){*self.0.0.lock().unwrap()=true;self.0.1.notify_all();}}
    let release=Release(gate);
    reads.resolution.queued.push_back(Task::new(&panels[&1],vec![(row.id,row.entry.clone())],Purpose::Page(0)));
    pump(&mut c,&mut panels,&mut reads);started.recv_timeout(Duration::from_secs(2)).unwrap();
    fs::write(s.base.join("root/b.txt"),b"new member").unwrap();
    let scan=crate::catalog::prepare_scan_for_view(c.entry(root).unwrap(),s.base.join("growing.sqlite"),&Cancel::default(),true).unwrap();
    c.apply_scan(root,scan,&Cancel::default()).unwrap();c.project(1,&ViewOptions::default(),None,0).unwrap();
    c.select(1,SelectionCommand::One{row:row.id,toggle:false}).unwrap();
    let p=panels.get_mut(&1).unwrap();p.scan_epoch+=1;p.revision+=1;p.selection_revision+=1;p.recent_pages.push_back(0);
    let snapshot=super::super::snapshot_pages(&c,p,None,&mut reads);
    assert_eq!(snapshot.len(),2);
    // A native parent record can already supply listing attributes. This is
    // not verification for file operations, and needs no passive child read.
    let (_, member) = snapshot.iter().find(|(_, row)| row.entry.name == "b.txt").unwrap();
    assert!(member.entry.details.verification.pending());
    let queued = |reads: &Reads| reads.resolution.queued.iter()
        .flat_map(|task| &task.entries).filter(|(id, _)| *id == member.id).count();
    assert_eq!(queued(&reads), usize::from(member.entry.details.attributes.is_none()));
    // Exercise the missing-attribute path even on NTFS. A second observation
    // of the same pending row must not schedule a duplicate read.
    let mut incomplete = member.clone();
    incomplete.entry.details.attributes = None;
    for _ in 0..2 {
        assert!(page(&mut reads, p, 0, std::slice::from_ref(&incomplete)));
        assert_eq!(queued(&reads), 1);
    }
    drop(release);
    let until=Instant::now()+Duration::from_secs(3);
    while Instant::now()<until && !c.entry(row.id).unwrap().details.verification.verified() {
        for done in reads.pool.drain(){ready(&mut reads,done);}
        pump(&mut c,&mut panels,&mut reads);std::thread::park_timeout(Duration::from_millis(5));
    }
    assert!(c.entry(row.id).unwrap().details.verification.verified());
    let page=c.page(1,0).unwrap();assert_eq!(page.len(),2);
    assert!(page.iter().find(|r|r.id==row.id).unwrap().selected);
}


#[test]
fn recursive_membership_reconciles_files_and_folders_through_nested_git() {
    let sample = Sample::new();
    fs::create_dir_all(sample.base.join("root/nested/.git/objects/ab")).unwrap();
    fs::create_dir_all(sample.base.join("root/nested/plain")).unwrap();
    fs::create_dir_all(sample.base.join("root/empty")).unwrap();
    for name in ["top.txt", "nested/.git/config", "nested/.git/objects/ab/object", "nested/plain/note.txt"] {
        fs::write(sample.base.join("root").join(name), b"owned recursive membership").unwrap();
    }
    let client = crate::service::Client::start(sample.base.join("service-cache")).unwrap();
    let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
    let ticket = Ticket { session: 1, lane: Lane::Directory, generation: 1 };
    client.send(crate::service::Command::Open { ticket, path: sample.base.join("root"), expected: None, cancel: Cancel::default(), reply }).unwrap();
    fn complete(rx: &mpsc::Receiver<DirectoryUpdate>, expected: Option<usize>) -> ViewSummary {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            assert!(std::time::Instant::now() < deadline, "recursive enumeration did not reach the requested membership");
            if let Ok(DirectoryUpdate::View(view)) = rx.recv_timeout(std::time::Duration::from_millis(100)) {
                assert!(!matches!(view.state, LoadState::Failed(_)), "unexpected own fixture failure: {:?}", view.state);
                if matches!(view.state, LoadState::Complete) && expected.is_none_or(|count| view.rows == count) { return view; }
            }
        }
    }
    let initial = complete(&rx, None);
    client.send(crate::service::Command::Expand { ticket, row: initial.root, how: Expansion::All, cancel: Cancel::default() }).unwrap();
    let view = complete(&rx, Some(11));
    client.send(crate::service::Command::Page { ticket, revision: view.revision, start: 0 }).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let rows = loop {
        assert!(std::time::Instant::now() < deadline, "expanded page was not published");
        if let Ok(DirectoryUpdate::Page { rows, revision, .. }) = rx.recv_timeout(std::time::Duration::from_millis(100)) {
            if revision == view.revision { break rows; }
        }
    };
    assert_eq!(rows.iter().filter(|row| !row.entry.is_dir).count(), 5);
    assert_eq!(rows.iter().filter(|row| row.entry.is_dir).count(), 6);
    assert!(rows.iter().any(|row| row.entry.name == "config" && !row.entry.is_dir));
    assert!(rows.iter().any(|row| row.entry.name == "object" && !row.entry.is_dir));
    assert_eq!(view.unknown, 0);
    client.send(crate::service::Command::Close(ticket.session)).unwrap();
}


#[test]
fn stale_access_order_uses_bounded_native_metadata_batches_without_scans_or_failed_retries() {
    let s=Sample::new();
    for n in 0..140 {fs::write(s.base.join(format!("root/item-{n:03}.txt")),b"owned stale access").unwrap();}
    fs::write(s.base.join("root/denied.txt"),b"owned terminal failure model").unwrap();
    let(mut c,mut panels,mut reads,_,_)=fixture(&s);let root=panels[&1].root;
    let denied=c.page(1,0).unwrap().into_iter().find(|r|r.entry.name=="denied.txt").unwrap();
    c.apply_metadata(denied.id,&denied.entry,Err("owned terminal denial".into())).unwrap();let failure=c.entry(denied.id).unwrap();
    assert!(!c.require_access_metadata(root).unwrap(),"fresh verified rows must not start access revalidation");
    let stage_path=s.base.join("ignored-access-stage.sqlite");
    let stage=crate::catalog::prepare_scan(c.entry(root).unwrap(),stage_path.clone(),&Cancel::default(),||{}).unwrap();
    let db=rusqlite::Connection::open(stage_path).unwrap();db.execute_batch("UPDATE stage SET details=json_set(details,'$.verification','DirectorySnapshot','$.accessed_ms',coalesce(json_extract(details,'$.accessed_ms'),0)+1)").unwrap();drop(db);
    assert!(!c.apply_scan_with_access(root,stage,&Cancel::default(),false).unwrap());assert!(c.require_access_metadata(root).unwrap());
    assert_eq!(c.access_order_batch(root).unwrap().len(),DIRECTORY_PAGE);
    let(reply,_rx)=mpsc::sync_channel(RESPONSE_QUEUE);let p=panels.get_mut(&1).unwrap();p.reply=reply;p.running=false;p.state=LoadState::Complete;p.sort_waiting=true;p.options.sort=SortKey::Accessed;
    let deadline=Instant::now()+Duration::from_secs(3);let mut jobs=std::collections::HashSet::new();let mut rows=std::collections::HashSet::new();
    while c.pending_metadata(root).unwrap() {
        assert!(Instant::now()<deadline,"bounded access-order metadata did not finish");
        pump(&mut c,&mut panels,&mut reads);
        assert!(reads.resolution.len()<=LIMIT);assert!(reads.pool.claimed_rows().is_empty(),"stale-only access ordering launched a directory scan");
        for (id,task) in &reads.resolution.active {if jobs.insert(*id) {
            assert!(matches!(task.purpose,Purpose::AccessOrder));assert!(task.entries.len()<=DIRECTORY_PAGE);
            for (row,_) in &task.entries {assert_ne!(*row,denied.id,"terminal failures must not be re-read by access-order recovery");assert!(rows.insert(*row),"same stale row scheduled twice");}
        }}
        for result in reads.pool.drain() {ready(&mut reads,result);}
        pump(&mut c,&mut panels,&mut reads);thread::park_timeout(Duration::from_millis(2));
    }
    assert_eq!(jobs.len(),2);assert_eq!(rows.len(),141);assert_eq!(reads.next_stage,0);
    assert_eq!(c.entry(denied.id).unwrap(),failure);assert_eq!(c.metadata_status(1).unwrap().failed,1);
    assert!(!c.require_access_metadata(root).unwrap());assert!(c.access_order_batch(root).unwrap().is_empty());
    assert!(panels[&1].dirty&&panels[&1].projection_dirty,"native access observations must republish exact ordering");
}

#[test]
fn nonstale_pending_metadata_keeps_the_existing_exact_sort_recovery_path() {
    let s=Sample::new();let(mut c,panels,_reads,_,_)=fixture(&s);let root=panels[&1].root;
    let stage_path=s.base.join("changed-content-stage.sqlite");
    let stage=crate::catalog::prepare_scan(c.entry(root).unwrap(),stage_path.clone(),&Cancel::default(),||{}).unwrap();
    let db=rusqlite::Connection::open(stage_path).unwrap();db.execute_batch("UPDATE stage SET modified=modified+1,details=json_set(details,'$.verification','DirectorySnapshot')").unwrap();drop(db);
    c.apply_scan_with_access(root,stage,&Cancel::default(),false).unwrap();assert!(c.pending_metadata(root).unwrap());
    assert!(!c.require_access_metadata(root).unwrap(),"a new content version is not stale-access-only recovery");
    assert!(c.access_order_batch(root).unwrap().is_empty());
}

#[test]
fn terminal_metadata_failure_republishes_exact_order_state_without_a_retry() {
    let s=Sample::new();let(mut c,mut panels,mut reads,row,_)=fixture(&s);let root=panels[&1].root;
    let stage_path=s.base.join("pending-order-stage.sqlite");
    let stage=crate::catalog::prepare_scan(c.entry(root).unwrap(),stage_path.clone(),&Cancel::default(),||{}).unwrap();
    let db=rusqlite::Connection::open(stage_path).unwrap();db.execute_batch("UPDATE stage SET modified=modified+1,details=json_set(details,'$.verification','DirectorySnapshot')").unwrap();drop(db);
    c.apply_scan_with_access(root,stage,&Cancel::default(),false).unwrap();let expected=c.entry(row).unwrap();assert!(expected.details.verification.pending());
    let(reply,_rx)=mpsc::sync_channel(RESPONSE_QUEUE);let p=panels.get_mut(&1).unwrap();p.reply=reply;p.options.sort=SortKey::Accessed;p.sort_waiting=true;p.running=false;p.state=LoadState::Complete;
    let task=Task::new(p,vec![(row,expected)],Purpose::Page(0));
    reads.resolution.complete.push_back(Completion{task,outcome:Outcome::Resolved(Ok(vec![Err("owned terminal denial".into())]))});
    pump(&mut c,&mut panels,&mut reads);
    assert!(panels[&1].dirty&&panels[&1].projection_dirty,"new terminal metadata failure must republish the exact view's Partial state");
    assert!(matches!(c.entry(row).unwrap().details.verification,EntryVerification::Failed(_)));
    assert_eq!(c.metadata_status(1).unwrap().failed,1);assert!(!c.pending_metadata(root).unwrap());
    assert!(reads.resolution.queued.is_empty()&&reads.resolution.active.is_empty(),"terminal failure started another native metadata request");
}


#[test]
fn read159_complete_parent_fields_do_not_start_passive_handle_reads() {
    let s=Sample::new();let(c,panels,mut reads,_,_)=fixture(&s);
    let mut row=c.page(1,0).unwrap().remove(0);
    row.entry.details.verification=EntryVerification::DirectorySnapshot;
    row.entry.details.attributes=Some(32);
    assert!(super::page(&mut reads,&panels[&1],0,&[row.clone()]));
    assert!(reads.resolution.queued.is_empty(),"basic fields already came from native parent records; listing must not open this child again");
    assert!(!row.entry.details.verification.verified(),"observed data is not handle/mutation authority");
}
#[test]
fn read159_incomplete_parent_fields_still_request_bounded_resolution() {
    let s=Sample::new();let(c,panels,mut reads,_,_)=fixture(&s);
    let mut row=c.page(1,0).unwrap().remove(0);
    row.entry.details.verification=EntryVerification::DirectorySnapshot;
    row.entry.details.attributes=None;
    assert!(super::page(&mut reads,&panels[&1],0,&[row]));
    assert_eq!(reads.resolution.queued.len(),1);
}
#[test]
fn read159_complete_listing_record_does_not_bypass_explicit_capture() {
    let s=Sample::new();let(c,panels,mut reads,row,mut entry)=fixture(&s);
    entry.details.verification=EntryVerification::DirectorySnapshot;entry.details.attributes=Some(32);
    let(tx,_)=mpsc::sync_channel(1);
    super::capture(&mut reads, &panels[&1], vec![(row, entry.clone())], CaptureScope::Projection, 159, tx);
    assert_eq!(reads.resolution.queued.len(),1);
    assert!(matches!(reads.resolution.queued[0].purpose,Purpose::Capture{request:159,..}));
    assert!(!entry.details.verification.verified());
    assert!(c.entry(row).unwrap().details.verification.verified(),"test does not change the actual owned file or its cached proof");
}
#[test]
fn read159_complete_listing_record_is_not_an_outstanding_background_read() {
    let s=Sample::new();let(c,_,_,row,_)=fixture(&s);
    let db=catalog_writer(&s);
    db.execute("UPDATE node SET details=json_set(details,'$.verification','DirectorySnapshot','$.attributes',32) WHERE id=?",[row.0]).unwrap();
    assert_eq!(c.metadata_status(1).unwrap().pending,0,"snapshot provenance alone is not a pending read job");
    db.execute("UPDATE node SET details=json_remove(details,'$.attributes')WHERE id=?",[row.0]).unwrap();
    assert_eq!(c.metadata_status(1).unwrap().pending,1);
}


#[test]
fn read163_capture_accepts_proof_only_transition_without_losing_version_guard() {
 let s=Sample::new();let(mut c,mut panels,mut reads,row,mut expected)=fixture(&s);
 expected.details.verification=EntryVerification::DirectorySnapshot;
 let db=catalog_writer(&s);
 db.execute("UPDATE node SET details=? WHERE id=?",rusqlite::params![serde_json::to_string(&expected.details).unwrap(),row.0]).unwrap();drop(db);
 let(reply,rx)=mpsc::sync_channel(1);let task=Task::new(&panels[&1],vec![(row,expected.clone())],Purpose::Capture{request:163,reply});
 // Deterministic completed Primary before the Capture result is applied.
 let mut verified=expected.clone();verified.details.verification=EntryVerification::HandleVerified;verified.details.accessed_ms=Some(17);
 c.apply_metadata(row,&expected,Ok(verified.clone())).unwrap();
 assert_ne!(c.entry(row).unwrap(),expected);assert!(c.entry(row).unwrap().same_file_version(&expected));
 reads.resolution.complete.push_back(Completion{task,outcome:Outcome::Resolved(Ok(vec![Ok(verified)]))});pump(&mut c,&mut panels,&mut reads);
 match rx.try_recv().unwrap(){DirectoryUpdate::Captured{result,..}=>assert_eq!(result.unwrap(),vec![expected.file]),_=>panic!("expected Capture response")}
}
#[test]
fn read163_capture_rejects_changed_native_version_even_if_cache_has_not_changed() {
 for field in ["size","modified","created","attributes","directory","link"] {
  let s=Sample::new();let(mut c,mut panels,mut reads,row,expected)=fixture(&s);
  let(reply,rx)=mpsc::sync_channel(1);let task=Task::new(&panels[&1],vec![(row,expected.clone())],Purpose::Capture{request:163,reply});
  let mut exact=expected.clone();match field {
   "size"=>exact.size+=1,"modified"=>exact.modified_ms+=1,"created"=>exact.details.created_ms=Some(exact.details.created_ms.unwrap_or(0)+1),
   "attributes"=>exact.details.attributes=Some(exact.details.attributes.unwrap_or(0)^2),"directory"=>exact.is_dir=!exact.is_dir,_=>exact.is_link=!exact.is_link,
  }
  reads.resolution.complete.push_back(Completion{task,outcome:Outcome::Resolved(Ok(vec![Ok(exact)]))});pump(&mut c,&mut panels,&mut reads);
  assert!(matches!(rx.try_recv().unwrap(),DirectoryUpdate::Captured{result:Err(_),..}),"native {field} changed; capture must reject it");
 }
}
#[test]
fn read163_capture_rejects_changed_cached_version_and_real_native_failure() {
 for fail in [false,true] {
  let s=Sample::new();let(mut c,mut panels,mut reads,row,expected)=fixture(&s);
  let(reply,rx)=mpsc::sync_channel(1);let task=Task::new(&panels[&1],vec![(row,expected.clone())],Purpose::Capture{request:163,reply});
  let result=if fail{Err("actual native read failure".into())}else{let mut newer=expected.clone();newer.size+=1;c.apply_metadata(row,&expected,Ok(newer)).unwrap();Ok(expected)};
  reads.resolution.complete.push_back(Completion{task,outcome:Outcome::Resolved(Ok(vec![result]))});pump(&mut c,&mut panels,&mut reads);
  assert!(matches!(rx.try_recv().unwrap(),DirectoryUpdate::Captured{result:Err(_),..}));
 }
}

// The actor still owns a handle to the PERSIST journal on Windows.
fn catalog_writer(s: &Sample) -> rusqlite::Connection {
    let db = crate::sqlite_paths::open(&s.base.join("catalog.sqlite"), rusqlite::OpenFlags::default()).unwrap();
    db.pragma_update(None, "journal_mode", "PERSIST").unwrap();
    db
}

#[test]
fn capture_wakes_interactive_owner_after_delivery_even_on_failure() {
    let sample = Sample::new();
    let (_catalog, mut panels, _reads, row, entry) = fixture(&sample);
    let panel = panels.get_mut(&1).unwrap();
    for (ongoing, succeeds, connected) in [(true,true,true), (true,false,true),
        (false,true,true), (true,true,false)] {
        let (reply, received) = mpsc::sync_channel(1);
        let (wake, observed) = mpsc::channel();
        let inbox = Arc::new(std::sync::Mutex::new(received));
        let on_wake = inbox.clone();
        panel.browse_ready = Some(BrowseReady {
            notify: Arc::new(move |session| {
                let value = on_wake.lock().unwrap().try_recv().unwrap();
                wake.send((session, value)).unwrap();
            }),
            ongoing,
            notify_all: false,
        });
        let (output, disconnected) = mpsc::sync_channel(1);
        drop(disconnected);
        let task = Task::new(panel, vec![(row, entry.clone())], Purpose::Capture {
            request: 42, reply: if connected { reply } else { output },
        });
        if succeeds {
            task.finish_capture(Ok(vec![entry.file.clone()]));
        } else {
            task.fail_capture("changed");
        }
        if ongoing && connected {
            let (session, update) = observed.try_recv().unwrap();
            assert_eq!(session, panel.ticket.session);
            assert!(matches!(update, DirectoryUpdate::Captured { request: 42, result, .. }
                if result.is_ok() == succeeds));
        } else if connected {
            assert!(inbox.lock().unwrap().try_recv().is_ok());
        }
        assert!(observed.try_recv().is_err());
    }
}
