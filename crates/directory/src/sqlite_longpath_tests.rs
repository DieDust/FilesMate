//! Owned local fixtures only. No UNC I/O and no process-wide CWD changes.
use super::*;
use crate::{io_pool::JobMeta, stage_pool::{Pool, Writer}, sqlite_paths};
use std::os::windows::ffi::OsStrExt;

fn deep(base: &Path) -> PathBuf {
    let mut path = base.to_path_buf();
    while path.as_os_str().encode_wide().count() < 1200 {
        path.push("目录 # % quote' owned");
    }
    fs::create_dir_all(&path).unwrap();
    path
}

#[test]
fn directory_longpath_real_pool_journal_publication_129() {
    let sample = tests::Sample::new();
    let root = sample.root();
    for i in 0..129 { fs::write(root.join(format!("{i:03}.txt")), b"owned").unwrap(); }
    let cache = deep(&sample.0);
    let mut catalog = Catalog::open(&cache.join("catalog.sqlite")).unwrap();
    let row = catalog.open_panel(77, &root).unwrap();
    let entry = catalog.entry(row).unwrap();
    let pool = Pool::new(cache.clone(), ());
    let mut loan = pool.take().unwrap();
    loan.bind(JobMeta { id: 1, ticket: Ticket { session:77, lane:Lane::Directory, generation:1 },
        work:Some((row,-1)) }, &entry);
    let stage = prepare_scan_pooled(entry, cache.join("unused.sqlite"), &Cancel::default(), true, Some(loan)).unwrap();
    assert!(stage.inline.is_none(), "129 native entries must spill to a real SQLite stage");
    assert!(stage.file.as_os_str().encode_wide().count() > 1200);
    let reader = sqlite_paths::open(&stage.file, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(reader.query_row("SELECT count(*) FROM stage", [], |r| r.get::<_,i64>(0)).unwrap(),129);
    reader.close().unwrap();
    assert!(matches!(catalog.apply_scan_publication(row,stage,&Cancel::default(),true).unwrap(),
        ScanPublication::Applied(_)));
    assert_eq!(catalog.db.query_row("SELECT count(*) FROM node WHERE parent=?1",[row.0],
        |r|r.get::<_,i64>(0)).unwrap(),129);
    assert_eq!(pool.counts(),(1,1,0));
    assert!(!catalog.db.query_row("SELECT EXISTS(SELECT 1 FROM pragma_database_list WHERE name='incoming')",
        [],|r|r.get::<_,bool>(0)).unwrap());
    pool.close();
}

#[test]
fn directory_longpath_unpooled_stage_commit_readonly_reopen() {
    let sample = tests::Sample::new();
    for target in [257usize,1200] {
    let mut parent=sample.0.clone();
    let segment="目录 #%' stage";
    while parent.as_os_str().encode_wide().count()+1+segment.encode_utf16().count()+1+8<=target {
        parent.push(segment);
    }
    fs::create_dir_all(&parent).unwrap();
    let leaf=target.checked_sub(parent.as_os_str().encode_wide().count()+1+7)
        .expect("isolated test TEMP must leave room for 257-unit regression");
    let path=parent.join(format!("{}.sqlite","x".repeat(leaf)));
    assert_eq!(path.as_os_str().encode_wide().count(),target);
    let mut writer = Writer::open(path.clone(),None).unwrap();
    {
        let tx = writer.begin().unwrap();
        assert!(path.with_extension("sqlite-journal").is_file(), "real rollback journal must exist");
        tx.execute("INSERT INTO bad VALUES(?1,?2,?3)",rusqlite::params![b"owned".as_slice(),"quote' #%", "proof"]).unwrap();
        tx.commit().unwrap();
    }
    assert!(writer.publish().unwrap().is_none());
    let reader = sqlite_paths::open(&path,rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(reader.query_row("SELECT count(*) FROM bad",[],|r|r.get::<_,i64>(0)).unwrap(),1);
    let error = reader.execute("DELETE FROM bad",[]).unwrap_err();
    assert!(matches!(error,rusqlite::Error::SqliteFailure(code,_) if code.code==rusqlite::ErrorCode::ReadOnly));
    reader.close().unwrap();
    for spelling in [":memory:", ""] {
        let catalog=Catalog::open(Path::new(spelling)).unwrap();
        let io_path=sqlite_paths::physical_path(&path).unwrap();
        catalog.db.execute("ATTACH DATABASE ?1 AS incoming",[io_path.to_str().unwrap()]).unwrap();
        assert_eq!(catalog.db.query_row("SELECT count(*) FROM incoming.bad",[],
            |r|r.get::<_,i64>(0)).unwrap(),1);
        catalog.db.execute_batch("DETACH DATABASE incoming").unwrap();
    }
    }
}

#[test]
fn directory_longpath_tag_uri_keeps_readonly_live_projection() {
    let sample=tests::Sample::new();
    let root=deep(&sample.0);
    fs::create_dir(root.join("metadata-v1")).unwrap();
    let path=root.join("metadata-v1/tags.sqlite3");
    let writer=sqlite_paths::open(&path,rusqlite::OpenFlags::default()).unwrap();
    writer.execute_batch("PRAGMA journal_mode=WAL;
        CREATE TABLE state(singleton INTEGER PRIMARY KEY,revision INTEGER);
        INSERT INTO state VALUES(1,1);
        CREATE TABLE tag(id INTEGER PRIMARY KEY,name TEXT,position INTEGER);
        CREATE TABLE assignment(file_key TEXT,tag_id INTEGER);
        INSERT INTO tag VALUES(1,'proof',0);
        INSERT INTO assignment VALUES('key',1);
        PRAGMA application_id=1179472967;PRAGMA user_version=1;").unwrap();
    let catalog=Catalog::open(Path::new(":memory:")).unwrap();
    let mut projection=tag_projection::Catalog::new(Some(root));
    assert_eq!(projection.current(&catalog.db).unwrap(),1);
    assert_eq!(catalog.db.query_row("SELECT sort_key FROM fm_tag_sort WHERE file_key='key'",[],
        |r|r.get::<_,String>(0)).unwrap(),"proof");
    let error=catalog.db.execute("UPDATE fm_tag_catalog.tag SET name='forbidden'",[]).unwrap_err();
    assert!(matches!(error,rusqlite::Error::SqliteFailure(code,_) if code.code==rusqlite::ErrorCode::ReadOnly));
    writer.execute_batch("UPDATE tag SET name='updated';UPDATE state SET revision=2").unwrap();
    assert_eq!(projection.current(&catalog.db).unwrap(),2);
    assert_eq!(catalog.db.query_row("SELECT sort_key FROM fm_tag_sort WHERE file_key='key'",[],
        |r|r.get::<_,String>(0)).unwrap(),"updated");
}
