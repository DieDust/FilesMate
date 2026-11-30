//! Native-free regression definitions for the later unified Rust test build.
use super::*;
use rusqlite::params;
fn legacy() -> Connection {
    let mut db = Connection::open_in_memory().unwrap();
    db.create_collation("FM_NATURAL", fm_directory::catalog::natural).unwrap();
    // This fixed fixture has one top-level BEGIN/COMMIT pair. Keep every
    // trigger BEGIN/END intact and let the guarded transaction own the seed.
    let fixture = include_str!("legacy_v4.sql").trim_end();
    assert_eq!(fixture.matches(" BEGIN; ").count(), 1);
    assert_eq!(fixture.matches(" COMMIT;").count(), 1);
    let body = fixture.strip_suffix(" COMMIT;").expect("legacy fixture ends with COMMIT");
    let (schema, update_trigger) = body.split_once(" BEGIN; ").expect("one top-level BEGIN");
    let tx = db.transaction().unwrap();
    tx.execute_batch(schema).unwrap();
    tx.execute_batch(update_trigger).unwrap();
    for id in [7, 11] {
        tx.execute("INSERT INTO entry(id,path,parent,root,epoch,json,namekey,pathkey,scopepath,ext,dir,size,modified,identity,pathtext) VALUES(?1,?2,'0078003a005c0064',X'00',3,'{}',?3,'x',?4,'txt',0,31,42,?5,'X')",
            params![id,vec![id as u8],format!("needle{id}"),format!("0078003a005c0064005c{:04x}",id+97),format!("9:{id}")]).unwrap();
    }
    tx.commit().unwrap();
    db
}
#[test]
fn every_utf16_unit_is_reversible_and_half_hex_width() {
    for unit in 0..=u16::MAX {
        let hex = format!("{unit:04x}");
        assert_eq!(pack(&hex).unwrap(), unit.to_be_bytes());
    }
    for invalid in ["0", "000", "00000", "00GG", "00A0", "00 0", "\u{ff10}000"] {
        assert!(pack(invalid).is_err());
    }
}
#[test]
fn normalization_and_subtree_delimiter_match_old_identity_key() {
    for path in [r"X:\Folder", r"\\?\x:\folder", r"X:/Folder/", r"\\?\UNC\Host\Share\中文😀"] {
        let p = Path::new(path);
        let packed = key(p);
        assert_eq!(packed.len()*2, path_key(p).len());
        let old = packed.iter().map(|b| format!("{b:02x}")).collect::<String>();
        assert_eq!(old, path_key(p));
    }
    let root = Path::new(r"X:\root");
    let (low, high) = subtree(root);
    for (path, wanted) in [(r"X:\root\file",true),(r"X:\rootish\file",false),(r"X:\root",false),(r"X:\root%_\file",false)] {
        let k=key(Path::new(path));
        assert_eq!(k>=low && k<high,wanted);
    }
}
#[cfg(windows)]
#[test]
fn lone_surrogates_are_not_replaced_or_merged() {
    use std::os::windows::ffi::OsStringExt;
    let a = PathBuf::from(std::ffi::OsString::from_wide(&[88,58,92,0xd800]));
    let b = PathBuf::from(std::ffi::OsString::from_wide(&[88,58,92,0xd801]));
    assert_ne!(key(&a),key(&b));
    assert!(key(&a).ends_with(&[0xd8,0x00]));
}
#[test]
fn migration_keeps_ids_fields_sequence_and_fts() {
    let mut db=legacy();
    let sequence:i64=db.query_row("SELECT seq FROM sqlite_sequence WHERE name='entry'",[],|r|r.get(0)).unwrap();
    install(&mut db,false).unwrap();
    let ids:Vec<i64>=db.prepare("SELECT id FROM entry ORDER BY id").unwrap().query_map([],|r|r.get(0)).unwrap().map(Result::unwrap).collect();
    assert_eq!(ids,[7,11]);
    let values:(String,String,i64,i64,i64)=db.query_row("SELECT json,identity,epoch,size,modified FROM entry WHERE id=7",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).unwrap();
    assert_eq!(values,("{}".into(),"9:7".into(),3,31,42));
    assert_eq!(db.query_row("SELECT hex(parent) FROM entry WHERE id=7",[],|r|r.get::<_,String>(0)).unwrap(),"0078003A005C0064");
    assert_eq!(db.query_row("SELECT seq FROM sqlite_sequence WHERE name='entry'",[],|r|r.get::<_,i64>(0)).unwrap(),sequence);
    assert_eq!(db.query_row("SELECT rowid FROM entry_fts WHERE entry_fts MATCH 'needle7'",[],|r|r.get::<_,i64>(0)).unwrap(),7);
    db.execute("INSERT INTO entry_fts(entry_fts,rank) VALUES('integrity-check',1)",[]).unwrap();
}
#[test]
fn row_failure_rolls_back_conversion_and_version_before_retry() {
    let mut db=legacy();
    db.execute_batch("CREATE TRIGGER fail_migration BEFORE UPDATE OF parent ON entry WHEN old.id=11 BEGIN SELECT RAISE(ABORT,'row11'); END;").unwrap();
    assert!(install(&mut db,false).unwrap_err().contains("row11"));
    assert_eq!(db.query_row("SELECT value FROM metadata WHERE key='schema'",[],|r|r.get::<_,u32>(0)).unwrap(),4);
    assert_eq!(db.query_row("SELECT typeof(parent) FROM entry WHERE id=7",[],|r|r.get::<_,String>(0)).unwrap(),"text");
    db.execute_batch("DROP TRIGGER fail_migration").unwrap();
    install(&mut db,false).unwrap();
    assert_eq!(db.query_row("SELECT value FROM metadata WHERE key='schema'",[],|r|r.get::<_,u32>(0)).unwrap(),5);
}
#[test]
fn unsupported_and_malformed_legacy_refuse_without_fake_new_index() {
    let mut db=legacy();
    db.execute("UPDATE metadata SET value=99 WHERE key='schema'",[]).unwrap();
    assert!(install(&mut db,false).is_err());
    assert_eq!(db.query_row("SELECT count(*) FROM entry",[],|r|r.get::<_,i64>(0)).unwrap(),2);
    db.execute("UPDATE metadata SET value=4 WHERE key='schema'",[]).unwrap();
    db.execute("UPDATE entry SET parent='not-hex' WHERE id=11",[]).unwrap();
    assert!(install(&mut db,false).is_err());
    assert_eq!(db.query_row("SELECT typeof(parent) FROM entry WHERE id=7",[],|r|r.get::<_,String>(0)).unwrap(),"text");
}
#[test]
fn fresh_schema_has_real_blob_keys_and_unchanged_page_cap() {
    let mut db=Connection::open_in_memory().unwrap();
    install(&mut db,false).unwrap();
    assert_eq!(db.query_row("PRAGMA max_page_count",[],|r|r.get::<_,i64>(0)).unwrap(),131072);
    assert!(db.execute("INSERT INTO entry(path,parent,root,epoch,json,namekey,pathkey,ext,dir,size,modified) VALUES(X'00','text',X'00',1,'{}','n','p','',0,0,0)",[]).is_err());
    assert_eq!(db.query_row("SELECT count(*) FROM entry",[],|r|r.get::<_,i64>(0)).unwrap(),0);
}
#[test]
fn real_projection_directory_and_subtree_bind_blob_values() {
    use fm_query::{categories::Category,conditions::SearchQuery,ordering::SearchSort};
    let mut db=legacy();install(&mut db,false).unwrap();
    db.execute("INSERT INTO roots VALUES(X'00','{}',3,'Partial')",[]).unwrap();
    for scope in [Scope::Directory,Scope::Subtree,Scope::Global] {
        let p=crate::query_projection::Projection::compile(&SearchQuery::default(),&Category::defaults().remove(0),SearchSort::default(),"",scope,Path::new(r"X:\d"),"",&crate::search_features::SearchFeatures::default()).unwrap();
        db.execute("DELETE FROM results",[]).unwrap();
        db.execute(&p.insert_sql(),rusqlite::params_from_iter(p.bound_values(1).unwrap())).unwrap();
        assert_eq!(db.query_row("SELECT count(*) FROM results",[],|r|r.get::<_,i64>(0)).unwrap(),2);
        let ids:Vec<i64>=db.prepare("SELECT id FROM results ORDER BY ordinal").unwrap().query_map([],|r|r.get(0)).unwrap().map(Result::unwrap).collect();
        assert_eq!(ids,[7,11]);
    }
}

