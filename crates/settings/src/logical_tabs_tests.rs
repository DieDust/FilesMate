use super::*;
use std::collections::BTreeMap;
fn point(n: usize) -> NavigationPoint {
    NavigationPoint { directory: fm_contracts::SavedRoot {
        id: Some(fm_contracts::FileId {volume:1,object:n as u64+1}),
        path: std::env::temp_dir().join(format!("logical-tab-{n}")) },
        options: Default::default(), scope: SearchScope::Directory, depth:1,
        recursive:Some(false), sleeping:true, view:None, unavailable:None }
}
fn snapshot(n: usize) -> Snapshot {
    let mut s = Snapshot { schema:SCHEMA,revision:42,preferences:Preferences::default() };
    s.preferences.navigation.initialized = true;
    s.preferences.navigation.tabs = (0..n).map(|n|SavedTab::from_point(point(n))).collect();
    if n>0 {s.preferences.navigation.active=n-1;}
    s
}
fn fixture(name:&str)->PathBuf {
    let p=std::env::temp_dir().join(format!("fm-schema17-{name}-{}-{}",std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    fs::create_dir_all(&p).unwrap(); p
}
#[test]
fn many_logical_tabs_roundtrip_and_exact_pretty_budget() {
    let mut s=snapshot(32);
    s.preferences.navigation.tabs[31].back=vec![point(201)];
    s.preferences.navigation.tabs[31].forward=vec![point(202)];
    s.preferences.navigation.tabs[31].panes=Some(SavedPanes {layout:SavedPaneLayout::LeftRight,
        ratios:[0.4,0.6],active:1,peers:vec![point(203)],order:DEFAULT_PANE_ORDER,peer_kinds:vec![],peer_tags:Default::default(),peer_titles:Default::default(),folder_tabs:None});
    let bytes=serde_json::to_vec_pretty(&s).unwrap();
    assert_eq!(validate_snapshot_bytes(&s).unwrap(),bytes.len());
    let copy:Snapshot=serde_json::from_slice(&bytes).unwrap();
    assert_eq!(copy.preferences.navigation,s.preferences.navigation);
    s.preferences.extensions.insert("large".into(),serde_json::Value::String("x".repeat(LIMIT as usize)));
    assert!(validate_snapshot_bytes(&s).is_err());
}
#[test]
fn pane_order_keeps_three_pane_settings_and_accepts_reordered_four_panes() {
    let mut settings = snapshot(1);
    let mut panes = SavedPanes {
        layout: SavedPaneLayout::LeftOneRightTwo,
        ratios: [0.4, 0.6],
        active: 1,
        peers: vec![point(1), point(2)],
        order: [2, 0, 1, 3],
        peer_kinds: vec![],
        peer_tags: Default::default(),
        peer_titles: Default::default(),
        folder_tabs: None,
    };
    let legacy = serde_json::to_value(&panes).unwrap();
    assert_eq!(legacy["order"], serde_json::json!([2, 0, 1]));
    assert_eq!(serde_json::from_value::<SavedPanes>(legacy).unwrap(), panes);

    panes.layout = SavedPaneLayout::FourGrid;
    panes.peers.push(point(3));
    panes.order = [2, 3, 1, 0];
    panes.active = 3;
    settings.preferences.navigation.tabs[0].panes = Some(panes.clone());
    let bytes = serde_json::to_vec_pretty(&settings).unwrap();
    assert_eq!(validate_snapshot_bytes(&settings).unwrap(), bytes.len());
    let restored: Snapshot = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(restored.preferences.navigation.tabs[0].panes, Some(panes));
}

#[test]
fn closed_tab_time_roundtrips_without_reclassifying_legacy_reopen_entries() {
    let tab = SavedTab::from_point(point(2));
    let legacy = serde_json::to_value(&tab).unwrap();
    let reopened: SavedClosedTab = serde_json::from_value(legacy.clone()).unwrap();
    assert_eq!(reopened.tab, tab);
    assert_eq!(reopened.closed_at_ms, None);
    assert_eq!(serde_json::to_value(&reopened).unwrap(), legacy);

    let closed = SavedClosedTab { tab: tab.clone(), closed_at_ms: Some(1_798_000_000_000) };
    let saved = serde_json::to_value(&closed).unwrap();
    assert_eq!(serde_json::from_value::<SavedClosedTab>(saved.clone()).unwrap(), closed);
    assert_eq!(serde_json::from_value::<SavedTab>(saved).unwrap(), tab);
}

#[test]
fn a_full_workspace_roundtrips_without_losing_history_to_indentation() {
    let mut s = snapshot(3);
    s.preferences.navigation.closed = (10..26).map(|n| SavedClosedTab { tab: SavedTab::from_point(point(n)), closed_at_ms: Some(n as u64) }).collect();
    s.preferences.extensions.insert("retained".into(), serde_json::json!(""));
    let remaining = LIMIT as usize - serde_json::to_vec(&s).unwrap().len();
    s.preferences.extensions.insert("retained".into(), serde_json::json!("x".repeat(remaining)));
    assert!(serde_json::to_vec_pretty(&s).unwrap().len() > LIMIT as usize);
    let before = s.preferences.navigation.clone();
    fit_navigation_history(&mut s, true).unwrap();
    let bytes = encode_snapshot(&s).unwrap();
    assert_eq!(bytes.len(), LIMIT as usize);
    let recovered: Snapshot = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(recovered.preferences.navigation, before);
    assert_eq!(recovered.preferences.extensions, s.preferences.extensions);
}

#[test]
fn new_directory_makes_room_only_in_its_oldest_reopen_history() {
    for primary in [true, false] {
        let mut s = snapshot(2);
        s.preferences.search_navigation = s.preferences.navigation.clone();
        let closed: Vec<_> = (10..14).map(|n| SavedClosedTab { tab: SavedTab::from_point(point(n)), closed_at_ms: None }).collect();
        s.preferences.navigation.closed = closed.clone();
        s.preferences.search_navigation.closed = closed.clone();
        s.preferences.extensions.insert("retained".into(), serde_json::json!(""));
        let remaining = LIMIT as usize - serde_json::to_vec(&s).unwrap().len();
        s.preferences.extensions.insert("retained".into(), serde_json::json!("x".repeat(remaining + 1)));
        fit_navigation_history(&mut s, primary).unwrap();
        let (current, other) = if primary { (&s.preferences.navigation, &s.preferences.search_navigation) }
                               else { (&s.preferences.search_navigation, &s.preferences.navigation) };
        assert_eq!(current.closed, closed[1..]);
        assert_eq!(other.closed, closed);
        assert_eq!(current.tabs, other.tabs);
        assert!(validate_snapshot_bytes(&s).is_ok());
        s.preferences.extensions.insert("retained".into(), serde_json::json!("x".repeat(LIMIT as usize)));
        let before = s.preferences.clone();
        assert!(fit_navigation_history(&mut s, primary).is_err());
        assert_eq!(s.preferences.navigation, before.navigation);
        assert_eq!(s.preferences.search_navigation, before.search_navigation);
    }
}
#[test]
fn each_legacy_schema_keeps_eight_tab_rule() {
    for schema in 1..=16 {
        let mut s=snapshot(8);s.schema=schema;assert!(validate_snapshot_bytes(&s).is_ok());
        s.preferences.navigation.tabs.push(SavedTab::from_point(point(8)));
        assert!(validate_snapshot_bytes(&s).is_err());
    }
    let mut s=snapshot(0);s.schema=0;assert!(validate_snapshot_bytes(&s).is_err());
    s.schema=SCHEMA+1;assert!(validate_snapshot_bytes(&s).is_err());
}
#[test]
fn schema16_migration_exact_original_and_restart_32_tabs() {
    let p=fixture("migration");let mut old=snapshot(8);old.schema=16;
    let mut value=serde_json::to_value(&old).unwrap();value["preferences"]["future_fixture"]=serde_json::json!({"keep":true});
    let bytes=serde_json::to_vec(&value).unwrap();fs::write(p.join("settings.json"),&bytes).unwrap();
    let (mut store,loaded)=Store::open(p.clone(),None).unwrap();assert!(loaded.writable);
    assert_eq!(loaded.snapshot.schema,SCHEMA);assert_eq!(fs::read(p.join("schema16-original.json")).unwrap(),bytes);
    store.save(&snapshot(32)).unwrap();drop(store);
    let (_,loaded)=Store::open(p.clone(),None).unwrap();assert!(loaded.writable);
    assert_eq!(loaded.snapshot.preferences.navigation.tabs.len(),32);
    assert_eq!(loaded.snapshot.preferences.navigation.active,31);
    assert_eq!(fs::read(p.join("schema16-original.json")).unwrap(),bytes);
}
#[test]
fn invalid_legacy_unknown_and_failed_save_leave_original_intact() {
    for schema in [16, SCHEMA + 1] {
        let p=fixture("blocked");let mut s=snapshot(9);s.schema=schema;
        let bytes=serde_json::to_vec(&s).unwrap();fs::write(p.join("settings.json"),&bytes).unwrap();
        let (mut store,loaded)=Store::open(p.clone(),None).unwrap();assert!(!loaded.writable);
        assert!(store.save(&snapshot(1)).is_err());assert_eq!(fs::read(p.join("settings.json")).unwrap(),bytes);
    }
    let p=fixture("rollback");let (mut store,_)=Store::open(p.clone(),None).unwrap();store.save(&snapshot(32)).unwrap();
    let before=fs::read(p.join("settings.json")).unwrap();let mut invalid=snapshot(33);
    invalid.preferences.extensions.insert("large".into(),serde_json::json!("x".repeat(LIMIT as usize)));
    assert!(store.save(&invalid).is_err());assert_eq!(fs::read(p.join("settings.json")).unwrap(),before);
}
#[test]
fn explicit_downgrade_reverse_restores_all_bytes_no_truncation() {
    let mut source=snapshot(32);source.schema=17;let mut value=serde_json::to_value(&source).unwrap();value["unknown_top_level"]=serde_json::json!("retain");
    let bytes=serde_json::to_vec_pretty(&value).unwrap();let mut chosen=snapshot(3);chosen.schema=16;
    let archive=schema17_transfer::Archive::prepare(&bytes,&chosen,BTreeMap::new()).unwrap();
    assert_eq!(archive.restore_original().unwrap(),bytes);
    let legacy:Snapshot=serde_json::from_slice(archive.downgrade_bytes().unwrap()).unwrap();assert_eq!(legacy.preferences.navigation.tabs.len(),3);
    let wire=serde_json::to_vec(&archive).unwrap();let copy:schema17_transfer::Archive=serde_json::from_slice(&wire).unwrap();
    assert_eq!(copy.restore_original().unwrap(),bytes);
    let mut tampered=serde_json::to_value(&copy).unwrap();tampered["original17"]=serde_json::json!("{}");
    let tampered:schema17_transfer::Archive=serde_json::from_value(tampered).unwrap();assert!(tampered.restore_original().is_err());
    let mut too_many=snapshot(9);too_many.schema=16;
    assert!(schema17_transfer::Archive::prepare(&bytes,&too_many,BTreeMap::new()).is_err());
}
#[test]
fn missing_referenced_views_reject_complete_archive() {
    let mut source=snapshot(32);source.schema=17;source.preferences.navigation.tabs[31].back=vec![point(200)];
    source.preferences.navigation.tabs[31].back[0].view=Some(ViewReference {key:Some("a".repeat(64)),notice:None});
    let mut legacy=snapshot(1);legacy.schema=16;
    assert!(schema17_transfer::Archive::prepare(&serde_json::to_vec(&source).unwrap(),&legacy,BTreeMap::new()).is_err());
}

#[test]
fn retained_original_protects_late_tab_history_blob_from_gc_and_archive_roundtrips() {
    let p=fixture("gc");let (mut store,_)=Store::open(p.clone(),None).unwrap();
    let root=fm_platform_windows::locate(&p).unwrap();
    let memory=fm_contracts::ViewMemory {schema:fm_contracts::VIEW_MEMORY_SCHEMA,root,
        options:Default::default(),query_scope:None,selected:vec![],expanded:vec![],parents:vec![],
        primary:None,anchor:None,anchor_index:0,fractional_ratio:0.,state:fm_contracts::LoadState::Complete};
    let repo=store.sessions();let reference=repo.save(&memory,77).unwrap();
    let mut source=snapshot(32);source.schema=17;source.preferences.navigation.tabs[31].back=vec![point(200)];
    source.preferences.navigation.tabs[31].back[0].view=Some(reference.clone());
    let original=serde_json::to_vec_pretty(&source).unwrap();let mut legacy=snapshot(1);legacy.schema=16;
    let blob=serde_json::to_string(&memory).unwrap();
    let blobs=BTreeMap::from([(reference.key.clone().unwrap(),blob)]);
    let archive=schema17_transfer::Archive::prepare(&original,&legacy,blobs).unwrap();
    assert_eq!(archive.restore_original().unwrap(),original);
    fs::write(p.join(archive.retained_original_name().unwrap()),&original).unwrap();
    repo.release(77);store.save(&snapshot(1)).unwrap();
    assert!(store.gc_notice.is_none());assert_eq!(repo.load(&reference).unwrap(),memory);
    let mut corrupt=archive.view_blobs().clone();corrupt.values_mut().next().unwrap().push(' ');
    assert!(schema17_transfer::Archive::prepare(&original,&legacy,corrupt).is_err());
}

#[test]
fn conflicting_digest_original_is_never_silently_accepted_or_modified() {
    for directory_conflict in [false,true] {
        let p=fixture("original-conflict");let mut old=snapshot(8);old.schema=16;
        let bytes=serde_json::to_vec(&old).unwrap();fs::write(p.join("settings.json"),&bytes).unwrap();
        let base=p.join("schema16-original.json");fs::write(&base,b"different retained original").unwrap();
        let digest=p.join(format!("schema16-original-{}.json",sessions::digest(&bytes)));
        if directory_conflict {fs::create_dir(&digest).unwrap();} else {fs::write(&digest,b"truncated").unwrap();}
        assert!(Store::open(p.clone(),None).is_err());
        assert_eq!(fs::read(p.join("settings.json")).unwrap(),bytes);
        assert_eq!(fs::read(&base).unwrap(),b"different retained original");
        if directory_conflict {assert!(digest.is_dir());} else {assert_eq!(fs::read(&digest).unwrap(),b"truncated");}
    }
}
#[test]
fn compact_legacy_over_pretty_budget_is_viewable_but_not_writable() {
    let p=fixture("compact");let mut old=snapshot(8);old.schema=16;
    old.preferences.extensions.insert("compact_array".into(),serde_json::json!(vec![0u8;150_000]));
    let bytes=serde_json::to_vec(&old).unwrap();assert!(bytes.len() as u64<=LIMIT);
    assert!(serde_json::to_vec_pretty(&old).unwrap().len() as u64>LIMIT);
    fs::write(p.join("settings.json"),&bytes).unwrap();let (mut store,loaded)=Store::open(p.clone(),None).unwrap();
    assert!(!loaded.writable);assert_eq!(loaded.snapshot.preferences.navigation.tabs.len(),8);
    assert_eq!(loaded.snapshot.preferences.extensions["compact_array"],old.preferences.extensions["compact_array"]);
    assert!(store.save(&loaded.snapshot).is_err());assert_eq!(fs::read(p.join("settings.json")).unwrap(),bytes);
    assert_eq!(fs::read(p.join("schema16-original.json")).unwrap(),bytes);
}

#[test]fn bounded_schema17_rejects_33_without_truncation(){let s=snapshot(33);assert!(validate_snapshot_bytes(&s).is_err());assert_eq!(s.preferences.navigation.tabs.len(),33);}
#[test]fn unknown_nested_or_top_level_stays_readonly_with_exact_original(){
 for nested in [false,true] {
  let p=fixture("unknown-field");let mut s=snapshot(8);s.schema=16;
  let mut value=serde_json::to_value(&s).unwrap();
  if nested {value["preferences"]["navigation"]["tabs"][0]["future_tab_state"]=serde_json::json!({"keep":true});}
  else {value["future_snapshot_state"]=serde_json::json!(null);}
  let bytes=serde_json::to_vec(&value).unwrap();fs::write(p.join("settings.json"),&bytes).unwrap();
  let(mut store,loaded)=Store::open(p.clone(),None).unwrap();assert!(!loaded.writable);
  assert!(store.save(&loaded.snapshot).is_err());assert_eq!(fs::read(p.join("settings.json")).unwrap(),bytes);
  assert_eq!(fs::read(p.join("schema16-original.json")).unwrap(),bytes);
 }
}

#[test]
fn current_schema_unknown_fields_and_invalid_json_preserve_exact_readonly_source(){
    for nested in [false,true] {
        let p=fixture("schema17-original-bytes");let mut value=serde_json::to_value(snapshot(8)).unwrap();
        assert_eq!(value["schema"],serde_json::json!(SCHEMA));
        if nested {value["preferences"]["navigation"]["tabs"][0]["future_state"]=serde_json::json!({"retain":17});}
        else {value["future_snapshot_state"]=serde_json::json!(null);}
        // Noncanonical whitespace remains exact on disk; no legacy branch supplies bytes.
        let bytes=format!("  {}  \n",serde_json::to_string(&value).unwrap()).into_bytes();
        fs::write(p.join("settings.json"),&bytes).unwrap();
        let(mut store,loaded)=Store::open(p.clone(),None).unwrap();
        assert_eq!(loaded.snapshot.schema,SCHEMA);assert!(!loaded.writable);
        assert!(store.save(&snapshot(1)).is_err());assert_eq!(fs::read(p.join("settings.json")).unwrap(),bytes);
        assert!(!p.join(format!("schema{SCHEMA}-original.json")).exists(),"current schema has no migration write");
    }
    let p=fixture("malformed-readonly");let bytes=b"{ invalid json retained exactly }";
    fs::write(p.join("settings.json"),bytes).unwrap();
    let(mut store,loaded)=Store::open(p.clone(),None).unwrap();assert!(!loaded.writable);
    assert!(store.save(&snapshot(1)).is_err());assert_eq!(fs::read(p.join("settings.json")).unwrap(),bytes);
}
