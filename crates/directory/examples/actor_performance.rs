//! Proposed real-file actor paging probe; no desktop input and no filesystem mutation of fixtures.
//! CLI: actor_completeness.exe <owned-fixture-base> <new-empty-private-cache>
use fm_contracts::*;
use fm_directory::service::{Client, Command};
use serde_json::{Value, json};
use std::{collections::{BTreeMap, BTreeSet}, io::Write, path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, SyncSender}, time::{Duration, Instant}};

type Manifest = BTreeMap<PathBuf, Entry>;
static SERIALIZE_NS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static WRITE_NS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static OUTPUT_BYTES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
fn full_output() -> bool {
    static VALUE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *VALUE.get_or_init(|| std::env::var("FM_R6_OUTPUT").unwrap_or_default() == "full")
}
fn legacy_retry() -> bool {
    static VALUE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *VALUE.get_or_init(|| std::env::var("FM_R6_RETRY").unwrap_or_default() == "legacy")
}
fn meters() -> [u64;3] {
    use std::sync::atomic::Ordering::Relaxed;
    [SERIALIZE_NS.load(Relaxed),WRITE_NS.load(Relaxed),OUTPUT_BYTES.load(Relaxed)]
}
fn finish_gate() {
    if let Some(path)=std::env::var_os("FM_R6_FINISH_GATE") {
        let path=PathBuf::from(path);std::fs::write(path.with_extension("ready"),b"ready").unwrap();
        let started=Instant::now();
        while !path.with_extension("release").exists() && started.elapsed()<Duration::from_secs(15) {
            std::thread::park_timeout(Duration::from_millis(5));
        }
    }
}
fn emit(mut value: Value) {
    use std::sync::atomic::Ordering::Relaxed;
    if !full_output() && matches!(value["record"].as_str(),Some("manifest"|"page")) { return; }
    let serialize_started=Instant::now();
    value["utc_us"]=json!(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_micros());
    let bytes=serde_json::to_vec(&value).unwrap();
    SERIALIZE_NS.fetch_add(serialize_started.elapsed().as_nanos() as u64,Relaxed);
    let write_started=Instant::now();
    let mut output=std::io::stdout().lock();output.write_all(&bytes).unwrap();output.write_all(b"\n").unwrap();output.flush().unwrap();
    WRITE_NS.fetch_add(write_started.elapsed().as_nanos() as u64,Relaxed);
    OUTPUT_BYTES.fetch_add(bytes.len() as u64+1,Relaxed);
}
fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root).expect("row outside requested root").to_string_lossy().replace('\\', "/")
}
fn snapshot(root: &Path, recursive: bool, count: usize, scope: &str) -> Manifest {
    let mut expected = Manifest::new(); let mut pending = vec![root.to_path_buf()];
    let mut identities = BTreeSet::new();
    while let Some(parent) = pending.pop() {
        for child in std::fs::read_dir(parent).unwrap() {
            let path = child.unwrap().path();
            let entry = fm_platform_windows::inspect(&path).unwrap();
            assert!(!entry.is_link, "owned copies fixture must not contain reparse objects");
            assert!(identities.insert((entry.file.id.volume, entry.file.id.object)),
                "owned copies fixture contains a duplicate native identity");
            if recursive && entry.is_dir { pending.push(path.clone()); }
            assert!(expected.insert(path, entry).is_none());
        }
    }
    assert_eq!(expected.len(), count, "fixture scope count");
    let compact = expected.values().filter(|_|full_output()).map(|entry| json!({"relative":relative(root,&entry.file.path),
        "volume":entry.file.id.volume,"object":entry.file.id.object,"is_dir":entry.is_dir})).collect::<Vec<_>>();
    for (chunk, rows) in compact.chunks(DIRECTORY_PAGE).enumerate() {
        emit(json!({"record":"manifest","scope":scope,"root":fm_platform_windows::locate(root).unwrap(),
            "chunk":chunk,"rows":rows}));
    }
    emit(json!({"record":"manifest_end","scope":scope,"rows":count,"native_id_unique":identities.len()}));
    expected
}
fn assert_entry(entry: &Entry, expected: &Manifest) {
    let wanted = expected.get(&entry.file.path).expect("unexpected path in actor response");
    assert_eq!(entry.file, wanted.file, "native FileId/path mismatch");
    assert_eq!(entry.is_dir, wanted.is_dir, "file/directory type mismatch");
    assert!(!entry.is_link);
}
fn metadata(event: &DirectoryUpdate, view: &ViewSummary, expected: &Manifest) {
    if let DirectoryUpdate::Metadata {ticket,revision,query_generation,rows,..}=event {
        if *ticket==view.ticket && *revision==view.revision && *query_generation==view.query_generation {
            for patch in rows {
                assert_entry(&patch.entry,expected);
                assert_eq!(patch.expected,patch.entry.file,"metadata identity changed in immutable fixture");
                assert!(patch.available);
            }
        }
    }
}
fn terminal(rx: &Receiver<DirectoryUpdate>, ticket: Ticket, root: &LocatedFile,
    rows: usize, memory_revision: u64, phase: &str, began: Instant) -> ViewSummary {
    let deadline=Instant::now()+Duration::from_secs(45);
    let mut first_rows=None; let mut first_descendant=None; let mut discarded=0usize;
    loop {
        match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())).expect("phase deadline") {
            DirectoryUpdate::View(v) if v.ticket==ticket => {
                assert_eq!(v.root_file.as_ref(),Some(root),"wrong root under current ticket");
                assert_eq!(v.query_generation,0);
                if v.memory_revision<memory_revision {discarded+=1;continue;}
                if first_rows.is_none() && v.cached_rows.iter().any(|(_,row)|row.available) {first_rows=Some(began.elapsed().as_secs_f64()*1000.);}
                if first_descendant.is_none() && v.cached_rows.iter().any(|(_,row)|row.available && row.depth>0) {first_descendant=Some(began.elapsed().as_secs_f64()*1000.);}
                assert!(!matches!(v.state,LoadState::Failed(_)|LoadState::Cancelled|LoadState::Partial(_)),
                    "unhealthy immutable owned fixture: {:?}",v.state);
                if v.rows==rows && v.state==LoadState::Complete {
                    assert_eq!(v.total,rows);assert_eq!(v.issues,0);
                    let mut summary=serde_json::to_value(&v).unwrap();summary.as_object_mut().unwrap().remove("cached_rows");
                    emit(json!({"record":"phase_end","phase":phase,"structure_ms":began.elapsed().as_secs_f64()*1000.,
                        "first_inline_rows_ms":first_rows,"first_descendant_ms":first_descendant,"discarded_events":discarded,"view":summary}));
                    return v;
                }
            }
            DirectoryUpdate::Error {ticket:actual,message} if actual==ticket=>panic!("{message}"),
            _=>discarded+=1,
        }
    }
}
fn open(client: &Client, rx: &Receiver<DirectoryUpdate>, reply: &SyncSender<DirectoryUpdate>,
    ticket: Ticket, root: &LocatedFile, rows: usize, phase: &str, cache_state: &str) -> ViewSummary {
    emit(json!({"record":"phase_begin","phase":phase,"ticket":ticket,"root":root,
        "actor_cache_state":cache_state,"os_cache_state":"uncontrolled; manifest inspected before actor timing"}));
    let began=Instant::now();
    client.send(Command::Open {ticket,path:root.path.clone(),expected:Some(root.id),
        cancel:Cancel::default(),reply:reply.clone()}).unwrap();
    terminal(rx,ticket,root,rows,0,phase,began)
}
fn expand(client:&Client,rx:&Receiver<DirectoryUpdate>,before:&ViewSummary,how:Expansion,
    rows:usize,phase:&str,cache_state:&str)->ViewSummary {
    let root=before.root_file.as_ref().unwrap();
    emit(json!({"record":"phase_begin","phase":phase,"ticket":before.ticket,"root":root,
        "actor_cache_state":cache_state,"os_cache_state":"uncontrolled; same process and physical fixture"}));
    let began=Instant::now();
    client.send(Command::Expand {ticket:before.ticket,row:before.root,how,cancel:Cancel::default()}).unwrap();
    terminal(rx,before.ticket,root,rows,before.memory_revision+1,phase,began)
}
fn walk(client:&Client,rx:&Receiver<DirectoryUpdate>,view:&ViewSummary,expected:&Manifest,physical:&Manifest,
    phase:&str,scope:&str)->BTreeMap<PathBuf,i64> {
    let root=&view.root_file.as_ref().unwrap().path;let began=Instant::now();let initial_meters=meters();
    let mut receive_ms=0.;let mut send_ms=0.;let mut verify_ms=0.;let mut json_build_ms=0.;
    let mut requests=0usize;let mut deferred=0usize;let mut timeouts=0usize;
    let mut metadata_rows=0usize;let mut latest_pending=view.metadata.pending;let mut latest_failed=view.metadata.failed;
    let mut waiting_for_progress=false;
    let mut paths=BTreeMap::new();let mut row_ids=BTreeSet::new();let mut identities=BTreeSet::new();
    let mut starts=0usize;let mut discarded=0usize;let mut offset=0usize;
    while offset<view.rows {
        let requested=offset;let deadline=Instant::now()+Duration::from_secs(20);let mut retry=true;
        loop {
            if retry {
                let sent=Instant::now();
                client.send(Command::Page {ticket:view.ticket,revision:view.revision,start:requested}).unwrap();
                send_ms+=sent.elapsed().as_secs_f64()*1000.;requests+=1;
                retry=false;
            }
            let receive_started=Instant::now();
            let event=match rx.recv_timeout(Duration::from_millis(100).min(deadline.saturating_duration_since(Instant::now()))) {
                Ok(event)=>event,Err(mpsc::RecvTimeoutError::Timeout)=>{
                    receive_ms+=receive_started.elapsed().as_secs_f64()*1000.;timeouts+=1;
                    assert!(Instant::now()<deadline,"page deadline");retry=true;waiting_for_progress=false;continue;
                },Err(error)=>panic!("{error}"),
            };
            receive_ms+=receive_started.elapsed().as_secs_f64()*1000.;
            if let DirectoryUpdate::Metadata {ticket,revision,query_generation,status,rows,..}=&event {
                if *ticket==view.ticket && *revision==view.revision && *query_generation==view.query_generation {
                    latest_pending=status.pending;latest_failed=status.failed;metadata_rows+=rows.len();
                    if waiting_for_progress {retry=true;waiting_for_progress=false;}
                }
            }
            // Metadata may validly finish for now-collapsed descendants. Check the full
            // physical root, while Page/inline rows must match the visible projection.
            let verify_started=Instant::now();metadata(&event,view,physical);verify_ms+=verify_started.elapsed().as_secs_f64()*1000.;
            match event {
                DirectoryUpdate::Page {ticket,revision,query_generation,start,rows}
                    if ticket==view.ticket && revision==view.revision
                        && query_generation==view.query_generation && start==requested => {
                    assert!(!rows.is_empty() && rows.len()<=DIRECTORY_PAGE);
                    assert!(start+rows.len()<=view.rows);
                    let mut compact=Vec::new();
                    for (position,row) in rows.iter().enumerate() {
                        let verify_started=Instant::now();assert_entry(&row.entry,expected);assert!(row.available);
                        assert_eq!(row.depth as usize,row.entry.file.path.strip_prefix(root).unwrap().components().count()-1);
                        assert!(paths.insert(row.entry.file.path.clone(),row.id.0).is_none(),"duplicate path across pages");
                        assert!(row_ids.insert(row.id.0),"duplicate actor RowId across pages");
                        assert!(identities.insert((row.entry.file.id.volume,row.entry.file.id.object)),"duplicate copied-file native ID");
                        verify_ms+=verify_started.elapsed().as_secs_f64()*1000.;
                        let json_started=Instant::now();
                        if full_output() {compact.push(json!({"index":start+position,"row_id":row.id.0,"relative":relative(root,&row.entry.file.path),
                            "volume":row.entry.file.id.volume,"object":row.entry.file.id.object,"is_dir":row.entry.is_dir,"depth":row.depth}));}
                        json_build_ms+=json_started.elapsed().as_secs_f64()*1000.;
                    }
                    emit(json!({"record":"page","phase":phase,"scope":scope,"ticket":ticket,
                        "revision":revision,"query_generation":query_generation,"start":start,"rows":compact}));
                    offset+=rows.len();starts+=1;break;
                }
                DirectoryUpdate::PageDeferred {ticket,revision,start}
                    if ticket==view.ticket && revision==view.revision && start==requested=>{
                        deferred+=1;retry=legacy_retry();waiting_for_progress=!retry;
                    },
                DirectoryUpdate::View(current) if current.ticket==view.ticket=>{
                    assert_eq!(current.root_file,view.root_file);
                    assert_eq!(current.revision,view.revision,"projection changed while walking immutable fixture");
                    assert_eq!(current.query_generation,view.query_generation);
                    assert_eq!(current.rows,view.rows);
                    for (_,row) in &current.cached_rows {assert_entry(&row.entry,expected);}
                }
                DirectoryUpdate::Error {ticket,message} if ticket==view.ticket=>panic!("{message}"),
                _=>discarded+=1,
            }
        }
    }
    assert_eq!(paths.len(),expected.len());assert!(paths.keys().eq(expected.keys()),"full path set differs");
    emit(json!({"record":"walk_end","phase":phase,"scope":scope,"ticket":view.ticket,
        "revision":view.revision,"query_generation":view.query_generation,"rows":paths.len(),"pages":starts,
        "unique_row_ids":row_ids.len(),"unique_native_ids":identities.len(),"discarded_events":discarded,
        "walk_ms":began.elapsed().as_secs_f64()*1000.}));
    let page_walk_ms=began.elapsed().as_secs_f64()*1000.;
    let metadata_drain_started=Instant::now();
    let deadline=Instant::now()+Duration::from_secs(30);
    while latest_pending>0 {
        assert!(Instant::now()<deadline,"metadata completion deadline; pending={latest_pending}");
        let receive_started=Instant::now();
        let event=match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(event)=>event,Err(mpsc::RecvTimeoutError::Timeout)=>{receive_ms+=receive_started.elapsed().as_secs_f64()*1000.;continue;},Err(error)=>panic!("{error}"),
        };
        receive_ms+=receive_started.elapsed().as_secs_f64()*1000.;
        let verify_started=Instant::now();metadata(&event,view,physical);verify_ms+=verify_started.elapsed().as_secs_f64()*1000.;
        match event {
            DirectoryUpdate::Metadata {ticket,revision,query_generation,status,rows,..}
                if ticket==view.ticket && revision==view.revision && query_generation==view.query_generation=>{
                    latest_pending=status.pending;latest_failed=status.failed;metadata_rows+=rows.len();
                }
            DirectoryUpdate::View(current) if current.ticket==view.ticket && current.revision==view.revision=>{
                latest_pending=current.metadata.pending;latest_failed=current.metadata.failed;
            }
            DirectoryUpdate::Error {ticket,message} if ticket==view.ticket=>panic!("{message}"),
            _=>{}
        }
    }
    assert_eq!(latest_failed,0);
    let totals=meters();
    emit(json!({"record":"performance","phase":phase,"page_walk_ms":page_walk_ms,
        "all_metadata_after_walk_start_ms":began.elapsed().as_secs_f64()*1000.,"metadata_drain_ms":metadata_drain_started.elapsed().as_secs_f64()*1000.,
        "receive_wait_ms":receive_ms,"command_send_ms":send_ms,"verification_ms":verify_ms,"row_json_build_ms":json_build_ms,
        "json_serialization_ms":(totals[0]-initial_meters[0]) as f64/1e6,"output_write_ms":(totals[1]-initial_meters[1]) as f64/1e6,
        "output_bytes":totals[2]-initial_meters[2],"page_requests":requests,"page_deferred":deferred,"receive_timeouts":timeouts,
        "metadata_rows_observed":metadata_rows,"metadata_pending":latest_pending,"metadata_failed":latest_failed,
        "retry_policy":if legacy_retry(){"legacy immediate PageDeferred retry"}else{"retry on metadata progress or 100ms timeout"},
        "output_policy":if full_output(){"full rows, flush per record"}else{"summary only"}}));
    paths
}
fn main() {
    let args=std::env::args_os().collect::<Vec<_>>();assert_eq!(args.len(),3,"fixture-base cache-root");
    let fixture=PathBuf::from(&args[1]);let cache=PathBuf::from(&args[2]);
    assert!(fixture.is_absolute() && cache.is_absolute());assert!(!cache.exists(),"use a new empty cache path");
    if std::env::var("FM_R6_CASE").unwrap_or_default()=="cancel" {cancel_case(&fixture,&cache);finish_gate();return;}
    let flat_root=fm_platform_windows::locate(&fixture.join("samples/large")).unwrap();
    let tree_root=fm_platform_windows::locate(&fixture.join("samples/performance-tree")).unwrap();
    let inbox_root=fm_platform_windows::locate(&fixture.join("samples/inbox")).unwrap();
    assert!(![&flat_root.path,&tree_root.path,&inbox_root.path].iter().any(|root|cache.starts_with(root)),
        "private cache must remain outside the counted sample scopes");
    emit(json!({"record":"run_begin","schema":1,"fixture":fixture,"cache":cache,
        "scope":"Real production actor pages, copied-file fixture; process counters collected by owned controller; no GUI/physical-cold claim"}));
    let flat=snapshot(&flat_root.path,false,16385,"flat");
    let tree=snapshot(&tree_root.path,true,16424,"tree");
    let inbox=snapshot(&inbox_root.path,false,3,"inbox");
    let top=tree.iter().filter(|(path,_)|path.parent()==Some(tree_root.path.as_path()))
        .map(|(path,entry)|(path.clone(),entry.clone())).collect::<Manifest>();assert_eq!(top.len(),8);
    let client=Client::start(cache).unwrap();let(reply,rx)=mpsc::sync_channel(RESPONSE_QUEUE);
    let flat_ticket=Ticket {session:1,lane:Lane::Directory,generation:1};
    let flat_view=open(&client,&rx,&reply,flat_ticket,&flat_root,16385,"flat_cold_open","new empty actor catalog");
    walk(&client,&rx,&flat_view,&flat,&flat,"flat_cold_open","flat");
    let tree_ticket=Ticket {generation:2,..flat_ticket};
    let root_view=open(&client,&rx,&reply,tree_ticket,&tree_root,8,"tree_cold_root","tree absent from actor catalog");
    walk(&client,&rx,&root_view,&top,&tree,"tree_cold_root","tree_top");
    let cold=expand(&client,&rx,&root_view,Expansion::All,16424,"tree_cold_expand","unknown descendants in same new actor");
    assert_eq!(cold.unknown,0);
    let cold_ids=walk(&client,&rx,&cold,&tree,&tree,"tree_cold_expand","tree");
    let collapsed=expand(&client,&rx,&cold,Expansion::Collapse,8,"tree_collapse","same catalog retains known descendants");
    walk(&client,&rx,&collapsed,&top,&tree,"tree_collapse","tree_top");
    let hot=expand(&client,&rx,&collapsed,Expansion::All,16424,"tree_hot_expand","same actor/catalog after collapse, monitor required by service");
    assert_eq!(hot.cache_epoch,cold.cache_epoch);assert_eq!(hot.unknown,0);
    assert_eq!(walk(&client,&rx,&hot,&tree,&tree,"tree_hot_expand","tree"),cold_ids,"hot RowIds changed");
    let shared_ticket=Ticket {session:2,generation:1,..flat_ticket};
    let shared_root=open(&client,&rx,&reply,shared_ticket,&tree_root,8,"shared_hot_root","second live panel, root catalog retained");
    walk(&client,&rx,&shared_root,&top,&tree,"shared_hot_root","tree_top");
    let shared=expand(&client,&rx,&shared_root,Expansion::All,16424,"shared_hot_expand","same live catalog, independent panel expansion");
    assert_eq!(walk(&client,&rx,&shared,&tree,&tree,"shared_hot_expand","tree"),cold_ids,"shared catalog RowIds changed");
    client.send(Command::Close(2)).unwrap();
    let inbox_ticket=Ticket {generation:3,..flat_ticket};
    let inbox_view=open(&client,&rx,&reply,inbox_ticket,&inbox_root,3,"switch_inbox","same session, new generation/root");
    client.send(Command::Page {ticket:hot.ticket,revision:hot.revision,start:0}).unwrap();
    client.send(Command::Options {ticket:hot.ticket,query_generation:777,options:ViewOptions::default()}).unwrap();
    walk(&client,&rx,&inbox_view,&inbox,&inbox,"switch_inbox","inbox");
    client.send(Command::Close(1)).unwrap();
    emit(json!({"record":"run_end","status":"Passed","phases":8,"page_walks":8,"page_records":520,
        "late_read_race":"covered separately by blocked-reader unit seams; not forced by this real-file example"}));finish_gate();
}

