//! Exclusion regressions use only freshly-owned tiny files and private SQLite databases.
use super::*;
use exclusions::{Kind, NameTarget, Rule, Snapshot};
use management::{Action, Status};

fn rule(id: u64, volume: Option<u64>, kind: Kind) -> Rule { Rule { id, volume, kind } }
fn pattern(id: u64, pattern: &str, target: NameTarget) -> Rule {
    rule(id, None, Kind::NameGlob { pattern: pattern.into(), target })
}
fn compiled(rules: Vec<Rule>) -> Arc<exclusions::Compiled> {
    let fixture = Fixture::new("matcher");
    let mut store = Store::open(&fixture.0.join("cache")).unwrap();
    exclusions::replace(&mut store, &mut HashMap::new(), 0, rules).unwrap();
    store.exclusions.clone()
}
struct Fixture(PathBuf);
impl Fixture {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!("fm-exclusions-{label}-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        for dir in ["a/cache", "a/cache2", "a/build/deep", "b"] { std::fs::create_dir_all(path.join(dir)).unwrap(); }
        for name in ["a/needle-keep.txt", "a/needle-skip.tmp", "a/cache/needle-secret.txt", "a/cache2/needle-neighbor.txt",
            "a/build/needle-hidden.txt", "a/build/deep/needle-deep.txt", "b/needle-other.txt"] {
            std::fs::write(path.join(name), b"owned exclusion fixture\n").unwrap();
        }
        Self(path)
    }
}

#[test]
fn exclusion_directory_boundaries_case_aliases_and_volume_scopes() {
    let c = compiled(vec![rule(1, Some(9), Kind::Directory { path: PathBuf::from(r"C:\Work\Cache") })]);
    for path in [r"C:\work\cache", r"C:\WORK\CACHE\a.txt", r"\\?\C:\Work\Cache\deep\x"] {
        assert!(c.excludes(Path::new(path), 9, true), "{path}");
        assert!(!c.excludes(Path::new(path), 8, true));
    }
    for path in [r"C:\Work\Cache2", r"D:\Work\Cache\x", r"C:\Work\x"] {
        assert!(!c.excludes(Path::new(path), 9, false), "{path}");
    }
    let c = compiled(vec![rule(1, None, Kind::Directory { path: PathBuf::from(r"\\server\share\Cache") })]);
    assert!(c.excludes(Path::new(r"\\?\UNC\server\share\Cache\x"), 5, false));
    assert!(!c.excludes(Path::new(r"\\server\share2\Cache\x"), 5, false));
}

#[test]
fn exclusion_globs_are_basenames_and_directory_matches_cover_descendants() {
    let c = compiled(vec![pattern(1, "*.TMP", NameTarget::Files), pattern(2,"build?",NameTarget::Directories),
        pattern(3,"[literal].txt",NameTarget::Files)]);
    assert!(c.excludes(Path::new(r"C:\x\a.tmp"), 1, false));
    assert!(!c.excludes(Path::new(r"C:\x\a.tmp"), 1, true));
    assert!(!c.excludes(Path::new(r"C:\x\a.tmp\keep.txt"), 1, false));
    assert!(c.excludes(Path::new(r"C:\x\build1\deep\keep.txt"), 1, false));
    assert!(c.excludes(Path::new(r"C:\x\build1"), 1, true));
    assert!(!c.excludes(Path::new(r"C:\x\build1"), 1, false));
    assert!(!c.excludes(Path::new(r"C:\x\build10\keep.txt"), 1, false));
    assert!(c.excludes(Path::new(r"C:\x\[literal].txt"), 1, false));
    assert!(!c.excludes(Path::new(r"C:\x\l.txt"), 1, false));
}

