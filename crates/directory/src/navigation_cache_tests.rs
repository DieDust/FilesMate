//! Actual catalog cache lifecycle tests. No ACL changes or desktop input.
use super::*;
fn setup()->(Catalog,RowId,RowId){
    let c=Catalog::open(Path::new(":memory:")).unwrap();
    let mut file=sort_metadata_tests::entry(2,"E:/owned-cache/file.txt".into(),false);file.details.attributes=Some(32);
    let root=sort_metadata_tests::seed(&c,Path::new("E:/owned-cache"),&[file]);
    c.set_state(root,LoadState::Complete).unwrap();let row=RowId(c.db.query_row("SELECT id FROM node WHERE parent=?",[root.0],|r|r.get(0)).unwrap());(c,root,row)
}
#[test]fn nav176_last_close_retains_membership_and_reopen_demotes_proof(){
    let(mut c,root,row)=setup();c.project(1,&ViewOptions::default(),None,0).unwrap();assert!(c.entry(row).unwrap().details.verification.verified());
    c.close_panel(1).unwrap();assert!(c.entry(row).is_ok());assert_eq!(c.navigation_roots.borrow().usage().0,1);
    let reopened=c.open_panel_entry(2,&sort_metadata_tests::entry(1,PathBuf::from("E:/owned-cache"),true)).unwrap();assert_eq!(reopened,root);
    assert!(c.navigation_refresh_pending(root).unwrap());assert!(!c.entry(row).unwrap().details.verification.verified());assert_eq!(c.state(root).unwrap(),LoadState::Unknown);assert_eq!(c.navigation_roots.borrow().usage(),(0,0));
    c.project(2,&ViewOptions::default(),None,0).unwrap();assert_eq!(c.page(2,0).unwrap()[0].id,row);
}
#[test]fn nav176_same_root_multi_panel_does_not_retire_live_owner(){
    let(mut c,root,row)=setup();let entry=sort_metadata_tests::entry(1,PathBuf::from("E:/owned-cache"),true);c.open_panel_entry(2,&entry).unwrap();c.close_panel(1).unwrap();
    assert_eq!(c.navigation_roots.borrow().usage(),(0,0));assert!(c.entry(row).unwrap().details.verification.verified());assert!(!c.navigation_refresh_pending(root).unwrap());
    c.project(2,&ViewOptions{descending:true,..Default::default()},None,0).unwrap();assert_eq!(c.page(2,0).unwrap().len(),1);c.close_panel(2).unwrap();assert_eq!(c.navigation_roots.borrow().usage().0,1);
}
#[test]fn nav176_changed_root_identity_cannot_reuse_prior_membership(){
    let(c,root,row)=setup();c.close_panel(1).unwrap();let changed=sort_metadata_tests::entry(700,PathBuf::from("E:/owned-cache"),true);let new=c.open_panel_entry(2,&changed).unwrap();assert_ne!(new,root);assert!(c.entry(row).is_err());assert!(!c.navigation_refresh_pending(new).unwrap());assert_eq!(c.navigation_roots.borrow().usage(),(0,0));
}
#[test]fn nav176_cancelled_or_failed_partial_work_is_not_retained(){
    for state in [LoadState::Unknown,LoadState::Loading,LoadState::Cancelled,LoadState::Failed("native denied".into())] {let(c,root,row)=setup();c.set_state(root,state).unwrap();c.close_panel(1).unwrap();assert!(c.entry(root).is_err()&&c.entry(row).is_err());assert_eq!(c.navigation_roots.borrow().usage(),(0,0));}
}
#[test]fn nav176_row_and_byte_budgets_delete_only_inactive_roots(){
    let(c,root,row)=setup();*c.navigation_roots.borrow_mut()=navigation_cache_policy::Roots::with_limits(2,1);c.close_panel(1).unwrap();assert!(c.entry(root).is_err()&&c.entry(row).is_err());assert_eq!(c.navigation_roots.borrow().usage(),(0,0));
}
#[test]fn nav176_failed_refresh_discards_stale_content_but_keeps_error_owner(){
    let(c,root,row)=setup();c.close_panel(1).unwrap();c.open_panel_entry(2,&sort_metadata_tests::entry(1,PathBuf::from("E:/owned-cache"),true)).unwrap();
    c.discard_failed_navigation_refresh(root).unwrap();c.set_state(root,LoadState::Failed("native error5".into())).unwrap();assert!(c.entry(row).is_err());assert!(c.entry(root).is_ok());assert!(!c.navigation_refresh_pending(root).unwrap());assert!(matches!(c.state(root).unwrap(),LoadState::Failed(_)));
}
#[test]fn nav176_closed_cache_never_carries_selection_or_projected_sort(){
    let(mut c,root,row)=setup();let options=ViewOptions{sort:SortKey::Size,descending:true,..Default::default()};c.project(1,&options,None,0).unwrap();c.db.execute("INSERT INTO selection VALUES(1,?)",[row.0]).unwrap();c.close_panel(1).unwrap();
    let e=sort_metadata_tests::entry(1,PathBuf::from("E:/owned-cache"),true);assert_eq!(c.open_panel_entry(2,&e).unwrap(),root);let result=c.project(2,&ViewOptions{show_hidden:false,..Default::default()},None,0).unwrap();assert_eq!(result.2,0);assert_eq!(result.0,1);assert_eq!(c.db.query_row("SELECT count(*) FROM visible WHERE panel=1",[],|r|r.get::<_,usize>(0)).unwrap(),0);
}
#[test]fn nav176_cached_sort_basis_is_display_only_native_failure_removes_it(){
    let(c,root,row)=setup();c.close_panel(1).unwrap();c.open_panel_entry(2,&sort_metadata_tests::entry(1,PathBuf::from("E:/owned-cache"),true)).unwrap();let expected=c.entry(row).unwrap();
    assert!(c.db.query_row("SELECT EXISTS(SELECT 1 FROM navigation_cached_fields WHERE node=?)",[row.0],|r|r.get::<_,bool>(0)).unwrap());
    c.apply_metadata(row,&expected,Err("metadata.resolve os5".into())).unwrap().unwrap();assert!(!c.entry(row).unwrap().details.verification.verified());assert!(!c.db.query_row("SELECT EXISTS(SELECT 1 FROM navigation_cached_fields WHERE node=?)",[row.0],|r|r.get::<_,bool>(0)).unwrap());
}
#[test]fn nav176_cancelled_refresh_keeps_only_existing_unverified_baseline(){
    let(c,root,row)=setup();let e=sort_metadata_tests::entry(1,PathBuf::from("E:/owned-cache"),true);c.close_panel(1).unwrap();c.open_panel_entry(2,&e).unwrap();c.set_state(root,LoadState::Cancelled).unwrap();c.close_panel(2).unwrap();assert!(c.entry(row).is_ok());assert!(!c.entry(row).unwrap().details.verification.verified());assert_eq!(c.navigation_roots.borrow().usage().0,1);assert_eq!(c.open_panel_entry(3,&e).unwrap(),root);assert!(c.navigation_refresh_pending(root).unwrap());assert_eq!(c.state(root).unwrap(),LoadState::Unknown);
}
#[test]fn nav176_cached_sort_and_hidden_projection_match_preclose_observation(){
    for sort in [SortKey::Name,SortKey::Size,SortKey::Modified,SortKey::Created,SortKey::Accessed,SortKey::Attributes] {for descending in [false,true] {for show_hidden in [false,true] {
        let(mut c,root,_)=setup();let mut e=sort_metadata_tests::entry(3,"E:/owned-cache/hidden.txt".into(),false);e.details.attributes=Some(2);e.name="hidden.txt".into();
        c.db.execute("INSERT INTO node(parent,path,base,name,key,kind,volume,object,dir,link,size,modified,details,state) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?)",params![root.0,raw(&e.file.path),raw(Path::new(&e.name)),e.name,e.name.to_lowercase(),"txt",1,3,false,false,99,11,serde_json::to_string(&e.details).unwrap(),state_text(&LoadState::Complete)]).unwrap();
        let options=ViewOptions{sort,descending,show_hidden,..Default::default()};c.project(1,&options,None,0).unwrap();let old=c.page(1,0).unwrap().iter().map(|r|r.id).collect::<Vec<_>>();c.close_panel(1).unwrap();c.open_panel_entry(2,&sort_metadata_tests::entry(1,PathBuf::from("E:/owned-cache"),true)).unwrap();c.project(2,&options,None,0).unwrap();assert_eq!(c.page(2,0).unwrap().iter().map(|r|r.id).collect::<Vec<_>>(),old);assert!(c.page(2,0).unwrap().iter().all(|r|!r.entry.details.verification.verified()));
    }}}
}

