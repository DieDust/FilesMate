//! Register as a settings integration test for the next unified validation run.
//! Actual production Store/writer and real Preferences; owned Temp fixture only.
use fm_settings::{Store, SCHEMA, filter_sort_settings::{Draft,Edit,Management,DEFAULT_SORT_ORDER}};
use std::{time::{Duration,Instant,SystemTime,UNIX_EPOCH},thread};

#[test]
fn central_filter_sort_real_store_writer_reopens_managed_data_without_changing_active_sort() {
    let root=std::env::temp_dir().join(format!("fm-central-filter-sort-store-{}-{}",std::process::id(),SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
    let (store,loaded)=Store::open(root.clone(),None).unwrap();assert!(loaded.writable);
    let mut snapshot=loaded.snapshot;let active_sort=serde_json::to_value((&snapshot.preferences.sort,snapshot.preferences.descending)).unwrap();
    snapshot.preferences.extensions.insert("central_roundtrip_probe".into(),serde_json::json!({"retained":true}));
    let mut draft=Draft::open(&snapshot.preferences).unwrap();
    draft.edit(Edit::AddCategory{id:"central_fixture".into(),name:"Central fixture".into(),extensions:".JPG .PNG".into()}).unwrap();
    draft.edit(Edit::SetExtensions{category:None,input:".JPG\u{3000}.PNG；jpg;PDF".into()}).unwrap();
    snapshot.preferences=draft.apply_to(&snapshot.preferences).unwrap();snapshot.revision=snapshot.revision.checked_add(1).unwrap();
    let expected_revision=snapshot.revision;let (tx,rx)=store.writer_with_receipts();tx.send(snapshot).unwrap();
    let (receipt,result)=rx.recv_timeout(Duration::from_secs(5)).unwrap();result.unwrap();assert_eq!(receipt.revision,expected_revision);drop(tx);drop(rx);
    let deadline=Instant::now()+Duration::from_secs(3);
    let (mut reopened,loaded)=loop {match Store::open(root.clone(),None){Ok(value)=>break value,Err(error)=>{assert!(Instant::now()<deadline,"writer ownership did not release: {error}");thread::sleep(Duration::from_millis(5));}}};
    assert_eq!(loaded.snapshot.schema,SCHEMA);assert_eq!(loaded.snapshot.revision,expected_revision);
    let prefs=&loaded.snapshot.preferences;let management=Management::read(prefs).unwrap();
    assert_eq!(management.extensions,["jpg","png","pdf"]);assert_eq!(management.visible_sort_order,DEFAULT_SORT_ORDER);
    assert_eq!(serde_json::to_value((&prefs.sort,prefs.descending)).unwrap(),active_sort);
    assert_eq!(prefs.extensions.get("central_roundtrip_probe"),Some(&serde_json::json!({"retained":true})));
    let draft=Draft::open(prefs).unwrap();let category=draft.categories().iter().find(|c|c.id=="central_fixture").unwrap();assert_eq!(category.extensions,["jpg","png"]);
    let bytes=std::fs::read(root.join("settings.json")).unwrap();let mut invalid=loaded.snapshot;invalid.schema=SCHEMA+1;assert!(reopened.save(&invalid).is_err());assert_eq!(std::fs::read(root.join("settings.json")).unwrap(),bytes);
    println!("Preserved real Store integration fixture: {}",root.display());
}
