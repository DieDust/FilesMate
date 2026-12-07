//! Safe, zero-DLL-injection Windows Common File Dialog companion & handoff helper.
//! Uses SetWinEventHook (WINEVENT_OUTOFCONTEXT) + lightweight 140ms top-level `#32770` fallback scan
//! so modern Windows 11 asynchronous COM dialogs (Chrome, Edge, Office, Notepad, WinForms, Electron)
//! are detected reliably, and uses standard Win32 control messages (WM_SETTEXT + IDOK) to jump or hand off paths.
use std::{
    collections::HashMap,
    ffi::c_void,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread::{self, JoinHandle},
    time::Duration,
};
use windows::core::BOOL;
use windows::Win32::{
    Foundation::{COLORREF, HWND, LPARAM, RECT, WPARAM},
    Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect},
    UI::WindowsAndMessaging::{
        DispatchMessageW, EnumChildWindows, EnumWindows, GA_ROOT, GWL_EXSTYLE, GetAncestor,
        GetClassNameW, GetDlgItem, GetForegroundWindow, GetMessageW, GetSystemMetrics,
        GetWindowLongPtrW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, HWND_NOTOPMOST,
        HWND_TOPMOST, IsIconic, IsWindow, IsWindowVisible, KillTimer, LWA_ALPHA, MSG, PostMessageW,
        PostThreadMessageW, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN, SMTO_ABORTIFHUNG, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
        SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SendMessageTimeoutW, SetForegroundWindow,
        SetLayeredWindowAttributes, SetTimer, SetWindowLongPtrW, SetWindowPos, TranslateMessage,
        WM_CLOSE, WM_COMMAND, WM_GETTEXT, WM_GETTEXTLENGTH, WM_QUIT, WM_SETTEXT, WM_TIMER,
        WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    },
};

const EVENT_SYSTEM_FOREGROUND: u32 = 0x0003;
const EVENT_SYSTEM_DIALOGSTART: u32 = 0x0010;
const EVENT_OBJECT_CREATE: u32 = 0x8000;
const EVENT_OBJECT_DESTROY: u32 = 0x8001;
const EVENT_OBJECT_SHOW: u32 = 0x8002;
const EVENT_OBJECT_HIDE: u32 = 0x8003;
const EVENT_OBJECT_LOCATIONCHANGE: u32 = 0x800B;
const WINEVENT_OUTOFCONTEXT: u32 = 0x0000;
const WINEVENT_SKIPOWNPROCESS: u32 = 0x0002;
const OBJID_WINDOW: i32 = 0;
const IDOK: i32 = 1;
const IDCANCEL: i32 = 2;
const IDC_COMBO_FILENAME: i32 = 1148;
const IDC_EDIT_FILENAME: i32 = 1152;
const BN_CLICKED: u32 = 0;

type WinEventProc = unsafe extern "system" fn(
    hook: *mut c_void,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    event_thread: u32,
    event_time: u32,
);

#[link(name = "user32")]
unsafe extern "system" {
    fn SetWinEventHook(
        event_min: u32,
        event_max: u32,
        hmod: *mut c_void,
        proc: WinEventProc,
        pid: u32,
        tid: u32,
        flags: u32,
    ) -> *mut c_void;
    fn UnhookWinEvent(hook: *mut c_void) -> i32;
    fn GetDpiForWindow(hwnd: HWND) -> u32;
    fn BringWindowToTop(hwnd: HWND) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentThreadId() -> u32;
    fn GetLogicalDrives() -> u32;
    fn GetDriveTypeW(root: *const u16) -> u32;
    fn GetVolumeInformationW(
        root: *const u16,
        vol_name: *mut u16,
        vol_name_size: u32,
        serial: *mut u32,
        max_comp: *mut u32,
        flags: *mut u32,
        fs_name: *mut u16,
        fs_name_size: u32,
    ) -> i32;
    fn GetDiskFreeSpaceExW(
        dir: *const u16,
        free_avail: *mut u64,
        total_bytes: *mut u64,
        total_free: *mut u64,
    ) -> i32;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExternalDialogKind {
    Open,
    Save,
    SelectFolder,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DialogRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
    pub dpi: u32,
}

impl DialogRect {
    pub fn width(self) -> i32 {
        (self.right - self.left).max(0)
    }
    pub fn height(self) -> i32 {
        (self.bottom - self.top).max(0)
    }
    pub fn scale(self) -> f32 {
        (self.dpi.max(96) as f32) / 96.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExternalDialog {
    pub hwnd: isize,
    pub pid: u32,
    pub title: String,
    pub kind: ExternalDialogKind,
    pub rect: DialogRect,
    pub current_dir: Option<PathBuf>,
    pub initial_filename: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompanionEvent {
    Attached(ExternalDialog),
    Updated(ExternalDialog),
    Detached(isize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriveInfo {
    pub root: PathBuf,
    pub letter: char,
    pub label: String,
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub removable: bool,
}

/// Enumerate ready local/removable Windows drives with volume label and free space.
pub fn list_drives() -> Vec<DriveInfo> {
    let mask = unsafe { GetLogicalDrives() };
    let mut drives = Vec::new();
    for bit in 0..26u32 {
        if (mask & (1u32 << bit)) == 0 {
            continue;
        }
        let letter = (b'A' + bit as u8) as char;
        let root_str = format!("{letter}:\\");
        let wide: Vec<u16> = root_str.encode_utf16().chain(Some(0)).collect();
        let kind = unsafe { GetDriveTypeW(wide.as_ptr()) };
        if !matches!(kind, 2 | 3 | 4) {
            continue;
        }
        let mut free_avail = 0u64;
        let mut total_bytes = 0u64;
        let mut total_free = 0u64;
        let has_space = unsafe {
            GetDiskFreeSpaceExW(
                wide.as_ptr(),
                &mut free_avail,
                &mut total_bytes,
                &mut total_free,
            )
        } != 0;
        if !has_space && kind == 2 {
            continue;
        }
        let mut vol_buf = [0u16; 128];
        let mut label = String::new();
        if unsafe {
            GetVolumeInformationW(
                wide.as_ptr(),
                vol_buf.as_mut_ptr(),
                vol_buf.len() as u32,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                0,
            )
        } != 0
        {
            let end = vol_buf.iter().position(|&c| c == 0).unwrap_or(vol_buf.len());
            label = String::from_utf16_lossy(&vol_buf[..end]).trim().to_owned();
        }
        if label.is_empty() {
            label = match kind {
                2 => format!("可移动磁盘 ({letter}:)"),
                4 => format!("网络驱动器 ({letter}:)"),
                _ => format!("本地磁盘 ({letter}:)"),
            };
        } else {
            label = format!("{label} ({letter}:)");
        }
        drives.push(DriveInfo {
            root: PathBuf::from(root_str),
            letter,
            label,
            total_bytes,
            free_bytes: free_avail,
            removable: kind == 2,
        });
    }
    drives
}

fn window_class(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) } as usize;
    if n == 0 {
        String::new()
    } else {
        String::from_utf16_lossy(&buf[..n.min(buf.len())])
    }
}

fn window_text(hwnd: HWND) -> String {
    let mut buf = [0u16; 512];
    let n = unsafe { GetWindowTextW(hwnd, &mut buf) } as usize;
    if n == 0 {
        String::new()
    } else {
        String::from_utf16_lossy(&buf[..n.min(buf.len())])
    }
}

fn control_text_timeout(hwnd: HWND) -> Option<String> {
    let mut len: usize = 0;
    let ok = unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_GETTEXTLENGTH,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            120,
            Some(&mut len),
        )
    };
    if ok.0 == 0 || len > 4096 {
        return None;
    }
    if len == 0 {
        return Some(String::new());
    }
    let mut buf = vec![0u16; len + 1];
    let mut copied: usize = 0;
    let ok = unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_GETTEXT,
            WPARAM(buf.len()),
            LPARAM(buf.as_mut_ptr() as isize),
            SMTO_ABORTIFHUNG,
            120,
            Some(&mut copied),
        )
    };
    if ok.0 == 0 {
        return None;
    }
    let end = copied.min(buf.len());
    let nul = buf[..end].iter().position(|&c| c == 0).unwrap_or(end);
    Some(String::from_utf16_lossy(&buf[..nul]))
}

