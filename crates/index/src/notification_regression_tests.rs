//! Test-only observation of a private actor. It never enables volume reads.
use super::*;
use std::sync::{Mutex,OnceLock};
type Events=SyncSender<notify::Result<notify::Event>>;
#[derive(Debug)] pub(super) struct Snapshot { rows:Vec<(String,u64)>,panels:usize,pages:u64,epoch:i64,changes:u64,active:Option<(PathBuf,i64)> }
type Probe=(SyncSender<Snapshot>,Option<u64>);
type Inspect=Receiver<Probe>;
struct Hook {events:SyncSender<(Events,SyncSender<Scan>)>,inspect:Inspect}
fn hooks()->&'static Mutex<HashMap<PathBuf,Hook>> {static H:OnceLock<Mutex<HashMap<PathBuf,Hook>>>=OnceLock::new();H.get_or_init(Default::default)}
pub(super) fn capture(cache:&Path,events:Events,scans:SyncSender<Scan>)->Option<Inspect> {
    let hook=hooks().lock().unwrap().remove(cache)?;hook.events.send((events,scans)).unwrap();Some(hook.inspect)
}
pub(super) fn inspect(probe:&Option<Inspect>,store:&Store,panels:usize,active:&Option<(PathBuf,i64)>) {
    let Some(probe)=probe else{return;};
    while let Ok((reply,max_pages))=probe.try_recv(){
        assert!(!store.read_scope.volume_allowed(),"probe requires private read scope");
        if let Some(max_pages)=max_pages {store.db.pragma_update(None,"max_page_count",max_pages).unwrap();}
        let rows=store.db.prepare("SELECT e.pathtext,e.size FROM entry e JOIN roots r ON e.root=r.path AND e.epoch=r.epoch WHERE e.refresh>=0 ORDER BY e.pathtext").unwrap()
            .query_map([],|r|Ok((r.get(0)?,r.get(1)?))).unwrap().map(Result::unwrap).collect();
        let _=reply.try_send(Snapshot{rows,panels,pages:store.db.query_row("PRAGMA page_count",[],|r|r.get(0)).unwrap(),epoch:store.db.query_row("SELECT COALESCE(max(epoch),0) FROM roots",[],|r|r.get(0)).unwrap(),changes:store.db.query_row("SELECT total_changes()",[],|r|r.get(0)).unwrap(),active:active.clone()});
    }
}
struct Fixture {peer:PathBuf,root:PathBuf,cache:PathBuf,client:Client,events:Events,scans:SyncSender<Scan>,inspect:SyncSender<Probe>}
impl Fixture {
    fn new(name:&str)->Self {
        let root=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").unwrap()).join(name);
        assert!(!root.exists());std::fs::create_dir_all(root.join("cache")).unwrap();
        std::fs::write(root.join("source.txt"),b"abc").unwrap();let cache=root.join("cache");
        let(tx,rx)=mpsc::sync_channel(1);let(itx,irx)=mpsc::sync_channel(4);
        hooks().lock().unwrap().insert(cache.clone(),Hook{events:tx,inspect:irx});
        let peer=root.with_file_name(format!("{name}-peer"));std::fs::create_dir(&peer).unwrap();
        let scope=ReadScope::private(vec![root.clone(),peer.clone()]).unwrap();assert!(!scope.volume_allowed());
        let client=Client::start_with_read_scope(cache.clone(),None,scope).unwrap();
        let (events,scans)=rx.recv_timeout(Duration::from_secs(5)).unwrap();
        client.send(Command::Register(root.clone())).unwrap();
        let f=Self{peer,root,cache,client,events,scans,inspect:itx};
        f.wait(|s|s.rows.len()==1);f
    }
    fn settled(&self) {
        let end=Instant::now()+Duration::from_secs(4);
        loop {
            let(tx,rx)=mpsc::sync_channel(1);
            self.client.send(Command::Manage{request:99001,action:management::Action::Inspect,reply:tx}).unwrap();
            let status=rx.recv_timeout(Duration::from_secs(5)).unwrap().result.unwrap();
            if !status.work_pending(){assert!(status.roots.iter().all(|r|matches!(r.state,LoadState::Complete|LoadState::Empty)),"terminal state must be honest: {status:?}");return;}
            assert!(Instant::now()<end,"index rows exist but actual management work never settled");thread::sleep(Duration::from_millis(5));
        }
    }
    fn snapshot(&self)->Snapshot {let(tx,rx)=mpsc::sync_channel(1);self.inspect.send((tx,None)).unwrap();rx.recv_timeout(Duration::from_secs(5)).unwrap()}
    fn wait(&self,test:impl Fn(&Snapshot)->bool)->Snapshot {
        let end=Instant::now()+Duration::from_secs(4);
        loop {let s=self.snapshot();assert_eq!(s.panels,0);if test(&s){self.settled();return s;}
            assert!(Instant::now()<end,"private index failed to converge without search panel: {s:?}");thread::sleep(Duration::from_millis(10));}
    }
    fn notify(&self,paths:Vec<PathBuf>) {let mut event=notify::Event::new(notify::EventKind::Modify(notify::event::ModifyKind::Any));event.paths=paths;self.events.send(Ok(event)).unwrap();}
}
#[test]
fn no_search_panel_copy_move_delete_converges_real_files() {
    let f=Fixture::new("no-panel-copy-move-delete");let src=f.root.join("source.txt");let copied=f.root.join("copied.txt");let moved=f.root.join("moved.txt");
    let begin=Instant::now();assert_eq!(std::fs::copy(&src,&copied).unwrap(),3);f.notify(vec![copied.clone()]);
    f.wait(|s|s.rows.len()==2&&s.rows.iter().any(|(p,n)|p==&copied.to_string_lossy()&&*n==3));
    let copy_ms=begin.elapsed().as_millis();let begin=Instant::now();
    std::fs::rename(&copied,&moved).unwrap();assert!(!copied.exists()&&moved.exists());f.notify(vec![copied.clone(),moved.clone()]);
    f.wait(|s|s.rows.len()==2&&!s.rows.iter().any(|(p,_)|p==&copied.to_string_lossy())&&s.rows.iter().any(|(p,_)|p==&moved.to_string_lossy()));
    let move_ms=begin.elapsed().as_millis();let begin=Instant::now();
    std::fs::remove_file(&moved).unwrap();assert!(!moved.exists());f.notify(vec![moved]);
    f.wait(|s|s.rows.len()==1&&s.rows[0].0==src.to_string_lossy());
    println!("INDEX_NO_PANEL copy_ms={copy_ms} move_ms={move_ms} delete_ms={}",begin.elapsed().as_millis());
    assert_eq!(std::fs::read(src).unwrap(),b"abc");let _=&f.client;
}
#[test]
fn continuing_notifications_do_not_starve_registered_root() {
    let f=Fixture::new("continuous-without-panel");let target=f.root.join("new.txt");std::fs::write(&target,b"new").unwrap();
    let start=Instant::now();let end=start+Duration::from_secs(3);let mut seen=false;let mut sends=0;
    while Instant::now()<end {
        f.notify(vec![target.clone()]);sends+=1;
        if f.snapshot().rows.iter().any(|(p,_)|p==&target.to_string_lossy()){seen=true;break;}
        thread::sleep(Duration::from_millis(20));
    }
    assert!(seen,"continuing 20ms events starved the 150ms delta deadline");
    println!("INDEX_CONTINUOUS elapsed_ms={} notifications={sends}",start.elapsed().as_millis());
    // A cache-only burst must not appear as content or force a root rebuild.
    let noise=f.cache.join("index-wal-owned");std::fs::write(&noise,b"synthetic cache output").unwrap();
    for _ in 0..1100 {f.notify(vec![noise.clone()]);}
    thread::sleep(Duration::from_millis(250));f.settled();let state=f.snapshot();
    assert_eq!(state.rows.len(),2);assert!(!state.rows.iter().any(|(p,_)|p.contains("index-wal-owned")));
}

