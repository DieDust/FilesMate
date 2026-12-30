//! Safe, zero-DLL-injection Windows Common File Dialog companion & handoff helper.
//! Uses SetWinEventHook (WINEVENT_OUTOFCONTEXT) and a top-level `#32770` fallback scan
//! so modern Windows 11 asynchronous COM dialogs (Chrome, Edge, Office, Notepad, WinForms, Electron)
//! are detected reliably, and uses standard Win32 control messages (WM_SETTEXT + IDOK) to jump or hand off paths.
#[path = "dialog_companion/browse_tree.rs"]
mod browse_tree;
pub mod app_options;

use std::{
    collections::{HashMap, HashSet},
    ffi::{OsString, c_void},
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows::core::BOOL;
use windows::Win32::{
    Foundation::{COLORREF, HWND, LPARAM, RECT, WPARAM},
    Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect},
    UI::WindowsAndMessaging::{
        DispatchMessageW, EnumChildWindows, EnumWindows, GA_ROOT, GW_OWNER, GWL_EXSTYLE,
        GetAncestor, GetClassNameW, GetDlgCtrlID, GetDlgItem, GetForegroundWindow, GetMessageW,
        GetParent, GetSystemMetrics, GetWindow, GetWindowLongPtrW, GetWindowRect, GetWindowTextW,
        GetWindowThreadProcessId, HWND_NOTOPMOST, HWND_TOPMOST, IsIconic, IsWindow,
        IsWindowVisible, KillTimer, LWA_ALPHA, MSG, PostMessageW, PostThreadMessageW,
        SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
        SMTO_ABORTIFHUNG, SMTO_BLOCK, SWP_ASYNCWINDOWPOS, SWP_FRAMECHANGED, SWP_NOACTIVATE,
        SWP_NOMOVE, SWP_NOREDRAW, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SendMessageTimeoutW,
        SetForegroundWindow, SetLayeredWindowAttributes, SetTimer, SetWindowLongPtrW, SetWindowPos,
        TranslateMessage, WM_CLOSE, WM_COMMAND, WM_GETTEXT, WM_GETTEXTLENGTH, WM_NULL, WM_QUIT,
        WM_SETTEXT, WM_TIMER, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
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
const IDC_COMBO_FILTER: i32 = 1136;
const IDC_COMBO_FILENAME: i32 = 1148;
const IDC_EDIT_FILENAME: i32 = 1152;
const IDC_COMBO_FILENAME_MODERN: i32 = 41477;
const BN_CLICKED: u32 = 0;
const CBN_SELCHANGE: u32 = 1;
const CBN_EDITCHANGE: u32 = 5;
const CBN_SELENDOK: u32 = 9;
const CB_GETCOUNT: u32 = 0x0146;
const CB_GETCURSEL: u32 = 0x0147;
const CB_GETLBTEXT: u32 = 0x0148;
const CB_GETLBTEXTLEN: u32 = 0x0149;
const CB_SETCURSEL: u32 = 0x014E;
const DWMWA_TRANSITIONS_FORCEDISABLED: u32 = 3;
const DWMWA_EXTENDED_FRAME_BOUNDS: u32 = 9;
const MDT_EFFECTIVE_DPI: u32 = 0;
const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
const TOKEN_QUERY: u32 = 0x0008;
const TOKEN_INTEGRITY_LEVEL: u32 = 25;
const WM_APP_SYNC_HOOKS: u32 = 0x8000 + 77;
const PROBE_TIMER_MS: u32 = 40;
const TRACKED_TIMER_MS: u32 = 250;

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
    fn AttachThreadInput(id_attach: u32, id_attach_to: u32, attach: i32) -> i32;
}

#[link(name = "dwmapi")]
unsafe extern "system" {
    fn DwmSetWindowAttribute(
        hwnd: HWND,
        dw_attribute: u32,
        pv_attribute: *const c_void,
        cb_attribute: u32,
    ) -> i32;
    fn DwmGetWindowAttribute(
        hwnd: HWND,
        dw_attribute: u32,
        pv_attribute: *mut c_void,
        cb_attribute: u32,
    ) -> i32;
}

#[link(name = "shcore")]
unsafe extern "system" {
    fn GetDpiForMonitor(
        hmonitor: *mut c_void,
        dpi_type: u32,
        dpi_x: *mut u32,
        dpi_y: *mut u32,
    ) -> i32;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn OpenProcessToken(process: *mut c_void, access: u32, token: *mut *mut c_void) -> i32;
    fn GetTokenInformation(
        token: *mut c_void,
        info_class: u32,
        info: *mut c_void,
        info_len: u32,
        ret_len: *mut u32,
    ) -> i32;
    fn GetSidSubAuthorityCount(sid: *mut c_void) -> *mut u8;
    fn GetSidSubAuthority(sid: *mut c_void, sub_authority: u32) -> *mut u32;
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn SHGetKnownFolderPath(
        rfid: *const windows::core::GUID,
        flags: u32,
        token: *mut c_void,
        path: *mut *mut u16,
    ) -> i32;
}

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoTaskMemFree(pv: *mut c_void);
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentThreadId() -> u32;
    fn GetCurrentProcess() -> *mut c_void;
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
    fn CloseHandle(handle: *mut c_void) -> i32;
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
pub struct DialogFileFilter {
    pub label: String,
    /// Lowercase glob patterns (e.g. `["*.pdf"]`, `["*.png", "*.jpg"]`).
    /// Empty means show all files (`*.*`).
    pub patterns: Vec<String>,
    /// Index in the native `#32770` filter ComboBox, if backed by a real native entry.
    pub native_index: Option<usize>,
}

impl DialogFileFilter {
    pub fn preferred_extension(&self) -> Option<&str> {
        self.patterns.iter().filter_map(|pattern| literal_extension(pattern)).next()
    }
}

fn literal_extension(pattern: &str) -> Option<&str> {
    pattern.strip_prefix("*.").filter(|ext| !ext.is_empty() && !ext.contains(['*', '?']))
}

/// Update the editable name after the user explicitly selects a Save type.
pub fn filename_for_save_type(
    name: &str,
    old_type: Option<&DialogFileFilter>,
    new_type: &DialogFileFilter,
) -> Option<String> {
    if name.is_empty() || fm_contracts::matches_allowed_file_patterns(false, name, &new_type.patterns) {
        return None;
    }
    let extension = new_type.preferred_extension()?;
    let lower = name.to_lowercase();
    let old_stem = old_type
        .into_iter()
        .flat_map(|filter| filter.patterns.iter())
        .filter_map(|pattern| literal_extension(pattern))
        .filter_map(|ext| {
            let suffix = format!(".{ext}");
            let split = name.len().checked_sub(suffix.len())?;
            lower.ends_with(&suffix).then(|| name.get(..split)).flatten()
        })
        .min_by_key(|stem| stem.len());
    let stem = old_stem.or_else(|| Path::new(name).file_stem().and_then(|s| s.to_str()))?;
    Some(format!("{stem}.{extension}"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SaveDialogType {
    pub native_index: Option<usize>,
    pub quote_filename: bool,
}

/// A typed extension may identify a different format supplied by the caller.
pub fn save_dialog_type(filters: &[DialogFileFilter], active: usize, name: &str) -> SaveDialogType {
    let selected = filters.get(active).and_then(|filter| filter.native_index);
    if !name.contains('.') {
        return SaveDialogType { native_index: selected, quote_filename: false };
    }
    let matching = |filter: &DialogFileFilter| {
        !filter.patterns.is_empty() && fm_contracts::matches_allowed_file_patterns(false, name, &filter.patterns)
    };
    if let Some(native_index) = filters.get(active).filter(|filter| matching(filter))
        .and_then(|filter| filter.native_index)
        .or_else(|| filters.iter().filter(|filter| matching(filter)).find_map(|filter| filter.native_index))
    {
        // Even when the format matches, the dialog may normalize an alternate
        // suffix (such as .jpeg) to its first choice (.jpg) without an exact name.
        return SaveDialogType { native_index: Some(native_index), quote_filename: true };
    }
    // Keep the caller's selected format if it supplied no identifiable alternative.
    SaveDialogType { native_index: selected, quote_filename: true }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExternalDialog {
    pub mode: fm_contracts::app_compatibility::DialogMode,
    pub hwnd: isize,
    pub pid: u32,
    pub title: String,
    pub kind: ExternalDialogKind,
    pub rect: DialogRect,
    pub current_dir: Option<PathBuf>,
    pub initial_filename: Option<String>,
    pub filters: Vec<DialogFileFilter>,
    pub active_filter_index: usize,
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

#[repr(C)]
struct SidAndAttributes {
    sid: *mut c_void,
    attributes: u32,
}

#[repr(C)]
struct TokenMandatoryLabel {
    label: SidAndAttributes,
}

fn token_integrity_rid(process_handle: *mut c_void) -> Option<u32> {
    let mut token: *mut c_void = std::ptr::null_mut();
    if unsafe { OpenProcessToken(process_handle, TOKEN_QUERY, &mut token) } == 0 || token.is_null() {
        return None;
    }
    // TOKEN_MANDATORY_LABEL begins with a pointer and its SID contains DWORDs.
    let mut buf = [0usize; 256 / size_of::<usize>()];
    let mut ret_len = 0u32;
    let ok = unsafe {
        GetTokenInformation(
            token,
            TOKEN_INTEGRITY_LEVEL,
            buf.as_mut_ptr() as *mut c_void,
            size_of_val(&buf) as u32,
            &mut ret_len,
        )
    };
    unsafe { CloseHandle(token) };
    if ok == 0 || (ret_len as usize) < size_of::<TokenMandatoryLabel>() {
        return None;
    }
    let label = unsafe { &*(buf.as_ptr() as *const TokenMandatoryLabel) };
    if label.label.sid.is_null() {
        return None;
    }
    let count_ptr = unsafe { GetSidSubAuthorityCount(label.label.sid) };
    if count_ptr.is_null() {
        return None;
    }
    let count = unsafe { *count_ptr };
    if count == 0 {
        return None;
    }
    let rid_ptr = unsafe { GetSidSubAuthority(label.label.sid, (count - 1) as u32) };
    if rid_ptr.is_null() {
        return None;
    }
    Some(unsafe { *rid_ptr })
}

fn own_integrity_rid() -> u32 {
    static OWN_IL: OnceLock<u32> = OnceLock::new();
    *OWN_IL.get_or_init(|| {
        token_integrity_rid(unsafe { GetCurrentProcess() }).unwrap_or(0x2000)
    })
}

/// UIPI safety guard: skip elevated (higher integrity level) host processes so a medium-IL
/// FilesMate never attempts to cloak or send Win32 messages that UIPI silently rejects.
fn dialog_access(pid: u32) -> Option<fm_contracts::app_compatibility::DialogMode> {
    if pid == 0 || pid == std::process::id() {
        return None;
    }
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return None;
    }
    let mode = token_integrity_rid(handle).filter(|il| *il <= own_integrity_rid())
        .and_then(|_| crate::app_compatibility::dialog_mode(windows::Win32::Foundation::HANDLE(handle)));
    unsafe { CloseHandle(handle) };
    mode
}

fn known_folder_path(guid: windows::core::GUID) -> Option<PathBuf> {
    let mut raw: *mut u16 = std::ptr::null_mut();
    let hr = unsafe { SHGetKnownFolderPath(&guid, 0, std::ptr::null_mut(), &mut raw) };
    if hr != 0 || raw.is_null() {
        return None;
    }
    let mut len = 0usize;
    unsafe {
        while *raw.add(len) != 0 {
            len += 1;
        }
    }
    let slice = unsafe { std::slice::from_raw_parts(raw, len) };
    let path = PathBuf::from(OsString::from_wide(slice));
    unsafe { CoTaskMemFree(raw as *mut c_void) };
    path.is_dir().then_some(path)
}

fn known_folder_display_map() -> &'static HashMap<String, PathBuf> {
    static MAP: OnceLock<HashMap<String, PathBuf>> = OnceLock::new();
    MAP.get_or_init(|| {
        let mut map = HashMap::new();
        let entries: [(windows::core::GUID, &[&str]); 6] = [
            (
                windows::core::GUID::from_u128(0xB4BFCC3A_DB2C_424C_B029_7FE99A87C641),
                &["desktop", "桌面", "デスクトップ", "바탕 화면"],
            ),
            (
                windows::core::GUID::from_u128(0x374DE290_123F_4565_9164_39C4925E467B),
                &["downloads", "下载", "下載", "ダウンロード", "다운로드"],
            ),
            (
                windows::core::GUID::from_u128(0xFDD39AD0_238F_46AF_ADB4_6C85480369C7),
                &["documents", "文档", "文件", "ドキュメント", "문서"],
            ),
            (
                windows::core::GUID::from_u128(0x33E28130_4E1E_4676_835A_98395C3BC3BB),
                &["pictures", "图片", "圖片", "ピクチャ", "사진"],
            ),
            (
                windows::core::GUID::from_u128(0x4BD8D571_6D19_48D3_BE97_422220080E43),
                &["music", "音乐", "音樂", "ミュージック", "음악"],
            ),
            (
                windows::core::GUID::from_u128(0x18989B1D_99B5_455B_841C_AB7C74E4DDFC),
                &["videos", "视频", "影片", "ビデオ", "동영상"],
            ),
        ];
        for (guid, names) in entries {
            if let Some(path) = known_folder_path(guid) {
                if let Some(leaf) = path.file_name().map(|n| n.to_string_lossy().to_lowercase()) {
                    map.entry(leaf).or_insert_with(|| path.clone());
                }
                for &alias in names {
                    map.entry(alias.to_owned()).or_insert_with(|| path.clone());
                }
            }
        }
        if let Ok(od) = std::env::var("OneDrive") {
            let p = PathBuf::from(od);
            if p.is_dir() {
                map.entry("onedrive".into()).or_insert(p);
            }
        }
        map
    })
}

fn dialog_visual_rect(hwnd: HWND) -> Option<RECT> {
    let mut rect = RECT::default();
    let hr = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut rect as *mut RECT) as *mut c_void,
            std::mem::size_of::<RECT>() as u32,
        )
    };
    if hr == 0 && rect.right > rect.left && rect.bottom > rect.top {
        return Some(rect);
    }
    if unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok()
        && rect.right > rect.left
        && rect.bottom > rect.top
    {
        return Some(rect);
    }
    None
}

fn monitor_dpi_for(target: DialogRect) -> u32 {
    let rc = RECT {
        left: target.left,
        top: target.top,
        right: target.right,
        bottom: target.bottom,
    };
    let mon = unsafe { MonitorFromRect(&rc, MONITOR_DEFAULTTONEAREST) };
    if !mon.is_invalid() {
        let mut dpi_x = 0u32;
        let mut dpi_y = 0u32;
        if unsafe { GetDpiForMonitor(mon.0, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) } == 0
            && dpi_x >= 96
        {
            return dpi_x;
        }
    }
    target.dpi.max(96)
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
    // Resolve localized known/virtual folders shown in Windows 11 address bars (Desktop, Downloads, OneDrive...).
    if !candidate.is_empty() && !candidate.contains(['\\', '/']) {
        let lower = candidate.to_lowercase();
        if let Some(known) = known_folder_display_map().get(&lower) {
            return Some(known.clone());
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
    dialog_kind(title, ok_button_text, has_browse_tree, "", false, false)
}

// A caller can replace both the caption and the OK label. The common item
// dialog still exposes the name field (stc3) and a plain edt1 for folder
// selection, versus the file-name combo (cmb13), even without file filters.
fn dialog_kind(title: &str, ok: &str, browse_tree: bool, label: &str, plain_edit: bool, filename_combo: bool) -> ExternalDialogKind {
    use ExternalDialogKind::{Open, Save, SelectFolder};
    if browse_tree { return SelectFolder; }
    let clean = |s: &str| s.replace('&', "").trim().to_lowercase();
    let field = clean(label);
    let field = field.split(['(', '（', ':', '：']).next().unwrap_or("").trim();
    let file_label = matches!(field, "file name" | "filename" | "文件名" | "檔案名稱" | "檔名" | "ファイル名" | "파일 이름");
    if matches!(field, "folder" | "directory" | "文件夹" | "資料夾" | "目录" | "目錄" | "フォルダー" | "フォルダ" | "폴더") {
        return SelectFolder;
    }
    let save = |s: &str| ["保存", "另存", "儲存", "导出", "匯出", "エクスポート", "저장"]
        .iter().any(|word| s.contains(word))
        || s.split(|c: char| !c.is_alphabetic()).any(|word| matches!(word, "save" | "export"));
    let folder = |s: &str| {
        ["选择文件夹", "选择目录", "浏览文件夹", "打开文件夹", "上传文件夹", "選擇資料夾", "選擇目錄",
         "瀏覽資料夾", "開啟資料夾", "フォルダーの選択", "フォルダーを選択", "フォルダの選択", "フォルダを選択",
         "フォルダーを開く", "フォルダを開く", "폴더 선택"].iter().any(|word| s.contains(word))
        || {
            let mut words = s.split(|c: char| !c.is_alphabetic()).filter(|w| !w.is_empty());
            matches!(words.next_back(), Some("folder" | "directory" | "folders" | "directories"))
                && !words.any(|w| matches!(w, "file" | "files"))
        }
    };
    let ok = clean(ok);
    let title = clean(title);
    let file_input = filename_combo || file_label;
    if !file_input && folder(&ok) { return SelectFolder; }
    if save(&ok) { return Save; }
    if !file_input && (plain_edit || folder(&title)) { return SelectFolder; }
    if save(&title) { Save } else { Open }
}

#[derive(Default)]
struct ChildProbe {
    has_dui: bool,
    has_shell_view: bool,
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
        "ComboBoxEx32" | "Edit" => {
            if unsafe { IsWindowVisible(child) }.as_bool() {
                probe.has_filename_input = true;
            }
        }
        "ToolbarWindow32" => {
            if probe.address_path.is_none() {
                let mut text = window_text(child);
                if text.is_empty() && unsafe { GetDlgCtrlID(child) } == 1001 {
                    text = control_text_timeout(child).unwrap_or_default();
                }
                if let Some(path) = parse_address_bar_path(&text) {
                    probe.address_path = Some(path);
                }
            }
        }
        _ => {}
    }
    BOOL(1)
}

pub fn is_dialog_from_process(raw_hwnd: isize, expected_pid: u32) -> bool {
    if expected_pid == 0 || !is_dialog_alive(raw_hwnd) {
        return false;
    }
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(HWND(raw_hwnd as *mut _), Some(&mut pid)) };
    pid == expected_pid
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
    if window_class(hwnd) != "#32770" {
        return None;
    }
    // An excluded app is never probed for filenames, filters or child controls.
    let mode = dialog_access(pid)?;
    let mut probe = ChildProbe::default();
    if let Ok(ok_btn) = unsafe { GetDlgItem(Some(hwnd), IDOK) } {
        if !ok_btn.0.is_null() {
            probe.has_ok_button = true;
            probe.ok_button_text = control_text_timeout(ok_btn).unwrap_or_default();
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
    let is_browse_dialog = probe.has_ok_button && browse_tree::tree(hwnd).is_some();
    if !is_file_dialog && !is_browse_dialog {
        return None;
    }
    let rect = dialog_visual_rect(hwnd)?;
    if rect.right - rect.left < 240 || rect.bottom - rect.top < 160 {
        return None;
    }
    let dpi = monitor_dpi_for(DialogRect {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
        dpi: unsafe { GetDpiForWindow(hwnd) }.max(96),
    });
    let title = window_text(hwnd);
    const IDC_FILENAME_LABEL: i32 = 1090; // stc3, shared by files and folders
    let child = |id, class: &str| unsafe { GetDlgItem(Some(hwnd), id) }.ok()
        .filter(|child| !child.0.is_null() && window_class(*child) == class);
    let label = child(IDC_FILENAME_LABEL, "Static").and_then(control_text_timeout).unwrap_or_default();
    let plain_edit = probe.has_dui && child(IDC_EDIT_FILENAME, "Edit").is_some();
    let filename_combo = child(IDC_COMBO_FILENAME, "ComboBoxEx32").is_some()
        || child(IDC_COMBO_FILENAME, "ComboBox").is_some();
    let kind = dialog_kind(&title, &probe.ok_button_text, is_browse_dialog, &label, plain_edit, filename_combo);
    let initial_filename = find_filename_edit(hwnd)
        .and_then(control_text_timeout)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let (filters, active_filter_index) = if kind == ExternalDialogKind::SelectFolder {
        (Vec::new(), 0)
    } else {
        read_dialog_filters(hwnd, kind)
    };
    Some(ExternalDialog {
        mode,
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
        filters,
        active_filter_index,
    })
}

/// Parse a Windows Common Item Dialog filter ComboBox entry such as `"PDF 文件 (*.pdf)"`,
/// `"图片文件 (*.png; *.jpg; *.webp)"`, or `"所有文件 (*.*)"`.
pub fn parse_dialog_filter_label(label: &str, native_index: Option<usize>) -> DialogFileFilter {
    let trimmed = label.trim().to_owned();
    let mut paren_groups: Vec<&str> = Vec::new();
    let bytes = trimmed.as_bytes();
    let mut start: Option<usize> = None;
    for (idx, ch) in trimmed.char_indices() {
        match ch {
            '(' | '（' => {
                start = Some(idx + ch.len_utf8());
            }
            ')' | '）' => {
                if let Some(s) = start.take() {
                    if s < idx && idx <= bytes.len() {
                        paren_groups.push(&trimmed[s..idx]);
                    }
                }
            }
            _ => {}
        }
    }
    let extract_tokens = |src: &str| -> (bool, Vec<String>) {
        let mut all_files = false;
        let mut pats = Vec::new();
        for raw in src.split(|c: char| matches!(c, ';' | ',' | '；' | '、') || c.is_whitespace()) {
            let tok = raw.trim().to_ascii_lowercase();
            if tok.is_empty() {
                continue;
            }
            if tok == "*" || tok == "*.*" {
                all_files = true;
                continue;
            }
            if tok.contains('*') || tok.contains('?') {
                if !pats.contains(&tok) {
                    pats.push(tok);
                }
            } else if let Some(ext) = tok.strip_prefix('.') {
                if !ext.is_empty() && ext.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-') {
                    let norm = format!("*.{ext}");
                    if !pats.contains(&norm) {
                        pats.push(norm);
                    }
                }
            } else if tok.contains('.')
                && !tok.starts_with('.')
                && !tok.ends_with('.')
                && tok.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
            {
                // Exact filename filter inside parens such as `(CMakeLists.txt)` or `(package.json)`.
                if !pats.contains(&tok) {
                    pats.push(tok);
                }
            }
        }
        (all_files, pats)
    };

    let mut chosen_patterns: Option<Vec<String>> = None;
    for group in paren_groups.into_iter().rev() {
        let (all_files, pats) = extract_tokens(group);
        if all_files {
            chosen_patterns = Some(Vec::new());
            break;
        }
        if !pats.is_empty() {
            chosen_patterns = Some(pats);
            break;
        }
    }
    let patterns = match chosen_patterns {
        Some(pats) => pats,
        None => {
            let (all_files, pats) = extract_tokens(&trimmed);
            if all_files { Vec::new() } else { pats }
        }
    };
    DialogFileFilter {
        label: trimmed,
        patterns,
        native_index,
    }
}

fn combo_count(combo: HWND) -> usize {
    let mut res: usize = 0;
    let ok = unsafe {
        SendMessageTimeoutW(
            combo,
            CB_GETCOUNT,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            100,
            Some(&mut res),
        )
    };
    if ok.0 == 0 || (res as isize) <= 0 {
        0
    } else {
        res.min(256)
    }
}

fn combo_cursel(combo: HWND) -> Option<usize> {
    let mut res: usize = 0;
    let ok = unsafe {
        SendMessageTimeoutW(
            combo,
            CB_GETCURSEL,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            100,
            Some(&mut res),
        )
    };
    (ok.0 != 0 && (res as isize) >= 0).then_some(res)
}

fn combo_item_text(combo: HWND, index: usize) -> Option<String> {
    let mut len: usize = 0;
    let ok = unsafe {
        SendMessageTimeoutW(
            combo,
            CB_GETLBTEXTLEN,
            WPARAM(index),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            100,
            Some(&mut len),
        )
    };
    if ok.0 == 0 || (len as isize) <= 0 || len > 1024 {
        return None;
    }
    let mut buf = vec![0u16; len + 2];
    let mut copied: usize = 0;
    let ok = unsafe {
        SendMessageTimeoutW(
            combo,
            CB_GETLBTEXT,
            WPARAM(index),
            LPARAM(buf.as_mut_ptr() as isize),
            SMTO_ABORTIFHUNG,
            100,
            Some(&mut copied),
        )
    };
    if ok.0 == 0 || (copied as isize) <= 0 {
        return None;
    }
    let end = copied.min(buf.len());
    let nul = buf[..end].iter().position(|&c| c == 0).unwrap_or(end);
    let text = String::from_utf16_lossy(&buf[..nul]).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

struct FilterComboFinder {
    best: Option<(u8, HWND)>,
}

fn score_filter_combo(combo: HWND, ctrl_id: i32) -> u8 {
    let count = combo_count(combo);
    if count == 0 {
        return 0;
    }
    if ctrl_id == IDC_COMBO_FILTER {
        return 100;
    }
    let mut has_glob_or_all = false;
    let mut looks_like_encoding = false;
    for i in 0..count.min(4) {
        if let Some(txt) = combo_item_text(combo, i) {
            let lower = txt.to_ascii_lowercase();
            if lower.contains("*.")
                || lower.contains("*.*")
                || lower.contains("all files")
                || txt.contains("所有文件")
                || txt.contains("所有檔案")
                || txt.contains("すべてのファイル")
            {
                has_glob_or_all = true;
            }
            if matches!(lower.as_str(), "ansi" | "utf-8" | "utf-8 with bom" | "utf-16 le" | "utf-16 be") {
                looks_like_encoding = true;
            }
        }
    }
    if has_glob_or_all {
        80
    } else if looks_like_encoding {
        0
    } else {
        // Fallback candidate (e.g. Chrome "Custom Files" without explicit `*.ext`)
        20
    }
}

unsafe extern "system" fn find_filter_combo_child(child: HWND, lparam: LPARAM) -> BOOL {
    let finder = unsafe { &mut *(lparam.0 as *mut FilterComboFinder) };
    if window_class(child) != "ComboBox" {
        return BOOL(1);
    }
    let ctrl_id = unsafe { GetDlgCtrlID(child) };
    if ctrl_id == IDC_COMBO_FILENAME || ctrl_id == IDC_COMBO_FILENAME_MODERN {
        return BOOL(1);
    }
    if let Ok(parent) = unsafe { GetParent(child) } {
        if window_class(parent) == "ComboBoxEx32" {
            return BOOL(1);
        }
    }
    let mut edit_check = EditFinder { found: None };
    let _ = unsafe {
        EnumChildWindows(
            Some(child),
            Some(find_edit_child),
            LPARAM((&mut edit_check as *mut EditFinder) as isize),
        )
    };
    if edit_check.found.is_some() {
        return BOOL(1);
    }
    let score = score_filter_combo(child, ctrl_id);
    if score > 0 && finder.best.is_none_or(|(best_score, _)| score > best_score) {
        finder.best = Some((score, child));
        if score >= 100 {
            return BOOL(0);
        }
    }
    BOOL(1)
}

fn find_filter_combobox(dialog: HWND) -> Option<HWND> {
    if let Ok(combo) = unsafe { GetDlgItem(Some(dialog), IDC_COMBO_FILTER) } {
        if !combo.0.is_null() && window_class(combo) == "ComboBox" && combo_count(combo) > 0 {
            return Some(combo);
        }
    }
    let mut finder = FilterComboFinder { best: None };
    let _ = unsafe {
        EnumChildWindows(
            Some(dialog),
            Some(find_filter_combo_child),
            LPARAM((&mut finder as *mut FilterComboFinder) as isize),
        )
    };
    finder.best.map(|(_, hwnd)| hwnd)
}

fn read_dialog_filters(dialog: HWND, kind: ExternalDialogKind) -> (Vec<DialogFileFilter>, usize) {
    let Some(combo) = find_filter_combobox(dialog) else {
        return (Vec::new(), 0);
    };
    let count = combo_count(combo);
    if count == 0 {
        return (Vec::new(), 0);
    }
    let cur = combo_cursel(combo);
    let mut filters = Vec::with_capacity(count + 1);
    let mut active_idx = 0usize;
    for i in 0..count {
        if let Some(label) = combo_item_text(combo, i) {
            if Some(i) == cur {
                active_idx = filters.len();
            }
            filters.push(parse_dialog_filter_label(&label, Some(i)));
        }
    }
    if kind == ExternalDialogKind::Open
        && !filters.is_empty()
        && !filters.iter().any(|f| f.patterns.is_empty())
    {
        filters.push(DialogFileFilter {
            label: "所有文件 (*.*)".to_owned(),
            patterns: Vec::new(),
            native_index: None,
        });
    }
    let clamped = active_idx.min(filters.len().saturating_sub(1));
    (filters, clamped)
}

/// Sync the combo and let Windows process the type change before writing the filename.
fn set_dialog_filter_index(dialog: HWND, native_index: usize) -> Result<bool, String> {
    let combo = find_filter_combobox(dialog).ok_or("未找到系统对话框的文件类型")?;
    if combo_cursel(combo) == Some(native_index) {
        return Ok(false);
    }
    let mut res = 0usize;
    let updated = unsafe {
        SendMessageTimeoutW(
            combo,
            CB_SETCURSEL,
            WPARAM(native_index),
            LPARAM(0),
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            300,
            Some(&mut res),
        )
    };
    if updated.0 == 0 || res != native_index {
        return Err("系统对话框无法切换文件类型".into());
    }
    // Common Item Dialog commits the selection on SELENDOK. SELCHANGE alone
    // can leave the caller's GetFileTypeIndex on the old encoder.
    for notification in [CBN_SELENDOK, CBN_SELCHANGE] {
        if !notify_combo(dialog, combo, notification) {
            return Err("系统对话框未确认文件类型".into());
        }
    }
    Ok(true)
}

fn notify_combo(dialog: HWND, combo: HWND, notification: u32) -> bool {
    let ctrl_id = unsafe { GetDlgCtrlID(combo) } as u32;
    let notify_target = unsafe { GetParent(combo) }.unwrap_or(dialog);
    let wparam = WPARAM(((notification << 16) | (ctrl_id & 0xFFFF)) as usize);
    unsafe {
        SendMessageTimeoutW(
            notify_target,
            WM_COMMAND,
            wparam,
            LPARAM(combo.0 as isize),
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            450,
            None,
        )
        .0 != 0
    }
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

unsafe extern "system" fn find_combo_edit(child: HWND, lparam: LPARAM) -> BOOL {
    if window_class(child) == "Edit"
        && unsafe { GetDlgCtrlID(child) } == 1001
        && unsafe { GetParent(child) }.is_ok_and(|combo| {
            window_class(combo) == "ComboBox"
                && unsafe { GetParent(combo) }.is_ok_and(|sink| window_class(sink) == "FloatNotifySink")
        })
    {
        return unsafe { find_edit_child(child, lparam) };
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
    // A custom Edit can precede the filename in tab order (especially on
    // Open). Prefer the shell's filename combo before the legacy fallback.
    let mut preferred = EditFinder { found: None };
    let _ = unsafe {
        EnumChildWindows(
            Some(dialog),
            Some(find_combo_edit),
            LPARAM((&mut preferred as *mut EditFinder) as isize),
        )
    };
    if preferred.found.is_some() {
        return preferred.found;
    }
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

fn send_save_filename(dialog: HWND, text: &Path) -> Result<(), String> {
    let edit = find_filename_edit(dialog).ok_or("未找到目标对话框的文件名输入框")?;
    send_text_to_edit(edit, text)?;
    if let Ok(combo) = unsafe { GetParent(edit) }
        && matches!(window_class(combo).as_str(), "ComboBox" | "ComboBoxEx32")
        && !notify_combo(dialog, combo, CBN_EDITCHANGE)
    {
        return Err("系统对话框未确认文件名".into());
    }
    Ok(())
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

/// Visually cloak a third-party `#32770` file dialog (`WS_EX_LAYERED` + `alpha = 0` + DWM
/// transitions disabled) while keeping its modal message loop alive and responsive to
/// `WM_SETTEXT` / `WM_COMMAND`.
pub fn cloak_dialog(raw_hwnd: isize) -> bool {
    if raw_hwnd == 0 {
        return false;
    }
    let hwnd = HWND(raw_hwnd as *mut _);
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return false;
    }
    let disable_transitions: u32 = 1;
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&disable_transitions as *const u32).cast(),
            std::mem::size_of::<u32>() as u32,
        );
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
        cloaked_map().lock().unwrap_or_else(|e| e.into_inner())
            .entry(raw_hwnd).or_insert(had_layered);
    } else {
        // Do not leave our added style on a host that rejected the alpha change.
        let transitions: u32 = 0;
        unsafe {
            if !had_layered {
                let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex);
            }
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_TRANSITIONS_FORCEDISABLED,
                (&transitions as *const u32).cast(), std::mem::size_of::<u32>() as u32);
        }
    }
    ok
}

/// Restore a previously cloaked `#32770` dialog back to 100% opaque visibility.
pub fn uncloak_dialog(raw_hwnd: isize) {
    if raw_hwnd == 0 {
        return;
    }
    // A shortcut-only dialog was never ours to restyle.
    let Some(had_layered) = cloaked_map().lock().unwrap_or_else(|e| e.into_inner()).remove(&raw_hwnd)
    else { return; };
    let hwnd = HWND(raw_hwnd as *mut _);
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return;
    }
    let enable_transitions: u32 = 0;
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&enable_transitions as *const u32).cast(),
            std::mem::size_of::<u32>() as u32,
        );
    }
    let _ = unsafe { SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA) };
    if !had_layered {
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

/// Give the cloaked system dialog focus before its foreground replacement closes.
pub fn return_picker_focus(picker_hwnd: isize, dialog_hwnd: isize, dialog_pid: u32) {
    if picker_hwnd == 0 {
        return;
    }
    if ACTIVE_PICKER_HWND
        .compare_exchange(picker_hwnd, 0, Ordering::AcqRel, Ordering::Acquire)
        .is_err_and(|active| active != 0)
    {
        return;
    }
    if unsafe { GetForegroundWindow() }.0 as isize != picker_hwnd
        || !is_dialog_alive(dialog_hwnd)
    {
        return;
    }

    let dialog = HWND(dialog_hwnd as *mut _);
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(dialog, Some(&mut pid)) };
    if pid != dialog_pid || pid == 0 {
        return;
    }
    if unsafe { SetForegroundWindow(dialog) }.as_bool() {
        // Activation crosses input queues. Give the owner time to process it before
        // closing our window, with a short limit for an unresponsive caller.
        let _ = unsafe {
            SendMessageTimeoutW(
                dialog,
                WM_NULL,
                WPARAM(0),
                LPARAM(0),
                SMTO_ABORTIFHUNG | SMTO_BLOCK,
                40,
                None,
            )
        };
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

/// Apply the picker fields when the user switches back to the original dialog.
pub fn restore_dialog_fields(
    raw_hwnd: isize,
    native_index: Option<usize>,
    filename: Option<&str>,
) -> Result<(), String> {
    if !is_dialog_alive(raw_hwnd) {
        return Err("目标系统对话框已关闭".into());
    }
    let dialog = HWND(raw_hwnd as *mut _);
    let changed = native_index.map(|index| set_dialog_filter_index(dialog, index))
        .transpose()?.unwrap_or(false);
    if let Some(name) = filename {
        if changed {
            thread::sleep(Duration::from_millis(60));
        }
        send_save_filename(dialog, Path::new(name))?;
    }
    Ok(())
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
    if let Some(tree) = browse_tree::tree(dialog) {
        return browse_tree::select(dialog, tree, folder, false);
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
    let edit = find_filename_edit(dialog).ok_or_else(|| "未找到目标对话框的文件名输入框".to_owned())?;
    send_text_to_edit(edit, parent)?;
    trigger_dialog_ok(dialog)?;
    // Poll until the native dialog finishes navigating (edit clears or dialog closes) instead of blind sleep.
    let parent_text = parent.to_string_lossy().to_ascii_lowercase();
    let nav_deadline = Instant::now() + Duration::from_millis(1200);
    while Instant::now() < nav_deadline {
        thread::sleep(Duration::from_millis(25));
        if !unsafe { IsWindow(Some(dialog)) }.as_bool() {
            return Ok(());
        }
        if let Some(cur_edit) = find_filename_edit(dialog) {
            let cur = control_text_timeout(cur_edit).unwrap_or_default();
            if cur.trim().is_empty() || cur.trim().to_ascii_lowercase() != parent_text {
                break;
            }
        }
    }
    if !unsafe { IsWindow(Some(dialog)) }.as_bool() {
        return Ok(());
    }
    let edit = find_filename_edit(dialog).ok_or_else(|| "未找到目标对话框的文件名输入框".to_owned())?;
    send_str_to_edit(edit, &quoted)?;
    thread::sleep(Duration::from_millis(35));
    trigger_dialog_ok(dialog)?;
    schedule_uncloak_if_still_open(raw_hwnd);
    Ok(())
}

fn schedule_uncloak_if_still_open(raw_hwnd: isize) {
    let _ = thread::Builder::new().name("fm-dialog-submit-guard".into()).spawn(move || {
        thread::sleep(Duration::from_millis(450));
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
    if let Some(tree) = browse_tree::tree(dialog) {
        browse_tree::select(dialog, tree, path, true)?;
        schedule_uncloak_if_still_open(raw_hwnd);
        return Ok(());
    }
    let edit = find_filename_edit(dialog).ok_or_else(|| "未找到目标对话框的文件名输入框".to_owned())?;
    // Sending the current folder as text makes the shell navigate to itself.
    // In that case edt1 can retain the full path indefinitely. Confirm the
    // existing folder with an empty field, exactly like the native picker.
    let folder = path.is_dir().then(|| classify_dialog(raw_hwnd)).flatten()
        .filter(|d| d.kind == ExternalDialogKind::SelectFolder);
    let already_here = folder.as_ref().is_some_and(|d| d.current_dir.as_deref() == Some(path));
    if already_here {
        send_str_to_edit(edit, "")?;
    } else {
        send_text_to_edit(edit, path)?;
    }
    thread::sleep(Duration::from_millis(35));
    trigger_dialog_ok(dialog)?;
    if let Some(picker) = folder.filter(|_| !already_here) {
        // The first OK can navigate instead of committing. Never clear a
        // changed field and confirm a different folder on a timeout.
        let deadline = Instant::now() + Duration::from_millis(1200);
        while Instant::now() < deadline {
            thread::sleep(Duration::from_millis(45));
            if !is_dialog_from_process(raw_hwnd, picker.pid) { break; }
            let Some(current) = classify_dialog(raw_hwnd) else { continue; };
            if current.pid != picker.pid || current.kind != ExternalDialogKind::SelectFolder { break; }
            if current.current_dir.as_deref() != Some(path) { continue; }
            let Some(edit) = find_filename_edit(dialog) else { break; };
            send_str_to_edit(edit, "")?;
            thread::sleep(Duration::from_millis(25));
            if is_dialog_from_process(raw_hwnd, picker.pid) {
                trigger_dialog_ok(dialog)?;
            }
            break;
        }
    }
    schedule_uncloak_if_still_open(raw_hwnd);
    Ok(())
}

/// Commit a Save selection through the original dialog, which owns the encoder and confirmation.
pub fn submit_save_path_to_dialog(
    raw_hwnd: isize,
    path: &Path,
    native_index: Option<usize>,
    explicit_filename: bool,
) -> Result<(), String> {
    if !is_dialog_alive(raw_hwnd) {
        return Err("目标系统对话框已关闭".into());
    }
    let dialog = HWND(raw_hwnd as *mut _);
    if let Some(index) = native_index
        && set_dialog_filter_index(dialog, index)?
    {
        // The native type change can post a filename edit after the notification returns.
        thread::sleep(Duration::from_millis(60));
    }
    let native_path = path.as_os_str().encode_wide()
        .map(|part| if part == u16::from(b'/') { u16::from(b'\\') } else { part })
        .collect::<Vec<_>>();
    let native_path = OsString::from_wide(&native_path);
    if explicit_filename {
        // Quoting an exact name is the common dialog's way to request no appended suffix.
        let mut quoted = OsString::from("\"");
        quoted.push(native_path);
        quoted.push("\"");
        send_save_filename(dialog, Path::new(&quoted))?;
    } else {
        send_save_filename(dialog, Path::new(&native_path))?;
    }
    thread::sleep(Duration::from_millis(60));
    trigger_dialog_ok(dialog)?;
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

static COMPANION_BAR_HEIGHT_BITS: AtomicU32 = AtomicU32::new(38.0_f32.to_bits());
static LAST_COMPANION_GEOM: OnceLock<Mutex<(isize, i32, i32, i32, i32)>> = OnceLock::new();

fn last_companion_geom() -> &'static Mutex<(isize, i32, i32, i32, i32)> {
    LAST_COMPANION_GEOM.get_or_init(|| Mutex::new((0, 0, 0, 0, 0)))
}

/// Apply WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST and position the companion bar without stealing focus.
pub fn position_companion_window(companion_hwnd: isize, target: DialogRect, bar_height_logical: f32) {
    if companion_hwnd == 0 {
        return;
    }
    COMPANION_BAR_HEIGHT_BITS.store(bar_height_logical.to_bits(), Ordering::Release);
    let hwnd = HWND(companion_hwnd as *mut _);
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return;
    }
    let (w_left, w_top, w_right, w_bottom) = work_area_for(target);
    let effective_target = DialogRect {
        dpi: monitor_dpi_for(target),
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
    let prev = last_companion_geom().lock().ok().map(|g| *g).unwrap_or((0, 0, 0, 0, 0));
    if prev == (companion_hwnd, left, top, width, height) && unsafe { IsWindowVisible(hwnd) }.as_bool() {
        return;
    }
    let same_size = prev.0 == companion_hwnd && prev.3 == width && prev.4 == height;
    let already_visible = unsafe { IsWindowVisible(hwnd) }.as_bool();
    if let Ok(mut g) = last_companion_geom().lock() {
        *g = (companion_hwnd, left, top, width, height);
    }
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let desired = ex
            | (WS_EX_NOACTIVATE.0 as isize)
            | (WS_EX_TOOLWINDOW.0 as isize)
            | (WS_EX_TOPMOST.0 as isize);
        if desired != ex {
            let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, desired);
        }
        let mut flags = SWP_NOACTIVATE;
        if already_visible {
            flags |= SWP_NOZORDER;
            if same_size {
                flags |= SWP_NOSIZE | SWP_NOREDRAW;
            }
        } else {
            flags |= SWP_SHOWWINDOW;
        }
        let _ = SetWindowPos(
            hwnd,
            if already_visible { None } else { Some(HWND_TOPMOST) },
            left,
            top,
            width,
            height,
            flags,
        );
    }
}

/// Ultra-fast, zero-IPC geometry sync invoked directly from `EVENT_OBJECT_LOCATIONCHANGE`
/// on the WinEvent thread. Never calls `classify_dialog`, `EnumChildWindows`, `SendMessageTimeoutW`,
/// or `cx.notify()`.
fn sync_companion_geometry_fast(state: &HookState, dialog_hwnd: HWND) {
    let companion_hwnd = state.own_companion_hwnd.load(Ordering::Acquire);
    if companion_hwnd == 0 {
        return;
    }
    let Some(rect) = dialog_visual_rect(dialog_hwnd) else {
        return;
    };
    let raw_dpi = unsafe { GetDpiForWindow(dialog_hwnd) }.max(96);
    let mut target = DialogRect {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
        dpi: raw_dpi,
    };
    target.dpi = monitor_dpi_for(target);
    let (w_left, w_top, w_right, w_bottom) = work_area_for(target);
    let bar_h = f32::from_bits(COMPANION_BAR_HEIGHT_BITS.load(Ordering::Acquire)).max(32.0);
    let (left, top, width, height) = compute_dock_rect_in_work(
        target,
        bar_h,
        w_left,
        w_top,
        w_right,
        w_bottom,
    );
    let prev = last_companion_geom().lock().ok().map(|g| *g).unwrap_or((0, 0, 0, 0, 0));
    if prev == (companion_hwnd, left, top, width, height) {
        return;
    }
    let same_size = prev.0 == companion_hwnd && prev.3 == width && prev.4 == height;
    if let Ok(mut g) = last_companion_geom().lock() {
        *g = (companion_hwnd, left, top, width, height);
    }
    if let Ok(mut meta) = state.tracked_meta.lock() {
        if let Some(m) = meta.as_mut() {
            m.rect = target;
        }
    }
    let ch = HWND(companion_hwnd as *mut _);
    if !unsafe { IsWindow(Some(ch)) }.as_bool() {
        return;
    }
    let mut flags = SWP_NOACTIVATE | SWP_NOZORDER | SWP_ASYNCWINDOWPOS;
    if same_size {
        flags |= SWP_NOSIZE | SWP_NOREDRAW;
    }
    unsafe {
        let _ = SetWindowPos(ch, None, left, top, width, height, flags);
    }
}

fn force_foreground(hwnd: HWND) {
    unsafe {
        let fg = GetForegroundWindow();
        let me = GetCurrentThreadId();
        let fg_tid = if fg.0.is_null() {
            0
        } else {
            GetWindowThreadProcessId(fg, None)
        };
        let target_tid = GetWindowThreadProcessId(hwnd, None);
        let attach_fg = fg_tid != 0 && fg_tid != me;
        let attach_target = target_tid != 0 && target_tid != me && target_tid != fg_tid;
        if attach_fg {
            let _ = AttachThreadInput(me, fg_tid, 1);
        }
        if attach_target {
            let _ = AttachThreadInput(me, target_tid, 1);
        }
        let _ = BringWindowToTop(hwnd);
        let _ = SetForegroundWindow(hwnd);
        if attach_target {
            let _ = AttachThreadInput(me, target_tid, 0);
        }
        if attach_fg {
            let _ = AttachThreadInput(me, fg_tid, 0);
        }
    }
}

/// Toggle `HWND_TOPMOST` / `HWND_NOTOPMOST` on any FilesMate window (e.g. Quick Preview launched from a topmost picker).
pub fn set_window_topmost(raw_hwnd: isize, topmost: bool) {
    if raw_hwnd == 0 {
        return;
    }
    let hwnd = HWND(raw_hwnd as *mut _);
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return;
    }
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            Some(if topmost { HWND_TOPMOST } else { HWND_NOTOPMOST }),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

/// Raise and focus our topmost handoff picker (e.g. when the user clicks the modal-blocked caller window).
pub fn focus_topmost_picker(picker_hwnd: isize) {
    if picker_hwnd == 0 {
        return;
    }
    let hwnd = HWND(picker_hwnd as *mut _);
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return;
    }
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
        );
    }
    force_foreground(hwnd);
}

