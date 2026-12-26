use super::*;
pub(super) fn setup(n:usize)->(Catalog,RowId,RowId){
 let c=Catalog::open(Path::new(":memory:")).unwrap();c.foreground_retirement.borrow_mut().enabled=true;
 *c.navigation_roots.borrow_mut()=navigation_cache_policy::Roots::with_limits(0,navigation_cache_policy::MAX_BYTES);
 let root=c.open_panel_entry(1,&sort_metadata_tests::entry(1,"E:/fg-retire-owned".into(),true)).unwrap();
 for i in 0..n {let name=format!("file-{i}");let rawname=name.as_bytes();c.db.execute("INSERT INTO node(parent,path,base,name,key,kind,volume,object,dir,link,size,modified,state) VALUES(?,?,?,?,'','',1,?,0,0,1,0,?)",params![root.0,rawname,rawname,name,i as i64+2,state_text(&LoadState::Complete)]).unwrap();}
 c.set_state(root,LoadState::Complete).unwrap();let other=c.open_panel_entry(2,&sort_metadata_tests::entry(800000,"E:/fg-retire-live".into(),true)).unwrap();(c,root,other)
}
fn fk(c:&Catalog){assert!(c.db.is_autocommit());assert_eq!(c.db.query_row("SELECT count(*) FROM pragma_foreign_key_check",[],|r|r.get::<_,i64>(0)).unwrap(),0);}
fn drain(c:&Catalog){for _ in 0..100 {if !c.foreground_retirement_pending(){return;}c.pump_foreground_retirement().unwrap();}panic!("retirement failed to drain");}
#[test]fn fg_retire_close_quarantines_and_batches_without_other_panel_changes(){
 let(c,root,other)=setup(300);c.close_panel(1).unwrap();assert!(c.foreground_retirement_pending());assert!(c.entry(root).is_ok());assert!(c.root(1).is_err());
 c.pump_foreground_retirement().unwrap();assert!(c.entry(root).is_ok());assert_eq!(c.root(2).unwrap(),other);fk(&c);drain(&c);assert!(c.entry(root).is_err());assert_eq!(c.root(2).unwrap(),other);fk(&c);
}
#[test]fn fg_retire_half_cleaned_reopen_creates_distinct_root(){
 let(c,root,other)=setup(300);c.close_panel(1).unwrap();c.pump_foreground_retirement().unwrap();
 let new=c.open_panel_entry(3,&sort_metadata_tests::entry(1,"E:/fg-retire-owned".into(),true)).unwrap();assert_ne!(new,root);assert_eq!(c.db.query_row("SELECT count(*) FROM node WHERE parent=?",[new.0],|r|r.get::<_,i64>(0)).unwrap(),0);
 drain(&c);assert_eq!(c.root(3).unwrap(),new);assert_eq!(c.root(2).unwrap(),other);fk(&c);
}
#[test]fn fg_retire_same_path_new_identity_does_not_bypass_queue(){
 let(c,root,_)=setup(300);c.close_panel(1).unwrap();let new=c.open_panel_entry(3,&sort_metadata_tests::entry(999,"E:/fg-retire-owned".into(),true)).unwrap();assert!(c.entry(root).is_ok());assert_ne!(new,root);drain(&c);assert!(c.entry(new).is_ok());fk(&c);
}
#[test]fn fg_retire_shared_root_waits_for_last_panel(){
 let(c,root,_)=setup(3);c.open_panel_entry(3,&sort_metadata_tests::entry(1,"E:/fg-retire-owned".into(),true)).unwrap();c.close_panel(1).unwrap();assert!(!c.foreground_retirement_pending());assert_eq!(c.root(3).unwrap(),root);c.close_panel(3).unwrap();assert!(c.foreground_retirement_pending());drain(&c);fk(&c);
}
#[test]fn fg_retire_queue_full_falls_back_without_accumulating_roots(){
 let(c,root,other)=setup(300);c.set_state(other,LoadState::Complete).unwrap();c.close_panel(1).unwrap();c.close_panel(2).unwrap();assert!(c.entry(other).is_err());assert!(c.entry(root).is_ok());assert_eq!(c.db.query_row("SELECT count(*) FROM navigation_retiring",[],|r|r.get::<_,i64>(0)).unwrap(),1);drain(&c);fk(&c);
}
#[test]fn fg_retire_rejects_oversized_debt_without_marking(){
 let(c,root,_)=setup(3);c.db.execute("DELETE FROM panel WHERE id=1",[]).unwrap();assert!(!c.try_defer_retirement(root,foreground_retirement::DEBT_NODES+1,100,&[]).unwrap());assert!(!c.try_defer_retirement(root,4,foreground_retirement::DEBT_BYTES+1,&[]).unwrap());assert!(!c.foreground_retirement_pending());assert_eq!(c.db.query_row("SELECT count(*) FROM navigation_retiring",[],|r|r.get::<_,i64>(0)).unwrap(),0);fk(&c);
}
#[test]
fn fg_retire_depth_limit_does_not_occupy_the_job_slot() {
    let (c, root, _) = setup(0);
    let mut parent = root.0;
    for depth in 1..=64 {
        c.db.execute("INSERT INTO node(parent,path,base,name,key,kind,volume,object,dir,link,size,modified,state)
            VALUES(?1,x'00',x'00','branch','','',1,?2,1,0,0,0,'\"Complete\"')",
            params![parent, depth + 1]).unwrap();
        parent = c.db.last_insert_rowid();
    }
    c.db.execute("DELETE FROM panel WHERE id=1", []).unwrap();
    assert!(!c.try_defer_retirement(root, 65, 64 * 1024, &[]).unwrap());
    assert!(!c.foreground_retirement_pending());
    assert!(c.entry(RowId(parent)).is_ok());
    fk(&c);
}
#[test]
fn fg_retire_oversized_roots_queue_across_rapid_switches() {
    let (c, first, second) = setup(0);
    let children = c.navigation_roots.borrow().measure_nodes() - 1;
    for root in [first, second] {
        c.db.execute(
            "WITH RECURSIVE numbers(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM numbers WHERE n<?2)
             INSERT INTO node(parent,path,base,name,key,kind,volume,object,dir,link,size,modified,state)
             SELECT ?1,CAST(n AS BLOB),CAST(n AS BLOB),'file','','',1,n+1000,0,0,0,0,'\"Complete\"'
             FROM numbers",
            params![root.0, children as i64],
        ).unwrap();
        c.set_state(root, LoadState::Complete).unwrap();
    }

    c.close_panel(1).unwrap();
    c.close_panel(2).unwrap();
    let retired = c.db.query_row("SELECT count(*) FROM navigation_retiring", [], |r| r.get::<_, usize>(0)).unwrap();
    assert_eq!(retired, 2);
    for root in [first, second] {
        let count = c.db.query_row("SELECT count(*) FROM node WHERE parent=?", [root.0], |r| r.get::<_, usize>(0)).unwrap();
        assert_eq!(count, children);
    }

    let reopened = c.open_panel_entry(3, &c.entry(first).unwrap()).unwrap();
    assert_ne!(first, reopened);
    c.pump_foreground_retirement().unwrap();
    assert_eq!(c.root(3).unwrap(), reopened);
    assert!(c.entry(second).is_ok());
    fk(&c);
}
#[test]fn fg_retire_disabled_preserves_synchronous_close(){
 let(c,root,_)=setup(300);c.foreground_retirement.borrow_mut().enabled=false;c.close_panel(1).unwrap();assert!(!c.foreground_retirement_pending());assert!(c.entry(root).is_err());fk(&c);
}
#[test]
fn fg_retire_older_cache_victim_is_quarantined_before_reopen() {
    let (c, victim, retained) = setup(300);
    let smaller = c.open_panel_entry(4, &sort_metadata_tests::entry(800001, "E:/fg-retire-small".into(), true)).unwrap();
    c.set_state(smaller, LoadState::Empty).unwrap();
    c.db.execute("INSERT INTO node(parent,path,base,name,key,kind,volume,object,dir,link,size,modified,state)
                  SELECT ?2,path,base,name,key,kind,volume,object+900000,dir,link,size,modified,state FROM node WHERE parent=?1",
                 params![victim.0, retained.0]).unwrap();
    let charge = |root: RowId| c.db.query_row(navigation_cache::MEASURE,
        params![root.0, 1000, navigation_cache_policy::NODE_CHARGE as i64], |row| row.get::<_, usize>(1)).unwrap();
    let budget = charge(victim) + charge(retained) - 1;
    *c.navigation_roots.borrow_mut() = navigation_cache_policy::Roots::with_limits(3, budget);
    c.close_panel(4).unwrap();
    c.close_panel(1).unwrap();
    assert_eq!(c.navigation_roots.borrow().ids(), vec![smaller.0, victim.0]);
    c.set_state(retained, LoadState::Complete).unwrap();
    c.close_panel(2).unwrap();
    assert_eq!(c.navigation_roots.borrow().ids(), vec![retained.0]);
    assert!(c.foreground_retirement_pending());
    assert!(c.entry(smaller).is_err());

    let entry = c.entry(victim).unwrap();
    let reopened = c.open_panel_entry(3, &entry).unwrap();
    assert_ne!(reopened, victim);
    drain(&c);
    assert!(c.entry(victim).is_err());
    assert!(c.entry(retained).is_ok());
    assert_eq!(c.root(3).unwrap(), reopened);
    fk(&c);
}
#[test]fn fg_retire_late_metadata_state_and_scan_are_rejected(){
 let(mut c,root,_)=setup(3);let row=RowId(c.db.query_row("SELECT id FROM node WHERE parent=? LIMIT 1",[root.0],|r|r.get(0)).unwrap());let expected=c.entry(row).unwrap();let root_entry=c.entry(root).unwrap();c.close_panel(1).unwrap();
 assert!(c.apply_metadata(row,&expected,Ok(expected.clone())).is_err());assert!(c.set_state(row,LoadState::Loading).is_err());
 let stage=ScanStage{entry:root_entry,file:PathBuf::from("unused-owned-stage"),inline:None,#[cfg(windows)] packed:None,terminal:None,unknown:vec![],unknown_count:0,_lease:None,_pool:None,_keep_file:true};
 assert!(c.apply_scan(root,stage,&Cancel::default()).is_err());drain(&c);fk(&c);
}
#[test]fn fg_retire_failed_batch_keeps_marker_and_stops_retry(){
 let(c,root,_)=setup(300);c.close_panel(1).unwrap();c.db.execute_batch("CREATE TRIGGER fg_fail BEFORE DELETE ON node WHEN OLD.parent IS NOT NULL BEGIN SELECT RAISE(ABORT,'test retirement error'); END;").unwrap();let before=c.db.query_row("SELECT count(*) FROM node",[],|r|r.get::<_,i64>(0)).unwrap();
 assert!(c.pump_foreground_retirement().is_err());assert!(!c.foreground_retirement_pending());assert!(c.entry(root).is_ok());assert_eq!(c.db.query_row("SELECT count(*) FROM node",[],|r|r.get::<_,i64>(0)).unwrap(),before);
 assert!(c.pump_foreground_retirement().is_ok());let new=c.open_panel_entry(3,&sort_metadata_tests::entry(1,"E:/fg-retire-owned".into(),true)).unwrap();assert_ne!(new,root);fk(&c);
}

