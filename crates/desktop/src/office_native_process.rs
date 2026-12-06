//! Private worker protocol. Only this held broker Child may be terminated.
use super::*;
use fm_office_preview::{Action, Bounds, DocumentKind, Message, Request};
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    io::{BufRead, BufReader, Read, Write},
    os::windows::{fs::MetadataExt, process::CommandExt},
    process::{Child, Command, Stdio},
    sync::mpsc,
};
#[path = "office_native_chrome.rs"]
mod chrome;
#[link(name = "user32")]
unsafe extern "system" {
    fn IsWindow(hwnd: isize) -> i32;
    fn IsChild(parent: isize, child: isize) -> i32;
    fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
    fn ShowWindowAsync(hwnd: isize, how: i32) -> i32;
    fn IsWindowVisible(hwnd: isize) -> i32;
    fn GetWindow(hwnd: isize, command: u32) -> isize;
    fn GetWindowRect(hwnd: isize, rect: *mut ScreenRect) -> i32;
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct ScreenRect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}
fn preview_child_visible(proxy: isize, pid: u32, parent: isize, floating: bool) -> bool {
    if !own(proxy, pid, parent) {
        return false;
    }
    // The floating viewport is presented only once the broker shows its page.
    // IsWindowVisible includes the currently hidden top-level viewport.
    let visible = |hwnd| {
        if floating {
            chrome::has_visible_style(hwnd)
        } else {
            unsafe { IsWindowVisible(hwnd) != 0 }
        }
    };
    unsafe {
        if !visible(proxy) {
            return false;
        }
        let mut viewport = ScreenRect::default();
        if GetWindowRect(proxy, &mut viewport) == 0 {
            return false;
        }
        let mut child = GetWindow(proxy, 5); // GW_CHILD
        for _ in 0..32 {
            if child == 0 {
                break;
            }
            let mut rect = ScreenRect::default();
            if visible(child)
                && GetWindowRect(child, &mut rect) != 0
                && rect.right.min(viewport.right) > rect.left.max(viewport.left) + 2
                && rect.bottom.min(viewport.bottom) > rect.top.max(viewport.top) + 2
            {
                return true;
            }
            child = GetWindow(child, 2); // GW_HWNDNEXT
        }
    }
    false
}
#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegOpenKeyExW(
        key: isize,
        path: *const u16,
        options: u32,
        access: u32,
        result: *mut isize,
    ) -> i32;
    fn RegQueryValueExW(
        key: isize,
        value: *const u16,
        reserved: *mut u32,
        kind: *mut u32,
        data: *mut u8,
        len: *mut u32,
    ) -> i32;
    fn RegCloseKey(key: isize) -> i32;
}
fn own(h: isize, pid: u32, parent: isize) -> bool {
    unsafe {
        let mut owner = 0;
        IsWindow(h) != 0
            && GetWindowThreadProcessId(h, &mut owner) != 0
            && owner == pid
            && IsWindow(parent) != 0
            && IsChild(parent, h) != 0
    }
}
pub(super) fn hide_owned(h: isize, pid: u32, parent: isize) {
    if own(h, pid, parent) {
        unsafe {
            ShowWindowAsync(h, 0);
        }
    }
}
fn value(path: &str, name: Option<&str>, view: u32) -> Option<String> {
    let wide: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
    let name = name.map(|text| text.encode_utf16().chain(Some(0)).collect::<Vec<_>>());
    let mut h = 0;
    unsafe {
        if RegOpenKeyExW(
            0x80000000u32 as i32 as isize,
            wide.as_ptr(),
            0,
            0x20019 | view,
            &mut h,
        ) != 0
        {
            return None;
        }
        let mut kind = 0;
        let mut len = 8192;
        let mut data = vec![0u16; 4096];
        let result = RegQueryValueExW(
            h,
            name.as_ref().map_or(std::ptr::null(), |text| text.as_ptr()),
            std::ptr::null_mut(),
            &mut kind,
            data.as_mut_ptr().cast(),
            &mut len,
        );
        RegCloseKey(h);
        if result != 0 || !matches!(kind, 1 | 2) || len < 2 || len > 8192 {
            return None;
        }
        Some(String::from_utf16_lossy(
            &data[..(len as usize / 2).saturating_sub(1)],
        ))
    }
}

