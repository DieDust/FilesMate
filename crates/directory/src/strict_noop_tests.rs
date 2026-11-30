//! R35 production-SQL regressions for strict scan membership no-op detection.
//!
//! Integrate as a child of catalog.rs (not crate root):
//! #[cfg(test)]
//! #[path = "C:/FilesMate-QA/2026-10-15/task/r35-proposals/strict-noop-tests/strict_noop_tests.rs"]
//! mod strict_noop_tests;
//!
//! These five new tests call real prepare_scan/apply_scan. No guard query is
//! copied into a test implementation. Filesystem work is confined to Sample.
//! Existing deletion/replacement/access-normalization tests remain complementary:
//! - refresh_snapshot_tests::ignored_access_marks_clear_on_real_scan_and_deleted_identity
//! - tests::entry_identity_hard_links_rename_replacement_and_anchor
//! - tests::renamed_parent_preserves_descendant_identity_and_selection
//! - stage_atomicity_tests::r34_scan_stage_cancel_keeps_schema_unpublished_and_catalog_unchanged
//! - stage_atomicity_tests::r34_scan_stage_both_prepare_paths_return_only_committed_membership
use super::*;
use rusqlite::types::Value;

fn page(catalog: &mut Catalog) -> Vec<DirectoryRow> {
    catalog.project(1, &ViewOptions::default(), None, 0).unwrap();
    catalog.page(1, 0).unwrap()
}

fn expand_owned(catalog: &mut Catalog, root: RowId) {
    catalog.enqueue_expansion(1, root, Expansion::All).unwrap();
    while let Some((node, depth)) = catalog.next_work(1).unwrap() {
        catalog.scan(node, &Cancel::default()).unwrap();
        catalog.finish_work(1, node, depth, !catalog.entry(node).unwrap().is_link).unwrap();
    }
}

/// Native enumeration can advance access time. Copy only the known details
/// strings into the owned completed stage; do not erase any other differences.
fn normalized_stage(catalog: &Catalog, parent: RowId, file: PathBuf) -> ScanStage {
    let stage = prepare_scan(catalog.entry(parent).unwrap(), file, &Cancel::default(), || {}).unwrap();
    assert!(stage.terminal.is_none());
    let known = {
        let mut statement = catalog.db.prepare("SELECT base,details FROM node WHERE parent=? ORDER BY id").unwrap();
        let rows = statement.query_map([parent.0], |row| Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, String>(1)?))).unwrap();
        rows.collect::<rusqlite::Result<Vec<_>>>().unwrap()
    };
    let source = Connection::open(&stage.file).unwrap();
    let count: usize = source.query_row("SELECT count(*) FROM stage", [], |row| row.get(0)).unwrap();
    assert_eq!(count, known.len(), "the unchanged fixture must really enumerate the same members");
    for (base, details) in known {
        assert_eq!(source.execute("UPDATE stage SET details=?1 WHERE base=?2", params![details, base]).unwrap(), 1);
    }
    drop(source);
    stage
}

/// BEFORE INSERT matters: SQLite fires it even when UPSERT resolves to UPDATE.
/// Root terminal-state writes are intentionally excluded, while child and
/// expanded-descendant writes remain observable.
fn audit_children(catalog: &Catalog) {
    catalog.db.execute_batch(
        "CREATE TEMP TABLE owned_member_write(op TEXT NOT NULL);
         CREATE TEMP TRIGGER owned_member_insert BEFORE INSERT ON main.node
           WHEN NEW.parent IS NOT NULL BEGIN INSERT INTO owned_member_write VALUES('insert'); END;
         CREATE TEMP TRIGGER owned_member_update AFTER UPDATE ON main.node
           WHEN OLD.parent IS NOT NULL BEGIN INSERT INTO owned_member_write VALUES('update'); END;
         CREATE TEMP TRIGGER owned_member_delete AFTER DELETE ON main.node
           WHEN OLD.parent IS NOT NULL BEGIN INSERT INTO owned_member_write VALUES('delete'); END;"
    ).unwrap();
}

fn writes(catalog: &Catalog, operation: &str) -> usize {
    catalog.db.query_row("SELECT count(*) FROM owned_member_write WHERE op=?", [operation], |row| row.get(0)).unwrap()
}