#[test]
#[ignore = "explicit bounded 512MiB production-store capacity diagnostic"]
fn storage_budget_512mib_reports_real_pages_and_usage() {
    use crate::read_scope::ReadBinding;
    let qualified=concat!(module_path!(),"::storage_budget_512mib_reports_real_pages_and_usage");
    let test=qualified.split_once("::").map_or(qualified,|(_,name)|name);
    let base=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").unwrap());
    assert!(base.is_absolute());let root=base.join("storage-budget");let cache=root.join("cache");
    if std::env::var("FM_512MIB_ISOLATED_CASE").ok().as_deref()!=Some(test) {
        assert!(!root.exists(),"capacity fixture must be newly owned");
        // Inherit the existing test root and Windows Job. Never detach, reset
        // the process-wide gate, or allow a FULL to poison unrelated tests.
        let output=std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--ignored","--exact",test,"--nocapture","--test-threads=1"])
            .env("FM_512MIB_ISOLATED_CASE",test).output().unwrap();
        let stdout=String::from_utf8_lossy(&output.stdout);let stderr=String::from_utf8_lossy(&output.stderr);
        print!("{stdout}");eprint!("{stderr}");
        assert!(output.status.success(),"capacity child failed; owned fixture retained\n{stdout}\n{stderr}");
        assert!(stdout.contains("1 passed"),"capacity child did not execute its exact ignored test");
        let receipts=stdout.lines().filter_map(|line|line.strip_prefix("INDEX_STORAGE_RECEIPT ")).collect::<Vec<_>>();
        assert_eq!(receipts.len(),1,"one post-close committed-row receipt required");
        let receipt:serde_json::Value=serde_json::from_str(receipts[0]).unwrap();
        let count=receipt["committed_rows"].as_u64().unwrap();assert!(count>0);
        let max=receipt["live_max_page_count"].as_u64().unwrap();assert_eq!(max,131072);
        assert_eq!(receipt["phase"].as_str(),Some("Dml"));
        assert_eq!(receipt["extended_code"].as_i64(),Some(i64::from(rusqlite::ffi::SQLITE_FULL)));
        // The child has exited and relinquished the owned Store. This is only
        // offline READ_ONLY evidence, not permission to recover/reopen a writer.
        // If SQLite needs recovery writes, opening/reading fails this test.
        let db=rusqlite::Connection::open_with_flags(cache.join("index-v4.sqlite"),rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        assert!(db.is_readonly("main").unwrap());
        db.create_collation("FM_NATURAL",fm_directory::catalog::natural).unwrap();
        let value=|sql:&str|db.query_row(sql,[],|r|r.get::<_,u64>(0)).unwrap();
        let pages=value("PRAGMA page_count");let size=value("PRAGMA page_size");let free=value("PRAGMA freelist_count");
        let rows=value("SELECT count(*) FROM entry");assert_eq!(rows,count);assert_eq!(size,4096);
        assert_eq!(value("SELECT value FROM metadata WHERE key='main_budget_pages'"),max);
        assert!(pages<=max);assert_eq!(db.query_row("PRAGMA quick_check",[],|r|r.get::<_,String>(0)).unwrap(),"ok");
        let retained:(String,String)=db.query_row("SELECT e.pathtext,e.json FROM entry e JOIN entry_fts ON e.id=entry_fts.rowid WHERE entry_fts MATCH ?",["\"synthetic-file-00000000.txt\""],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
        let expected=root.join("synthetic-only-path-component-for-capacity-diagnostic").join("synthetic-file-00000000.txt");
        assert_eq!(retained.0,expected.to_string_lossy());
        let entry:Entry=serde_json::from_str(&retained.1).unwrap();assert_eq!(entry.file.path,expected);assert_eq!(entry.name,"synthetic-file-00000000.txt");
        println!("INDEX_STORAGE {}",serde_json::json!({"rows":rows,"page_count":pages,"page_size":size,"live_max_page_count_before_failure":max,"freelist_count":free,"bytes":pages*size,"failure_receipt":receipt,"verification":"offline_read_only_after_child_exit","production_writer_reopen_tested":false}));
        if let Ok(mut q)=db.prepare("SELECT name,sum(pgsize),sum(payload),sum(unused),count(*) FROM dbstat GROUP BY name ORDER BY sum(pgsize) DESC") {
            for row in q.query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,u64>(1)?,r.get::<_,u64>(2)?,r.get::<_,u64>(3)?,r.get::<_,u64>(4)?))).unwrap(){println!("INDEX_DBSTAT {:?}",row.unwrap());}
        }else {println!("INDEX_DBSTAT unavailable in this bundled SQLite build");}
        let disk_files=std::fs::read_dir(&cache).unwrap().filter_map(|e|{let e=e.unwrap();e.file_type().unwrap().is_file().then(||(e.file_name().to_string_lossy().to_string(),e.metadata().unwrap().len()))}).collect::<Vec<_>>();
        let disk_bytes:u64=disk_files.iter().map(|(_,bytes)|bytes).sum();
        println!("INDEX_STORAGE_DISK {}",serde_json::json!({"files":disk_files,"top_level_file_bytes_including_wal_shm":disk_bytes,"owned_temp_contents_counted":false}));
        return;
    }
    std::fs::create_dir(&root).unwrap();std::fs::create_dir(&cache).unwrap();
    assert!(storage_budget::sample_space(&cache).unwrap().available_bytes>=3*1024*1024*1024,"512 MiB diagnostic requires 3 GiB free; never fill the volume");
    let ReadBinding::Private{roots,..}=ReadScope::private(vec![cache.clone()]).unwrap().binding() else {unreachable!()};
    let scope=ReadScope::from_binding(ReadBinding::InspectStore{version:1,cache:roots[0].clone()}).unwrap();
    assert!(!scope.volume_allowed());let mut store=Store::open_with_scope(&cache,scope).unwrap();
    // InspectStore is persistent/native Auto. This case deliberately requests
    // an explicit quota through the supported component API, not a guard bypass.
    assert!(store.db.automatic_growth_ready());
    let initial=storage_budget::inspect(&store.db).unwrap();assert_eq!(initial.revision.configured_pages,None);assert_eq!(initial.revision.page_size,4096);
    let quota=storage_budget::change(&mut store.db,initial.revision,512*1024*1024).unwrap();
    assert_eq!(quota.revision.configured_pages,Some(131072));assert_eq!(quota.revision.effective_pages,131072);
    let seed=root.join("seed.txt");std::fs::write(&seed,b"owned").unwrap();let seed=fm_platform_windows::inspect(&seed).unwrap();
    let mut count=0u64;let mut failure=None;let start=Instant::now();
    for batch in 0..2400u64 {
        let entries=(0..128u64).map(|row| {
            let id=batch*128+row;let mut e=seed.clone();
            e.name=format!("synthetic-file-{id:08}.txt");
            e.file.path=root.join("synthetic-only-path-component-for-capacity-diagnostic").join(&e.name);
            e.file.id.object=id+1;e
        }).collect::<Vec<_>>();
        // Same bounded ingest admission as the actor, held through commit/drop.
        let _work=match capacity_batches::entries(store.capacity.as_ref(),&store.db,&entries,&root){Ok(work)=>work,Err(e)=>{failure=Some(("batch_preparation",e));break;}};
        let tx=match store.db.transaction(){Ok(tx)=>tx,Err(e)=>{failure=Some(("begin",e.to_string()));break;}};
        let mut problem=None;
        for e in &entries {if let Err(error)=entry_ingest::entry(&tx,e,&root,1){problem=Some(error);break;}}
        if let Some(error)=problem {drop(tx);failure=Some(("dml",error));break;}
        match tx.commit(){Ok(())=>count+=128,Err(e)=>{failure=Some(("commit",e.to_string()));break;}}
        if start.elapsed()>=Duration::from_secs(300){failure=Some(("time_budget","Diagnostic time budget reached before capacity".into()));break;}
    }
    // No SQL after any failure, including Unknown. Preserve native classification;
    // pre-admission/commit/time-budget errors cannot count as a real DML FULL.
    println!("INDEX_STORAGE_STOP committed_rows={count} failure={failure:?} native={:?}",store.db.last_failure());
    let (stage,error)=failure.expect("bounded workload did not reach capacity");assert_eq!(stage,"dml","{error}");
    let native=store.db.last_failure().expect("native failure evidence required");
    assert_eq!(native.phase,crate::guarded_sql::Phase::Dml,"{native:?}");
    assert_eq!(native.extended_code,Some(rusqlite::ffi::SQLITE_FULL),"admission refusal is not SQLITE_FULL: {native:?}");
    match native.end {
        crate::guarded_sql::End::RolledBack=>assert!(!store.db.must_close()),
        crate::guarded_sql::End::Unknown=>{assert!(store.db.must_close());assert!(native.rollback.is_some());},
        other=>panic!("unresolved FULL outcome: {other:?}"),
    }
    assert!(count>0,"at least one prior committed batch must survive");
    drop(store);
    println!("INDEX_STORAGE_RECEIPT {}",serde_json::json!({"committed_rows":count,"live_max_page_count":quota.revision.effective_pages,"phase":format!("{:?}",native.phase),"end":format!("{:?}",native.end),"extended_code":native.extended_code,"error":error,"rollback":native.rollback,"seconds":start.elapsed().as_secs_f64()}));
}

