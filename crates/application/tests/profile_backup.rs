use fm_application::{
    profile_backup::{self, Activity, Backup, Paths},
    tag_metadata::{Assignment, Store as TagStore},
};
use fm_contracts::{Cancel, FileCommand, FileReport, LoadState, VIEW_MEMORY_SCHEMA, ViewMemory};
use fm_operations::coordinator::history::HistoryEntry;
use fm_settings::{
    BookmarkTarget, Loaded, NavigationPoint, Pin, SavedTab, SearchScope, Store,
    localization::Language,
    skin::SkinDocument,
    workspace_policy::home::RecentUsed,
};
use serde_json::json;
use std::{fs, path::Path};

fn profile(root: &Path, name: &str) -> (Paths, Store, Loaded) {
    let settings = root.join(name).join("settings");
    let data = root.join(name).join("data");
    fs::create_dir_all(&data).unwrap();
    let (store, loaded) = Store::open(settings.clone(), None).unwrap();
    (Paths { settings, data }, store, loaded)
}

#[test]
fn portable_backup_restores_settings_views_tags_assets_and_history() {
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    let (source, store, mut loaded) = profile(root, "source");
    let docs = root.join("示例 documents");
    fs::create_dir(&docs).unwrap();
    let report = docs.join("report.pdf");
    fs::write(&report, b"%PDF-fixture").unwrap();
    let document = fm_platform_windows::locate(&report).unwrap();
    let directory = fm_platform_windows::locate(&docs).unwrap();
    let sessions = store.sessions();
    let view = ViewMemory {
        schema: VIEW_MEMORY_SCHEMA,
        root: directory.clone(),
        selected: vec![document.clone()],
        primary: Some(document.clone()),
        expanded: vec![],
        parents: vec![],
        anchor: Some(document.clone()),
        anchor_index: 0,
        fractional_ratio: 0.,
        state: LoadState::Complete,
        options: Default::default(),
        query_scope: None,
    };
    let reference = sessions.save(&view, 1).unwrap();
    let mut tab = SavedTab::from_point(NavigationPoint {
        directory: directory.clone().into(),
        options: Default::default(),
        scope: SearchScope::Subtree,
        depth: 1,
        recursive: None,
        sleeping: false,
        view: Some(reference),
        unavailable: None,
    });
    tab.custom_title = Some("评审".into());
    let prefs = &mut loaded.snapshot.preferences;
    prefs.language = Some(Language::Ja);
    prefs.reduce_motion = true;
    prefs.external_tools = fm_settings::external_tools::preset(r"C:\Apps\CitePix.exe");
    prefs.use_system_file_icons = true;
    prefs.explorer_system_file_icons = Some(false);
    prefs.workspace.advanced_tabs = true;
    use fm_contracts::app_compatibility::{DialogMode, Rule, SOLIDWORKS};
    assert!(prefs.app_compatibility.set("Drawing.EXE", Rule { dialogs: DialogMode::Shortcuts, pause_launcher: true }));
    assert!(prefs.app_compatibility.set(SOLIDWORKS, Rule::NATIVE));
    prefs.workspace.home.show_quick_access = true;
    prefs.workspace.home.show_frequent_folders = false;
    prefs.navigation.tabs = vec![tab];
    prefs.navigation.bookmarks = Some(vec![Pin {
        id: 1,
        label: "文档".into(),
        target: BookmarkTarget::Local {
            directory: directory.clone(),
        },
        unavailable: None,
        default_folder: None,
        custom_label: true,
    }]);
    prefs.bookmark_next_id = 2;
    prefs.workspace.home.recent_used.push(RecentUsed {
        file: document.clone(),
        directory: false,
        opened_at_ms: 1000,
        extensions: Default::default(),
    });
    prefs
        .extensions
        .insert("fixture.future_setting".into(), json!({"value":true}));
    prefs.custom_skin = Some(SkinDocument {
        name: "Evening".into(),
        ..Default::default()
    });
    prefs.transfer.pin = "654321".into();
    let wallpaper = root.join("wallpaper.png");
    // 1 × 1 PNG
    let png = base64::Engine::decode(&base64::engine::general_purpose::STANDARD,
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAAC0lEQVR42mP8/x8AAwMCAO+/adkAAAAASUVORK5CYII=").unwrap();
    fs::write(&wallpaper, &png).unwrap();
    let mut material = prefs.window_material();
    material.background_image = Some(wallpaper.to_string_lossy().into_owned());
    prefs.set_window_material(material);

    let cancel = Cancel::default();
    let mut tags = TagStore::open(&source.data).unwrap();
    let category = tags.snapshot().unwrap().types[0].id;
    let tag = tags
        .create_in_type(
            "审阅",
            0x446688,
            Some(category),
            tags.revision().unwrap(),
            &cancel,
        )
        .unwrap()
        .value;
    tags.assign(
        &[document.clone()],
        &[tag.id],
        Assignment::Add,
        tags.revision().unwrap(),
        &cancel,
    )
    .unwrap();
    let history = HistoryEntry {
        direction: None,
        relocations: vec![],
        recorded_at_ms: Some(1234),
        report: FileReport {
            operation: 5,
            command: FileCommand::Create {
                name: "Fixture folder".into(),
                directory: true,
            },
            items: vec![],
            undo_depth: 0,
            changed: vec![],
        },
    };
    let visits = json!([{"path": docs, "visits": 2., "last_ts": 42}]);
    let positions = json!({"schema": 1, "entries": [[
        {"file": document, "size": 12, "modified_ms": 12},
        {"anchor": {"page": 3, "fraction": 0.5}, "layout": "Continuous", "zoom": "FitWidth"}
    ]]});
    let backup = Backup::capture(
        &source,
        loaded.snapshot,
        &sessions,
        Activity {
            file_history: &[history],
            folder_history: Some(visits.clone()),
            pdf_positions: Some(positions.clone()),
        },
    )
    .unwrap();
    let file = root.join("FilesMate.fmbackup");
    backup.save(&file).unwrap();
    assert!(!fs::read_to_string(&file).unwrap().contains("654321"));
    fs::remove_file(&wallpaper).unwrap();

    let (destination, mut dest, mut old) = profile(root, "destination");
    old.snapshot.preferences.transfer.pin = "112233".into();
    old.snapshot.preferences.font = "Previous font".into();
    dest.save(&old.snapshot).unwrap();
    let archive = Backup::read(&file).unwrap();
    profile_backup::queue_import(&destination, &archive).unwrap();
    assert!(profile_backup::queue_import(&destination, &archive).is_err());
    let result = profile_backup::apply_pending(&destination, &mut dest, &mut old)
        .unwrap()
        .unwrap();
    assert_eq!(result.missing_locations, 0);
    let previous: serde_json::Value =
        serde_json::from_slice(&fs::read(result.previous_backup).unwrap()).unwrap();
    assert_eq!(previous["snapshot"]["preferences"]["font"], "Previous font");
    assert!(!profile_backup::pending(&destination).unwrap());
    assert!(!profile_backup::recovery_required(&destination));

    let prefs = &old.snapshot.preferences;
    assert_eq!(prefs.language, Some(Language::Ja));
    assert!(prefs.reduce_motion && prefs.workspace.advanced_tabs);
    assert_eq!(prefs.external_tools.len(),4);
    assert!(prefs.external_tools.iter().all(|tool| !tool.enabled));
    assert_eq!(prefs.external_tools[0].command, r#""C:\Apps\CitePix.exe" --action edit-image --file {file}"#);
    assert_eq!(prefs.app_compatibility.get("drawing.exe"), Some(Rule { dialogs: DialogMode::Shortcuts, pause_launcher: true }));
    assert_eq!(prefs.app_compatibility.get(SOLIDWORKS), Some(Rule::NATIVE));
    assert!(prefs.workspace.home.show_quick_access);
    assert!(!prefs.workspace.home.show_frequent_folders);
    assert_eq!(prefs.transfer.pin, "112233");
    assert_eq!(
        prefs.extensions["fixture.future_setting"],
        json!({"value":true})
    );
    let tab = &prefs.navigation.tabs[0];
    assert_eq!(tab.custom_title.as_deref(), Some("评审"));
    assert_eq!(
        dest.sessions().load(tab.view.as_ref().unwrap()).unwrap(),
        view
    );
    assert_eq!(
        prefs.navigation.bookmarks.as_ref().unwrap()[0].location(),
        Some(&directory)
    );
    assert_eq!(prefs.workspace.home.recent_used[0].file, document);
    assert_eq!(prefs.custom_skin.as_ref().unwrap().name, "Evening");
    assert!(prefs.effective_system_file_icons());
    assert_eq!(prefs.explorer_system_file_icons, Some(false));
    let installed = prefs.window_material().background_image.unwrap();
    assert!(Path::new(&installed).starts_with(&destination.settings));
    assert_eq!(fs::read(installed).unwrap(), png);
    let tags = TagStore::open_existing(&destination.data).unwrap();
    assert_eq!(tags.tags_for(document.id).unwrap(), vec![tag]);
    assert_eq!(
        tags.snapshot()
            .unwrap()
            .tag_type(tags.tags_for(document.id).unwrap()[0].id),
        Some(category)
    );
    assert_eq!(
        profile_backup::read_activity(&destination).unwrap()[0].recorded_at_ms,
        Some(1234)
    );
    for (path, expected) in [
        (destination.data.join("frecency-folders.json"), visits),
        (
            destination.settings.join("pdf-reading-positions.json"),
            positions,
        ),
    ] {
        let actual: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(actual, expected);
    }
}

#[test]
fn corrupted_import_and_cancellation_preserve_current_configuration() {
    let workspace = tempfile::tempdir().unwrap();
    let (paths, mut store, mut loaded) = profile(workspace.path(), "source");
    let old = fs::read(paths.settings.join("settings.json")).unwrap();
    let file = paths.settings.join("configuration-import-pending.fmbackup");
    fs::write(&file, b"not a FilesMate archive").unwrap();
    assert!(profile_backup::apply_pending(&paths, &mut store, &mut loaded).is_err());
    assert_eq!(fs::read(paths.settings.join("settings.json")).unwrap(), old);
    let archive = Backup::capture(
        &paths,
        loaded.snapshot.clone(),
        &store.sessions(),
        Activity::default(),
    )
    .unwrap();
    profile_backup::queue_import(&paths, &archive).unwrap();
    profile_backup::cancel_pending(&paths).unwrap();
    assert!(
        profile_backup::apply_pending(&paths, &mut store, &mut loaded)
            .unwrap()
            .is_none()
    );
    assert_eq!(fs::read(paths.settings.join("settings.json")).unwrap(), old);
}

#[test]
fn restores_original_sidecars_after_an_interrupted_commit() {
    let workspace = tempfile::tempdir().unwrap();
    let (paths, mut store, mut loaded) = profile(workspace.path(), "interrupted");
    let original = json!([{"path": r"C:\Fixture", "visits": 7., "last_ts": 42}]);
    let recovery = paths.settings.join("configuration-import-rollback-v1");
    fs::create_dir(&recovery).unwrap();
    fs::write(
        recovery.join("original-4"),
        serde_json::to_vec(&original).unwrap(),
    )
    .unwrap();
    fs::write(recovery.join("recovery.json"), serde_json::to_vec(&json!({
        "id":"interrupted-fixture",
        "report":{"missing_locations":0,"previous_backup":paths.settings.join("Before.fmbackup")},
        "original":[false,false,false,false,true,false,false],
    })).unwrap()).unwrap();
    fs::write(paths.data.join("frecency-folders.json"), "[]").unwrap();
    fs::write(paths.data.join("imported-file-activity-v1.json"), "[]").unwrap();
    assert!(profile_backup::apply_pending(&paths, &mut store, &mut loaded).is_err());
    let visits: serde_json::Value =
        serde_json::from_slice(&fs::read(paths.data.join("frecency-folders.json")).unwrap())
            .unwrap();
    assert_eq!(visits, original);
    assert!(!paths.data.join("imported-file-activity-v1.json").exists());
    assert!(!profile_backup::recovery_required(&paths));
}
