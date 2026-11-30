//! Proposed real-file actor paging probe; no desktop input and no filesystem mutation of fixtures.
//! CLI: actor_completeness.exe <owned-fixture-base> <new-empty-private-cache>
use fm_contracts::*;
use fm_directory::service::{Client, Command};
use serde_json::{Value, json};
use std::{collections::{BTreeMap, BTreeSet}, io::Write, path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, SyncSender}, time::{Duration, Instant}};

type Manifest = BTreeMap<PathBuf, Entry>;
fn emit(mut value: Value) {
    value["utc_us"]=json!(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_micros());
    println!("{value}"); std::io::stdout().flush().unwrap();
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
    let compact = expected.values().map(|entry| json!({"relative":relative(root,&entry.file.path),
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
    let mut first_rows=None; let mut discarded=0usize;
    loop {
        match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())).expect("phase deadline") {
            DirectoryUpdate::View(v) if v.ticket==ticket => {
                assert_eq!(v.root_file.as_ref(),Some(root),"wrong root under current ticket");
                assert_eq!(v.query_generation,0);
                if v.memory_revision<memory_revision {discarded+=1;continue;}
                if first_rows.is_none() && !v.cached_rows.is_empty() {first_rows=Some(began.elapsed().as_secs_f64()*1000.);}
                assert!(!matches!(v.state,LoadState::Failed(_)|LoadState::Cancelled|LoadState::Partial(_)),
                    "unhealthy immutable owned fixture: {:?}",v.state);
                if v.rows==rows && v.state==LoadState::Complete {
                    assert_eq!(v.total,rows);assert_eq!(v.issues,0);
                    let mut summary=serde_json::to_value(&v).unwrap();summary.as_object_mut().unwrap().remove("cached_rows");
                    emit(json!({"record":"phase_end","phase":phase,"structure_ms":began.elapsed().as_secs_f64()*1000.,
                        "first_inline_rows_ms":first_rows,"discarded_events":discarded,"view":summary}));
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
    let root=&view.root_file.as_ref().unwrap().path;let began=Instant::now();
    let mut paths=BTreeMap::new();let mut row_ids=BTreeSet::new();let mut identities=BTreeSet::new();
    let mut starts=0usize;let mut discarded=0usize;let mut offset=0usize;
    while offset<view.rows {
        let requested=offset;let deadline=Instant::now()+Duration::from_secs(20);let mut retry=true;
        loop {
            if retry {
                client.send(Command::Page {ticket:view.ticket,revision:view.revision,start:requested}).unwrap();
                retry=false;
            }
            let event=match rx.recv_timeout(Duration::from_millis(100).min(deadline.saturating_duration_since(Instant::now()))) {
                Ok(event)=>event,Err(mpsc::RecvTimeoutError::Timeout)=>{
                    assert!(Instant::now()<deadline,"page deadline");retry=true;continue;
                },Err(error)=>panic!("{error}"),
            };
            // Metadata may validly finish for now-collapsed descendants. Check the full
            // physical root, while Page/inline rows must match the visible projection.
            metadata(&event,view,physical);
            match event {
                DirectoryUpdate::Page {ticket,revision,query_generation,start,rows}
                    if ticket==view.ticket && revision==view.revision
                        && query_generation==view.query_generation && start==requested => {
                    assert!(!rows.is_empty() && rows.len()<=DIRECTORY_PAGE);
                    assert!(start+rows.len()<=view.rows);
                    let mut compact=Vec::new();
                    for (position,row) in rows.iter().enumerate() {
                        assert_entry(&row.entry,expected);assert!(row.available);
                        assert_eq!(row.depth as usize,row.entry.file.path.strip_prefix(root).unwrap().components().count()-1);
                        assert!(paths.insert(row.entry.file.path.clone(),row.id.0).is_none(),"duplicate path across pages");
                        assert!(row_ids.insert(row.id.0),"duplicate actor RowId across pages");
                        assert!(identities.insert((row.entry.file.id.volume,row.entry.file.id.object)),"duplicate copied-file native ID");
                        compact.push(json!({"index":start+position,"row_id":row.id.0,"relative":relative(root,&row.entry.file.path),
                            "volume":row.entry.file.id.volume,"object":row.entry.file.id.object,"is_dir":row.entry.is_dir,"depth":row.depth}));
                    }
                    emit(json!({"record":"page","phase":phase,"scope":scope,"ticket":ticket,
                        "revision":revision,"query_generation":query_generation,"start":start,"rows":compact}));
                    offset+=rows.len();starts+=1;break;
                }
                DirectoryUpdate::PageDeferred {ticket,revision,start}
                    if ticket==view.ticket && revision==view.revision && start==requested=>retry=true,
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
    paths
}
fn main() {
    let args=std::env::args_os().collect::<Vec<_>>();assert_eq!(args.len(),3,"fixture-base cache-root");
    let fixture=PathBuf::from(&args[1]);let cache=PathBuf::from(&args[2]);
    assert!(fixture.is_absolute() && cache.is_absolute());assert!(!cache.exists(),"use a new empty cache path");
    let flat_root=fm_platform_windows::locate(&fixture.join("samples/large")).unwrap();
    let tree_root=fm_platform_windows::locate(&fixture.join("samples/performance-tree")).unwrap();
    let inbox_root=fm_platform_windows::locate(&fixture.join("samples/inbox")).unwrap();
    assert!(![&flat_root.path,&tree_root.path,&inbox_root.path].iter().any(|root|cache.starts_with(root)),
        "private cache must remain outside the counted sample scopes");
    emit(json!({"record":"run_begin","schema":1,"fixture":fixture,"cache":cache,
        "scope":"Real production actor pages, copied-file fixture; no GUI/physical-cold/RSS claim"}));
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
        "late_read_race":"covered separately by blocked-reader unit seams; not forced by this real-file example"}));
}
