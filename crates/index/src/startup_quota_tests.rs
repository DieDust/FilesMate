use super::*;
struct Protected;
 impl crate::guarded_sql::Admission for Protected{
  // Explicit synthetic admission: policy tests do not attest Windows VFS protection.
  fn before_open(&self,_:&std::path::Path,_:Option<&str>)->Result<(),String>{Ok(())}
  fn automatic_growth_ready(&self)->bool{true}
  fn before(&self,_:&crate::guarded_sql::WriteRequest<'_>)->Result<(),String>{Ok(())}
 }
fn db()->Connection{
 let db=Connection::open_in_memory_with_admission(std::sync::Arc::new(Protected)).unwrap();
 db.execute_batch(include_str!("storage_schema.sql")).unwrap();storage_budget::install(&db).unwrap();db
}
fn quota(db:&Connection,pages:u64){db.execute("INSERT INTO metadata VALUES('main_budget_pages',?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",[pages]).unwrap();storage_budget::install(db).unwrap();}
#[test]fn fresh_missing_and_saved_values_preserve_intent(){
 let fresh=Connection::open_in_memory().unwrap();assert_eq!(inspect(&fresh).unwrap(),None);
 let mut db=db();assert_eq!(inspect(&db).unwrap(),None);
 for pages in [131072,173333]{quota(&db,pages);let before=db.total_changes();let r=inspect(&db).unwrap().unwrap();assert_eq!(r.reason,Reason::ExplicitReview);assert_eq!(db.total_changes(),before);
 let permit=keep_quota_and_retry(&db,r.budget.budget_bytes().unwrap()).unwrap();assert_eq!(inspect(&db).unwrap().unwrap().reason,Reason::ExplicitReview);finish(&mut db,permit).unwrap();assert_eq!(inspect(&db).unwrap(),None);assert_eq!(marker(&db,"main_budget_pages").unwrap(),Some(pages));}
}
#[test]fn reviewed_exhausted_quota_still_requires_recovery(){let db=db();quota(&db,1);db.execute("INSERT INTO metadata VALUES('startup_quota_review_v1',1)",[]).unwrap();let r=inspect(&db).unwrap().unwrap();assert_eq!(r.reason,Reason::Exhausted);assert!(r.budget.page_count>1);assert_eq!(r.budget.revision.configured_pages,Some(1));}
#[test]fn automatic_pending_survives_failed_initialization_and_finishes_only_after_schema5(){
 let mut db=db();quota(&db,131072);db.execute("UPDATE metadata SET value=4 WHERE key='schema'",[]).unwrap();let old=storage_budget::inspect(&db).unwrap();let permit=use_automatic(&mut db,old.budget_bytes().unwrap()).unwrap();
 assert_eq!(marker(&db,"main_budget_pages").unwrap(),None);assert_eq!(marker(&db,"main_budget_pages_previous").unwrap(),Some(131072));assert_eq!(inspect(&db).unwrap().unwrap().reason,Reason::AutoMigrationPending);
 assert!(finish(&mut db,permit).is_err());assert_eq!(inspect(&db).unwrap().unwrap().reason,Reason::AutoMigrationPending);
 let current=storage_budget::inspect(&db).unwrap();let permit=use_automatic(&mut db,current.budget_bytes().unwrap()).unwrap();db.execute("UPDATE metadata SET value=5 WHERE key='schema'",[]).unwrap();finish(&mut db,permit).unwrap();assert_eq!(inspect(&db).unwrap(),None);assert_eq!(marker(&db,"startup_auto_pending").unwrap(),None);
}
#[test]fn pending_marker_and_policy_clear_are_one_atomic_transaction(){
 let mut db=db();quota(&db,131072);let old=storage_budget::inspect(&db).unwrap();
 db.execute_batch("CREATE TRIGGER deny_pending BEFORE INSERT ON metadata WHEN new.key='startup_auto_pending' BEGIN SELECT RAISE(ABORT,'pending marker denied'); END").unwrap();
 assert!(use_automatic(&mut db,old.budget_bytes().unwrap()).is_err());assert!(!db.must_close());assert_eq!(storage_budget::inspect(&db).unwrap().revision,old.revision);assert_eq!(marker(&db,"startup_auto_pending").unwrap(),None);assert_eq!(marker(&db,"main_budget_pages_previous").unwrap(),None);
}
#[test]fn marker_finish_failure_preserves_pending_and_automatic_policy(){
 let mut db=db();quota(&db,131072);let old=storage_budget::inspect(&db).unwrap();let permit=use_automatic(&mut db,old.budget_bytes().unwrap()).unwrap();db.execute_batch("CREATE TRIGGER deny_finish BEFORE DELETE ON metadata WHEN old.key='startup_auto_pending' BEGIN SELECT RAISE(ABORT,'finish denied'); END").unwrap();assert!(finish(&mut db,permit).is_err());assert!(!db.must_close());assert_eq!(inspect(&db).unwrap().unwrap().reason,Reason::AutoMigrationPending);assert_eq!(marker(&db,"main_budget_pages").unwrap(),None);
}
#[test]fn invalid_schema_markers_stale_and_unprotected_mutations_refuse(){
 let mut db=db();quota(&db,131072);let old=storage_budget::inspect(&db).unwrap();assert!(keep_quota_and_retry(&db,old.budget_bytes().unwrap()+4096).is_err());assert!(use_automatic(&mut db,old.budget_bytes().unwrap()+4096).is_err());
 db.execute("INSERT INTO metadata VALUES('startup_auto_pending',2)",[]).unwrap();assert!(inspect(&db).is_err());db.execute("DELETE FROM metadata WHERE key='startup_auto_pending'",[]).unwrap();db.execute("UPDATE metadata SET value=99 WHERE key='schema'",[]).unwrap();assert!(inspect(&db).is_err());
 let private=Connection::open_in_memory().unwrap();assert!(keep_quota_and_retry(&private,1).is_err());
}

