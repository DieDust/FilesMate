use fm_contracts::item_interaction::ItemOpeningMode as Mode;
use fm_settings::{Preferences, SCHEMA, Snapshot, Store};
use std::path::PathBuf;

fn fixture(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("fm-opening-{name}-{}", std::process::id()));
    std::fs::create_dir(&path).unwrap(); // Exclusive: do not reuse preexisting data.
    path
}

#[test]
fn all_nine_mode_pairs_survive_actual_settings_store_restart() {
    let root = fixture("roundtrip");
    for (i, files) in Mode::ALL.into_iter().enumerate() {
        for (j, folders) in Mode::ALL.into_iter().enumerate() {
            let directory = root.join(format!("{i}-{j}"));
            let (mut store, loaded) = Store::open(directory.clone(), None).unwrap();
            assert!(loaded.writable);
            let mut preferences = loaded.snapshot.preferences;
            preferences.opening.files = files;
            preferences.opening.folders = folders;
            let expected = preferences.opening;
            store
                .save(&Snapshot {
                    schema: SCHEMA,
                    revision: 1,
                    preferences,
                })
                .unwrap();
            drop(store);
            let (_store, loaded) = Store::open(directory, None).unwrap();
            assert_eq!(loaded.snapshot.preferences.opening, expected);
            let value = serde_json::to_value(&loaded.snapshot.preferences.opening).unwrap();
            assert!(value.get("preview_key").is_none() && value.get("preview_mode").is_none());
            assert_eq!(value["slow_rename"], true);
            assert_eq!(value["preserve_extension"], true);
        }
    }
}

#[test]
fn old_preferences_default_safely_and_legacy_source_is_retained_byte_for_byte() {
    let defaults: Preferences = serde_json::from_str("{}").unwrap();
    assert_eq!(defaults.opening.files, Mode::DoubleClick);
    assert_eq!(defaults.opening.folders, Mode::DoubleClick);
    let root = fixture("migration");
    let legacy = root.join("legacy");
    std::fs::create_dir(&legacy).unwrap();
    let bytes =
        br#"{"fileOpeningMode":"NameClick","folderOpeningMode":"SingleClick","unknownField":42}"#;
    std::fs::write(legacy.join("explorer.json"), bytes).unwrap();
    let destination = root.join("new");
    let (mut store, loaded) = Store::open(destination.clone(), Some(&legacy)).unwrap();
    assert!(loaded.writable, "{}", loaded.notice);
    assert_eq!(loaded.snapshot.preferences.opening.files, Mode::NameClick);
    assert_eq!(
        loaded.snapshot.preferences.opening.folders,
        Mode::SingleClick
    );
    store.save(&loaded.snapshot).unwrap();
    drop(store);
    assert_eq!(std::fs::read(legacy.join("explorer.json")).unwrap(), bytes);
    assert_eq!(
        std::fs::read(destination.join("legacy-explorer.json")).unwrap(),
        bytes
    );
    let (_store, restarted) = Store::open(destination, None).unwrap();
    assert_eq!(
        restarted.snapshot.preferences.opening,
        loaded.snapshot.preferences.opening
    );
}

#[test]
fn unknown_legacy_mode_keeps_source_and_blocks_unsafe_overwrite() {
    let root = fixture("invalid");
    let legacy = root.join("legacy");
    std::fs::create_dir(&legacy).unwrap();
    let bytes = br#"{"fileOpeningMode":"NameClick","folderOpeningMode":"unknown"}"#;
    std::fs::write(legacy.join("explorer.json"), bytes).unwrap();
    let (mut store, loaded) = Store::open(root.join("new"), Some(&legacy)).unwrap();
    assert!(!loaded.writable);
    assert_eq!(loaded.snapshot.preferences.opening, Default::default());
    assert!(store.save(&loaded.snapshot).is_err());
    assert_eq!(std::fs::read(legacy.join("explorer.json")).unwrap(), bytes);
}
