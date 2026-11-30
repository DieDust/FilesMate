use super::*;
use fm_application::Session;
use fm_contracts::*;
fn identity(id: u64) -> TabIdentity {
    TabIdentity {
        id: TabId(id),
        kind: PageKind::Directory,
    }
}
fn workspace() -> Workspace<String> {
    let mut ws = Workspace {
        windows: BTreeMap::new(),
    };
    for id in 1..=3 {
        let mut window = WindowState::new(
            WindowId(id),
            WindowRole::Files,
            PanelId(id * 10),
            format!("state-{id}"),
        );
        window
            .replace_tabs(
                PanelId(id * 10),
                vec![identity(id * 100), identity(id * 100 + 1)],
                TabId(id * 100),
            )
            .unwrap();
        window
            .add_panel(PanelId(id * 10 + 1), format!("peer-{id}"))
            .unwrap();
        window
            .replace_tabs(
                PanelId(id * 10 + 1),
                vec![identity(id * 100 + 2)],
                TabId(id * 100 + 2),
            )
            .unwrap();
        ws.windows.insert(window.id, window);
    }
    ws
}
#[test]
fn closing_window_keeps_other_windows_and_active_panel() {
    let mut ws = workspace();
    let route = ws.windows[&WindowId(2)].command_target();
    let removed = ws.close_window(WindowId(1)).unwrap();
    assert_eq!(removed.panels[0].content, "state-1");
    assert_eq!(ws.windows[&WindowId(2)].command_target(), route);
    assert_eq!(ws.owner(TabId(200)).unwrap().window, WindowId(2));
    assert!(ws.owner(TabId(100)).is_none());
}
#[test]
fn panel_close_requires_moving_tabs_and_keeps_remaining_payload() {
    let mut ws = workspace();
    assert!(
        ws.windows
            .get_mut(&WindowId(1))
            .unwrap()
            .remove_empty_panel(PanelId(11))
            .is_err()
    );
    ws.move_tab(TabId(102), WindowId(1), PanelId(10), None, 8)
        .unwrap();
    let w = ws.windows.get_mut(&WindowId(1)).unwrap();
    w.remove_empty_panel(PanelId(11)).unwrap();
    assert_eq!(w.active, PanelId(10));
    assert_eq!(w.panels[0].content, "state-1");
    assert_eq!(w.panels[0].tabs.len(), 3);
    assert!(w.remove_empty_panel(PanelId(10)).is_err());
}
#[test]
fn moving_and_reordering_use_session_identity() {
    let mut ws = workspace();
    ws.move_tab(TabId(100), WindowId(2), PanelId(21), Some(TabId(202)), 8)
        .unwrap();
    assert_eq!(
        ws.owner(TabId(100)).unwrap(),
        Route {
            window: WindowId(2),
            panel: PanelId(21),
            tab: TabId(100)
        }
    );
    assert_eq!(ws.windows[&WindowId(1)].panels[0].active, Some(TabId(101)));
    ws.move_tab(TabId(100), WindowId(2), PanelId(21), None, 8)
        .unwrap();
    assert_eq!(
        ws.windows[&WindowId(2)]
            .panel(PanelId(21))
            .unwrap()
            .tabs
            .last()
            .unwrap()
            .id,
        TabId(100)
    );
}
#[test]
fn failed_transfer_is_atomic_and_quick_rejects_directory() {
    let mut ws = workspace();
    let source = ws.owner(TabId(100));
    assert!(
        ws.move_tab(TabId(100), WindowId(2), PanelId(21), None, 1)
            .is_err()
    );
    assert_eq!(ws.owner(TabId(100)), source);
    assert!(
        ws.move_tab(TabId(100), WindowId(2), PanelId(21), Some(TabId(999)), 8)
            .is_err()
    );
    assert_eq!(ws.owner(TabId(100)), source);
    ws.windows.insert(
        WindowId(9),
        WindowState::new(
            WindowId(9),
            WindowRole::QuickSearch,
            PanelId(90),
            "quick".into(),
        ),
    );
    assert!(
        ws.move_tab(TabId(100), WindowId(9), PanelId(90), None, 8)
            .is_err()
    );
    assert_eq!(ws.owner(TabId(100)), source);
}
#[test]
fn third_panel_uses_same_routing_and_page_kinds() {
    let mut ws = workspace();
    let w = ws.windows.get_mut(&WindowId(1)).unwrap();
    w.add_panel(PanelId(12), "third".into()).unwrap();
    w.replace_tabs(
        PanelId(12),
        vec![
            TabIdentity {
                id: TabId(109),
                kind: PageKind::Search,
            },
            TabIdentity {
                id: TabId(110),
                kind: PageKind::Settings,
            },
        ],
        TabId(109),
    )
    .unwrap();
    assert_eq!(w.layout(), Layout::Triple);
    assert_eq!(w.command_target().unwrap().tab, TabId(109));
    assert!(w.add_panel(PanelId(13), "fourth".into()).is_err());
    assert!(w.focus(PanelId(999)).is_err());
    assert_eq!(w.command_target().unwrap().panel, PanelId(12));
}
#[test]
fn rapid_navigation_and_query_replies_do_not_cross_windows() {
    let ws = workspace();
    let route = ws.owner(TabId(100)).unwrap();
    let mut session = Session::new(100, "first".into());
    let (old, cancel) = session.begin(Lane::Directory);
    let (new, _) = session.begin(Lane::Directory);
    assert!(cancel.is_cancelled());
    assert!(!session.accepts(old));
    assert!(session.accepts(new));
    let stamp = ReplyStamp {
        route,
        ticket: new,
        query_generation: 5,
        view_revision: 7,
    };
    assert!(accepts_reply(&ws, stamp, stamp));
    assert!(!accepts_reply(
        &ws,
        stamp,
        ReplyStamp {
            ticket: old,
            ..stamp
        }
    ));
    assert!(!accepts_reply(
        &ws,
        stamp,
        ReplyStamp {
            query_generation: 4,
            ..stamp
        }
    ));
    assert!(!accepts_reply(
        &ws,
        stamp,
        ReplyStamp {
            view_revision: 6,
            ..stamp
        }
    ));
    assert!(!accepts_reply(
        &ws,
        stamp,
        ReplyStamp {
            route: ws.owner(TabId(200)).unwrap(),
            ..stamp
        }
    ));
}
#[test]
fn command_target_tracks_panel_focus_without_changing_other_tabs() {
    let mut ws = workspace();
    let w = ws.windows.get_mut(&WindowId(1)).unwrap();
    w.focus(PanelId(10)).unwrap();
    let captured = w.command_target().unwrap();
    w.focus(PanelId(11)).unwrap();
    assert_eq!(captured.tab, TabId(100));
    assert_eq!(w.command_target().unwrap().tab, TabId(102));
    assert_eq!(w.panel(PanelId(10)).unwrap().active, Some(TabId(100)));
}
fn file(id: u64) -> LocatedFile {
    LocatedFile {
        id: FileId {
            volume: 1,
            object: id,
        },
        path: format!("E:/fixture/{id}").into(),
    }
}
#[test]
fn multiselect_transfer_keeps_captured_files_when_focus_changes() {
    let mut ws = workspace();
    let request = captured_transfer(
        17,
        CommandOrigin::List,
        OperationKind::Move,
        vec![file(1), file(2), file(3)],
        file(9),
    )
    .unwrap();
    ws.windows
        .get_mut(&WindowId(1))
        .unwrap()
        .focus(PanelId(10))
        .unwrap();
    ws.close_window(WindowId(1));
    assert_eq!(request.captured.sources.len(), 3);
    assert_eq!(request.captured.target, file(9));
    assert!(matches!(
        request.command,
        FileCommand::Transfer(OperationKind::Move)
    ));
    assert!(
        captured_transfer(
            18,
            CommandOrigin::List,
            OperationKind::Copy,
            vec![file(1), file(1)],
            file(9)
        )
        .is_err()
    );
    assert!(
        captured_transfer(
            18,
            CommandOrigin::List,
            OperationKind::Copy,
            vec![file(9)],
            file(9)
        )
        .is_err()
    );
}
#[test]
fn shared_theme_and_progress_outlive_closed_window() {
    use std::sync::{Arc, Mutex};
    let theme = Arc::new(Mutex::new(ThemeSnapshot::new(Skin::Light, 1)));
    let progress = Arc::new(Mutex::new(Some(OperationProgress {
        operation: 8,
        detail: None,
        completed_bytes: 3,
        total_bytes: 9,
        phase: "copy".into(),
    })));
    let mut ws = Workspace {
        windows: BTreeMap::new(),
    };
    for id in 1..=2 {
        ws.windows.insert(
            WindowId(id),
            WindowState::new(
                WindowId(id),
                WindowRole::Files,
                PanelId(id),
                (theme.clone(), progress.clone()),
            ),
        );
    }
    *theme.lock().unwrap() = ThemeSnapshot::new(Skin::Dark, 2);
    theme.lock().unwrap().font = "Microsoft YaHei UI".into();
    ws.close_window(WindowId(1));
    let (survivor_theme, survivor_progress) = &ws.windows[&WindowId(2)].panels[0].content;
    assert_eq!(survivor_theme.lock().unwrap().revision, 2);
    assert_eq!(survivor_theme.lock().unwrap().font, "Microsoft YaHei UI");
    assert_eq!(
        survivor_progress
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .operation,
        8
    );
    // Terminal failure clears the shared progress; it is not a panel-owned task.
    *progress.lock().unwrap() = None;
    assert!(survivor_progress.lock().unwrap().is_none());
}
#[test]
fn duplicate_ids_and_invalid_active_tabs_do_not_corrupt_topology() {
    let mut ws = workspace();
    let w = ws.windows.get_mut(&WindowId(1)).unwrap();
    assert!(
        w.replace_tabs(PanelId(10), vec![identity(100), identity(100)], TabId(100))
            .is_err()
    );
    assert!(
        w.replace_tabs(PanelId(10), vec![identity(100)], TabId(999))
            .is_err()
    );
    assert!(
        w.replace_tabs(PanelId(10), vec![identity(102)], TabId(102))
            .is_err()
    );
    assert_eq!(w.panel(PanelId(10)).unwrap().tabs.len(), 2);
}