// Pure Catalog identity transitions; these paths are synthetic, not read from disk.
fn guard_live_snapshot(c:&Catalog)->String {
 let mut result=Vec::new();
 for sql in ["SELECT quote(id)||':'||quote(root) FROM panel WHERE id IN(1,2) ORDER BY id", "SELECT quote(panel)||':'||quote(node) FROM expanded WHERE panel IN(1,2) ORDER BY panel,node", "SELECT quote(panel)||':'||quote(node) FROM selection WHERE panel IN(1,2) ORDER BY panel,node", "SELECT quote(panel)||':'||quote(seq)||':'||quote(node)||':'||quote(depth) FROM visible WHERE panel IN(1,2) ORDER BY panel,seq"] {
  let mut s=c.db.prepare(sql).unwrap();result.push(s.query_map([],|r|r.get::<_,String>(0)).unwrap().collect::<std::result::Result<Vec<_>,_>>().unwrap());
 }
 format!("{:?}",result)
}
#[test]fn active_root_guard_changed_identity_preserves_two_live_panels(){
 let(mut c,root,row)=setup();let old=sort_metadata_tests::entry(1,"E:/owned-cache".into(),true);c.open_panel_entry(2,&old).unwrap();
 for panel in [1u64,2] {c.project(panel,&ViewOptions::default(),None,0).unwrap();c.db.execute("INSERT INTO selection VALUES(?,?)",params![panel as i64,row.0]).unwrap();}
 let before=guard_live_snapshot(&c);let changed=sort_metadata_tests::entry(700,"E:/owned-cache".into(),true);let fresh=c.open_panel_entry(3,&changed).unwrap();
 assert_ne!(fresh,root);assert_eq!(c.root(1).unwrap(),root);assert_eq!(c.root(2).unwrap(),root);assert_eq!(guard_live_snapshot(&c),before);assert!(c.entry(row).is_ok());
 assert_eq!(c.entry(root).unwrap().file.id,old.file.id);assert_eq!(c.entry(fresh).unwrap().file.id,changed.file.id);assert_eq!(c.open_panel_entry(4,&changed).unwrap(),fresh);
 assert_eq!(c.db.query_row("SELECT count(*) FROM pragma_foreign_key_check",[],|r|r.get::<_,i64>(0)).unwrap(),0);
}
#[test]fn active_root_guard_inactive_old_identity_is_still_reclaimed(){
 let(c,root,row)=setup();c.close_panel(1).unwrap();assert_eq!(c.navigation_roots.borrow().usage().0,1);
 let fresh=c.open_panel_entry(3,&sort_metadata_tests::entry(700,"E:/owned-cache".into(),true)).unwrap();assert_ne!(fresh,root);assert!(c.entry(root).is_err());assert!(c.entry(row).is_err());assert_eq!(c.navigation_roots.borrow().usage(),(0,0));
}
#[test]fn active_root_guard_repeated_identity_changes_keep_live_owner(){
 let(c,root,row)=setup();for object in 700..704 {let e=sort_metadata_tests::entry(object,"E:/owned-cache".into(),true);let fresh=c.open_panel_entry(object,&e).unwrap();assert_ne!(fresh,root);c.close_panel(object).unwrap();assert_eq!(c.root(1).unwrap(),root);assert!(c.entry(row).is_ok());}
 assert_eq!(c.db.query_row("SELECT count(*) FROM pragma_foreign_key_check",[],|r|r.get::<_,i64>(0)).unwrap(),0);
}
#[test]fn active_root_guard_failed_new_root_insert_does_not_delete_live_owner(){
 let(mut c,root,row)=setup();c.project(1,&ViewOptions::default(),None,0).unwrap();let before=guard_live_snapshot(&c);
 c.db.execute_batch("CREATE TRIGGER guard_injected_insert_failure BEFORE INSERT ON node WHEN NEW.object=700 BEGIN SELECT RAISE(ABORT,'injected new root failure'); END;").unwrap();
 assert!(c.open_panel_entry(3,&sort_metadata_tests::entry(700,"E:/owned-cache".into(),true)).is_err());assert_eq!(c.root(1).unwrap(),root);assert!(c.entry(row).is_ok());assert_eq!(guard_live_snapshot(&c),before);assert!(c.root(3).is_err());
 assert_eq!(c.db.query_row("SELECT count(*) FROM pragma_foreign_key_check",[],|r|r.get::<_,i64>(0)).unwrap(),0);
}
#[test]
fn failed_panel_install_preserves_previous_root_and_expansion() {
    let catalog = Catalog::open(Path::new(":memory:")).unwrap();
    let previous = sort_metadata_tests::entry(1, PathBuf::from("E:/owned-open-prior"), true);
    let next = sort_metadata_tests::entry(2, PathBuf::from("E:/owned-open-next"), true);
    let previous_id = catalog.open_panel_entry(12, &previous).unwrap();
    catalog.db.execute_batch(
        "CREATE TRIGGER reject_expanded BEFORE INSERT ON expanded
         BEGIN SELECT RAISE(ABORT, 'test expansion failure'); END;",
    ).unwrap();

    let error = catalog.open_panel_entry(12, &next).unwrap_err();
    assert!(error.contains("test expansion failure"));
    assert_eq!(catalog.root(12).unwrap(), previous_id);
    assert!(catalog.expanded(12, previous_id).unwrap());
    assert_eq!(catalog.db.query_row("SELECT count(*) FROM node", [], |row|
        row.get::<_, usize>(0)).unwrap(), 1);

    catalog.db.execute_batch("DROP TRIGGER reject_expanded;").unwrap();
    let next_id = catalog.open_panel_entry(12, &next).unwrap();
    assert_eq!(catalog.root(12).unwrap(), next_id);
    assert!(catalog.expanded(12, next_id).unwrap());
}

