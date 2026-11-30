use fm_contracts::{Skin, skin::Color};
use fm_settings::{Preferences, Snapshot, Store, SCHEMA, skin::{SkinDocument, SkinDraft, queue_skin, theme_policy::{SystemAppearance, ThemePolicy, queue_policy}}};
use serde_json::{Value, json};
use std::{fs, path::PathBuf, sync::{atomic::{AtomicU64, Ordering}, mpsc}};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!("fm-theme-policy-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let path = self.0.canonicalize().unwrap();
        assert!(path.starts_with(std::env::temp_dir().canonicalize().unwrap()));
        assert!(path.file_name().unwrap().to_string_lossy().starts_with("fm-theme-policy-"));
        fs::remove_dir_all(path).unwrap();
    }
}
fn custom() -> SkinDocument {
    let mut document = SkinDocument::default();
    document.name = "Retained custom".into();
    document.light.panel = Color::new(0x123456).unwrap();
    document.dark.panel = Color::new(0x654321).unwrap();
    document.forest.panel = Color::new(0x234567).unwrap();
    document.resolve_auto();
    document
}

#[test]
fn schema11_missing_policy_preserves_each_fixed_mode_custom_and_vendor_settings() {
    assert!(SCHEMA > 11, "fixture must exercise an older schema");
    for mode in [Skin::Light, Skin::Dark, Skin::Forest] {
        let fixture = Fixture::new();
        let mut prefs = Preferences::default();
        prefs.skin = mode;
        prefs.custom_skin = Some(custom());
        prefs.font = "Consolas".into();
        prefs.name_size = 17.;
        prefs.backup = true;
        prefs.extensions.insert("vendor_private_setting".into(), json!({"value": 73}));
        let original = serde_json::to_vec(&Snapshot { schema: 11, revision: 41, preferences: prefs.clone() }).unwrap();
        assert!(serde_json::from_slice::<Value>(&original).unwrap()["preferences"].get("theme_policy").is_none());
        fs::write(fixture.0.join("settings.json"), &original).unwrap();
        let (mut store, mut loaded) = Store::open(fixture.0.clone(), None).unwrap();
        assert!(loaded.writable, "{}", loaded.notice);
        assert_eq!(loaded.snapshot.schema, SCHEMA);
        assert_eq!(loaded.snapshot.preferences.theme_policy(), ThemePolicy::Fixed(mode));
        assert_eq!(serde_json::to_value(&loaded.snapshot.preferences).unwrap(), serde_json::to_value(&prefs).unwrap());
        assert_eq!(fs::read(fixture.0.join("settings.json")).unwrap(), original);
        assert_eq!(fs::read(fixture.0.join("schema11-original.json")).unwrap(), original);
        loaded.snapshot.revision += 1;
        store.save(&loaded.snapshot).unwrap();
        assert_eq!(fs::read(fixture.0.join("settings.bak")).unwrap(), original);
        drop(store);
        let (store, restarted) = Store::open(fixture.0.clone(), None).unwrap();
        assert!(restarted.writable);
        assert_eq!(restarted.snapshot.preferences.theme_policy(), ThemePolicy::Fixed(mode));
        assert_eq!(restarted.snapshot.preferences.custom_skin, prefs.custom_skin);
        assert_eq!(restarted.snapshot.preferences.extensions, prefs.extensions);
        assert_eq!(fs::read(fixture.0.join("schema11-original.json")).unwrap(), original);
        drop(store);
    }
}

#[test]
fn persisted_system_and_fixed_policies_restore_custom_palettes_and_retained_mode() {
    let fixture = Fixture::new();
    let (mut store, loaded) = Store::open(fixture.0.clone(), None).unwrap();
    let mut snapshot = loaded.snapshot;
    snapshot.preferences.skin = Skin::Forest;
    snapshot.preferences.custom_skin = Some(custom());
    snapshot.preferences.set_theme_policy(ThemePolicy::System);
    snapshot.revision += 1;
    store.save(&snapshot).unwrap();
    drop(store);
    let (mut store, loaded) = Store::open(fixture.0.clone(), None).unwrap();
    assert!(loaded.writable);
    let prefs = &loaded.snapshot.preferences;
    assert_eq!(prefs.theme_policy(), ThemePolicy::System);
    assert_eq!(prefs.skin, Skin::Forest);
    let before = serde_json::to_value(prefs).unwrap();
    assert_eq!(prefs.theme_policy().theme(prefs, Some(SystemAppearance::Light), 55).panel, 0x123456);
    assert_eq!(prefs.theme_policy().theme(prefs, Some(SystemAppearance::Dark), 56).panel, 0x654321);
    assert_eq!(prefs.theme_policy().theme(prefs, None, 57).panel, 0x234567);
    assert_eq!(serde_json::to_value(prefs).unwrap(), before);
    let mut snapshot = loaded.snapshot;
    for mode in [Skin::Light, Skin::Dark, Skin::Forest] {
        snapshot.preferences.set_theme_policy(ThemePolicy::Fixed(mode));
        snapshot.revision += 1;
        store.save(&snapshot).unwrap();
        drop(store);
        let (next, loaded) = Store::open(fixture.0.clone(), None).unwrap();
        assert!(loaded.writable);
        assert_eq!(loaded.snapshot.preferences.theme_policy(), ThemePolicy::Fixed(mode));
        assert_eq!(loaded.snapshot.preferences.skin, mode);
        assert_eq!(loaded.snapshot.preferences.custom_skin, Some(custom()));
        assert_eq!(loaded.snapshot.preferences.theme_policy().theme(&loaded.snapshot.preferences, Some(SystemAppearance::Dark), 58).skin, mode);
        snapshot = loaded.snapshot;
        store = next;
    }
    drop(store);
}

