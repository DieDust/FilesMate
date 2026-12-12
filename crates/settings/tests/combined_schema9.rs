use fm_contracts::{FileId,LocatedFile,NewFileFormat};
use fm_contracts::item_interaction::ItemOpeningMode;
use fm_settings::{Preferences,Snapshot,Store,SCHEMA};
use fm_settings::new_file_types::NewFileSettingsAction;
#[test]
fn schema8_original_and_collection_survive_combined_schema9_catalog_and_opening() {
    let root=std::env::temp_dir().join(format!("fm-combined-settings-{}",std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let mut old=Preferences::default();
    old.toolbar.set_item(fm_settings::toolbar_layout::Item{key:"collection".into(),visible:true,show_text:true,label:Some("Kept collection".into()),..Default::default()}).unwrap();
    old.collection.command(0,fm_settings::collection::Command::Add(vec![LocatedFile{id:FileId{volume:1,object:2},path:root.join("reference-only.txt")}])).unwrap();
    let kept_collection=old.collection.clone();let kept_toolbar=old.toolbar.clone();
    let mut value=serde_json::to_value(Snapshot{schema:8,revision:41,preferences:old}).unwrap();
    value["preferences"].as_object_mut().unwrap().remove("new_file_types");
    value["preferences"].as_object_mut().unwrap().remove("opening");
    // An unrecognized outer field on schema 8 requires read-only recovery.
    let protected = root.join("unknown-envelope");
    std::fs::create_dir(&protected).unwrap();
    let mut future = value.clone();
    future["unknown_original_payload"]=serde_json::json!({"retained":true});
    let retained = serde_json::to_vec(&future).unwrap();
    std::fs::write(protected.join("settings.json"), &retained).unwrap();
    let (protected_store, recovered) = Store::open(protected.clone(), None).unwrap();
    assert!(!recovered.writable);
    assert_eq!(std::fs::read(protected.join("settings.json")).unwrap(), retained);
    assert_eq!(std::fs::read(protected.join("schema8-original.json")).unwrap(), retained);
    drop(protected_store);
    value["preferences"]["unknown_original_payload"]=serde_json::json!({"retained":true});
    let raw=serde_json::to_vec_pretty(&value).unwrap();
    std::fs::write(root.join("settings.json"),&raw).unwrap();
    let (mut store,mut loaded)=Store::open(root.clone(),None).unwrap();
    assert!(loaded.writable);assert_eq!(loaded.snapshot.schema,SCHEMA);
    assert_eq!(loaded.snapshot.preferences.collection,kept_collection);
    assert_eq!(loaded.snapshot.preferences.extensions["unknown_original_payload"]["retained"], true);
    assert_eq!(loaded.snapshot.preferences.toolbar,kept_toolbar);
    assert_eq!(loaded.snapshot.preferences.new_file_types.enabled().count(),10);
    assert_eq!(loaded.snapshot.preferences.opening.files,ItemOpeningMode::DoubleClick);
    loaded.snapshot.preferences.new_file_types.apply(NewFileSettingsAction::Remove(NewFileFormat::Word)).unwrap();
    loaded.snapshot.preferences.new_file_types.apply(NewFileSettingsAction::SetEnabled(NewFileFormat::Excel,false)).unwrap();
    loaded.snapshot.preferences.opening.files=ItemOpeningMode::NameClick;
    loaded.snapshot.preferences.opening.folders=ItemOpeningMode::SingleClick;
    loaded.snapshot.revision+=1;
    let expected=loaded.snapshot.preferences.clone();
    store.save(&loaded.snapshot).unwrap();drop(store);
    let (store,loaded)=Store::open(root.clone(),None).unwrap();
    assert!(loaded.writable);assert_eq!(serde_json::to_value(&loaded.snapshot.preferences).unwrap(),serde_json::to_value(&expected).unwrap());
    assert_eq!(std::fs::read(root.join("schema8-original.json")).unwrap(),raw);
    drop(store);
    // This unique E-only fixture is retained as migration evidence.
}