fn strings(catalog: &Catalog, sql: &str) -> Vec<String> {
    let mut statement = catalog.db.prepare(sql).unwrap();
    let rows = statement.query_map([], |row| row.get::<_, String>(0)).unwrap();
    rows.collect::<rusqlite::Result<Vec<_>>>().unwrap()
}

fn durable_snapshot(catalog: &Catalog) -> Vec<Vec<String>> {
    [
        "SELECT json_array(id,parent,hex(path),hex(base),name,key,kind,volume,object,dir,link,size,modified,details,available,state) FROM node ORDER BY id",
        "SELECT json_array(panel,node) FROM selection ORDER BY panel,node",
        "SELECT json_array(panel,node) FROM expanded ORDER BY panel,node",
        "SELECT json_array(parent,name,message) FROM issue ORDER BY parent,name,message",
        "SELECT json_array(node) FROM stale_access ORDER BY node",
        "SELECT json_array(name,seq) FROM sqlite_sequence ORDER BY name",
    ].into_iter().map(|sql| strings(catalog, sql)).collect()
}

fn assert_detached_and_clean(catalog: &Catalog, consumed_file: &Path) {
    let databases = {
        let mut statement = catalog.db.prepare("PRAGMA database_list").unwrap();
        let rows = statement.query_map([], |row| row.get::<_, String>(1)).unwrap();
        rows.collect::<rusqlite::Result<Vec<_>>>().unwrap()
    };
    assert!(!databases.iter().any(|name| name == "incoming"), "incoming stage was not detached");
    for table in ["stage", "bad"] {
        let count: usize = catalog.db.query_row(&format!("SELECT count(*) FROM temp.{table}"), [], |row| row.get(0)).unwrap();
        assert_eq!(count, 0, "temporary {table} escaped commit/rollback cleanup");
    }
    assert!(!consumed_file.exists(), "consumed private stage was not discarded");
    assert!(!consumed_file.with_extension("sqlite-journal").exists());
}

fn single_child(sample: &tests::Sample) -> (Catalog, RowId, RowId) {
    let root = sample.root();
    fs::write(root.join("owned.txt"), b"strict owned membership fixture").unwrap();
    let mut catalog = sample.catalog();
    let parent = catalog.open_panel(1, &root).unwrap();
    catalog.scan(parent, &Cancel::default()).unwrap();
    let child = page(&mut catalog)[0].id;
    catalog.select(1, SelectionCommand::One { row: child, toggle: false }).unwrap();
    (catalog, parent, child)
}

#[test]
fn r35_strict_same_membership_skips_child_insert_update_and_preserves_expanded_selection() {
    let sample = tests::Sample::new();
    let root = sample.root();
    fs::create_dir(root.join("folder")).unwrap();
    fs::write(root.join("folder/selected.txt"), b"selected descendant").unwrap();
    fs::write(root.join("root.txt"), b"root child").unwrap();
    let mut catalog = sample.catalog();
    let parent = catalog.open_panel(1, &root).unwrap();
    expand_owned(&mut catalog, parent);
    let visible = page(&mut catalog);
    let leaf = visible.iter().find(|row| row.entry.name == "selected.txt").unwrap().id;
    let folder = visible.iter().find(|row| row.entry.name == "folder").unwrap().id;
    catalog.select(1, SelectionCommand::One { row: leaf, toggle: false }).unwrap();
    let before_rows = page(&mut catalog);
    assert!(before_rows.iter().any(|row| row.id == folder && row.expanded));
    assert!(before_rows.iter().any(|row| row.id == leaf && row.selected));
    let before = durable_snapshot(&catalog);
    let file = sample.0.join("strict-same.sqlite");
    let stage = normalized_stage(&catalog, parent, file.clone());
    audit_children(&catalog);

    assert!(!catalog.apply_scan(parent, stage, &Cancel::default()).unwrap());
    assert_eq!(writes(&catalog, "insert"), 0, "unchanged membership still attempted an UPSERT insert");
    assert_eq!(writes(&catalog, "update"), 0, "unchanged membership still updated a cached child");
    assert_eq!(writes(&catalog, "delete"), 0);
    assert_eq!(durable_snapshot(&catalog), before, "RowIds, descendants, selection, expansion or ID sequence changed");
    let after_rows = page(&mut catalog);
    assert_eq!(after_rows.iter().map(|row| row.id).collect::<Vec<_>>(), before_rows.iter().map(|row| row.id).collect::<Vec<_>>());
    assert!(after_rows.iter().any(|row| row.id == folder && row.expanded));
    assert!(after_rows.iter().any(|row| row.id == leaf && row.selected && row.entry.file.path == root.join("folder/selected.txt")));
    assert_detached_and_clean(&catalog, &file);
}

