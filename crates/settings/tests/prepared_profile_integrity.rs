#![cfg(windows)]

use fm_contracts::{LoadState, ViewMemory, ViewOptions, VIEW_MEMORY_SCHEMA};
use fm_settings::{profile_paths, SavedPageKind, SavedTab, SearchScope, Snapshot, Store, ViewReference};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, path::{Path, PathBuf}, process::Command};

// Each test owns an isolated fixture. Leave it in TEMP for failed-test evidence;
// never discover, open, clean up, or migrate a real user profile.
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        use std::sync::atomic::{AtomicU32, Ordering};
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let root = std::env::temp_dir().join(format!(
            // Keep hashed session filenames below legacy Win32 MAX_PATH even
            // when the test runner supplies a nested evidence TEMP directory.
            "fmpi-{}-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join("files")).unwrap();
        fs::write(root.join("files/a.txt"), b"native session fixture").unwrap();
        Self(root)
    }

    fn memory(&self) -> ViewMemory {
        let root = fm_platform_windows::locate(&self.0.join("files")).unwrap();
        let file = fm_platform_windows::locate(&self.0.join("files/a.txt")).unwrap();
        let memory = ViewMemory {
            schema: VIEW_MEMORY_SCHEMA, root, options: ViewOptions::default(),
            query_scope: None, selected: vec![file.clone()], expanded: vec![], parents: vec![],
            primary: Some(file.clone()), anchor: Some(file), anchor_index: 0,
            fractional_ratio: 0.0, state: LoadState::Complete,
        };
        memory.validate().unwrap();
        memory
    }

    fn source(&self) -> (PathBuf, ViewMemory, ViewReference) {
        let source = self.0.join("source");
        let memory = self.memory();
        let (mut store, mut loaded) = Store::open(source.join("settings-v1"), None).unwrap();
        assert!(loaded.writable, "{}", loaded.notice);
        let repo = store.sessions();
        let reference = repo.save(&memory, 1).unwrap();
        loaded.snapshot.preferences.navigation.initialized = true;
        loaded.snapshot.preferences.navigation.tabs = vec![SavedTab {
            page_kind: SavedPageKind::Directory, panes: None,
            pinned: false,
            custom_title: None,
            directory: memory.root.clone().into(), options: memory.options.clone(),
            scope: SearchScope::Directory, depth: 1, recursive: Some(false), sleeping: false,
            view: Some(reference.clone()), unavailable: None, back: vec![], forward: vec![],
        }];
        store.save(&loaded.snapshot).unwrap();
        repo.release(1);
        assert_eq!(repo.load(&reference).unwrap(), memory);
        drop(repo);
        drop(store);
        assert!(source.join("settings-v1/owner.lock").is_file());
        (source, memory, reference)
    }

    fn plan(&self, profile: &Path) -> profile_paths::Plan {
        profile_paths::resolve(&self.0.join("program/App.exe"), &profile_paths::Request {
            mode: profile_paths::RequestedMode::Auto, data_override: Some(profile.to_owned()),
            settings_override: None, local_app_data: Some(self.0.join("local")),
        }).unwrap()
    }

    // This focused admission fixture deliberately has only native settings,
    // sessions and the same minimal review marker used by profile_paths tests.
    fn prepared(&self, source: &Path) -> PathBuf {
        let profile = self.0.join("prepared");
        let settings = profile.join("settings-v1");
        fs::create_dir_all(settings.join("sessions-v1")).unwrap();
        fs::copy(source.join("settings-v1/settings.json"), settings.join("settings.json")).unwrap();
        for entry in fs::read_dir(source.join("settings-v1/sessions-v1")).unwrap() {
            let entry = entry.unwrap();
            fs::copy(entry.path(), settings.join("sessions-v1").join(entry.file_name())).unwrap();
        }
        fs::write(profile.join("migration-report.json"),
            br#"{"schemaVersion":1,"readyForNativeValidation":true}"#).unwrap();
        profile
    }
}

// Include directory entries as well as exact bytes, so read-only assertions
// detect newly created lock/temp/backup files and even empty directories.
fn inventory(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    fn visit(root: &Path, current: &Path, out: &mut BTreeMap<PathBuf, Option<Vec<u8>>>) {
        for entry in fs::read_dir(current).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let metadata = fs::symlink_metadata(&path).unwrap();
            assert!(!metadata.file_type().is_symlink());
            if metadata.is_dir() {
                out.insert(path.strip_prefix(root).unwrap().to_owned(), None);
                visit(root, &path, out);
            } else {
                out.insert(path.strip_prefix(root).unwrap().to_owned(), Some(fs::read(path).unwrap()));
            }
        }
    }
    let mut out = BTreeMap::new();
    visit(root, root, &mut out);
    out
}

#[test]
fn prepared_missing_referenced_session_is_rejected_without_writes() {
    let f = Fixture::new();
    let (source, _, reference) = f.source();
    let source_before = inventory(&source);
    let profile = f.prepared(&source);
    let session = profile.join("settings-v1/sessions-v1").join(format!("{}.json", reference.key.unwrap()));
    // Keep the bytes as fixture evidence, but remove the referenced filename.
    fs::rename(&session, f.0.join("missing-session-original.json")).unwrap();
    let before = inventory(&profile);
    assert!(f.plan(&profile).admit_startup(None).is_err(), "Missing session must fail before Store::open");
    assert_eq!(inventory(&profile), before);
    assert!(!profile.join("settings-v1/owner.lock").exists());
    assert_eq!(inventory(&source), source_before);
}

