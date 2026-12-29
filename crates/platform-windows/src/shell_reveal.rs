//! Receive the second half of SHOpenFolderAndSelectItems. The shell may
//! launch a folder with just its directory and look up a view afterwards.
//! The view is temporary, lives entirely on an STA and can only report
//! immediate children of the directory that the application just opened.
mod access;
mod view;

use std::{
    ffi::OsString,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{HANDLE, HWND, WAIT_FAILED, WAIT_OBJECT_0},
        System::{
            Com::{
                CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
                CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IDispatch,
            },
            Threading::{CreateEventW, GetCurrentThreadId, SetEvent},
            Variant::{InitVariantFromBuffer, VARIANT},
        },
        UI::{
            Shell::{
                Common::ITEMIDLIST, FOLDERID_Downloads, ILGetSize, ILIsEqual, IShellItem,
                IShellWindows, IWebBrowserApp, KF_FLAG_DONT_VERIFY, SHCreateItemFromIDList,
                SHGetDesktopFolder, SHGetKnownFolderIDList, SHParseDisplayName, SIGDN_FILESYSPATH,
                SWC_BROWSER, ShellWindows,
            },
            WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, DispatchMessageW, MSG, MWMO_INPUTAVAILABLE,
                MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, QS_ALLINPUT,
                TranslateMessage, WM_QUIT, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
            },
        },
    },
    core::{Interface, PCWSTR, Result, w},
};

const MAX_ITEMS: usize = fm_contracts::DIRECTORY_MARQUEE_LIMIT;
const LISTEN: Duration = Duration::from_secs(3);
const QUIET: Duration = Duration::from_millis(100);
static ACTIVE: AtomicUsize = AtomicUsize::new(0);

struct Slot;
impl Drop for Slot {
    fn drop(&mut self) {
        ACTIVE.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Dropping the last UI request wakes its STA. In particular, an earlier
/// folder-only open must not absorb the next reveal of that same folder.
pub struct Listener(Arc<OwnedHandle>);
impl Drop for Listener {
    fn drop(&mut self) {
        unsafe {
            let _ = SetEvent(HANDLE(self.0.as_raw_handle()));
        }
    }
}

fn stop_event() -> Result<OwnedHandle> {
    // SAFETY: CreateEventW returns a new, owned, non-inheritable handle.
    unsafe {
        Ok(OwnedHandle::from_raw_handle(
            CreateEventW(None, true, false, None)?.0,
        ))
    }
}

/// Never wait for the Shell on the UI thread. The callback runs off-thread,
/// at most once. Normal folder opens, unsupported callers and timeouts
/// leave the folder and its selection unchanged.
pub fn listen(
    folder: PathBuf,
    deliver: impl FnOnce(Vec<PathBuf>) + Send + 'static,
) -> Option<Listener> {
    if !folder.is_absolute()
        || ACTIVE
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |v| {
                (v < 6).then_some(v + 1)
            })
            .is_err()
    {
        return None;
    }
    let slot = Slot;
    let stop = Arc::new(stop_event().ok()?);
    let listener = Listener(stop.clone());
    std::thread::Builder::new()
        .name("shell-reveal".into())
        .spawn(move || {
            let _slot = slot;
            if !access::available() {
                return;
            }
            if let Ok(paths) = collect(&folder, &stop, LISTEN) {
                if !paths.is_empty() {
                    deliver(paths);
                }
            }
        })
        .ok()?;
    Some(listener)
}

#[derive(Default)]
struct Selection {
    items: Vec<PathBuf>,
    last: Option<Instant>,
    rejected: bool,
}
struct Picks {
    folder: PathBuf,
    state: Mutex<Selection>,
}
impl Picks {
    fn new(folder: &Path) -> Self {
        Self {
            folder: folder.to_owned(),
            state: Mutex::default(),
        }
    }
    fn reject(&self) {
        if let Ok(mut data) = self.state.lock() {
            data.rejected = true;
        }
    }
    fn add(&self, item: PathBuf) {
        if item.parent() != Some(self.folder.as_path()) || item.file_name().is_none() {
            return;
        }
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if state.rejected || state.items.contains(&item) {
            return;
        }
        if state.items.len() >= MAX_ITEMS {
            state.rejected = true;
            return;
        }
        state.items.push(item);
        state.last = Some(Instant::now());
    }
    fn wait(&self, deadline: Instant) -> Option<Duration> {
        let state = self.state.lock().ok()?;
        if state.rejected {
            return None;
        }
        let until = state
            .last
            .map_or(deadline, |last| deadline.min(last + QUIET));
        until.checked_duration_since(Instant::now())
    }
    fn take(&self) -> Vec<PathBuf> {
        match self.state.lock() {
            Ok(mut state) if !state.rejected => std::mem::take(&mut state.items),
            _ => Vec::new(),
        }
    }
}

struct Apartment;
impl Apartment {
    fn init() -> Result<Self> {
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()?;
        }
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
}

struct Pidl(*mut ITEMIDLIST);
impl Drop for Pidl {
    fn drop(&mut self) {
        unsafe {
            CoTaskMemFree(Some(self.0.cast()));
        }
    }
}
impl Pidl {
    fn parse(path: &Path, desktop: bool) -> Result<Self> {
        let name: Vec<_> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut raw = std::ptr::null_mut();
        unsafe {
            if desktop {
                SHGetDesktopFolder()?.ParseDisplayName(
                    HWND::default(),
                    None,
                    PCWSTR(name.as_ptr()),
                    None,
                    &mut raw,
                    &mut 0,
                )?;
            } else {
                SHParseDisplayName(PCWSTR(name.as_ptr()), None, &mut raw, 0, None)?;
            }
        }
        Ok(Self(raw))
    }
    fn path(&self) -> Option<PathBuf> {
        if self.0.is_null() {
            return None;
        }
        unsafe {
            let item: IShellItem = SHCreateItemFromIDList(self.0).ok()?;
            let p = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            if p.is_null() {
                return None;
            }
            let path = OsString::from_wide(p.as_wide());
            CoTaskMemFree(Some(p.0.cast()));
            Some(path.into())
        }
    }
    fn location(&self) -> Result<VARIANT> {
        unsafe { InitVariantFromBuffer(self.0.cast(), ILGetSize(Some(self.0))) }
    }
}

struct Window(HWND);
impl Drop for Window {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}

struct Registration<'a> {
    shell: &'a IShellWindows,
    cookie: i32,
}
impl Drop for Registration<'_> {
    fn drop(&mut self) {
        unsafe {
            let _ = self.shell.Revoke(self.cookie);
        }
    }
}
fn register<'a>(
    shell: &'a IShellWindows,
    hwnd: HWND,
    root: Pidl,
    picks: Arc<Picks>,
) -> Result<Registration<'a>> {
    let location = root.location()?;
    let app: IWebBrowserApp = view::FolderView { hwnd, root, picks }.into();
    let disp: IDispatch = app.cast()?;
    unsafe {
        let pending = Registration {
            shell,
            cookie: shell.RegisterPending(
                GetCurrentThreadId() as i32,
                &location,
                &VARIANT::default(),
                SWC_BROWSER,
            )?,
        };
        let active = Registration {
            shell,
            cookie: shell.Register(&disp, hwnd.0 as isize as i32, SWC_BROWSER)?,
        };
        if active.cookie == pending.cookie {
            std::mem::forget(pending);
        }
        shell.OnNavigate(active.cookie, &location)?;
        Ok(active)
    }
}

