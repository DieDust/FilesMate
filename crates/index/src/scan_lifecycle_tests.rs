//! Four memory regressions plus explicit ignored Windows Store/Factory resync cases.
use super::*;
fn root(name:&str)->Root {
    Root {file:LocatedFile {path:PathBuf::from(name),id:FileId {volume:7,object:1}},
        epoch:10,state:LoadState::Loading,queued:true,awaiting_receipt:false,
        build_paused:false,scan_cancel:Cancel::default(),recovery:None,backend:None,
        cursor:None,journal:None,last_journal:Instant::now(),issues:0}
}
#[test]
fn failure_is_latched_until_explicit_rebuild_and_does_not_block_another_root() {
    let mut a=root("synthetic-a");let b=root("synthetic-b");let token=a.scan_cancel.clone();
    fail(&mut a,"database or disk is full".into());
    assert!(token.is_cancelled());assert!(!a.queued);assert!(!automatic(&a));
    fail(&mut a,"later cancellation".into());
    assert_eq!(a.state,LoadState::Failed("database or disk is full".into()));
    assert_eq!(a.issues,1);assert!(automatic(&b));
    a.state=LoadState::Loading;a.queued=true;a.scan_cancel=Cancel::default();
    assert!(automatic(&a));assert!(!a.scan_cancel.is_cancelled());
}
#[test]
fn paused_and_awaiting_receipt_are_not_automatic_resync_targets() {
    let mut a=root("synthetic-a");a.build_paused=true;assert!(!automatic(&a));
    a.build_paused=false;a.awaiting_receipt=true;assert!(!automatic(&a));
    a.awaiting_receipt=false;a.state=LoadState::Partial("permission warning".into());
    assert!(automatic(&a));
}
fn db(roots:&HashMap<PathBuf,Root>)->Connection {
    let db=Connection::open_in_memory().unwrap();
    // The measured production mutation requires the complete owned entry schema.
    db.execute_batch(include_str!("storage_schema.sql")).unwrap();
    for r in roots.values() {
        db.execute("INSERT INTO roots(path,entry,epoch,state) VALUES(?,'{}',?,'old')",params![raw(&r.file.path),r.epoch]).unwrap();
        db.execute("INSERT INTO entry(path,parent,root,epoch,json,namekey,pathkey,ext,dir,size,modified) VALUES(?,X'',?,?,'{}','resyncfixture','resyncfixture','',0,0,0)",params![raw(&r.file.path),raw(&r.file.path),r.epoch]).unwrap();
    }db
}
#[test]
fn resync_commits_all_metadata_before_queuing_and_keeps_failed_and_paused_roots() {
    let mut a=root("synthetic-a");let mut b=root("synthetic-b");let c=root("synthetic-c");
    a.state=LoadState::Failed("full".into());a.queued=false;b.build_paused=true;
    let mut roots=HashMap::from([(a.file.path.clone(),a),(b.file.path.clone(),b),(c.file.path.clone(),c)]);
    let old=roots[Path::new("synthetic-c")].scan_cancel.clone();let mut db=db(&roots);
    resync(&mut db,&mut roots).unwrap();
    for name in ["synthetic-a","synthetic-b"] {
        let r=&roots[Path::new(name)];assert_eq!(r.epoch,10);
        assert_eq!(db.query_row("SELECT refresh FROM entry WHERE root=?",[raw(&r.file.path)],|r|r.get::<_,i64>(0)).unwrap(),0);
    }
    let c=&roots[Path::new("synthetic-c")];assert_eq!(c.epoch,11);assert!(c.queued);
    assert_eq!(c.state,LoadState::Loading);assert!(old.is_cancelled());assert!(!c.scan_cancel.is_cancelled());
}
#[test]
fn failed_resync_rolls_back_db_without_advancing_live_epochs_or_tokens() {
    let a=root("synthetic-a");let mut roots=HashMap::from([(a.file.path.clone(),a)]);let mut db=db(&roots);
    db.execute_batch("CREATE TEMP TRIGGER deny_resync BEFORE UPDATE ON roots BEGIN SELECT RAISE(ABORT,'synthetic metadata failure'); END;").unwrap();
    let old=roots[Path::new("synthetic-a")].scan_cancel.clone();
    assert!(resync(&mut db,&mut roots).unwrap_err().contains("synthetic metadata failure"));
    assert_eq!(roots[Path::new("synthetic-a")].epoch,10);assert!(!old.is_cancelled());
    assert_eq!(db.query_row("SELECT refresh FROM entry",[],|r|r.get::<_,i64>(0)).unwrap(),0);
}


