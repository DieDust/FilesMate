//! Opt-in real Windows/real-volume acceptance. Never use a user's index.
//! Failure and panic preserve the owned fixture and a separately retained log.
use super::*;
struct EvidenceFixture {dir:PathBuf,log:PathBuf,success:bool}
impl EvidenceFixture {
    fn new(label:&str)->Self {
        let base=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture root required"));
        assert!(base.is_absolute());
        let dir=base.join(format!("{label}-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir(&dir).unwrap();
        let log=dir.with_extension("log");
        eprintln!("CAPACITY_EVIDENCE fixture={} log={}",dir.display(),log.display());
        std::fs::OpenOptions::new().write(true).create_new(true).open(&log).unwrap();
        let fixture=Self{dir,log,success:false};fixture.record("START; Windows acceptance, owned fixture only");fixture
    }
    fn record(&self,message:impl std::fmt::Display){
        use std::io::Write;
        let mut log=std::fs::OpenOptions::new().append(true).open(&self.log).unwrap();
        writeln!(log,"{message}").unwrap();log.flush().unwrap();
    }
    fn complete(mut self){self.record("PASS; all checks completed; cleanup of owned fixture allowed; log retained");self.success=true;}
}
impl Drop for EvidenceFixture {
    fn drop(&mut self){
        use std::io::Write;
        let preserve=!self.success||std::thread::panicking();
        if let Ok(mut log)=std::fs::OpenOptions::new().append(true).open(&self.log){let _=writeln!(log,"END preserve_fixture={preserve} panicking={} fixture={}",std::thread::panicking(),self.dir.display());}
        if preserve {eprintln!("CAPACITY_FAILURE_PRESERVED fixture={} log={}",self.dir.display(),self.log.display());return;}
        if let Err(error)=std::fs::remove_dir_all(&self.dir){
            eprintln!("CAPACITY_CLEANUP_FAILED fixture={} log={} error={error}",self.dir.display(),self.log.display());
            if let Ok(mut log)=std::fs::OpenOptions::new().append(true).open(&self.log){let _=writeln!(log,"cleanup_failed={error}; fixture retained");}
        }
    }
}
fn run_fixture(label:&str,body:impl FnOnce(&EvidenceFixture)){
    let fixture=EvidenceFixture::new(label);
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(||body(&fixture))){
        Ok(())=>fixture.complete(),
        Err(payload)=>{
            let message=payload.downcast_ref::<String>().cloned().or_else(||payload.downcast_ref::<&str>().map(|s|s.to_string())).unwrap_or_else(||"non-string panic payload".into());
            fixture.record(format!("PANIC: {message}"));
            std::panic::resume_unwind(payload);
        }
    }
}
fn require_headroom(fixture:&EvidenceFixture){
    let mut sampler=capacity_space::windows::WindowsSampler;
    use capacity_space::Sampler;
    let bound=sampler.bind(&fixture.dir).unwrap();let free=sampler.available(&bound.volume).unwrap();
    fixture.record(format!("actual_free_bytes={free}"));
    assert!(free>2*1024*1024*1024,"requires >2 GiB actual free space; never fills a disk");
}
fn checkpoint(db:&Connection){let r:(i64,i64,i64)=db.query_row("PRAGMA wal_checkpoint(TRUNCATE)",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();assert_eq!(r.0,0);}
fn inspect_scope(cache:&Path)->ReadScope {
    let read_scope::ReadBinding::Private{roots,..}=ReadScope::private(vec![cache.to_path_buf()]).unwrap().binding() else {unreachable!()};
    ReadScope::from_binding(read_scope::ReadBinding::InspectStore{version:1,cache:roots[0].clone()}).unwrap()
}
#[test]
#[ignore="requires owned FM_PRIVATE_READ_TEST_ROOT on Windows; allocates at most ~650 MiB"]
fn protected_automatic_store_crosses_legacy_cap_and_reopens(){
    run_fixture("capacity-auto",|fixture| {require_headroom(fixture);
    let store=Store::open(&fixture.dir).unwrap();
    assert!(store.db.automatic_growth_ready());
    let initial=storage_budget::inspect(&store.db).unwrap();assert_eq!(initial.revision.configured_pages,None);assert!(initial.revision.effective_pages>131072);
    let payload=serde_json::json!({"name":"fixture","payload":"x".repeat(1024*1024)}).to_string();
    let insert=|db:&Connection,id:u64|{
        db.execute("INSERT INTO entry(path,parent,root,epoch,json,namekey,pathkey,scopepath,ext,dir,size,modified) VALUES(?,?,?,1,?,?,?,?,'txt',0,1,0)",params![id.to_be_bytes().to_vec(),vec![0u8,1],vec![0u8,1],payload,format!("fixture{id}"),format!("fixture{id}"),vec![0u8,1]]).unwrap();
    };
    for id in 0..520{insert(&store.db,id);if id%64==0{fixture.record(format!("synthetic_entry_rows={}",id+1));}}
    checkpoint(&store.db);
    let bytes=std::fs::metadata(fixture.dir.join("index-v4.sqlite")).unwrap().len();
    fixture.record(format!("main_bytes_before_reopen={bytes}"));assert!(bytes>512*1024*1024,"main database must actually exceed old cap, not just WAL: {bytes}");
    drop(store);
    let store=Store::open(&fixture.dir).unwrap();assert!(store.db.automatic_growth_ready());
    assert_eq!(store.db.query_row("SELECT count(*) FROM entry",[],|r|r.get::<_,u64>(0)).unwrap(),520);
    insert(&store.db,520);checkpoint(&store.db);
    assert_eq!(store.db.query_row("PRAGMA quick_check",[],|r|r.get::<_,String>(0)).unwrap(),"ok");
    store.db.execute("INSERT INTO entry_fts(entry_fts) VALUES('integrity-check')",[]).unwrap();
    assert_eq!(store.db.query_row("SELECT count(*) FROM entry_fts WHERE entry_fts MATCH 'fixture520'",[],|r|r.get::<_,u64>(0)).unwrap(),1);
    fixture.record(format!("PROTECTED_AUTOMATIC_WINDOWS main_bytes={bytes} synthetic_entry_rows_after_reopen=520 after_continue=521 explicit_user_cap=None"));
    drop(store);
    });
}
/// Fixture composition only: production InspectStore supplies persistent owned
/// storage, then explicit Private supplies the owned-source read capability.
/// This executes the real actor but is NOT acceptance of a shipping Client factory
/// combining those capabilities; current production modes intentionally differ.
fn persistent_private_actor(cache:&Path,source:&Path)->(Client,std::thread::JoinHandle<()>) {
    let mut store=Store::open_with_scope(cache,inspect_scope(cache)).unwrap();
    assert!(store._storage_lease.is_some());assert!(store.db.automatic_growth_ready());
    let source_scope=ReadScope::private(vec![source.to_path_buf()]).unwrap();assert!(!source_scope.volume_allowed());
    store.read_scope=source_scope.clone(); // Original storage identity lease retained.
    let(tx,rx)=mpsc::sync_channel(RESPONSE_QUEUE);
    let actor=std::thread::Builder::new().name("capacity-real-actor-fixture".into()).spawn(move||run(store,rx)).unwrap();
    (Client{tx,read_scope:source_scope,capacity_recovery:Arc::new(AtomicBool::new(false))},actor)
}
fn wait_complete(client:&Client,source:&Path,expected:usize,fixture:&EvidenceFixture){
    let deadline=Instant::now()+Duration::from_secs(30);let mut previous=String::new();
    loop {
        let(tx,rx)=mpsc::sync_channel(1);client.send(Command::Manage{request:990901,action:management::Action::Inspect,reply:tx}).unwrap();
        let status=rx.recv_timeout(Duration::from_secs(5)).unwrap().result.unwrap();
        let state=format!("{status:?}");if state!=previous{fixture.record(&state);previous=state;}
        assert!(status.automatic_capacity);assert_eq!(status.configured_budget_bytes,None);assert_eq!(status.capacity_limit_bytes(),None);
        if let Some(root)=status.roots.iter().find(|r|r.root.path==source){
            assert!(!matches!(root.state,LoadState::Failed(_)),"actual actor failed: {status:?}");
            if !status.work_pending(){assert!(matches!(root.state,LoadState::Complete|LoadState::Empty));assert_eq!(root.entries,expected);return;}
        }
        assert!(Instant::now()<deadline,"actual actor End did not settle: {status:?}");std::thread::sleep(Duration::from_millis(10));
    }
}
fn query_actual_actor(client:&Client,source:&Path,session:u64,names:&[&str],fixture:&EvidenceFixture){
    let(ticket,reply,rx)={let(tx,rx)=mpsc::sync_channel(64);(Ticket{session,lane:Lane::Query,generation:1},tx,rx)};
    client.send(Command::Search{ticket,path:source.to_path_buf(),expected:None,scope:Scope::Directory,options:ViewOptions::default(),query_generation:1,cancel:Cancel::default(),reply}).unwrap();
    let revision=loop {match rx.recv_timeout(Duration::from_secs(15)).unwrap(){
        DirectoryUpdate::View(view)=>{assert_eq!(view.total,names.len());assert!(matches!(view.state,LoadState::Complete|LoadState::Empty));break view.revision},
        DirectoryUpdate::Error{message,..}=>panic!("actual query failed: {message}"),_=>{}
    }};
    client.send(Command::Directory(DirectoryCommand::Page{ticket,revision,start:0})).unwrap();
    loop {match rx.recv_timeout(Duration::from_secs(15)).unwrap(){
        DirectoryUpdate::Page{rows,..}=>{let mut actual=rows.iter().map(|r|r.entry.name.clone()).collect::<Vec<_>>();actual.sort();let mut expected=names.iter().map(|n|n.to_string()).collect::<Vec<_>>();expected.sort();assert_eq!(actual,expected);fixture.record(format!("ACTUAL_QUERY session={session} entries={actual:?}"));break},
        DirectoryUpdate::Error{message,..}=>panic!("actual page failed: {message}"),_=>{}
    }};
    client.send(Command::Directory(DirectoryCommand::Close(session))).unwrap();
}
#[test]
#[ignore="owned Windows fixture only; >512 MiB metadata padding + real actor End/query/reopen, not a filesystem scale benchmark"]
fn large_database_actual_actor_end_query_and_reopen(){
    run_fixture("capacity-real-end",|fixture| {require_headroom(fixture);
    let cache=fixture.dir.join("cache");let source=fixture.dir.join("owned-files");std::fs::create_dir(&cache).unwrap();std::fs::create_dir(&source).unwrap();
    for name in ["one.txt","two.txt","three.txt"]{std::fs::write(source.join(name),b"owned actual file").unwrap();}
    let store=Store::open_with_scope(&cache,inspect_scope(&cache)).unwrap();assert!(store.db.automatic_growth_ready());
    for id in 0..520 {store.db.execute("INSERT INTO metadata(key,value) VALUES(?,zeroblob(1048576))",[format!("capacity-actor-padding:{id}")]).unwrap();if id%64==0{fixture.record(format!("metadata_padding_rows={}",id+1));}}
    checkpoint(&store.db);let bytes=std::fs::metadata(cache.join("index-v4.sqlite")).unwrap().len();assert!(bytes>512*1024*1024);
    fixture.record(format!("main_bytes={bytes}; 520 MiB metadata padding, not indexed filesystem payload; three real source files; no quota override"));drop(store);
    let(client,actor)=persistent_private_actor(&cache,&source);client.send(Command::Register(source.clone())).unwrap();
    wait_complete(&client,&source,3,&fixture);query_actual_actor(&client,&source,990902,&["one.txt","two.txt","three.txt"],&fixture);
    drop(client);actor.join().unwrap();fixture.record("first actual actor joined after Complete/End and query");
    // Force a nonempty stale-row cleanup on the real second Scan::End.
    std::fs::remove_file(source.join("two.txt")).unwrap();
    let(client,actor)=persistent_private_actor(&cache,&source);client.send(Command::Register(source.clone())).unwrap();
    wait_complete(&client,&source,2,&fixture);query_actual_actor(&client,&source,990903,&["one.txt","three.txt"],&fixture);
    drop(client);actor.join().unwrap();fixture.record("reopened actual actor joined after stale-row End cleanup and query");
    let store=Store::open_with_scope(&cache,inspect_scope(&cache)).unwrap();
    assert_eq!(store.db.query_row("SELECT count(*) FROM entry",[],|r|r.get::<_,u64>(0)).unwrap(),2);
    assert_eq!(store.db.query_row("SELECT sum(length(value)) FROM metadata WHERE key LIKE 'capacity-actor-padding:%'",[],|r|r.get::<_,u64>(0)).unwrap(),520*1024*1024);
    assert_eq!(store.db.query_row("PRAGMA quick_check",[],|r|r.get::<_,String>(0)).unwrap(),"ok");
    assert_eq!(storage_budget::inspect(&store.db).unwrap().revision.configured_pages,None);
    fixture.record("ACTUAL_END_ACCEPTANCE PASS; large main DB; 3 then 2 real indexed files; actual run/End/query/reopen; private source reads; combined capability is test-only");
    drop(store);
    });
}
