use fm_contracts::NewFileFormat;
use fm_settings::new_file_types::{NewFileCatalog, NewFileSettingsAction};
use fm_settings::{Preferences, SCHEMA, Snapshot, Store};

#[test]
fn legacy_defaults_and_atomic_settings_restart_preserve_catalog() {
    let preferences: Preferences = serde_json::from_str("{}").unwrap();
    assert_eq!(preferences.new_file_types, NewFileCatalog::default());
    let root = std::env::temp_dir().join(format!("fm-new-file-store-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let (mut store, loaded) = Store::open(root.clone(), None).unwrap();
    assert!(loaded.writable);
    let mut preferences = loaded.snapshot.preferences;
    preferences
        .new_file_types
        .apply(NewFileSettingsAction::Remove(NewFileFormat::Word))
        .unwrap();
    preferences
        .new_file_types
        .apply(NewFileSettingsAction::SetEnabled(
            NewFileFormat::Excel,
            false,
        ))
        .unwrap();
    preferences.new_file_types.add_custom(".YaML").unwrap();
    let expected = preferences.new_file_types.clone();
    store
        .save(&Snapshot {
            schema: SCHEMA,
            revision: 1,
            preferences,
        })
        .unwrap();
    drop(store);
    let (mut store, loaded) = Store::open(root.clone(), None).unwrap();
    assert!(loaded.writable);
    assert_eq!(loaded.snapshot.preferences.new_file_types, expected);
    let mut preferences = loaded.snapshot.preferences;
    for entry in expected.entries() {
        preferences
            .new_file_types
            .apply(NewFileSettingsAction::Remove(entry.format.clone()))
            .unwrap();
    }
    store
        .save(&Snapshot {
            schema: SCHEMA,
            revision: 2,
            preferences,
        })
        .unwrap();
    drop(store);
    let (store, loaded) = Store::open(root.clone(), None).unwrap();
    assert!(loaded.writable);
    assert_eq!(
        loaded.snapshot.preferences.new_file_types.enabled().count(),
        0
    );
    assert_eq!(
        loaded
            .snapshot
            .preferences
            .new_file_types
            .available_to_add()
            .count(),
        10
    );
    drop(store);
    assert_eq!(root.parent(), Some(std::env::temp_dir().as_path()));
    std::fs::remove_dir_all(root).unwrap();
}