pub fn parse_address_bar_path(text: &str) -> Option<PathBuf> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let candidate = if let Some(rest) = trimmed.strip_prefix("地址:") {
        rest.trim()
    } else if let Some(rest) = trimmed.strip_prefix("地址：") {
        rest.trim()
    } else if let Some(rest) = trimmed.strip_prefix("Address:") {
        rest.trim()
    } else if let Some(rest) = trimmed.strip_prefix("位址:") {
        rest.trim()
    } else if let Some(rest) = trimmed.strip_prefix("アドレス:") {
        rest.trim()
    } else {
        trimmed
    };
    if candidate.len() >= 3 {
        let bytes = candidate.as_bytes();
        if (bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && (bytes[2] == b'\\' || bytes[2] == b'/'))
            || candidate.starts_with("\\\\")
        {
            let p = PathBuf::from(candidate);
            if p.is_dir() {
                return Some(p);
            }
        }
    }
    None
}

pub fn infer_dialog_kind(title: &str, has_browse_tree: bool) -> ExternalDialogKind {
    infer_dialog_kind_with_button(title, "", has_browse_tree)
}

pub fn infer_dialog_kind_with_button(
    title: &str,
    ok_button_text: &str,
    has_browse_tree: bool,
) -> ExternalDialogKind {
    if has_browse_tree {
        return ExternalDialogKind::SelectFolder;
    }
    let btn_clean = ok_button_text.replace('&', "");
    let btn_lower = btn_clean.to_ascii_lowercase();
    if btn_clean.contains("选择文件夹")
        || btn_clean.contains("選擇資料夾")
        || btn_clean.contains("选择目录")
        || btn_lower.contains("select folder")
        || btn_lower.contains("choose folder")
    {
        return ExternalDialogKind::SelectFolder;
    }
    if btn_clean.contains("保存")
        || btn_clean.contains("儲存")
        || btn_lower == "save"
        || btn_lower.contains("save ")
        || btn_lower.contains("export")
    {
        return ExternalDialogKind::Save;
    }
    let lower = title.to_ascii_lowercase();
    if title.contains("保存")
        || title.contains("另存")
        || title.contains("导出")
        || title.contains("儲存")
        || lower.contains("save")
        || lower.contains("export")
    {
        ExternalDialogKind::Save
    } else if title.contains("选择文件夹")
        || title.contains("选择目录")
        || title.contains("浏览文件夹")
        || title.contains("選擇資料夾")
        || title.contains("上传文件夹")
        || lower.contains("select folder")
        || lower.contains("choose folder")
        || lower.contains("browse for folder")
    {
        ExternalDialogKind::SelectFolder
    } else {
        ExternalDialogKind::Open
    }
}

#[derive(Default)]
struct ChildProbe {
    has_dui: bool,
    has_shell_view: bool,
    has_browse_tree: bool,
    has_filename_input: bool,
    has_ok_button: bool,
    ok_button_text: String,
    address_path: Option<PathBuf>,
}

