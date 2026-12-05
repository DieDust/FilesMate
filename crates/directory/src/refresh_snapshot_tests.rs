//! Regression for native directory-record size versus handle allocation size.
use super::*;
#[test]
fn complete_native_refresh_leaves_equal_sibling_rows_unwritten() {
    let fixture = tests::Sample::new();
    let root = fixture.root();
    for name in ["changed.txt", "left.txt", "right.txt"] {
        fs::write(root.join(name), b"owned").unwrap();
    }
    let mut catalog = fixture.catalog();
    let parent = catalog.open_panel(1, &root).unwrap();
    catalog.scan(parent, &Cancel::default()).unwrap();
    catalog.db.execute(
        "UPDATE node SET details=json_set(details,'$.verification','DirectorySnapshot') WHERE parent=?",
        [parent.0],
    ).unwrap();
    let staged = prepare_scan(catalog.entry(parent).unwrap(), fixture.0.join("changed.sqlite"),
        &Cancel::default(), || {}).unwrap();
    let stage = Connection::open(&staged.file).unwrap();
    stage.execute("UPDATE stage SET details=json_set(details,'$.verification','DirectorySnapshot')", []).unwrap();
    stage.execute("UPDATE stage SET size=size+1 WHERE name='changed.txt'", []).unwrap();
    drop(stage);

    catalog.db.execute_batch("CREATE TEMP TABLE wrote(name TEXT);
        CREATE TEMP TRIGGER audit_children AFTER UPDATE ON main.node
        WHEN NEW.parent IS NOT NULL BEGIN INSERT INTO wrote VALUES(NEW.name); END;").unwrap();
    assert!(catalog.apply_scan(parent, staged, &Cancel::default()).unwrap());
    let mut query = catalog.db.prepare("SELECT name FROM wrote ORDER BY name").unwrap();
    let updated = query.query_map([], |row| row.get::<_, String>(0)).unwrap()
        .collect::<rusqlite::Result<Vec<_>>>().unwrap();
    assert_eq!(updated, ["changed.txt"]);
}
#[test]
fn refresh_reuse_directory_record_retains_verified_metadata_without_reprojection() {
    let sample=tests::Sample::new();let root=sample.root();fs::create_dir(root.join("folder")).unwrap();fs::write(root.join("file.txt"),b"owned").unwrap();
    let mut c=sample.catalog();let id=c.open_panel(1,&root).unwrap();c.scan(id,&Cancel::default()).unwrap();
    c.db.execute("UPDATE node SET size=4096 WHERE parent=? AND dir=1",[id.0]).unwrap();
    let before=c.db.query_row("SELECT details FROM node WHERE parent=? AND dir=1",[id.0],|r|r.get::<_,String>(0)).unwrap();
    let stage=prepare_scan(c.entry(id).unwrap(),sample.0.join("snapshot.sqlite"),&Cancel::default(),||{}).unwrap();
    let db=Connection::open(&stage.file).unwrap();db.execute_batch("UPDATE stage SET details=json_set(details,'$.verification','DirectorySnapshot'); UPDATE stage SET size=0 WHERE dir=1").unwrap();drop(db);
    assert!(!c.apply_scan(id,stage,&Cancel::default()).unwrap());
    let (size,details)=c.db.query_row("SELECT size,details FROM node WHERE parent=? AND dir=1",[id.0],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?))).unwrap();
    assert_eq!(size,4096);assert_eq!(details,before);assert!(serde_json::from_str::<EntryDetails>(&details).unwrap().verification.verified());
}
#[test]
fn refresh_reuse_snapshot_version_changes_still_invalidate() {
    for update in ["UPDATE stage SET size=size+1 WHERE dir=0","UPDATE stage SET modified=modified+1 WHERE dir=1","UPDATE stage SET details=json_set(details,'$.attributes',99) WHERE dir=1","UPDATE stage SET details=json_set(details,'$.created_ms',1) WHERE dir=1","UPDATE stage SET object=object+1 WHERE dir=1"] {
        let sample=tests::Sample::new();let root=sample.root();fs::create_dir(root.join("folder")).unwrap();fs::write(root.join("file.txt"),b"owned").unwrap();
        let mut c=sample.catalog();let id=c.open_panel(1,&root).unwrap();c.scan(id,&Cancel::default()).unwrap();
        let stage=prepare_scan(c.entry(id).unwrap(),sample.0.join("snapshot.sqlite"),&Cancel::default(),||{}).unwrap();
        let db=Connection::open(&stage.file).unwrap();db.execute_batch("UPDATE stage SET details=json_set(details,'$.verification','DirectorySnapshot')").unwrap();db.execute_batch(update).unwrap();drop(db);
        assert!(c.apply_scan(id,stage,&Cancel::default()).unwrap(),"{update}");
    }
}


