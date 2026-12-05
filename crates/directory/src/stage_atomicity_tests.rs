//! Actual stage visibility, cancellation cleanup, and commit boundaries.
use super::*;

fn read_only(file: &Path) -> Connection {
    let db = Connection::open_with_flags(file, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    db.busy_timeout(std::time::Duration::ZERO).unwrap();
    db
}

#[test]
fn r34_scan_stage_cancel_keeps_schema_unpublished_and_catalog_unchanged() {
    let sample = tests::Sample::new();
    let root = sample.root();
    fs::write(root.join("old.txt"), b"old membership").unwrap();
    let mut catalog = sample.catalog();
    let id = catalog.open_panel(1, &root).unwrap();
    catalog.scan(id, &Cancel::default()).unwrap();
    catalog.project(1, &ViewOptions::default(), None, 0).unwrap();
    let old_row = catalog.page(1, 0).unwrap()[0].id;
    fs::write(root.join("new.txt"), b"unpublished membership").unwrap();

    let file = sample.0.join("cancelled-stage.sqlite");
    let cancel = Cancel::default();
    let mut observed = 0;
    let result = prepare_scan_with_workers(
        catalog.entry(id).unwrap(), file.clone(), &cancel, 1, || {
            observed += 1;
            // The first membership row has been inserted on the producer's
            // connection. A separate reader must still see neither table;
            // autocommitted CREATEs would expose both before this cancellation.
            let reader = read_only(&file);
            let tables: usize = reader.query_row(
                "SELECT count(*) FROM sqlite_schema WHERE name IN ('stage','bad')",
                [], |row| row.get(0),
            ).unwrap();
            assert_eq!(tables, 0, "stage schema escaped before membership commit");
            drop(reader);
            cancel.cancel();
        },
    );
    assert!(result.is_err(), "a cancelled stage must not be published");
    assert_eq!(observed, 1);
    assert!(!file.exists(), "cancelled stage file was not discarded");
    assert!(!file.with_extension("sqlite-journal").exists(), "cancelled stage journal was not discarded");
    catalog.project(1, &ViewOptions::default(), None, 0).unwrap();
    let rows = catalog.page(1, 0).unwrap();
    assert_eq!(rows.len(), 1, "partial staged membership reached the catalog");
    assert_eq!(rows[0].id, old_row);
    assert_eq!(catalog.entry(old_row).unwrap().file.path, root.join("old.txt"));
}

#[test]
fn r34_scan_stage_both_prepare_paths_return_only_committed_membership() {
    let sample = tests::Sample::new();
    let root = sample.root();
    fs::write(root.join("a.txt"), b"first").unwrap();
    fs::write(root.join("z.txt"), b"last").unwrap();
    let mut catalog = sample.catalog();
    let id = catalog.open_panel(1, &root).unwrap();
    for use_snapshot_path in [false, true] {
        let file = sample.0.join(format!("committed-stage-{use_snapshot_path}.sqlite"));
        let entry = catalog.entry(id).unwrap();
        // The snapshot entry point retains its existing unsupported-filesystem
        // fallback; this test does not require that fallback to be disabled.
        let stage = if use_snapshot_path {
            prepare_scan_for_view(entry, file.clone(), &Cancel::default(), true).unwrap()
        } else {
            prepare_scan_with_workers(entry, file.clone(), &Cancel::default(), 1, || {}).unwrap()
        };
        let reader = read_only(&file);
        let tables: usize = reader.query_row(
            "SELECT count(*) FROM sqlite_schema WHERE name IN ('stage','bad')",
            [], |row| row.get(0),
        ).unwrap();
        assert_eq!(tables, 2, "completed stage schema was not committed");
        let names = {
            let mut statement = reader.prepare("SELECT name FROM stage ORDER BY name").unwrap();
            let rows = statement.query_map([], |row| row.get::<_, String>(0)).unwrap();
            rows.collect::<rusqlite::Result<Vec<_>>>().unwrap()
        };
        assert_eq!(names, ["a.txt", "z.txt"]);
        let bad: usize = reader.query_row("SELECT count(*) FROM bad", [], |row| row.get(0)).unwrap();
        assert_eq!(bad, 0);
        let page_size: usize = reader.query_row("PRAGMA page_size", [], |row| row.get(0)).unwrap();
        assert_eq!(page_size as u64, crate::sqlite_paths::PRIVATE_PAGE_SIZE);
        drop(reader);
        assert!(!file.with_extension("sqlite-journal").exists(), "commit left a stage journal");
        drop(stage);
        assert!(!file.exists(), "completed stage was not discarded after consumption");
    }
}