unsafe extern "system" fn probe_children(child: HWND, lparam: LPARAM) -> BOOL {
    let probe = unsafe { &mut *(lparam.0 as *mut ChildProbe) };
    let class = window_class(child);
    match class.as_str() {
        "DUIViewWndClassName" | "DirectUIHWND" => probe.has_dui = true,
        "SHELLDLL_DefView" => probe.has_shell_view = true,
        "SHBrowseForFolder ShellNameSpace Control" => probe.has_browse_tree = true,
        "ComboBoxEx32" | "Edit" => {
            if unsafe { IsWindowVisible(child) }.as_bool() {
                probe.has_filename_input = true;
            }
        }
        "ToolbarWindow32" => {
            if probe.address_path.is_none() {
                let text = window_text(child);
                if let Some(path) = parse_address_bar_path(&text) {
                    probe.address_path = Some(path);
                }
            }
        }
        _ => {}
    }
    BOOL(1)
}

pub fn is_dialog_alive(raw_hwnd: isize) -> bool {
    if raw_hwnd == 0 {
        return false;
    }
    let hwnd = HWND(raw_hwnd as *mut _);
    unsafe { IsWindow(Some(hwnd)).as_bool() && IsWindowVisible(hwnd).as_bool() }
}

/// Inspect a top-level HWND and return ExternalDialog info if it is a third-party Windows file/folder dialog.
pub fn classify_dialog(raw_hwnd: isize) -> Option<ExternalDialog> {
    if raw_hwnd == 0 {
        return None;
    }
    let hwnd = HWND(raw_hwnd as *mut _);
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool()
        || !unsafe { IsWindowVisible(hwnd) }.as_bool()
        || unsafe { IsIconic(hwnd) }.as_bool()
    {
        return None;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid == 0 || pid == std::process::id() {
        return None;
    }
    if window_class(hwnd) != "#32770" {
        return None;
    }
    let mut probe = ChildProbe::default();
    if let Ok(ok_btn) = unsafe { GetDlgItem(Some(hwnd), IDOK) } {
        if !ok_btn.0.is_null() {
            probe.has_ok_button = true;
            probe.ok_button_text = window_text(ok_btn);
        }
    }
    let _ = unsafe {
        EnumChildWindows(
            Some(hwnd),
            Some(probe_children),
            LPARAM((&mut probe as *mut ChildProbe) as isize),
        )
    };
    let is_file_dialog = (probe.has_dui || probe.has_shell_view)
        && probe.has_filename_input
        && probe.has_ok_button;
    let is_browse_dialog = probe.has_browse_tree && probe.has_ok_button;
    if !is_file_dialog && !is_browse_dialog {
        return None;
    }
    let mut rect = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
        return None;
    }
    if rect.right - rect.left < 240 || rect.bottom - rect.top < 160 {
        return None;
    }
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
    let title = window_text(hwnd);
    let kind = infer_dialog_kind_with_button(&title, &probe.ok_button_text, probe.has_browse_tree);
    let initial_filename = find_filename_edit(hwnd)
        .and_then(control_text_timeout)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    Some(ExternalDialog {
        hwnd: raw_hwnd,
        pid,
        title,
        kind,
        rect: DialogRect {
            left: rect.left,
            top: rect.top,
            right: rect.right,
            bottom: rect.bottom,
            dpi,
        },
        current_dir: probe.address_path,
        initial_filename,
    })
}

struct EditFinder {
    found: Option<HWND>,
}

unsafe extern "system" fn find_edit_child(child: HWND, lparam: LPARAM) -> BOOL {
    let finder = unsafe { &mut *(lparam.0 as *mut EditFinder) };
    if window_class(child) == "Edit" && unsafe { IsWindowVisible(child) }.as_bool() {
        finder.found = Some(child);
        return BOOL(0);
    }
    BOOL(1)
}

fn find_filename_edit(dialog: HWND) -> Option<HWND> {
    if let Ok(combo) = unsafe { GetDlgItem(Some(dialog), IDC_COMBO_FILENAME) } {
        if !combo.0.is_null() {
            let mut finder = EditFinder { found: None };
            let _ = unsafe {
                EnumChildWindows(
                    Some(combo),
                    Some(find_edit_child),
                    LPARAM((&mut finder as *mut EditFinder) as isize),
                )
            };
            if let Some(edit) = finder.found {
                return Some(edit);
            }
        }
    }
    if let Ok(edit) = unsafe { GetDlgItem(Some(dialog), IDC_EDIT_FILENAME) } {
        if !edit.0.is_null() && window_class(edit) == "Edit" {
            return Some(edit);
        }
    }
    // Windows 11 IFileSaveDialog hosts the filename Edit (id=1001) inside FloatNotifySink -> ComboBox -> Edit.
    let mut finder = EditFinder { found: None };
    let _ = unsafe {
        EnumChildWindows(
            Some(dialog),
            Some(find_edit_child),
            LPARAM((&mut finder as *mut EditFinder) as isize),
        )
    };
    finder.found
}

