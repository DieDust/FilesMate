//! Replay the two retained USB items without needing hardware or touching a
//! user's drive. Only the initial refusal is synthetic. Confirmation, identity
//! checks, permanent deletion, and the resulting receipts use production code.
use super::*;
use ::core::prelude::v1::test;
use fm_application::operation_policy::{Gate, Preferences, RecycleFailure};
use fm_contracts::{Cancel, CommandOrigin, ItemReceipt, OPERATION_SCHEMA, OperationIntent};
use fm_operations::coordinator::{Coordinator, history::HistoryEntry};
use fm_platform_windows::mutations::RECYCLE_REMOVABLE;
use std::fs;

fn capture(root: &std::path::Path, id: u64) -> (FileRequest, FileReport) {
    let mut sources = vec![];
    for name in ["Sample A.txt", "Sample B.txt"] {
        let path = root.join(name);
        let mut file = fs::File::create_new(&path).unwrap();
        std::io::Write::write_all(&mut file, b"owned test data").unwrap();
        drop(file);
        sources.push(fm_platform_windows::locate(&path).unwrap());
    }
    let target = fm_platform_windows::locate(root).unwrap();
    let items = sources
        .iter()
        .enumerate()
        .map(|(item, source)| ItemReceipt {
            item,
            source: Some(source.clone()),
            state: ItemState::Failed(RECYCLE_REMOVABLE.into()),
            destination: None,
            source_removed: false,
            undoable: false,
        })
        .collect();
    (
        FileRequest {
            schema: OPERATION_SCHEMA,
            command: FileCommand::Recycle,
            captured: OperationIntent {
                id,
                origin: CommandOrigin::Keyboard,
                kind: OperationKind::Copy,
                sources,
                target,
            },
        },
        FileReport {
            operation: id,
            command: FileCommand::Recycle,
            items,
            changed: vec![],
            undo_depth: 0,
        },
    )
}

#[test]
fn removable_bin_keeps_originals_until_explicit_approval_and_rechecks_replacements() {
    for replace in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let sample = temp.path().join("sample");
        fs::create_dir(&sample).unwrap();
        let (mut req, report) = capture(&sample, 1521);
        let mut c =
            Coordinator::new(vec![sample.clone()], &temp.path().join("history.jsonl")).unwrap();
        let mut gate = Gate::default();
        let mut prefs = Preferences::default();
        prefs.operations.permanent_delete = true;
        prefs.operations.confirm_permanent_delete = false;
        gate.apply(prefs).unwrap();
        let root_object = req.captured.target.id.object;
        req.captured.target.id.object = 0; // FAT volume root in the captured request.
        let (mut retry, reason) =
            operation_feedback_model::permanent_delete_alternative(&req, &report).unwrap();
        assert_eq!(reason, RecycleFailure::RemovableBin);
        assert_eq!(retry.captured.sources, req.captured.sources);
        retry.captured.id = 1522;
        gate.offer_permanent_delete(retry.clone(), reason).unwrap();
        assert!(gate.confirm_delete(1521).is_err());
        gate.cancel_delete();
        assert!(gate.confirm_delete(1522).is_err());
        for f in &req.captured.sources {
            assert_eq!(fs::read(&f.path).unwrap(), b"owned test data");
        }
        // Bind a fresh confirmation to the real test volume.
        retry.captured.id = 1523;
        retry.captured.target.id.object = root_object;
        gate.offer_permanent_delete(retry, reason).unwrap();
        let a = gate.confirm_delete(1523).unwrap();
        assert!(gate.confirm_delete(1523).is_err());
        assert!(a.preferences.admit(&a.request, None).is_err());
        let first = &req.captured.sources[0].path;
        if replace {
            fs::rename(first, sample.join("preserved.txt")).unwrap();
            fs::write(first, b"replacement").unwrap();
        }
        let out = c.run_with_preferences(
            &a.request,
            &a.preferences,
            a.approval.as_ref(),
            &Cancel::default(),
            |_| {},
            |_| panic!("unexpected conflict"),
        );
        if replace {
            assert_eq!(fs::read(first).unwrap(), b"replacement");
            assert_eq!(
                fs::read(sample.join("preserved.txt")).unwrap(),
                b"owned test data"
            );
            assert!(!matches!(out.report.items[0].state, ItemState::Complete));
        } else {
            assert_eq!(out.report.items.len(), 2);
            for item in out.report.items {
                assert!(
                    matches!(item.state, ItemState::Complete)
                        && item.source_removed
                        && !item.undoable,
                    "{item:?}"
                );
                assert!(!item.source.unwrap().path.exists());
            }
        }
    }
}