#[test]
fn legacy_system_migration_is_writable_retains_sources_and_restarts_as_system() {
    let fixture = Fixture::new();
    let legacy = fixture.0.join("legacy");
    let config = fixture.0.join("isolated");
    fs::create_dir(&legacy).unwrap();
    let original = br#"{"theme":"System","fileFontFamily":"Consolas","fileNameFontSize":16,"fileDetailsFontSize":14,"reduceMotion":"On","vendor":42}"#;
    fs::write(legacy.join("appearance.json"), original).unwrap();
    let (mut store, mut loaded) = Store::open(config.clone(), Some(&legacy)).unwrap();
    assert!(loaded.writable, "{}", loaded.notice);
    assert_eq!(loaded.snapshot.preferences.theme_policy(), ThemePolicy::System);
    assert_eq!(loaded.snapshot.preferences.font, "Consolas");
    assert_eq!((loaded.snapshot.preferences.name_size, loaded.snapshot.preferences.details_size), (16., 14.));
    assert!(loaded.snapshot.preferences.reduce_motion);
    assert_eq!(loaded.snapshot.preferences.theme_policy().theme(&loaded.snapshot.preferences, Some(SystemAppearance::Dark), 3).skin, Skin::Dark);
    loaded.snapshot.revision += 1;
    loaded.snapshot.preferences.name_size = 18.;
    store.save(&loaded.snapshot).unwrap();
    drop(store);
    let (store, restarted) = Store::open(config.clone(), None).unwrap();
    assert!(restarted.writable);
    assert_eq!(restarted.snapshot.preferences.theme_policy(), ThemePolicy::System);
    assert_eq!(restarted.snapshot.preferences.name_size, 18.);
    assert_eq!(fs::read(legacy.join("appearance.json")).unwrap(), original);
    assert_eq!(fs::read(config.join("legacy-appearance.json")).unwrap(), original);
    drop(store);
}

#[test]
fn legacy_fixed_themes_keep_their_mode_and_original_bytes() {
    for (name, mode) in [("Light", Skin::Light), ("Dark", Skin::Dark)] {
        let fixture = Fixture::new();
        let legacy = fixture.0.join("legacy");
        let config = fixture.0.join("isolated");
        fs::create_dir(&legacy).unwrap();
        let original = serde_json::to_vec(&json!({"theme":name,"fileNameFontSize":16})).unwrap();
        fs::write(legacy.join("appearance.json"), &original).unwrap();
        let (store, loaded) = Store::open(config.clone(), Some(&legacy)).unwrap();
        assert!(loaded.writable);
        assert_eq!(loaded.snapshot.preferences.theme_policy(), ThemePolicy::Fixed(mode));
        assert_eq!(loaded.snapshot.preferences.skin, mode);
        assert_eq!(loaded.snapshot.preferences.name_size, 16.);
        drop(store);
        let (store, restarted) = Store::open(config.clone(), None).unwrap();
        assert_eq!(restarted.snapshot.preferences.theme_policy(), ThemePolicy::Fixed(mode));
        assert_eq!(fs::read(config.join("legacy-appearance.json")).unwrap(), original);
        assert_eq!(fs::read(legacy.join("appearance.json")).unwrap(), original);
        drop(store);
    }
}