#[test]
fn exclusion_validation_and_ipc_contract_reject_ambiguous_or_unbounded_rules() {
    for path in [r"cache",r"C:cache",r"C:\x\..\y",r"C:\x\.\y",r"C:\x\*",r"\\.\PhysicalDrive0"] {
        assert!(exclusions::validate(&[rule(1,None,Kind::Directory { path: path.into() })]).is_err(),"{path}");
    }
    for glob in ["", "**", "a/b", "a\\b", "a:b", "x\0y"] {
        assert!(exclusions::validate(&[pattern(1,glob,NameTarget::Any)]).is_err());
    }
    assert!(exclusions::validate(&[pattern(0,"x",NameTarget::Any)]).is_err());
    assert!(exclusions::validate(&[pattern(1,"x",NameTarget::Any),pattern(1,"y",NameTarget::Any)]).is_err());
    let rules: Vec<_> = (1..=129).map(|id|pattern(id,"x",NameTarget::Any)).collect();
    assert!(exclusions::validate(&rules).is_err());
    let invalid = ipc::Request::Manage { request: 7, action: Action::ReplaceExclusions { expected_revision:0,rules } };
    assert!(invalid.validate().is_err());
    let request = ipc::Request::Manage { request:8,action:Action::ReplaceExclusions {
        expected_revision:42,rules:vec![pattern(2,"*.tmp",NameTarget::Files)] } };
    let encoded=ipc::encode(&request).unwrap();let decoded:ipc::Request=serde_json::from_slice(&encoded).unwrap();
    assert!(decoded.validate().is_ok());assert!(ipc::PROTOCOL_MINOR>=3);
    let old_status: Status=serde_json::from_str(r#"{"schema":4,"database_bytes":0,"budget_bytes":1,"roots":[]}"#).unwrap();
    assert_eq!(old_status.exclusions,Snapshot::default());
}

#[test]
fn exclusion_policy_transaction_is_atomic_and_preserves_unaffected_or_paused_roots() {
    let f=Fixture::new("atomic");let cache=f.0.join("cache");let mut store=Store::open(&cache).unwrap();let mut roots=HashMap::new();
    for root in [f.0.join("a"),f.0.join("b")] { register(&store,&mut roots,root).unwrap(); }
    let a=f.0.join("a");let b=f.0.join("b");let epoch_a=roots[&a].epoch;let epoch_b=roots[&b].epoch;
    let source=fm_platform_windows::inspect(&a.join("needle-keep.txt")).unwrap();
    let tx=store.db.transaction().unwrap();entry_ingest::entry(&tx,&source,&a,epoch_a).unwrap();tx.commit().unwrap();
    let old_cancel=roots[&a].scan_cancel.clone();
    let rules=vec![rule(1,None,Kind::Directory{path:a.join("cache")})];
    store.db.execute_batch("CREATE TRIGGER reject_rule_purge BEFORE DELETE ON entry BEGIN SELECT RAISE(ABORT,'fixture rejection'); END;").unwrap();
    assert!(exclusions::replace(&mut store,&mut roots,0,rules.clone()).is_err());
    assert_eq!(store.exclusions.snapshot.revision,0);assert_eq!(roots[&a].epoch,epoch_a);assert!(!old_cancel.is_cancelled());
    assert_eq!(store.db.query_row("SELECT count(*) FROM index_exclusions",[],|r|r.get::<_,usize>(0)).unwrap(),0);
    assert_eq!(store.db.query_row("SELECT count(*) FROM entry",[],|r|r.get::<_,usize>(0)).unwrap(),1);
    store.db.execute_batch("DROP TRIGGER reject_rule_purge").unwrap();
    roots.get_mut(&a).unwrap().build_paused=true;roots.get_mut(&a).unwrap().queued=false;
    exclusions::replace(&mut store,&mut roots,0,rules.clone()).unwrap();
    assert!(old_cancel.is_cancelled());assert_eq!(roots[&a].epoch,epoch_a+1);assert_eq!(roots[&b].epoch,epoch_b);
    assert!(!roots[&a].queued);assert!(roots[&a].build_paused);
    assert!(exclusions::replace(&mut store,&mut roots,0,vec![]).unwrap_err().starts_with("exclusions/stale-revision"));
    exclusions::replace(&mut store,&mut roots,1,rules.clone()).unwrap();assert_eq!(store.exclusions.snapshot.revision,1);
    drop(store);let reopened=Store::open(&cache).unwrap();assert_eq!(reopened.exclusions.snapshot.rules,rules);
    assert_eq!(reopened.exclusions.snapshot.revision,1);
    assert_eq!(std::fs::read(&source.file.path).unwrap(),b"owned exclusion fixture\n");
}

trait Sender { fn send(&self, command:Command)->Result<(),String>; }
impl Sender for Client { fn send(&self, command:Command)->Result<(),String> { Client::send(self,command) } }
impl Sender for ipc::broker::Client { fn send(&self, command:Command)->Result<(),String> { ipc::broker::Client::send(self,command) } }
fn manage(client:&impl Sender,action:Action)->Result<Status,String> {
    let (reply,rx)=mpsc::sync_channel(1);client.send(Command::Manage{request:1,action,reply}).unwrap();
    rx.recv_timeout(Duration::from_secs(15)).unwrap().result
}
fn search(client:&impl Sender,path:PathBuf,scope:Scope,session:u64)->(Ticket,Cancel,Receiver<DirectoryUpdate>) {
    let ticket=Ticket{session,lane:Lane::Directory,generation:1};let cancel=Cancel::default();let(reply,rx)=mpsc::sync_channel(RESPONSE_QUEUE);
    client.send(Command::Search {ticket,path,expected:None,scope,options:ViewOptions{query:Some("needle".into()),..Default::default()},query_generation:1,cancel:cancel.clone(),reply}).unwrap();
    (ticket,cancel,rx)
}
fn settled(client:&impl Sender,rx:&Receiver<DirectoryUpdate>,ticket:Ticket,total:usize,min_revision:u64)->(u64,Vec<DirectoryRow>) {
    let deadline=Instant::now()+Duration::from_secs(20);let mut revision=0;let mut latest=String::new();
    while Instant::now()<deadline {
        match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(DirectoryUpdate::View(view))=>{
                latest=format!("total={} revision={} state={:?}",view.total,view.revision,view.state);
                if view.total==total && view.revision>min_revision && matches!(view.state,LoadState::Complete|LoadState::Empty|LoadState::Partial(_)) {
                    revision=view.revision;client.send(Command::Directory(DirectoryCommand::Page{ticket,revision,start:0})).unwrap();
                }
            }
            Ok(DirectoryUpdate::Page{revision:got,rows,..}) if revision!=0 && got==revision && rows.len()==total=>return(revision,rows),
            Ok(DirectoryUpdate::Error{message,..})=>panic!("{message}"),
            _=>{}
        }
    }
    panic!("did not settle expected={total} min_revision={min_revision}: {latest}")
}
fn policy(f:&Fixture)->Vec<Rule> {
    vec![rule(1,None,Kind::Directory{path:f.0.join("a/cache")}),pattern(2,"*.tmp",NameTarget::Files),pattern(3,"build",NameTarget::Directories)]
}