fn registered(id: &str, view: u32) -> bool {
    let class = format!(r"CLSID\{{{id}}}");
    if value(&format!(r"{class}\LocalServer32"), None, view).is_some_and(|s| !s.trim().is_empty()) {
        return true;
    }
    let has_inproc = value(&format!(r"{class}\InprocServer32"), None, view)
        .is_some_and(|s| !s.trim().is_empty());
    let app_id = value(&class, Some("AppID"), view)
        .filter(|id| id.len() == 38 && id.starts_with('{') && id.ends_with('}'));
    has_inproc
        && app_id
            .and_then(|id| value(&format!(r"AppID\{id}"), Some("DllSurrogate"), view))
            .is_some_and(|exe| {
                exe.trim_matches('"')
                    .rsplit(['\\', '/'])
                    .next()
                    .is_some_and(|leaf| leaf.eq_ignore_ascii_case("prevhost.exe"))
            })
}

fn providers(
    kind: DocumentKind,
    is_registered: impl Fn(&str, u32) -> bool,
) -> impl Iterator<Item = (&'static str, &'static str, &'static str)> {
    const X64: (&str, u32) = ("x64", 0x100);
    const X86: (&str, u32) = ("x86", 0x200);
    let (office, wps) = kind.handler_ids();
    [
        (office, "Microsoft Office", [X64, X86]),
        (wps, "WPS Office", [X86, X64]),
    ]
    .into_iter()
    .filter_map(move |(id, name, architectures)| {
        architectures
            .into_iter()
            .find(|&(_, view)| is_registered(id, view))
            .map(|(arch, _)| (id, arch, name))
    })
}

#[cfg(test)]
mod provider_tests {
    use super::{DocumentKind, providers};

    #[test]
    fn office_is_first_with_both_installed() {
        let (office, wps) = DocumentKind::Word.handler_ids();
        let actual = providers(DocumentKind::Word, |_, _| true).collect::<Vec<_>>();
        assert_eq!(
            actual,
            [
                (office, "x64", "Microsoft Office"),
                (wps, "x86", "WPS Office")
            ]
        );
    }

    #[test]
    fn missing_office_uses_registered_wps_bitness() {
        let (_, wps) = DocumentKind::Spreadsheet.handler_ids();
        let actual = providers(DocumentKind::Spreadsheet, |id, view| {
            id == wps && view == 0x100
        })
        .collect::<Vec<_>>();
        assert_eq!(actual, [(wps, "x64", "WPS Office")]);
        assert_eq!(
            providers(DocumentKind::Spreadsheet, |_, _| false).count(),
            0
        );
    }
}
struct RequestFolder {
    root: PathBuf,
    config: PathBuf,
    snapshots: PathBuf,
    snapshot: PathBuf,
}
impl RequestFolder {
    fn create(nonce: &str, kind: DocumentKind) -> std::io::Result<Self> {
        let root = std::env::temp_dir().join(format!("FilesMate-Office-{nonce}"));
        std::fs::create_dir(&root)?;
        let snapshots = root.join("snapshots");
        let owned = Self {
            config: root.join("request.json"),
            snapshot: snapshots.join(kind.snapshot_name()),
            snapshots,
            root,
        };
        std::fs::create_dir(&owned.snapshots)?;
        Ok(owned)
    }
}
impl Drop for RequestFolder {
    fn drop(&mut self) {
        let normal_dir = |path: &Path| {
            std::fs::symlink_metadata(path)
                .is_ok_and(|metadata| metadata.is_dir() && metadata.file_attributes() & 0x400 == 0)
        };
        if normal_dir(&self.root) {
            if normal_dir(&self.snapshots) {
                // Also remove the one reserved snapshot if the worker timed out.
                let _ = std::fs::remove_file(&self.snapshot);
                let _ = std::fs::remove_dir(&self.snapshots);
            }
            let _ = std::fs::remove_file(&self.config);
            let _ = std::fs::remove_dir(&self.root);
        }
    }
}