#[test]
fn invalid_policy_future_schema_and_corrupt_json_preserve_bytes_and_block_writes() {
    let mut cases = Vec::new();
    for policy in [json!(null), json!("Unknown"), json!(17), json!({"Fixed":"Unknown"}), json!({"Fixed":"Dark"})] {
        cases.push(serde_json::to_vec(&json!({"schema":12,"revision":9,"preferences":{"skin":"Forest","theme_policy":policy}})).unwrap());
    }
    cases.push(serde_json::to_vec(&json!({"schema":SCHEMA + 1,"revision":9,"preferences":{}})).unwrap());
    cases.push(br#"{"schema":12,"revision":9,"preferences":{"theme_policy":"System"}"#.to_vec());
    for original in cases {
        let fixture = Fixture::new();
        let path = fixture.0.join("settings.json");
        fs::write(&path, &original).unwrap();
        let (mut store, loaded) = Store::open(fixture.0.clone(), None).unwrap();
        assert!(!loaded.writable, "unexpected writable: {}", loaded.notice);
        assert!(store.save(&loaded.snapshot).is_err());
        assert_eq!(fs::read(&path).unwrap(), original);
        drop(store);
    }
}

#[test]
fn unknown_or_corrupt_legacy_theme_does_not_become_a_saved_default() {
    let mut cases = [json!("Unknown"), json!(null), json!(42)].into_iter()
        .map(|theme| serde_json::to_vec(&json!({"theme":theme})).unwrap()).collect::<Vec<_>>();
    cases.push(br#"{"theme":"System""#.to_vec());
    for original in cases {
        let fixture = Fixture::new();
        let legacy = fixture.0.join("legacy");
        let config = fixture.0.join("isolated");
        fs::create_dir(&legacy).unwrap();
        fs::write(legacy.join("appearance.json"), &original).unwrap();
        let (mut store, loaded) = Store::open(config.clone(), Some(&legacy)).unwrap();
        assert!(!loaded.writable);
        assert!(store.save(&loaded.snapshot).is_err());
        assert!(!config.join("settings.json").exists());
        assert_eq!(fs::read(legacy.join("appearance.json")).unwrap(), original);
        assert_eq!(fs::read(config.join("legacy-appearance.json")).unwrap(), original);
        drop(store);
    }
}

#[test]
fn queue_admission_changes_one_snapshot_and_failure_leaves_source_policy_untouched() {
    let mut prefs = Preferences::default();
    prefs.skin = Skin::Forest;
    prefs.custom_skin = Some(custom());
    let before = serde_json::to_value(&prefs).unwrap();
    let (tx, rx) = mpsc::sync_channel(1);
    let accepted = queue_policy(&prefs, 40, ThemePolicy::System, &tx).unwrap();
    assert_eq!(accepted.revision, 41);
    assert_eq!(accepted.schema, SCHEMA);
    assert_eq!(accepted.preferences.theme_policy(), ThemePolicy::System);
    assert_eq!(accepted.preferences.skin, Skin::Forest);
    assert_eq!(accepted.preferences.custom_skin, prefs.custom_skin);
    assert!(queue_policy(&prefs, 41, ThemePolicy::Fixed(Skin::Light), &tx).is_err());
    assert_eq!(serde_json::to_value(&prefs).unwrap(), before);
    assert_eq!(rx.recv().unwrap().preferences.theme_policy(), ThemePolicy::System);
    assert!(queue_policy(&prefs, u64::MAX, ThemePolicy::System, &tx).is_err());
    assert!(rx.try_recv().is_err());
    drop(rx);
    assert!(queue_policy(&prefs, 42, ThemePolicy::System, &tx).is_err());
    assert_eq!(serde_json::to_value(&prefs).unwrap(), before);
}

#[test]
fn skin_commit_and_named_skin_save_preserve_the_persisted_system_policy() {
    let mut prefs = Preferences::default();
    prefs.skin = Skin::Forest;
    prefs.custom_skin = Some(custom());
    prefs.set_theme_policy(ThemePolicy::System);
    let (tx, rx) = mpsc::sync_channel(2);
    let mut changed = custom();
    changed.dark.panel = Color::new(0x112233).unwrap();
    changed.resolve_auto();
    let committed = queue_skin(&prefs, 4, Some(changed.clone()), &tx).unwrap();
    assert_eq!(committed.preferences.theme_policy(), ThemePolicy::System);
    assert_eq!(committed.preferences.skin, Skin::Forest);
    assert_eq!(rx.recv().unwrap().preferences.custom_skin, Some(changed));
    let mut draft = SkinDraft::new(&prefs);
    draft.document.name = "New named skin".into();
    let (saved, id) = draft.save_as_new(&prefs, 5, &tx).unwrap();
    assert_eq!(saved.preferences.theme_policy(), ThemePolicy::System);
    assert_eq!(saved.preferences.skin, Skin::Forest);
    assert_eq!(saved.preferences.custom_skin, prefs.custom_skin);
    assert_eq!(saved.preferences.skin_library.find(id).unwrap().name, "New named skin");
    assert_eq!(rx.recv().unwrap().preferences.theme_policy(), ThemePolicy::System);
}