#[test]
fn exclusion_actor_scopes_updates_stale_capture_and_rule_removal_are_consistent() {
    let f=Fixture::new("actor");let client=Client::start(f.0.join("cache")).unwrap();
    for root in ["a","b"] {manage(&client,Action::Register(fm_platform_windows::locate(&f.0.join(root)).unwrap())).unwrap();}
    let(d,_,drx)=search(&client,f.0.join("a"),Scope::Directory,70001);
    let(s,_,srx)=search(&client,f.0.join("a"),Scope::Subtree,70002);
    let(g,_,grx)=search(&client,f.0.join("a"),Scope::Global,70003);
    let(old_revision,old_rows)=settled(&client,&srx,s,6,0);
    settled(&client,&drx,d,2,0);settled(&client,&grx,g,7,0);
    let status=manage(&client,Action::ReplaceExclusions{expected_revision:0,rules:policy(&f)}).unwrap();assert_eq!(status.exclusions.revision,1);
    let(reply,rx)=mpsc::sync_channel(1);
    client.send(Command::Directory(DirectoryCommand::Capture{ticket:s,revision:old_revision,request:17,one:Some(old_rows[0].id),reply})).unwrap();
    assert!(matches!(rx.recv_timeout(Duration::from_secs(5)).unwrap(),DirectoryUpdate::Captured{result:Err(_),..}));
    let(r,rows)=settled(&client,&srx,s,2,old_revision);
    let mut names:Vec<_>=rows.iter().map(|r|r.entry.name.as_str()).collect();names.sort();assert_eq!(names,vec!["needle-keep.txt","needle-neighbor.txt"]);
    settled(&client,&drx,d,1,0);settled(&client,&grx,g,3,0);
    client.send(Command::Directory(DirectoryCommand::Close(d.session))).unwrap();
    client.send(Command::Directory(DirectoryCommand::Close(g.session))).unwrap();
    drop(drx);drop(grx);
    // Additions under an excluded directory stay absent, while adjacent allowed additions appear.
    let hidden=f.0.join("a/cache/needle-new.txt");let visible=f.0.join("a/needle-added.txt");
    std::fs::write(&hidden,b"owned hidden").unwrap();std::fs::write(&visible,b"owned visible").unwrap();
    client.send(Command::Changed(vec![hidden.clone(),visible.clone()])).unwrap();
    let(r,_)=settled(&client,&srx,s,3,r);
    // Renaming an indexed file into an excluded subtree removes its old row.
    let from=f.0.join("a/needle-keep.txt");let to=f.0.join("a/cache/needle-moved.txt");std::fs::rename(&from,&to).unwrap();
    client.send(Command::Changed(vec![from,to.clone()])).unwrap();let(r,_)=settled(&client,&srx,s,2,r);
    // Rule modification and deletion restore previously skipped metadata by a bounded root rebuild.
    manage(&client,Action::ReplaceExclusions{expected_revision:1,rules:vec![pattern(2,"*.tmp",NameTarget::Files)]}).unwrap();
    let(r,_)=settled(&client,&srx,s,7,r);
    manage(&client,Action::ReplaceExclusions{expected_revision:2,rules:vec![]}).unwrap();
    settled(&client,&srx,s,8,r);
    assert!(hidden.exists()&&to.exists()&&visible.exists());
}