fn cancel_case(fixture:&Path,cache:&Path) {
    let tree=fm_platform_windows::locate(&fixture.join("samples/performance-tree")).unwrap();
    let inbox=fm_platform_windows::locate(&fixture.join("samples/inbox")).unwrap();
    let client=Client::start(cache.to_path_buf()).unwrap();let(reply,rx)=mpsc::sync_channel(RESPONSE_QUEUE);
    let ticket=Ticket{session:6,lane:Lane::Directory,generation:1};
    let root=open(&client,&rx,&reply,ticket,&tree,8,"cancel_root","new empty actor catalog");
    let cancel=Cancel::default();let expand_started=Instant::now();
    client.send(Command::Expand{ticket,row:root.root,how:Expansion::All,cancel:cancel.clone()}).unwrap();
    let deadline=Instant::now()+Duration::from_secs(10);
    let mut loading_seen=false;
    loop {
        let event=rx.recv_timeout(deadline.saturating_duration_since(Instant::now())).expect("cancel loading view");
        if let DirectoryUpdate::View(view)=event {
            if view.ticket==ticket && view.memory_revision>root.memory_revision {
                loading_seen=matches!(view.state,LoadState::Loading);
                if loading_seen || view.state==LoadState::Complete {break;}
            }
        }
    }
    let cancel_started=Instant::now();cancel.cancel();
    client.send(Command::Expand{ticket,row:root.root,how:Expansion::Collapse,cancel:Cancel::default()}).unwrap();
    let collapsed=terminal(&rx,ticket,&tree,8,root.memory_revision+2,"cancel_collapsed",cancel_started);
    let collapsed_ms=cancel_started.elapsed().as_secs_f64()*1000.;
    let stable_started=Instant::now();let mut later_views=0;
    while stable_started.elapsed()<Duration::from_millis(250) {
        match rx.recv_timeout(Duration::from_millis(20)) {
            Ok(DirectoryUpdate::View(view)) if view.ticket==ticket && view.memory_revision>=collapsed.memory_revision=>{
                assert_eq!(view.rows,8,"cancelled old expansion replaced collapsed projection");
                assert_eq!(view.root_file.as_ref(),Some(&tree));later_views+=1;
            }
            Ok(_)|Err(mpsc::RecvTimeoutError::Timeout)=>{}
            Err(error)=>panic!("{error}"),
        }
    }
    let switch_started=Instant::now();let next=Ticket{generation:2,..ticket};
    let current=open(&client,&rx,&reply,next,&inbox,3,"cancel_switch_inbox","new root on same session");
    assert_eq!(current.root_file,Some(inbox));
    emit(json!({"record":"cancellation","loading_seen_before_cancel":loading_seen,"expand_before_cancel_ms":cancel_started.duration_since(expand_started).as_secs_f64()*1000.,
        "cancel_to_collapsed_ms":collapsed_ms,"post_collapse_observation_ms":250,"later_current_views":later_views,"switch_to_inbox_ms":switch_started.elapsed().as_secs_f64()*1000.,"stale_projection_seen":false}));
    client.send(Command::Close(ticket.session)).unwrap();
    emit(json!({"record":"run_end","status":"Passed","scope":"Real actor cancellation; no staged-result gate, OS cache uncontrolled"}));
}