#[test]
fn native_owned_watch_converges_without_panels_and_ignores_cache_burst() {
    let f=Fixture::new("native-owned-watch");let overflow=Arc::new(AtomicBool::new(false));
    // Only this newly created no-reparse fixture is watched. The actor retains
    // Private scope and never gets a disk, MFT, USN or volume capability.
    let mut watcher=WatchManager::start_with_cache(f.events.clone(),overflow.clone(),Some(f.cache.clone())).unwrap();
    watcher.watch(&f.root,RecursiveMode::Recursive).unwrap();let end=Instant::now()+Duration::from_secs(3);
    while watcher.registration_status(&f.root)!=Some(true){watcher.poll();assert!(Instant::now()<end);thread::sleep(Duration::from_millis(5));}
    let a=f.root.join("native-copy.txt");let b=f.root.join("native-moved.txt");
    let now=Instant::now();std::fs::copy(f.root.join("source.txt"),&a).unwrap();
    f.wait(|s|s.rows.iter().any(|(p,n)|p==&a.to_string_lossy()&&*n==3));let copy_ms=now.elapsed().as_millis();
    let now=Instant::now();std::fs::rename(&a,&b).unwrap();
    f.wait(|s|s.rows.iter().any(|(p,_)|p==&b.to_string_lossy())&&!s.rows.iter().any(|(p,_)|p==&a.to_string_lossy()));let move_ms=now.elapsed().as_millis();
    let now=Instant::now();std::fs::remove_file(&b).unwrap();f.wait(|s|s.rows.len()==1);let delete_ms=now.elapsed().as_millis();
    for n in 0..1100 {std::fs::write(f.cache.join("synthetic-wal"),format!("{n}")).unwrap();}
    thread::sleep(Duration::from_millis(200));watcher.poll();
    assert!(!overflow.load(Ordering::Acquire),"cache-only writes overflowed native event queue");
    f.settled();assert_eq!(f.snapshot().rows.len(),1);assert!(!a.exists()&&!b.exists());
    println!("INDEX_NATIVE copy_ms={copy_ms} move_ms={move_ms} delete_ms={delete_ms} cache_writes=1100 no_panels=true");
}

