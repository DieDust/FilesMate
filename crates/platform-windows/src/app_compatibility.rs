//! Process-local preferences shared by the file dialog and hotkey workers.
use fm_contracts::app_compatibility::{AppRules, DialogMode, executable_key};
use std::{
    cell::RefCell,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    sync::{
        LazyLock, RwLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{HANDLE, HWND},
        System::Threading::{
            OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        },
        UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
    },
    core::PWSTR,
};

static RULES: LazyLock<RwLock<AppRules>> = LazyLock::new(|| RwLock::new(AppRules::default()));
static WATCH_APPS: AtomicBool = AtomicBool::new(false);

/// Return true only when workers need to re-evaluate the foreground.
pub fn configure(next: &AppRules) -> bool {
    if *RULES.read().unwrap_or_else(|e| e.into_inner()) == *next {
        return false;
    }
    *RULES.write().unwrap_or_else(|e| e.into_inner()) = next.clone();
    WATCH_APPS.store(next.has_pauses(), Ordering::Release);
    true
}

pub(super) fn watch_apps() -> bool {
    WATCH_APPS.load(Ordering::Acquire)
}

fn image_key(handle: HANDLE) -> Option<String> {
    // Prefer a small stack buffer. Retry long image paths without resolving
    // network paths, reading version resources or retaining process handles.
    fn read(h: HANDLE, buf: &mut [u16]) -> Option<String> {
        let mut count = buf.len() as u32;
        unsafe {
            QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut count)
        }
        .ok()?;
        let name = buf
            .get(..count as usize)?
            .rsplit(|c| *c == b'\\' as u16)
            .next()?;
        executable_key(&String::from_utf16(name).ok()?)
    }
    read(handle, &mut [0; 512]).or_else(|| read(handle, &mut vec![0; 32768]))
}

pub(super) fn dialog_mode(process: HANDLE) -> Option<DialogMode> {
    let key = image_key(process)?;
    let mode = RULES
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
        .unwrap_or_default()
        .dialogs;
    (mode != DialogMode::System).then_some(mode)
}

struct Foreground {
    pid: u32,
    window: isize,
    checked: Instant,
    name: Option<String>,
}

thread_local! {
    static LAST: RefCell<Option<Foreground>> = const { RefCell::new(None) };
}

fn foreground_image(pid: u32) -> Option<String> {
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let owner = unsafe { OwnedHandle::from_raw_handle(process.0) };
    image_key(HANDLE(owner.as_raw_handle()))
}

fn paused_for_window(window: HWND, own_pid: u32) -> bool {
    let mut pid = 0;
    if window.is_invalid()
        || unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) } == 0
        || pid == 0
        || pid == own_pid
    {
        return false;
    }
    LAST.with_borrow_mut(|last| {
        let raw = window.0 as isize;
        // The hotkey timer ticks four times a second. Cache only the image name
        // (not the decision) and bound reuse in case both HWND and PID recycle.
        if last.as_ref().is_none_or(|v| {
            v.pid != pid || v.window != raw || v.checked.elapsed() > Duration::from_secs(3)
        }) {
            *last = Some(Foreground {
                pid,
                window: raw,
                checked: Instant::now(),
                name: foreground_image(pid),
            });
        }
        last.as_ref()
            .and_then(|v| v.name.as_deref())
            .is_some_and(|name| {
                RULES
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(name)
                    .is_some_and(|r| r.pause_launcher)
            })
    })
}

pub(super) fn foreground_paused() -> bool {
    watch_apps() && paused_for_window(unsafe { GetForegroundWindow() }, std::process::id())
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_contracts::app_compatibility::Rule;
    use windows::Win32::System::Threading::GetCurrentProcess;

    // Run alone with a stable foreground window. The test does not activate a
    // window, send any keystrokes, or modify the foreground application's state.
    #[test]
    #[ignore = "interactive Windows desktop, temporary Ctrl+Alt+Shift+F21 registration"]
    fn windowed_rule_releases_and_restores_the_real_hotkey_without_game_mode() {
        use crate::quick_hotkey::{Binding, Hotkey};
        use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
        let window = unsafe { GetForegroundWindow() };
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
        let name = foreground_image(pid).expect("test needs a readable foreground window");
        let binding = Binding::parse("Ctrl+Alt+Shift+F21").unwrap();
        let mut hotkey = Hotkey::start_with_game_mode(binding, false).unwrap();
        assert!(hotkey.status().snapshot().registered);
        let mut rules = AppRules::default();
        assert!(rules.set(
            &name,
            Rule {
                pause_launcher: true,
                ..Rule::default()
            }
        ));
        for paused in [true, false] {
            if !paused {
                rules = AppRules::default();
            }
            assert!(configure(&rules));
            hotkey.refresh_app_rules();
            let until = Instant::now() + Duration::from_secs(3);
            loop {
                let s = hotkey.status().snapshot();
                if s.paused_by_app == paused && s.paused == paused && s.registered != paused {
                    assert!(s.error.is_none());
                    assert_eq!(s.unregisters, 1);
                    break;
                }
                assert!(Instant::now() < until, "{s:?}");
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        hotkey.stop();
        assert_eq!(hotkey.status().snapshot().unregisters, 2);
    }

    #[test]
    fn image_rules_follow_live_settings_without_a_service_restart() {
        let me = unsafe { GetCurrentProcess() };
        let name = foreground_image(std::process::id()).unwrap();
        assert_eq!(image_key(me).as_deref(), Some(name.as_str()));
        assert_eq!(dialog_mode(me), Some(DialogMode::Inherit));
        let mut rules = AppRules::default();
        for (mode, expected) in [
            (DialogMode::System, None),
            (DialogMode::Shortcuts, Some(DialogMode::Shortcuts)),
            (DialogMode::FilesMate, Some(DialogMode::FilesMate)),
        ] {
            assert!(rules.set(
                &name,
                Rule {
                    dialogs: mode,
                    pause_launcher: true
                }
            ));
            assert!(configure(&rules));
            assert!(!configure(&rules));
            assert!(watch_apps());
            assert_eq!(dialog_mode(me), expected);
        }
        assert!(configure(&AppRules::default()));
        assert!(!watch_apps());
        assert_eq!(dialog_mode(me), Some(DialogMode::Inherit));
    }
}
