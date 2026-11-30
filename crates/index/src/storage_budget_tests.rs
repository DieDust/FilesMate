use super::*;
/// A real FULL may legitimately quarantine the process-wide writer gate. Run
/// each fault case in one fresh test process, never reset production state.
pub(super) fn isolated_case(qualified:&str, body:impl FnOnce()) {
 let test=qualified.split_once("::").map_or(qualified,|(_,name)|name);
 if std::env::var("FM_BUDGET_ISOLATED_CASE").ok().as_deref()==Some(test) {body();return;}
 let output=std::process::Command::new(std::env::current_exe().unwrap())
  .args(["--exact",test,"--nocapture","--test-threads=1"])
  .env("FM_BUDGET_ISOLATED_CASE",test).output().unwrap();
 let stdout=String::from_utf8_lossy(&output.stdout);let stderr=String::from_utf8_lossy(&output.stderr);
 assert!(output.status.success(),"isolated case {test} failed\n{stdout}\n{stderr}");
 assert!(stdout.contains("1 passed"),"isolated case did not execute exactly one test: {stdout}");
}
fn memory()->Connection {
 let db=Connection::open_in_memory().unwrap();
 db.execute_batch("CREATE TABLE metadata(key TEXT PRIMARY KEY,value INTEGER NOT NULL); CREATE TABLE payload(value BLOB);").unwrap();
 install(&db).unwrap();db
}
#[test]
fn budget_default_and_stale_revision_do_not_change_data() {
 let mut db=memory();let old=inspect(&db).unwrap();
 assert_eq!(old.revision.configured_pages,None);assert_eq!(old.revision.effective_pages,DEFAULT_PAGES);
 let updated=change(&mut db,old.revision,1024*1024*1024).unwrap();
 assert_eq!(updated.budget_bytes(),Some(1024*1024*1024));
 assert!(change(&mut db,old.revision,2*1024*1024*1024).is_err());assert_eq!(inspect(&db).unwrap(),updated);
 assert_eq!(install(&db).unwrap(),updated);
}
#[test]
fn budget_refuses_subpage_below_usage_and_transaction_reentry() {
 let mut db=memory();let old=inspect(&db).unwrap();
 for bytes in [0,1,old.revision.page_size] {assert!(change(&mut db,old.revision,bytes).is_err());assert_eq!(inspect(&db).unwrap(),old);}
 // A live owner already prevents borrowing db mutably for change(). Exercise
 // the runtime boundary through its guarded shared connection instead.
 let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).unwrap();
 assert!(tx.unchecked_transaction().is_err());
 assert!(confirm_failed_transaction(&tx).unwrap_err().close_writer);
 tx.rollback().unwrap();
 assert_eq!(inspect(&db).unwrap(),old);
}
#[test]
fn budget_metadata_failure_restores_cap_and_saved_revision() {
 let mut db=memory();let old=inspect(&db).unwrap();
 db.execute_batch("CREATE TRIGGER deny_budget BEFORE INSERT ON metadata WHEN new.key='main_budget_pages' BEGIN SELECT RAISE(ABORT,'owned budget rejection'); END").unwrap();
 let error=change(&mut db,old.revision,1024*1024*1024).unwrap_err();assert!(!error.close_writer);assert!(error.message.contains("owned budget rejection"));
 assert_eq!(inspect(&db).unwrap().revision,old.revision);assert!(db.is_autocommit());
}
#[test]
fn budget_full_metadata_transaction_restores_only_after_proven_rollback() {
 isolated_case(concat!(module_path!(),"::budget_full_metadata_transaction_restores_only_after_proven_rollback"),|| {
 let mut db=memory();let first=inspect(&db).unwrap();let size=first.revision.page_size;
 let old=change(&mut db,first.revision,32*size).unwrap();
 db.execute_batch("CREATE TRIGGER fill_on_budget BEFORE INSERT ON metadata WHEN new.key='main_budget_pages' BEGIN INSERT INTO payload VALUES(zeroblob(1048576)); END").unwrap();
 let error=change(&mut db,old.revision,64*size).unwrap_err();
 let native=db.last_failure().expect("native FULL must remain recorded");
 assert_eq!(native.phase,crate::guarded_sql::Phase::Dml);assert_eq!(native.extended_code,Some(rusqlite::ffi::SQLITE_FULL));
 match native.end {
  crate::guarded_sql::End::RolledBack=>{
   assert!(!error.close_writer,"{error:?}");assert!(!db.must_close());
   assert_eq!(inspect(&db).unwrap().revision,old.revision);
   assert_eq!(db.query_row("SELECT count(*) FROM payload",[],|r|r.get::<_,u64>(0)).unwrap(),0);
  },
  crate::guarded_sql::End::Unknown=>{
   assert!(error.close_writer);assert!(db.must_close());assert!(native.rollback.is_some());
   assert!(inspect(&db).is_err());assert!(change(&mut db,old.revision,128*size).unwrap_err().close_writer);
   let retained=db.last_failure().unwrap();assert_eq!(retained.phase,native.phase);assert_eq!(retained.extended_code,native.extended_code);
  },
  other=>panic!("unresolved FULL outcome: {other:?}"),
 }
 });
}
#[test]
fn budget_explicit_increase_after_full_requires_confirmed_rollback() {
 isolated_case(concat!(module_path!(),"::budget_explicit_increase_after_full_requires_confirmed_rollback"),|| {
 let mut db=memory();let first=inspect(&db).unwrap();let size=first.revision.page_size;
 let old=change(&mut db,first.revision,32*size).unwrap();let mut rows=0;
 loop {match db.execute("INSERT INTO payload VALUES(zeroblob(4096))",[]) {
  Ok(_)=>rows+=1,Err(e)=>{assert!(matches!(e,rusqlite::Error::SqliteFailure(ref x,_) if x.code==rusqlite::ErrorCode::DiskFull));break;}
 } assert!(rows<100);}
 let failure=db.last_failure().unwrap();assert_eq!(failure.phase,crate::guarded_sql::Phase::Dml);assert_eq!(failure.extended_code,Some(rusqlite::ffi::SQLITE_FULL));
 if failure.end==crate::guarded_sql::End::Unknown {
  assert!(db.must_close());assert!(failure.rollback.is_some());
  assert!(change(&mut db,old.revision,128*size).unwrap_err().close_writer);
  assert!(db.execute("INSERT INTO payload VALUES(zeroblob(4096))",[]).is_err());
  assert_eq!(db.last_failure().unwrap().extended_code,failure.extended_code);
  return; // Only disk reopen recovery may establish a retry after Unknown.
 }
 assert_eq!(failure.end,crate::guarded_sql::End::RolledBack);assert!(!db.must_close());
 assert_eq!(inspect(&db).unwrap().revision,old.revision);
 change(&mut db,old.revision,128*size).unwrap();db.execute("INSERT INTO payload VALUES(zeroblob(4096))",[]).unwrap();
 assert_eq!(db.query_row("SELECT count(*) FROM payload",[],|r|r.get::<_,u64>(0)).unwrap(),rows+1);
 });
}
#[test]
fn budget_invalid_saved_value_refuses_without_overwriting() {
 let db=memory();db.execute("INSERT INTO metadata VALUES('main_budget_pages',0)",[]).unwrap();assert!(install(&db).is_err());
 assert_eq!(db.query_row("SELECT value FROM metadata WHERE key='main_budget_pages'",[],|r|r.get::<_,u64>(0)).unwrap(),0);
}
#[test]
fn budget_space_policy_counts_wal_but_does_not_double_subtract_existing_files() {
 let space=Space{available_bytes:100,main_bytes:1000,wal_bytes:800,shm_bytes:32};
 assert_eq!(space.allocated_files_bytes(),Some(1832));assert!(admit_write(space,80,20).is_ok());assert!(admit_write(space,80,21).is_err());
 assert!(admit_write(space,u64::MAX,1).is_err());
 assert!(admit_write(Space{wal_bytes:u64::MAX,..space},0,0).is_err());
}
#[cfg(windows)]
#[test]
fn budget_owned_inspect_store_persists_and_reports_real_wal_without_volume_reads() {
 use crate::read_scope::{ReadBinding,ReadScope};
 use std::path::PathBuf;
 let base=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture required"));
 let cache=base.join(format!("budget-inspect-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
 std::fs::create_dir(&cache).unwrap();
 let ReadBinding::Private{roots,..}=ReadScope::private(vec![cache.clone()]).unwrap().binding() else {unreachable!()};
 let scope=ReadScope::from_binding(ReadBinding::InspectStore{version:1,cache:roots[0].clone()}).unwrap();
 assert!(!scope.volume_allowed());assert!(scope.authorize(&cache).is_err());
 let revision;
 {
  let mut store=crate::Store::open_with_scope(&cache,scope.clone()).unwrap();
  let old=inspect(&store.db).unwrap();assert_eq!(old.revision.effective_pages,if store.db.automatic_growth_ready(){MAX_PAGES}else{DEFAULT_PAGES});
  let new=set_budget(&mut store.db,&cache,old.budget_bytes().unwrap(),768*1024*1024).unwrap();revision=new.revision;
  store.db.query_row("PRAGMA wal_autocheckpoint=0",[],|r|r.get::<_,i64>(0)).unwrap();
  store.db.execute("INSERT INTO metadata(key,value) VALUES('owned_budget_payload',zeroblob(65536))",[]).unwrap();
  let sample=sample_space(&cache).unwrap();assert!(sample.wal_bytes>0);assert!(sample.shm_bytes>0);
  println!("BUDGET_OWNED main={} wal={} shm={} available={} configured={:?}",sample.main_bytes,sample.wal_bytes,sample.shm_bytes,sample.available_bytes,revision);
  assert_eq!(sample.allocated_files_bytes(),Some(sample.main_bytes+sample.wal_bytes+sample.shm_bytes));
 }
 let store=crate::Store::open_with_scope(&cache,scope).unwrap();assert_eq!(inspect(&store.db).unwrap().revision,revision);
 assert_eq!(store.db.query_row("SELECT length(value) FROM metadata WHERE key='owned_budget_payload'",[],|r|r.get::<_,u64>(0)).unwrap(),65536);
}

#[test]
fn budget_expansion_requires_growth_minimum_reserve_and_metadata_allowance() {
 let old=512*1024*1024;let new=768*1024*1024;let required=(new-old)+64*1024*1024+8*4096;
 let exact=Space{available_bytes:required,main_bytes:400*1024*1024,wal_bytes:200*1024*1024,shm_bytes:32768};
 assert!(admit_budget_change(exact,old,new,4096).is_ok());
 assert!(admit_budget_change(Space{available_bytes:required-1,..exact},old,new,4096).is_err());
 // Shrinking grants no negative reservation or credit for not-yet-reclaimed pages.
 let same=Space{available_bytes:64*1024*1024+8*4096,..exact};
 assert!(admit_budget_change(same,old,old,4096).is_ok());
 assert!(admit_budget_change(same,old,old/2,4096).is_ok());
 assert!(admit_budget_change(Space{available_bytes:same.available_bytes-1,..same},old,old/2,4096).is_err());
 assert!(admit_budget_change(Space{available_bytes:u64::MAX,..exact},0,u64::MAX,4096).is_err());
 assert!(admit_budget_change(Space{available_bytes:u64::MAX,..exact},old,new,u64::MAX).is_err());
}

#[test]
fn budget_batch_policy_exact_boundaries_and_overflow_are_explicit() {
 let pages=131072;let size=4096;let main=400*1024*1024;
 let expected=(pages*size-main)+32+pages*(size+24)+TEMP_ALLOWANCE_BYTES;
 assert_eq!(batch_allowance(pages,size,main).unwrap(),expected);
 let required=expected+MINIMUM_RESERVE_BYTES;let temp_required=TEMP_ALLOWANCE_BYTES+MINIMUM_RESERVE_BYTES;
 let exact=Space{available_bytes:required,main_bytes:main,wal_bytes:20*1024*1024,shm_bytes:32768};
 assert!(admit_batch_samples(pages,size,exact,temp_required).is_ok());
 assert!(admit_batch_samples(pages,size,Space{available_bytes:required-1,..exact},temp_required).is_err());
 assert!(admit_batch_samples(pages,size,exact,temp_required-1).is_err());
 // Same-volume sampling is a second predicate, not a second subtraction.
 assert!(admit_batch_samples(pages,size,exact,exact.available_bytes).is_ok());
 assert_eq!(batch_allowance(pages,size,pages*size+1).unwrap(),32+pages*(size+24)+TEMP_ALLOWANCE_BYTES);
 for (p,s) in [(0,4096),(1,0),(u64::MAX,4096),(1,u64::MAX),(u64::MAX/4096,4096)] {assert!(batch_allowance(p,s,0).is_err());}
}

#[test]
fn legacy_displayed_effective_cap_is_explicitly_admitted_without_automatic_growth() {
 let inherited=Budget{revision:Revision{configured_pages:None,effective_pages:DEFAULT_PAGES+7,page_size:4096},page_count:DEFAULT_PAGES+7};
 assert!(displayed_revision_matches(inherited,(DEFAULT_PAGES+7)*4096));
 assert!(!displayed_revision_matches(inherited,DEFAULT_PAGES*4096));
 assert!(!displayed_revision_matches(Budget{revision:Revision{effective_pages:DEFAULT_PAGES+8,..inherited.revision},..inherited},(DEFAULT_PAGES+8)*4096));
 assert!(!displayed_revision_matches(Budget{revision:Revision{configured_pages:Some(DEFAULT_PAGES),..inherited.revision},..inherited},(DEFAULT_PAGES+7)*4096));
 assert!(!displayed_revision_matches(Budget{revision:Revision{effective_pages:DEFAULT_PAGES-1,..inherited.revision},page_count:2},(DEFAULT_PAGES-1)*4096));
}
#[test]
fn malformed_saved_budget_values_remain_unchanged_and_are_refused() {
 for value in ["0","-1","'invalid'","4294967295"] {
  let db=memory();db.execute_batch(&format!("INSERT INTO metadata VALUES('main_budget_pages',{value})")).unwrap();
  let before:String=db.query_row("SELECT quote(value) FROM metadata WHERE key='main_budget_pages'",[],|r|r.get(0)).unwrap();
  assert!(install(&db).is_err());let after:String=db.query_row("SELECT quote(value) FROM metadata WHERE key='main_budget_pages'",[],|r|r.get(0)).unwrap();assert_eq!(before,after);
 }
}

#[cfg(windows)]
#[test]
#[ignore = "explicit bounded >512MiB owned legacy Store and frozen old-install source control"]
fn budget_owned_legacy_above_default_configures_and_old_install_preserves_data() {
    use crate::read_scope::{ReadBinding,ReadScope};
    use std::path::PathBuf;
    let base=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture required"));
    let cache=base.join("budget-legacy-owned");assert!(!cache.exists());std::fs::create_dir(&cache).unwrap();
    assert!(sample_space(&cache).unwrap().available_bytes>=3*1024*1024*1024,"bounded legacy diagnostic requires 3GiB free before creating at most about 1.1GiB main/WAL evidence");
    assert!(available(&std::env::temp_dir()).unwrap()>=1024*1024*1024,"legacy diagnostic requires 1GiB free on the private TEMP volume");
    let ReadBinding::Private{roots,..}=ReadScope::private(vec![cache.clone()]).unwrap().binding() else {unreachable!()};
    let scope=ReadScope::from_binding(ReadBinding::InspectStore{version:1,cache:roots[0].clone()}).unwrap();assert!(!scope.volume_allowed());
    let configured;let logical_bytes;let allocated;let started=std::time::Instant::now();
    {
        let mut store=crate::Store::open_with_scope(&cache,scope.clone()).unwrap();
        let size=inspect(&store.db).unwrap().revision.page_size;assert_eq!(size,4096);
        set_cap(&store.db,DEFAULT_PAGES+4096).unwrap();
        logical_bytes=DEFAULT_PAGES*size;
        store.db.execute("INSERT INTO metadata(key,value) VALUES('owned_legacy_payload',zeroblob(?))",[logical_bytes]).unwrap();
        let inherited=install(&store.db).unwrap();allocated=inherited.page_count;
        assert!(allocated>DEFAULT_PAGES);assert_eq!(inherited.revision.configured_pages,None);assert_eq!(inherited.revision.effective_pages,if store.db.automatic_growth_ready(){MAX_PAGES}else{allocated});
        let new_bytes=(allocated+4096)*size;
        let explicit=set_budget(&mut store.db,&cache,inherited.budget_bytes().unwrap(),new_bytes).unwrap();configured=explicit.revision;
        assert_eq!(configured.configured_pages,Some(allocated+4096));assert_eq!(explicit.budget_bytes(),Some(new_bytes));
    }
    {
        let _lease=scope.store_lease(&cache).unwrap().unwrap();
        let mut legacy=crate::capacity_runtime::callers::open_for_cache(&cache,&cache.join("index-v4.sqlite"),crate::capacity_runtime::Role::Main).unwrap();
        crate::storage_budget_legacy_install::install(&mut legacy,true).unwrap();
        let old_cap:u64=legacy.query_row("PRAGMA max_page_count",[],|r|r.get(0)).unwrap();assert_eq!(old_cap,allocated);
        assert_eq!(saved(&legacy).unwrap(),configured.configured_pages);
        assert_eq!(legacy.query_row("SELECT length(value) FROM metadata WHERE key='owned_legacy_payload'",[],|r|r.get::<_,u64>(0)).unwrap(),logical_bytes);
        assert_eq!(legacy.query_row("PRAGMA quick_check",[],|r|r.get::<_,String>(0)).unwrap(),"ok");
        drop(legacy); // Close the SQLite connection before releasing the exact cache lease.
    }
    let restored=crate::Store::open_with_scope(&cache,scope).unwrap();assert_eq!(inspect(&restored.db).unwrap().revision,configured);
    assert_eq!(restored.db.query_row("SELECT length(value) FROM metadata WHERE key='owned_legacy_payload'",[],|r|r.get::<_,u64>(0)).unwrap(),logical_bytes);
    let disk=sample_space(&cache).unwrap();println!("BUDGET_LEGACY_SOURCE_CONTROL allocated_pages={allocated} configured={configured:?} payload_bytes={logical_bytes} main={} wal={} shm={} available={} elapsed_s={} old_binary_tested=false",disk.main_bytes,disk.wal_bytes,disk.shm_bytes,disk.available_bytes,started.elapsed().as_secs_f64());
}

// Append to storage_budget_tests.rs. Source-only preparation: no test was run.
// Real read transaction, real repeated commits, real WAL/checkpoint observations.
#[cfg(windows)]
#[test]
fn budget_owned_pinned_reader_wal_growth_and_release_checkpoint() {
    use crate::read_scope::{ReadBinding,ReadScope};
    use std::path::PathBuf;
    use rusqlite::OpenFlags;
    let base=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture root required"));
    let cache=base.join(format!("bw-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    assert!(!cache.exists(),"never reuse a previous diagnostic cache");
    std::fs::create_dir(&cache).unwrap();
    let ReadBinding::Private{roots,..}=ReadScope::private(vec![cache.clone()]).unwrap().binding() else {unreachable!()};
    let scope=ReadScope::from_binding(ReadBinding::InspectStore{version:1,cache:roots[0].clone()}).unwrap();
    assert!(!scope.volume_allowed());assert!(scope.authorize(&cache).is_err());
    let mut store=crate::Store::open_with_scope(&cache,scope.clone()).unwrap();
    assert_eq!(store.db.query_row("PRAGMA journal_mode",[],|r|r.get::<_,String>(0)).unwrap().to_lowercase(),"wal");
    // Keep autocheckpoint ENABLED at a low threshold. WAL growth below is caused
    // by a genuinely pinned reader, not merely disabled autocheckpoint.
    store.db.query_row("PRAGMA wal_autocheckpoint=8",[],|r|r.get::<_,i64>(0)).unwrap();
    assert_eq!(store.db.query_row("PRAGMA wal_autocheckpoint",[],|r|r.get::<_,u64>(0)).unwrap(),8);
    let checkpoint=|db:&Connection,sql:&str|->(i64,i64,i64){db.query_row(sql,[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap()};
    assert_eq!(checkpoint(&store.db,"PRAGMA wal_checkpoint(TRUNCATE)"),(0,0,0));
    // A seed commit establishes an actual WAL end mark before opening reader.
    store.db.execute("INSERT INTO metadata(key,value) VALUES('owned_pinned_payload:seed',zeroblob(4096))",[]).unwrap();
    let reader_lease=scope.store_lease(&cache).unwrap().unwrap();
    // Explicit external observer: its transaction must not hold the managed writer gate.
    let mut reader=rusqlite::Connection::open_with_flags(cache.join("index-v4.sqlite"),OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    reader.busy_timeout(std::time::Duration::from_secs(1)).unwrap();
    reader.execute_batch("PRAGMA query_only=ON").unwrap();
    let reader_tx=reader.transaction_with_behavior(TransactionBehavior::Deferred).unwrap();
    let reader_rows=|db:&rusqlite::Connection|->u64 {db.query_row("SELECT count(*) FROM metadata WHERE key LIKE 'owned_pinned_payload:%'",[],|r|r.get(0)).unwrap()};
    let rows=|db:&Connection|->u64 {db.query_row("SELECT count(*) FROM metadata WHERE key LIKE 'owned_pinned_payload:%'",[],|r|r.get(0)).unwrap()};
    assert_eq!(reader_rows(&reader_tx),1);assert!(!reader_tx.is_autocommit());
    let before=sample_space(&cache).unwrap();
    assert!(before.wal_bytes>0);assert!(before.shm_bytes>0);
    let mut previous_wal=before.wal_bytes;
    // Six 256KiB payloads: 1.5MiB total payload plus bounded SQLite overhead.
    for commit in 1..=6u64 {
        let tx=store.db.transaction().unwrap();
        tx.execute("INSERT INTO metadata(key,value) VALUES(?,zeroblob(262144))",[format!("owned_pinned_payload:{commit}")]).unwrap();
        tx.commit().unwrap();
        assert_eq!(rows(&store.db),commit+1,"writer must query every committed row");
        assert_eq!(reader_rows(&reader_tx),1,"long-lived reader must keep its original snapshot");
        assert!(!reader_tx.is_autocommit());
        let held=checkpoint(&store.db,"PRAGMA wal_checkpoint(PASSIVE)");
        assert!(held.1>held.2,"pinned read transaction did not prevent complete checkpoint: {held:?}");
        let sampled=sample_space(&cache).unwrap();
        assert!(sampled.wal_bytes>previous_wal,"WAL did not grow across committed writes while reader remained pinned");
        assert!(sampled.wal_bytes<16*1024*1024,"bounded diagnostic exceeded WAL allowance");
        previous_wal=sampled.wal_bytes;
        // Compare sample_space to actual lengths, not inferred page-count sizes.
        assert_eq!(sampled.main_bytes,std::fs::metadata(cache.join("index-v4.sqlite")).unwrap().len());
        assert_eq!(sampled.wal_bytes,std::fs::metadata(cache.join("index-v4.sqlite-wal")).unwrap().len());
        assert_eq!(sampled.shm_bytes,std::fs::metadata(cache.join("index-v4.sqlite-shm")).unwrap().len());
        let budget=inspect(&store.db).unwrap();
        let max_pages=budget.revision.effective_pages;let page_size=budget.revision.page_size;
        let allowance=batch_allowance(max_pages,page_size,sampled.main_bytes).unwrap();
        let required=allowance.checked_add(MINIMUM_RESERVE_BYTES).unwrap();
        let temp_required=TEMP_ALLOWANCE_BYTES.checked_add(MINIMUM_RESERVE_BYTES).unwrap();
        let temp_actual=available(&std::env::temp_dir()).unwrap();
        // Real free-space sample may vary due to unrelated processes; never assert
        // a precise before/after free-space difference or fill the physical disk.
        let real_decision=admit_batch_samples(max_pages,page_size,sampled,temp_actual);
        assert_eq!(real_decision.is_ok(),sampled.available_bytes>=required&&temp_actual>=temp_required);
        // Explicit pure-policy low-space injection keeps real main/WAL/SHM lengths.
        // It changes only the two sampled capacity inputs, never production globals.
        let exact=Space{available_bytes:required,..sampled};
        assert!(admit_batch_samples(max_pages,page_size,exact,temp_required).is_ok());
        assert!(admit_batch_samples(max_pages,page_size,Space{available_bytes:required-1,..sampled},temp_required).is_err());
        assert!(admit_batch_samples(max_pages,page_size,exact,temp_required-1).is_err());
        assert_eq!(rows(&store.db),commit+1,"space policy checks must not mutate committed data");
        println!("BUDGET_PINNED commit={commit} reader_rows=1 writer_rows={} checkpoint={held:?} main={} WAL={} SHM={} cache_available={} temp_available={temp_actual} required={required} real_admitted={}",commit+1,sampled.main_bytes,sampled.wal_bytes,sampled.shm_bytes,sampled.available_bytes,real_decision.is_ok());
    }
    reader_tx.commit().unwrap();assert!(reader.is_autocommit());
    assert_eq!(reader_rows(&reader),7,"released reader must see the new committed snapshot");
    drop(reader);drop(reader_lease);
    let settled=checkpoint(&store.db,"PRAGMA wal_checkpoint(TRUNCATE)");
    assert_eq!(settled,(0,0,0),"checkpoint must converge after reader releases its snapshot");
    let after=sample_space(&cache).unwrap();assert_eq!(after.wal_bytes,0);
    assert_eq!(rows(&store.db),7);
    assert_eq!(store.db.query_row("SELECT sum(length(value)) FROM metadata WHERE key LIKE 'owned_pinned_payload:%'",[],|r|r.get::<_,u64>(0)).unwrap(),4096+6*262144);
    assert_eq!(store.db.query_row("PRAGMA quick_check",[],|r|r.get::<_,String>(0)).unwrap(),"ok");
    println!("BUDGET_PINNED_RELEASE checkpoint={settled:?} main={} WAL={} SHM={} cache_available={} committed_rows=7",after.main_bytes,after.wal_bytes,after.shm_bytes,after.available_bytes);
    // Retain owned fixture as evidence; Store drops before its identity lease.
}

#[test]
fn automatic_display_requires_verified_growth_protection() {
 let budget=Budget{revision:Revision{configured_pages:None,effective_pages:MAX_PAGES,page_size:4096},page_count:10};
 let bytes=MAX_PAGES*4096;
 assert!(displayed_revision_matches_with_mode(budget,bytes,true));
 assert!(!displayed_revision_matches_with_mode(budget,bytes,false));
 assert!(!displayed_revision_matches_with_mode(budget,bytes-4096,true));
 let capped=Budget{revision:Revision{effective_pages:DEFAULT_PAGES,..budget.revision},..budget};
 assert!(displayed_revision_matches_with_mode(capped,DEFAULT_PAGES*4096,false));
 assert!(!displayed_revision_matches_with_mode(capped,DEFAULT_PAGES*4096,true));
 let configured=Budget{revision:Revision{configured_pages:Some(DEFAULT_PAGES),..capped.revision},..capped};
 assert!(displayed_revision_matches_with_mode(configured,DEFAULT_PAGES*4096,true));
}

/// Simulates the factory's verified-capability contract for pure policy tests.
/// This in-memory adapter is not evidence of native VFS installation.
fn protected_policy_memory()->Connection {
 struct ProtectedFixture;
 impl crate::guarded_sql::Admission for ProtectedFixture {
  fn automatic_growth_ready(&self)->bool{true}
  fn before(&self,_:&crate::guarded_sql::WriteRequest<'_>)->Result<(),String>{Ok(())}
 }
 let db=Connection::open_in_memory_with_admission(std::sync::Arc::new(ProtectedFixture)).unwrap();
 db.execute_batch("CREATE TABLE metadata(key TEXT PRIMARY KEY,value INTEGER NOT NULL); CREATE TABLE payload(value BLOB)").unwrap();
 install(&db).unwrap();db
}
#[test]
fn absent_quota_is_automatic_but_every_saved_value_is_explicit_until_opt_in(){
 let mut db=protected_policy_memory();let initial=inspect(&db).unwrap();
 assert_eq!(initial.revision.configured_pages,None);assert_eq!(initial.revision.effective_pages,MAX_PAGES);
 use_automatic(&mut db,initial.budget_bytes().unwrap()).unwrap();
 assert_eq!(db.query_row("SELECT count(*) FROM metadata WHERE key='main_budget_pages_previous'",[],|r|r.get::<_,u64>(0)).unwrap(),0);
 db.execute("INSERT INTO payload VALUES(zeroblob(1024))",[]).unwrap();
 for pages in [DEFAULT_PAGES,173333] {
  let old=inspect(&db).unwrap();let explicit=change(&mut db,old.revision,pages*old.revision.page_size).unwrap();
  assert_eq!(install(&db).unwrap().revision.configured_pages,Some(pages));
  assert_eq!(inspect(&db).unwrap().revision.effective_pages,pages);
  let automatic=use_automatic(&mut db,explicit.budget_bytes().unwrap()).unwrap();
  assert_eq!(automatic.revision.configured_pages,None);assert_eq!(automatic.revision.effective_pages,MAX_PAGES);
  assert_eq!(db.query_row("SELECT value FROM metadata WHERE key='main_budget_pages_previous'",[],|r|r.get::<_,u64>(0)).unwrap(),pages);
  assert_eq!(db.query_row("SELECT length(value) FROM payload",[],|r|r.get::<_,u64>(0)).unwrap(),1024);
 }
}
#[test]
fn inherited_allocation_above_saved_quota_retains_explicit_policy_and_allows_opt_in(){
 let mut db=protected_policy_memory();db.execute("INSERT INTO payload VALUES(zeroblob(65536))",[]).unwrap();
 let allocated=inspect(&db).unwrap().page_count;assert!(allocated>1);
 db.execute("INSERT INTO metadata(key,value) VALUES('main_budget_pages',1)",[]).unwrap();
 let exhausted=install(&db).unwrap();
 assert_eq!(exhausted.revision.configured_pages,Some(1));assert_eq!(exhausted.revision.effective_pages,exhausted.page_count);
 assert_eq!(db.query_row("SELECT length(value) FROM payload",[],|r|r.get::<_,u64>(0)).unwrap(),65536);
 let automatic=use_automatic(&mut db,exhausted.budget_bytes().unwrap()).unwrap();
 assert_eq!(automatic.revision.configured_pages,None);assert_eq!(automatic.revision.effective_pages,MAX_PAGES);
 assert_eq!(db.query_row("SELECT value FROM metadata WHERE key='main_budget_pages_previous'",[],|r|r.get::<_,u64>(0)).unwrap(),1);
 assert!(automatic.page_count>=allocated);assert_eq!(db.query_row("PRAGMA quick_check",[],|r|r.get::<_,String>(0)).unwrap(),"ok");
}
#[test]
fn automatic_opt_in_requires_capability_and_current_displayed_revision(){
 let mut ordinary=memory();let old=inspect(&ordinary).unwrap();let changes=ordinary.total_changes();
 assert!(use_automatic(&mut ordinary,old.budget_bytes().unwrap()).is_err());assert_eq!(ordinary.total_changes(),changes);assert_eq!(inspect(&ordinary).unwrap(),old);
 let mut protected=protected_policy_memory();let old=inspect(&protected).unwrap();let explicit=change(&mut protected,old.revision,DEFAULT_PAGES*old.revision.page_size).unwrap();
 assert!(use_automatic(&mut protected,explicit.budget_bytes().unwrap()+old.revision.page_size).is_err());assert_eq!(inspect(&protected).unwrap(),explicit);
}
#[test]
fn rejected_auto_policy_transaction_restores_quota_cap_and_prior_audit(){
 let mut db=protected_policy_memory();let initial=inspect(&db).unwrap();let old=change(&mut db,initial.revision,DEFAULT_PAGES*initial.revision.page_size).unwrap();
 db.execute("INSERT INTO metadata(key,value) VALUES('main_budget_pages_previous',777)",[]).unwrap();
 db.execute_batch("CREATE TRIGGER deny_auto BEFORE DELETE ON metadata WHEN old.key='main_budget_pages' BEGIN SELECT RAISE(ABORT,'explicit fixture auto-policy rejection'); END").unwrap();
 let failure=use_automatic(&mut db,old.budget_bytes().unwrap()).unwrap_err();assert!(!failure.close_writer);assert!(!db.must_close());
 assert_eq!(db.last_failure().unwrap().end,crate::guarded_sql::End::RolledBack);
 assert_eq!(inspect(&db).unwrap().revision,old.revision);
 assert_eq!(db.query_row("SELECT value FROM metadata WHERE key='main_budget_pages_previous'",[],|r|r.get::<_,u64>(0)).unwrap(),777);
}

/// Synthetic pre-schema upgrade boundary, not a production recovery entry.
/// A migration needing new pages must fail while an inherited explicit quota
/// remains exhausted; opening management before that migration is still required.
#[test]
fn exhausted_legacy_quota_refuses_schema_growth_without_erasing_old_data(){
 isolated_case(concat!(module_path!(),"::exhausted_legacy_quota_refuses_schema_growth_without_erasing_old_data"),|| {
  let mut db=protected_policy_memory();
  db.execute("INSERT INTO payload VALUES(zeroblob(65536))",[]).unwrap();
  db.execute("INSERT INTO metadata(key,value) VALUES('main_budget_pages',1)",[]).unwrap();
  let old=install(&db).unwrap();assert_eq!(old.revision.configured_pages,Some(1));
  let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).unwrap();
  let error=tx.execute("CREATE INDEX migration_needs_pages ON payload(value)",[]).unwrap_err();
  assert_eq!(error.sqlite_error_code(),Some(rusqlite::ErrorCode::DiskFull));
  tx.rollback().unwrap();assert!(!db.must_close());
  assert_eq!(db.last_failure().unwrap().extended_code,Some(rusqlite::ffi::SQLITE_FULL));
  assert_eq!(inspect(&db).unwrap().revision,old.revision);
  assert_eq!(db.query_row("SELECT length(value) FROM payload",[],|r|r.get::<_,u64>(0)).unwrap(),65536);
  assert_eq!(db.query_row("SELECT count(*) FROM sqlite_schema WHERE name='migration_needs_pages'",[],|r|r.get::<_,u64>(0)).unwrap(),0);
  assert_eq!(db.query_row("PRAGMA quick_check",[],|r|r.get::<_,String>(0)).unwrap(),"ok");
 });
}