#[test]
fn exclusion_scan_prunes_directories_and_cancellation_does_not_publish_matches() {
    let f=Fixture::new("scan");let root=fm_platform_windows::locate(&f.0.join("a")).unwrap();
    let rules=compiled(policy(&f));let(tx,rx)=mpsc::sync_channel(32);
    let paths: Vec<PathBuf> = std::fs::read_dir(&root.path).unwrap()
        .map(|entry| entry.unwrap().path()).collect();
    scan(root.clone(),10,Some(paths.clone()),tx,f.0.join("cache"),Cancel::default(),rules.clone(),ReadScope::ordinary());
    let mut names=Vec::new();let mut terminal=false;
    for event in rx {
        match event { Scan::Batch{entries,..}=>names.extend(entries.into_iter().map(|e|e.name)),
            Scan::End{state,..}=>{assert!(matches!(state,LoadState::Complete));terminal=true;},_=>{} }
    }
    names.sort();assert_eq!(names,vec!["cache2","needle-keep.txt","needle-neighbor.txt"]);assert!(terminal);
    let cancel=Cancel::default();cancel.cancel();let(tx,rx)=mpsc::sync_channel(32);
    scan(root,11,Some(paths),tx,f.0.join("cache"),cancel,rules,ReadScope::ordinary());
    let events:Vec<_>=rx.into_iter().collect();assert!(!events.iter().any(|e|matches!(e,Scan::Batch{..})));
    assert!(events.iter().any(|e|matches!(e,Scan::End{state:LoadState::Cancelled,..})));
}