#[test]
fn ordinary_refresh_access_only_keeps_verified_details_selection_and_content_version() {
    for failed in [false,true] {
        let sample=tests::Sample::new();let root=sample.root();fs::write(root.join("file.txt"),b"owned access fixture").unwrap();
        let mut c=sample.catalog();let id=c.open_panel(1,&root).unwrap();c.scan(id,&Cancel::default()).unwrap();
        c.project(1,&ViewOptions::default(),None,0).unwrap();let row=c.page(1,0).unwrap()[0].id;
        if failed {let mut details=c.entry(row).unwrap().details;details.verification=EntryVerification::Failed("owned terminal denial".into());
            c.db.execute("UPDATE node SET details=? WHERE id=?",params![serde_json::to_string(&details).unwrap(),row.0]).unwrap();}
        let before=c.entry(row).unwrap();c.select(1,SelectionCommand::One{row,toggle:false}).unwrap();
        for n in 1..=3 {
            let stage=prepare_scan(c.entry(id).unwrap(),sample.0.join(format!("access-{n}.sqlite")),&Cancel::default(),||{}).unwrap();
            let db=Connection::open(&stage.file).unwrap();
            db.execute("UPDATE stage SET details=json_set(details,'$.verification','DirectorySnapshot','$.accessed_ms',?)",[before.details.accessed_ms.unwrap_or(0)+n]).unwrap();drop(db);
            assert!(!c.apply_scan_with_access(id,stage,&Cancel::default(),false).unwrap());
            let after=c.entry(row).unwrap();assert_eq!(after,before);assert!(after.same_file_version(&before));
            assert!(!c.pending_metadata(id).unwrap());
            c.project(1,&ViewOptions::default(),None,0).unwrap();assert!(c.page(1,0).unwrap()[0].selected);
            assert_eq!(c.metadata_status(1).unwrap().failed,usize::from(failed));
        }
    }
}

#[test]
fn ordinary_refresh_content_identity_and_reparse_changes_still_invalidate() {
    for update in ["UPDATE stage SET size=size+1","UPDATE stage SET modified=modified+1",
        "UPDATE stage SET details=json_set(details,'$.attributes',99)",
        "UPDATE stage SET details=json_set(details,'$.created_ms',1)",
        "UPDATE stage SET object=object+1","UPDATE stage SET link=1"] {
        let sample=tests::Sample::new();let root=sample.root();fs::write(root.join("file.txt"),b"owned version fixture").unwrap();
        let mut c=sample.catalog();let id=c.open_panel(1,&root).unwrap();c.scan(id,&Cancel::default()).unwrap();
        let stage=prepare_scan(c.entry(id).unwrap(),sample.0.join("changed.sqlite"),&Cancel::default(),||{}).unwrap();
        let db=Connection::open(&stage.file).unwrap();db.execute_batch("UPDATE stage SET details=json_set(details,'$.verification','DirectorySnapshot')").unwrap();db.execute_batch(update).unwrap();drop(db);
        assert!(c.apply_scan_with_access(id,stage,&Cancel::default(),false).unwrap(),"{update}");
    }
}

