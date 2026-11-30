//! Generated profile only. No current/legacy user profile is read or changed.
use fm_settings::{Preferences, Store, view_preferences::ThumbnailKind};
use std::{fs, time::{SystemTime, UNIX_EPOCH}};

#[test]
fn r34_new_profile_default_and_explicit_video_opt_out_survive_native_store_restart() {
    let root = std::env::temp_dir().join(format!("fm-r34-thumbnails-{}-{}", std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
    fs::create_dir_all(&root).unwrap();
    let (mut store, loaded) = Store::open(root.clone(), None).unwrap();
    assert!(loaded.writable);
    assert!(loaded.snapshot.preferences.view.thumbnails.videos);
    let mut snapshot = loaded.snapshot;
    snapshot.revision += 1;
    snapshot.preferences.view.thumbnails.set_enabled(ThumbnailKind::Video, false);
    snapshot.preferences.view.show_hidden = false;
    snapshot.preferences.name_size = 16.;
    store.save(&snapshot).unwrap();
    let committed = fs::read(root.join("settings.json")).unwrap();
    let saved: serde_json::Value = serde_json::from_slice(&committed).unwrap();
    assert_eq!(saved["preferences"]["view"]["thumbnails"]["videos"], false);
    drop(store);
    let (_store, restarted) = Store::open(root.clone(), None).unwrap();
    assert!(restarted.writable);
    assert!(!restarted.snapshot.preferences.view.thumbnails.videos);
    assert!(!restarted.snapshot.preferences.view.show_hidden);
    assert_eq!(restarted.snapshot.preferences.name_size, 16.);
    // Loading an existing explicit opt-out never silently rewrites the profile.
    assert_eq!(fs::read(root.join("settings.json")).unwrap(), committed);
    assert!(Preferences::default().view.thumbnails.videos);
    println!("Retained owned thumbnail preferences fixture: {}", root.display());
}