fn collect(folder: &Path, stop: &OwnedHandle, timeout: Duration) -> Result<Vec<PathBuf>> {
    let _apartment = Apartment::init()?;
    let shell: IShellWindows =
        unsafe { CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)? };
    let window = Window(unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("FilesMate"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            None,
            None,
        )?
    });
    let mut roots: Vec<Pidl> = Vec::new();
    for root in [
        Pidl::parse(folder, false),
        Pidl::parse(folder, true),
        unsafe { SHGetKnownFolderIDList(&FOLDERID_Downloads, KF_FLAG_DONT_VERIFY.0 as u32, None) }
            .map(Pidl),
    ]
    .into_iter()
    .flatten()
    {
        if root.path().as_deref() == Some(folder)
            && !roots
                .iter()
                .any(|other| unsafe { ILIsEqual(other.0, root.0).as_bool() })
        {
            roots.push(root);
        }
    }
    let picks = Arc::new(Picks::new(folder));
    let registrations: Vec<_> = roots
        .into_iter()
        .filter_map(|root| register(&shell, window.0, root, picks.clone()).ok())
        .collect();
    if registrations.is_empty() {
        return Ok(Vec::new());
    }
    let handles = [HANDLE(stop.as_raw_handle())];
    let deadline = Instant::now() + timeout;
    let mut msg = MSG::default();
    'listen: while let Some(remaining) = picks.wait(deadline) {
        // Wait for an actual COM call, not a polling timer. Never hold a
        // selection lock across a message dispatch (COM can re-enter).
        unsafe {
            let event = MsgWaitForMultipleObjectsEx(
                Some(&handles),
                remaining.as_millis() as u32 + 1,
                QS_ALLINPUT,
                MWMO_INPUTAVAILABLE,
            );
            if event == WAIT_FAILED || event == WAIT_OBJECT_0 {
                return Ok(Vec::new());
            }
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT || Instant::now() >= deadline {
                    break 'listen;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
    drop(registrations);
    Ok(picks.take())
}

#[cfg(test)]
mod tests;