/// Center a FilesMate handoff picker cleanly in front of the target external dialog,
/// keeping it genuinely `HWND_TOPMOST` with locked keyboard focus (just like a native modal file dialog).
pub fn center_topmost_over(picker_hwnd: isize, target: DialogRect, logical_w: f32, logical_h: f32) {
    if picker_hwnd == 0 {
        return;
    }
    let hwnd = HWND(picker_hwnd as *mut _);
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return;
    }
    let (w_left, w_top, w_right, w_bottom) = work_area_for(target);
    // Use the target monitor's actual Per-Monitor V2 DPI so dragging across 150% -> 100% monitors never overshoots.
    let scale = (monitor_dpi_for(target) as f32) / 96.0;
    let width = ((logical_w * scale).round() as i32).min((w_right - w_left - 24).max(720));
    let height = ((logical_h * scale).round() as i32).min((w_bottom - w_top - 24).max(480));
    let cx = target.left + target.width() / 2;
    let cy = target.top + target.height() / 2;
    let left = (cx - width / 2).clamp(w_left + 12, (w_right - width - 12).max(w_left));
    let top = (cy - height / 2).clamp(w_top + 12, (w_bottom - height - 12).max(w_top));
    let mut actual = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut actual) }.is_ok()
        && actual.left == left && actual.top == top
        && actual.right - actual.left == width && actual.bottom - actual.top == height
        && unsafe { GetForegroundWindow() } == hwnd
        && unsafe { IsWindowVisible(hwnd) }.as_bool()
    { return; }
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            left,
            top,
            width,
            height,
            SWP_SHOWWINDOW,
        );
    }
    force_foreground(hwnd);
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

