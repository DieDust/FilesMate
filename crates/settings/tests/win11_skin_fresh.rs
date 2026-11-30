//! Exercise only newly created, test-owned directories, never a live profile.
use fm_contracts::Skin;
use fm_settings::{
    Preferences, Store,
    skin::{
        builtin_skins::{self, BuiltinSkinId},
        theme_policy::{SystemAppearance, ThemePolicy},
    },
};
use std::{fs, path::PathBuf, sync::atomic::{AtomicU64, Ordering}};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!("fm-win11-skin-test-{}-{}",
            std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        fs::create_dir(&dir).unwrap(); // no reuse of an already present directory
        Self(dir)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

#[test]
fn fresh_only_selects_windows11_and_follows_system_without_a_second_save() {
    let fixture = Fixture::new();
    let native = builtin_skins::document(BuiltinSkinId::Windows11);
    let (store, loaded) = Store::open(fixture.0.clone(), None).unwrap();
    assert!(loaded.writable);
    let first = fs::read(fixture.0.join("settings.json")).unwrap();
    let prefs = &loaded.snapshot.preferences;
    assert_eq!(prefs.custom_skin.as_ref(), Some(&native));
    assert_eq!(prefs.theme_policy(), ThemePolicy::System);
    assert_eq!(prefs.theme_policy().theme(prefs, Some(SystemAppearance::Light), 1).panel, native.light.panel.rgb());
    assert_eq!(prefs.theme_policy().theme(prefs, Some(SystemAppearance::Dark), 2).panel, native.dark.panel.rgb());
    drop(store);
    let (_store, reopened) = Store::open(fixture.0.clone(), None).unwrap();
    assert_eq!(reopened.snapshot.preferences.custom_skin, Some(native));
    assert_eq!(reopened.snapshot.preferences.theme_policy(), ThemePolicy::System);
    assert_eq!(fs::read(fixture.0.join("settings.json")).unwrap(), first);
}

#[test]
fn retained_or_imported_skins_and_fixed_modes_are_not_overridden_on_reopen() {
    let baseline = Preferences::default();
    assert_eq!(builtin_skins::active(&baseline), Some(BuiltinSkinId::Original));
    for mode in [Skin::Light, Skin::Dark] {
        let mut custom = builtin_skins::document(BuiltinSkinId::Windows11);
        custom.name = "Owned import".into(); // never identify imports by name or accent alone
        for selected in [None, Some(builtin_skins::document(BuiltinSkinId::Paper)), Some(custom)] {
            let fixture = Fixture::new();
            let (mut store, loaded) = Store::open(fixture.0.clone(), None).unwrap();
            let mut snapshot = loaded.snapshot;
            snapshot.preferences.custom_skin = selected.clone();
            snapshot.preferences.set_theme_policy(ThemePolicy::Fixed(mode));
            snapshot.revision += 1;
            store.save(&snapshot).unwrap();
            drop(store);
            let before = fs::read(fixture.0.join("settings.json")).unwrap();
            let (_store, loaded) = Store::open(fixture.0.clone(), None).unwrap();
            let p = &loaded.snapshot.preferences;
            assert_eq!(p.custom_skin, selected);
            assert_eq!(p.theme_policy(), ThemePolicy::Fixed(mode));
            for os in [SystemAppearance::Light, SystemAppearance::Dark] {
                assert_eq!(p.theme_policy().theme(p, Some(os), 3).skin, mode);
            }
            assert_eq!(fs::read(fixture.0.join("settings.json")).unwrap(), before);
        }
    }
}
