//! Ignored Windows acceptance using actual Client startup/recovery. Owned caches
//! only. Raw SQLite below is fixture setup/offline verification, never production.
use super::*;
struct Fixture {cache:PathBuf,log:PathBuf}
impl Fixture {
 fn record(&self,text:impl std::fmt::Display){use std::io::Write;let mut f=std::fs::OpenOptions::new().append(true).open(&self.log).unwrap();writeln!(f,"{text}").unwrap();f.flush().unwrap();}
}
fn fixture(label:&str,body:impl FnOnce(&Fixture)){
 let base=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture root required"));assert!(base.is_absolute());
 let cache=base.join(format!("r7-startup-{label}-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));std::fs::create_dir(&cache).unwrap();let log=cache.with_extension("log");std::fs::OpenOptions::new().create_new(true).write(true).open(&log).unwrap();let f=Fixture{cache,log};eprintln!("STARTUP_CAPACITY_EVIDENCE cache={} log={}",f.cache.display(),f.log.display());f.record("START actual Client Windows acceptance; all artifacts retained");
 match std::panic::catch_unwind(std::panic::AssertUnwindSafe(||body(&f))){Ok(())=>f.record("PASS; fixture retained for inspection"),Err(e)=>{let message=e.downcast_ref::<String>().cloned().or_else(||e.downcast_ref::<&str>().map(|v|v.to_string())).unwrap_or_else(||"nonstring panic".into());f.record(format!("PANIC {message}; all evidence retained"));std::panic::resume_unwind(e);}}
}
fn seed(f:&Fixture,quota:Option<u64>,pending:bool){
 let db=rusqlite::Connection::open(f.cache.join("index-v4.sqlite")).unwrap();db.create_collation("FM_NATURAL",fm_directory::catalog::natural).unwrap();db.execute_batch(include_str!("path_storage/legacy_v4.sql")).unwrap();
 db.execute("INSERT INTO entry(id,path,parent,root,epoch,json,namekey,pathkey,scopepath,ext,dir,size,modified,identity,pathtext) VALUES(7,X'07','0078003a005c0064',X'00',3,'{}','ownedneedle7','x','0078003a005c0064005c0068','txt',0,31,42,'9:7','X')",[]).unwrap();
 db.execute("INSERT INTO metadata VALUES('owned_recovery_payload',123456)",[]).unwrap();
 if let Some(pages)=quota {db.execute("INSERT INTO metadata VALUES('main_budget_pages',?)",[pages]).unwrap();}
 if pending {db.execute("INSERT INTO metadata VALUES('startup_auto_pending',1)",[]).unwrap();db.execute("INSERT INTO metadata VALUES('main_budget_pages_previous',131072)",[]).unwrap();}
 let journal=std::env::var("FM_CAPACITY_TEST_JOURNAL").unwrap_or_else(|_|"DELETE".into());assert!(matches!(journal.as_str(),"DELETE"|"WAL"),"test journal must be DELETE or WAL");
 let actual:String=db.query_row(&format!("PRAGMA journal_mode={journal}"),[],|r|r.get(0)).unwrap();assert!(actual.eq_ignore_ascii_case(&journal));
 f.record(format!("SEEDED legacy schema4 journal={actual} quota={quota:?} pending={pending} entry_id=7"));
}
fn manage(c:&Client,a:management::Action,f:&Fixture)->management::Status{
 let(tx,rx)=mpsc::sync_channel(1);c.send(Command::Manage{request:7707,action:a,reply:tx}).unwrap();let reply=rx.recv_timeout(Duration::from_secs(30)).unwrap();assert_eq!(reply.request,7707);let status=reply.result.unwrap();f.record(format!("STATUS {status:?}"));status
}
fn reject_work(c:&Client,f:&Fixture){
 assert!(c.send(Command::Register(f.cache.clone())).is_err());let(tx,_rx)=mpsc::sync_channel(1);
 assert!(c.send(Command::Search{ticket:Ticket{session:7707,lane:Lane::Query,generation:1},path:f.cache.clone(),expected:None,scope:Scope::Directory,options:ViewOptions::default(),query_generation:1,cancel:Cancel::default(),reply:tx}).is_err());f.record("Register and Search rejected synchronously while recovery-only");
}
fn stopped(c:Client,f:&Fixture){
 drop(c);let deadline=Instant::now()+Duration::from_secs(15);
 loop {use std::os::windows::fs::OpenOptionsExt;let mut opts=std::fs::OpenOptions::new();opts.read(true).write(true).share_mode(0);if let Ok(owner)=opts.open(f.cache.join("owner.lock")){drop(owner);break;}assert!(Instant::now()<deadline,"actor did not release owner lock");std::thread::sleep(Duration::from_millis(20));}
}
fn verify(f:&Fixture,schema:u64,quota:Option<u64>,pending:bool){
 use rusqlite::OptionalExtension;
 let db=rusqlite::Connection::open_with_flags(f.cache.join("index-v4.sqlite"),rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
 let value=|key:&str|db.query_row("SELECT value FROM metadata WHERE key=?",[key],|r|r.get::<_,u64>(0)).optional().unwrap();assert_eq!(value("schema"),Some(schema));assert_eq!(value("main_budget_pages"),quota);assert_eq!(value("startup_auto_pending"),pending.then_some(1));assert_eq!(value("owned_recovery_payload"),Some(123456));
 assert_eq!(db.query_row("SELECT id FROM entry WHERE id=7",[],|r|r.get::<_,u64>(0)).unwrap(),7);assert_eq!(db.query_row("PRAGMA quick_check",[],|r|r.get::<_,String>(0)).unwrap(),"ok");f.record(format!("OFFLINE_VERIFY schema={schema} quota={quota:?} pending={pending} entry7 preserved"));
}
#[test]
#[ignore="actual Windows native factory; explicit owned FM_PRIVATE_READ_TEST_ROOT required"]
fn actual_client_exhausted_quota_recovery_preserves_records(){fixture("exhausted",|f|{
 seed(f,Some(1),false);let c=Client::start(f.cache.clone()).unwrap();let first=manage(&c,management::Action::Inspect,f);assert!(first.startup_recovery.is_some());assert!(first.roots.is_empty());assert_eq!(first.configured_budget_bytes,Some(4096));reject_work(&c,f);
 let(tx,rx)=mpsc::sync_channel(1);c.send(Command::Manage{request:7709,action:management::Action::KeepQuotaAndRetry{expected_budget_bytes:first.budget_bytes},reply:tx}).unwrap();let refused=rx.recv_timeout(Duration::from_secs(30)).unwrap();assert_eq!(refused.request,7709);assert!(refused.result.is_err());f.record(format!("EXHAUSTED_KEEP_REFUSED {refused:?}"));
 let retained=manage(&c,management::Action::Inspect,f);assert!(retained.startup_recovery.is_some());assert_eq!(retained.configured_budget_bytes,first.configured_budget_bytes);
 let done=manage(&c,management::Action::UseAutomaticCapacity{expected_budget_bytes:retained.budget_bytes},f);assert!(done.startup_recovery.is_none());assert!(done.automatic_capacity);assert_eq!(done.configured_budget_bytes,None);assert!(manage(&c,management::Action::Inspect,f).startup_recovery.is_none());stopped(c,f);verify(f,5,None,false);
 let c=Client::start(f.cache.clone()).unwrap();assert!(manage(&c,management::Action::Inspect,f).startup_recovery.is_none());stopped(c,f);verify(f,5,None,false);
});}
#[test]
#[ignore="actual Windows native factory; explicit owned FM_PRIVATE_READ_TEST_ROOT required"]
fn actual_client_pending_auto_restart_remains_management_only(){fixture("pending",|f|{
 seed(f,None,true);let c=Client::start(f.cache.clone()).unwrap();let s=manage(&c,management::Action::Inspect,f);assert!(s.startup_recovery.is_some());assert!(s.automatic_capacity);reject_work(&c,f);stopped(c,f);verify(f,4,None,true);
 let c=Client::start(f.cache.clone()).unwrap();let s=manage(&c,management::Action::Inspect,f);assert!(s.startup_recovery.is_some());let done=manage(&c,management::Action::UseAutomaticCapacity{expected_budget_bytes:s.budget_bytes},f);assert!(done.startup_recovery.is_none());stopped(c,f);verify(f,5,None,false);
});}
#[test]
#[ignore="actual Windows native factory; explicit owned FM_PRIVATE_READ_TEST_ROOT required"]
fn actual_inspect_store_cannot_mutate_recovery_policy(){fixture("inspect",|f|{
 seed(f,Some(131072),false);let read_scope::ReadBinding::Private{roots,..}=ReadScope::private(vec![f.cache.clone()]).unwrap().binding() else{unreachable!()};let scope=ReadScope::from_binding(read_scope::ReadBinding::InspectStore{version:1,cache:roots[0].clone()}).unwrap();let c=Client::start_with_read_scope(f.cache.clone(),None,scope).unwrap();let s=manage(&c,management::Action::Inspect,f);assert!(s.startup_recovery.is_some());
 for action in [management::Action::UseAutomaticCapacity{expected_budget_bytes:s.budget_bytes},management::Action::KeepQuotaAndRetry{expected_budget_bytes:s.budget_bytes}]{let(tx,_rx)=mpsc::sync_channel(1);assert!(c.send(Command::Manage{request:7708,action,reply:tx}).is_err());}
 stopped(c,f);verify(f,4,Some(131072),false);
});}

#[test]
#[ignore="actual Windows native factory; explicit owned FM_PRIVATE_READ_TEST_ROOT required"]
fn actual_client_unreviewed_quota_with_headroom_requires_explicit_keep(){fixture("keep",|f|{
 seed(f,Some(131072),false);
 let pages={use rusqlite::OptionalExtension;let db=rusqlite::Connection::open(f.cache.join("index-v4.sqlite")).unwrap();let count=db.query_row("PRAGMA page_count",[],|r|r.get::<_,u64>(0)).unwrap();let pages=count+32;db.execute("UPDATE metadata SET value=? WHERE key='main_budget_pages'",[pages]).unwrap();assert_eq!(db.query_row("SELECT value FROM metadata WHERE key='startup_quota_review_v1'",[],|r|r.get::<_,u64>(0)).optional().unwrap(),None);f.record(format!("UNREVIEWED quota_pages={pages} allocated_pages={count} headroom_pages=32"));pages};
 let c=Client::start(f.cache.clone()).unwrap();let s=manage(&c,management::Action::Inspect,f);assert!(s.startup_recovery.is_some());assert!(!s.automatic_capacity);reject_work(&c,f);
 let done=manage(&c,management::Action::KeepQuotaAndRetry{expected_budget_bytes:s.budget_bytes},f);assert!(done.startup_recovery.is_none());assert!(!done.automatic_capacity);assert_eq!(done.configured_budget_bytes,s.configured_budget_bytes);stopped(c,f);verify(f,5,Some(pages),false);
 {let db=rusqlite::Connection::open_with_flags(f.cache.join("index-v4.sqlite"),rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();assert_eq!(db.query_row("SELECT value FROM metadata WHERE key='startup_quota_review_v1'",[],|r|r.get::<_,u64>(0)).unwrap(),pages);}
 let c=Client::start(f.cache.clone()).unwrap();assert!(manage(&c,management::Action::Inspect,f).startup_recovery.is_none());stopped(c,f);verify(f,5,Some(pages),false);
});}