// Realistic-shape fixture, not a claim of real filesystem equivalence or GUI timing.
#[test]fn fg_retire_prepared_long_paths_metadata_and_live_visible_survive(){
 let(c,root,other)=setup(300);
 let payload=serde_json::json!({"verification":"HandleVerified","attributes":0,"fixture_padding":"x".repeat(800)}).to_string();
 let tx=c.db.unchecked_transaction().unwrap();
 tx.execute("UPDATE node SET path=CAST(? AS BLOB),details=? WHERE parent=?",params![format!("E:/owned/{}/file","nested/".repeat(24)),payload,root.0]).unwrap();
 for i in 0..120 {let name=format!("live-{i}");tx.execute("INSERT INTO node(parent,path,base,name,key,kind,volume,object,dir,link,size,modified,state) VALUES(?,?,?,?,'','',1,?,0,0,1,0,?)",params![other.0,name.as_bytes(),name.as_bytes(),name,900000+i,state_text(&LoadState::Complete)]).unwrap();let id=tx.last_insert_rowid();tx.execute("INSERT INTO visible(panel,seq,node,depth) VALUES(2,?,?,0)",params![i,id]).unwrap();}
 tx.commit().unwrap();
 let snapshot=||c.db.prepare("SELECT v.seq,n.id,n.path,n.details FROM visible v JOIN node n ON n.id=v.node WHERE v.panel=2 ORDER BY v.seq").unwrap().query_map([],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,Vec<u8>>(2)?,r.get::<_,String>(3)?))).unwrap().collect::<std::result::Result<Vec<_>,_>>().unwrap();
 let before=snapshot();assert_eq!(before.len(),120);c.close_panel(1).unwrap();assert!(c.foreground_retirement_pending());
 for _ in 0..100 {if !c.foreground_retirement_pending(){break;}c.pump_foreground_retirement().unwrap();assert_eq!(snapshot(),before);assert_eq!(c.root(2).unwrap(),other);}
 assert!(!c.foreground_retirement_pending());assert!(c.entry(root).is_err());fk(&c);
}


