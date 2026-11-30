use super::*;
fn entry(name: &str, object: u64, size: u64, verification: EntryVerification) -> Entry {
    Entry {
        file: LocatedFile {
            path: PathBuf::from(format!("C:/admission-model/{name}")),
            id: FileId { volume: 7, object },
        },
        name: name.into(),
        is_dir: false,
        is_link: false,
        size,
        modified_ms: size,
        details: EntryDetails {
            verification,
            ..Default::default()
        },
    }
}
fn model() -> (Catalog, RowId) {
    let c = Catalog::open(Path::new(":memory:")).unwrap();
    let mut root = entry("", 1, 0, EntryVerification::HandleVerified);
    root.is_dir = true;
    let id = c.open_panel_entry(1, &root).unwrap();
    (c, id)
}
fn insert(c: &Catalog, parent: RowId, e: &Entry) -> RowId {
    c.db.execute("INSERT INTO node(parent,path,base,name,key,kind,volume,object,dir,link,size,modified,details,state) VALUES(?,?,?,?,?,'txt',?,?,?,?,?,?,?,?)",params![parent.0,raw(&e.file.path),raw(Path::new(&e.name)),e.name,e.name.to_lowercase(),e.file.id.volume,e.file.id.object,e.is_dir,e.is_link,e.size,e.modified_ms,serde_json::to_string(&e.details).unwrap(),state_text(&LoadState::Unknown)]).unwrap();
    RowId(c.db.last_insert_rowid())
}
#[test]
fn admission_capture_preserves_real_identity_and_metadata_columns() {
    let (mut c, root) = model();
    let e = entry("a.txt", 12, 321, EntryVerification::DirectorySnapshot);
    let row = insert(&c, root, &e);
    c.project(1, &ViewOptions::default(), None, 0).unwrap();
    assert_eq!(
        c.capture_entries(1, Some(row)).unwrap(),
        vec![(row, e.clone())]
    );
    let mut exact = e.clone();
    exact.size = 456;
    exact.details.verification = EntryVerification::HandleVerified;
    let (patch, sort) = c
        .apply_metadata(row, &e, Ok(exact.clone()))
        .unwrap()
        .unwrap();
    assert!(sort);
    assert_eq!(patch.row, row);
    assert_eq!(patch.entry, exact);
    assert!(patch.available);
    // Late failed completion must not replace a newer verified observation.
    let (late, _) = c
        .apply_metadata(row, &e, Err("old failure".into()))
        .unwrap()
        .unwrap();
    assert_eq!(late.entry, exact);
    assert!(late.available);
    let mut wrong = e.clone();
    wrong.file.id.object = 99;
    assert!(
        c.apply_metadata(row, &wrong, Ok(wrong.clone()))
            .unwrap()
            .is_none()
    );
}
#[test]
fn admission_failure_retains_row_values_and_orders_unresolved_tail() {
    let (mut c, root) = model();
    let pending = entry("a.txt", 12, 1, EntryVerification::DirectorySnapshot);
    let row = insert(&c, root, &pending);
    let exact = entry("b.txt", 13, 10, EntryVerification::HandleVerified);
    insert(&c, root, &exact);
    let failed = c
        .apply_metadata(row, &pending, Err("identity changed".into()))
        .unwrap()
        .unwrap()
        .0;
    assert_eq!(failed.entry.name, "a.txt");
    assert_eq!(failed.entry.size, 1);
    assert!(failed.available);
    assert!(!matches!(failed.state, LoadState::Failed(_)));
    for descending in [false, true] {
        c.project(
            1,
            &ViewOptions {
                sort: SortKey::Size,
                descending,
                ..Default::default()
            },
            None,
            0,
        )
        .unwrap();
        let rows = c.page(1, 0).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].id, row);
        let status = c.metadata_status(1).unwrap();
        assert_eq!(status.pending, 0);
        assert_eq!(status.failed, 1);
    }
    assert_eq!(c.capture_entries(1, Some(row)).unwrap().len(),1); // native capture must still reverify
}
#[test]
fn admission_precise_sort_rescans_pending_collapsed_descendants() {
    let (c, root) = model();
    let mut folder = entry("folder", 2, 0, EntryVerification::HandleVerified);
    folder.is_dir = true;
    let dir = insert(&c, root, &folder);
    insert(
        &c,
        dir,
        &entry("pending.txt", 3, 123, EntryVerification::DirectorySnapshot),
    );
    assert!(c.pending_metadata(root).unwrap());
    c.resync_queue(1).unwrap();
    let queued: usize =
        c.db.query_row(
            "SELECT count(*) FROM work WHERE panel=1 AND node=?",
            [dir.0],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(queued, 1);
}

#[test]
fn admission_lost_verified_identity_invalidates_precise_sort_order() {
    let (mut c, root) = model();
    let exact = entry("a.txt", 19, 14, EntryVerification::HandleVerified);
    let row = insert(&c, root, &exact);
    let (patch, sort_changed) = c
        .apply_metadata(row, &exact, Err("identity changed".into()))
        .unwrap()
        .unwrap();
    assert!(sort_changed);
    assert!(patch.available);
    assert_eq!(patch.entry.size, 14);
}

#[test]
fn p0_inaccessible_metadata_retains_record_and_only_explicit_refresh_retries() {
    let (mut c,root)=model();
    let e=entry("protected.txt",77,321,EntryVerification::DirectorySnapshot);
    let row=insert(&c,root,&e);
    let patch=c.apply_metadata(row,&e,Err("access denied".into())).unwrap().unwrap().0;
    assert!(patch.available);assert_eq!(patch.entry.size,321);
    assert!(!patch.entry.details.verification.pending());
    c.project(1,&ViewOptions::default(),None,0).unwrap();
    assert_eq!(c.metadata_status(1).unwrap().failed,1);
    assert_eq!(c.metadata_status(1).unwrap().pending,0);
    c.retry_failed_metadata(root).unwrap();
    assert!(c.entry(row).unwrap().details.verification.pending());
}
#[test]
fn p0_access_time_provenance_does_not_invalidate_the_file_version() {
    let(mut c,root)=model();let e=entry("stable.txt",91,321,EntryVerification::DirectorySnapshot);
    let row=insert(&c,root,&e);let mut captured=e.clone();captured.details.accessed_ms=Some(123);
    let mut exact=e.clone();exact.details.verification=EntryVerification::HandleVerified;
    c.apply_metadata(row,&captured,Ok(exact.clone())).unwrap();
    assert_eq!(c.entry(row).unwrap(),exact);
}