#[test]
fn prepared_missing_search_session_is_rejected_without_writes() {
    let f = Fixture::new();
    let (source, _, reference) = f.source();
    let source_before = inventory(&source);
    let profile = f.prepared(&source);
    let settings = profile.join("settings-v1/settings.json");
    let mut snapshot: Snapshot = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
    snapshot.preferences.search_navigation = snapshot.preferences.navigation.clone();
    snapshot.preferences.navigation = Default::default();
    snapshot.preferences.validate().unwrap();
    fs::write(&settings, serde_json::to_vec(&snapshot).unwrap()).unwrap();
    let session = profile.join("settings-v1/sessions-v1").join(format!("{}.json", reference.key.unwrap()));
    fs::rename(session, f.0.join("missing-search-session-original.json")).unwrap();
    let before = inventory(&profile);
    assert!(f.plan(&profile).admit_startup(None).is_err(), "Search navigation references also require native validation");
    assert_eq!(inventory(&profile), before);
    assert!(!profile.join("settings-v1/owner.lock").exists());
    assert_eq!(inventory(&source), source_before);
}

#[test]
fn prepared_hash_valid_but_semantically_invalid_session_is_rejected_without_writes() {
    let f = Fixture::new();
    let (source, mut memory, _) = f.source();
    let source_before = inventory(&source);
    let profile = f.prepared(&source);
    memory.fractional_ratio = 2.0;
    assert!(memory.validate().is_err());
    let bytes = serde_json::to_vec(&memory).unwrap();
    let key = format!("{:x}", Sha256::digest(&bytes));
    let session = profile.join("settings-v1/sessions-v1").join(format!("{key}.json"));
    fs::write(&session, &bytes).unwrap();
    let settings = profile.join("settings-v1/settings.json");
    let mut snapshot: Snapshot = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
    snapshot.preferences.navigation.tabs[0].view = Some(ViewReference { key: Some(key.clone()), notice: None });
    snapshot.preferences.validate().unwrap();
    fs::write(&settings, serde_json::to_vec(&snapshot).unwrap()).unwrap();
    assert_eq!(format!("{:x}", Sha256::digest(fs::read(session).unwrap())), key);
    let before = inventory(&profile);
    assert!(f.plan(&profile).admit_startup(None).is_err(), "A valid content hash is not ViewMemory validation");
    assert_eq!(inventory(&profile), before);
    assert!(!profile.join("settings-v1/owner.lock").exists());
    assert_eq!(inventory(&source), source_before);
}

#[test]
fn prepared_valid_native_session_admission_is_read_only() {
    let f = Fixture::new();
    let (source, _, _) = f.source();
    let source_before = inventory(&source);
    let profile = f.prepared(&source);
    let before = inventory(&profile);
    f.plan(&profile).admit_startup(None).unwrap();
    assert_eq!(inventory(&profile), before);
    assert!(!profile.join("settings-v1/owner.lock").exists());
    assert_eq!(inventory(&source), source_before);
}

fn cold_copy(request_path: &Path, request: &serde_json::Value) -> serde_json::Value {
    fs::write(request_path, serde_json::to_vec_pretty(request).unwrap()).unwrap();
    let tool = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tools/profile_migration/cold_copy.py");
    let output = Command::new("python").arg(tool).arg(request_path).output().unwrap();
    assert!(output.status.success(), "cold_copy failed: {}\n{}",
        String::from_utf8_lossy(&output.stderr), String::from_utf8_lossy(&output.stdout));
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn cold_copy_roundtrips_real_native_session_and_retains_only_closed_owner_lock() {
    let f = Fixture::new();
    let (source, memory, reference) = f.source();
    let source_before = inventory(&source);
    let preview = f.0.join("preview");
    let mut request = serde_json::json!({
        "schemaVersion": 1, "source": source, "destination": preview, "sourceIsColdCopy": true,
    });
    let report = cold_copy(&f.0.join("preview-request.json"), &request);
    assert_eq!(inventory(&source), source_before);
    assert_eq!(report["readyForNativeValidation"], false, "Closed owner.lock must require retained-only review");
    assert!(!preview.join("settings-v1/owner.lock").exists());
    let mut review = report["reviewBinding"].clone();
    assert!(review["sourceFingerprint"].is_string());
    assert!(review["candidateSettingsSha256"].is_string());
    assert!(review["mappingSha256"].is_string());
    review["acknowledgeRetainedOnly"] = serde_json::json!(true);
    let prepared = f.0.join("reviewed");
    request["destination"] = serde_json::json!(prepared);
    request["review"] = review;
    let reviewed = cold_copy(&f.0.join("reviewed-request.json"), &request);
    assert_eq!(reviewed["readyForNativeValidation"], true);
    assert_eq!(reviewed["reviewAccepted"], true);
    assert_eq!(reviewed["liveUpgradeReady"], false);
    assert_eq!(reviewed["productHealthVerified"], false);
    assert_eq!(inventory(&source), source_before);
    assert_eq!(inventory(&prepared.join("retained-profile")), source_before);
    let before = inventory(&prepared);
    f.plan(&prepared).admit_startup(None).unwrap();
    assert_eq!(inventory(&prepared), before);
    assert!(!prepared.join("settings-v1/owner.lock").exists());
    let (store, loaded) = Store::open(prepared.join("settings-v1"), None).unwrap();
    assert!(loaded.writable, "{}", loaded.notice);
    let restored = loaded.snapshot.preferences.navigation.tabs[0].view.as_ref().unwrap();
    assert_eq!(restored, &reference);
    assert_eq!(store.sessions().load(restored).unwrap(), memory);
    drop(store);
    assert_eq!(inventory(&source), source_before);
    assert_eq!(inventory(&prepared.join("retained-profile")), source_before);
    assert_eq!(fs::read(f.0.join("files/a.txt")).unwrap(), b"native session fixture");
}