fn send_text_to_edit(edit: HWND, text: &Path) -> Result<(), String> {
    let wide: Vec<u16> = text.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut result = 0usize;
    let ok = unsafe {
        SendMessageTimeoutW(
            edit,
            WM_SETTEXT,
            WPARAM(0),
            LPARAM(wide.as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            300,
            Some(&mut result),
        )
    };
    if ok.0 == 0 {
        Err("目标对话框未响应路径写入".into())
    } else {
        Ok(())
    }
}

fn send_str_to_edit(edit: HWND, text: &str) -> Result<(), String> {
    let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    let mut result = 0usize;
    let ok = unsafe {
        SendMessageTimeoutW(
            edit,
            WM_SETTEXT,
            WPARAM(0),
            LPARAM(wide.as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            300,
            Some(&mut result),
        )
    };
    if ok.0 == 0 {
        Err("目标对话框未响应文本写入".into())
    } else {
        Ok(())
    }
}

fn trigger_dialog_ok(dialog: HWND) -> Result<(), String> {
    let ok_btn = unsafe { GetDlgItem(Some(dialog), IDOK) }.ok();
    let wparam = WPARAM(((BN_CLICKED << 16) | (IDOK as u32)) as usize);
    let lparam = LPARAM(ok_btn.map_or(0, |h| h.0 as isize));
    unsafe { PostMessageW(Some(dialog), WM_COMMAND, wparam, lparam) }
        .map_err(|e| format!("无法提交对话框操作：{e}"))
}

static CLOAKED_DIALOGS: OnceLock<Mutex<HashMap<isize, bool>>> = OnceLock::new();

fn cloaked_map() -> &'static Mutex<HashMap<isize, bool>> {
    CLOAKED_DIALOGS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Visually cloak a third-party `#32770` file dialog (`WS_EX_LAYERED` + `alpha = 0`) while keeping
/// its modal message loop alive and responsive to `WM_SETTEXT` / `WM_COMMAND`.
pub fn cloak_dialog(raw_hwnd: isize) -> bool {
    if raw_hwnd == 0 {
        return false;
    }
    let hwnd = HWND(raw_hwnd as *mut _);
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return false;
    }
    let ex = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
    let had_layered = (ex & (WS_EX_LAYERED.0 as isize)) != 0;
    if !had_layered {
        unsafe {
            let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex | (WS_EX_LAYERED.0 as isize));
        }
    }
    let ok = unsafe { SetLayeredWindowAttributes(hwnd, COLORREF(0), 0, LWA_ALPHA) }.is_ok();
    if ok {
        if let Ok(mut map) = cloaked_map().lock() {
            map.entry(raw_hwnd).or_insert(had_layered);
        }
    }
    ok
}

/// Restore a previously cloaked `#32770` dialog back to 100% opaque visibility.
pub fn uncloak_dialog(raw_hwnd: isize) {
    if raw_hwnd == 0 {
        return;
    }
    let had_layered = cloaked_map()
        .lock()
        .ok()
        .and_then(|mut map| map.remove(&raw_hwnd));
    let hwnd = HWND(raw_hwnd as *mut _);
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return;
    }
    let _ = unsafe { SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA) };
    if had_layered == Some(false) {
        let ex = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
        let stripped = ex & !(WS_EX_LAYERED.0 as isize);
        if stripped != ex {
            unsafe {
                let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, stripped);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
            }
        }
    }
}

/// Safety net: restore every cloaked dialog on shutdown or disable so no hidden dialog is ever orphaned.
pub fn uncloak_all() {
    let hwnds: Vec<isize> = cloaked_map()
        .lock()
        .ok()
        .map(|map| map.keys().copied().collect())
        .unwrap_or_default();
    for h in hwnds {
        uncloak_dialog(h);
    }
}

/// Focus an open external dialog window (e.g. when switching back from FilesMate picker).
pub fn focus_dialog(raw_hwnd: isize) {
    if raw_hwnd == 0 {
        return;
    }
    uncloak_dialog(raw_hwnd);
    let dialog = HWND(raw_hwnd as *mut _);
    if unsafe { IsWindow(Some(dialog)) }.as_bool() {
        let _ = unsafe { SetForegroundWindow(dialog) };
        let _ = unsafe { BringWindowToTop(dialog) };
    }
}

/// Cancel an open external Windows Common File Dialog cleanly.
pub fn cancel_dialog(raw_hwnd: isize) {
    if raw_hwnd == 0 {
        return;
    }
    let dialog = HWND(raw_hwnd as *mut _);
    if !unsafe { IsWindow(Some(dialog)) }.as_bool() {
        uncloak_dialog(raw_hwnd);
        return;
    }
    let cancel_btn = unsafe { GetDlgItem(Some(dialog), IDCANCEL) }.ok();
    let wparam = WPARAM(((BN_CLICKED << 16) | (IDCANCEL as u32)) as usize);
    let lparam = LPARAM(cancel_btn.map_or(0, |h| h.0 as isize));
    if unsafe { PostMessageW(Some(dialog), WM_COMMAND, wparam, lparam) }.is_err() {
        let _ = unsafe { PostMessageW(Some(dialog), WM_CLOSE, WPARAM(0), LPARAM(0)) };
    }
    // Safety net: if the dialog stayed open (e.g. app confirmation prompt), uncloak it after 300ms.
    let _ = thread::Builder::new().name("fm-dialog-uncloak-guard".into()).spawn(move || {
        thread::sleep(Duration::from_millis(320));
        if is_dialog_alive(raw_hwnd) {
            uncloak_dialog(raw_hwnd);
        } else if let Ok(mut map) = cloaked_map().lock() {
            map.remove(&raw_hwnd);
        }
    });
}

/// Navigate an open third-party Windows Common File Dialog to `folder` without closing it.
/// In Save dialogs, preserves the user's current filename text after jumping folders.
pub fn navigate_dialog(raw_hwnd: isize, folder: &Path, preserve_filename: bool) -> Result<(), String> {
    if raw_hwnd == 0 {
        return Err("无效的目标对话框".into());
    }
    let dialog = HWND(raw_hwnd as *mut _);
    if !unsafe { IsWindow(Some(dialog)) }.as_bool() {
        return Err("目标系统对话框已关闭".into());
    }
    let edit = find_filename_edit(dialog).ok_or_else(|| "未找到目标对话框的文件名输入框".to_owned())?;
    let previous = if preserve_filename {
        control_text_timeout(edit).filter(|s| !s.trim().is_empty())
    } else {
        None
    };
    send_text_to_edit(edit, folder)?;
    trigger_dialog_ok(dialog)?;
    if let Some(saved_name) = previous {
        let dialog_raw = raw_hwnd;
        let _ = thread::Builder::new().name("fm-dialog-restore-name".into()).spawn(move || {
            thread::sleep(Duration::from_millis(160));
            let dlg = HWND(dialog_raw as *mut _);
            if unsafe { IsWindow(Some(dlg)) }.as_bool() {
                if let Some(edit) = find_filename_edit(dlg) {
                    let _ = send_str_to_edit(edit, &saved_name);
                }
            }
        });
    }
    Ok(())
}

