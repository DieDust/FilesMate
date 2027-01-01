//! Run in its own process with an empty FM_LAUNCHER_KEYS_ROOT and one FM_LAUNCHER_LANG.
//! Real quick card and editor, deterministic rows, no global hotkey or external launches.
use crate::search_ui::{QuickRow, SearchPanel};
use crate::*;
use ::core::prelude::v1::test;
use std::cell::Cell;
use std::rc::Rc;

struct LauncherKeys {
    panel: Entity<SearchPanel>,
    entries: Vec<fm_contracts::Entry>,
    theme: Entity<ThemeSnapshot>,
    opened: Rc<Cell<Option<usize>>>,
}

impl Render for LauncherKeys {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = crate::semantic::frame(1, self.theme.read(cx).clone());
        let rows = self
            .entries
            .iter()
            .enumerate()
            .map(|(i, entry)| {
                let opened = self.opened.clone();
                QuickRow {
                    file: entry.file.clone(),
                    actor_index: i,
                    is_dir: false,
                    entry: entry.clone(),
                    key: format!("result-{i}"),
                    title: entry.name.clone(),
                    kind: "txt".into(),
                    location: entry.file.path.display().to_string(),
                    title_matches: vec![],
                    selected: i == 0,
                    icon: None,
                    open: Some(Rc::new(move |_, _| {
                        assert!(opened.replace(Some(i)).is_none());
                    })),
                    select: Some(Rc::new(|_, _| {})),
                    excerpt: None,
                    context: None,
                    narrow: None,
                    click: None,
                    reveal: None,
                    copy_path: None,
                    open_with: None,
                    properties: None,
                }
            })
            .collect::<Vec<_>>();
        let status = crate::host_search::QuickResultStatus {
            total: rows.len(),
            presented: rows.len(),
            loading: false,
            partial: false,
            index_progress: Default::default(),
            session: 31,
            ticket: Some(fm_contracts::Ticket {
                session: 31,
                lane: fm_contracts::Lane::Query,
                generation: 1,
            }),
            revision: Some(1),
            query_generation: 1,
            view_query_generation: Some(1),
            primary_index: Some(0),
        };
        div()
            .size_full()
            .child(SearchPanel::render_quick_card_with_status(
                &self.panel,
                &frame,
                rows,
                &status,
                None,
                None,
                w,
                cx,
            ))
    }
}