#[test]
fn r35_path_name_key_and_kind_differences_take_the_real_upsert_path() {
    for column in ["path", "name", "key", "kind"] {
        let sample = tests::Sample::new();
        let (mut catalog, parent, child) = single_child(&sample);
        let stage = normalized_stage(&catalog, parent, sample.0.join(format!("changed-{column}.sqlite")));
        let file = stage.file.clone();
        let value = match column {
            "path" => Value::Blob(raw(&stage.entry.file.path.join("different-display-location.txt"))),
            "name" => Value::Text("owned display name".into()),
            "key" => Value::Text("owned-different-order-key".into()),
            "kind" => Value::Text("owned-different-kind".into()),
            _ => unreachable!(),
        };
        let source = Connection::open(&stage.file).unwrap();
        assert_eq!(source.execute(&format!("UPDATE stage SET {column}=?1"), params![value.clone()]).unwrap(), 1);
        drop(source);
        audit_children(&catalog);

        // Preserve the pre-existing changed/reprojection return semantics: these
        // fields were not all part of metadata_changed. The persisted upsert is
        // the required observable here, not a newly invented boolean contract.
        catalog.apply_scan(parent, stage, &Cancel::default()).unwrap();
        assert!(writes(&catalog, "insert") > 0, "{column} difference skipped the original UPSERT");
        assert!(writes(&catalog, "update") > 0, "{column} difference did not update the existing row");
        let actual: Value = catalog.db.query_row(&format!("SELECT {column} FROM node WHERE id=?1"), [child.0], |row| row.get(0)).unwrap();
        assert_eq!(actual, value, "{column} difference was silently swallowed");
        assert_eq!(catalog.db.query_row("SELECT count(*) FROM selection WHERE panel=1 AND node=?", [child.0], |row| row.get::<_, usize>(0)).unwrap(), 1);
        assert_detached_and_clean(&catalog, &file);
    }
}

#[test]
fn r35_null_stage_values_keep_not_null_failures_atomic_detached_and_retryable() {
    for column in ["base", "path", "name", "key", "kind", "volume", "object", "dir", "link", "size", "modified", "details"] {
        let sample = tests::Sample::new();
        let (mut catalog, parent, child) = single_child(&sample);
        catalog.db.execute("INSERT INTO stale_access VALUES(?)", [child.0]).unwrap();
        catalog.db.execute("INSERT INTO issue VALUES(?1,NULL,'owned retained issue')", [parent.0]).unwrap();
        let before = durable_snapshot(&catalog);
        let stage = normalized_stage(&catalog, parent, sample.0.join(format!("null-{column}.sqlite")));
        let file = stage.file.clone();
        let source = Connection::open(&stage.file).unwrap();
        assert_eq!(source.execute(&format!("UPDATE stage SET {column}=NULL"), []).unwrap(), 1);
        drop(source);
        audit_children(&catalog);

        let error = catalog.apply_scan(parent, stage, &Cancel::default()).unwrap_err();
        assert!(error.contains("NOT NULL"), "{column}: original node constraint failure was swallowed or changed: {error}");
        assert_eq!(durable_snapshot(&catalog), before, "{column}: publication partially escaped its failed transaction");
        assert_eq!(writes(&catalog, "insert") + writes(&catalog, "update") + writes(&catalog, "delete"), 0,
            "{column}: transactional trigger audit escaped rollback");
        assert_detached_and_clean(&catalog, &file);

        let retry = normalized_stage(&catalog, parent, sample.0.join(format!("legal-after-null-{column}.sqlite")));
        let retry_file = retry.file.clone();
        catalog.apply_scan(parent, retry, &Cancel::default()).unwrap();
        assert_eq!(catalog.state(parent).unwrap(), LoadState::Complete);
        assert_eq!(catalog.db.query_row("SELECT count(*) FROM stale_access", [], |row| row.get::<_, usize>(0)).unwrap(), 0);
        assert_eq!(catalog.db.query_row("SELECT count(*) FROM issue WHERE parent=?", [parent.0], |row| row.get::<_, usize>(0)).unwrap(), 0);
        assert_detached_and_clean(&catalog, &retry_file);
    }
}