// Fixed historical schema5 input, not the new schema with its protocol removed.
// Seed data below is owned component data; row IDs are SQLite IDs, not FileIds.
#[cfg(windows)]
#[test]
#[ignore="native Windows Store install; explicit owned FM_PRIVATE_READ_TEST_ROOT required"]
fn legacy_v5_first_adoption_invalidates_old_proofs_and_reopens() {
    use std::os::windows::fs::MetadataExt;
    const OLD_SCHEMA: &str = include_str!("legacy_v5_before_dirty.sql");
    const ENTRIES: &str = "SELECT json_array(id,hex(path),hex(parent),hex(root),epoch,json,namekey,pathkey,hex(scopepath),ext,dir,size,modified,identity,refresh,pathtext) FROM entry ORDER BY id";
    const ROOTS: &str = "SELECT json_array(hex(path),entry,epoch,state) FROM roots ORDER BY path";
    assert_eq!(OLD_SCHEMA.len(), 2198);
    assert!(!OLD_SCHEMA.contains("index_dirty"));
    assert!(!OLD_SCHEMA.contains("capacity_dirty_protocol"));
    let base = PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture root required"));
    assert!(base.is_absolute());
    let meta = std::fs::symlink_metadata(&base).unwrap();
    assert!(meta.is_dir() && meta.file_attributes() & 0x400 == 0, "owned root must not be a reparse point");
    let fixture = base.join(format!("legacy-v5-adoption-{}-{}", std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    std::fs::create_dir(&fixture).unwrap();
    eprintln!("V5_ADOPTION_EVIDENCE fixture={} retained_on_success_and_failure=true", fixture.display());
    let cache = fixture.join("cache");
    std::fs::create_dir(&cache).unwrap();
    let roots = [fixture.join("one"), fixture.join("two")];
    for root in &roots { std::fs::create_dir(root).unwrap(); }
    let root_keys: Vec<Vec<u8>> = roots.iter().map(|root| raw(root)).collect();
    let (before_entries, before_roots, sequence) = {
        // Historical input only. Close raw setup before the real protected Store opens.
        let mut seed = rusqlite::Connection::open(cache.join("index-v4.sqlite")).unwrap();
        seed.execute_batch("PRAGMA page_size=4096;").unwrap();
        assert_eq!(seed.query_row("PRAGMA journal_mode=DELETE", [], |r| r.get::<_, String>(0)).unwrap(), "delete");
        let tx = seed.transaction().unwrap();
        tx.execute_batch(OLD_SCHEMA).unwrap();
        for (index, root) in roots.iter().enumerate() {
            let id = if index == 0 { 7_i64 } else { 11_i64 };
            let file = root.join(format!("ownedneedle{id}.txt"));
            std::fs::OpenOptions::new().create_new(true).write(true).open(&file).unwrap();
            let json = format!("{{\"owned_component_row\":{id}}}");
            tx.execute("INSERT INTO roots(path,entry,epoch,state) VALUES(?1,?2,3,'Complete')",
                params![raw(root), json]).unwrap();
            tx.execute("INSERT INTO entry(id,path,parent,root,epoch,json,namekey,pathkey,scopepath,ext,dir,size,modified,identity,refresh,pathtext) VALUES(?1,?2,?3,?4,3,?5,?6,?7,?8,'txt',0,31,42,'',0,?9)",
                params![id, raw(&file), key(root), raw(root), json, format!("ownedneedle{id}"),
                    path_key(&file), key(&file), file.to_string_lossy().as_ref()]).unwrap();
            // Opaque old proof payloads: adoption must invalidate them before parsing.
            // These do not assert a real journal identity or native USN continuity.
            tx.execute("INSERT INTO cursor_checkpoint(root,json) VALUES(?1,?2)",
                params![raw(root), format!("{{\"owned_old_v5_proof\":{id}}}")]).unwrap();
            tx.execute("INSERT INTO volume_cursor(root,volume,journal,next_usn) VALUES(?1,'owned-v5-volume','7',10)",
                [raw(root)]).unwrap();
        }
        tx.commit().unwrap();
        assert_eq!(seed.query_row("SELECT value FROM metadata WHERE key='schema'", [], |r| r.get::<_, i64>(0)).unwrap(), 5);
        for table in ["cursor_checkpoint", "volume_cursor"] {
            assert_eq!(seed.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get::<_, i64>(0)).unwrap(), 2);
        }
        assert_eq!(seed.query_row("SELECT count(*) FROM sqlite_schema WHERE name LIKE 'index_dirty%'", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        assert_eq!(seed.query_row("SELECT count(*) FROM metadata WHERE key='capacity_dirty_protocol'", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        assert!(seed.query_row("PRAGMA page_count", [], |r| r.get::<_, u64>(0)).unwrap() <= 1024);
        let entries = seed.prepare(ENTRIES).unwrap().query_map([], |r| r.get::<_, String>(0)).unwrap().map(Result::unwrap).collect::<Vec<_>>();
        let roots = seed.prepare(ROOTS).unwrap().query_map([], |r| r.get::<_, String>(0)).unwrap().map(Result::unwrap).collect::<Vec<_>>();
        let sequence = seed.query_row("SELECT seq FROM sqlite_sequence WHERE name='entry'", [], |r| r.get::<_, i64>(0)).unwrap();
        (entries, roots, sequence)
    };
    assert_eq!(before_entries.len(), 2);
    assert_eq!(sequence, 11);
    for pass in 1..=2 {
        // Real Ordinary Store -> native Factory -> path_storage::install.
        // Each new connection gets fresh TEMP schema; no manual drops or gate reset.
        let store = Store::open(&cache).unwrap();
        assert!(store.db.automatic_growth_ready());
        let db = &store.db;
        assert_eq!(db.prepare(ENTRIES).unwrap().query_map([], |r| r.get::<_, String>(0)).unwrap().map(Result::unwrap).collect::<Vec<_>>(), before_entries);
        assert_eq!(db.prepare(ROOTS).unwrap().query_map([], |r| r.get::<_, String>(0)).unwrap().map(Result::unwrap).collect::<Vec<_>>(), before_roots);
        assert_eq!(db.query_row("SELECT seq FROM sqlite_sequence WHERE name='entry'", [], |r| r.get::<_, i64>(0)).unwrap(), sequence);
        assert_eq!(db.query_row("SELECT value FROM metadata WHERE key='schema'", [], |r| r.get::<_, i64>(0)).unwrap(), 5);
        assert_eq!(db.query_row("SELECT value FROM metadata WHERE key='capacity_dirty_protocol'", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
        assert_eq!(db.query_row("SELECT count(*) FROM sqlite_schema WHERE type='table' AND name='index_dirty'", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
        let dirty = db.prepare("SELECT root FROM index_dirty ORDER BY root").unwrap().query_map([], |r| r.get::<_, Vec<u8>>(0)).unwrap().map(Result::unwrap).collect::<Vec<_>>();
        let mut expected_dirty = root_keys.clone(); expected_dirty.sort();
        assert_eq!(dirty, expected_dirty);
        let triggers = db.prepare("SELECT name FROM sqlite_schema WHERE type='trigger' AND name LIKE 'index_dirty%' ORDER BY name").unwrap().query_map([], |r| r.get::<_, String>(0)).unwrap().map(Result::unwrap).collect::<Vec<_>>();
        assert_eq!(triggers, ["index_dirty_delete", "index_dirty_insert", "index_dirty_update"]);
        for table in ["cursor_checkpoint", "volume_cursor"] {
            assert_eq!(db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        }
        for id in [7_i64, 11_i64] {
            assert_eq!(db.query_row("SELECT rowid FROM entry_fts WHERE entry_fts MATCH ?", [format!("ownedneedle{id}")], |r| r.get::<_, i64>(0)).unwrap(), id);
        }
        assert_eq!(db.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0)).unwrap(), "ok");
        assert!(db.query_row("PRAGMA page_count", [], |r| r.get::<_, u64>(0)).unwrap() <= 1024);
        drop(store);
        println!("V5_ADOPTION_PASS pass={pass} entries=2 old_proofs=0 dirty=2 triggers=3 schema=5 protocol=1 native_usn_tested=false fixture={}", fixture.display());
    }
}


#[cfg(windows)]
#[test]
#[ignore="native Windows Factory; explicit owned FM_PRIVATE_READ_TEST_ROOT required"]
fn native_dirty_trigger_upgrade_repeated_upsert_rename_and_reopen() {
    use std::os::windows::fs::MetadataExt;
    fn ingest(store: &Store, root: &Path, path: &Path) -> Entry {
        let entry = fm_platform_windows::inspect(path).unwrap();
        {
            let _work = capacity_batches::entries(store.capacity.as_ref(), &store.db, std::slice::from_ref(&entry), root).unwrap();
            let tx = store.db.unchecked_transaction().unwrap();
            entry_ingest::entry_sql(&tx, &entry, root, 1).unwrap();
            tx.commit().unwrap();
        }
        entry
    }
    fn proofs(db: &Connection, roots: &[&Path]) {
        let tx = db.unchecked_transaction().unwrap();
        for root in roots {
            tx.execute("INSERT OR REPLACE INTO cursor_checkpoint(root,json) VALUES(?,'{}')", [raw(root)]).unwrap();
            tx.execute("INSERT OR REPLACE INTO volume_cursor(root,volume,journal,next_usn) VALUES(?,'owned-trigger-fixture','7',10)", [raw(root)]).unwrap();
        }
        tx.commit().unwrap();
    }
    fn invalidated(db: &Connection, roots: &[&Path]) {
        for root in roots {
            assert_eq!(db.query_row("SELECT count(*) FROM index_dirty WHERE root=?", [raw(root)], |r| r.get::<_,i64>(0)).unwrap(), 1);
            for table in ["cursor_checkpoint", "volume_cursor"] {
                assert_eq!(db.query_row(&format!("SELECT count(*) FROM {table} WHERE root=?"), [raw(root)], |r| r.get::<_,i64>(0)).unwrap(), 0);
            }
        }
    }
    fn upgraded(db: &Connection) {
        let definitions = db.prepare("SELECT sql FROM sqlite_schema WHERE type='trigger' AND name IN ('index_dirty_insert','index_dirty_update','index_dirty_delete') ORDER BY name").unwrap()
            .query_map([], |r| r.get::<_,String>(0)).unwrap().map(Result::unwrap).collect::<Vec<_>>();
        assert_eq!(definitions.len(), 3);
        for sql in definitions {
            assert!(sql.contains("WHERE NOT EXISTS(SELECT 1 FROM index_dirty"));
            assert!(!sql.contains("INSERT OR IGNORE INTO index_dirty"));
        }
    }
    fn record(db: &Connection) -> (i64,Vec<u8>,String) {
        assert_eq!(db.query_row("SELECT count(*) FROM entry", [], |r| r.get::<_,i64>(0)).unwrap(), 1);
        db.query_row("SELECT id,root,json FROM entry", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap()
    }
    let base = PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture root required"));
    assert!(base.is_absolute());
    let meta = std::fs::symlink_metadata(&base).unwrap();
    assert!(meta.is_dir() && meta.file_attributes() & 0x400 == 0);
    let fixture = base.join(format!("dirty-upsert-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    std::fs::create_dir(&fixture).unwrap();
    eprintln!("DIRTY_UPSERT_FIXTURE path={} retained_on_success_and_failure=true", fixture.display());
    let cache = fixture.join("cache"); let one = fixture.join("one"); let two = fixture.join("two");
    for dir in [&cache,&one,&two] { std::fs::create_dir(dir).unwrap(); }
    {
        // Fixed complete R06 schema: old triggers really exist and protocol=1.
        // This is not a current schema with selected clauses removed.
        let seed = rusqlite::Connection::open(cache.join("index-v4.sqlite")).unwrap();
        let old = include_str!("legacy_v5_dirty_v1.sql"); assert_eq!(old.len(), 3777);
        seed.execute_batch(old).unwrap();
        assert_eq!(seed.query_row("SELECT value FROM metadata WHERE key='capacity_dirty_protocol'", [], |r| r.get::<_,i64>(0)).unwrap(), 1);
        let definitions = seed.prepare("SELECT sql FROM sqlite_schema WHERE type='trigger' AND name LIKE 'index_dirty_%'").unwrap()
            .query_map([], |r| r.get::<_,String>(0)).unwrap().map(Result::unwrap).collect::<Vec<_>>();
        assert_eq!(definitions.len(), 3);
        assert!(definitions.iter().all(|sql|sql.contains("INSERT OR IGNORE INTO index_dirty")));
    }
    let store = Store::open(&cache).unwrap();
    assert!(store.db.automatic_growth_ready()); upgraded(&store.db);
    let original = one.join("owned-original.txt");
    std::fs::write(&original,b"owned").unwrap();
    let first = ingest(&store,&one,&original); let id = record(&store.db).0;
    invalidated(&store.db,&[&one]);
    proofs(&store.db,&[&one]);
    std::fs::write(&original,b"owned-updated").unwrap();
    let repeated = ingest(&store,&one,&original);
    assert_eq!(repeated.file.id,first.file.id); assert_eq!(record(&store.db).0,id);
    assert_eq!(record(&store.db).2,serde_json::to_string(&repeated).unwrap()); invalidated(&store.db,&[&one]);
    let renamed = one.join("owned-renamed.txt");
    range_mutation::apply(&store.db,range_mutation::Selection::Root(raw(&one)),range_mutation::Change::Refresh(-1)).unwrap();
    proofs(&store.db,&[&one]); std::fs::rename(&original,&renamed).unwrap();
    let same_root = ingest(&store,&one,&renamed);
    assert_eq!(same_root.file.id,first.file.id); assert_eq!(record(&store.db).0,id);
    assert_eq!(record(&store.db).2,serde_json::to_string(&same_root).unwrap()); invalidated(&store.db,&[&one]);
    let moved = two.join("owned-cross-root.txt");
    range_mutation::apply(&store.db,range_mutation::Selection::Root(raw(&one)),range_mutation::Change::Refresh(-1)).unwrap();
    proofs(&store.db,&[&one,&two]); std::fs::rename(&renamed,&moved).unwrap();
    let cross_root = ingest(&store,&two,&moved);
    assert_eq!(cross_root.file.id,first.file.id);
    let before_close = record(&store.db);
    assert_eq!(before_close.0,id); assert_eq!(before_close.1,raw(&two));
    assert_eq!(before_close.2,serde_json::to_string(&cross_root).unwrap()); invalidated(&store.db,&[&one,&two]);
    assert_eq!(store.db.query_row("SELECT refresh FROM entry", [], |r| r.get::<_,i64>(0)).unwrap(),0);
    drop(store);
    let store = Store::open(&cache).unwrap();
    upgraded(&store.db); assert_eq!(record(&store.db),before_close); invalidated(&store.db,&[&one,&two]);
    proofs(&store.db,&[&two]); std::fs::write(&moved,b"owned-after-reopen").unwrap();
    let reopened = ingest(&store,&two,&moved);
    assert_eq!(reopened.file.id,first.file.id); assert_eq!(record(&store.db).0,id);
    assert_eq!(record(&store.db).2,serde_json::to_string(&reopened).unwrap()); invalidated(&store.db,&[&one,&two]);
    assert_eq!(store.db.query_row("SELECT rowid FROM entry_fts WHERE entry_fts MATCH ?", ["\"owned-cross-root.txt\""], |r| r.get::<_,i64>(0)).unwrap(),id);
    proofs(&store.db,&[&two]);
    assert_eq!(range_mutation::apply(&store.db,range_mutation::Selection::Root(raw(&two)),range_mutation::Change::Delete).unwrap(),1);
    invalidated(&store.db,&[&one,&two]);
    assert_eq!(store.db.query_row("SELECT count(*) FROM entry", [], |r| r.get::<_,i64>(0)).unwrap(),0);
    assert_eq!(store.db.query_row("SELECT count(*) FROM entry_fts WHERE entry_fts MATCH ?", ["\"owned-cross-root.txt\""], |r| r.get::<_,i64>(0)).unwrap(),0);
    assert_eq!(store.db.query_row("PRAGMA quick_check", [], |r| r.get::<_,String>(0)).unwrap(),"ok");
    assert!(store.db.query_row("PRAGMA page_count", [], |r| r.get::<_,u64>(0)).unwrap()<=1024);
    drop(store);
    println!("DIRTY_UPSERT_PASS old_triggers_upgraded=true repeated_same_root=true same_root_rename=true cross_root=true reopened=true delete=true stable_row_id={id} native_usn_tested=false fixture={}",fixture.display());
}