/// Hand off one or more file/folder paths picked in FilesMate directly into the third-party dialog and commit it.
pub fn submit_paths_to_dialog(raw_hwnd: isize, paths: &[PathBuf]) -> Result<(), String> {
    let Some(first) = paths.first() else {
        return Err("未选择任何路径".into());
    };
    if paths.len() == 1 {
        return submit_path_to_dialog(raw_hwnd, first);
    }
    if raw_hwnd == 0 {
        return Err("无效的目标对话框".into());
    }
    let dialog = HWND(raw_hwnd as *mut _);
    if !unsafe { IsWindow(Some(dialog)) }.as_bool() {
        return Err("目标系统对话框已关闭".into());
    }
    let Some(parent) = first.parent() else {
        return submit_path_to_dialog(raw_hwnd, first);
    };
    let same_parent = paths.iter().all(|p| p.parent() == Some(parent));
    if !same_parent {
        return submit_path_to_dialog(raw_hwnd, first);
    }
    let quoted: String = paths
        .iter()
        .filter_map(|p| p.file_name().map(|n| format!("\"{}\"", n.to_string_lossy())))
        .collect::<Vec<_>>()
        .join(" ");
    if quoted.is_empty() {
        return submit_path_to_dialog(raw_hwnd, first);
    }
    let _ = unsafe { SetForegroundWindow(dialog) };
    let edit = find_filename_edit(dialog).ok_or_else(|| "未找到目标对话框的文件名输入框".to_owned())?;
    send_text_to_edit(edit, parent)?;
    trigger_dialog_ok(dialog)?;
    thread::sleep(Duration::from_millis(240));
    if !unsafe { IsWindow(Some(dialog)) }.as_bool() {
        return Ok(());
    }
    let edit = find_filename_edit(dialog).ok_or_else(|| "未找到目标对话框的文件名输入框".to_owned())?;
    send_str_to_edit(edit, &quoted)?;
    thread::sleep(Duration::from_millis(60));
    trigger_dialog_ok(dialog)?;
    schedule_uncloak_if_still_open(raw_hwnd);
    Ok(())
}

fn schedule_uncloak_if_still_open(raw_hwnd: isize) {
    let _ = thread::Builder::new().name("fm-dialog-submit-guard".into()).spawn(move || {
        thread::sleep(Duration::from_millis(650));
        if is_dialog_alive(raw_hwnd) {
            // e.g. overwrite confirmation or extension filter warning — make sure user can see it!
            uncloak_dialog(raw_hwnd);
            focus_dialog(raw_hwnd);
        } else if let Ok(mut map) = cloaked_map().lock() {
            map.remove(&raw_hwnd);
        }
    });
}

/// Hand off a single file or folder path picked in FilesMate directly into the third-party dialog and commit it.
pub fn submit_path_to_dialog(raw_hwnd: isize, path: &Path) -> Result<(), String> {
    if raw_hwnd == 0 {
        return Err("无效的目标对话框".into());
    }
    let dialog = HWND(raw_hwnd as *mut _);
    if !unsafe { IsWindow(Some(dialog)) }.as_bool() {
        return Err("目标系统对话框已关闭".into());
    }
    let edit = find_filename_edit(dialog).ok_or_else(|| "未找到目标对话框的文件名输入框".to_owned())?;
    send_text_to_edit(edit, path)?;
    thread::sleep(Duration::from_millis(60));
    trigger_dialog_ok(dialog)?;
    // On Windows 11 IFileOpenDialog(FOS_PICKFOLDERS), the first IDOK navigates into the folder;
    // if the dialog stays open after 250ms, clear the edit box and send IDOK once more to confirm.
    if path.is_dir() {
        thread::sleep(Duration::from_millis(260));
        if is_dialog_alive(raw_hwnd) {
            if let Some(edit2) = find_filename_edit(dialog) {
                let _ = send_str_to_edit(edit2, "");
                thread::sleep(Duration::from_millis(50));
            }
            let _ = trigger_dialog_ok(dialog);
        }
    }
    schedule_uncloak_if_still_open(raw_hwnd);
    Ok(())
}

fn work_area_for(target: DialogRect) -> (i32, i32, i32, i32) {
    let rc = RECT {
        left: target.left,
        top: target.top,
        right: target.right,
        bottom: target.bottom,
    };
    let mon = unsafe { MonitorFromRect(&rc, MONITOR_DEFAULTTONEAREST) };
    if !mon.is_invalid() {
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if unsafe { GetMonitorInfoW(mon, &mut info) }.as_bool() {
            let w = info.rcWork;
            if w.right > w.left && w.bottom > w.top {
                return (w.left, w.top, w.right, w.bottom);
            }
        }
    }
    let v_left = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
    let v_top = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
    let v_right = v_left + unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) }.max(1280);
    let v_bottom = v_top + unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) }.max(720);
    (v_left, v_top, v_right, v_bottom)
}

/// Compute screen dock geometry (physical px) for a companion bar attached to a dialog rect within monitor work area.
pub fn compute_dock_rect(
    dialog: DialogRect,
    bar_height_logical: f32,
    work_bottom: i32,
    work_left: i32,
    work_right: i32,
) -> (i32, i32, i32, i32) {
    compute_dock_rect_in_work(dialog, bar_height_logical, work_left, 0, work_right, work_bottom)
}

