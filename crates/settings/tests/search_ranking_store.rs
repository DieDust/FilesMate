use fm_contracts::{FileId, SearchResultType, SEARCH_USAGE_LIMIT};
use fm_query::{conditions::SearchQuery, ranking::SuccessfulSearchOpen};
use fm_settings::{search_preferences::SearchPreferences, Store, SCHEMA};

fn opened(p: &SearchPreferences, id: u64) -> SuccessfulSearchOpen {
    let q=SearchQuery {text:"QQ".into(),..Default::default()};
    let context=p.open_context(&q).unwrap();
    SuccessfulSearchOpen {query_key:context.query_key,generation:context.generation,file:FileId {volume:1,object:id}}
}
#[test]
fn old_config_defaults_and_validation_are_explicit() {
    let old:SearchPreferences=serde_json::from_str(r#"{"sort":"modified","descending":true}"#).unwrap();
    assert!(old.ranking.smart_enabled); assert!(old.usage.is_empty());
    assert_eq!(old.sort,"modified");assert!(old.descending);
    let mut prefs=old;
    prefs.ranking.secondary_sort=Some("tags".into());assert!(prefs.validate().is_ok());
    prefs.ranking.secondary_sort=Some("future-sort".into());assert!(prefs.validate().is_err());
    prefs.ranking.secondary_sort=None;
    prefs.ranking.type_priority=vec![SearchResultType::Shortcut;2];assert!(prefs.validate().is_err());
}
#[test]
fn store_restart_clear_and_disable_do_not_reintroduce_stale_receipts() {
    let root=std::env::temp_dir().join(format!("fm-search-usage-{}-{}",std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    std::fs::create_dir(&root).unwrap();
    let (mut store,mut loaded)=Store::open(root.clone(),None).unwrap();
    let p=&mut loaded.snapshot.preferences.search;
    p.set_smart_ranking_enabled(true).unwrap();
    p.ranking.secondary_sort=Some("modified".into());p.ranking.secondary_descending=true;
    p.ranking.type_priority=vec![SearchResultType::Application,SearchResultType::Shortcut];
    let success=opened(p,7);
    for _ in 0..3 {assert!(p.record_successful_open(success.clone(),100).unwrap());}
    store.save(&loaded.snapshot).unwrap();drop(store);
    let (mut store,mut loaded)=Store::open(root.clone(),None).unwrap();
    let p=&mut loaded.snapshot.preferences.search;
    assert_eq!(p.usage[0].opens,3);assert_eq!(p.ranking.secondary_sort.as_deref(),Some("modified"));
    p.set_smart_ranking_enabled(false).unwrap();assert!(!p.record_successful_open(success.clone(),200).unwrap());
    assert!(p.usage_scores(&SearchQuery {text:"QQ".into(),..Default::default()}).is_empty());
    p.set_smart_ranking_enabled(true).unwrap();assert!(!p.record_successful_open(success,300).unwrap());
    let in_flight=opened(p,7);p.clear_usage().unwrap();
    assert!(!p.record_successful_open(in_flight,400).unwrap());assert!(p.usage.is_empty());
    store.save(&loaded.snapshot).unwrap();drop(store);
    let (_,loaded)=Store::open(root,None).unwrap();assert!(loaded.snapshot.preferences.search.usage.is_empty());
}
#[test]
fn usage_is_query_scoped_identity_scoped_bounded_and_saturating() {
    let mut p=SearchPreferences::default();p.set_smart_ranking_enabled(true).unwrap();
    for id in 0..SEARCH_USAGE_LIMIT as u64+4 {p.record_successful_open(opened(&p,id),id).unwrap();}
    assert_eq!(p.usage.len(),SEARCH_USAGE_LIMIT);assert_eq!(p.usage[0].file.object,4);
    let q=SearchQuery {text:"Mail".into(),..Default::default()};assert!(p.usage_scores(&q).is_empty());
    p.usage[0].opens=u32::MAX;
    p.record_successful_open(opened(&p,4),1000).unwrap();assert_eq!(p.usage[0].opens,u32::MAX);
    let mut replaced=opened(&p,9999);replaced.file.volume=2;
    p.record_successful_open(replaced,1001).unwrap();
    p.validate().unwrap();
    let duplicate=p.usage[0].clone();p.usage[1]=duplicate;assert!(p.validate().is_err());
}

#[test]
fn schema13_migrates_with_original_bytes_retained_and_stale_snapshot_scores_are_refreshed() {
    let root=std::env::temp_dir().join(format!("fm-search-schema13-{}-{}",std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    std::fs::create_dir(&root).unwrap();
    let protected = root.join("unknown-envelope");
    std::fs::create_dir(&protected).unwrap();
    let retained=br#"{"schema":13,"revision":7,"preferences":{"search":{"sort":"size","descending":true}},"unknown":"preserve"}"#;
    std::fs::write(protected.join("settings.json"), retained).unwrap();
    let (_, recovery) = Store::open(protected.clone(), None).unwrap();
    assert!(!recovery.writable);
    assert_eq!(std::fs::read(protected.join("settings.json")).unwrap(), retained);
    assert_eq!(std::fs::read(protected.join("schema13-original.json")).unwrap(), retained);

    let bytes=br#"{"schema":13,"revision":7,"preferences":{"search":{"sort":"size","descending":true},"unknown":"preserve"}}"#;
    std::fs::write(root.join("settings.json"),bytes).unwrap();
    let (mut store,loaded)=Store::open(root.clone(),None).unwrap();
    assert_eq!(loaded.snapshot.schema,SCHEMA);assert!(loaded.writable);
    assert_eq!(std::fs::read(root.join("schema13-original.json")).unwrap(),bytes);
    assert_eq!(std::fs::read(root.join("settings.json")).unwrap(),bytes);
    let prefs=&loaded.snapshot.preferences.search;
    assert_eq!(prefs.sort,"size");assert!(prefs.descending);assert!(prefs.ranking.smart_enabled);
    let mut snapshot=fm_contracts::SearchSnapshot::default();snapshot.ranking.smart_enabled=true;
    snapshot.usage.push(fm_contracts::SearchUsageScore {file:FileId {volume:1,object:1},opens:99});
    prefs.apply_ranking(&SearchQuery {text:"QQ".into(),..Default::default()},&mut snapshot);
    assert!(snapshot.ranking.smart_enabled);assert!(snapshot.usage.is_empty());
    store.save(&loaded.snapshot).unwrap();drop(store);
    let (_,loaded)=Store::open(root.clone(),None).unwrap();assert_eq!(loaded.snapshot.schema,SCHEMA);
    assert_eq!(loaded.snapshot.preferences.extensions["unknown"], "preserve");
    assert_eq!(std::fs::read(root.join("schema13-original.json")).unwrap(),bytes);
}

#[test]
fn explicit_disabled_ranking_survives_store_restart_and_clears_stale_snapshot() {
    let root=std::env::temp_dir().join(format!("fm-search-disabled-{}-{}",std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    std::fs::create_dir(&root).unwrap();
    let bytes=br#"{"schema":13,"revision":7,"preferences":{"search":{"ranking":{"smart_enabled":false}}}}"#;
    std::fs::write(root.join("settings.json"),bytes).unwrap();
    let (mut store,loaded)=Store::open(root.clone(),None).unwrap();
    assert!(loaded.writable);assert_eq!(loaded.snapshot.schema,SCHEMA);
    assert!(!loaded.snapshot.preferences.search.ranking.smart_enabled);
    store.save(&loaded.snapshot).unwrap();drop(store);
    let (store,loaded)=Store::open(root.clone(),None).unwrap();
    assert!(loaded.writable);assert!(!loaded.snapshot.preferences.search.ranking.smart_enabled);
    let mut snapshot=fm_contracts::SearchSnapshot::default();snapshot.ranking.smart_enabled=true;
    snapshot.usage.push(fm_contracts::SearchUsageScore {file:FileId {volume:1,object:1},opens:99});
    loaded.snapshot.preferences.search.apply_ranking(&SearchQuery {text:"QQ".into(),..Default::default()},&mut snapshot);
    assert!(!snapshot.ranking.smart_enabled);assert!(snapshot.usage.is_empty());
    assert_eq!(std::fs::read(root.join("schema13-original.json")).unwrap(),bytes);
    drop(store);
}