#[test]
fn replacement_reuses_only_intact_membership_and_forces_revalidation() {
    let (c, root, other) = setup(300);
    let entry = c.entry(root).unwrap();
    c.db.execute("INSERT INTO selection SELECT 1, id FROM node WHERE parent=?", [root.0]).unwrap();
    c.close_panel(1).unwrap();
    assert!(c.foreground_retirement_pending());
    assert!(c.ensure_not_retiring(root).is_err());
    let next = c.install_panel_entry(1, &entry, Some(root)).unwrap();
    assert_eq!(next, root);
    assert_eq!(c.root(2).unwrap(), other);
    assert!(!c.foreground_retirement_pending());
    assert!(c.navigation_refresh_pending(root).unwrap());
    assert_eq!(c.state(root).unwrap(), LoadState::Unknown);
    assert_eq!(c.db.query_row("SELECT count(*) FROM selection", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    assert_eq!(c.db.query_row("SELECT count(*) FROM node WHERE parent=? AND json_extract(details,'$.verification')='DirectorySnapshot'", [root.0], |r|r.get::<_, i64>(0)).unwrap(), 300);
    c.discard_failed_navigation_refresh(root).unwrap();
    assert_eq!(c.db.query_row("SELECT count(*) FROM node WHERE parent=?", [root.0], |r| r.get::<_, i64>(0)).unwrap(), 0);
    fk(&c);
}

#[test]
fn replacement_rejects_started_batches_identity_changes_and_incomplete_roots() {
    for case in 0..5 {
        let (c, root, other) = setup(300);
        let mut entry = c.entry(root).unwrap();
        if case == 3 { c.set_state(root, LoadState::Partial("incomplete".into())).unwrap(); }
        c.close_panel(1).unwrap();
        match case {
            0 => c.pump_foreground_retirement().unwrap(),
            1 => entry.file.id.object += 1,
            2 => entry.file.path.push("elsewhere"),
            4 => entry.is_link = true,
            _ => (),
        }
        let next = c.install_panel_entry(1, &entry, Some(root)).unwrap();
        assert_ne!(root, next);
        drain(&c);
        assert_eq!(c.root(1).unwrap(), next);
        assert_eq!(c.root(2).unwrap(), other);
        assert!(c.entry(root).is_err());
        fk(&c);
    }
}

#[test]
fn replacement_failure_keeps_quarantine_and_drainable_job() {
    let (c, root, _) = setup(30);
    let entry = c.entry(root).unwrap();
    c.close_panel(1).unwrap();
    c.db.execute_batch("CREATE TEMP TRIGGER reject_panel BEFORE INSERT ON panel
                       BEGIN SELECT raise(ABORT, 'test'); END;").unwrap();
    assert!(c.install_panel_entry(1, &entry, Some(root)).is_err());
    assert!(c.ensure_not_retiring(root).is_err());
    assert!(c.foreground_retirement_pending());
    assert_eq!(c.state(root).unwrap(), LoadState::Complete);
    drain(&c);
    assert!(c.entry(root).is_err());
    fk(&c);
}

#[test]
fn oversized_retirement_does_not_block_a_bounded_cache_eviction() {
    let (c, large, ordinary) = setup(300);
    c.db.execute("DELETE FROM panel WHERE id=1", []).unwrap();
    assert!(c.try_defer_oversized_retirement(large).unwrap());
    c.set_state(ordinary, LoadState::Complete).unwrap();
    c.close_panel(2).unwrap();
    assert!(c.entry(ordinary).is_ok());
    let other = c.open_panel_entry(3,
        &sort_metadata_tests::entry(3, "E:/another".into(), true)).unwrap();
    c.set_state(other, LoadState::Complete).unwrap();
    c.close_panel(3).unwrap();
    assert!(c.entry(other).is_err(), "a single-slice eviction should not occupy another slot");
    assert_eq!(c.db.query_row("SELECT count(*) FROM navigation_retiring", [],
        |r| r.get::<_, usize>(0)).unwrap(), 2);
    drain(&c);
    assert!(c.entry(large).is_err());
    assert!(c.entry(ordinary).is_err());
    fk(&c);
}

#[test]
fn retirement_charges_cover_all_pending_jobs_until_their_final_commit() {
    use foreground_retirement::{DEBT_BYTES, DEBT_NODES};
    for upper in [(DEBT_NODES - 299, 64 * 1024), (400, DEBT_BYTES - 9)] {
        let (c, first, second) = setup(300);
        c.db.execute("DELETE FROM panel", []).unwrap();
        assert!(c.try_defer_retirement(first, 301, 4096, &[]).unwrap());
        c.pump_foreground_retirement().unwrap();
        assert!(!c.try_defer_retirement(second, upper.0, upper.1, &[]).unwrap());
        assert!(c.try_defer_retirement(second, DEBT_NODES - 301, DEBT_BYTES - 4096, &[]).unwrap());
        assert_eq!(c.db.query_row("SELECT count(*) FROM navigation_retiring", [],
            |r| r.get::<_, usize>(0)).unwrap(), 2);
        drain(&c);
        fk(&c);
    }
}