#[test]
fn actual_sqlite_full_keeps_committed_rows_latches_failure_and_can_rebuild() {
    let f=Fixture::new("capacity-terminal");
    let limit=|pages:u64| {let(tx,rx)=mpsc::sync_channel(1);f.inspect.send((tx,Some(pages))).unwrap();rx.recv_timeout(Duration::from_secs(5)).unwrap();};
    limit(f.snapshot().pages+1);
    let mut created=Vec::new();
    for n in 0..64 {let p=f.root.join(format!("owned-new-longer-name-for-capacity-{n:04}.txt"));std::fs::write(&p,b"owned").unwrap();created.push(p);}
    f.notify(created);
    let state=|| {let(tx,rx)=mpsc::sync_channel(1);f.client.send(Command::Manage{request:99002,action:management::Action::Inspect,reply:tx}).unwrap();rx.recv_timeout(Duration::from_secs(5)).unwrap().result.unwrap()};
    let end=Instant::now()+Duration::from_secs(5);
    loop {let s=state();if s.roots.iter().all(|r|matches!(&r.state,LoadState::Failed(e) if e.contains("database or disk is full")))&&!s.work_pending(){break;}assert!(Instant::now()<end,"full index did not settle: {s:?}");thread::sleep(Duration::from_millis(10));}
    let retained=f.snapshot();assert_eq!(retained.rows.len(),1,"failed terminal hid previously committed epoch");assert_eq!(retained.rows[0].0,f.root.join("source.txt").to_string_lossy());
    for _ in 0..40 {f.notify(vec![f.root.join("source.txt")]);}
    thread::sleep(Duration::from_millis(300));assert_eq!(f.snapshot().rows.len(),1);let failed=state();assert!(!failed.work_pending());assert!(matches!(failed.roots[0].state,LoadState::Failed(_)));
    let before_end=f.snapshot();
    for terminal in [LoadState::Complete,LoadState::Cancelled,LoadState::Failed("late synthetic terminal".into())] {
        f.scans.send(Scan::End{root:f.root.clone(),epoch:retained.epoch,state:terminal,issues:0}).unwrap();
    }
    let _=state(); // Same actor drains queued scan terminals before this command.
    let after_end=f.snapshot();assert_eq!(after_end.changes,before_end.changes,"late End wrote after failed scan had settled");assert_eq!(after_end.rows,retained.rows);
    let late=f.root.join("late-batch.txt");std::fs::write(&late,b"late").unwrap();
    f.scans.send(Scan::Batch{root:f.root.clone(),epoch:retained.epoch,entries:vec![fm_platform_windows::inspect(&late).unwrap()]}).unwrap();
    thread::sleep(Duration::from_millis(100));assert_eq!(f.snapshot().rows.len(),1,"failed root accepted a late batch");
    let(ticket,reply,rx)={let(tx,rx)=mpsc::sync_channel(64);(Ticket{session:99010,lane:Lane::Query,generation:1},tx,rx)};
    f.client.send(Command::Search{ticket,path:f.root.clone(),expected:None,scope:Scope::Directory,options:ViewOptions::default(),query_generation:1,cancel:Cancel::default(),reply}).unwrap();
    let view=loop {match rx.recv_timeout(Duration::from_secs(5)).unwrap(){DirectoryUpdate::View(v)=>{assert_eq!(v.total,1);assert!(matches!(v.state,LoadState::Failed(_)));break v;},DirectoryUpdate::Error{message,..}=>panic!("retained query failed: {message}"),_=>{}}};
    f.client.send(Command::Directory(DirectoryCommand::Page{ticket,revision:view.revision,start:0})).unwrap();
    loop {if let DirectoryUpdate::Page{rows,..}=rx.recv_timeout(Duration::from_secs(5)).unwrap(){assert_eq!(rows.len(),1);assert_eq!(rows[0].entry.file.path,f.root.join("source.txt"));break;}}
    f.client.send(Command::Directory(DirectoryCommand::Close(ticket.session))).unwrap();let _=state();
    limit(131072);
    std::fs::write(f.peer.join("peer-owned.txt"),b"peer").unwrap();
    let(entered_tx,entered_rx)=mpsc::sync_channel(1);let(release_tx,release_rx)=mpsc::sync_channel(1);
    scan_holds().lock().unwrap().insert(f.peer.clone(),(entered_tx,release_rx));
    f.client.send(Command::Register(f.peer.clone())).unwrap();
    let peer_cancel=entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let before_peer=f.snapshot();assert!(before_peer.active.as_ref().is_some_and(|(path,_)|path==&f.peer));
    f.scans.send(Scan::End{root:f.root.clone(),epoch:retained.epoch,state:LoadState::Complete,issues:0}).unwrap();
    let after_state=state();let after_peer=f.snapshot();assert_eq!(before_peer.active,after_peer.active);assert_eq!(before_peer.changes,after_peer.changes);assert!(!peer_cancel.is_cancelled());
    assert!(after_state.roots.iter().find(|r|r.root.path==f.peer).unwrap().work_pending);
    release_tx.send(()).unwrap();
    let end=Instant::now()+Duration::from_secs(5);loop {let s=state();if s.roots.iter().any(|r|r.root.path==f.peer&&matches!(r.state,LoadState::Complete)&&!r.work_pending){break;}assert!(Instant::now()<end);thread::sleep(Duration::from_millis(5));}

    let(tx,rx)=mpsc::sync_channel(1);f.client.send(Command::Manage{request:99003,action:management::Action::Rebuild(fm_platform_windows::locate(&f.root).unwrap()),reply:tx}).unwrap();rx.recv_timeout(Duration::from_secs(5)).unwrap().result.unwrap();
    f.wait(|s|s.rows.len()==67);
    println!("INDEX_FULL retained_committed_rows=1 automatic_restart=false explicit_rebuild_rows=67 other_root_active_preserved=true terminal_complete=true");
}