pub fn compute_dock_rect_in_work(
    dialog: DialogRect,
    bar_height_logical: f32,
    work_left: i32,
    work_top: i32,
    work_right: i32,
    work_bottom: i32,
) -> (i32, i32, i32, i32) {
    let scale = dialog.scale();
    let bar_h = (bar_height_logical * scale).round() as i32;
    let gap = (6.0 * scale).round() as i32;
    let min_w = (480.0 * scale).round() as i32;
    let max_w = (920.0 * scale).round() as i32;
    let avail_w = (work_right - work_left).max(min_w);
    let width = dialog.width().clamp(min_w, max_w).min(avail_w);
    let left = (dialog.left + (dialog.width() - width) / 2)
        .clamp(work_left, (work_right - width).max(work_left));
    let below_top = dialog.bottom + gap;
    let above_top = dialog.top - bar_h - gap;
    let top = if below_top + bar_h <= work_bottom {
        below_top
    } else if above_top >= work_top {
        above_top
    } else {
        (work_bottom - bar_h - gap).max(work_top)
    };
    (left, top, width, bar_h)
}

/// Apply WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST and position the companion bar without stealing focus.
pub fn position_companion_window(companion_hwnd: isize, target: DialogRect, bar_height_logical: f32) {
    if companion_hwnd == 0 {
        return;
    }
    let hwnd = HWND(companion_hwnd as *mut _);
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return;
    }
    let (w_left, w_top, w_right, w_bottom) = work_area_for(target);
    let effective_target = DialogRect {
        dpi: unsafe { GetDpiForWindow(hwnd) }.max(target.dpi).max(96),
        ..target
    };
    let (left, top, width, height) = compute_dock_rect_in_work(
        effective_target,
        bar_height_logical,
        w_left,
        w_top,
        w_right,
        w_bottom,
    );
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let desired = ex
            | (WS_EX_NOACTIVATE.0 as isize)
            | (WS_EX_TOOLWINDOW.0 as isize)
            | (WS_EX_TOPMOST.0 as isize);
        if desired != ex {
            let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, desired);
        }
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            left,
            top,
            width,
            height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
}

/// Center a FilesMate handoff picker cleanly in front of the target external dialog
/// without leaving WS_EX_TOPMOST stuck (so Space Quick Preview windows render cleanly on top!).
pub fn center_topmost_over(picker_hwnd: isize, target: DialogRect, logical_w: f32, logical_h: f32) {
    if picker_hwnd == 0 {
        return;
    }
    let hwnd = HWND(picker_hwnd as *mut _);
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return;
    }
    let (w_left, w_top, w_right, w_bottom) = work_area_for(target);
    // Use the picker window's own Per-Monitor V2 DPI when higher than a legacy
    // DPI-unaware external dialog's 96 DPI so the picker never shrinks on High-DPI monitors.
    let scale = (unsafe { GetDpiForWindow(hwnd) }.max(target.dpi).max(96) as f32) / 96.0;
    let width = ((logical_w * scale).round() as i32).min((w_right - w_left - 24).max(720));
    let height = ((logical_h * scale).round() as i32).min((w_bottom - w_top - 24).max(480));
    let cx = target.left + target.width() / 2;
    let cy = target.top + target.height() / 2;
    let left = (cx - width / 2).clamp(w_left + 12, (w_right - width - 12).max(w_left));
    let top = (cy - height / 2).clamp(w_top + 12, (w_bottom - height - 12).max(w_top));
    unsafe {
        // Briefly raise to TOPMOST to defeat Windows foreground lock, then release to NOTOPMOST
        // so Space Quick Preview and context menus appear naturally above the picker!
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            left,
            top,
            width,
            height,
            SWP_SHOWWINDOW,
        );
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_NOTOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
        );
        let _ = SetForegroundWindow(hwnd);
        let _ = BringWindowToTop(hwnd);
    }
}

pub fn make_no_activate_topmost(companion_hwnd: isize) {
    if companion_hwnd == 0 {
        return;
    }
    let hwnd = HWND(companion_hwnd as *mut _);
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return;
    }
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let desired = ex
            | (WS_EX_NOACTIVATE.0 as isize)
            | (WS_EX_TOOLWINDOW.0 as isize)
            | (WS_EX_TOPMOST.0 as isize);
        if desired != ex {
            let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, desired);
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER,
            );
        }
    }
}

struct HookState {
    tx: SyncSender<CompanionEvent>,
    tracked_hwnd: AtomicIsize,
    tracked_pid: AtomicU32,
    tracked_rect: Mutex<Option<DialogRect>>,
    own_companion_hwnd: AtomicIsize,
}

static HOOK_STATE: OnceLock<Mutex<Option<HookState>>> = OnceLock::new();
static WATCHER_THREAD_ID: AtomicU32 = AtomicU32::new(0);
static WATCHER_RUNNING: AtomicBool = AtomicBool::new(false);

fn hook_state_slot() -> &'static Mutex<Option<HookState>> {
    HOOK_STATE.get_or_init(|| Mutex::new(None))
}

pub fn set_own_companion_hwnd(hwnd: isize) {
    if let Ok(guard) = hook_state_slot().lock() {
        if let Some(state) = guard.as_ref() {
            state.own_companion_hwnd.store(hwnd, Ordering::Release);
        }
    }
}

fn root_hwnd(hwnd: HWND) -> HWND {
    if hwnd.0.is_null() {
        return hwnd;
    }
    let root = unsafe { GetAncestor(hwnd, GA_ROOT) };
    if root.0.is_null() { hwnd } else { root }
}

fn emit_attached_or_updated(state: &HookState, dialog: ExternalDialog) {
    let prev = state.tracked_hwnd.swap(dialog.hwnd, Ordering::AcqRel);
    state.tracked_pid.store(dialog.pid, Ordering::Release);
    let mut rect_guard = state.tracked_rect.lock().ok();
    let changed_rect = rect_guard.as_deref().copied().flatten() != Some(dialog.rect);
    if let Some(slot) = rect_guard.as_deref_mut() {
        *slot = Some(dialog.rect);
    }
    if prev != dialog.hwnd {
        let _ = state.tx.try_send(CompanionEvent::Attached(dialog));
    } else if changed_rect {
        let _ = state.tx.try_send(CompanionEvent::Updated(dialog));
    }
}