struct TrackedMeta {
    rect: DialogRect,
    kind: ExternalDialogKind,
    current_dir: Option<PathBuf>,
    filters: Vec<DialogFileFilter>,
    active_filter_index: usize,
}

impl TrackedMeta {
    fn needs_handoff_metadata(&self) -> bool {
        self.current_dir.is_none()
            || self.kind != ExternalDialogKind::SelectFolder && self.filters.is_empty()
    }
}

struct HandoffProbe {
    target: isize,
    next: Instant,
    interval: Duration,
}

impl HandoffProbe {
    fn take_if_due(probe: &mut Option<Self>, target: isize, now: Instant) -> bool {
        if probe.as_ref().is_none_or(|old| old.target != target) {
            *probe = Some(Self { target, next: now, interval: Duration::from_millis(150) });
        }
        let probe = probe.as_mut().unwrap();
        if now < probe.next { return false; }
        probe.next = now + probe.interval;
        probe.interval = (probe.interval * 2).min(Duration::from_secs(2));
        true
    }
}

struct HookState {
    tx: SyncSender<CompanionEvent>,
    tracked_hwnd: AtomicIsize,
    tracked_pid: AtomicU32,
    tracked_meta: Mutex<Option<TrackedMeta>>,
    handoff_probe: Mutex<Option<HandoffProbe>>,
    own_companion_hwnd: AtomicIsize,
    provisional_cloaks: Mutex<HashMap<isize, Instant>>,
}

