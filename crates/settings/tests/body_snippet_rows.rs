use fm_settings::{Snapshot, Store};
use fm_settings::search_preferences::GlobalSearchMode;
use serde_json::{json, Value};
use std::{fs, path::PathBuf, time::{SystemTime, UNIX_EPOCH}};

fn profile(case: &str) -> PathBuf {
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    std::env::temp_dir().join(format!("fm-body-lines-{case}-{}-{stamp}", std::process::id()))
}

#[test]
fn new_default_and_saved_limits_survive_store_reopen() {
    let path = profile("store");
    let (mut store, loaded) = Store::open(path.clone(), None).unwrap();
    assert!(loaded.writable);
    let mut next: Snapshot = loaded.snapshot;
    assert_eq!(next.preferences.search.body_line_limit(), 3);
    for invalid in [0, 11] {
        next.preferences.search.body_snippet_lines = invalid;
        assert!(next.preferences.search.validate().is_err());
    }
    for limit in [1, 10, 3] {
        next.preferences.search.body_snippet_lines = limit;
        next.revision += 1;
        store.save(&next).unwrap();
        drop(store);
        let (reopened, loaded) = Store::open(path.clone(), None).unwrap();
        assert!(loaded.writable);
        assert_eq!(loaded.snapshot.preferences.search.body_line_limit(), usize::from(limit));
        store = reopened;
        next = loaded.snapshot;
    }
}

#[test]
fn legacy_off_becomes_three_and_enabled_limits_are_preserved() {
    for (flag, stored, expected) in [(Some(false), 10, 3), (Some(false), 1, 3),
                                     (Some(true), 1, 1), (Some(true), 10, 10), (None, 7, 7)] {
        let path = profile("legacy");
        let (store, initial) = Store::open(path.clone(), None).unwrap();
        drop(store);
        let mut wire = serde_json::to_value(initial.snapshot).unwrap();
        let search = wire["preferences"]["search"].as_object_mut().unwrap();
        search.insert("body_snippet_lines".into(), json!(stored));
        search.insert("global_mode".into(), json!("both"));
        match flag {
            Some(v) => { search.insert("show_body_snippets".into(), json!(v)); }
            None => { search.remove("show_body_snippets"); }
        }
        let file = path.join("settings.json");
        let original = serde_json::to_vec(&wire).unwrap();
        fs::write(&file, &original).unwrap();
        let (mut store, loaded) = Store::open(path.clone(), None).unwrap();
        assert!(loaded.writable);
        let mut snapshot = loaded.snapshot;
        assert_eq!(snapshot.preferences.search.body_line_limit(), expected);
        assert_eq!(snapshot.preferences.search.global_mode, GlobalSearchMode::Both);
        assert_eq!(fs::read(&file).unwrap(), original);
        snapshot.revision += 1;
        store.save(&snapshot).unwrap();
        drop(store);
        let saved: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        assert_eq!(saved["preferences"]["search"]["show_body_snippets"], true);
        assert_eq!(saved["preferences"]["search"]["body_snippet_lines"], json!(expected));
        let (_, again) = Store::open(path, None).unwrap();
        assert_eq!(again.snapshot.preferences.search.body_line_limit(), expected);
    }
}