fn emit_detached(state: &HookState, hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    state.tracked_hwnd.store(0, Ordering::Release);
    state.tracked_pid.store(0, Ordering::Release);
    if let Ok(mut slot) = state.tracked_rect.lock() {
        *slot = None;
    }
    let _ = state.tx.try_send(CompanionEvent::Detached(hwnd));
}

struct TopDialogScan {
    found: Option<ExternalDialog>,
}

unsafe extern "system" fn scan_top_dialog_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let scan = unsafe { &mut *(lparam.0 as *mut TopDialogScan) };
    if let Some(dialog) = classify_dialog(hwnd.0 as isize) {
        scan.found = Some(dialog);
        return BOOL(0);
    }
    BOOL(1)
}

/// Lightweight periodic scan (~0.05ms) to catch Windows 11 dialogs that initialize controls after EVENT_SYSTEM_FOREGROUND
/// and to keep rect/alive status synchronized reliably.
fn scan_active_dialog() {
    let Ok(guard) = hook_state_slot().lock() else { return };
    let Some(state) = guard.as_ref() else { return };
    let tracked = state.tracked_hwnd.load(Ordering::Acquire);
    let fg = unsafe { GetForegroundWindow() };
    let fg_root = root_hwnd(fg);

    // 1. If foreground window is a third-party file dialog, attach/update immediately.
    if !fg_root.0.is_null() {
        if let Some(dialog) = classify_dialog(fg_root.0 as isize) {
            emit_attached_or_updated(state, dialog);
            return;
        }
    }

    // 2. Check foreground process ownership (own process OR the tracked dialog's own process).
    let mut fg_pid = 0u32;
    if !fg_root.0.is_null() {
        unsafe { GetWindowThreadProcessId(fg_root, Some(&mut fg_pid)) };
    }
    let fg_is_own = fg_pid != 0 && fg_pid == std::process::id();

    // 3. If we already have a tracked dialog, keep it attached while it is alive AND foreground
    //    is own process, empty, or the dialog's own app (prevents transient Chrome/Edge focus bounce!).
    if tracked != 0 {
        if let Some(dialog) = classify_dialog(tracked) {
            if fg_is_own || fg_root.0.is_null() || fg_pid == dialog.pid {
                emit_attached_or_updated(state, dialog);
                return;
            }
            // Foreground moved to another unrelated third-party app: detach cleanly.
            emit_detached(state, tracked);
            return;
        } else {
            emit_detached(state, tracked);
            return;
        }
    }

    // 4. Fallback Z-order scan when foreground is empty or an auxiliary/host window:
    //    catches dialogs whose child controls just finished mounting or whose parent owns them.
    if fg_root.0.is_null() || !fg_is_own {
        let mut scan = TopDialogScan { found: None };
        let _ = unsafe {
            EnumWindows(
                Some(scan_top_dialog_proc),
                LPARAM((&mut scan as *mut TopDialogScan) as isize),
            )
        };
        if let Some(dialog) = scan.found {
            // Attach when either no foreground exists, or the dialog belongs to the foreground app's process.
            let mut fg_pid = 0u32;
            if !fg_root.0.is_null() {
                unsafe { GetWindowThreadProcessId(fg_root, Some(&mut fg_pid)) };
            }
            if fg_root.0.is_null() || fg_pid == dialog.pid {
                emit_attached_or_updated(state, dialog);
            }
        }
    }
}

fn handle_win_event(event: u32, hwnd: HWND) {
    let root = root_hwnd(hwnd);
    let raw = root.0 as isize;
    let Ok(guard) = hook_state_slot().lock() else { return };
    let Some(state) = guard.as_ref() else { return };
    let tracked = state.tracked_hwnd.load(Ordering::Acquire);
    let companion = state.own_companion_hwnd.load(Ordering::Acquire);
    match event {
        EVENT_SYSTEM_FOREGROUND | EVENT_SYSTEM_DIALOGSTART => {
            if raw == companion && companion != 0 {
                return;
            }
            if let Some(dialog) = classify_dialog(raw) {
                emit_attached_or_updated(state, dialog);
            } else if event == EVENT_SYSTEM_FOREGROUND && tracked != 0 {
                let mut pid = 0u32;
                unsafe { GetWindowThreadProcessId(root, Some(&mut pid)) };
                let tracked_pid = state.tracked_pid.load(Ordering::Acquire);
                if pid != std::process::id() && (tracked_pid == 0 || pid != tracked_pid) {
                    emit_detached(state, tracked);
                }
            }
        }
        EVENT_OBJECT_CREATE | EVENT_OBJECT_SHOW => {
            if raw != 0 && raw != companion {
                if let Some(dialog) = classify_dialog(raw) {
                    emit_attached_or_updated(state, dialog);
                }
            }
        }
        EVENT_OBJECT_LOCATIONCHANGE => {
            if raw != 0 && raw == tracked {
                if let Some(dialog) = classify_dialog(raw) {
                    emit_attached_or_updated(state, dialog);
                }
            }
        }
        EVENT_OBJECT_HIDE | EVENT_OBJECT_DESTROY => {
            if hwnd.0 as isize == tracked && tracked != 0 {
                emit_detached(state, tracked);
            }
        }
        _ => {}
    }
}

unsafe extern "system" fn win_event_callback(
    _hook: *mut c_void,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    _id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    if id_object != OBJID_WINDOW
        && event != EVENT_SYSTEM_FOREGROUND
        && event != EVENT_SYSTEM_DIALOGSTART
    {
        return;
    }
    handle_win_event(event, hwnd);
}