static HOOK_STATE: OnceLock<Mutex<Option<Arc<HookState>>>> = OnceLock::new();
static WATCHER_THREAD_ID: AtomicU32 = AtomicU32::new(0);
static WATCHER_RUNNING: AtomicBool = AtomicBool::new(false);
static AUTO_HANDOFF_ENABLED: AtomicBool = AtomicBool::new(true);
static ACTIVE_PICKER_HWND: AtomicIsize = AtomicIsize::new(0);
static MOVING_PICKER_HWND: AtomicIsize = AtomicIsize::new(0);
static SYSTEM_MODE_HWNDS: OnceLock<Mutex<HashSet<isize>>> = OnceLock::new();

fn system_mode_set() -> &'static Mutex<HashSet<isize>> {
    SYSTEM_MODE_HWNDS.get_or_init(|| Mutex::new(HashSet::new()))
}

pub fn set_auto_handoff(enabled: bool) {
    AUTO_HANDOFF_ENABLED.store(enabled, Ordering::Release);
}

pub fn mark_system_mode(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    if let Ok(mut set) = system_mode_set().lock() {
        set.insert(hwnd);
    }
}

pub fn clear_system_mode(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    if let Ok(mut set) = system_mode_set().lock() {
        set.remove(&hwnd);
    }
}

