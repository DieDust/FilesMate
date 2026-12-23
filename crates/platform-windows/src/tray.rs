//! One process-owned notification icon. The invisible top-level owner receives
//! TaskbarCreated; message-only windows do not receive that broadcast.
mod menu_art;
pub use menu_art::{MenuAction, MenuRenderer};

use serde::Serialize;
use std::{
    cell::Cell,
    sync::{Arc, Mutex, atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU8, Ordering}},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows::{
    core::{PCWSTR, w},
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM},
        UI::{Shell::{ExtractIconExW, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
            NIM_SETFOCUS, NIM_SETVERSION, NOTIFYICON_VERSION_4, NOTIFYICONDATAW, Shell_NotifyIconW},
            WindowsAndMessaging::*},
    },
};
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(name: PCWSTR) -> HINSTANCE;
}

pub const CALLBACK_MESSAGE: u32 = WM_APP + 0x46;
pub const ICON_ID: u32 = 1;
pub const MENU_RESTORE: usize = 1;
pub const MENU_EXIT: usize = 2;
pub const MENU_SEARCH: usize = 3;
const RETRY_TIMER: usize = 1;
const TEXT_CHANGED: u32 = WM_APP + 0x47;
const VISIBILITY_CHANGED: u32 = WM_APP + 0x48;

/// The desktop supplies resource-backed text; the native thread owns Shell updates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Text {
    pub tooltip: &'static str,
    pub restore: &'static str,
    pub search: &'static str,
    pub exit: &'static str,
}

#[repr(u8)]
#[derive(Clone, Copy)]
pub enum LeftAction {
    RestoreWindow,
    OpenLauncher,
}

const NIN_SELECT: u32 = WM_USER;
const NIN_KEYSELECT: u32 = WM_USER + 1;

