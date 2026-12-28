//! Simulated PnP receipts only. These tests never request removal of a physical device.
use super::*;
use ::core::prelude::v1::test;
use std::fs;

fn refused(reason: Rejection, veto: i32) -> Outcome {
    Err(Failure::Windows {
        code: 23,
        veto: Some(veto),
        reason,
    })
}

fn cases() -> [(Option<Outcome>, &'static str); 11] {
    use Rejection::*;
    [
        (None, "drive.eject.working"),
        (Some(Ok(())), "drive.eject.done"),
        (Some(Err(Failure::Changed)), "drive.eject.changed"),
        (
            Some(Err(Failure::OwnedBusy("index"))),
            "drive.eject.owned_busy",
        ),
        (Some(refused(PendingClose, 2)), "drive.eject.pending"),
        (Some(refused(InUse, 5)), "drive.eject.busy"),
        (Some(refused(DeviceOrDriver, 7)), "drive.eject.driver"),
        (Some(refused(Power, 9)), "drive.eject.power"),
        (Some(refused(Denied, 12)), "drive.eject.denied"),
        (Some(refused(Other, 0)), "drive.eject.refused"),
        (Some(refused(Unsupported, 10)), "drive.eject.unsupported"),
    ]
}

#[test]
fn localized_receipts_keep_windows_errors_out_of_the_success_path() {
    use fm_settings::localization::{Language, lookup};
    for (result, key) in cases() {
        let expected = tr(key).replace("{code}", "23");
        assert_eq!(message(result), expected);
        for lang in Language::ALL {
            let value = lookup(lang, key).unwrap().replace("{code}", "23");
            assert!(!value.is_empty() && !value.contains(['{', '}']) && !value.contains("USBSTOR"));
            assert_ne!(key, value);
            let feedback = crate::operation_feedback_model::feedback(&value, None, false, true, "");
            assert_eq!(feedback.label, value);
            assert_eq!(feedback.details.is_some(), matches!(result, Some(Err(_))));
        }
    }
    assert_eq!(
        message(Some(refused(Rejection::Disconnected, 13))),
        tr("drive.eject.changed")
    );
}

#[test]
fn logs_distinguish_device_level_and_veto_without_an_instance_path() {
    let report = diagnostic(true, refused(Rejection::Unsupported, 10));
    assert_eq!(
        report,
        serde_json::json!({
            "event":"shell_drive_eject_rejected", "target":"usb_storage",
            "stage":"windows", "cm_status":23, "veto_type":10
        })
    );
    let report = diagnostic(false, Err(Failure::OwnedBusy("index")));
    assert_eq!(report["target"], "disk");
    assert_eq!(report["stage"], "index");
    assert!(report["veto_type"].is_null() && report["cm_status"].is_null());
    assert_eq!(diagnostic(false, Ok(()))["cm_status"], 0);
}

struct EjectPrompt {
    host: Entity<Browser>,
    frame: semantic::Frame,
}

impl Render for EjectPrompt {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let card = self.host.update(cx, |s, cx| {
            // Mirror Browser::render before building native accessible actions.
            s.accessibility_frame = Some(self.frame.clone());
            s.render_operation_notifications(&self.frame, w, cx)
        });
        div()
            .size_full()
            .bg(rgb(self.frame.borrow().theme.canvas))
            .child(card)
    }
}