fn write(pipe: &mut impl Write, nonce: &str, action: Action) -> std::io::Result<()> {
    serde_json::to_writer(
        &mut *pipe,
        &Message {
            nonce: Cow::Borrowed(nonce),
            action,
        },
    )?;
    pipe.write_all(b"\n")?;
    pipe.flush()
}

fn bounds(view: Viewport) -> Bounds {
    Bounds {
        x: view.x,
        y: view.y,
        width: view.width,
        height: view.height,
    }
}

struct OwnedBroker(Child);

impl Drop for OwnedBroker {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

struct PreviewFailure {
    message: &'static str,
    drawing_width: Option<i32>,
    was_presented: bool,
}

impl From<&'static str> for PreviewFailure {
    fn from(message: &'static str) -> Self {
        Self {
            message,
            drawing_width: None,
            was_presented: false,
        }
    }
}

pub(super) fn run(file: LocatedFile, version: (u64, u64), shared: Arc<Shared>) {
    let mut result = Err(PreviewFailure::from("未安装可用组件，显示只读摘要"));
    let mut wps = false;
    for (id, arch, provider) in DocumentKind::from_path(&file.path)
        .into_iter()
        .flat_map(|kind| providers(kind, registered))
    {
        if shared.cancel.load(Ordering::Acquire) {
            break;
        }
        *shared.proxy.lock().unwrap() = None;
        shared.presented.store(false, Ordering::Release);
        wps = provider == "WPS Office";
        result = run_inner(&file, version, &shared, id, arch, provider);
        // A provider already shown for this document keeps the preview session.
        // On a real late failure return to the FilesMate body instead of trying
        // another provider over the visible search results.
        if result.is_ok() || result.as_ref().is_err_and(|failure| failure.was_presented) {
            break;
        }
    }
    *shared.proxy.lock().unwrap() = None;
    if shared.cancel.load(Ordering::Acquire) {
        *shared.status.lock().unwrap() = Status::Stopped;
    } else if let Err(failure) = result {
        let status = match failure.drawing_width {
            Some(width) if wps => Status::RetryAfterWiden(width),
            _ => Status::Failed(failure.message.into()),
        };
        *shared.status.lock().unwrap() = status;
    }
}
fn run_inner(
    file: &LocatedFile,
    version: (u64, u64),
    shared: &Arc<Shared>,
    id: &str,
    arch: &str,
    provider: &'static str,
) -> Result<(), PreviewFailure> {
    let began = Instant::now();
    let viewport = loop {
        if shared.cancel.load(Ordering::Acquire) {
            return Ok(());
        }
        if let Some(viewport) = *shared.viewport.lock().unwrap() {
            if viewport.width > 0 && viewport.height > 0 {
                break viewport;
            }
        }
        if began.elapsed() > Duration::from_secs(5) {
            return Err("视口不可用，显示只读摘要".into());
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    *shared.status.lock().unwrap() = Status::Opening;
    let exe = std::env::current_exe().map_err(|_| "预览宿主不可用，显示只读摘要")?;
    let bin = exe.parent().ok_or("预览宿主不可用，显示只读摘要")?;
    let binary = bin.join(format!("filesmate-office-preview-{arch}.exe"));
    if !binary.is_file() {
        return Err("预览宿主不可用，显示只读摘要".into());
    }
    let nonce = format!(
        "{}-{}-{}",
        std::process::id(),
        crate::next(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    );
    let kind = DocumentKind::from_path(&file.path).ok_or("不支持此预览格式，显示只读摘要")?;
    let owned = RequestFolder::create(&nonce, kind).map_err(|_| "预览缓存不可用，显示只读摘要")?;
    let request = Request {
        nonce: nonce.clone(),
        parent: viewport.parent as i64,
        client_pid: std::process::id(),
        source: file.path.clone(),
        snapshot_root: owned.snapshots.clone(),
        volume: file.id.volume,
        object: file.id.object,
        bytes: version.0,
        modified_ms: version.1,
        clsid: id.to_owned(),
        bounds: bounds(viewport),
    };
    {
        let config = std::fs::File::create_new(&owned.config).map_err(|_| "预览请求不可用")?;
        serde_json::to_writer(config, &request).map_err(|_| "预览请求不可用")?;
    }
    let mut child = OwnedBroker(
        Command::new(&binary)
            .arg(&owned.config)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(0x08000000)
            .spawn()
            .map_err(|_| "预览宿主无法启动，显示只读摘要")?,
    );
    let pid = child.0.id();
    let mut input = child.0.stdin.take().ok_or("预览请求不可用")?;
    let output = child.0.stdout.take().ok_or("预览请求不可用")?;
    let (actions, pending) = mpsc::sync_channel(8);
    let wire_nonce = nonce.clone();
    // A stuck COM server cannot block the timeout or cancellation supervisor.
    std::thread::Builder::new()
        .name("fm-office-input".into())
        .spawn(move || {
            for action in pending {
                if write(&mut input, &wire_nonce, action).is_err() || action == Action::Close {
                    break;
                }
            }
        })
        .map_err(|_| "预览组件不可用，显示只读摘要")?;
    let (events, replies) = mpsc::sync_channel(32);
    std::thread::Builder::new()
        .name("fm-office-events".into())
        .spawn(move || {
            let mut reader = BufReader::new(output);
            let mut line = Vec::new();
            loop {
                line.clear();
                let count = reader.by_ref().take(16_385).read_until(b'\n', &mut line);
                if !matches!(count, Ok(n) if n > 0)
                    || line.len() > 16_384
                    || line.last() != Some(&b'\n')
                {
                    break;
                }
                let Ok(value) = serde_json::from_slice::<Value>(&line) else {
                    break;
                };
                if events.send(value).is_err() {
                    break;
                }
            }
        })
        .map_err(|_| "预览组件不可用，显示只读摘要")?;

    let mut geometry = viewport;
    let mut shown = false;
    let mut ready = false;
    let mut failure = None;
    let mut closing = None;
    let started = Instant::now();
    let resize_interval = Duration::from_millis(44);
    let mut last_resize = started - resize_interval;
    let mut first_show = None;
    let mut last_probe = last_resize;
    let mut was_presented = false;
    let mut wps_clip = (provider == "WPS Office").then(|| chrome::WpsClip::new(started));

    loop {
        let cancel = shared.cancel.load(Ordering::Acquire);
        while let Ok(event) = replies.try_recv() {
            if event.get("nonce").and_then(Value::as_str) != Some(&nonce) {
                continue;
            }
            match event["type"].as_str() {
                Some("owned_host") => {
                    let hwnd = event["data"]["hwnd"].as_i64().unwrap_or(0) as isize;
                    if own(hwnd, pid, viewport.parent) {
                        chrome::clear_host_caption(hwnd, pid, viewport.parent);
                        *shared.proxy.lock().unwrap() = Some((hwnd, pid, viewport.parent));
                    } else {
                        failure = Some("预览宿主验证失败，显示只读摘要");
                    }
                }
                Some("ready") if !cancel && failure.is_none() => {
                    ready = shared.proxy.lock().unwrap().is_some();
                }
                Some("error") => failure = Some("组件无法安全预览，显示只读摘要"),
                Some("source_changed" | "source_unavailable") => {
                    failure = Some("文件已变化，请重新选择以刷新预览");
                }
                _ => {}
            }
            crate::record(
                json!({"event":"office_native_broker","broker_pid":pid,"generation":nonce,"reply":event}),
            );
        }

        if !ready && closing.is_none() && started.elapsed() > Duration::from_secs(8) {
            failure.get_or_insert("组件响应超时，显示只读摘要");
        }
        if (cancel || failure.is_some()) && closing.is_none() {
            closing = Some(Instant::now());
            if let Some((hwnd, pid, owner)) = *shared.proxy.lock().unwrap() {
                hide_owned(hwnd, pid, owner);
            }
            let _ = actions.try_send(Action::Close);
        }

        let current_viewport = *shared.viewport.lock().unwrap();
        if let Some(current) = current_viewport
            && closing.is_none()
        {
            if current.parent != viewport.parent {
                failure = Some("预览窗口已变化，请重新打开");
            } else {
                let visible = ready && current.visible && current.width > 0 && current.height > 0;
                let proxy = *shared.proxy.lock().unwrap();
                if visible && (!shown || last_resize.elapsed() >= resize_interval) {
                    let target = if let Some(clip) = &mut wps_clip {
                        proxy.and_then(|(hwnd, pid, _)| clip.viewport(hwnd, pid, current))
                    } else {
                        Some(current)
                    };
                    if let Some(target) = target.filter(|&target| !shown || target != geometry) {
                        match actions.try_send(Action::Size(bounds(target))) {
                            Ok(()) => {
                                geometry = target;
                                last_resize = Instant::now();
                            }
                            Err(mpsc::TrySendError::Disconnected(_)) => {
                                failure = Some("组件已退出，显示只读摘要");
                            }
                            Err(mpsc::TrySendError::Full(_)) => {}
                        }
                    }
                }
                if visible != shown && failure.is_none() {
                    match actions.try_send(if visible { Action::Show } else { Action::Hide }) {
                        Ok(()) => {
                            shown = visible;
                            first_show = shown.then(Instant::now);
                            if !shown {
                                shared.presented.store(false, Ordering::Release);
                            }
                        }
                        Err(mpsc::TrySendError::Disconnected(_)) => {
                            failure = Some("组件已退出，显示只读摘要");
                        }
                        Err(mpsc::TrySendError::Full(_)) => {}
                    }
                }
                if shown && last_probe.elapsed() >= Duration::from_millis(120) {
                    last_probe = Instant::now();
                    let drawable = proxy.is_some_and(|(hwnd, pid, owner)| {
                        preview_child_visible(hwnd, pid, owner, current.floating)
                    });
                    if drawable {
                        was_presented = true;
                        if !shared.presented.swap(true, Ordering::AcqRel) {
                            *shared.status.lock().unwrap() = Status::Ready(provider);
                        }
                        first_show = None;
                    } else if first_show.get_or_insert_with(Instant::now).elapsed()
                        > Duration::from_secs(2)
                    {
                        shared.presented.store(false, Ordering::Release);
                        failure = Some(NO_PAGE);
                    }
                }
            }
        }

        match child.0.try_wait() {
            Ok(Some(status)) => {
                if !cancel && closing.is_none() {
                    failure.get_or_insert(if status.success() {
                        "组件已结束，显示只读摘要"
                    } else {
                        "组件异常退出，显示只读摘要"
                    });
                }
                break;
            }
            Err(_) => {
                failure.get_or_insert("预览宿主状态异常，显示只读摘要");
                break;
            }
            Ok(None) => {}
        }
        if closing.is_some_and(|at| at.elapsed() > Duration::from_secs(2)) {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }

    drop(actions);
    drop(child);
    shared.presented.store(false, Ordering::Release);
    if let Some(message) = failure {
        Err(PreviewFailure {
            message,
            drawing_width: (!was_presented && message == NO_PAGE).then_some(geometry.width),
            was_presented,
        })
    } else {
        Ok(())
    }
}

const NO_PAGE: &str = "组件未显示页面，显示只读摘要";
