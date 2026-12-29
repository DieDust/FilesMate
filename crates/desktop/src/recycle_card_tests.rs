//! Real GPUI replay of pending, complete, partial and rejected Recycle cards.
//! One process per language. Receipts are synthetic, no file operations are sent.
use super::*;
use ::core::prelude::v1::test;
use fm_contracts::{CommandOrigin, ItemReceipt, OPERATION_SCHEMA, OperationIntent};
use std::fs;

struct BatchCards {
    host: Entity<Browser>,
    frame: semantic::Frame,
    cards: Vec<Notice>,
}

impl Render for BatchCards {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut columns = div().size_full().p(px(18.)).flex().gap(px(18.)).bg(rgb(self
            .frame
            .borrow()
            .theme
            .canvas));
        for group in self.cards.chunks(3) {
            let mut col = div().flex().flex_col().gap(px(15.));
            for card in group {
                col = col.child(self.host.update(cx, |host, cx| {
                    host.render_file_notice(card.clone(), 352., &self.frame, cx)
                }));
            }
            columns = columns.child(col);
        }
        columns
    }
}

fn notices(sample: &std::path::Path) -> Vec<Notice> {
    let target = fm_platform_windows::locate(sample).unwrap();
    let mut sources = Vec::new();
    for index in 0..72 {
        let path = sample.join(format!("AsideInstaller-1.0.{index}-x64.exe"));
        fs::File::create_new(&path).unwrap();
        sources.push(fm_platform_windows::locate(&path).unwrap());
    }
    let request = FileRequest {
        schema: OPERATION_SCHEMA,
        command: FileCommand::Recycle,
        captured: OperationIntent {
            id: 1,
            origin: CommandOrigin::Keyboard,
            kind: OperationKind::Copy,
            sources,
            target,
        },
    };
    let mut pending = State::default();
    pending.started(&request);
    let mut cards = vec![pending.cards[0].clone()];
    for done in [72, 18] {
        let mut state = State::default();
        state.started(&request);
        let report = FileReport { operation: 1, command: FileCommand::Recycle,
            items: request.captured.sources.iter().enumerate().map(|(item,source)| ItemReceipt {
                item, source:Some(source.clone()), destination:None, source_removed:item<done, undoable:item<done,
                state: if item<done {ItemState::Complete} else {
                    ItemState::Failed("complete Recycle/Undo lifecycle exceeds durable history reservation; no recycling".into())
                },
            }).collect(), undo_depth:1, changed:vec![] };
        state.finish(&report, Some(&request), true);
        let card = state.cards.remove(0);
        if done == 18 {
            assert_eq!(card.details, tr("operation.recycle.history_capacity"));
            assert!(card.title.contains("18/72") && card.retry.is_none() && card.error);
        } else {
            assert!(card.complete && !card.error);
        }
        cards.push(card);
    }
    let limit = fm_contracts::DIRECTORY_OPERATION_LIMIT;
    for error in [
        format!(
            "{} selected; operation limit {limit}; no partial execution",
            limit + 1
        ),
        "captured sources exceed bounded message; no partial execution".to_owned(),
    ] {
        let mut state = State::default();
        state.error(
            2,
            crate::operation_feedback_model::recycle_capture_error(error),
        );
        cards.push(state.cards.remove(0));
    }
    assert!(cards[3].details.contains(&limit.to_string()));
    assert_eq!(cards[4].details, tr("operation.recycle.path_limit"));
    cards
}

#[test]
#[ignore = "Use a fresh FM_CARD_TEST_ROOT and one FM_CARD_LANG per Windows process"]
fn recycle_batch_cards_on_windows() {
    use fm_platform_windows::accessibility::NodeId;
    use std::{cell::Cell, rc::Rc};
    let base = PathBuf::from(std::env::var_os("FM_CARD_TEST_ROOT").unwrap());
    assert!(base.is_absolute() && base.is_dir() && fs::read_dir(&base).unwrap().next().is_none());
    let tag = std::env::var("FM_CARD_LANG").unwrap();
    let visible = std::env::var_os("FM_CARD_VISUAL").is_some();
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
    fm_settings::localization::set_current(lang);
    let cards = notices(&sample);
    let details: Vec<_> = cards[2..]
        .iter()
        .map(|card| (notice_node(card.order) + 4, card.details.clone()))
        .collect();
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
            let frame = semantic::frame(1, theme.read(cx).clone());
            host.update(cx, |host, _| host.accessibility_frame = Some(frame.clone()));
            let probe = BatchCards {
                host,
                frame: frame.clone(),
                cards,
            };
            let window = cx
                .open_window(
                    WindowOptions {
                        focus: false,
                        show: visible,
                        titlebar: Some(TitlebarOptions {
                            title: Some(format!("FilesMate QA {tag}").into()),
                            ..Default::default()
                        }),
                        kind: WindowKind::Normal,
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            point(px(32.), px(44.)),
                            size(px(782.), px(650.)),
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
                        for (id, expected) in &details {
                            let node = &data.nodes[&NodeId(*id)].0;
                            assert_eq!(node.label(), Some(expected.as_str()));
                            let b = node.bounds().unwrap();
                            assert!(b.x1 > b.x0 && b.y1 > b.y0 && b.y1 - b.y0 <= 82.5, "{b:?}");
                            eprintln!("{tag} {expected} {b:?}");
                        }
                        fs::write(base.join("ready"), b"ok").unwrap();
                    })
                });
                if visible && matches!(checked, Ok(Ok(()))) {
                    for _ in 0..600 {
                        if base.join("continue").exists() {
                            break;
                        }
                        Timer::after(Duration::from_millis(100)).await;
                    }
                }
                let _ = cx.update(|cx| {
                    done.set(matches!(checked, Ok(Ok(()))));
                    let _ = AnyWindowHandle::from(window).update(cx, |_, w, _| w.remove_window());
                    cx.quit();
                });
            })
            .detach();
        });
    fm_application::shutdown_index_background();
    index.shutdown(Duration::from_secs(30)).unwrap();
    assert!(success.get(), "Batch notice layout must fit");
}