pub fn clear_all_system_mode() {
    if let Ok(mut set) = system_mode_set().lock() {
        set.clear();
    }
}

fn is_system_mode(hwnd: isize) -> bool {
    system_mode_set()
        .lock()
        .ok()
        .is_some_and(|set| set.contains(&hwnd))
}

pub fn set_active_picker_hwnd(hwnd: isize) {
    ACTIVE_PICKER_HWND.store(hwnd, Ordering::Release);
    let tid = WATCHER_THREAD_ID.load(Ordering::Acquire);
    if tid != 0 {
        let _ = unsafe { PostThreadMessageW(tid, WM_APP_SYNC_HOOKS, WPARAM(0), LPARAM(0)) };
    }
}

pub fn set_picker_move_size(hwnd: isize, moving: bool) {
    if moving { MOVING_PICKER_HWND.store(hwnd, Ordering::Release); }
    else { let _ = MOVING_PICKER_HWND.compare_exchange(hwnd, 0, Ordering::AcqRel, Ordering::Acquire); }
}

pub fn picker_move_size_active(hwnd: isize) -> bool {
    hwnd != 0 && MOVING_PICKER_HWND.load(Ordering::Acquire) == hwnd
}

fn hook_state_slot() -> &'static Mutex<Option<Arc<HookState>>> {
    HOOK_STATE.get_or_init(|| Mutex::new(None))
}

