//! Release the OS registration while another foreground window owns a full display.
//! Everything that changes the registration runs on its original message thread.
use super::*;
use crate::app_compatibility;
use windows::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::{
        ClientToScreen, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    },
    UI::{
        Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent},
        HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext},
        WindowsAndMessaging::*,
    },
};

const RECHECK: u32 = WM_APP + 0x45;
const HEARTBEAT_MS: u32 = 250;
const RETRY: Duration = Duration::from_secs(2);

fn fills_monitor(origin: POINT, client: RECT, screen: RECT) -> bool {
    client.right > 0
        && client.bottom > 0
        && origin.x == screen.left
        && origin.y == screen.top
        && origin.x.checked_add(client.right) == Some(screen.right)
        && origin.y.checked_add(client.bottom) == Some(screen.bottom)
}

fn excluded_class(class: &[u16]) -> bool {
    [
        "Progman",
        "WorkerW",
        "MultitaskingViewFrame",
        "Shell_TrayWnd",
        "Shell_SecondaryTrayWnd",
        "Flip3D",
    ]
    .iter()
    .any(|name| class.iter().copied().eq(name.encode_utf16()))
}

fn fullscreen_window(hwnd: HWND, own_pid: u32) -> bool {
    unsafe {
        if hwnd.0.is_null()
            || hwnd == GetDesktopWindow()
            || hwnd == GetShellWindow()
            || !IsWindowVisible(hwnd).as_bool()
            || IsIconic(hwnd).as_bool()
        {
            return false;
        }
        let mut pid = 0;
        if GetWindowThreadProcessId(hwnd, Some(&mut pid)) == 0 || pid == own_pid {
            return false;
        }
        // A maximized window can *extend* past all monitor edges. Compare its
        // client area (no frame or title bar) in the monitor's coordinates.
        let mut origin = POINT::default();
        let mut client = RECT::default();
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetClientRect(hwnd, &mut client).is_err()
            || !ClientToScreen(hwnd, &mut origin).as_bool()
            || !GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info)
                .as_bool()
            || !fills_monitor(origin, client, info.rcMonitor)
        {
            return false;
        }
        let mut class = [0u16; 256];
        let n = GetClassNameW(hwnd, &mut class);
        n > 0 && !excluded_class(&class[..n as usize])
    }
}

pub(super) fn fullscreen() -> bool {
    fullscreen_window(unsafe { GetForegroundWindow() }, std::process::id())
}

pub(super) fn wake(thread: u32) {
    if thread != 0 {
        let _ = unsafe { PostThreadMessageW(thread, RECHECK, WPARAM(0), LPARAM(0)) };
    }
}

// Out-of-context callbacks run on the thread which installed the hook.
// Post a signal only: never touch another application's input or window.
unsafe extern "system" fn foreground_changed(
    _: HWINEVENTHOOK,
    _: u32,
    _: HWND,
    _: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    wake(unsafe { GetCurrentThreadId() });
}

#[derive(Default)]
struct Watch {
    hook: HWINEVENTHOOK,
    timer: usize,
}
impl Watch {
    fn update(&mut self, mode: bool, retrying: bool) {
        unsafe {
            if mode && self.hook.0.is_null() {
                self.hook = SetWinEventHook(
                    EVENT_SYSTEM_FOREGROUND,
                    EVENT_SYSTEM_FOREGROUND,
                    None,
                    Some(foreground_changed),
                    0,
                    0,
                    WINEVENT_OUTOFCONTEXT,
                );
            } else if !mode && !self.hook.0.is_null() {
                let _ = UnhookWinEvent(std::mem::take(&mut self.hook));
            }
            // F11 / Alt+Enter can resize the same HWND without a focus event.
            // Also covers focus changes on systems where WinEvents are unavailable.
            if (mode || retrying) && self.timer == 0 {
                self.timer = SetTimer(None, 0, HEARTBEAT_MS, None);
            } else if !mode && !retrying && self.timer != 0 {
                let _ = KillTimer(None, std::mem::take(&mut self.timer));
            }
        }
    }
}
impl Drop for Watch {
    fn drop(&mut self) {
        self.update(false, false);
    }
}

