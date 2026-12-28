use super::*;

#[test]
fn game_mode_compares_client_edges_on_the_foreground_monitor() {
    let screen = RECT {
        left: -2560,
        top: -180,
        right: 0,
        bottom: 1260,
    };
    let origin = POINT {
        x: screen.left,
        y: screen.top,
    };
    let client = RECT {
        left: 0,
        top: 0,
        right: 2560,
        bottom: 1440,
    };
    assert!(fills_monitor(origin, client, screen));
    assert!(!fills_monitor(POINT { x: 0, y: 0 }, client, screen));
    assert!(!fills_monitor(
        POINT { x: -2560, y: -148 },
        RECT {
            bottom: 1408,
            ..client
        },
        screen
    ));
    assert!(!fills_monitor(
        origin,
        RECT {
            bottom: 1400,
            ..client
        },
        screen
    ));
    assert!(!fills_monitor(
        origin,
        RECT {
            right: 2561,
            ..client
        },
        screen
    ));
    assert!(!fills_monitor(origin, RECT::default(), screen));
    assert!(!fills_monitor(
        POINT {
            x: i32::MAX,
            ..origin
        },
        client,
        screen
    ));
}

#[test]
fn game_mode_skips_shell_surfaces_and_invalid_windows() {
    for class in [
        "WorkerW",
        "Progman",
        "MultitaskingViewFrame",
        "Shell_TrayWnd",
        "Shell_SecondaryTrayWnd",
    ] {
        assert!(excluded_class(&class.encode_utf16().collect::<Vec<_>>()));
    }
    assert!(!excluded_class(
        &"ExampleGameWindow".encode_utf16().collect::<Vec<_>>()
    ));
    assert!(!fullscreen_window(HWND::default(), 0));
    assert!(!fullscreen_window(unsafe { GetDesktopWindow() }, 0));
    assert!(!fullscreen_window(unsafe { GetShellWindow() }, 0));
}

fn until(h: &Hotkey, f: impl Fn(&Snapshot) -> bool) -> Snapshot {
    let end = Instant::now() + Duration::from_secs(6);
    loop {
        let s = h.status().snapshot();
        if f(&s) {
            return s;
        }
        assert!(Instant::now() < end, "{s:?}");
        thread::sleep(Duration::from_millis(10));
    }
}

fn signal(h: &Hotkey) {
    let s = h.status();
    let b = s.binding;
    let keys = ((b.key() << 16) | (b.native_modifiers() & 0xf)) as isize;
    unsafe {
        PostThreadMessageW(
            s.snapshot().thread,
            WM_HOTKEY,
            WPARAM(ID as usize),
            LPARAM(keys),
        )
    }
    .unwrap();
}

#[test]
#[ignore = "Windows integration: requests a temporary unused Ctrl+Alt+Shift+F23 hotkey"]
fn game_mode_releases_real_registration_discards_pending_and_recovers_from_conflict() {
    static FULLSCREEN: AtomicBool = AtomicBool::new(false);
    let b = Binding::parse("Ctrl+Alt+Shift+F23").unwrap();
    let mut app = Hotkey::start_guarded(b, true, || FULLSCREEN.load(Ordering::Acquire)).unwrap();
    assert!(app.status().snapshot().registered);
    signal(&app);
    until(&app, |s| s.events == 1);
    FULLSCREEN.store(true, Ordering::Release);
    // A WM_HOTKEY was already posted before the foreground notification.
    assert!(!app.take_request());
    signal(&app);
    let paused = until(&app, |s| s.paused && !s.registered && s.unregisters == 1);
    assert_eq!(paused.events, 1);
    assert!(paused.error.is_none());
    let mut other = Hotkey::start_with(b).unwrap();
    assert!(other.status().snapshot().registered);
    FULLSCREEN.store(false, Ordering::Release);
    wake(paused.thread);
    until(&app, |s| {
        !s.paused && !s.registered && s.error_code == Some(1409)
    });
    assert!(other.status().snapshot().registered);
    other.stop();
    let resumed = until(&app, |s| s.registered && !s.paused && s.error.is_none());
    assert_eq!(paused.binding, resumed.binding);
    assert!(!app.take_request());
    signal(&app);
    until(&app, |s| s.events == 2);
    assert!(app.take_request());
    app.stop();
    assert_eq!(app.status().snapshot().unregisters, 2);
}