// Native tests below use only newly created fixture directories and a small cache.
// Raw SQLite is seed/fault installation only, closed before production Store::open.
#[cfg(windows)]
fn native_resync_case(fail_second_root: bool) {
    use std::os::windows::fs::MetadataExt;
    let base = PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture root required"));
    assert!(base.is_absolute());
    let metadata = std::fs::symlink_metadata(&base).unwrap();
    assert!(metadata.is_dir() && metadata.file_attributes() & 0x400 == 0, "owned root must not be a reparse point");
    let fixture = base.join(format!("native-resync-{}-{}-{}", std::process::id(), fail_second_root,
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    std::fs::create_dir(&fixture).unwrap();
    eprintln!("NATIVE_RESYNC_FIXTURE path={} fail_second_root={fail_second_root} retained=true", fixture.display());
    let cache = fixture.join("cache"); std::fs::create_dir(&cache).unwrap();
    {
        let seed = rusqlite::Connection::open(cache.join("index-v4.sqlite")).unwrap();
        seed.execute_batch(include_str!("storage_schema.sql")).unwrap();
        seed.execute("INSERT INTO metadata(key,value) VALUES('owned_resync_fault_count',0)", []).unwrap();
        if fail_second_root {
            // Whichever HashMap root is processed second fails after the first
            // root's entry and metadata writes. The counter belongs to the TX.
            seed.execute_batch("CREATE TRIGGER owned_resync_fail_second AFTER UPDATE OF epoch ON roots WHEN new.state='resync' BEGIN UPDATE metadata SET value=value+1 WHERE key='owned_resync_fault_count'; SELECT CASE WHEN (SELECT value FROM metadata WHERE key='owned_resync_fault_count')=2 THEN CASE WHEN (SELECT count(*) FROM roots WHERE state='resync')=2 AND (SELECT count(*) FROM entry WHERE refresh=-1)=2 THEN RAISE(ABORT,'owned second root resync failure') ELSE RAISE(ABORT,'owned resync prefix not observed') END END; END;").unwrap();
        }
    }
    let mut store = Store::open(&cache).unwrap();
    assert!(store.db.automatic_growth_ready());
    assert!(store.capacity.is_some());
    let mut roots = HashMap::new();
    for name in ["one", "two"] {
        let path = fixture.join(name); std::fs::create_dir(&path).unwrap();
        register(&store, &mut roots, path.clone()).unwrap();
        let r = roots.get_mut(&path).expect("owned root registered under its original path");
        r.state = LoadState::Complete; r.queued = false;
        // Actual owned metadata enters through the existing bounded ingest contract.
        let file = path.join("ownedneedle.txt");
        std::fs::OpenOptions::new().create_new(true).write(true).open(&file).unwrap();
        let entries = [fm_platform_windows::inspect(&file).unwrap()];
        {
            let _work = capacity_batches::entries(store.capacity.as_ref(), &store.db, &entries, &path).unwrap();
            let tx = store.db.unchecked_transaction().unwrap();
            entry_ingest::entry_sql(&tx, &entries[0], &path, r.epoch).unwrap();
            tx.commit().unwrap();
        } // Drop the ingest scope before another root or measured resync begins.
    }
    let before_entries = store.db.prepare("SELECT hex(root),epoch,refresh FROM entry ORDER BY id").unwrap()
        .query_map([], |r| Ok((r.get::<_,String>(0)?, r.get::<_,i64>(1)?, r.get::<_,i64>(2)?))).unwrap()
        .map(Result::unwrap).collect::<Vec<_>>();
    let before_roots = store.db.prepare("SELECT hex(path),epoch,state FROM roots ORDER BY path").unwrap()
        .query_map([], |r| Ok((r.get::<_,String>(0)?, r.get::<_,i64>(1)?, r.get::<_,String>(2)?))).unwrap()
        .map(Result::unwrap).collect::<Vec<_>>();
    let live_before = roots.values().map(|r| (r.file.path.clone(), r.epoch, r.state.clone(), r.queued, r.scan_cancel.clone())).collect::<Vec<_>>();
    let result = resync(&mut store.db, &mut roots);
    if fail_second_root {
        assert!(result.unwrap_err().contains("owned second root resync failure"));
        assert!(!store.db.must_close(), "confirmed ABORT rollback must not be treated as unknown");
        let failure = store.db.last_failure().expect("native DML failure retained");
        assert_eq!(failure.phase, crate::guarded_sql::Phase::Dml);
        assert_eq!(failure.end, crate::guarded_sql::End::RolledBack);
        assert_eq!(failure.extended_code, Some(rusqlite::ffi::SQLITE_CONSTRAINT_TRIGGER));
        assert_eq!(store.db.prepare("SELECT hex(root),epoch,refresh FROM entry ORDER BY id").unwrap()
            .query_map([], |r| Ok((r.get::<_,String>(0)?, r.get::<_,i64>(1)?, r.get::<_,i64>(2)?))).unwrap()
            .map(Result::unwrap).collect::<Vec<_>>(), before_entries);
        assert_eq!(store.db.prepare("SELECT hex(path),epoch,state FROM roots ORDER BY path").unwrap()
            .query_map([], |r| Ok((r.get::<_,String>(0)?, r.get::<_,i64>(1)?, r.get::<_,String>(2)?))).unwrap()
            .map(Result::unwrap).collect::<Vec<_>>(), before_roots);
        assert_eq!(store.db.query_row("SELECT value FROM metadata WHERE key='owned_resync_fault_count'", [], |r| r.get::<_,i64>(0)).unwrap(), 0);
        for (path, epoch, state, queued, token) in &live_before {
            let r = &roots[path]; assert_eq!(r.epoch, *epoch); assert_eq!(&r.state, state); assert_eq!(r.queued, *queued);
            assert!(!token.is_cancelled()); assert!(!r.scan_cancel.is_cancelled());
        }
    } else {
        result.unwrap();
        assert_eq!(store.db.query_row("SELECT count(*) FROM entry WHERE refresh=-1", [], |r| r.get::<_,i64>(0)).unwrap(), 2);
        for (path, epoch, _, _, token) in &live_before {
            let r = &roots[path]; assert_eq!(r.epoch, epoch + 1); assert_eq!(r.state, LoadState::Loading); assert!(r.queued);
            assert!(token.is_cancelled()); assert!(!r.scan_cancel.is_cancelled());
            assert_eq!(store.db.query_row("SELECT epoch,state FROM roots WHERE path=?", [raw(path)], |row| Ok((row.get::<_,i64>(0)?,row.get::<_,String>(1)?))).unwrap(), (epoch + 1, "resync".into()));
            assert_eq!(store.db.query_row("SELECT epoch FROM entry WHERE root=?", [raw(path)], |row| row.get::<_,i64>(0)).unwrap(), *epoch);
        }
    }
    assert!(store.db.is_autocommit());
    assert_eq!(store.db.query_row("PRAGMA quick_check", [], |r| r.get::<_,String>(0)).unwrap(), "ok");
    assert_eq!(store.db.query_row("SELECT count(*) FROM index_dirty", [], |r| r.get::<_,i64>(0)).unwrap(), 2);
    assert!(store.db.query_row("PRAGMA page_count", [], |r| r.get::<_,u64>(0)).unwrap() <= 1024);
    drop(store);
    println!("NATIVE_RESYNC_PASS fail_second_root={fail_second_root} roots=2 protected_factory=true native_usn_tested=false fixture={}", fixture.display());
}
#[cfg(windows)]
#[test]
#[ignore="native Windows Factory; explicit owned FM_PRIVATE_READ_TEST_ROOT required"]
fn native_resync_measured_scope_commits_all_roots() { native_resync_case(false); }
#[cfg(windows)]
#[test]
#[ignore="native Windows Factory; explicit owned FM_PRIVATE_READ_TEST_ROOT required"]
fn native_resync_second_root_abort_rolls_back_all_metadata() { native_resync_case(true); }
