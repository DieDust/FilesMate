use super::*;
use fm_contracts::*;

struct Fixture(std::path::PathBuf);
impl Fixture {
    fn new() -> Self {
        let p = std::env::temp_dir().join(format!(
            "fm-m11-session-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(p.join("root")).unwrap();
        std::fs::write(p.join("root/a.txt"), b"owned session source").unwrap();
        Self(p)
    }
    fn memory(&self) -> ViewMemory {
        let root = fm_platform_windows::locate(&self.0.join("root")).unwrap();
        let file = fm_platform_windows::locate(&self.0.join("root/a.txt")).unwrap();
        ViewMemory {
            schema: VIEW_MEMORY_SCHEMA,
            root,
            options: ViewOptions::default(),
            query_scope: None,
            selected: vec![file.clone()],
            expanded: vec![],
            parents: vec![],
            primary: Some(file.clone()),
            anchor: Some(file),
            anchor_index: 0,
            fractional_ratio: 0.,
            state: LoadState::Complete,
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let p = self.0.canonicalize().unwrap();
        let temp = std::env::temp_dir().canonicalize().unwrap();
        assert!(
            p.starts_with(&temp)
                && p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("fm-m11-session-")
        );
        let _ = std::fs::remove_dir_all(p);
    }
}
fn tab(memory: &ViewMemory, reference: ViewReference) -> SavedTab {
    SavedTab {
        page_kind: crate::SavedPageKind::Directory,
        pinned: false,
        custom_title: None,
        panes: None,
        directory: memory.root.clone().into(),
        options: memory.options.clone(),
        scope: SearchScope::Directory,
        depth: 1,
        recursive: Some(false),
        sleeping: false,
        view: Some(reference),
        unavailable: None,
        back: vec![],
        forward: vec![],
    }
}

#[test]
fn schema2_original_bytes_and_unknown_fields_are_retained_before_schema3_write() {
    let f = Fixture::new();
    let profile = f.0.join("profile");
    std::fs::create_dir(&profile).unwrap();
    let mut prefs = Preferences::default();
    prefs.navigation.initialized = true;
    prefs.navigation.tabs.push(tab(
        &f.memory(),
        ViewReference {
            key: None,
            notice: None,
        },
    ));
    let mut old =
        serde_json::json!({"schema":2,"revision":19,"preferences":prefs,"future-note":"原件信息"});
    old["preferences"]["navigation"]
        .as_object_mut()
        .unwrap()
        .remove("closed");
    for t in old["preferences"]["navigation"]["tabs"]
        .as_array_mut()
        .unwrap()
    {
        for k in ["view", "back", "forward", "unavailable"] {
            t.as_object_mut().unwrap().remove(k);
        }
    }
    let mut bytes = vec![239, 187, 191];
    bytes.extend(serde_json::to_vec_pretty(&old).unwrap());
    std::fs::write(profile.join("settings.json"), &bytes).unwrap();
    let (mut store, loaded) = Store::open(profile.clone(), None).unwrap();
    assert!(loaded.writable);
    assert_eq!(loaded.snapshot.schema, SCHEMA);
    assert!(
        loaded.snapshot.preferences.navigation.tabs[0]
            .back
            .is_empty()
    );
    assert_eq!(
        std::fs::read(profile.join("schema2-original.json")).unwrap(),
        bytes
    );
    store.save(&loaded.snapshot).unwrap();
    assert_eq!(
        std::fs::read(profile.join("schema2-original.json")).unwrap(),
        bytes
    );
    assert_eq!(
        std::fs::read(f.0.join("root/a.txt")).unwrap(),
        b"owned session source"
    );
}

#[test]
fn immutable_snapshot_dedup_protects_each_pending_lease_and_releases_only_unreferenced_content() {
    let f = Fixture::new();
    let repo = SessionRepository::new(&f.0, true);
    let memory = f.memory();
    let a = repo.save(&memory, 1).unwrap();
    let b = repo.save(&memory, 2).unwrap();
    assert_eq!(a, b);
    assert_eq!(repo.load(&a).unwrap(), memory);
    repo.collect(Default::default()).unwrap();
    repo.release(1);
    repo.collect(Default::default()).unwrap();
    assert_eq!(repo.load(&b).unwrap(), memory);
    repo.release(2);
    repo.collect(Default::default()).unwrap();
    assert!(repo.load(&b).is_err());
    assert_eq!(
        std::fs::read(f.0.join("root/a.txt")).unwrap(),
        b"owned session source"
    );
}

#[test]
fn snapshot_tamper_is_rejected_and_corrupt_or_unknown_files_are_retained() {
    let f = Fixture::new();
    let repo = SessionRepository::new(&f.0, true);
    let reference = repo.save(&f.memory(), 1).unwrap();
    repo.release(1);
    let target =
        f.0.join("sessions-v1")
            .join(format!("{}.json", reference.key.as_ref().unwrap()));
    std::fs::write(&target, b"changed snapshot").unwrap();
    assert!(repo.load(&reference).unwrap_err().contains("校验失败"));
    assert!(repo.collect(Default::default()).is_err());
    assert_eq!(std::fs::read(&target).unwrap(), b"changed snapshot");
    let unknown = f.0.join("sessions-v1/user-owned.txt");
    std::fs::write(&unknown, b"keep unknown file").unwrap();
    assert!(repo.collect(Default::default()).is_err());
    assert_eq!(std::fs::read(&unknown).unwrap(), b"keep unknown file");
}

#[test]
fn schema5_schema6_and_conflicting_originals_protect_rollback_snapshots() {
    let f = Fixture::new();
    let profile = f.0.join("profile");
    let (mut store, mut loaded) = Store::open(profile.clone(), None).unwrap();
    let repo = store.sessions();
    let mut memory = f.memory();
    let mut protected = Vec::new();
    for (index, schema) in [5, 6, 6, 7, 8, 9].into_iter().enumerate() {
        memory.anchor_index = index;
        let lease = index as u64 + 1;
        let reference = repo.save(&memory, lease).unwrap();
        let mut old = loaded.snapshot.clone();
        old.schema = schema;
        old.preferences.navigation.initialized = true;
        old.preferences.navigation.tabs = vec![tab(&memory, reference.clone())];
        let bytes = serde_json::to_vec(&old).unwrap();
        let name = if index == 2 {
            format!("schema6-original-{}.json", sessions::digest(&bytes))
        } else {
            format!("schema{schema}-original.json")
        };
        std::fs::write(profile.join(&name), &bytes).unwrap();
        protected.push((reference, name, bytes));
        repo.release(lease);
    }
    loaded.snapshot.preferences.backup = false;
    for _ in 0..3 {
        loaded.snapshot.revision += 1;
        store.save(&loaded.snapshot).unwrap();
        assert!(store.gc_notice.is_none());
    }
    drop(store);
    let (store, _) = Store::open(profile.clone(), None).unwrap();
    for (reference, name, bytes) in protected {
        assert!(store.sessions().load(&reference).is_ok());
        assert_eq!(std::fs::read(profile.join(name)).unwrap(), bytes);
    }
}

#[test]
fn committed_settings_backup_and_history_references_protect_snapshots() {
    let f = Fixture::new();
    let profile = f.0.join("profile");
    let (mut store, mut loaded) = Store::open(profile.clone(), None).unwrap();
    let repo = store.sessions();
    let mut memory = f.memory();
    let a = repo.save(&memory, 1).unwrap();
    loaded.snapshot.preferences.navigation.initialized = true;
    loaded.snapshot.preferences.navigation.tabs = vec![tab(&memory, a.clone())];
    store.save(&loaded.snapshot).unwrap();
    repo.release(1);
    memory.anchor_index = 5;
    let b = repo.save(&memory, 2).unwrap();
    loaded.snapshot.preferences.navigation.tabs[0].view = Some(b.clone());
    store.save(&loaded.snapshot).unwrap();
    repo.release(2);
    assert!(repo.load(&a).is_ok()); // settings.bak still references the previous content.
    loaded.snapshot.preferences.navigation.tabs[0].back = vec![tab(&memory, a.clone()).point()];
    store.save(&loaded.snapshot).unwrap();
    assert!(repo.load(&a).is_ok()); // live history now references it independently of backup.
    loaded.snapshot.preferences.navigation.tabs[0].back.clear();
    store.save(&loaded.snapshot).unwrap();
    assert!(repo.load(&a).is_ok()); // backup has the just-removed history.
    store.save(&loaded.snapshot).unwrap();
    assert!(repo.load(&a).is_err());
    assert!(repo.load(&b).is_ok());
}

#[test]
fn over_budget_state_is_rejected_without_truncation_or_source_mutation() {
    let f = Fixture::new();
    let repo = SessionRepository::new(&f.0, true);
    let mut memory = f.memory();
    memory.selected = (0..=VIEW_MEMORY_ITEMS)
        .map(|i| LocatedFile {
            id: FileId {
                volume: 1,
                object: i as u64,
            },
            path: memory.root.path.join(format!("item-{i}")),
        })
        .collect();
    assert!(repo.save(&memory, 1).unwrap_err().contains("未截断"));
    assert!(!f.0.join("sessions-v1").exists());
    assert_eq!(
        std::fs::read(f.0.join("root/a.txt")).unwrap(),
        b"owned session source"
    );
}

#[test]
fn unknown_profile_version_blocks_session_writes_and_retains_original_bytes() {
    let f = Fixture::new();
    let profile = f.0.join("profile");
    std::fs::create_dir(&profile).unwrap();
    let bytes = br#"{"schema":99,"revision":1,"preferences":{}}"#;
    std::fs::write(profile.join("settings.json"), bytes).unwrap();
    let (store, loaded) = Store::open(profile.clone(), None).unwrap();
    assert!(!loaded.writable);
    assert!(store.sessions().save(&f.memory(), 1).is_err());
    assert!(!profile.join("sessions-v1").exists());
    assert_eq!(std::fs::read(profile.join("settings.json")).unwrap(), bytes);
}

#[test]
fn m12_schema3_original_main_state_and_independent_search_snapshots_survive_restart() {
    let f = Fixture::new();
    let profile = f.0.join("profile");
    std::fs::create_dir(&profile).unwrap();
    let mut prefs = Preferences::default();
    prefs.navigation.initialized = true;
    prefs.navigation.tabs = vec![tab(
        &f.memory(),
        ViewReference {
            key: None,
            notice: None,
        },
    )];
    let old=serde_json::to_vec_pretty(&serde_json::json!({"schema":3,"revision":12,"preferences":prefs,"unknown-original":"原件保留"})).unwrap();
    std::fs::write(profile.join("settings.json"), &old).unwrap();
    let (mut store, mut loaded) = Store::open(profile.clone(), None).unwrap();
    assert!(loaded.writable);
    assert_eq!(loaded.snapshot.schema, SCHEMA);
    assert_eq!(
        std::fs::read(profile.join("schema3-original.json")).unwrap(),
        old
    );
    let main = loaded.snapshot.preferences.navigation.clone();
    let repo = store.sessions();
    let reference = repo.save(&f.memory(), 11).unwrap();
    loaded.snapshot.preferences.search_navigation.initialized = true;
    loaded.snapshot.preferences.search_navigation.tabs = vec![tab(&f.memory(), reference.clone())];
    store.save(&loaded.snapshot).unwrap();
    repo.release(11);
    store.save(&loaded.snapshot).unwrap();
    assert!(repo.load(&reference).is_ok());
    assert_eq!(loaded.snapshot.preferences.navigation, main);
    drop(store);
    let (mut restarted, loaded2) = Store::open(profile.clone(), None).unwrap();
    assert_eq!(loaded2.snapshot.preferences.navigation, main);
    assert_eq!(
        loaded2.snapshot.preferences.search_navigation.tabs[0].view,
        Some(reference.clone())
    );
    assert!(restarted.sessions().load(&reference).is_ok());
    restarted.save(&loaded2.snapshot).unwrap();
    assert_eq!(
        std::fs::read(profile.join("schema3-original.json")).unwrap(),
        old
    );
    assert_eq!(
        std::fs::read(f.0.join("root/a.txt")).unwrap(),
        b"owned session source"
    );
}

// Exercise Store::save's real collection path, including released leases and
// garbage that must be collected for a known source, but retained when unknown.
fn retained_original_collection_case(schema: u16, known: bool) {
    let f = Fixture::new();
    let profile = f.0.join("profile");
    let (mut store, mut loaded) = Store::open(profile.clone(), None).unwrap();
    assert!(loaded.writable);
    loaded.snapshot.preferences.backup = false;
    let repo = store.sessions();
    let memory = f.memory();
    let reference = repo.save(&memory, 71).unwrap();
    let mut garbage_memory = memory.clone();
    garbage_memory.anchor_index = 11;
    let garbage = repo.save(&garbage_memory, 72).unwrap();
    assert_ne!(reference, garbage);
    let mut old = loaded.snapshot.clone();
    old.schema = schema;
    old.preferences.navigation.initialized = true;
    old.preferences.navigation.tabs = vec![tab(&memory, reference.clone())];
    let bytes = serde_json::to_vec(&old).unwrap();
    let original = profile.join(format!("schema{schema}-original.json"));
    std::fs::write(&original, &bytes).unwrap();
    repo.release(71);
    repo.release(72);
    for _ in 0..2 {
        loaded.snapshot.revision += 1;
        store.save(&loaded.snapshot).unwrap();
        assert_eq!(store.gc_notice.is_none(), known, "schema {schema}: {:?}", store.gc_notice);
        assert_eq!(repo.load(&reference).unwrap(), memory);
        assert_eq!(repo.load(&garbage).is_ok(), !known);
        assert_eq!(std::fs::read(&original).unwrap(), bytes);
    }
    drop(repo);
    drop(store);
    let (mut store, loaded) = Store::open(profile, None).unwrap();
    assert!(loaded.writable);
    store.save(&loaded.snapshot).unwrap();
    assert_eq!(store.gc_notice.is_none(), known);
    assert_eq!(store.sessions().load(&reference).unwrap(), memory);
    assert_eq!(store.sessions().load(&garbage).is_ok(), !known);
    assert_eq!(std::fs::read(&original).unwrap(), bytes);
}

#[test]
fn retained_schema15_original_protects_session_without_pausing_collection() {
    retained_original_collection_case(15, true);
}

#[test]
fn retained_future_original_pauses_collection_and_preserves_all_sessions() {
    retained_original_collection_case(SCHEMA + 1, false);
}