#[test]
fn explicit_access_order_requests_verified_observations_without_retrying_terminal_denials() {
    let sample=tests::Sample::new();let root=sample.root();fs::write(root.join("available.txt"),b"owned available").unwrap();fs::write(root.join("denied.txt"),b"owned denied model").unwrap();
    let mut c=sample.catalog();let id=c.open_panel(1,&root).unwrap();c.scan(id,&Cancel::default()).unwrap();
    c.project(1,&ViewOptions::default(),None,0).unwrap();let rows=c.page(1,0).unwrap();
    let verified=rows.iter().find(|r|r.entry.name=="available.txt").unwrap().id;
    let denied=rows.iter().find(|r|r.entry.name=="denied.txt").unwrap().id;
    let mut details=c.entry(denied).unwrap().details;details.verification=EntryVerification::Failed("owned terminal denial".into());
    c.db.execute("UPDATE node SET details=? WHERE id=?",params![serde_json::to_string(&details).unwrap(),denied.0]).unwrap();
    let root_before=c.entry(id).unwrap();let denied_before=c.entry(denied).unwrap();
    assert!(!c.require_access_metadata(id).unwrap());assert!(!c.pending_metadata(id).unwrap(),"a fresh verified cache must sort without re-reading metadata");
    let stage=prepare_scan(c.entry(id).unwrap(),sample.0.join("ignored-access.sqlite"),&Cancel::default(),||{}).unwrap();
    let db=Connection::open(&stage.file).unwrap();db.execute_batch("UPDATE stage SET details=json_set(details,'$.verification','DirectorySnapshot','$.accessed_ms',coalesce(json_extract(details,'$.accessed_ms'),0)+1)").unwrap();drop(db);
    assert!(!c.apply_scan_with_access(id,stage,&Cancel::default(),false).unwrap());
    assert_eq!(c.db.query_row("SELECT count(*) FROM stale_access",[],|r|r.get::<_,usize>(0)).unwrap(),1,"only the verified row with an ignored observation needs access revalidation");
    assert!(c.require_access_metadata(id).unwrap());assert!(c.entry(verified).unwrap().details.verification.pending());
    assert_eq!(c.entry(id).unwrap(),root_before,"a nonvisible root must not remain pending forever");
    assert_eq!(c.entry(denied).unwrap(),denied_before);assert_eq!(c.metadata_status(1).unwrap().failed,1);
    let expected=c.entry(verified).unwrap();let exact=fm_platform_windows::inspect(&expected.file.path).unwrap();
    c.apply_metadata(verified,&expected,Ok(exact)).unwrap();assert!(!c.pending_metadata(id).unwrap());
    assert_eq!(c.db.query_row("SELECT count(*) FROM stale_access",[],|r|r.get::<_,usize>(0)).unwrap(),0);
    c.require_access_metadata(id).unwrap();assert!(!c.pending_metadata(id).unwrap(),"completed handle metadata must clear the stale access mark");
    assert_eq!(c.entry(denied).unwrap(),denied_before);
}

#[test]
fn ignored_access_marks_clear_on_real_scan_and_deleted_identity() {
    let sample=tests::Sample::new();let root=sample.root();let file=root.join("file.txt");fs::write(&file,b"owned access marker").unwrap();
    let mut c=sample.catalog();let id=c.open_panel(1,&root).unwrap();c.scan(id,&Cancel::default()).unwrap();
    for pass in 0..2 {
        let stage=prepare_scan(c.entry(id).unwrap(),sample.0.join(format!("ignored-{pass}.sqlite")),&Cancel::default(),||{}).unwrap();
        let db=Connection::open(&stage.file).unwrap();db.execute_batch("UPDATE stage SET details=json_set(details,'$.verification','DirectorySnapshot','$.accessed_ms',coalesce(json_extract(details,'$.accessed_ms'),0)+1)").unwrap();drop(db);
        c.apply_scan_with_access(id,stage,&Cancel::default(),false).unwrap();
        assert_eq!(c.db.query_row("SELECT count(*) FROM stale_access",[],|r|r.get::<_,usize>(0)).unwrap(),1);
        if pass==0 {c.scan(id,&Cancel::default()).unwrap();}
        else {fs::remove_file(&file).unwrap();c.scan(id,&Cancel::default()).unwrap();}
        assert_eq!(c.db.query_row("SELECT count(*) FROM stale_access",[],|r|r.get::<_,usize>(0)).unwrap(),0);
        c.require_access_metadata(id).unwrap();assert!(!c.pending_metadata(id).unwrap());
    }
}
