use super::PaletteMode;
use crate::*;
use ::core::prelude::v1::test;

#[test]
#[ignore = "Creates an isolated FilesMate window and drives its GPUI key dispatch"]
fn palette_shortcuts_focus_the_query_after_render() {
    let base = PathBuf::from(std::env::var_os("FM_PALETTE_QA_ROOT").expect("owned QA directory"));
    assert!(base.is_absolute() && base.is_dir());
    for name in ["sample", "target", "settings", "data"] {
        std::fs::create_dir(base.join(name)).unwrap();
    }

    fm_application::configure_index_read_scope(fm_application::ReadScope::ordinary()).unwrap();
    fm_application::configure_data_directory(&base.join("data")).unwrap();
    let index = fm_application::compact_product_owner::Client::start_external_search_only().unwrap();
    fm_application::configure_product_index(index.clone()).unwrap();
    let sample = base.join("sample");
    let directories = DirectoryRuntime::new().unwrap();
    let initial = fm_platform_windows::locate(&sample).unwrap();
    let (store, mut loaded) = fm_settings::Store::open(base.join("settings"), None).unwrap();
    loaded.snapshot.preferences.navigation.initialized = true;
    loaded.snapshot.preferences.navigation.restore = false;
    loaded.snapshot.preferences.use_system_file_icons = false;
    let observed = std::rc::Rc::new(std::cell::RefCell::new(None));
    let result = observed.clone();

    Application::new().with_assets(ui_icons::Assets).run(move |cx| {
        let theme = cx.new(|_| loaded.snapshot.preferences.theme(loaded.snapshot.revision));
        let preferences = cx.new(|_| settings::State::new(store, loaded, theme.clone()));
        cx.set_global(settings::Shared(preferences));
        let operations = cx.new(|cx| OperationHub::new(vec![sample.clone()], false, cx));
        let host = cx.new(|cx| Browser::for_tab_gpui_fixture(
            sample, base.clone(), base.join("target"), theme, operations, None, true, None,
            Some(directories), Some(initial), cx,
        ));
        let root = host.clone();
        let window = cx.open_window(WindowOptions {
            focus: false,
            show: false,
            kind: WindowKind::Normal,
            ..Default::default()
        }, move |_, _| root).unwrap();
        window.update(cx, |browser, window, _| {
            browser.native_handle = host_search::native_window_handle(window);
            browser.session_window = Some(window.window_handle());
            window.focus(&browser.focus);
        }).unwrap();
        cx.spawn(async move |cx| {
            Timer::after(Duration::from_millis(40)).await;
            let checked = cx.update(|cx| AnyWindowHandle::from(window).update(cx, |_, w, cx| {
                w.draw(cx).clear();
                let steps = [
                    ("j", true, Some(PaletteMode::FrecencyJump)),
                    ("k", true, Some(PaletteMode::Commands)),
                    ("tab", false, Some(PaletteMode::FrecencyJump)),
                    ("escape", false, None),
                    ("k", true, Some(PaletteMode::Commands)),
                ];
                for (key, control, mode) in steps {
                    w.dispatch_event(PlatformInput::KeyDown(KeyDownEvent {
                        keystroke: Keystroke {
                            key: key.into(),
                            key_char: None,
                            modifiers: Modifiers { control, ..Modifiers::default() },
                        },
                        is_held: false,
                    }), cx);
                    w.draw(cx).clear();
                    let palette = &host.read(cx).command_palette;
                    if palette.open.then_some(palette.mode) != mode {
                        return Err(format!("Unexpected palette route after {key}"));
                    }
                    if palette.open && !palette.input.read(cx).focus.is_focused(w) {
                        return Err(format!("The input lost focus after {key}"));
                    }
                }
                Ok(())
            }));
            *result.borrow_mut() = Some(checked);
            let _ = cx.update(|cx| {
                let _ = AnyWindowHandle::from(window).update(cx, |_, w, _| w.remove_window());
                cx.quit();
            });
        }).detach();
    });

    fm_application::shutdown_index_background();
    index.shutdown(Duration::from_secs(30)).unwrap();
    observed.borrow_mut().take().unwrap().unwrap().unwrap().unwrap();
}