impl Status {
    pub(super) fn blocked(&self) -> bool {
        app_compatibility::foreground_paused()
            || (self.game_mode.load(Ordering::Acquire) && (self.detect)())
    }
    fn monitor_foreground(&self) -> bool {
        self.game_mode.load(Ordering::Acquire) || app_compatibility::watch_apps()
    }
    fn update_pause_reason(&self) -> bool {
        let app = app_compatibility::foreground_paused();
        self.paused_by_app.store(app, Ordering::Release);
        app || (self.game_mode.load(Ordering::Acquire) && (self.detect)())
    }
    fn forget_pending(&self) {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
    }
    fn clear_error(&self) {
        self.error.lock().unwrap_or_else(|e| e.into_inner()).take();
    }
    fn release(&self) {
        if !self.registered.load(Ordering::Acquire) {
            return;
        }
        if unsafe { UnregisterHotKey(0, ID) } != 0 {
            self.registered.store(false, Ordering::Release);
            self.unregisters.fetch_add(1, Ordering::AcqRel);
            self.clear_error();
        } else {
            self.error(std::io::Error::last_os_error());
        }
    }
    fn acquire(&self) -> bool {
        if unsafe { RegisterHotKey(0, ID, self.binding.native_modifiers(), self.binding.key()) }
            == 0
        {
            self.error(std::io::Error::last_os_error());
            return false;
        }
        self.clear_error();
        self.registered.store(true, Ordering::Release);
        true
    }
}

pub(super) fn run(worker: &Status, ready: mpsc::SyncSender<()>) {
    // A private thread; changing its DPI context cannot affect GPUI windows.
    unsafe {
        let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let mut msg = MSG::default();
    unsafe {
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
    }
    worker
        .thread
        .store(unsafe { GetCurrentThreadId() }, Ordering::Release);
    let mut watch = Watch::default();
    watch.update(worker.monitor_foreground(), false);
    let paused = worker.update_pause_reason();
    worker.paused.store(paused, Ordering::Release);
    if worker.stop.load(Ordering::Acquire) || (!paused && !worker.acquire()) {
        worker.stopped.store(true, Ordering::Release);
        let _ = ready.send(());
        return;
    }
    let _ = ready.send(());
    let mut retry: Option<Instant> = None;
    while !worker.stop.load(Ordering::Acquire) && unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0
    {
        if worker.stop.load(Ordering::Acquire) {
            break;
        }
        let hotkey = msg.message == WM_HOTKEY
            && msg.wParam.0 == ID as usize
            && worker.binding.matches(msg.lParam.0);
        if !hotkey
            && msg.message != RECHECK
            && !(msg.message == WM_TIMER && msg.wParam.0 == watch.timer)
        {
            continue;
        }
        let mode = worker.monitor_foreground();
        let pause = worker.update_pause_reason();
        let was_paused = worker.paused.swap(pause, Ordering::AcqRel);
        if pause {
            worker.forget_pending();
            if !was_paused {
                worker.clear_error();
            }
            worker.release();
            retry = None;
        } else if !worker.registered.load(Ordering::Acquire) {
            // Never replay keys on return. Another program may have registered
            // this combination during the game. Let it keep it and retry later.
            if retry.is_none_or(|after| Instant::now() >= after) {
                retry = (!worker.acquire()).then(|| Instant::now() + RETRY);
            }
        } else if hotkey && !was_paused {
            worker.events.fetch_add(1, Ordering::AcqRel);
            *worker.pending.lock().unwrap_or_else(|e| e.into_inner()) =
                Some(Invocation::capture(0));
        }
        watch.update(mode, retry.is_some());
    }
    worker.release();
    worker.forget_pending();
    worker.registered.store(false, Ordering::Release);
    worker.paused.store(false, Ordering::Release);
    worker.paused_by_app.store(false, Ordering::Release);
    worker.stopped.store(true, Ordering::Release);
}

#[cfg(test)]
#[path = "game_mode_tests.rs"]
mod tests;