type ScanHold=(SyncSender<Cancel>,Receiver<()>);
fn scan_holds()->&'static Mutex<HashMap<PathBuf,ScanHold>> {static H:OnceLock<Mutex<HashMap<PathBuf,ScanHold>>>=OnceLock::new();H.get_or_init(Default::default)}
pub(super) fn hold_owned_scan(path:&Path,cancel:&Cancel) {
    let hold=scan_holds().lock().unwrap().remove(path);
    if let Some((entered,release))=hold {entered.send(cancel.clone()).unwrap();let _=release.recv_timeout(Duration::from_secs(5));}
}

fn low_space_samples()->&'static Mutex<std::collections::HashSet<PathBuf>> {static H:OnceLock<Mutex<std::collections::HashSet<PathBuf>>>=OnceLock::new();H.get_or_init(Default::default)}
pub(super) fn injected_low_space(cache:&Path)->Option<(storage_budget::Space,u64)> {
    low_space_samples().lock().unwrap().contains(cache).then_some((storage_budget::Space{available_bytes:0,main_bytes:0,wal_bytes:0,shm_bytes:0},u64::MAX))
}
#[test]
fn simulated_low_space_preserves_committed_query_and_recovers_explicitly() {
    let f=Fixture::new("low-space-terminal");low_space_samples().lock().unwrap().insert(f.cache.clone());
    let created=f.root.join("new.txt");std::fs::write(&created,b"new").unwrap();f.notify(vec![created]);
    let state=|| {let(tx,rx)=mpsc::sync_channel(1);f.client.send(Command::Manage{request:99901,action:management::Action::Inspect,reply:tx}).unwrap();rx.recv_timeout(Duration::from_secs(5)).unwrap().result.unwrap()};
    let end=Instant::now()+Duration::from_secs(5);loop {let s=state();if !s.work_pending()&&s.roots.iter().all(|r|matches!(&r.state,LoadState::Failed(e) if e.contains("Insufficient cache-volume free space"))){break;}assert!(Instant::now()<end);thread::sleep(Duration::from_millis(5));}
    let retained=f.snapshot();assert_eq!(retained.rows.len(),1);
    let(ticket,reply,rx)={let(tx,rx)=mpsc::sync_channel(64);(Ticket{session:99910,lane:Lane::Query,generation:1},tx,rx)};
    f.client.send(Command::Search{ticket,path:f.root.clone(),expected:None,scope:Scope::Directory,options:ViewOptions::default(),query_generation:1,cancel:Cancel::default(),reply}).unwrap();
    let view=loop {if let DirectoryUpdate::View(v)=rx.recv_timeout(Duration::from_secs(5)).unwrap(){assert_eq!(v.total,1);assert!(matches!(v.state,LoadState::Failed(_)));break v;}};
    f.client.send(Command::Directory(DirectoryCommand::Page{ticket,revision:view.revision,start:0})).unwrap();
    loop {if let DirectoryUpdate::Page{rows,..}=rx.recv_timeout(Duration::from_secs(5)).unwrap(){assert_eq!(rows.len(),1);assert_eq!(rows[0].entry.file.path,f.root.join("source.txt"));break;}}
    f.client.send(Command::Directory(DirectoryCommand::Close(ticket.session))).unwrap();let _=state();
    let before=f.snapshot().changes;for _ in 0..40 {f.notify(vec![f.root.join("source.txt")]);}thread::sleep(Duration::from_millis(250));assert!(!state().work_pending());assert_eq!(f.snapshot().changes,before);
    low_space_samples().lock().unwrap().remove(&f.cache);
    let(tx,rx)=mpsc::sync_channel(1);f.client.send(Command::Manage{request:99902,action:management::Action::Rebuild(fm_platform_windows::locate(&f.root).unwrap()),reply:tx}).unwrap();rx.recv_timeout(Duration::from_secs(5)).unwrap().result.unwrap();f.wait(|s|s.rows.len()==2);
    println!("INDEX_LOW_SPACE simulated_available_sample=true retained_query=1 no_automatic_restart=true explicit_rebuild_rows=2");
}