#[test]
fn r35_bad_unknown_and_unavailable_observations_do_not_use_membership_noop() {
    for case in ["unknown-count", "unknown-message", "bad-row", "unavailable"] {
        let sample = tests::Sample::new();
        let (mut catalog, parent, child) = single_child(&sample);
        if case == "unavailable" { catalog.db.execute("UPDATE node SET available=0 WHERE id=?", [child.0]).unwrap(); }
        let mut stage = normalized_stage(&catalog, parent, sample.0.join(format!("incomplete-{case}.sqlite")));
        let file = stage.file.clone();
        match case {
            "unknown-count" => stage.unknown_count = 1,
            // Exercise the independent defensive unknown-vector gate without
            // changing the existing terminal-state accounting for that count.
            "unknown-message" => stage.unknown.push("owned bounded unknown observation".into()),
            "bad-row" => {
                // Keep successful membership identical to isolate the independent
                // bad-table gate. Even this inconsistent owned stage must retain
                // the original bad-row/availability behavior rather than no-op.
                let source = Connection::open(&stage.file).unwrap();
                source.execute("INSERT INTO bad SELECT base,name,'owned metadata failure' FROM stage", []).unwrap();
                drop(source);
            }
            "unavailable" => {}
            _ => unreachable!(),
        }
        audit_children(&catalog);
        catalog.apply_scan(parent, stage, &Cancel::default()).unwrap();
        assert!(writes(&catalog, "insert") > 0 && writes(&catalog, "update") > 0, "{case}: incomplete/unavailable observation skipped original member publication");
        let available: bool = catalog.db.query_row("SELECT available FROM node WHERE id=?", [child.0], |row| row.get(0)).unwrap();
        assert_eq!(available, case != "bad-row", "{case}: original unavailable-member semantics changed");
        if matches!(case, "unknown-count" | "bad-row") { assert!(matches!(catalog.state(parent).unwrap(), LoadState::Partial(_))); }
        if matches!(case, "unknown-message" | "bad-row") {
            assert_eq!(catalog.db.query_row("SELECT count(*) FROM issue WHERE parent=?", [parent.0], |row| row.get::<_, usize>(0)).unwrap(), 1);
        }
        assert_detached_and_clean(&catalog, &file);
    }
}

#[test]
fn r35_same_membership_still_clears_old_issues_and_commits_complete_or_empty_state() {
    for populated in [false, true] {
        let sample = tests::Sample::new();
        let root = sample.root();
        if populated { fs::write(root.join("owned.txt"), b"same member").unwrap(); }
        let mut catalog = sample.catalog();
        let parent = catalog.open_panel(1, &root).unwrap();
        catalog.scan(parent, &Cancel::default()).unwrap();
        catalog.db.execute("INSERT INTO issue VALUES(?1,NULL,'owned obsolete issue')", [parent.0]).unwrap();
        catalog.set_state(parent, LoadState::Failed("owned prior terminal failure".into())).unwrap();
        let stage = normalized_stage(&catalog, parent, sample.0.join(format!("terminal-{populated}.sqlite")));
        let file = stage.file.clone();
        audit_children(&catalog);

        assert!(catalog.apply_scan(parent, stage, &Cancel::default()).unwrap());
        assert_eq!(catalog.state(parent).unwrap(), if populated { LoadState::Complete } else { LoadState::Empty });
        assert_eq!(catalog.db.query_row("SELECT count(*) FROM issue WHERE parent=?", [parent.0], |row| row.get::<_, usize>(0)).unwrap(), 0);
        assert_eq!(writes(&catalog, "insert") + writes(&catalog, "update") + writes(&catalog, "delete"), 0,
            "terminal/issue repair should not force a member UPSERT");
        assert_detached_and_clean(&catalog, &file);
    }
}