#[test]fn on_disk_pending_and_review_survive_reopen(){
 let dir=std::env::temp_dir().join(format!("fm-r7-startup-policy-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));std::fs::create_dir(&dir).unwrap();let path=dir.join("owned.sqlite");eprintln!("startup policy fixture: {} (retained on failure)",dir.display());
 let open=||Connection::open_with_admission(&path,std::sync::Arc::new(Protected)).unwrap();
 {let db=open();db.execute_batch(include_str!("storage_schema.sql")).unwrap();db.execute("INSERT INTO metadata VALUES('owned_old_payload',123456)",[]).unwrap();quota(&db,131072);let review=inspect(&db).unwrap().unwrap();let _permit=keep_quota_and_retry(&db,review.budget.budget_bytes().unwrap()).unwrap();/* simulate initialization failure: no finish */}
 {let mut db=open();storage_budget::install(&db).unwrap();assert_eq!(inspect(&db).unwrap().unwrap().reason,Reason::ExplicitReview);let budget=storage_budget::inspect(&db).unwrap();let _permit=use_automatic(&mut db,budget.budget_bytes().unwrap()).unwrap();/* committed automatic, interrupted migration */}
 {let mut db=open();storage_budget::install(&db).unwrap();assert_eq!(inspect(&db).unwrap().unwrap().reason,Reason::AutoMigrationPending);assert_eq!(marker(&db,"owned_old_payload").unwrap(),Some(123456));assert_eq!(marker(&db,"main_budget_pages_previous").unwrap(),Some(131072));let b=storage_budget::inspect(&db).unwrap();let permit=use_automatic(&mut db,b.budget_bytes().unwrap()).unwrap();finish(&mut db,permit).unwrap();}
 {let mut db=open();assert_eq!(inspect(&db).unwrap(),None);quota(&db,173333);let b=storage_budget::inspect(&db).unwrap();let permit=keep_quota_and_retry(&db,b.budget_bytes().unwrap()).unwrap();finish(&mut db,permit).unwrap();}
 {let db=open();assert_eq!(inspect(&db).unwrap(),None);assert_eq!(marker(&db,"main_budget_pages").unwrap(),Some(173333));assert_eq!(marker(&db,"owned_old_payload").unwrap(),Some(123456));assert_eq!(db.query_row("PRAGMA quick_check",[],|r|r.get::<_,String>(0)).unwrap(),"ok");}
 std::fs::remove_dir_all(dir).unwrap();
}

#[test]fn silently_ignored_pending_marker_cannot_commit_policy_clear(){
 let mut db=db();quota(&db,131072);let old=storage_budget::inspect(&db).unwrap();db.execute_batch("CREATE TRIGGER ignore_pending BEFORE INSERT ON metadata WHEN new.key='startup_auto_pending' BEGIN SELECT RAISE(IGNORE); END").unwrap();assert!(use_automatic(&mut db,old.budget_bytes().unwrap()).is_err());assert!(!db.must_close());assert_eq!(storage_budget::inspect(&db).unwrap().revision,old.revision);assert_eq!(marker(&db,"main_budget_pages_previous").unwrap(),None);
}

#[test]fn exhausted_keep_refuses_before_any_sql_mutation_or_migration(){
 let db=db();let allocated=storage_budget::inspect(&db).unwrap().page_count;
 for pages in [1,allocated] {quota(&db,pages);let old=storage_budget::inspect(&db).unwrap();let changes=db.total_changes();
 let error=keep_quota_and_retry(&db,old.budget_bytes().unwrap()).unwrap_err();assert!(!error.close_writer);assert!(!db.must_close());assert_eq!(db.total_changes(),changes);assert_eq!(storage_budget::inspect(&db).unwrap(),old);assert_eq!(marker(&db,"startup_quota_review_v1").unwrap(),None);assert_eq!(inspect(&db).unwrap().unwrap().reason,Reason::ExplicitReview);}
}