// Inject only the fatal outcome at the management/actor boundary, not a fake
// persistent capability. The separate storage_budget tests own SQL fault paths.
struct FatalHook {request:u64, entered:SyncSender<(u64,Vec<Cancel>)>, release:Receiver<()>, exited:SyncSender<u64>}
fn fatal_hooks()->&'static Mutex<HashMap<PathBuf,FatalHook>> {static H:OnceLock<Mutex<HashMap<PathBuf,FatalHook>>>=OnceLock::new();H.get_or_init(Default::default)}
fn fatal_receipts()->&'static Mutex<HashMap<PathBuf,SyncSender<u64>>> {static H:OnceLock<Mutex<HashMap<PathBuf,SyncSender<u64>>>>=OnceLock::new();H.get_or_init(Default::default)}
pub(super) fn inject_fatal_outcome(store:&mut Store,request:u64,roots:&HashMap<PathBuf,Root>) {
    let hook={let mut all=fatal_hooks().lock().unwrap();if !all.get(&store.cache).is_some_and(|h|h.request==request){return;}all.remove(&store.cache).unwrap()};
    assert!(!store.read_scope.volume_allowed());assert!(store._storage_lease.is_none());
    let changes=store.db.query_row("SELECT total_changes()",[],|r|r.get::<_,u64>(0)).unwrap();
    hook.entered.send((changes,roots.values().map(|r|r.scan_cancel.clone()).collect())).unwrap();
    hook.release.recv_timeout(Duration::from_secs(5)).unwrap();
    fatal_receipts().lock().unwrap().insert(store.cache.clone(),hook.exited);
    store.storage_failed=true;
}
pub(super) fn observe_fatal_exit(store:&Store) {
    if let Some(reply)=fatal_receipts().lock().unwrap().remove(&store.cache) {
        reply.send(store.db.query_row("SELECT total_changes()",[],|r|r.get::<_,u64>(0)).unwrap()).unwrap();
    }
}
#[test]
fn fatal_budget_outcome_replies_then_closes_actor_without_processing_queued_writes() {
    let f=Fixture::new("fatal-budget-boundary");f.settled();
    let(entered_tx,entered_rx)=mpsc::sync_channel(1);let(release_tx,release_rx)=mpsc::sync_channel(1);let(exit_tx,exit_rx)=mpsc::sync_channel(1);
    let request=99950;
    fatal_hooks().lock().unwrap().insert(f.cache.clone(),FatalHook{request,entered:entered_tx,release:release_rx,exited:exit_tx});
    let(reply,rx)=mpsc::sync_channel(1);
    f.client.send(Command::Manage{request,action:management::Action::SetStorageBudget{expected_budget_bytes:512*1024*1024,budget_bytes:768*1024*1024},reply}).unwrap();
    let(before,tokens)=entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();assert!(!tokens.is_empty());assert!(tokens.iter().all(|t|!t.is_cancelled()));
    // The actor is parked before its fatal branch. These commands are definitely
    // queued before release and must be dropped, not observed as later success.
    let(write_reply,write_rx)=mpsc::sync_channel(1);let(read_reply,read_rx)=mpsc::sync_channel(1);
    f.client.send(Command::Manage{request:request+1,action:management::Action::Remove(fm_platform_windows::locate(&f.root).unwrap()),reply:write_reply}).unwrap();
    f.client.send(Command::Manage{request:request+2,action:management::Action::Inspect,reply:read_reply}).unwrap();
    release_tx.send(()).unwrap();
    let failed=rx.recv_timeout(Duration::from_secs(5)).unwrap();assert_eq!(failed.request,request);assert!(failed.result.unwrap_err().contains("Private in-memory"));
    let after=exit_rx.recv_timeout(Duration::from_secs(5)).unwrap();assert_eq!(before,after);assert!(tokens.iter().all(Cancel::is_cancelled));
    assert!(matches!(write_rx.recv_timeout(Duration::from_secs(5)),Err(mpsc::RecvTimeoutError::Disconnected)));
    assert!(matches!(read_rx.recv_timeout(Duration::from_secs(5)),Err(mpsc::RecvTimeoutError::Disconnected)));
    println!("INDEX_FATAL_BOUNDARY injected_fatal_outcome=true persistent_SQL_fault=false changes_before={before} changes_after={after} current_error_replied=true queued_write_and_inspect_disconnected=true root_tokens_cancelled=true");
}


