use fm_settings::{SCHEMA, Snapshot};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

#[cfg(windows)]
#[test]
fn python_generated_cold_copies_roundtrip_through_native_admission_and_store() {
    let root = std::env::temp_dir().join(format!(
        "fm-native-migration-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&root).unwrap();
    let tools = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tools/profile_migration");
    let result = Command::new("python")
        .arg(tools.join("native_fixture_cases.py"))
        .arg(&root)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let evidence: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("native-validation-cases.json")).unwrap())
            .unwrap();
    for case in evidence["cases"].as_array().unwrap() {
        let kind = case["kind"].as_str().unwrap();
        let profile = Path::new(case["profile"].as_str().unwrap());
        let settings = profile.join("settings-v1");
        let active = settings.join("settings.json");
        let before = fs::read(&active).unwrap();
        let plan = fm_settings::profile_paths::resolve(
            &root.join("program/App.exe"),
            &fm_settings::profile_paths::Request {
                mode: fm_settings::profile_paths::RequestedMode::Auto,
                data_override: Some(profile.to_owned()),
                settings_override: None,
                local_app_data: Some(root.join("fake-local")),
            },
        )
        .unwrap();
        if kind == "legacy-unreviewed" || kind == "native-invalid" {
            assert!(plan.admit_startup(None).is_err(), "{kind}");
            assert_eq!(fs::read(&active).unwrap(), before);
            assert!(!settings.join("owner.lock").exists());
        } else {
            plan.admit_startup(None).unwrap();
            let (mut store, loaded) = fm_settings::Store::open(settings.clone(), None).unwrap();
            assert!(loaded.writable, "{kind}: {}", loaded.notice);
            loaded.snapshot.preferences.validate().unwrap();
            if kind == "legacy-reviewed" {
                assert_eq!(loaded.snapshot.preferences.font, "Fixture Font");
                assert_eq!(loaded.snapshot.preferences.navigation.active, 1);
                assert_eq!(loaded.snapshot.preferences.navigation.tabs.len(), 3);
                assert!(
                    loaded
                        .snapshot
                        .preferences
                        .navigation
                        .tabs
                        .iter()
                        .all(|tab| tab.directory.id.is_none() && tab.unavailable.is_some())
                );
                assert!(
                    loaded
                        .snapshot
                        .preferences
                        .extensions
                        .contains_key("legacy_retained")
                );
            } else {
                assert_eq!(
                    loaded.snapshot.preferences.extensions["opaque_future"]["keep"],
                    serde_json::json!([1, 2, 3])
                );
                assert_eq!(
                    fs::read(profile.join("retained-profile/settings-v1/settings.json")).unwrap(),
                    before
                );
            }
            let mut edited = loaded.snapshot.clone();
            edited.revision += 1;
            edited.preferences.name_size = 16.;
            store.save(&edited).unwrap();
            drop(store);
            let modified = fs::read(&active).unwrap();
            let result = Command::new("python")
                .arg(tools.join("cold_copy.py"))
                .arg(case["request"].as_str().unwrap())
                .arg(profile.parent().unwrap().join("rerun-result.json"))
                .output()
                .unwrap();
            assert!(
                !result.status.success(),
                "Rerun must refuse a user-edited active profile"
            );
            assert_eq!(fs::read(&active).unwrap(), modified);
            let (store, reopened) = fm_settings::Store::open(settings.clone(), None).unwrap();
            assert!(reopened.writable);
            assert_eq!(reopened.snapshot.preferences.name_size, 16.);
            drop(store);
        }
        let report: serde_json::Value =
            serde_json::from_slice(&fs::read(profile.join("migration-report.json")).unwrap())
                .unwrap();
        assert_eq!(report["liveUpgradeReady"], false);
        assert_eq!(report["productHealthVerified"], false);
        let source = Path::new(case["source"].as_str().unwrap());
        for item in case["inventory"].as_array().unwrap() {
            let bytes = fs::read(source.join(item["path"].as_str().unwrap())).unwrap();
            assert_eq!(
                format!("{:x}", Sha256::digest(&bytes)),
                item["sha256"].as_str().unwrap()
            );
            assert_eq!(
                fs::read(
                    profile
                        .join("retained-profile")
                        .join(item["path"].as_str().unwrap())
                )
                .unwrap(),
                bytes
            );
        }
    }
}

#[test]
fn legacy_session_seed_keeps_paths_order_and_selected_tab_without_fabricating_file_ids() {
    let seed = serde_json::json!({
        "schema": SCHEMA, "revision": 1,
        "preferences": {
            "skin": "Dark", "theme_policy": {"Fixed": "Dark"}, "font": "Fixture Font", "name_size": 14,
            "legacy_retained": {"relative_root": "retained-profile", "future": {"keep": true}},
            "navigation": {"initialized": true, "active": 1, "tabs": [
                {"directory":{"path":"C:\\fixture-a","id":null},
                 "options":{"show_hidden":true,"sort":"Name","descending":false,"filter":"","query":null,"query_offset":0},
                 "scope":"Directory","depth":1,"unavailable":"Legacy identity not verified"},
                {"directory":{"path":"D:\\fixture-b","id":null},
                 "options":{"show_hidden":true,"sort":"Name","descending":false,"filter":"","query":null,"query_offset":0},
                 "scope":"Directory","depth":1,"unavailable":"Legacy identity not verified"}
            ]}
        }
    });
    let snapshot: Snapshot = serde_json::from_value(seed).unwrap();
    snapshot.preferences.validate().unwrap();
    assert_eq!(snapshot.preferences.navigation.active, 1);
    assert_eq!(snapshot.preferences.navigation.tabs.len(), 2);
    assert!(
        snapshot
            .preferences
            .navigation
            .tabs
            .iter()
            .all(|tab| tab.directory.id.is_none() && tab.unavailable.is_some())
    );
    let restored: Snapshot =
        serde_json::from_slice(&serde_json::to_vec(&snapshot).unwrap()).unwrap();
    assert_eq!(
        restored.preferences.extensions["legacy_retained"]["future"]["keep"],
        true
    );
}

#[cfg(windows)]
#[test]
fn preserved_unpaired_utf16_session_path_remains_an_unverified_root() {
    let seed = serde_json::json!({"schema":SCHEMA,"revision":1,"preferences":{"navigation":{
        "initialized":true,"active":0,"tabs":[{
            "directory":{"path":{"utf16":[67,58,92,120,55296]},"id":null},
            "options":{"sort":"Name","descending":false,"filter":"","query":null,"query_offset":0},
            "scope":"Directory","depth":1,"unavailable":"Legacy identity not verified"
        }]
    }}});
    let snapshot: Snapshot = serde_json::from_value(seed).unwrap();
    snapshot.preferences.validate().unwrap();
    assert!(
        snapshot.preferences.navigation.tabs[0]
            .directory
            .id
            .is_none()
    );
}