#[test]
fn exclusion_corrupt_persisted_policy_fails_closed() {
    let f=Fixture::new("corrupt");let cache=f.0.join("cache");let store=Store::open(&cache).unwrap();
    store.db.execute("INSERT INTO index_exclusions VALUES(1,?)",[r#"{"schema":99,"revision":0,"rules":[]}"#]).unwrap();drop(store);
    assert!(Store::open(&cache).is_err());
}

#[test]
fn exclusion_rule_change_preserves_user_cancel_until_explicit_resume() {
    let f=Fixture::new("cancelled-query");let client=Client::start(f.0.join("cache")).unwrap();
    for root in ["a","b"] {manage(&client,Action::Register(fm_platform_windows::locate(&f.0.join(root)).unwrap())).unwrap();}
    let(ticket,cancel,rx)=search(&client,f.0.join("a"),Scope::Global,70004);
    settled(&client,&rx,ticket,7,0);cancel.cancel();
    manage(&client,Action::ReplaceExclusions{expected_revision:0,rules:vec![rule(1,None,Kind::Directory{path:f.0.join("a/cache")})]}).unwrap();
    let deadline=Instant::now()+Duration::from_secs(10);let mut cancelled=false;
    while Instant::now()<deadline {
        if let Ok(DirectoryUpdate::View(v))=rx.recv_timeout(Duration::from_millis(100)) {
            if matches!(v.state,LoadState::Cancelled) {assert_eq!(v.total,1);cancelled=true;break;}
        }
    }
    assert!(cancelled);assert!(cancel.is_cancelled());
    let resumed=Ticket{generation:ticket.generation+1,..ticket};
    client.send(Command::Resume{ticket:resumed,cancel:Cancel::default()}).unwrap();
    settled(&client,&rx,resumed,6,0);
}

struct OwnedWorker(ipc::broker::Client);
impl Drop for OwnedWorker {
    fn drop(&mut self) {
        self.0.shutdown();let deadline=Instant::now()+Duration::from_secs(5);
        while self.0.metrics().pid!=0 && Instant::now()<deadline {thread::sleep(Duration::from_millis(20));}
    }
}
#[test]
#[ignore = "requires a freshly built private worker in FM_EXCLUSIONS_WORKER"]
fn exclusion_real_ipc_persistence_restart_and_removal() {
    let worker=PathBuf::from(std::env::var_os("FM_EXCLUSIONS_WORKER").expect("private worker executable"));
    assert!(worker.is_file());let f=Fixture::new("ipc");let cache=f.0.join("cache");
    let owned=OwnedWorker(ipc::broker::Client::start(cache.clone(),worker.clone()).unwrap());let client=&owned.0;
    manage(client,Action::Register(fm_platform_windows::locate(&f.0.join("a")).unwrap())).unwrap();
    manage(client,Action::ReplaceExclusions{expected_revision:0,rules:policy(&f)}).unwrap();
    let(ticket,_,rx)=search(client,f.0.join("a"),Scope::Subtree,70005);settled(client,&rx,ticket,2,0);
    let first_pid=client.metrics().pid;assert_ne!(first_pid,0);drop(owned);drop(rx);
    let owned=OwnedWorker(ipc::broker::Client::start(cache,worker).unwrap());let client=&owned.0;
    let saved=manage(client,Action::Inspect).unwrap();assert_eq!(saved.exclusions.revision,1);assert_eq!(saved.exclusions.rules,policy(&f));
    let(ticket,_,rx)=search(client,f.0.join("a"),Scope::Subtree,70006);let(r,_)=settled(client,&rx,ticket,2,0);
    assert_ne!(client.metrics().pid,0);
    manage(client,Action::ReplaceExclusions{expected_revision:1,rules:vec![]}).unwrap();settled(client,&rx,ticket,6,r);
    client.shutdown();let deadline=Instant::now()+Duration::from_secs(5);
    while client.metrics().pid!=0 && Instant::now()<deadline {thread::sleep(Duration::from_millis(20));}
    assert_eq!(client.metrics().pid,0);
}