#[test]
#[ignore = "Run in an isolated process for each FM_USB_LANG with a fresh FM_USB_TEST_ROOT"]
fn eject_status_in_real_window() {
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
    let directories = DirectoryRuntime::new().unwrap();
    let initial = fm_platform_windows::locate(&sample).unwrap();
    let (store, mut loaded) = fm_settings::Store::open(base.join("settings"), None).unwrap();
    loaded.snapshot.preferences.navigation.initialized = true;
    loaded.snapshot.preferences.navigation.restore = false;
    loaded.snapshot.preferences.use_system_file_icons = false;
    loaded.snapshot.preferences.language = Some(lang);
    fm_settings::localization::set_current(lang);
    fs::write(base.join("notes.txt"), crate::updates::current_notes()).unwrap();
    let report = diagnostic(true, refused(Rejection::Unsupported, 10));
    crate::debug_console::set_debug_mode(true);
    crate::debug_console::ingest_verbose_json(&report);
    let output = crate::debug_console::export_report_to(&base.join("report"), true, &[]).unwrap();
    crate::debug_console::set_debug_mode(false);
    let trace = fs::read_to_string(output.join("events.jsonl")).unwrap();
    let receipt = trace
        .lines()
        .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap())
        .find(|row| row["event"] == "shell_drive_eject_rejected")
        .unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(receipt["detail"].as_str().unwrap()).unwrap(),
        report
    );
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
            let probe = EjectPrompt {
                host: host.clone(),
                frame: frame.clone(),
            };
            let window = cx
                .open_window(
                    WindowOptions {
                        focus: false,
                        show: visible,
                        titlebar: Some(TitlebarOptions {
                            title: Some(tr("drive.eject").into()),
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
                let mut count = 0;
                for (result, key) in cases() {
                    let expected = tr(key).replace("{code}", "23");
                    let present = cx.update(|cx| {
                        host.update(cx, |s, cx| {
                            s.show_eject_status(Path::new("F:\\"), result, cx)
                        });
                        AnyWindowHandle::from(window).update(cx, |_, w, cx| {
                            w.draw(cx).clear();
                        })
                    });
                    if !matches!(present, Ok(Ok(()))) {
                        break;
                    }
                    Timer::after(Duration::from_millis(210)).await;
                    let checked = cx.update(|cx| {
                        AnyWindowHandle::from(window).update(cx, |_, w, cx| {
                            w.draw(cx).clear();
                            let s = host.read(cx);
                            assert_eq!(s.workspace_policy.home.message, expected);
                            assert_eq!(ops.read(cx).message, expected);
                            assert_eq!(s.compact_operation_feedback(cx).label, expected);
                            let data = frame.borrow();
                            let b = data
                                .nodes
                                .values()
                                .find_map(|(node, _)| {
                                    (node.label() == Some(expected.as_str()))
                                        .then(|| node.bounds())
                                        .flatten()
                                })
                                .unwrap_or_else(|| panic!("missing eject message for {tag} {key}"));
                            let size = w.viewport_size();
                            // Accessibility bounds are physical pixels, GPUI's viewport is logical.
                            let scale = f64::from(w.scale_factor());
                            eprintln!("{tag} {key} {expected} {b:?} {size:?} {scale}");
                            assert!(b.x1 > b.x0 && b.y1 > b.y0 && b.x0 >= 0. && b.y0 >= 0.);
                            assert!(
                                b.x1 <= f64::from(f32::from(size.width)) * scale + 1.
                                    && b.y1 <= f64::from(f32::from(size.height)) * scale + 1.
                            );
                            assert!(b.y1 - b.y0 < 82.0 * scale);
                        })
                    });
                    if !matches!(checked, Ok(Ok(()))) {
                        break;
                    }
                    count += 1;
                }
                if visible && count == cases().len() {
                    fs::write(base.join("ready"), b"ok").unwrap();
                    for i in 0..600 {
                        if base.join("continue").exists() {
                            break;
                        }
                        if i % 15 == 0 {
                            let _ = cx.update(|cx| {
                                host.update(cx, |s, cx| {
                                    s.show_eject_status(
                                        Path::new("F:\\"),
                                        Some(refused(Rejection::Unsupported, 10)),
                                        cx,
                                    )
                                });
                                let _ = AnyWindowHandle::from(window)
                                    .update(cx, |_, w, cx| w.draw(cx).clear());
                            });
                        }
                        Timer::after(Duration::from_millis(100)).await;
                    }
                }
                let _ = cx.update(|cx| {
                    done.set(count == cases().len());
                    let _ = AnyWindowHandle::from(window).update(cx, |_, w, _| w.remove_window());
                    cx.quit();
                });
            })
            .detach();
        });
    fm_application::shutdown_index_background();
    index.shutdown(Duration::from_secs(30)).unwrap();
    assert!(success.get());
}

#[cfg(feature = "native-search-default")]
fn source(base: &Path) -> std::path::PathBuf {
    let root = base.join("source");
    let storage = base.join("index");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("searchable-after-release.txt"), b"fixture").unwrap();
    fm_index::native_filename_index::build_directory(&root, &storage).unwrap();
    storage
}

#[cfg(feature = "native-search-default")]
#[test]
#[ignore = "publishes test sources in a process-global index, run separately"]
fn eject_releases_the_cached_sqlite_reader_only_on_the_target_volume() {
    use fm_application::lertaro_query;
    use fm_contracts::{Cancel, volume_reads};
    use std::os::windows::fs::OpenOptionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let fixture = tmp.path();
    let selected = fixture.join("selected");
    let peer = fixture.join("peer");
    let a = source(&selected);
    let b = source(&peer);
    let open = |path: &Path| {
        fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(path.join("filenames.sqlite"))
    };
    lertaro_query::publish_native_snapshots(&[a.clone(), b.clone()], 51).unwrap();
    assert_eq!(open(&a).unwrap_err().raw_os_error(), Some(32));
    assert_eq!(open(&b).unwrap_err().raw_os_error(), Some(32));
    let volumes = [selected];
    let _pause = volume_reads().pause(&volumes, &Cancel::default()).unwrap();
    lertaro_query::release_native_readers_on(&volumes).unwrap();
    drop(open(&a).expect("the cached SQLite connection must close during eject"));
    assert_eq!(open(&b).unwrap_err().raw_os_error(), Some(32));
    lertaro_query::publish_native_snapshots(&[], 51).unwrap();
}