#[test]
#[ignore = "Isolated GPUI window, needs a fresh profile and a Windows desktop"]
fn launcher_first_down_and_editor_space_in_real_quick_card() {
    let base = PathBuf::from(std::env::var_os("FM_LAUNCHER_KEYS_ROOT").unwrap());
    let lang = std::env::var("FM_LAUNCHER_LANG").unwrap();
    let language = fm_settings::localization::Language::ALL
        .into_iter()
        .find(|l| l.tag() == lang)
        .unwrap();
    assert!(
        base.is_absolute() && base.is_dir() && std::fs::read_dir(&base).unwrap().next().is_none()
    );
    for dir in ["sample", "target", "settings", "data"] {
        std::fs::create_dir(base.join(dir)).unwrap();
    }
    fm_application::configure_index_read_scope(fm_application::ReadScope::ordinary()).unwrap();
    fm_application::configure_data_directory(&base.join("data")).unwrap();
    let index =
        fm_application::compact_product_owner::Client::start_external_search_only().unwrap();
    fm_application::configure_product_index(index.clone()).unwrap();
    let sample = base.join("sample");
    let entries = (0..3)
        .map(|n| {
            let path = sample.join(format!("launcher-{n}.txt"));
            std::fs::write(&path, b"test").unwrap();
            fm_platform_windows::inspect(&path).unwrap()
        })
        .collect();
    let directories = DirectoryRuntime::new().unwrap();
    let initial = fm_platform_windows::locate(&sample).unwrap();
    let (store, mut loaded) = fm_settings::Store::open(base.join("settings"), None).unwrap();
    loaded.snapshot.preferences.navigation.initialized = true;
    loaded.snapshot.preferences.navigation.restore = false;
    loaded.snapshot.preferences.use_system_file_icons = false;
    loaded.snapshot.preferences.language = Some(language);
    // Test menu exposure only. The fixture must not launch any real program.
    let mut tools = fm_settings::external_tools::preset(r"C:\Fixture\CitePix.exe");
    tools[3].enabled = false;
    loaded.snapshot.preferences.external_tools = tools;
    fm_settings::localization::set_current(language);
    let observed = Rc::new(Cell::new(false));
    let done = observed.clone();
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
                    ops,
                    None,
                    false, // The launcher owns an independent, global search panel.
                    None,
                    Some(directories),
                    Some(initial),
                    cx,
                )
            });
            let panel = host.read(cx).search_panel.clone();
            let editor = panel.read(cx).query.clone();
            panel.update(cx, |p, cx| {
                p.set_active(true, cx);
                p.quick_actions(host.downgrade(), None, None, None, cx);
                SearchPanel::set_text(&p.query, "launcher", cx);
                p.committed = Some(p.snapshot(cx));
            });
            let opened = Rc::new(Cell::new(None));
            let probe = LauncherKeys {
                panel: panel.clone(),
                entries,
                theme,
                opened: opened.clone(),
            };
            let window = cx
                .open_window(
                    WindowOptions {
                        focus: false,
                        show: false,
                        kind: WindowKind::Normal,
                        ..Default::default()
                    },
                    move |_, cx| cx.new(|_| probe),
                )
                .unwrap();
            window
                .update(cx, |_, w, cx| w.focus(&editor.read(cx).focus))
                .unwrap();
            cx.spawn(async move |cx| {
                Timer::after(Duration::from_millis(50)).await;
                let verified = cx.update(|cx| {
                    AnyWindowHandle::from(window).update(cx, |_, w, cx| {
                        w.draw(cx).clear();
                        let check = |index, active, preview, w: &Window, cx: &App| {
                            let p = panel.read(cx);
                            let highlighted: Vec<_> = (0..3)
                                .filter(|i| p.quick_visual_selected(&format!("result-{i}")))
                                .collect();
                            assert_eq!(p.committed.as_ref(), Some(&p.snapshot(cx)));
                            assert_eq!(p.quick_interaction.rows.len(), 3);
                            assert_eq!(highlighted, vec![index]);
                            assert_eq!(p.quick_list_active(w, cx), active);
                            assert_eq!(p.quick_side_open(cx), preview);
                            assert!(editor.read(cx).focus.is_focused(w));
                        };
                        check(0, false, false, w, cx);
                        for (key, row, active, preview) in [
                            ("space", 0, false, false),
                            ("down", 1, true, false),
                            ("right", 1, true, true),
                            ("left", 1, true, false),
                            ("space", 1, true, true),
                            ("space", 1, true, false),
                            ("down", 2, true, false),
                            ("up", 1, true, false),
                            ("enter", 1, true, false),
                        ] {
                            w.dispatch_event(
                                PlatformInput::KeyDown(KeyDownEvent {
                                    keystroke: Keystroke {
                                        key: key.into(),
                                        key_char: None,
                                        modifiers: Modifiers::default(),
                                    },
                                    is_held: false,
                                }),
                                cx,
                            );
                            w.draw(cx).clear();
                            if key == "right" {
                                let p = panel.read(cx);
                                assert!(p.quick_actions_open(cx));
                                let frame = p.frame.as_ref().unwrap().borrow();
                                let labels = frame.nodes.values()
                                    .filter_map(|(node,_)| node.label())
                                    .filter(|s| s.starts_with("CitePix"))
                                    .collect::<Vec<_>>();
                                // Text files hide image-only commands and the fourth is disabled.
                                let expected = format!("CitePix · {}", fm_settings::localization::tr("tool.cite_translate"));
                                assert_eq!(labels, [expected.as_str()]);
                            } else {
                                check(row, active, preview, w, cx);
                            }
                            eprintln!(
                                "{lang} key={key} row={} explicit={active} preview={preview}",
                                row + 1
                            );
                        }
                    })
                });
                let _ = cx.update(|cx| {
                    done.set(matches!(verified, Ok(Ok(()))) && opened.get() == Some(1));
                    let _ = host.read(cx);
                    let _ = AnyWindowHandle::from(window).update(cx, |_, w, _| w.remove_window());
                    cx.quit();
                });
            })
            .detach();
        });
    fm_application::shutdown_index_background();
    index.shutdown(Duration::from_secs(30)).unwrap();
    assert!(observed.get(), "Enter must dispatch the second result only");
}
