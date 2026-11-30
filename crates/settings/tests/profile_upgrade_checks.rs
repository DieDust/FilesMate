#![cfg(windows)]
use fm_settings::upgrade_checks::{FIXTURE_MARKER, FixtureScope, STOP_GATE};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

fn fixture() -> (PathBuf, String) {
    let root = std::env::temp_dir().join(format!(
        "fm-upgrade-check-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&root).unwrap();
    let nonce = format!("{:x}", Sha256::digest(root.to_string_lossy().as_bytes()));
    fs::write(
        root.join(FIXTURE_MARKER),
        serde_json::to_vec(
            &serde_json::json!({"schemaVersion":1,"fixtureOnly":true,"nonce":nonce}),
        )
        .unwrap(),
    )
    .unwrap();
    fs::write(root.join(STOP_GATE), []).unwrap();
    (root, nonce)
}
fn native(root: &Path, view: Option<&str>) -> PathBuf {
    let directory = root.join("prepared/settings-v1");
    fs::create_dir_all(&directory).unwrap();
    let mut preferences = serde_json::json!({"font":"Fixture Font","opaque_fixture":{"keep":true}});
    if let Some(key) = view {
        preferences["navigation"] = serde_json::json!({"initialized":true,"active":0,"tabs":[{
            "directory":{"path":"C:\\synthetic-unverified","id":null},"options":{"sort":"Name","descending":false,"filter":"","query":null,"query_offset":0},
            "scope":"Directory","depth":1,"unavailable":"Fixture path not rebound","view":{"key":key}
        }]});
    }
    fs::write(
        directory.join("settings.json"),
        serde_json::to_vec(
            &serde_json::json!({"schema":fm_settings::SCHEMA,"revision":4,"preferences":preferences}),
        )
        .unwrap(),
    )
    .unwrap();
    directory
}
#[test]
fn fixture_boundary_rejects_live_wrong_nonce_and_missing_gate_without_initializing() {
    let (root, nonce) = fixture();
    assert!(FixtureScope::open(root.clone(), &nonce, false).is_err());
    assert!(FixtureScope::open(root.clone(), &"0".repeat(64), true).is_err());
    let fresh = root.join("not-created");
    assert!(FixtureScope::open(fresh.clone(), &nonce, true).is_err());
    assert!(!fresh.exists());
    fs::rename(root.join(STOP_GATE), root.join("original-gate")).unwrap();
    let scope = FixtureScope::open(root.clone(), &nonce, true).unwrap();
    assert!(scope.try_upgrade().is_err());
    assert!(!root.join(STOP_GATE).exists());
}
#[test]
fn gate_waits_for_all_participants_and_blocks_new_starts_until_released() {
    let (root, nonce) = fixture();
    let scope = FixtureScope::open(root, &nonce, true).unwrap();
    let first = scope.try_runtime().unwrap();
    let second = scope.try_runtime().unwrap();
    assert!(scope.try_upgrade().is_err());
    drop(first);
    assert!(scope.try_upgrade().is_err());
    drop(second);
    let upgrade = scope.try_upgrade().unwrap();
    assert!(scope.try_runtime().is_err());
    assert!(scope.try_upgrade().is_err());
    drop(upgrade);
    assert!(scope.try_runtime().is_ok());
}
#[test]
#[ignore = "Executed explicitly by the cross-process parent test, only with an owned fixture root"]
fn fixture_child_runtime_holder() {
    let Some(root) = std::env::var_os("FM_UPGRADE_CHILD_ROOT") else {
        return;
    };
    let root = PathBuf::from(root);
    let nonce = std::env::var("FM_UPGRADE_CHILD_NONCE").unwrap();
    let scope = FixtureScope::open(root.clone(), &nonce, true).unwrap();
    if std::env::var_os("FM_UPGRADE_CHILD_EXPECT_BLOCK").is_some() {
        assert!(scope.try_runtime().is_err());
        fs::write(root.join("child-blocked"), b"blocked").unwrap();
        return;
    }
    let _permit = scope.try_runtime().unwrap();
    fs::write(root.join("child-ready"), b"ready").unwrap();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).unwrap();
}
#[test]
fn cooperative_gate_drains_an_owned_process_and_refuses_its_restart() {
    let (root, nonce) = fixture();
    let scope = FixtureScope::open(root.clone(), &nonce, true).unwrap();
    let child = |blocked: bool| {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--ignored",
                "--exact",
                "fixture_child_runtime_holder",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("FM_UPGRADE_CHILD_ROOT", &root)
            .env("FM_UPGRADE_CHILD_NONCE", &nonce)
            .stdin(Stdio::piped())
            .stdout(
                fs::File::create(root.join(if blocked {
                    "child-blocked.log"
                } else {
                    "child-runtime.log"
                }))
                .unwrap(),
            )
            .stderr(Stdio::inherit());
        if blocked {
            command.env("FM_UPGRADE_CHILD_EXPECT_BLOCK", "1");
        }
        command.spawn().unwrap()
    };
    let mut runtime = child(false);
    let end = Instant::now() + Duration::from_secs(5);
    while !root.join("child-ready").exists() && Instant::now() < end {
        if runtime.try_wait().unwrap().is_some() {
            panic!("Owned fixture child exited before readiness")
        };
        std::thread::sleep(Duration::from_millis(20));
    }
    let ready = root.join("child-ready").exists();
    let excluded = scope.try_upgrade().is_err();
    runtime
        .stdin
        .take()
        .unwrap()
        .write_all(b"release\n")
        .unwrap();
    let status = runtime.wait().unwrap();
    assert!(ready && excluded && status.success());
    let upgrade = scope.try_upgrade().unwrap();
    let status = child(true).wait().unwrap();
    assert!(status.success() && root.join("child-blocked").exists());
    drop(upgrade);
    assert!(scope.try_runtime().is_ok());
}
#[test]
fn native_health_retains_bytes_and_holds_settings_against_writes() {
    let (root, nonce) = fixture();
    let directory = native(&root, None);
    let path = directory.join("settings.json");
    let before = fs::read(&path).unwrap();
    let scope = FixtureScope::open(root.clone(), &nonce, true).unwrap();
    let upgrade = scope.try_upgrade().unwrap();
    let checked = upgrade
        .inspect_native(Path::new("prepared/settings-v1"))
        .unwrap();
    assert_eq!(
        checked.evidence().settings_sha256,
        format!("{:x}", Sha256::digest(&before))
    );
    assert_eq!(checked.evidence().revision, 4);
    assert!(
        !checked.evidence().live_upgrade_ready && !checked.evidence().product_startup_integrated
    );
    assert!(fs::OpenOptions::new().write(true).open(&path).is_err());
    assert!(fs::rename(&directory, directory.with_file_name("moved-settings")).is_err());
    assert_eq!(fs::read(&path).unwrap(), before);
    assert!(!directory.join("owner.lock").exists());
    drop(checked);
    assert!(fs::OpenOptions::new().write(true).open(&path).is_ok());
    assert_eq!(fs::read(&path).unwrap(), before);
}
#[test]
fn active_store_is_rejected_and_a_closed_owner_lock_is_reserved_readonly() {
    let (root, nonce) = fixture();
    let directory = native(&root, None);
    let before = fs::read(directory.join("settings.json")).unwrap();
    let (store, loaded) = fm_settings::Store::open(directory.clone(), None).unwrap();
    assert!(loaded.writable);
    let scope = FixtureScope::open(root, &nonce, true).unwrap();
    let upgrade = scope.try_upgrade().unwrap();
    assert!(
        upgrade
            .inspect_native(Path::new("prepared/settings-v1"))
            .is_err()
    );
    drop(store);
    let checked = upgrade
        .inspect_native(Path::new("prepared/settings-v1"))
        .unwrap();
    assert!(checked.evidence().store_owner_lock_reserved);
    // Existing Store refuses a held owner lock before it can load the profile.
    assert!(fm_settings::Store::open(directory.clone(), None).is_err());
    assert_eq!(fs::read(directory.join("settings.json")).unwrap(), before);
    drop(checked);
    let (store, loaded) = fm_settings::Store::open(directory, None).unwrap();
    assert!(loaded.writable);
    drop(store);
}
#[test]
fn missing_invalid_and_hardlinked_native_outputs_are_refused_without_defaults() {
    let (root, nonce) = fixture();
    let directory = native(&root, None);
    let scope = FixtureScope::open(root.clone(), &nonce, true).unwrap();
    let upgrade = scope.try_upgrade().unwrap();
    assert!(upgrade.inspect_native(Path::new("../outside")).is_err());
    assert!(upgrade.inspect_native(&root).is_err());
    let path = directory.join("settings.json");
    let before = fs::read(&path).unwrap();
    fs::write(
        &path,
        serde_json::to_vec(&serde_json::json!({
            "schema": fm_settings::SCHEMA, "revision": 1,
            "preferences": {"name_size": 200}
        })).unwrap(),
    )
    .unwrap();
    assert!(
        upgrade
            .inspect_native(Path::new("prepared/settings-v1"))
            .is_err()
    );
    fs::write(&path, &before).unwrap();
    fs::hard_link(&path, root.join("same-file-alias.json")).unwrap();
    assert!(
        upgrade
            .inspect_native(Path::new("prepared/settings-v1"))
            .is_err()
    );
    assert_eq!(fs::read(&path).unwrap(), before);
    assert!(!directory.join("owner.lock").exists());
    assert!(
        upgrade
            .inspect_native(Path::new("missing-profile"))
            .is_err()
    );
    assert!(!root.join("missing-profile").exists());
}
#[test]
fn old_schema_is_rejected_without_conversion_or_writes() {
    let (root, nonce) = fixture();
    let directory = native(&root, None);
    let path = directory.join("settings.json");
    let mut old: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert!(fm_settings::SCHEMA > 1);
    old["schema"] = serde_json::json!(fm_settings::SCHEMA - 1);
    let before = serde_json::to_vec(&old).unwrap();
    fs::write(&path, &before).unwrap();
    let scope = FixtureScope::open(root, &nonce, true).unwrap();
    let upgrade = scope.try_upgrade().unwrap();
    let error = match upgrade.inspect_native(Path::new("prepared/settings-v1")) {
        Ok(_) => panic!("Health inspection must not convert old schema output"),
        Err(error) => error,
    };
    assert_eq!(error, "Health inspection requires current native output; no schema conversion performed");
    assert_eq!(fs::read(&path).unwrap(), before);
    let entries: Vec<_> = fs::read_dir(&directory).unwrap()
        .map(|entry| entry.unwrap().file_name()).collect();
    assert_eq!(entries, vec![std::ffi::OsString::from("settings.json")]);
}

#[test]
fn missing_and_tampered_referenced_sessions_are_rejected() {
    let (root, nonce) = fixture();
    let key = "a".repeat(64);
    let directory = native(&root, Some(&key));
    let scope = FixtureScope::open(root.clone(), &nonce, true).unwrap();
    let upgrade = scope.try_upgrade().unwrap();
    assert!(
        upgrade
            .inspect_native(Path::new("prepared/settings-v1"))
            .is_err()
    );
    fs::create_dir(directory.join("sessions-v1")).unwrap();
    let path = directory.join("sessions-v1").join(format!("{key}.json"));
    fs::write(&path, b"synthetic tamper").unwrap();
    assert!(
        upgrade
            .inspect_native(Path::new("prepared/settings-v1"))
            .is_err()
    );
    assert_eq!(fs::read(&path).unwrap(), b"synthetic tamper");
    assert!(!directory.join("owner.lock").exists());
}
#[test]
fn valid_session_bytes_are_leased_and_mismatched_root_binding_is_rejected() {
    let (root, nonce) = fixture();
    let located = fm_platform_windows::locate(&root).unwrap();
    let memory = fm_contracts::ViewMemory {
        schema: fm_contracts::VIEW_MEMORY_SCHEMA,
        root: located.clone(),
        options: fm_contracts::ViewOptions::default(),
        query_scope: None,
        selected: vec![],
        expanded: vec![],
        parents: vec![],
        primary: None,
        anchor: None,
        anchor_index: 0,
        fractional_ratio: 0.,
        state: fm_contracts::LoadState::Complete,
    };
    let bytes = serde_json::to_vec(&memory).unwrap();
    let key = format!("{:x}", Sha256::digest(&bytes));
    let directory = native(&root, Some(&key));
    let views = directory.join("sessions-v1");
    fs::create_dir(&views).unwrap();
    let path = views.join(format!("{key}.json"));
    fs::write(&path, &bytes).unwrap();
    let scope = FixtureScope::open(root, &nonce, true).unwrap();
    let upgrade = scope.try_upgrade().unwrap();
    assert!(
        upgrade
            .inspect_native(Path::new("prepared/settings-v1"))
            .is_err()
    );
    let settings_path = directory.join("settings.json");
    let mut settings: serde_json::Value =
        serde_json::from_slice(&fs::read(&settings_path).unwrap()).unwrap();
    settings["preferences"]["navigation"]["tabs"][0]["directory"] =
        serde_json::json!({"path":located.path,"id":located.id});
    fs::write(&settings_path, serde_json::to_vec(&settings).unwrap()).unwrap();
    let checked = upgrade
        .inspect_native(Path::new("prepared/settings-v1"))
        .unwrap();
    assert_eq!(checked.evidence().checked_views, vec![key]);
    assert!(!checked.evidence().saved_identities_rebound);
    assert!(fs::OpenOptions::new().write(true).open(&path).is_err());
    assert_eq!(fs::read(&path).unwrap(), bytes);
    drop(checked);
    assert!(fs::OpenOptions::new().write(true).open(&path).is_ok());
}
