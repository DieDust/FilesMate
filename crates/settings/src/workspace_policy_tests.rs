use super::*;
use crate::{Preferences, SavedTab, SearchScope};
use fm_contracts::{FileId, SavedRoot, ViewOptions, item_interaction::ItemOpeningMode};

fn saved(path: PathBuf) -> SavedTab {
    SavedTab {
        page_kind: crate::SavedPageKind::Directory,
        pinned: false,
        custom_title: None,
        panes: None,
        directory: SavedRoot {
            id: Some(FileId {
                volume: 1,
                object: 2,
            }),
            path,
        },
        options: ViewOptions::default(),
        scope: SearchScope::Directory,
        depth: 1,
        recursive: Some(false),
        sleeping: false,
        view: None,
        unavailable: None,
        back: vec![],
        forward: vec![],
    }
}
fn populated() -> Navigation {
    Navigation {
        initialized: true,
        tabs: vec![saved(std::env::temp_dir().join("saved-root"))],
        ..Default::default()
    }
}
#[test]
fn ordinary_first_launch_needs_no_sample_directory() {
    let p = WorkspacePreferences::default();
    let navigation = Navigation::default();
    assert_eq!(p.ordinary_startup_plan(&navigation, None), StartupPlan::Home);
    // Explicit sample/acceptance callers retain their existing fallback.
    assert_eq!(p.startup_plan(&navigation, None), StartupPlan::LegacyDefault);
}
#[test]
fn ordinary_startup_preserves_saved_session_and_explicit_directory() {
    let p = WorkspacePreferences::default();
    let mut navigation = populated();
    navigation.restore = true;
    let before = serde_json::to_value(&navigation).unwrap();
    assert_eq!(p.ordinary_startup_plan(&navigation, None), StartupPlan::Restore);
    let explicit = std::env::temp_dir();
    assert_eq!(p.ordinary_startup_plan(&navigation, Some(&explicit)), StartupPlan::RestoreDirectory(explicit.clone()));
    let chosen = WorkspacePreferences { startup: Some(StartupTarget::Directory(explicit.clone())), ..Default::default() };
    assert_eq!(chosen.ordinary_startup_plan(&navigation, None), StartupPlan::Directory(explicit));
    assert_eq!(serde_json::to_value(&navigation).unwrap(), before);
}
#[test]
fn explicit_cold_open_restores_session_before_opening_target() {
    #[derive(Default)]
    struct Consumer { events: Vec<&'static str>, target: Option<PathBuf> }
    impl StartupConsumer for Consumer {
        type Error = &'static str;
        fn home(&mut self) -> Result<(), Self::Error> { self.events.push("home"); Ok(()) }
        fn restore(&mut self) -> Result<(), Self::Error> { self.events.push("restore"); Ok(()) }
        fn directory(&mut self, path: &Path) -> Result<(), Self::Error> {
            self.events.push("target"); self.target = Some(path.to_owned()); Ok(())
        }
        fn legacy_default(&mut self) -> Result<(), Self::Error> { self.events.push("legacy"); Ok(()) }
    }
    let mut navigation = populated();
    navigation.restore = true;
    let before = navigation.clone();
    let target = std::env::temp_dir().join("explicit-owned");
    for ordinary in [false, true] {
        let p = WorkspacePreferences::default();
        let plan = if ordinary { p.ordinary_startup_plan(&navigation, Some(&target)) }
            else { p.startup_plan(&navigation, Some(&target)) };
        let mut consumer = Consumer::default();
        plan.consume(&mut consumer).unwrap();
        assert_eq!(consumer.events, ["restore", "target"], "restore-enabled cold open must retain the saved session before selecting the explicit target");
        assert_eq!(consumer.target, Some(target.clone()));
        assert_eq!(navigation, before);
    }
}
#[test]
fn startup_explicit_path_wins_and_missing_restore_falls_back_to_home() {
    let explicit = std::env::temp_dir().join("explicit");
    for target in [
        StartupTarget::Home,
        StartupTarget::Restore,
        StartupTarget::Directory(std::env::temp_dir()),
    ] {
        let expected = if target == StartupTarget::Restore {
            StartupPlan::RestoreDirectory(explicit.clone())
        } else { StartupPlan::Directory(explicit.clone()) };
        let p = WorkspacePreferences {
            startup: Some(target),
            ..Default::default()
        };
        assert_eq!(
            p.startup_plan(&populated(), Some(&explicit)),
            expected
        );
    }
    let p = WorkspacePreferences {
        startup: Some(StartupTarget::Restore),
        ..Default::default()
    };
    assert_eq!(
        p.startup_plan(&Navigation::default(), None),
        StartupPlan::Home
    );
    let mut old = populated();
    old.restore = false;
    assert_eq!(p.startup_plan(&old, None), StartupPlan::Restore); // Explicit new preference wins old flag.
    assert_eq!(
        WorkspacePreferences::default().startup_plan(&old, None),
        StartupPlan::LegacyDefault
    );
    old.restore = true;
    assert_eq!(
        WorkspacePreferences::default().startup_plan(&old, None),
        StartupPlan::Restore
    );
}
#[test]
fn explicit_open_does_not_enable_unselected_or_empty_session_restore() {
    let explicit = std::env::temp_dir().join("explicit-control");
    for ordinary in [false, true] {
        for startup in [None, Some(StartupTarget::Home), Some(StartupTarget::Directory(std::env::temp_dir()))] {
            let p = WorkspacePreferences { startup, ..Default::default() };
            let mut navigation = populated();
            navigation.restore = false;
            for initialized in [false, true] {
                navigation.initialized = initialized;
                let plan = if ordinary { p.ordinary_startup_plan(&navigation, Some(&explicit)) }
                    else { p.startup_plan(&navigation, Some(&explicit)) };
                assert_eq!(plan, StartupPlan::Directory(explicit.clone()));
            }
        }
        let p = WorkspacePreferences { startup: Some(StartupTarget::Restore), ..Default::default() };
        assert_eq!(p.startup_plan(&Navigation::default(), Some(&explicit)), StartupPlan::Directory(explicit.clone()));
        let mut uninitialized = populated(); uninitialized.initialized = false;
        assert_eq!(p.startup_plan(&uninitialized, Some(&explicit)), StartupPlan::Directory(explicit.clone()));
    }
}
#[test]
fn cold_restore_failure_does_not_open_the_explicit_target() {
    struct Refused;
    impl StartupConsumer for Refused {
        type Error = &'static str;
        fn home(&mut self) -> Result<(), Self::Error> { panic!("wrong route") }
        fn restore(&mut self) -> Result<(), Self::Error> { Err("restore refused") }
        fn directory(&mut self, _: &Path) -> Result<(), Self::Error> { panic!("must not open after failed restore") }
        fn legacy_default(&mut self) -> Result<(), Self::Error> { panic!("wrong route") }
    }
    let mut navigation = populated(); navigation.restore = true;
    let path = std::env::temp_dir();
    assert_eq!(WorkspacePreferences::default().startup_plan(&navigation, Some(&path)).consume(&mut Refused), Err("restore refused"));
}
#[test]
fn workspace_commands_validate_atomically_and_trim_only_history_references() {
    let mut p = Preferences::default();
    p.navigation = populated();
    p.navigation.closed = (0..8)
        .map(|i| saved(std::env::temp_dir().join(format!("closed-{i}"))))
        .map(|tab| crate::SavedClosedTab { tab, closed_at_ms: None })
        .collect();
    p.search_navigation.closed = p.navigation.closed.clone();
    let before = serde_json::to_value(&p).unwrap();
    assert!(
        p.workspace_command(WorkspaceCommand::SetRecentClosedLimit(17))
            .is_err()
    );
    assert!(
        p.workspace_command(WorkspaceCommand::SetStartup(StartupTarget::Directory(
            "relative".into()
        )))
        .is_err()
    );
    assert_eq!(serde_json::to_value(&p).unwrap(), before);
    p.workspace_command(WorkspaceCommand::SetRecentClosedLimit(3))
        .unwrap();
    assert_eq!(p.navigation.closed.len(), 3);
    assert!(p.navigation.closed[0].tab.directory.path.ends_with("closed-5"));
    assert_eq!(p.navigation.tabs, populated().tabs);
    p.workspace_command(WorkspaceCommand::SetRecentClosedLimit(0))
        .unwrap();
    assert!(p.navigation.closed.is_empty() && p.search_navigation.closed.is_empty());
    p.workspace_command(WorkspaceCommand::SetStartup(StartupTarget::Directory(
        std::env::temp_dir().join("currently-offline"),
    )))
    .unwrap();
}
#[test]
fn advanced_tabs_default_off_and_round_trip_through_workspace_settings() {
    let mut preferences = Preferences::default();
    preferences.workspace = serde_json::from_value(serde_json::json!({
        "navigation": {"after_close": "left"}
    })).unwrap();
    assert!(!preferences.workspace.advanced_tabs);

    preferences.workspace_command(WorkspaceCommand::SetAdvancedTabs(true)).unwrap();
    assert_eq!(preferences.workspace.navigation.after_close, AfterClose::Left);
    let saved = serde_json::to_value(&preferences).unwrap();
    let mut loaded: Preferences = serde_json::from_value(saved).unwrap();
    assert!(loaded.workspace.advanced_tabs);
    loaded.workspace_command(WorkspaceCommand::SetAdvancedTabs(false)).unwrap();
    assert!(!loaded.workspace.advanced_tabs);
    assert_eq!(loaded.workspace.navigation.after_close, AfterClose::Left);

    loaded.workspace_command(WorkspaceCommand::SetAdvancedTabs(true)).unwrap();
    loaded.workspace_command(WorkspaceCommand::Reset).unwrap();
    assert!(!loaded.workspace.advanced_tabs);
}

#[test]
fn tab_icons_and_pin_grid_preserve_old_defaults_and_round_trip_independently() {
    let old: WorkspacePreferences = serde_json::from_str(r#"{"advanced_tabs":true}"#).unwrap();
    assert!(old.show_tab_icons && !old.pinned_grid && old.advanced_tabs);
    let mut prefs = Preferences::default();
    assert!(prefs.workspace.show_tab_icons && !prefs.workspace.pinned_grid);
    prefs.workspace_command(WorkspaceCommand::SetShowTabIcons(false)).unwrap();
    assert!(!prefs.workspace.show_tab_icons && !prefs.workspace.pinned_grid);
    prefs.workspace_command(WorkspaceCommand::SetPinnedGrid(true)).unwrap();
    let mut restored: Preferences = serde_json::from_slice(&serde_json::to_vec(&prefs).unwrap()).unwrap();
    assert!(!restored.workspace.show_tab_icons && restored.workspace.pinned_grid);
    restored.workspace_command(WorkspaceCommand::SetAdvancedTabs(true)).unwrap();
    assert!(!restored.workspace.show_tab_icons && restored.workspace.pinned_grid);
    restored.workspace_command(WorkspaceCommand::Reset).unwrap();
    assert!(restored.workspace.show_tab_icons && !restored.workspace.pinned_grid);
}

#[test]
fn top_and_pane_tab_title_limits_are_independent_and_persistent() {
    let mut preferences = Preferences::default();
    assert_eq!(preferences.workspace.tab_title_limit, None);
    assert_eq!(preferences.workspace.pane_tab_title_limit, None);
    preferences.workspace_command(WorkspaceCommand::SetPaneTabTitleLimit(Some(7))).unwrap();
    let encoded = serde_json::to_vec(&preferences).unwrap();
    let mut loaded: Preferences = serde_json::from_slice(&encoded).unwrap();
    assert_eq!(loaded.workspace.tab_title_limit, None);
    assert_eq!(loaded.workspace.pane_tab_title_limit, Some(7));
    loaded.workspace_command(WorkspaceCommand::SetTabTitleLimit(Some(TAB_TITLE_MAX))).unwrap();
    let encoded = serde_json::to_vec(&loaded).unwrap();
    let mut loaded: Preferences = serde_json::from_slice(&encoded).unwrap();
    for invalid in [0, TAB_TITLE_MAX + 1] {
        assert!(loaded.workspace_command(WorkspaceCommand::SetTabTitleLimit(Some(invalid))).is_err());
        assert!(loaded.workspace_command(WorkspaceCommand::SetPaneTabTitleLimit(Some(invalid))).is_err());
        assert_eq!(loaded.workspace.tab_title_limit, Some(TAB_TITLE_MAX));
        assert_eq!(loaded.workspace.pane_tab_title_limit, Some(7));
    }
    loaded.workspace_command(WorkspaceCommand::SetPaneTabTitleLimit(None)).unwrap();
    assert_eq!(loaded.workspace.pane_tab_title_limit, None);
    assert_eq!(loaded.workspace.tab_title_limit, Some(TAB_TITLE_MAX));
    loaded.workspace_command(WorkspaceCommand::SetTabTitleLimit(None)).unwrap();
    assert_eq!(loaded.workspace.tab_title_limit, None);
}

#[test]
fn navigation_gestures_default_and_preserve_explicit_choices() {
    let opening: crate::opening_preferences::OpeningPreferences =
        serde_json::from_str("{}").unwrap();
    let workspace: crate::workspace_policy::WorkspacePreferences =
        serde_json::from_str("{}").unwrap();
    assert!(opening.double_click_blank_parent);
    assert!(!workspace.wheel_switches_tabs);

    let mut preferences = Preferences::default();
    preferences.opening.double_click_blank_parent = false;
    preferences.opening.migrate_explorer(&serde_json::json!({})).unwrap();
    preferences.workspace_command(WorkspaceCommand::SetWheelSwitchesTabs(true)).unwrap();
    let loaded: Preferences = serde_json::from_value(serde_json::to_value(&preferences).unwrap()).unwrap();
    assert!(!loaded.opening.double_click_blank_parent);
    assert!(loaded.workspace.wheel_switches_tabs);
}

#[test]
fn generic_open_respects_policy_and_explicit_commands_preserve_intent() {
    for preference in [
        OpenTarget::CurrentTab,
        OpenTarget::NewTab,
        OpenTarget::NewWindow,
    ] {
        let p = NavigationPolicy {
            open_target: preference,
            ..Default::default()
        };
        assert_eq!(p.open_destination(None, true), preference);
        assert_ne!(p.open_destination(None, false), OpenTarget::CurrentTab);
        for target in [OpenTarget::NewTab, OpenTarget::NewWindow] {
            assert_eq!(p.open_destination(Some(target), true), target);
        }
    }
}
#[test]
fn close_policy_handles_neighbours_mru_background_settings_and_reorder() {
    let tabs = [10, 20, 30, 40];
    let mut history = ActivationHistory::default();
    for id in [40, 10, 20] {
        history.activated(id, &tabs);
    }
    for (mode, expected) in [
        (AfterClose::Right, 30),
        (AfterClose::Left, 10),
        (AfterClose::LastActive, 10),
    ] {
        let p = NavigationPolicy {
            after_close: mode,
            ..Default::default()
        };
        assert_eq!(
            p.active_after_close(&tabs, 20, 20, None, &history),
            Some(expected)
        );
        assert_eq!(
            p.active_after_close(&tabs, 40, 20, None, &history),
            Some(40)
        );
        assert_eq!(
            p.active_after_close(&tabs, 20, 20, Some(40), &history),
            Some(40)
        );
        assert_eq!(p.active_after_close(&[20], 20, 20, None, &history), None);
    }
    let p = NavigationPolicy {
        after_close: AfterClose::LastActive,
        ..Default::default()
    };
    assert_eq!(
        p.active_after_close(&[40, 20, 30, 10], 20, 20, None, &history),
        Some(10)
    );
    history.activated(30, &[20, 30, 40]); // Drop stale IDs; history is session identity, never row index.
    assert_eq!(
        p.active_after_close(&[20, 30, 40], 30, 30, None, &history),
        Some(20)
    );
}
#[test]
fn recent_closed_bounds_keep_newest_enforce_bytes_and_zero_without_looping() {
    let p = NavigationPolicy {
        recent_closed_limit: 2,
        ..Default::default()
    };
    let mut closed = VecDeque::from([(1, 1), (2, 1), (3, 1)]);
    assert_eq!(p.trim_closed(&mut closed, |x| x.1), 1);
    assert_eq!(closed.front().unwrap().0, 2);
    closed.push_back((4, RECENT_CLOSED_BYTES));
    assert_eq!(p.trim_closed(&mut closed, |x| x.1), 2);
    assert_eq!(closed.len(), 1);
    let off = NavigationPolicy {
        recent_closed_limit: 0,
        ..p
    };
    assert_eq!(off.trim_closed(&mut closed, |x| x.1), 1);
    assert_eq!(off.trim_closed(&mut closed, |x| x.1), 0);
}
#[test]
fn old_json_keeps_opening_modes_and_new_rename_flags_default_true() {
    let p: Preferences = serde_json::from_str(r#"{"navigation":{"restore":false},"opening":{"files":"name_click","folders":"single_click"}}"#).unwrap();
    assert_eq!(p.workspace.startup, None);
    assert_eq!(
        p.workspace.startup_plan(&p.navigation, None),
        StartupPlan::LegacyDefault
    );
    assert_eq!(p.opening.files, ItemOpeningMode::NameClick);
    assert_eq!(p.opening.folders, ItemOpeningMode::SingleClick);
    assert!(p.opening.slow_rename && p.opening.preserve_extension);
}
#[test]
fn slow_rename_never_changes_independent_click_modes() {
    for files in ItemOpeningMode::ALL {
        for folders in ItemOpeningMode::ALL {
            for slow_rename in [false, true] {
                let p = crate::opening_preferences::OpeningPreferences {
                    files,
                    folders,
                    slow_rename,
                    ..Default::default()
                };
                assert_eq!(
                    p.slow_rename_allowed(false),
                    slow_rename && files == ItemOpeningMode::DoubleClick
                );
                assert_eq!(
                    p.slow_rename_allowed(true),
                    slow_rename && folders == ItemOpeningMode::DoubleClick
                );
            }
        }
    }
}
#[test]
fn rename_selection_preserves_utf8_last_extension_and_directory_names() {
    let mut p = crate::opening_preferences::OpeningPreferences::default();
    for (name, stem) in [
        ("报告.txt", "报告"),
        ("archive.tar.gz", "archive.tar"),
        (".gitignore", ".gitignore"),
        ("README", "README"),
        ("trailing.", "trailing."),
        ("🦀.rs", "🦀"),
    ] {
        assert_eq!(&name[p.rename_selection(name, false)], stem);
        assert_eq!(p.rename_selection(name, true), 0..name.len());
    }
    p.preserve_extension = false;
    assert_eq!(p.rename_selection("报告.txt", false), 0.."报告.txt".len());
}
#[test]
fn known_legacy_policy_fields_migrate_atomically() {
    let mut p = WorkspacePreferences::default();
    p.migrate_explorer(&serde_json::json!({"openFoldersInNewTab":true,"restoreLastSession":false,"startupFolder":"Home"})).unwrap();
    assert_eq!(p.navigation.open_target, OpenTarget::NewTab);
    assert_eq!(p.startup, Some(StartupTarget::Home));
    let before = p.clone();
    assert!(
        p.migrate_explorer(
            &serde_json::json!({"openFoldersInNewTab":false,"restoreLastSession":"invalid"})
        )
        .is_err()
    );
    assert_eq!(p, before);
    p.migrate_explorer(&serde_json::json!({"restoreLastSession":true}))
        .unwrap();
    assert_eq!(p.startup, Some(StartupTarget::Restore));
}
#[test]
fn startup_consumer_propagates_home_unavailable_without_mutating_preferences() {
    struct MissingHome;
    impl StartupConsumer for MissingHome {
        type Error = &'static str;
        fn home(&mut self) -> Result<(), Self::Error> {
            Err("home route absent")
        }
        fn restore(&mut self) -> Result<(), Self::Error> {
            Ok(())
        }
        fn directory(&mut self, _: &Path) -> Result<(), Self::Error> {
            Ok(())
        }
        fn legacy_default(&mut self) -> Result<(), Self::Error> {
            Ok(())
        }
    }
    let p = WorkspacePreferences {
        startup: Some(StartupTarget::Home),
        ..Default::default()
    };
    assert_eq!(
        p.startup_plan(&Navigation::default(), None)
            .consume(&mut MissingHome),
        Err("home route absent")
    );
    assert_eq!(p.startup, Some(StartupTarget::Home));
}

#[test]
fn desktop_resolution_is_lazy_and_migration_failure_is_atomic() {
    let mut policy = WorkspacePreferences::default();
    for value in [
        serde_json::json!({"startupFolder":"Home"}),
        serde_json::json!({"restoreLastSession":true,"startupFolder":"Desktop"}),
        serde_json::json!({"startupFolder":"Unknown"}),
    ] {
        policy
            .migrate_explorer_with_desktop(&value, || panic!("unused Desktop resolver"))
            .unwrap();
    }
    let before = policy.clone();
    let selected = serde_json::json!({"openFoldersInNewTab":true,"restoreLastSession":false,"startupFolder":"Desktop"});
    assert!(
        policy
            .migrate_explorer_with_desktop(&selected, || Err("KnownFolder unavailable".into()))
            .is_err()
    );
    assert_eq!(policy, before);
    assert!(
        policy
            .migrate_explorer_with_desktop(&selected, || Ok(PathBuf::from("relative")))
            .is_err()
    );
    assert_eq!(policy, before);
    assert!(
        policy
            .migrate_explorer_with_desktop(
                &serde_json::json!({"restoreLastSession":"bad","startupFolder":"Desktop"}),
                || panic!("invalid input must fail before resolution")
            )
            .is_err()
    );
    assert_eq!(policy, before);
}
