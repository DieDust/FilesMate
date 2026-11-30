//! Source-only delivery: not compiled/run. Store cases require an explicitly admitted private base.
use fm_settings::{localization::{self, Language}, Preferences, Snapshot, Store, SCHEMA};
use std::{fs, path::PathBuf, sync::atomic::{AtomicU64, Ordering}};

fn fixture(label: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let base = PathBuf::from(std::env::var_os("FM_UI_DEFAULTS_TEST_BASE")
        .expect("provide an admitted private base below this process's temp_dir"));
    let base = base.canonicalize().unwrap();
    let temp = std::env::temp_dir().canonicalize().unwrap();
    assert!(base.starts_with(&temp) && base != temp, "private base must be below temp_dir");
    let name = format!("fm-ui-defaults-{}-{}-{}-{label}", std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos(),
        NEXT.fetch_add(1, Ordering::Relaxed));
    let directory = base.join(name);
    fs::create_dir(&directory).unwrap();
    // Retain only these newly created, finite fixture files. No recursive cleanup or real profile.
    directory
}

#[test]
fn serde_legacy_fallback_and_reset_factory_stay_at_100() {
    let old: Preferences = serde_json::from_str(r#"{"future_option":{"keep":true}}"#).unwrap();
    assert_eq!(old.ui_scale_percent, 100);
    assert_eq!(Preferences::default().ui_scale_percent, 100);
    assert_eq!(old.view.list_zoom, 100);
    assert_eq!(old.name_size, 13.);
    assert_eq!(old.extensions["future_option"]["keep"], true);
}

#[test]
#[ignore = "requires lead-admitted isolated Store filesystem execution and FM_UI_DEFAULTS_TEST_BASE"]
fn fresh_store_persists_125_once_without_font_or_list_zoom_inflation() {
    let directory = fixture("fresh");
    let (store, loaded) = Store::open(directory.clone(), None).unwrap();
    assert!(loaded.writable, "{}", loaded.notice);
    assert_eq!(loaded.snapshot.preferences.ui_scale_percent, 125);
    let mut baseline = loaded.snapshot.preferences.clone();
    baseline.ui_scale_percent = 100;
    assert_eq!(serde_json::to_value(&baseline).unwrap(), serde_json::to_value(Preferences::default()).unwrap());
    let bytes = fs::read(directory.join("settings.json")).unwrap();
    let saved: Snapshot = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(saved.preferences.ui_scale_percent, 125);
    drop(store);
    let (_store, reopened) = Store::open(directory.clone(), None).unwrap();
    assert_eq!(reopened.snapshot.preferences.ui_scale_percent, 125);
    assert_eq!(fs::read(directory.join("settings.json")).unwrap(), bytes);
}

#[test]
#[ignore = "requires lead-admitted isolated Store filesystem execution and FM_UI_DEFAULTS_TEST_BASE"]
fn fresh_with_empty_legacy_location_is_still_new() {
    let directory = fixture("empty-legacy");
    let legacy = directory.join("empty-legacy");
    fs::create_dir(&legacy).unwrap();
    let (_store, loaded) = Store::open(directory.join("new"), Some(&legacy)).unwrap();
    assert!(loaded.writable);
    assert_eq!(loaded.snapshot.preferences.ui_scale_percent, 125);
}

#[test]
#[ignore = "requires lead-admitted isolated Store filesystem execution and FM_UI_DEFAULTS_TEST_BASE"]
fn saved_100_and_personal_presets_survive_load_upgrade_save_and_restart() {
    for schema in [1, SCHEMA] {
        for scale in [100, 125, 150, 200] {
            let directory = fixture("saved-scale");
            let mut preferences = Preferences::default();
            preferences.ui_scale_percent = scale;
            preferences.name_size = 17.;
            preferences.extensions.insert("vendor_option".into(), serde_json::json!({"keep":true}));
            let bytes = serde_json::to_vec(&Snapshot {schema, revision: 7, preferences}).unwrap();
            fs::write(directory.join("settings.json"), &bytes).unwrap();
            let (mut store, mut loaded) = Store::open(directory.clone(), None).unwrap();
            assert!(loaded.writable);
            assert_eq!(loaded.snapshot.preferences.ui_scale_percent, scale);
            assert_eq!(fs::read(directory.join("settings.json")).unwrap(), bytes);
            if schema != SCHEMA {
                assert_eq!(fs::read(directory.join(format!("schema{schema}-original.json"))).unwrap(), bytes);
            }
            loaded.snapshot.revision += 1;
            store.save(&loaded.snapshot).unwrap();
            drop(store);
            let (_store, reopened) = Store::open(directory, None).unwrap();
            assert_eq!(reopened.snapshot.preferences.ui_scale_percent, scale);
            assert_eq!(reopened.snapshot.preferences.name_size, 17.);
            assert_eq!(reopened.snapshot.preferences.extensions["vendor_option"]["keep"], true);
        }
    }
}

#[test]
#[ignore = "requires lead-admitted isolated Store filesystem execution and FM_UI_DEFAULTS_TEST_BASE"]
fn old_snapshot_missing_scale_stays_100_through_upgrade_and_restart() {
    for schema in [1, SCHEMA] {
        let directory = fixture("missing-scale");
        let bytes = serde_json::to_vec(&serde_json::json!({"schema":schema,"revision":7,
            "preferences":{"name_size":17,"vendor_option":{"keep":true}}})).unwrap();
        fs::write(directory.join("settings.json"), &bytes).unwrap();
        let (mut store, mut loaded) = Store::open(directory.clone(), None).unwrap();
        assert!(loaded.writable);
        assert_eq!(loaded.snapshot.preferences.ui_scale_percent, 100);
        assert_eq!(fs::read(directory.join("settings.json")).unwrap(), bytes);
        loaded.snapshot.revision += 1;
        store.save(&loaded.snapshot).unwrap();
        drop(store);
        let (_store, reopened) = Store::open(directory, None).unwrap();
        assert_eq!(reopened.snapshot.preferences.ui_scale_percent, 100);
        assert_eq!(reopened.snapshot.preferences.name_size, 17.);
    }
}

#[test]
#[ignore = "requires lead-admitted isolated Store filesystem execution and FM_UI_DEFAULTS_TEST_BASE"]
fn new_user_can_explicitly_save_100_without_next_launch_promoting_it() {
    let directory = fixture("reset-100");
    let (mut store, mut loaded) = Store::open(directory.clone(), None).unwrap();
    assert_eq!(loaded.snapshot.preferences.ui_scale_percent, 125);
    loaded.snapshot.preferences.ui_scale_percent = 100;
    loaded.snapshot.revision += 1;
    store.save(&loaded.snapshot).unwrap();
    drop(store);
    let (_store, reopened) = Store::open(directory, None).unwrap();
    assert_eq!(reopened.snapshot.preferences.ui_scale_percent, 100);
}

#[test]
#[ignore = "requires lead-admitted isolated Store filesystem execution and FM_UI_DEFAULTS_TEST_BASE"]
fn each_legacy_source_keeps_100_and_exact_original_bytes() {
    for name in ["appearance.json", "explorer.json", "search-index.json"] {
        let directory = fixture("legacy");
        let legacy = directory.join("legacy");
        fs::create_dir(&legacy).unwrap();
        let bytes = br#"{"unknown_option":{"keep":true}}"#;
        fs::write(legacy.join(name), bytes).unwrap();
        let new = directory.join("new");
        let (store, loaded) = Store::open(new.clone(), Some(&legacy)).unwrap();
        assert!(loaded.writable, "{}", loaded.notice);
        assert_eq!(loaded.snapshot.preferences.ui_scale_percent, 100);
        assert_eq!(fs::read(legacy.join(name)).unwrap(), bytes);
        assert_eq!(fs::read(new.join(format!("legacy-{name}"))).unwrap(), bytes);
        drop(store);
        let (_store, reopened) = Store::open(new, None).unwrap();
        assert_eq!(reopened.snapshot.preferences.ui_scale_percent, 100);
    }
}

#[test]
#[ignore = "requires lead-admitted isolated Store filesystem execution and FM_UI_DEFAULTS_TEST_BASE"]
fn damaged_or_unsupported_settings_remain_blocked_unmodified_and_unscaled() {
    for bytes in [b"not-json".as_slice(), br#"{"schema":99,"revision":7,"preferences":{}}"#,
        br#"{"schema":15,"revision":7,"preferences":{"ui_scale_percent":101}}"#] {
        let directory = fixture("damaged");
        fs::write(directory.join("settings.json"), bytes).unwrap();
        let (mut store, loaded) = Store::open(directory.clone(), None).unwrap();
        assert!(!loaded.writable);
        assert_eq!(loaded.snapshot.preferences.ui_scale_percent, 100);
        assert!(store.save(&loaded.snapshot).is_err());
        assert_eq!(fs::read(directory.join("settings.json")).unwrap(), bytes);
    }
}

#[test]
#[ignore = "requires lead-admitted isolated Store filesystem execution and FM_UI_DEFAULTS_TEST_BASE"]
fn invalid_legacy_is_not_reclassified_as_fresh() {
    let directory = fixture("invalid-legacy");
    let legacy = directory.join("legacy");
    fs::create_dir(&legacy).unwrap();
    let bytes = b"not-json";
    fs::write(legacy.join("appearance.json"), bytes).unwrap();
    let new = directory.join("new");
    let (mut store, loaded) = Store::open(new.clone(), Some(&legacy)).unwrap();
    assert!(!loaded.writable);
    assert_eq!(loaded.snapshot.preferences.ui_scale_percent, 100);
    assert!(store.save(&loaded.snapshot).is_err());
    assert!(!new.join("settings.json").exists());
    assert_eq!(fs::read(legacy.join("appearance.json")).unwrap(), bytes);
}

#[test]
#[ignore = "requires lead-admitted isolated Store filesystem execution and FM_UI_DEFAULTS_TEST_BASE"]
fn retained_profile_artifacts_do_not_trigger_new_user_promotion() {
    for name in ["settings.bak", "schema1-original.json", "legacy-appearance.json", "retained-fixture.txt"] {
        let directory = fixture("retained");
        let bytes = br#"{"schema":1,"revision":7,"preferences":{}}"#;
        fs::write(directory.join(name), bytes).unwrap();
        let (_store, loaded) = Store::open(directory.clone(), None).unwrap();
        assert!(loaded.writable);
        assert_eq!(loaded.snapshot.preferences.ui_scale_percent, 100);
        assert_eq!(fs::read(directory.join(name)).unwrap(), bytes);
    }
}

#[test]
fn four_locales_have_one_reset_shortcut_with_explicit_100_percent_target() {
    for language in Language::ALL {
        let description = localization::lookup(language, "ui.scale.description").unwrap();
        assert_eq!(description.matches("Ctrl+Alt+0").count(), 1, "{}", language.tag());
        assert!(description.contains("100%"));
        assert!(description.contains("Windows"));
        let baseline = localization::lookup(language, "ui.scale.default").unwrap();
        assert!(baseline.contains("100%"));
        assert!(!baseline.contains("default") && !baseline.contains("默认")
            && !baseline.contains("預設") && !baseline.contains("既定"));
    }
}

#[test]
fn search_display_brand_changes_without_renaming_the_retained_catalog_key() {
    for (language, expected) in [(Language::ZhCn,"FilesMate · 搜索"), (Language::ZhTw,"FilesMate · 搜尋"),
        (Language::Ja,"FilesMate · 検索"), (Language::En,"FilesMate · Search")] {
        assert_eq!(localization::lookup(language, "FilesMate Rust · 搜索"), Some(expected));
    }
}