#[test]
fn flat_listing_and_recursive_cache_charges_match_with_multibyte_fields() {
    for (directory, issue) in [(false, false), (true, false), (false, true)] {
        let (mut c, root, row) = setup();
        c.enable_browse_retirement();
        c.db.execute(
            "UPDATE node SET dir=?1, name='海辺🪸.dat', key='測試', kind='データ' WHERE id=?2",
            params![directory, row.0],
        ).unwrap();
        if directory {
            c.db.execute(
                "INSERT INTO node(parent,path,base,name,key,kind,volume,object,dir,link,size,modified,state)
                 VALUES(?1,x'0001',x'01','子項目','','',1,9,0,0,47,0,'{}')",
                [row.0],
            ).unwrap();
        }
        if issue {
            c.db.execute("INSERT INTO issue VALUES(?1, NULL, '无法读取')", [root.0]).unwrap();
        }
        let charge = navigation_cache_policy::NODE_CHARGE as i64;
        let expected = c.db.query_row(navigation_cache::MEASURE,
            params![root.0, 100, charge],
            |r| Ok((r.get::<_, usize>(0)?, r.get::<_, usize>(1)?))).unwrap();
        let direct = c.db.query_row(navigation_cache::MEASURE_FLAT, params![root.0, charge],
            |r| Ok((r.get::<_, usize>(0)?, r.get::<_, usize>(1)?))).unwrap();
        assert_eq!(expected == direct, !directory && !issue);
        c.close_panel(1).unwrap();
        assert_eq!(c.navigation_roots.borrow().usage(), (1, expected.1));
    }
}

#[test]
fn rejected_panel_close_preserves_visible_rows_and_other_owners() {
    let (mut c, root, _) = setup();
    c.open_panel_entry(2, &c.entry(root).unwrap()).unwrap();
    for panel in [1, 2] {
        c.project(panel, &ViewOptions::default(), None, 0).unwrap();
        assert_eq!(c.page(panel, 0).unwrap().len(), 1);
    }
    c.db.execute_batch(
        "CREATE TRIGGER block_close BEFORE DELETE ON panel
         WHEN OLD.id=1 BEGIN SELECT RAISE(ABORT, 'panel busy'); END;"
    ).unwrap();
    assert!(c.close_panel(1).unwrap_err().contains("panel busy"));
    assert!(c.db.is_autocommit());
    for panel in [1, 2] {
        assert_eq!(c.root(panel).unwrap(), root);
        assert_eq!(c.page(panel, 0).unwrap().len(), 1);
    }
    c.db.execute_batch("DROP TRIGGER block_close;").unwrap();
    c.close_panel(1).unwrap();
    assert_eq!(c.page(2, 0).unwrap().len(), 1);
    assert_eq!(c.navigation_roots.borrow().usage(), (0, 0));
}