#[test]fn silently_ignored_finish_marker_cannot_complete_review(){
 let mut db=db();quota(&db,131072);let old=storage_budget::inspect(&db).unwrap();let permit=keep_quota_and_retry(&db,old.budget_bytes().unwrap()).unwrap();db.execute_batch("CREATE TRIGGER ignore_review BEFORE INSERT ON metadata WHEN new.key='startup_quota_review_v1' BEGIN SELECT RAISE(IGNORE); END").unwrap();assert!(finish(&mut db,permit).is_err());assert!(!db.must_close());assert_eq!(inspect(&db).unwrap().unwrap().reason,Reason::ExplicitReview);assert_eq!(marker(&db,"startup_quota_review_v1").unwrap(),None);
}
/// Controlled progress-handler interruption at actual COMMIT execution. This is
/// not a native disk-full, VFS IOERR, or Windows acceptance claim. A child process
/// owns quarantine; production gate state is never reset for the test.
#[test]fn interrupted_finish_commit_quarantines_every_policy_api(){
 let test=concat!(module_path!(),"::interrupted_finish_commit_quarantines_every_policy_api");let name=test.split_once("::").unwrap().1;
 if std::env::var("FM_R7_COMMIT_CASE").ok().as_deref()!=Some(name){
  let out=std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact",name,"--nocapture","--test-threads=1"]).env("FM_R7_COMMIT_CASE",name).output().unwrap();assert!(out.status.success(),"{}\n{}",String::from_utf8_lossy(&out.stdout),String::from_utf8_lossy(&out.stderr));assert!(String::from_utf8_lossy(&out.stdout).contains("1 passed"));return;
 }
 let dir=std::env::temp_dir().join(format!("fm-r7-commit-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));std::fs::create_dir(&dir).unwrap();let path=dir.join("owned.sqlite");eprintln!("controlled commit fixture: {} (retained on failure)",dir.display());
 let mut db=Connection::open_with_admission(&path,std::sync::Arc::new(Protected)).unwrap();db.execute_batch(include_str!("storage_schema.sql")).unwrap();db.execute("INSERT INTO metadata VALUES('owned_old_payload',456789)",[]).unwrap();quota(&db,131072);let old=storage_budget::inspect(&db).unwrap();let permit=use_automatic(&mut db,old.budget_bytes().unwrap()).unwrap();let expected=storage_budget::inspect(&db).unwrap().budget_bytes().unwrap();
 let prepared=std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));let seen=prepared.clone();db.authorizer(Some(move|_:rusqlite::hooks::AuthContext<'_>|{seen.fetch_add(1,std::sync::atomic::Ordering::SeqCst);rusqlite::hooks::Authorization::Allow})).unwrap();
 db.progress_handler(1,Some(||crate::guarded_sql::current_io_phase()==crate::guarded_sql::IoPhase::Commit)).unwrap();
 let failed=finish(&mut db,permit).unwrap_err();assert!(failed.close_writer);assert!(db.must_close());let native=db.last_failure().unwrap();assert_eq!(native.phase,crate::guarded_sql::Phase::Commit);assert_eq!(native.end,crate::guarded_sql::End::Unknown);
 let before=prepared.load(std::sync::atomic::Ordering::SeqCst);assert!(inspect(&db).unwrap_err().close_writer);assert!(keep_quota_and_retry(&db,expected).unwrap_err().close_writer);assert!(use_automatic(&mut db,expected).unwrap_err().close_writer);assert!(finish(&mut db,Permit{configured:None,automatic:true}).unwrap_err().close_writer);assert_eq!(prepared.load(std::sync::atomic::Ordering::SeqCst),before);assert_eq!(db.last_failure().unwrap().phase,native.phase);drop(db);
 // Independent raw reopen is the external recovery oracle, never guard bypass
 // for continuing application SQL in the quarantined process.
 let raw=rusqlite::Connection::open_with_flags(&path,rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();assert_eq!(raw.query_row("SELECT value FROM metadata WHERE key='startup_auto_pending'",[],|r|r.get::<_,u64>(0)).unwrap(),1);assert_eq!(raw.query_row("SELECT value FROM metadata WHERE key='owned_old_payload'",[],|r|r.get::<_,u64>(0)).unwrap(),456789);assert_eq!(raw.query_row("SELECT count(*) FROM metadata WHERE key='main_budget_pages'",[],|r|r.get::<_,u64>(0)).unwrap(),0);assert_eq!(raw.query_row("PRAGMA quick_check",[],|r|r.get::<_,String>(0)).unwrap(),"ok");drop(raw);std::fs::remove_dir_all(dir).unwrap();
}
