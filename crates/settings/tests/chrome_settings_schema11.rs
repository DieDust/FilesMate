use fm_contracts::{context_menu::ThirdPartyMode,item_interaction::ItemOpeningMode,
    operation_preferences::{DeletePolicy,ConflictPolicy},NewFileFormat};
use fm_settings::{Preferences,Snapshot,Store,SCHEMA};
use fm_settings::new_file_types::NewFileSettingsAction;
#[test]
fn schema10_migrates_without_losing_shell_opening_catalog_or_vendor_data() {
    let root=std::env::temp_dir().join(format!("fm-schema11-{}-{}",std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    std::fs::create_dir(&root).unwrap();
    let mut prefs=Preferences::default();
    prefs.context_menu.third_party=ThirdPartyMode::Direct;
    prefs.opening.files=ItemOpeningMode::NameClick;
    prefs.opening.folders=ItemOpeningMode::SingleClick;
    prefs.bookmark_bar_visible=false;
    prefs.new_file_types.apply(NewFileSettingsAction::SetEnabled(NewFileFormat::Word,false)).unwrap();
    let mut old=serde_json::to_value(Snapshot{schema:10,revision:73,preferences:prefs.clone()}).unwrap();
    for field in ["workspace","operations","file_backup"] {old["preferences"].as_object_mut().unwrap().remove(field);}
    old["preferences"]["vendor_private_setting"]=serde_json::json!({"value":"unchanged","revision":7});
    let raw=serde_json::to_vec_pretty(&old).unwrap();
    std::fs::write(root.join("settings.json"),&raw).unwrap();
    let (mut store,mut loaded)=Store::open(root.clone(),None).unwrap();
    assert!(loaded.writable);assert_eq!(loaded.snapshot.schema,SCHEMA);
    assert_eq!(loaded.snapshot.preferences.context_menu,prefs.context_menu);
    assert_eq!(loaded.snapshot.preferences.opening,prefs.opening);
    assert_eq!(loaded.snapshot.preferences.new_file_types,prefs.new_file_types);
    assert!(!loaded.snapshot.preferences.bookmark_bar_visible);
    loaded.snapshot.preferences.operations.delete=DeletePolicy::ConfirmRecycle;
    loaded.snapshot.preferences.operations.conflict=ConflictPolicy::KeepBoth;
    loaded.snapshot.preferences.operations.history_limit=8;
    loaded.snapshot.preferences.file_backup.enabled=true;
    loaded.snapshot.revision+=1;store.save(&loaded.snapshot).unwrap();drop(store);
    let (store,reopened)=Store::open(root.clone(),None).unwrap();
    assert!(reopened.writable);
    assert_eq!(reopened.snapshot.preferences.operations,loaded.snapshot.preferences.operations);
    assert!(reopened.snapshot.preferences.file_backup.enabled);
    assert_eq!(reopened.snapshot.preferences.context_menu,prefs.context_menu);
    assert_eq!(reopened.snapshot.preferences.opening,prefs.opening);
    assert_eq!(reopened.snapshot.preferences.new_file_types,prefs.new_file_types);
    assert_eq!(serde_json::to_value(&reopened.snapshot).unwrap()["preferences"]["vendor_private_setting"],
        old["preferences"]["vendor_private_setting"]);
    assert_eq!(std::fs::read(root.join("schema10-original.json")).unwrap(),raw);
    drop(store);
}