#[test]
fn removable_bin_offers_one_decision_instead_of_a_second_failure_card() {
    let temp = tempfile::tempdir().unwrap();
    let (req, report) = capture(temp.path(), 1521);
    let recent = vec![HistoryEntry {
        direction: None,
        relocations: vec![],
        recorded_at_ms: None,
        report,
    }];
    let mut state = State::default();
    state.started(&req);
    state.finish(&recent[0].report, Some(&req), true);
    assert_eq!(state.cards.len(), 1);
    assert_eq!(
        state.cards[0].details,
        tr("operation.recycle.removable_retained")
    );
    assert!(state.offered_delete(&recent[0].report, 1522, &recent));
    assert!(state.cards.is_empty());
    let mut shown = recent.clone();
    state.present_choices(&mut shown);
    assert!(shown.is_empty());
    state.cancel_choice(1522);
    let mut shown = recent.clone();
    state.present_choices(&mut shown);
    assert!(
        shown[0]
            .report
            .items
            .iter()
            .all(|i| matches!(i.state, ItemState::Cancelled))
    );
    assert!(
        recent[0]
            .report
            .items
            .iter()
            .all(|i| matches!(i.state, ItemState::Failed(_)))
    );
}

// Render the production decision card in an isolated window. The visible
// variant permits a screenshot before Enter exercises the safe default.
struct RemovablePrompt {
    host: Entity<Browser>,
    frame: semantic::Frame,
}

impl Render for RemovablePrompt {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let card = self
            .host
            .update(cx, |s, cx| s.render_operation_decision(w, &self.frame, cx));
        div()
            .size_full()
            .bg(rgb(self.frame.borrow().theme.canvas))
            .children(card)
    }
}

