use super::*;

fn fixture() -> (Catalog, Vec<(RowId, Entry, Entry)>, PathBuf) {
    let path = std::env::temp_dir().join(format!("fm-r6-metadata-batch-{}-{}", std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    std::fs::create_dir(&path).unwrap();
    let catalog = Catalog::open(Path::new(":memory:")).unwrap();
    let root = fm_platform_windows::inspect(&path).unwrap();
    let parent = catalog.open_panel_entry(1, &root).unwrap();
    let mut rows = Vec::new();
    for name in ["first.txt", "second.txt"] {
        std::fs::write(path.join(name), format!("owned-{name}\n")).unwrap();
        let exact = fm_platform_windows::inspect(&path.join(name)).unwrap();
        let mut pending = exact.clone();
        pending.details.verification = EntryVerification::DirectorySnapshot;
        // A pending-count fixture must lack attributes, matching both old and indexed predicates.
        pending.details.attributes = None;
        catalog.db.execute("INSERT INTO node(parent,path,base,name,key,kind,volume,object,dir,link,size,modified,details,state) VALUES(?,?,?,?,?,'txt',?,?,?,?,?,?,?,?)",
            params![parent.0,raw(&pending.file.path),raw(Path::new(name)),name,name,pending.file.id.volume,pending.file.id.object,false,false,pending.size,pending.modified_ms,serde_json::to_string(&pending.details).unwrap(),state_text(&LoadState::Unknown)]).unwrap();
        rows.push((RowId(catalog.db.last_insert_rowid()), pending, exact));
    }
    println!("R6_METADATA_FIXTURE={}", path.display());
    (catalog, rows, path)
}
fn verify_sources(rows: &[(RowId, Entry, Entry)]) {
    for (_, _, exact) in rows {
        assert_eq!(fm_platform_windows::inspect(&exact.file.path).unwrap().file, exact.file);
        assert_eq!(std::fs::read(&exact.file.path).unwrap(), format!("owned-{}\n", exact.name).as_bytes());
    }
}

#[test]
fn r6_metadata_batch_commit_keeps_all_native_identities_and_verified_values() {
    let (mut catalog, rows, _) = fixture();
    catalog.project(1, &ViewOptions::default(), None, 0).unwrap();
    assert_eq!(catalog.metadata_status(1).unwrap().pending, 2);
    let transaction = catalog.metadata_transaction().unwrap();
    for (row, pending, exact) in &rows {
        let (patch, _) = catalog.apply_metadata(*row, pending, Ok(exact.clone())).unwrap().unwrap();
        assert_eq!(&patch.entry, exact); assert!(patch.available);
    }
    transaction.commit().unwrap();
    assert!(catalog.db.is_autocommit());
    assert_eq!(catalog.metadata_status(1).unwrap().pending, 0);
    assert_eq!(catalog.page(1, 0).unwrap().len(), 2);
    for (row, _, exact) in &rows { assert_eq!(catalog.entry(*row).unwrap(), *exact); }
    verify_sources(&rows);
}

#[test]
fn r6_metadata_batch_drop_and_failed_commit_rollback_without_partial_cache_publish() {
    for fail_commit in [false, true] {
        let (mut catalog, rows, _) = fixture();
        catalog.project(1, &ViewOptions::default(), None, 0).unwrap();
        catalog.db.execute_batch("CREATE TABLE deferred_batch_fault(value INTEGER REFERENCES node(id) DEFERRABLE INITIALLY DEFERRED)").unwrap();
        let transaction = catalog.metadata_transaction().unwrap();
        for (row, pending, exact) in &rows {
            catalog.apply_metadata(*row, pending, Ok(exact.clone())).unwrap().unwrap();
        }
        if fail_commit {
            catalog.db.execute("INSERT INTO deferred_batch_fault VALUES(-99999)", []).unwrap();
            assert!(transaction.commit().is_err());
        } else { drop(transaction); }
        assert!(catalog.db.is_autocommit());
        assert_eq!(catalog.metadata_status(1).unwrap().pending, 2);
        assert_eq!(catalog.page(1, 0).unwrap().len(), 2);
        for (row, pending, _) in &rows { assert_eq!(catalog.entry(*row).unwrap(), *pending); }
        verify_sources(&rows);
    }
}

#[test]
fn metadata_status_index_preserves_visibility_duplicates_and_state_transitions() {
    let (mut catalog, rows, _) = fixture();
    catalog.project(1, &ViewOptions::default(), None, 0).unwrap();
    let assert_equivalent = |expected_pending: u64, expected_failed: u64| {
        let reference: (u64,u64) = catalog.db.query_row("SELECT coalesce(sum(json_extract(n.details,'$.verification')='DirectorySnapshot' AND json_extract(n.details,'$.attributes') IS NULL),0),coalesce(sum(json_type(n.details,'$.verification.Failed') IS NOT NULL),0) FROM visible v JOIN node n ON n.id=v.node WHERE v.panel=1", [], |r| Ok((r.get(0)?,r.get(1)?))).unwrap();
        let actual = catalog.metadata_status(1).unwrap();
        assert_eq!(reference, (expected_pending,expected_failed));
        assert_eq!((actual.pending as u64,actual.failed as u64),reference);
        let empty = catalog.metadata_status(999).unwrap();
        assert_eq!((empty.pending,empty.failed),(0,0));
    };
    assert_equivalent(2,0);
    catalog.db.execute("INSERT INTO visible(panel,seq,node,depth) VALUES(1,10,?,0)", [rows[0].0.0]).unwrap();
    assert_equivalent(3,0);
    catalog.db.execute("UPDATE node SET details=json_set(details,'$.verification',json_object('Failed','owned test')) WHERE id=?",[rows[0].0.0]).unwrap();
    assert_equivalent(1,2);
    catalog.db.execute("DELETE FROM visible WHERE panel=1 AND node=?",[rows[0].0.0]).unwrap();
    assert_equivalent(1,0);
    {
        let transaction = catalog.metadata_transaction().unwrap();
        catalog.db.execute("UPDATE node SET details=json_set(details,'$.attributes',json_object()) WHERE id=?",[rows[1].0.0]).unwrap();
        assert_equivalent(0,0);
        drop(transaction);
    }
    assert_equivalent(1,0);
    verify_sources(&rows);
}