// Reuse the existing owned private actor fixture. Only tests can park a batch;
// the production actor still yields solely after its real transaction returns.
type BatchHold = (SyncSender<()>, Receiver<()>);
fn batch_holds() -> &'static Mutex<HashMap<PathBuf, BatchHold>> {
    static H: OnceLock<Mutex<HashMap<PathBuf, BatchHold>>> = OnceLock::new();
    H.get_or_init(Default::default)
}
pub(super) fn hold_owned_batch(path: &Path) {
    let hold = batch_holds().lock().unwrap().remove(path);
    if let Some((entered, release)) = hold {
        entered.send(()).unwrap();
        release.recv_timeout(Duration::from_secs(10)).expect("owned batch barrier must be released");
    }
}
fn park_batch(path: &Path) -> (Receiver<()>, SyncSender<()>) {
    let (entered, wait) = mpsc::sync_channel(1); let (release, parked) = mpsc::sync_channel(1);
    assert!(batch_holds().lock().unwrap().insert(path.to_path_buf(), (entered, parked)).is_none());
    (wait, release)
}
#[test]
fn batch_boundary_services_inspect_rebuild_and_cancel_before_next_batch() {
    for mode in ["inspect", "rebuild", "cancel"] {
        let f = Fixture::new(&format!("batch-boundary-{mode}")); f.settled();
        let epoch = f.snapshot().epoch;
        let first = f.root.join("first.txt"); let second = f.root.join("second.txt");
        std::fs::write(&first, b"first").unwrap(); std::fs::write(&second, b"second").unwrap();
        let (first_entered, release_first) = park_batch(&f.root);
        f.scans.send(Scan::Batch { root: f.root.clone(), epoch, entries: vec![fm_platform_windows::inspect(&first).unwrap()] }).unwrap();
        first_entered.recv_timeout(Duration::from_secs(5)).unwrap();
        let (second_entered, release_second) = park_batch(&f.root);
        f.scans.send(Scan::Batch { root: f.root.clone(), epoch, entries: vec![fm_platform_windows::inspect(&second).unwrap()] }).unwrap();
        let rebuild_hold = if mode == "rebuild" {
            let (entered, wait) = mpsc::sync_channel(1); let (release, parked) = mpsc::sync_channel(1);
            assert!(scan_holds().lock().unwrap().insert(f.root.clone(), (entered, parked)).is_none());
            Some((wait, release))
        } else { None };
        let target = fm_platform_windows::locate(&f.root).unwrap();
        let action = match mode { "inspect" => management::Action::Inspect,
            "rebuild" => management::Action::Rebuild(target), _ => management::Action::CancelBuild(target) };
        let (reply, result) = mpsc::sync_channel(1);
        f.client.send(Command::Manage { request: 99120, action, reply }).unwrap();
        release_first.send(()).unwrap();
        // Without the batch yield, the actor parks on B and cannot reply here.
        let status = result.recv_timeout(Duration::from_secs(5)).expect("management must run between A and B").result.unwrap();
        assert_eq!(status.roots.len(), 1);
        if mode == "inspect" {
            assert_eq!(status.roots[0].entries, 2, "only source and committed A may be visible");
            second_entered.recv_timeout(Duration::from_secs(5)).unwrap(); release_second.send(()).unwrap();
            f.wait(|s| s.rows.len() == 3);
        } else {
            assert!(matches!(second_entered.try_recv(), Err(mpsc::TryRecvError::Empty)), "old-epoch B must not start before management");
            assert!(batch_holds().lock().unwrap().remove(&f.root).is_some());
            drop(release_second);
            let current = f.snapshot(); assert!(current.epoch > epoch); assert!(current.rows.is_empty());
            if let Some((entered, release)) = rebuild_hold {
                assert!(status.work_pending()); assert_eq!(status.roots[0].state, LoadState::Loading);
                entered.recv_timeout(Duration::from_secs(5)).unwrap(); release.send(()).unwrap();
                f.wait(|s| s.rows.len() == 3);
            } else {
                assert!(status.roots[0].paused); assert_eq!(status.roots[0].state, LoadState::Cancelled);
                assert!(!status.work_pending());
            }
        }
    }
}

pub(crate) mod monitor_contract_tests {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/monitor_contract_tests.rs"));
}
