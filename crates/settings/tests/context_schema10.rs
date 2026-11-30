use fm_contracts::{context_menu::ThirdPartyMode,item_interaction::ItemOpeningMode,NewFileFormat};
use fm_settings::{Preferences,Snapshot,Store,SCHEMA};
use fm_settings::new_file_types::NewFileSettingsAction;
#[test]
fn schema9_original_catalog_and_opening_survive_context_menu_migration_and_restart() {
    let root=std::env::temp_dir().join(format!("fm-context-settings-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    std::fs::create_dir(&root).unwrap();
    let mut preferences=Preferences::default();
    preferences.opening.files=ItemOpeningMode::NameClick;
    preferences.opening.folders=ItemOpeningMode::SingleClick;
    preferences.new_file_types.apply(NewFileSettingsAction::SetEnabled(NewFileFormat::Word,false)).unwrap();
    let mut old=serde_json::to_value(Snapshot{schema:9,revision:51,preferences:preferences.clone()}).unwrap();
    old["preferences"].as_object_mut().unwrap().remove("context_menu");
    let raw=serde_json::to_vec_pretty(&old).unwrap();std::fs::write(root.join("settings.json"),&raw).unwrap();
    let (mut store,mut loaded)=Store::open(root.clone(),None).unwrap();
    assert!(loaded.writable);assert_eq!(loaded.snapshot.schema,SCHEMA);
    assert_eq!(loaded.snapshot.preferences.context_menu.third_party,ThirdPartyMode::MoreOptions);
    assert_eq!(loaded.snapshot.preferences.opening,preferences.opening);
    assert_eq!(loaded.snapshot.preferences.new_file_types,preferences.new_file_types);
    loaded.snapshot.preferences.context_menu.third_party=ThirdPartyMode::Direct;
    loaded.snapshot.revision+=1;store.save(&loaded.snapshot).unwrap();drop(store);
    let (store,reopened)=Store::open(root.clone(),None).unwrap();
    assert!(reopened.writable);assert_eq!(reopened.snapshot.preferences.context_menu.third_party,ThirdPartyMode::Direct);
    assert_eq!(reopened.snapshot.preferences.opening,preferences.opening);
    assert_eq!(reopened.snapshot.preferences.new_file_types,preferences.new_file_types);
    assert_eq!(std::fs::read(root.join("schema9-original.json")).unwrap(),raw);drop(store);
}
