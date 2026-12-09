use super::*;
use crate::profile_compat::{Bookmark, Origin, Repository, State};
use crate::tag_metadata;
use fm_contracts::Cancel;
use fm_settings::bookmarks::{Command, Surface};

const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const C: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
const R: &str = "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
fn plan(data: &Path) -> Plan {
    profile_paths::resolve(&data.join("dummy.exe"), &Request {
        mode: RequestedMode::Auto, data_override: Some(data.to_owned()),
        settings_override: None, local_app_data: None,
    }).unwrap()
}
fn seed(plan: &Plan, store: &mut Store, loaded: &Loaded, targets: &[Witness; 4]) -> Result<()> {
    let mut tags = tag_metadata::Store::open(&plan.data_directory)?;
    let rev = tags.revision()?;
    tags.create("Imported", 0x334455, rev, &Cancel::default())?;
    drop(tags);
    let node = |id: &str, title: &str, parent: Option<&str>, ordinal, file: Option<&Witness>| Bookmark {
        legacy_id: id.into(), label: title.into(), parent: parent.map(str::to_owned),
        ordinal, is_directory: true, path: file.map(|w| w.file.path.clone()),
        binding: file.cloned(), source: serde_json::json!({"fixture": true}), extensions: Default::default(),
    };
    let mut next = loaded.snapshot.clone();
    let state = State {
        schema: 1, origin: Origin { snapshot_sha256: R.into(), catalog_sha256: None, metadata_sha256: None },
        revision: 1, bar_visible: next.preferences.bookmark_bar_visible, visibility_source: "user".into(),
        collapsed_groups: vec![], bookmarks: vec![
            node("g-a", "Same group", None, 0, None),
            node("a2", "Same destination label", Some("g-a"), 2, Some(&targets[1])),
            node("a1", "Same destination label", Some("g-a"), 1, Some(&targets[0])),
            node("g-b", "Same group", None, 3, None),
            node("b2", "Same destination label", Some("g-b"), 5, Some(&targets[3])),
            node("b1", "Same destination label", Some("g-b"), 4, Some(&targets[2])),
        ],
        legacy_tag_catalog: vec![], pending_tags: vec![], extensions: Default::default(),
    };
    let prepared = Repository::new(plan.data_directory.clone())?.prepare_import(&state, &next.preferences)?;
    next.preferences = prepared.apply_to(&next.preferences)?;
    next.revision += 1;
    store.save(&next)
}
#[test]
fn detached_wayfinding_commit_survives_marker_failure_and_rejects_stale_native_base() {
    let mut parent = std::env::temp_dir();
    // Existing compatibility lease rejects verbatim/device syntax, not ordinary local paths.
    let us = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    parent.push(format!("fm-owned-r9-stage-{}-{us}", std::process::id()));
    fs::create_dir(&parent).unwrap();
    let base = plan(&parent.join("kept-native"));
    fs::create_dir(&base.data_directory).unwrap();
    let witness = |name: &str| -> Witness {
        let path = parent.join(name);
        fs::create_dir(&path).unwrap();
        let located = fm_platform_windows::locate(&path).unwrap();
        IdentityLease::capture(&located).unwrap().captured().clone()
    };
    let bar = witness("native-bar");
    let pin = witness("native-pin");
    let groups = [witness("same-a1"), witness("same-a2"), witness("same-b1"), witness("same-b2")];
    let (mut keep, loaded) = Store::open(base.settings_directory.clone(), None).unwrap();
    let mut snapshot = loaded.snapshot;
    snapshot.revision += 1;
    snapshot.preferences.bookmark_bar_visible = false;
    for (surface, item, label) in [(Surface::Bar, &bar, "Current bookmark"), (Surface::Sidebar, &pin, "Current pin")] {
        snapshot.preferences.reference_command(surface, Command::Add { directory: item.file.clone(), label: label.into() }).unwrap();
    }
    keep.save(&snapshot).unwrap();
    let mut tags = tag_metadata::Store::open(&base.data_directory).unwrap();
    tags.create("Native", 0x112233, tags.revision().unwrap(), &Cancel::default()).unwrap();
    drop(tags);
    assert!(review_native_baseline(&base).is_err()); // authoritative current writer owns lock
    drop(keep);

    let reviewed = review_native_baseline(&base).unwrap();
    let settings_file = base.settings_directory.join("settings.json");
    let db_file = base.data_directory.join("metadata-v1/tags.sqlite3");
    let before = (fs::read(&settings_file).unwrap(), fs::read(&db_file).unwrap());

    let fail = stage_explicit_import(&parent, A, R, R, Some((&base, &reviewed)), &groups,
        |plan, store, loaded| {
            assert!(plan.admit_startup(None).is_err());
            seed(plan, store, loaded, &groups)?;
            // Real Windows lease blocks replacing the final readiness marker.
            fm_platform_windows::source_lease(&plan.data_directory.join(import_gate::REPORT), false).map_err(error)
        });
    assert!(fail.is_err());
    let interrupted = plan(&import_gate::slot(&parent, A, R).unwrap());
    assert_eq!(attempt_status(&parent, A, R).unwrap(), Status::Interrupted);
    assert!(interrupted.admit_startup(None).is_err());
    assert!(tag_metadata::Store::open_existing(&interrupted.data_directory).unwrap().snapshot().unwrap().tags.iter().any(|t| t.name == "Imported"));
    assert!(stage_explicit_import(&parent, A, R, R, Some((&base, &reviewed)), &groups,
        |_, _, _| -> Result<()> { panic!("interrupted slot reused") }).is_err());
    assert_eq!((fs::read(&settings_file).unwrap(), fs::read(&db_file).unwrap()), before);

    let (ready, ()) = stage_explicit_import(&parent, B, R, R, Some((&base, &reviewed)),
        &groups, |plan, store, loaded| seed(plan, store, loaded, &groups)).unwrap();
    assert_eq!(attempt_status(&parent, B, R).unwrap(), Status::Ready);
    assert!(stage_explicit_import(&parent, B, R, R, Some((&base, &reviewed)), &groups,
        |_, _, _| -> Result<()> { panic!("committed slot rewritten") }).is_err());
    ready.admit_startup(None).unwrap();
    let (reopened, data) = Store::open(ready.settings_directory.clone(), None).unwrap();
    let prefs = data.snapshot.preferences;
    assert!(!prefs.bookmark_bar_visible);
    assert_eq!(prefs.navigation.references(Surface::Bar)[0].location().unwrap().id, bar.file.id);
    assert_eq!(prefs.navigation.references(Surface::Sidebar)[0].location().unwrap().id, pin.file.id);
    let state = admit(&ready.data_directory, &prefs).unwrap().unwrap();
    assert_eq!(state.children(None).unwrap().iter().map(|b| b.label.as_str()).collect::<Vec<_>>(), ["Same group", "Same group"]);
    for (group, first) in [("g-a", 0), ("g-b", 2)] {
        let order = state.children(Some(group)).unwrap().iter().map(|b| b.binding.as_ref().unwrap().file.id).collect::<Vec<_>>();
        assert_eq!(order, [groups[first].file.id, groups[first+1].file.id]);
    }
    assert_eq!(tag_metadata::Store::open_existing(&ready.data_directory).unwrap().snapshot().unwrap().tags.into_iter().map(|t| t.name).collect::<Vec<_>>(), ["Native", "Imported"]);
    drop(reopened);
    assert_eq!((fs::read(&settings_file).unwrap(), fs::read(&db_file).unwrap()), before);

    let (mut native, mut now) = Store::open(base.settings_directory.clone(), None).unwrap();
    now.snapshot.revision += 1;
    now.snapshot.preferences.bookmark_bar_visible = true;
    native.save(&now.snapshot).unwrap();
    drop(native);
    assert!(stage_explicit_import(&parent, C, R, R, Some((&base, &reviewed)), &groups,
        |_, _, _| -> Result<()> { panic!("stale review wrote native staging") }).is_err());
    assert_eq!(attempt_status(&parent, C, R).unwrap(), Status::Missing);
    assert!(plan(&ready.data_directory).admit_startup(None).is_ok());
    // Test owns this entire temporary tree; no cleanup is part of the product path.
    fs::remove_dir_all(&parent).unwrap();
}
