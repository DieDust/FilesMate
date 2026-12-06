use fm_contracts::{ViewOptions,EntryGrouping};
use fm_settings::{Preferences,Snapshot,Store,SCHEMA,Column};
#[test]
fn hidden_visibility_defaults_off_in_preferences_and_preserves_legacy_view_options() {
    let mut dto=serde_json::to_value(ViewOptions::default()).unwrap();
    dto.as_object_mut().unwrap().remove("show_hidden");
    assert!(serde_json::from_value::<ViewOptions>(dto.clone()).unwrap().show_hidden);
    dto["show_hidden"]=false.into();
    assert!(!serde_json::from_value::<ViewOptions>(dto).unwrap().show_hidden);
    assert!(!Preferences::default().view.show_hidden);
    let preferences_without_visibility = serde_json::json!({"view": {}});
    assert!(!serde_json::from_value::<Preferences>(preferences_without_visibility).unwrap().view.show_hidden);
}
#[test]
fn hidden_visibility_roundtrip_keeps_custom_columns_widths_and_vendor_values() {
    let root=std::env::temp_dir().join(format!("fm-hidden-settings-{}-{}",std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    std::fs::create_dir(&root).unwrap();
    let mut p=Preferences::default();
    p.view.show_hidden = true;
    p.columns=vec![Column::Name,Column::Created,Column::Attributes,Column::FullPath,Column::Accessed];
    p.view.set_width(Column::FullPath,417.);p.view.grouping=EntryGrouping::Mixed;
    p.extensions.insert("vendor_test".into(),serde_json::json!({"preserve":7}));
    std::fs::write(root.join("settings.json"),serde_json::to_vec(&Snapshot{schema:SCHEMA,revision:7,preferences:p.clone()}).unwrap()).unwrap();
    let (mut store,mut loaded)=Store::open(root.clone(),None).unwrap();
    assert!(loaded.snapshot.preferences.view.show_hidden);
    loaded.snapshot.preferences.view.show_hidden=false;loaded.snapshot.revision+=1;
    store.save(&loaded.snapshot).unwrap();drop(store);
    let (store,reopened)=Store::open(root,None).unwrap();
    assert!(!reopened.snapshot.preferences.view.show_hidden);
    assert_eq!(reopened.snapshot.preferences.columns,p.columns);
    assert_eq!(reopened.snapshot.preferences.view.width(Column::FullPath),417.);
    assert_eq!(reopened.snapshot.preferences.view.grouping,EntryGrouping::Mixed);
    assert_eq!(reopened.snapshot.preferences.extensions,p.extensions);
    drop(store);
}
