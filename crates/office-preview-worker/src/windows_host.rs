use std::{
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    os::windows::{
        fs::MetadataExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};

use fm_office_preview::{Action, Bounds, DocumentKind, MAX_MESSAGE, MAX_REQUEST, Message, Request};
use serde_json::json;
use windows::{
    Win32::{
        Foundation::{HANDLE, HWND, LPARAM, WAIT_OBJECT_0, WPARAM},
        Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT,
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
                TH32CS_SNAPPROCESS,
            },
            LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories},
            Ole::{OleInitialize, OleUninitialize},
            Threading::{
                GetCurrentThreadId, INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
            },
        },
        UI::{
            HiDpi::{GetWindowDpiAwarenessContext, SetThreadDpiAwarenessContext},
            WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, DispatchMessageW, GetMessageW,
                GetWindowThreadProcessId, IsWindow, MSG, PM_NOREMOVE, PeekMessageW,
                PostThreadMessageW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOZORDER,
                SetWindowPos, ShowWindow, TranslateMessage, WM_APP, WS_CHILD, WS_CLIPCHILDREN,
                WS_CLIPSIBLINGS, WS_EX_NOACTIVATE,
            },
        },
    },
    core::{PCWSTR, w},
};

#[path = "preview_com.rs"]
mod preview_com;
#[path = "snapshot.rs"]
mod snapshot;

const CONTROL_READY: u32 = WM_APP + 1;

struct Fault {
    event: &'static str,
    step: &'static str,
    code: Option<i32>,
}

type Result<T> = std::result::Result<T, Fault>;

impl Fault {
    fn at(event: &'static str, step: &'static str) -> Self {
        Self {
            event,
            step,
            code: None,
        }
    }

    fn invalid(step: &'static str) -> Self {
        Self::at("error", step)
    }

    fn com(step: &'static str, error: windows::core::Error) -> Self {
        Self {
            code: Some(error.code().0),
            ..Self::invalid(step)
        }
    }

    fn io(event: &'static str, step: &'static str, error: io::Error) -> Self {
        Self {
            code: error.raw_os_error(),
            ..Self::at(event, step)
        }
    }
}

pub(super) fn main() -> i32 {
    let request = match request() {
        Ok(request) => request,
        Err(failure) => {
            report_failure("", failure);
            return 1;
        }
    };
    if let Err(failure) = serve(&request) {
        report_failure(&request.nonce, failure);
        return 1;
    }
    0
}

fn report_failure(nonce: &str, failure: Fault) {
    let _ = send(
        nonce,
        failure.event,
        json!({"step": failure.step, "code": failure.code}),
    );
}

fn send(nonce: &str, event: &str, data: serde_json::Value) -> Result<()> {
    let mut output = io::stdout().lock();
    serde_json::to_writer(
        &mut output,
        &json!({"nonce": nonce, "type": event, "data": data}),
    )
    .map_err(|_| Fault::invalid("output"))?;
    output
        .write_all(b"\n")
        .and_then(|_| output.flush())
        .map_err(|error| Fault::io("error", "output", error))
}

fn request() -> Result<Request> {
    let mut args = std::env::args_os().skip(1);
    let path = args
        .next()
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or_else(|| Fault::invalid("request_path"))?;
    if args.next().is_some()
        || path.file_name().and_then(|name| name.to_str()) != Some("request.json")
        || path.parent().and_then(Path::parent) != Some(std::env::temp_dir().as_path())
    {
        return Err(Fault::invalid("request_path"));
    }
    if !plain(path.parent().unwrap(), true) || !plain(&path, false) {
        return Err(Fault::invalid("request_file"));
    }
    let mut bytes = Vec::new();
    fs::File::open(&path)
        .and_then(|file| file.take((MAX_REQUEST + 1) as u64).read_to_end(&mut bytes))
        .map_err(|error| Fault::io("error", "request_read", error))?;
    if bytes.len() > MAX_REQUEST {
        return Err(Fault::invalid("request_size"));
    }
    let request: Request =
        serde_json::from_slice(&bytes).map_err(|_| Fault::invalid("request_json"))?;
    let directory = std::env::temp_dir().join(format!("FilesMate-Office-{}", request.nonce));
    if !request.valid_nonce()
        || !request.bounds.valid()
        || path != directory.join("request.json")
        || request.snapshot_root != directory.join("snapshots")
        || !plain(&request.snapshot_root, true)
    {
        return Err(Fault::invalid("request_binding"));
    }
    Ok(request)
}

fn plain(path: &Path, directory: bool) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| {
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0
            && if directory {
                metadata.is_dir()
            } else {
                metadata.is_file()
            }
    })
}

fn serve(request: &Request) -> Result<()> {
    let kind = DocumentKind::from_path(&request.source)
        .filter(|kind| kind.accepts_handler(&request.clsid))
        .ok_or_else(|| Fault::invalid("provider"))?;
    let owner = HWND(
        isize::try_from(request.parent).map_err(|_| Fault::invalid("viewport_handle"))? as *mut _,
    );
    let mut owner_pid = 0;
    if unsafe { GetWindowThreadProcessId(owner, Some(&mut owner_pid)) } == 0
        || owner_pid != request.client_pid
        || parent_pid()? != owner_pid
    {
        return Err(Fault::invalid("viewport_owner"));
    }
    watch_client(owner_pid)?;
    unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) }
        .map_err(|error| Fault::com("dll_search", error))?;
    let _apartment = Apartment::start()?;
    let controls = Arc::new(Controls::default());
    start_input(request.nonce.clone(), controls.clone());
    let window = Window::create(owner, request.bounds)?;
    send(
        &request.nonce,
        "owned_host",
        json!({"hwnd": window.0.0 as isize}),
    )?;
    let document = snapshot::Snapshot::copy(request, kind, &controls.closed);
    if controls.closed.load(Ordering::Acquire) {
        return Ok(());
    }
    let document = document?;
    let handler = preview_com::Preview::open(&request.clsid, window.0, request.bounds, &document)?;
    if controls.closed.load(Ordering::Acquire) {
        return Ok(());
    }
    document.verify_source(request)?;
    send(
        &request.nonce,
        "ready",
        json!({
            "implementation": "rust",
            "bits": usize::BITS,
            "initializer": handler.initializer(),
        }),
    )?;
    pump(&window, &handler, &controls)
}