pub struct Watcher {
    thread_id: u32,
    handle: Option<JoinHandle<()>>,
}

impl Watcher {
    pub fn start() -> Result<(Self, Receiver<CompanionEvent>), String> {
        if WATCHER_RUNNING.swap(true, Ordering::AcqRel) {
            return Err("dialog companion watcher already running".into());
        }
        let (tx, rx) = mpsc::sync_channel(64);
        {
            let mut slot = hook_state_slot().lock().map_err(|e| e.to_string())?;
            *slot = Some(HookState {
                tx,
                tracked_hwnd: AtomicIsize::new(0),
                tracked_pid: AtomicU32::new(0),
                tracked_rect: Mutex::new(None),
                own_companion_hwnd: AtomicIsize::new(0),
            });
        }
        let (tid_tx, tid_rx) = mpsc::sync_channel::<u32>(1);
        let handle = thread::Builder::new()
            .name("fm-dialog-companion".into())
            .spawn(move || {
                let tid = unsafe { GetCurrentThreadId() };
                WATCHER_THREAD_ID.store(tid, Ordering::Release);
                let _ = tid_tx.send(tid);
                let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
                let hook_fg = unsafe {
                    SetWinEventHook(
                        EVENT_SYSTEM_FOREGROUND,
                        EVENT_SYSTEM_DIALOGSTART,
                        std::ptr::null_mut(),
                        win_event_callback,
                        0,
                        0,
                        flags,
                    )
                };
                let hook_obj = unsafe {
                    SetWinEventHook(
                        EVENT_OBJECT_CREATE,
                        EVENT_OBJECT_LOCATIONCHANGE,
                        std::ptr::null_mut(),
                        win_event_callback,
                        0,
                        0,
                        flags,
                    )
                };
                // 140ms fallback timer catches dialogs whose COM controls mount asynchronously after foreground.
                let timer_id = unsafe { SetTimer(None, 0, 140, None) };
                scan_active_dialog();
                let mut msg = MSG::default();
                while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
                    if msg.message == WM_TIMER {
                        scan_active_dialog();
                        continue;
                    }
                    let _ = unsafe { TranslateMessage(&msg) };
                    unsafe { DispatchMessageW(&msg) };
                }
                if timer_id != 0 {
                    let _ = unsafe { KillTimer(None, timer_id) };
                }
                if !hook_fg.is_null() {
                    unsafe {
                        let _ = UnhookWinEvent(hook_fg);
                    }
                }
                if !hook_obj.is_null() {
                    unsafe {
                        let _ = UnhookWinEvent(hook_obj);
                    }
                }
                WATCHER_THREAD_ID.store(0, Ordering::Release);
                if let Ok(mut slot) = hook_state_slot().lock() {
                    *slot = None;
                }
                WATCHER_RUNNING.store(false, Ordering::Release);
            })
            .map_err(|e| {
                WATCHER_RUNNING.store(false, Ordering::Release);
                e.to_string()
            })?;
        let thread_id = tid_rx.recv_timeout(Duration::from_secs(2)).unwrap_or(0);
        Ok((
            Self {
                thread_id,
                handle: Some(handle),
            },
            rx,
        ))
    }

    pub fn stop(&mut self) {
        if self.thread_id != 0 {
            let _ = unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
            self.thread_id = 0;
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn infers_open_save_and_folder_dialog_kinds_accurately() {
        assert_eq!(infer_dialog_kind("打开", false), ExternalDialogKind::Open);
        assert_eq!(infer_dialog_kind("Open File", false), ExternalDialogKind::Open);
        assert_eq!(infer_dialog_kind("另存为", false), ExternalDialogKind::Save);
        assert_eq!(infer_dialog_kind("Save As", false), ExternalDialogKind::Save);
        assert_eq!(infer_dialog_kind("导出文件", false), ExternalDialogKind::Save);
        assert_eq!(infer_dialog_kind("选择文件夹", false), ExternalDialogKind::SelectFolder);
        assert_eq!(infer_dialog_kind("Select Folder", false), ExternalDialogKind::SelectFolder);
        assert_eq!(infer_dialog_kind("任何标题", true), ExternalDialogKind::SelectFolder);
        assert_eq!(
            infer_dialog_kind_with_button("打开", "选择文件夹(&S)", false),
            ExternalDialogKind::SelectFolder
        );
        assert_eq!(
            infer_dialog_kind_with_button("下载", "保存(&S)", false),
            ExternalDialogKind::Save
        );
    }

    #[test]
    fn parses_address_bar_paths_in_chinese_and_english() {
        let sys = std::env::temp_dir();
        let zh = format!("地址: {}", sys.display());
        let en = format!("Address: {}", sys.display());
        assert_eq!(parse_address_bar_path(&zh), Some(sys.clone()));
        assert_eq!(parse_address_bar_path(&en), Some(sys));
        assert_eq!(parse_address_bar_path("地址: 此电脑"), None);
        assert_eq!(parse_address_bar_path(""), None);
    }

    #[test]
    fn dock_rect_places_below_and_flips_above_near_screen_bottom() {
        let mid = DialogRect { left: 200, top: 200, right: 900, bottom: 700, dpi: 96 };
        let (l, t, w, h) = compute_dock_rect(mid, 44.0, 1080, 0, 1920);
        assert_eq!((l, t, w, h), (200, 706, 700, 44));

        let bottom = DialogRect { left: 200, top: 580, right: 900, bottom: 1050, dpi: 96 };
        let (_l, t2, _w, h2) = compute_dock_rect(bottom, 44.0, 1080, 0, 1920);
        assert_eq!((t2, h2), (530, 44));
    }

    #[test]
    fn enumerates_at_least_one_ready_drive() {
        let drives = list_drives();
        assert!(!drives.is_empty(), "expected at least one local Windows drive");
    }
}