fn hook_state() -> Option<Arc<HookState>> {
    hook_state_slot().lock().ok()?.clone()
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

fn should_pre_cloak(root: HWND) -> bool {
    let raw = root.0 as isize;
    if raw == 0 || is_system_mode(raw) || window_class(root) != "#32770" {
        return false;
    }
    if ACTIVE_PICKER_HWND.load(Ordering::Acquire) != 0 {
        return false;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(root, Some(&mut pid)) };
    dialog_access(pid).is_some_and(|mode| mode.auto_pick(AUTO_HANDOFF_ENABLED.load(Ordering::Acquire)))
}

fn maybe_pre_cloak_dialog(state: &HookState, root: HWND) {
    if !should_pre_cloak(root) {
        return;
    }
    let raw = root.0 as isize;
    if cloak_dialog(raw) {
        if let Ok(mut prov) = state.provisional_cloaks.lock() {
            prov.entry(raw).or_insert_with(Instant::now);
        }
    }
}

fn expire_unclaimed_provisional_cloaks(state: &HookState) {
    let tracked = state.tracked_hwnd.load(Ordering::Acquire);
    let mut expired = Vec::new();
    if let Ok(mut prov) = state.provisional_cloaks.lock() {
        let now = Instant::now();
        prov.retain(|&h, since| {
            if h == tracked || !unsafe { IsWindow(Some(HWND(h as *mut _))) }.as_bool() {
                return false;
            }
            if now.duration_since(*since) >= Duration::from_millis(450) {
                expired.push(h);
                return false;
            }
            true
        });
    }
    for h in expired {
        uncloak_dialog(h);
    }
}

std::thread_local! {
    static LOC_HOOK: std::cell::Cell<(*mut c_void, u32, u32)> = const { std::cell::Cell::new((std::ptr::null_mut(), 0, 0)) };
    static TIMER_STATE: std::cell::Cell<(usize, u32)> = const { std::cell::Cell::new((0, 0)) };
    static PROBE_UNTIL: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
}

fn arm_probe_window() {
    PROBE_UNTIL.with(|p| p.set(Some(Instant::now() + Duration::from_millis(1500))));
    sync_watcher_hooks_and_timer();
}

fn unhook_location_hook() {
    LOC_HOOK.with(|slot| {
        let (h, _, _) = slot.replace((std::ptr::null_mut(), 0, 0));
        if !h.is_null() {
            unsafe { let _ = UnhookWinEvent(h); }
        }
    });
}

fn sync_watcher_hooks_and_timer() {
    let Some(shared) = hook_state() else {
        unhook_location_hook();
        TIMER_STATE.with(|slot| {
            let (id, _) = slot.replace((0, 0));
            if id != 0 {
                let _ = unsafe { KillTimer(None, id) };
            }
        });
        return;
    };
    let state = shared.as_ref();
    let tracked = state.tracked_hwnd.load(Ordering::Acquire);
    let active_picker = ACTIVE_PICKER_HWND.load(Ordering::Acquire);

    // 1. Dynamic per-PID/TID LOCATIONCHANGE hook ONLY while actively tracking a dialog
    //    with the Companion Bar (ZERO desktop-wide LOCATIONCHANGE overhead when idle or handed off!).
    if tracked != 0 && active_picker == 0 && is_dialog_alive(tracked) {
        let mut pid = 0u32;
        let tid = unsafe { GetWindowThreadProcessId(HWND(tracked as *mut _), Some(&mut pid)) };
        LOC_HOOK.with(|slot| {
            let (cur_h, cur_pid, cur_tid) = slot.get();
            if cur_h.is_null() || cur_pid != pid || cur_tid != tid {
                if !cur_h.is_null() {
                    unsafe { let _ = UnhookWinEvent(cur_h); }
                }
                if pid != 0 && tid != 0 {
                    let h = unsafe {
                        SetWinEventHook(
                            EVENT_OBJECT_LOCATIONCHANGE,
                            EVENT_OBJECT_LOCATIONCHANGE,
                            std::ptr::null_mut(),
                            win_event_callback,
                            pid,
                            tid,
                            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                        )
                    };
                    slot.set((h, pid, tid));
                } else {
                    slot.set((std::ptr::null_mut(), 0, 0));
                }
            }
        });
    } else {
        unhook_location_hook();
    }

    // 2. Smart bounded timer: 40ms ONLY during short candidate probe bursts or provisional cloaks,
    //    250ms while a dialog is tracked (liveness/handoff metadata), and 0 Hz (KillTimer) when idle!
    let has_provisional = state
        .provisional_cloaks
        .lock()
        .ok()
        .is_some_and(|m| !m.is_empty());
    let probe_active = PROBE_UNTIL.with(|p| {
        if let Some(until) = p.get() {
            if Instant::now() < until {
                true
            } else {
                p.set(None);
                false
            }
        } else {
            false
        }
    });
    let desired_ms = if has_provisional || probe_active {
        PROBE_TIMER_MS
    } else if tracked != 0 {
        TRACKED_TIMER_MS
    } else {
        0
    };
    TIMER_STATE.with(|slot| {
        let (cur_id, cur_ms) = slot.get();
        if desired_ms == cur_ms {
            return;
        }
        if cur_id != 0 {
            let _ = unsafe { KillTimer(None, cur_id) };
        }
        if desired_ms > 0 {
            let new_id = unsafe { SetTimer(None, 0, desired_ms, None) };
            slot.set((new_id, desired_ms));
        } else {
            slot.set((0, 0));
        }
    });
}

fn maybe_uncloak_owner_on_child_prompt(hwnd: HWND) {
    let owner = unsafe { GetWindow(hwnd, GW_OWNER) }.unwrap_or_default();
    if owner.0.is_null() {
        return;
    }
    let owner_raw = owner.0 as isize;
    let is_cloaked = cloaked_map()
        .lock()
        .ok()
        .is_some_and(|map| map.contains_key(&owner_raw));
    if is_cloaked {
        // An overwrite confirmation or warning popup spawned by our cloaked dialog:
        // uncloak immediately (<16ms) instead of waiting for the 450ms fallback timer!
        uncloak_dialog(owner_raw);
    }
}

fn emit_attached_or_updated(state: &HookState, dialog: ExternalDialog) {
    if let Ok(mut prov) = state.provisional_cloaks.lock() {
        prov.remove(&dialog.hwnd);
    }
    let prev = state.tracked_hwnd.swap(dialog.hwnd, Ordering::AcqRel);
    state.tracked_pid.store(dialog.pid, Ordering::Release);
    if prev != dialog.hwnd
        && dialog.mode.auto_pick(AUTO_HANDOFF_ENABLED.load(Ordering::Acquire))
        && !is_system_mode(dialog.hwnd)
        && ACTIVE_PICKER_HWND.load(Ordering::Acquire) == 0
    {
        // Cloak right inside the hook thread before waking the UI so zero frames flash on screen.
        let _ = cloak_dialog(dialog.hwnd);
    }
    let new_meta = TrackedMeta {
        rect: dialog.rect,
        kind: dialog.kind,
        current_dir: dialog.current_dir.clone(),
        filters: dialog.filters.clone(),
        active_filter_index: dialog.active_filter_index,
    };
    let mut meta_guard = state.tracked_meta.lock().ok();
    let changed = meta_guard.as_deref().and_then(|opt| opt.as_ref()).is_none_or(|old| {
        ACTIVE_PICKER_HWND.load(Ordering::Acquire) == 0 && old.rect != new_meta.rect
            || old.current_dir != new_meta.current_dir
            || old.filters != new_meta.filters
            || old.active_filter_index != new_meta.active_filter_index
    });
    if let Some(slot) = meta_guard.as_deref_mut() {
        *slot = Some(new_meta);
    }
    drop(meta_guard);
    sync_watcher_hooks_and_timer();
    if prev != dialog.hwnd {
        let _ = state.tx.try_send(CompanionEvent::Attached(dialog));
    } else if changed {
        let _ = state.tx.try_send(CompanionEvent::Updated(dialog));
    }
}

fn emit_detached(state: &HookState, hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    state.tracked_hwnd.store(0, Ordering::Release);
    state.tracked_pid.store(0, Ordering::Release);
    if let Ok(mut slot) = state.tracked_meta.lock() {
        *slot = None;
    }
    if let Ok(mut probe) = state.handoff_probe.lock() { *probe = None; }
    if !is_dialog_alive(hwnd) {
        clear_system_mode(hwnd);
    }
    sync_watcher_hooks_and_timer();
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

fn scan_handed_off_dialog(state: &HookState, tracked: isize, picker: isize) {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(HWND(tracked as *mut _), Some(&mut pid)); }
    if !is_dialog_alive(tracked) || pid == 0 || state.tracked_pid.load(Ordering::Acquire) != pid {
        emit_detached(state, tracked);
        return;
    }
    if picker_move_size_active(picker) { return; }

    // The hidden dialog no longer needs geometry updates or a full child-window walk.
    // Only retry metadata that Windows had not provided when the picker took over.
    let needs_metadata = state.tracked_meta.lock().ok().is_none_or(|meta| {
        meta.as_ref().is_none_or(TrackedMeta::needs_handoff_metadata)
    });
    if needs_metadata && state.handoff_probe.lock().ok().is_some_and(|mut probe|
        HandoffProbe::take_if_due(&mut probe, tracked, Instant::now()))
        && let Some(dialog) = classify_dialog(tracked)
    {
        emit_attached_or_updated(state, dialog);
    }
}

/// Detect dialogs whose controls mount after their initial WinEvent notification.
fn scan_active_dialog() {
    let Some(shared) = hook_state() else { return };
    let state = shared.as_ref();
    expire_unclaimed_provisional_cloaks(state);

    let tracked = state.tracked_hwnd.load(Ordering::Acquire);
    let active_picker = ACTIVE_PICKER_HWND.load(Ordering::Acquire);
    if active_picker != 0 {
        if tracked != 0 { scan_handed_off_dialog(state, tracked, active_picker); }
        return;
    }
    let fg_root = root_hwnd(unsafe { GetForegroundWindow() });

    // 2. If foreground window is a third-party file dialog, attach/update immediately.
    if !fg_root.0.is_null() {
        if let Some(dialog) = classify_dialog(fg_root.0 as isize) {
            emit_attached_or_updated(state, dialog);
            return;
        }
    }

    // 3. Check foreground process ownership (own process OR the tracked dialog's own process).
    let mut fg_pid = 0u32;
    if !fg_root.0.is_null() {
        unsafe { GetWindowThreadProcessId(fg_root, Some(&mut fg_pid)) };
    }
    let fg_is_own = fg_pid != 0 && fg_pid == std::process::id();

    // 4. If we already have a tracked dialog, check liveness & foreground ownership cheaply
    //    (geometry is synced directly by per-PID LOCATIONCHANGE; no repeated classify_dialog IPC!).
    if tracked != 0 {
        let tracked_pid = state.tracked_pid.load(Ordering::Acquire);
        if !is_dialog_alive(tracked) || unsafe { IsIconic(HWND(tracked as *mut _)) }.as_bool() {
            emit_detached(state, tracked);
            return;
        }
        if fg_is_own || fg_root.0.is_null() || (tracked_pid != 0 && fg_pid == tracked_pid) {
            sync_companion_geometry_fast(state, HWND(tracked as *mut _));
            sync_watcher_hooks_and_timer();
            return;
        }
        // Foreground moved to another unrelated third-party app: detach cleanly.
        emit_detached(state, tracked);
        return;
    }

    // 5. Check provisionally cloaked dialogs first so pre-cloaked dialogs attach in <40ms!
    let provisional_list: Vec<isize> = state
        .provisional_cloaks
        .lock()
        .ok()
        .map(|m| m.keys().copied().collect())
        .unwrap_or_default();
    for cand in provisional_list {
        if let Some(dialog) = classify_dialog(cand) {
            emit_attached_or_updated(state, dialog);
            return;
        }
    }

    // 6. Bounded fallback Z-order scan ONLY while a candidate probe burst is active
    //    (never runs EnumWindows during steady-state idle!).
    let probe_active = PROBE_UNTIL.with(|p| p.get().is_some_and(|u| Instant::now() < u));
    if probe_active && (fg_root.0.is_null() || !fg_is_own) {
        let mut scan = TopDialogScan { found: None };
        let _ = unsafe {
            EnumWindows(
                Some(scan_top_dialog_proc),
                LPARAM((&mut scan as *mut TopDialogScan) as isize),
            )
        };
        if let Some(dialog) = scan.found {
            let mut fg_pid = 0u32;
            if !fg_root.0.is_null() {
                unsafe { GetWindowThreadProcessId(fg_root, Some(&mut fg_pid)) };
            }
            if fg_root.0.is_null() || fg_pid == dialog.pid {
                emit_attached_or_updated(state, dialog);
                return;
            }
        }
    }
    sync_watcher_hooks_and_timer();
}

fn handle_win_event(event: u32, hwnd: HWND) {
    let Some(shared) = hook_state() else { return };
    let state = shared.as_ref();
    let tracked = state.tracked_hwnd.load(Ordering::Acquire);
    let active_picker = ACTIVE_PICKER_HWND.load(Ordering::Acquire);

    // Fast path for LOCATIONCHANGE: ONLY sync the tracked top-level dialog's geometry
    // (ignore all child window moves/scrolls; zero IPC, zero classify_dialog, zero cx.notify!).
    if event == EVENT_OBJECT_LOCATIONCHANGE {
        if active_picker == 0 && tracked != 0 && hwnd.0 as isize == tracked {
            sync_companion_geometry_fast(state, hwnd);
        }
        return;
    }

    let root = root_hwnd(hwnd);
    let raw = root.0 as isize;
    let companion = state.own_companion_hwnd.load(Ordering::Acquire);
    if active_picker != 0 {
        if tracked != 0 && event == EVENT_SYSTEM_FOREGROUND && raw == tracked && !picker_move_size_active(active_picker) {
            focus_topmost_picker(active_picker);
        } else if tracked != 0 && hwnd.0 as isize == tracked && matches!(event, EVENT_OBJECT_HIDE | EVENT_OBJECT_DESTROY) {
            emit_detached(state, tracked);
        }
        return;
    }
    match event {
        EVENT_SYSTEM_FOREGROUND | EVENT_SYSTEM_DIALOGSTART => {
            if raw == companion && companion != 0 {
                return;
            }
            if event == EVENT_SYSTEM_DIALOGSTART && window_class(root) == "#32770" {
                maybe_uncloak_owner_on_child_prompt(root);
                arm_probe_window();
            }
            if let Some(dialog) = classify_dialog(raw) {
                emit_attached_or_updated(state, dialog);
            } else if event == EVENT_SYSTEM_FOREGROUND {
                if window_class(root) == "#32770" {
                    arm_probe_window();
                }
                if tracked != 0 {
                    let mut pid = 0u32;
                    unsafe { GetWindowThreadProcessId(root, Some(&mut pid)) };
                    let tracked_pid = state.tracked_pid.load(Ordering::Acquire);
                    if pid != std::process::id() && (tracked_pid == 0 || pid != tracked_pid) {
                        emit_detached(state, tracked);
                    }
                }
            }
        }
        EVENT_OBJECT_CREATE | EVENT_OBJECT_SHOW => {
            if raw != 0 && raw != companion {
                let cls = window_class(hwnd);
                if matches!(
                    cls.as_str(),
                    "DUIViewWndClassName"
                        | "SHELLDLL_DefView"
                        | "SHBrowseForFolder ShellNameSpace Control"
                ) {
                    maybe_pre_cloak_dialog(state, root);
                    arm_probe_window();
                    if let Some(dialog) = classify_dialog(raw) {
                        emit_attached_or_updated(state, dialog);
                    }
                } else if cls == "#32770" {
                    if event == EVENT_OBJECT_SHOW {
                        maybe_uncloak_owner_on_child_prompt(hwnd);
                    }
                    arm_probe_window();
                    if let Some(dialog) = classify_dialog(raw) {
                        emit_attached_or_updated(state, dialog);
                    }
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
            *slot = Some(Arc::new(HookState {
                tx,
                tracked_hwnd: AtomicIsize::new(0),
                tracked_pid: AtomicU32::new(0),
                tracked_meta: Mutex::new(None),
                handoff_probe: Mutex::new(None),
                own_companion_hwnd: AtomicIsize::new(0),
                provisional_cloaks: Mutex::new(HashMap::new()),
            }));
        }
        let (tid_tx, tid_rx) = mpsc::sync_channel::<u32>(1);
        let handle = thread::Builder::new()
            .name("fm-dialog-companion".into())
            .spawn(move || {
                let tid = unsafe { GetCurrentThreadId() };
                WATCHER_THREAD_ID.store(tid, Ordering::Release);
                let _ = tid_tx.send(tid);
                let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
                // Narrow hooks: only FOREGROUND, DIALOGSTART, and OBJECT_CREATE..=OBJECT_HIDE.
                // Excludes high-frequency unused events (0x8004..=0x800A) and global LOCATIONCHANGE;
                // LOCATIONCHANGE is hooked dynamically ONLY for the tracked dialog's (pid, tid).
                let hook_fg = unsafe {
                    SetWinEventHook(
                        EVENT_SYSTEM_FOREGROUND,
                        EVENT_SYSTEM_FOREGROUND,
                        std::ptr::null_mut(),
                        win_event_callback,
                        0,
                        0,
                        flags,
                    )
                };
                let hook_dlg = unsafe {
                    SetWinEventHook(
                        EVENT_SYSTEM_DIALOGSTART,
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
                        EVENT_OBJECT_HIDE,
                        std::ptr::null_mut(),
                        win_event_callback,
                        0,
                        0,
                        flags,
                    )
                };
                // Run one initial probe on startup in case a file dialog is already open,
                // then disarm timer completely while idle (0 Hz idle CPU!).
                arm_probe_window();
                scan_active_dialog();
                let mut msg = MSG::default();
                while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
                    if msg.message == WM_TIMER {
                        scan_active_dialog();
                        continue;
                    }
                    if msg.message == WM_APP_SYNC_HOOKS {
                        sync_watcher_hooks_and_timer();
                        continue;
                    }
                    let _ = unsafe { TranslateMessage(&msg) };
                    unsafe { DispatchMessageW(&msg) };
                }
                unhook_location_hook();
                TIMER_STATE.with(|slot| {
                    let (id, _) = slot.replace((0, 0));
                    if id != 0 {
                        let _ = unsafe { KillTimer(None, id) };
                    }
                });
                if !hook_fg.is_null() {
                    unsafe {
                        let _ = UnhookWinEvent(hook_fg);
                    }
                }
                if !hook_dlg.is_null() {
                    unsafe {
                        let _ = UnhookWinEvent(hook_dlg);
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
    fn typed_save_extension_selects_the_callers_format() {
        let filters = [
            parse_dialog_filter_label("PNG (*.png)", Some(0)),
            parse_dialog_filter_label("JPEG (*.jpg;*.jpeg;*.jpe;*.jfif)", Some(1)),
        ];
        for name in ["19150903_07.jpg", "19150903_07.jpeg", "显像.JPEG"] {
            assert_eq!(
                save_dialog_type(&filters, 0, name),
                SaveDialogType { native_index: Some(1), quote_filename: true },
            );
        }
        assert_eq!(
            save_dialog_type(&filters, 1, "19150903_07"),
            SaveDialogType { native_index: Some(1), quote_filename: false },
        );
        assert_eq!(
            save_dialog_type(&filters, 0, "19150903_07.custom"),
            SaveDialogType { native_index: Some(0), quote_filename: true },
        );
    }

    #[test]
    fn choosing_save_type_updates_the_suffix_without_losing_the_stem() {
        let png = parse_dialog_filter_label("PNG (*.png)", Some(0));
        let jpeg = parse_dialog_filter_label("JPEG (*.jpg;*.jpeg)", Some(1));
        let archive = parse_dialog_filter_label("Archive (*.tar.gz)", Some(2));
        assert_eq!(
            filename_for_save_type("名.称.png", Some(&png), &jpeg).as_deref(),
            Some("名.称.jpg"),
        );
        assert_eq!(filename_for_save_type("名.jpeg", Some(&png), &jpeg), None);
        assert_eq!(
            filename_for_save_type("名.tar.gz", Some(&archive), &png).as_deref(),
            Some("名.png"),
        );
    }

    #[test]
    fn handoff_metadata_retries_back_off_and_reset_for_a_new_dialog() {
        let start = Instant::now();
        let mut probe = None;
        assert!(HandoffProbe::take_if_due(&mut probe, 10, start));
        assert!(!HandoffProbe::take_if_due(&mut probe, 10, start + Duration::from_millis(35)));
        assert!(HandoffProbe::take_if_due(&mut probe, 10, start + Duration::from_millis(150)));
        assert!(!HandoffProbe::take_if_due(&mut probe, 10, start + Duration::from_millis(300)));
        assert!(HandoffProbe::take_if_due(&mut probe, 11, start + Duration::from_millis(300)));
        assert!(!HandoffProbe::take_if_due(&mut probe, 11, start + Duration::from_millis(335)));
    }

    #[test]
    fn folder_picker_uses_native_fields_even_with_custom_titles_and_buttons() {
        use ExternalDialogKind::{Open, Save, SelectFolder};
        for label in ["Folder:", "文件夹:", "資料夾(&F)：", "フォルダー:", ""] {
            assert_eq!(dialog_kind("Add project", "Open", false, label, true, false), SelectFolder);
        }
        for text in ["Select a folder", "Choose directory", "Open Folder…", "開啟資料夾", "フォルダーを選択", "打开文件夹"] {
            assert_eq!(infer_dialog_kind(text, false), SelectFolder);
        }
        assert_eq!(dialog_kind("Add project", "Open", false, "", false, true), Open);
        assert_eq!(dialog_kind("Open folder", "Open", false, "File name:", true, false), Open);
        assert_eq!(dialog_kind("Save as", "Save", false, "文件名(&N):", false, true), Save);
        assert_eq!(infer_dialog_kind("Open a file from this folder", false), Open);
    }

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

    #[test]
    fn parses_dialog_filter_entries_for_pdf_images_and_all_files() {
        let pdf = parse_dialog_filter_label("PDF 文件 (*.pdf)", Some(0));
        assert_eq!(pdf.label, "PDF 文件 (*.pdf)");
        assert_eq!(pdf.patterns, vec!["*.pdf"]);
        assert_eq!(pdf.native_index, Some(0));

        let imgs = parse_dialog_filter_label("图片文件 (Web) (*.PNG; *.jpg; *.webp)", Some(1));
        assert_eq!(imgs.patterns, vec!["*.png", "*.jpg", "*.webp"]);

        let all = parse_dialog_filter_label("所有文件 (*.*)", Some(2));
        assert!(all.patterns.is_empty());

        let all_en = parse_dialog_filter_label("All Files (*.*)", Some(3));
        assert!(all_en.patterns.is_empty());
    }
}