fn parent_pid() -> Result<u32> {
    let handle = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }
        .map_err(|error| Fault::com("parent_snapshot", error))?;
    let snapshot = unsafe { OwnedHandle::from_raw_handle(handle.0) };
    let handle = HANDLE(snapshot.as_raw_handle());
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    unsafe { Process32FirstW(handle, &mut entry) }
        .map_err(|error| Fault::com("parent_first", error))?;
    loop {
        if entry.th32ProcessID == std::process::id() {
            return Ok(entry.th32ParentProcessID);
        }
        unsafe { Process32NextW(handle, &mut entry) }
            .map_err(|error| Fault::com("parent_next", error))?;
    }
}

fn watch_client(pid: u32) -> Result<()> {
    let client = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }
        .map_err(|error| Fault::com("client_process", error))?;
    let client = unsafe { OwnedHandle::from_raw_handle(client.0) };
    thread::Builder::new()
        .name("fm-office-owner".into())
        .spawn(move || {
            if unsafe { WaitForSingleObject(HANDLE(client.as_raw_handle()), INFINITE) }
                == WAIT_OBJECT_0
            {
                // The owner can crash while a provider blocks its STA. Windows
                // retains ownership of the provider's out-of-process server.
                std::process::exit(0);
            }
        })
        .map_err(|error| Fault::io("error", "owner_watch", error))?;
    Ok(())
}

struct Apartment;

impl Apartment {
    fn start() -> Result<Self> {
        unsafe { OleInitialize(None) }.map_err(|error| Fault::com("com_init", error))?;
        Ok(Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { OleUninitialize() };
    }
}

struct Window(HWND);

impl Window {
    fn create(owner: HWND, bounds: Bounds) -> Result<Self> {
        unsafe {
            SetThreadDpiAwarenessContext(GetWindowDpiAwarenessContext(owner));
            CreateWindowExW(
                WS_EX_NOACTIVATE,
                w!("Static"),
                PCWSTR::null(),
                WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
                bounds.x,
                bounds.y,
                bounds.width,
                bounds.height,
                Some(owner),
                None,
                None,
                None,
            )
        }
        .map(Self)
        .map_err(|error| Fault::com("viewport_create", error))
    }

    fn resize(&self, bounds: Bounds) -> Result<()> {
        unsafe {
            SetWindowPos(
                self.0,
                None,
                bounds.x,
                bounds.y,
                bounds.width,
                bounds.height,
                SWP_NOACTIVATE | SWP_NOZORDER,
            )
        }
        .map_err(|error| Fault::com("viewport_resize", error))
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

#[derive(Default)]
struct Controls {
    closed: AtomicBool,
    updates: Mutex<(Option<Bounds>, Option<bool>)>,
}

fn start_input(nonce: String, controls: Arc<Controls>) {
    let mut message = MSG::default();
    unsafe {
        let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
    }
    let owner = unsafe { GetCurrentThreadId() };
    thread::spawn(move || {
        let mut input = BufReader::new(io::stdin().lock());
        let mut line = Vec::new();
        loop {
            line.clear();
            if !matches!(input.by_ref().take((MAX_MESSAGE + 1) as u64).read_until(b'\n', &mut line), Ok(n) if n > 0)
                || line.len() > MAX_MESSAGE
                || line.last() != Some(&b'\n')
            {
                break;
            }
            let Ok(message) = serde_json::from_slice::<Message<'_>>(&line) else {
                break;
            };
            if message.nonce != nonce {
                break;
            }
            let mut updates = controls.updates.lock().unwrap();
            let wake = updates.0.is_none() && updates.1.is_none();
            match message.action {
                Action::Size(bounds) if bounds.valid() => updates.0 = Some(bounds),
                Action::Show => updates.1 = Some(true),
                Action::Hide => updates.1 = Some(false),
                Action::Size(_) | Action::Close => break,
            }
            drop(updates);
            if wake {
                let _ = unsafe { PostThreadMessageW(owner, CONTROL_READY, WPARAM(0), LPARAM(0)) };
            }
        }
        controls.closed.store(true, Ordering::Release);
        let _ = unsafe { PostThreadMessageW(owner, CONTROL_READY, WPARAM(0), LPARAM(0)) };
    });
}

fn pump(window: &Window, handler: &preview_com::Preview, controls: &Controls) -> Result<()> {
    let mut message = MSG::default();
    loop {
        if controls.closed.load(Ordering::Acquire) || !unsafe { IsWindow(Some(window.0)) }.as_bool()
        {
            return Ok(());
        }
        let (bounds, visibility) = std::mem::take(&mut *controls.updates.lock().unwrap());
        if let Some(bounds) = bounds {
            window.resize(bounds)?;
            handler.resize(bounds)?;
        }
        if let Some(visible) = visibility {
            unsafe {
                let _ = ShowWindow(window.0, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
            }
        }
        match unsafe { GetMessageW(&mut message, None, 0, 0) }.0 {
            -1 => return Err(Fault::invalid("window_messages")),
            0 => return Ok(()),
            _ => unsafe {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            },
        }
    }
}