#[test]
#[ignore = "Run separately on Windows with a fresh FM_USB_TEST_ROOT and FM_USB_LANG"]
fn removable_bin_confirmation_in_real_window() {
    use fm_platform_windows::accessibility::NodeId;
    use std::{cell::Cell, rc::Rc};
    let base = PathBuf::from(std::env::var_os("FM_USB_TEST_ROOT").unwrap());
    assert!(base.is_absolute() && base.is_dir() && fs::read_dir(&base).unwrap().next().is_none());
    let tag = std::env::var("FM_USB_LANG").unwrap();
    let visible = std::env::var_os("FM_USB_VISUAL").is_some();
    let lang = fm_settings::localization::Language::ALL
        .into_iter()
        .find(|l| l.tag() == tag)
        .unwrap();
    for dir in ["sample", "target", "settings", "data"] {
        fs::create_dir(base.join(dir)).unwrap();
    }
    let sample = base.join("sample");
    fm_application::configure_index_read_scope(fm_application::ReadScope::ordinary()).unwrap();
    fm_application::configure_data_directory(&base.join("data")).unwrap();
    let index =
        fm_application::compact_product_owner::Client::start_external_search_only().unwrap();
    fm_application::configure_product_index(index.clone()).unwrap();
    let (req, report) = capture(&sample, 1521);
    let files = req.captured.sources.clone();
    let mut history = Coordinator::new(vec![sample.clone()], &base.join("test.jsonl"))
        .unwrap()
        .history_snapshot();
    history.next_operation_id = Some(1522);
    history.recent = vec![HistoryEntry {
        direction: None,
        relocations: vec![],
        recorded_at_ms: None,
        report: report.clone(),
    }];
    let directories = DirectoryRuntime::new().unwrap();
    let initial = fm_platform_windows::locate(&sample).unwrap();
    let (store, mut loaded) = fm_settings::Store::open(base.join("settings"), None).unwrap();
    loaded.snapshot.preferences.navigation.initialized = true;
    loaded.snapshot.preferences.navigation.restore = false;
    loaded.snapshot.preferences.use_system_file_icons = false;
    loaded.snapshot.preferences.language = Some(lang);
    fm_settings::localization::set_current(lang);
    let success = Rc::new(Cell::new(false));
    let done = success.clone();
    Application::new()
        .with_assets(ui_icons::Assets)
        .run(move |cx| {
            let theme = cx.new(|_| loaded.snapshot.preferences.theme(loaded.snapshot.revision));
            let prefs = cx.new(|_| settings::State::new(store, loaded, theme.clone()));
            cx.set_global(settings::Shared(prefs));
            let ops = cx.new(|cx| OperationHub::new(vec![sample.clone()], false, cx));
            let host = cx.new(|cx| {
                Browser::for_tab_gpui_fixture(
                    sample,
                    base.clone(),
                    base.join("target"),
                    theme.clone(),
                    ops.clone(),
                    None,
                    true,
                    None,
                    Some(directories),
                    Some(initial),
                    cx,
                )
            });
            ops.update(cx, |hub, cx| {
                hub.active_file_request = Some(req);
                hub.accept_file_report(report, history, cx);
                let pending = hub
                    .operation_policy
                    .pending_delete()
                    .expect("missing separate confirmation");
                assert!(pending.permanent && pending.operation != 1521);
                assert_eq!(pending.files, files);
                assert_eq!(pending.recycle_failure, Some(RecycleFailure::RemovableBin));
                assert!(hub.pending_elevation.is_none() && hub.delete_feedback.cards.is_empty());
            });
            let frame = semantic::frame(1, theme.read(cx).clone());
            let probe = RemovablePrompt {
                host: host.clone(),
                frame: frame.clone(),
            };
            let window = cx
                .open_window(
                    WindowOptions {
                        focus: false,
                        show: visible,
                        titlebar: Some(TitlebarOptions {
                            title: Some(tr("operation.permanent_delete").into()),
                            ..Default::default()
                        }),
                        kind: WindowKind::Normal,
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            point(px(32.), px(44.)),
                            size(px(672.), px(410.)),
                        ))),
                        ..Default::default()
                    },
                    move |_, cx| cx.new(|_| probe),
                )
                .unwrap();
            cx.spawn(async move |cx| {
                Timer::after(Duration::from_millis(120)).await;
                let checked = cx.update(|cx| {
                    AnyWindowHandle::from(window).update(cx, |_, w, cx| {
                        w.draw(cx).clear();
                        let data = frame.borrow();
                        let mut previous = 0.0;
                        for (id, expected) in [
                            (
                                53480,
                                fm_settings::localization::format(
                                    "operation.recycle.confirm_many",
                                    &[("0", "2".into())],
                                ),
                            ),
                            (53481, tr("operation.recycle.removable_warning").into()),
                            (80000, files[0].path.display().to_string()),
                            (80001, files[1].path.display().to_string()),
                            (53477, tr("取消").into()),
                            (53476, tr("operation.permanent_delete").into()),
                        ] {
                            let node = &data.nodes[&NodeId(id)].0;
                            assert_eq!(node.label(), Some(expected.as_str()));
                            let b = node.bounds().unwrap();
                            assert!(
                                b.x1 > b.x0 && b.y1 > b.y0 && b.y0 >= previous - 1.0,
                                "{id}: {b:?}"
                            );
                            if id != 53477 {
                                previous = b.y1;
                            }
                            eprintln!("{tag} {id} {expected} {b:?}");
                        }
                        assert!(data.focus_handles[&NodeId(53477)].is_focused(w));
                        assert!(!data.focus_handles[&NodeId(53476)].is_focused(w));
                        fs::write(base.join("ready"), b"ok").unwrap();
                    })
                });
                if visible && matches!(checked, Ok(Ok(()))) {
                    for _ in 0..1200 {
                        if base.join("continue").exists() {
                            break;
                        }
                        Timer::after(Duration::from_millis(100)).await;
                    }
                }
                let _ = cx.update(|cx| {
                    let ok = AnyWindowHandle::from(window).update(cx, |_, w, cx| {
                        w.dispatch_event(
                            PlatformInput::KeyDown(KeyDownEvent {
                                keystroke: Keystroke {
                                    key: "enter".into(),
                                    key_char: None,
                                    modifiers: Modifiers::default(),
                                },
                                is_held: false,
                            }),
                            cx,
                        );
                        let hub = ops.read(cx);
                        !hub.busy
                            && hub.operation_policy.pending_delete().is_none()
                            && files
                                .iter()
                                .all(|f| fs::read(&f.path).unwrap() == b"owned test data")
                    });
                    done.set(matches!(checked, Ok(Ok(()))) && matches!(ok, Ok(true)));
                    let _ = AnyWindowHandle::from(window).update(cx, |_, w, _| w.remove_window());
                    cx.quit();
                });
            })
            .detach();
        });
    fm_application::shutdown_index_background();
    index.shutdown(Duration::from_secs(30)).unwrap();
    assert!(success.get(), "Cancel must keep both files");
}