#[derive(Clone, Debug, Serialize)]
pub struct Snapshot {
    pub owner_window: isize,
    pub icon_id: u32,
    pub callback_message: u32,
    pub ready: bool,
    pub icon_alive: bool,
    pub stopped: bool,
    pub registrations: u32,
    pub unregisters: u32,
    pub taskbar_created: u32,
    pub error: Option<String>,
}
pub struct Status {
    hwnd: AtomicIsize,
    ready: AtomicBool,
    visible: AtomicBool,
    icon_alive: AtomicBool,
    stopped: AtomicBool,
    registrations: AtomicU32,
    unregisters: AtomicU32,
    taskbar_created: AtomicU32,
    error: Mutex<Option<String>>,
    stop: AtomicBool,
    restore: AtomicBool,
    search: AtomicBool,
    exit: AtomicBool,
    drive_change: AtomicBool,
    left_action: AtomicU8,
    text: Mutex<Text>,
}
impl Status {
    fn new(text: Text, visible: bool) -> Self {
        Self { hwnd: 0.into(), ready: false.into(), icon_alive: false.into(), stopped: false.into(),
            registrations: 0.into(), unregisters: 0.into(), taskbar_created: 0.into(),
            visible: visible.into(), error: Mutex::new(None), stop: false.into(), restore: false.into(), search: false.into(), exit: false.into(), drive_change: false.into(), left_action: 0.into(), text: Mutex::new(text) }
    }
    pub fn snapshot(&self) -> Snapshot {
        Snapshot { owner_window: self.hwnd.load(Ordering::Acquire), icon_id: ICON_ID,
            callback_message: CALLBACK_MESSAGE, ready: self.ready.load(Ordering::Acquire),
            icon_alive: self.icon_alive.load(Ordering::Acquire), stopped: self.stopped.load(Ordering::Acquire),
            registrations: self.registrations.load(Ordering::Acquire), unregisters: self.unregisters.load(Ordering::Acquire),
            taskbar_created: self.taskbar_created.load(Ordering::Acquire),
            error: self.error.lock().unwrap_or_else(|e| e.into_inner()).clone() }
    }
    fn error(&self, error: impl ToString) {
        *self.error.lock().unwrap_or_else(|e| e.into_inner()) = Some(error.to_string().chars().take(256).collect());
    }
}
pub struct Tray {
    status: Arc<Status>,
    thread: Option<JoinHandle<()>>,
}
impl Tray {
    pub fn start(text: Text) -> std::io::Result<Self> {
        Self::start_visible(text, true)
    }
    pub fn start_visible(text: Text, visible: bool) -> std::io::Result<Self> {
        Self::start_with_icons(text, visible, None)
    }
    /// Render on the notification thread only when the native popup is opened.
    pub fn start_with_icons(text: Text, visible: bool, render: Option<MenuRenderer>) -> std::io::Result<Self> {
        let status = Arc::new(Status::new(text, visible));
        let worker = status.clone();
        let thread = thread::Builder::new().name("fm-notification-icon".into()).spawn(move || {
            if let Err(error) = run(worker.clone(), render) { worker.error(error); }
            worker.ready.store(false, Ordering::Release);
            worker.hwnd.store(0, Ordering::Release);
            worker.stopped.store(true, Ordering::Release);
        })?;
        Ok(Self { status, thread: Some(thread) })
    }
    pub fn status(&self) -> Arc<Status> { self.status.clone() }
    pub fn take_drive_change(&self) -> bool { self.status.drive_change.swap(false, Ordering::AcqRel) }
    pub fn ready(&self) -> bool { self.status.ready.load(Ordering::Acquire) }
    pub fn set_visible(&self, visible: bool) {
        if self.status.visible.swap(visible, Ordering::AcqRel) == visible { return; }
        let hwnd = self.status.hwnd.load(Ordering::Acquire);
        if hwnd != 0 {
            let _ = unsafe { PostMessageW(Some(HWND(hwnd as *mut _)), VISIBILITY_CHANGED, WPARAM(0), LPARAM(0)) };
        }
    }
    pub fn set_left_action(&self, action: LeftAction) { self.status.left_action.store(action as u8, Ordering::Release); }
    pub fn set_text(&self, text: Text) {
        let mut current = self.status.text.lock().unwrap_or_else(|e| e.into_inner());
        if *current == text { return; }
        *current = text;
        drop(current);
        let hwnd = self.status.hwnd.load(Ordering::Acquire);
        if hwnd != 0 { let _ = unsafe { PostMessageW(Some(HWND(hwnd as *mut _)), TEXT_CHANGED, WPARAM(0), LPARAM(0)) }; }
    }
    /// Critical requests are atomics rather than a bounded queue: Exit is never dropped.
    pub fn take_requests(&self) -> (bool, bool, bool) {
        (self.status.restore.swap(false, Ordering::AcqRel), self.status.search.swap(false, Ordering::AcqRel), self.status.exit.swap(false, Ordering::AcqRel))
    }
    pub fn stop(&mut self) {
        self.status.stop.store(true, Ordering::Release);
        let hwnd = self.status.hwnd.load(Ordering::Acquire);
        if hwnd != 0 { let _ = unsafe { PostMessageW(Some(HWND(hwnd as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0)) }; }
        if let Some(thread) = self.thread.take() {
            // Shell calls must not hold the GPUI event loop indefinitely during shutdown.
            let end = Instant::now() + Duration::from_secs(2);
            while !thread.is_finished() && Instant::now() < end { thread::park_timeout(Duration::from_millis(5)); }
            if thread.is_finished() { let _ = thread.join(); }
            else { self.status.error("Notification icon cleanup exceeded its shutdown deadline"); }
        }
    }
}
impl Drop for Tray { fn drop(&mut self) { self.stop(); } }

struct Native {
    status: Arc<Status>,
    render: Option<MenuRenderer>,
    hwnd: Cell<HWND>,
    icon: HICON,
    added: Cell<bool>,
    version4: Cell<bool>,
    taskbar_created: u32,
}
impl Native {
    fn data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW { cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd.get(), uID: ICON_ID, ..Default::default() }
    }
    fn tip(&self, data: &mut NOTIFYICONDATAW) {
        let text = self.status.text.lock().unwrap_or_else(|e| e.into_inner()).tooltip;
        let mut offset = 0;
        for character in text.chars() {
            let mut encoded = [0; 2];
            let units = character.encode_utf16(&mut encoded);
            if offset + units.len() >= data.szTip.len() { break; }
            data.szTip[offset..offset + units.len()].copy_from_slice(units);
            offset += units.len();
        }
    }
    fn update_tip(&self) {
        if !self.added.get() { return; }
        let mut data = self.data();
        data.uFlags = NIF_TIP | NIF_SHOWTIP;
        self.tip(&mut data);
        if !unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) }.as_bool() {
            self.status.error("Windows notification tooltip could not be updated");
        }
    }
    fn remove(&self) {
        if self.added.replace(false) {
            let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &self.data()) };
            self.status.unregisters.fetch_add(1, Ordering::AcqRel);
        }
        self.status.ready.store(false, Ordering::Release);
    }
    fn add(&self) {
        self.remove();
        if self.status.stop.load(Ordering::Acquire) || !self.status.visible.load(Ordering::Acquire) { return; }
        let mut data = self.data();
        data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
        data.uCallbackMessage = CALLBACK_MESSAGE;
        data.hIcon = self.icon;
        self.tip(&mut data);
        if !unsafe { Shell_NotifyIconW(NIM_ADD, &data) }.as_bool() {
            self.status.error("Windows notification area is temporarily unavailable");
            return;
        }
        self.added.set(true);
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        self.version4.set(unsafe { Shell_NotifyIconW(NIM_SETVERSION, &data) }.as_bool());
        self.status.registrations.fetch_add(1, Ordering::AcqRel);
        *self.status.error.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.status.ready.store(true, Ordering::Release);
    }
    fn menu(&self, mut point: POINT) {
        if point.x == -1 && point.y == -1 { let _ = unsafe { GetCursorPos(&mut point) }; }
        let Ok(menu) = (unsafe { CreatePopupMenu() }) else { return; };
        let text = *self.status.text.lock().unwrap_or_else(|e| e.into_inner());
        let search: Vec<u16> = text.search.encode_utf16().chain(Some(0)).collect();
        let restore: Vec<u16> = text.restore.encode_utf16().chain(Some(0)).collect();
        let exit: Vec<u16> = text.exit.encode_utf16().chain(Some(0)).collect();
        // Both the menu and every icon copy have a single native-thread owner.
        let result = unsafe {
            AppendMenuW(menu, MF_STRING, MENU_RESTORE, PCWSTR(restore.as_ptr()))
                .and_then(|_| AppendMenuW(menu, MF_STRING, MENU_SEARCH, PCWSTR(search.as_ptr())))
                .and_then(|_| AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()))
                .and_then(|_| AppendMenuW(menu, MF_STRING, MENU_EXIT, PCWSTR(exit.as_ptr())))
        };
        let artwork = self.render.filter(|_| result.is_ok())
            .map(|render| menu_art::attach(menu, point, render));
        if result.is_ok() {
            let _ = unsafe { SetForegroundWindow(self.hwnd.get()) };
            let selected = unsafe { TrackPopupMenuEx(menu, (TPM_RETURNCMD | TPM_RIGHTBUTTON).0,
                point.x, point.y, self.hwnd.get(), None) }.0 as usize;
            self.command(selected);
            let _ = unsafe { PostMessageW(Some(self.hwnd.get()), WM_NULL, WPARAM(0), LPARAM(0)) };
        }
        let _ = unsafe { DestroyMenu(menu) };
        // Windows borrows each HBITMAP, including during nested menu messages.
        drop(artwork);
        let _ = unsafe { Shell_NotifyIconW(NIM_SETFOCUS, &self.data()) };
    }
    fn command(&self, command: usize) {
        match command {
            MENU_SEARCH => self.status.search.store(true, Ordering::Release),
            MENU_RESTORE => self.status.restore.store(true, Ordering::Release),
            MENU_EXIT => self.status.exit.store(true, Ordering::Release),
            _ => {},
        }
    }

    fn activate_icon(&self) {
        let open_search = self.status.left_action.load(Ordering::Acquire) == LeftAction::OpenLauncher as u8;
        self.command(if open_search { MENU_SEARCH } else { MENU_RESTORE });
    }
}
struct Icon(HICON, Arc<Status>);
impl Drop for Icon {
    fn drop(&mut self) {
        let _ = unsafe { DestroyIcon(self.0) };
        self.1.icon_alive.store(false, Ordering::Release);
    }
}
fn owned_icon() -> windows::core::Result<HICON> {
    use std::os::windows::ffi::OsStrExt;
    if let Ok(exe) = std::env::current_exe() {
        let path: Vec<u16> = exe.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut icon = HICON::default();
        let count = unsafe { ExtractIconExW(PCWSTR(path.as_ptr()), 0, None, Some(&mut icon), 1) };
        if count != 0 && !icon.is_invalid() { return Ok(icon); }
    }
    // Copy the shared fallback before taking ownership; never DestroyIcon a shared handle.
    unsafe { CopyIcon(LoadIconW(None, IDI_APPLICATION)?) }
}
fn run(status: Arc<Status>, render: Option<MenuRenderer>) -> windows::core::Result<()> {
    let instance = unsafe { GetModuleHandleW(PCWSTR::null()) };
    let class: Vec<u16> = format!("FilesMate.Rust.Tray.{}", std::process::id()).encode_utf16().chain(Some(0)).collect();
    let icon = Icon(owned_icon()?, status.clone());
    status.icon_alive.store(true, Ordering::Release);
    let native = Box::new(Native { render, status: status.clone(), hwnd: Cell::new(HWND::default()), icon: icon.0,
        added: Cell::new(false), version4: Cell::new(false),
        taskbar_created: unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) } });
    if native.taskbar_created==0 {return Err(windows::core::Error::from_win32());}
    let atom = unsafe { RegisterClassW(&WNDCLASSW { hInstance: instance, lpfnWndProc: Some(procedure),
        lpszClassName: PCWSTR(class.as_ptr()), ..Default::default() }) };
    if atom == 0 { return Err(windows::core::Error::from_win32()); }
    let created = unsafe { CreateWindowExW(WS_EX_TOOLWINDOW, PCWSTR(class.as_ptr()), w!("FilesMate owned notification icon"),
        WS_OVERLAPPED, 0, 0, 0, 0, None, None, Some(instance), Some((&*native as *const Native).cast())) };
    let hwnd = match created {
        Ok(hwnd) => hwnd,
        Err(error) => { let _ = unsafe { UnregisterClassW(PCWSTR(class.as_ptr()), Some(instance)) }; return Err(error); }
    };
    native.hwnd.set(hwnd);
    status.hwnd.store(hwnd.0 as isize, Ordering::Release);
    native.add();
    unsafe { SetTimer(Some(hwnd), RETRY_TIMER, 1000, None) };
    if status.stop.load(Ordering::Acquire) { let _ = unsafe { DestroyWindow(hwnd) }; }
    let mut message = MSG::default();
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
        let _ = unsafe { TranslateMessage(&message) };
        unsafe { DispatchMessageW(&message) };
    }
    if unsafe { IsWindow(Some(hwnd)) }.as_bool() {let _=unsafe { DestroyWindow(hwnd) };}
    native.remove();
    let _ = unsafe { UnregisterClassW(PCWSTR(class.as_ptr()), Some(instance)) };
    drop(icon);
    Ok(())
}
unsafe extern "system" fn procedure(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if message == WM_NCCREATE {
        let create = unsafe { &*(l.0 as *const CREATESTRUCTW) };
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize) };
    }
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const Native;
    if !ptr.is_null() {
        // Native uses Cells/atomics: TrackPopupMenu may re-enter this procedure.
        let native = unsafe { &*ptr };
        if message == native.taskbar_created && message != 0 {
            native.status.taskbar_created.fetch_add(1, Ordering::AcqRel);
            native.add();
            return LRESULT(0);
        }
        match message {
            WM_DEVICECHANGE if matches!(w.0, 0x0007 | 0x8000 | 0x8004) => {
                // Device node changed, volume arrived, or removal completed.
                native.status.drive_change.store(true, Ordering::Release);
            }
            VISIBILITY_CHANGED => {
                native.add();
                return LRESULT(0);
            }
            CALLBACK_MESSAGE => {
                if !native.added.get() || !native.status.visible.load(Ordering::Acquire) {
                    return LRESULT(0);
                }
                let (id, event) = if native.version4.get() { (((l.0 as u32) >> 16) & 0xffff, l.0 as u32 & 0xffff) }
                    else { (w.0 as u32, l.0 as u32) };
                if id != ICON_ID { return LRESULT(0); }
                let point = POINT { x: w.0 as u16 as i16 as i32, y: (w.0 >> 16) as u16 as i16 as i32 };
                match event {
                    NIN_SELECT | NIN_KEYSELECT if native.version4.get() => native.activate_icon(),
                    WM_LBUTTONUP if !native.version4.get() => native.activate_icon(),
                    WM_CONTEXTMENU if native.version4.get() => native.menu(point),
                    WM_RBUTTONUP if !native.version4.get() => native.menu(POINT{x:-1,y:-1}),
                    _ => {},
                }
                return LRESULT(0);
            }
            TEXT_CHANGED => { native.update_tip(); return LRESULT(0); }
            WM_COMMAND => { native.command(w.0 & 0xffff); return LRESULT(0); }
            WM_TIMER if w.0 == RETRY_TIMER => {
                if native.status.stop.load(Ordering::Acquire) { let _ = unsafe { DestroyWindow(hwnd) }; }
                else if native.status.visible.load(Ordering::Acquire) != native.added.get() { native.add(); }
                return LRESULT(0);
            }
            WM_CLOSE => { let _ = unsafe { EndMenu() }; let _ = unsafe { DestroyWindow(hwnd) }; return LRESULT(0); }
            WM_DESTROY => {
                native.remove();
                let _ = unsafe { KillTimer(Some(hwnd), RETRY_TIMER) };
                unsafe { PostQuitMessage(0) };
                return LRESULT(0);
            }
            WM_NCDESTROY => { unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) }; }
            _ => {},
        }
    }
    unsafe { DefWindowProcW(hwnd, message, w, l) }
}
fn owned(hwnd: isize) -> bool {
    let mut process = 0;
    unsafe { GetWindowThreadProcessId(HWND(hwnd as *mut _), Some(&mut process)) };
    hwnd != 0 && process == std::process::id()
}
pub fn hide_owned_window(hwnd: isize) -> bool {
    if !owned(hwnd) { return false; }
    let _ = unsafe { ShowWindow(HWND(hwnd as *mut _), SW_HIDE) };
    !unsafe { IsWindowVisible(HWND(hwnd as *mut _)) }.as_bool()
}
pub fn restore_owned_window(hwnd: isize) -> bool {
    if !owned(hwnd) { return false; }
    let hwnd = HWND(hwnd as *mut _);
    let command = if unsafe { IsIconic(hwnd) }.as_bool() { SW_RESTORE } else { SW_SHOW };
    let _ = unsafe { ShowWindow(hwnd, command) };
    let _ = unsafe { SetForegroundWindow(hwnd) };
    unsafe { IsWindowVisible(hwnd) }.as_bool()
}
pub fn visible_owned_window(hwnd: isize) -> bool {
    owned(hwnd) && unsafe { IsWindowVisible(HWND(hwnd as *mut _)) }.as_bool()
}
pub fn actively_shown_owned_window(hwnd: isize) -> bool {
    if !owned(hwnd) {
        return false;
    }
    let hwnd = HWND(hwnd as *mut _);
    unsafe { IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() }
}