#[test]
#[ignore = "Windows integration: requests a temporary unused Ctrl+Alt+Shift+F24 hotkey"]
fn game_mode_handles_fullscreen_start_runtime_changes_and_shutdown() {
    static FULLSCREEN: AtomicBool = AtomicBool::new(true);
    let b = Binding::parse("Ctrl+Alt+Shift+F24").unwrap();
    let mut app = Hotkey::start_guarded(b, true, || FULLSCREEN.load(Ordering::Acquire)).unwrap();
    let initial = app.status().snapshot();
    assert!(initial.paused && !initial.registered && !initial.stopped && initial.error.is_none());
    app.set_game_mode(false);
    until(&app, |s| !s.paused && s.registered);
    app.set_game_mode(true);
    until(&app, |s| s.paused && !s.registered);
    // Same HWND changes client size, without a foreground event.
    FULLSCREEN.store(false, Ordering::Release);
    until(&app, |s| !s.paused && s.registered);
    FULLSCREEN.store(true, Ordering::Release);
    until(&app, |s| s.paused && !s.registered);
    let mut other = Hotkey::start_with(b).unwrap();
    assert!(other.status().snapshot().registered);
    app.stop();
    assert!(app.status().snapshot().stopped);
    assert!(other.status().snapshot().registered);
    assert!(!app.take_request());
    other.stop();
}

/// Real HWNDs but no keyboard injection or foreground changes. Another process
/// probes the system registration while the foreground selection is controlled.
#[test]
#[ignore = "Windows desktop integration using transparent non-activating windows and F22"]
fn game_mode_borderless_window_and_second_process() {
    use std::sync::atomic::AtomicIsize;
    use windows::{Win32::Foundation::COLORREF, core::w};
    static FOREGROUND: AtomicIsize = AtomicIsize::new(0);
    let binding = Binding::parse("Ctrl+Alt+Shift+F22").unwrap();
    const CHILD: &str = "FM_TEST_CHECK_F22_RELEASE";
    if let Ok(expected) = std::env::var(CHILD) {
        let mut other = Hotkey::start_with(binding).unwrap();
        let state = other.status().snapshot();
        if expected == "free" {
            assert!(state.registered, "{state:?}");
        } else {
            assert_eq!(state.error_code, Some(1409), "{state:?}");
        }
        other.stop();
        return;
    }
    fn probe(availability: &str) {
        use std::os::windows::process::CommandExt;
        let module = module_path!().split_once("::").unwrap().1;
        let name = format!("{module}::game_mode_borderless_window_and_second_process");
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &name, "--ignored", "--nocapture"])
            .creation_flags(0x08000000)
            .env(CHILD, availability)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&result.stdout);
        assert!(
            result.status.success() && text.contains("1 passed"),
            "{result:?}"
        );
    }
    struct Window(HWND);
    impl Drop for Window {
        fn drop(&mut self) {
            unsafe {
                let _ = DestroyWindow(self.0);
            }
        }
    }
    unsafe {
        let previous = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        assert!(
            GetMonitorInfoW(
                MonitorFromWindow(GetDesktopWindow(), MONITOR_DEFAULTTONEAREST),
                &mut info
            )
            .as_bool()
        );
        let screen = info.rcMonitor;
        let width = screen.right - screen.left;
        let height = screen.bottom - screen.top;
        let make = |style| {
            let w = Window(
                CreateWindowExW(
                    WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT | WS_EX_LAYERED,
                    w!("STATIC"),
                    w!("FilesMate fullscreen test"),
                    style,
                    screen.left,
                    screen.top,
                    width,
                    height,
                    None,
                    None,
                    None,
                    None,
                )
                .unwrap(),
            );
            SetLayeredWindowAttributes(w.0, COLORREF(0), 0, LWA_ALPHA).unwrap();
            let _ = ShowWindow(w.0, SW_SHOWNOACTIVATE);
            w
        };
        let borderless = make(WS_POPUP);
        let maximized = make(WS_OVERLAPPEDWINDOW | WS_MAXIMIZE);
        assert!(fullscreen_window(borderless.0, 0));
        assert!(!fullscreen_window(borderless.0, std::process::id()));
        assert!(!fullscreen_window(maximized.0, 0));
        FOREGROUND.store(maximized.0.0 as isize, Ordering::Release);
        let mut app = Hotkey::start_guarded(binding, true, || {
            fullscreen_window(HWND(FOREGROUND.load(Ordering::Acquire) as *mut _), 0)
        })
        .unwrap();
        assert!(app.status().snapshot().registered);
        probe("busy");
        FOREGROUND.store(borderless.0.0 as isize, Ordering::Release);
        wake(app.status().snapshot().thread);
        until(&app, |s| s.paused && !s.registered);
        probe("free");
        SetWindowPos(
            borderless.0,
            None,
            0,
            0,
            width - 50,
            height - 50,
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
        )
        .unwrap();
        until(&app, |s| !s.paused && s.registered);
        probe("busy");
        SetWindowPos(
            borderless.0,
            None,
            0,
            0,
            width,
            height,
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
        )
        .unwrap();
        until(&app, |s| s.paused && !s.registered);
        FOREGROUND.store(maximized.0.0 as isize, Ordering::Release);
        wake(app.status().snapshot().thread);
        until(&app, |s| !s.paused && s.registered);
        app.stop();
        probe("free");
        let _ = SetThreadDpiAwarenessContext(previous);
    }
}
