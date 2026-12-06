use std::{
    env,
    fs::{self, File},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    ptr, thread,
    time::{Duration, Instant},
};

use ::windows::{
    Win32::{
        Foundation::{HANDLE, HWND, LPARAM, WPARAM},
        Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW},
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize,
            },
            Threading::{
                GetProcessIdOfThread, OpenProcess, OpenThread, PROCESS_ACCESS_RIGHTS,
                PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
                PROCESS_TERMINATE, QueryFullProcessImageNameW, THREAD_QUERY_LIMITED_INFORMATION,
                TerminateProcess, WaitForSingleObject,
            },
        },
        UI::{
            Accessibility::{CUIAutomation, IUIAutomation, IUIAutomation2, TreeScope_Descendants},
            WindowsAndMessaging::{
                GetWindowThreadProcessId, PostMessageW, PostThreadMessageW, WM_CHAR, WM_CLOSE,
                WM_COMMAND, WM_HOTKEY,
            },
        },
    },
    core::{Interface, PCWSTR, PWSTR, w},
};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::files;

const HOTKEY: &str = "Ctrl+Alt+Shift+F5";
const QUERY: &str = "fm-packaging-";
const SAMPLES: [&str; 2] = ["fm-packaging-east.txt", "fm-packaging-west.txt"];

pub(crate) fn product_version(executable: &Path) -> Result<String> {
    let filename: Vec<_> = executable.as_os_str().encode_wide().chain([0]).collect();
    let filename = PCWSTR(filename.as_ptr());
    // The version string returned by Windows is borrowed from the resource buffer.
    unsafe {
        let size = GetFileVersionInfoSizeW(filename, None);
        ensure!(size != 0, "No version resource in {}", executable.display());
        let mut resource = vec![0u32; (size as usize).div_ceil(4)];
        let buffer = resource.as_mut_ptr().cast();
        GetFileVersionInfoW(filename, None, size, buffer)?;
        let mut value = ptr::null_mut();
        let mut words = 0;
        ensure!(
            VerQueryValueW(
                buffer,
                w!("\\StringFileInfo\\040904b0\\ProductVersion"),
                &mut value,
                &mut words
            )
            .as_bool()
                && !value.is_null()
                && words > 0,
            "No ProductVersion string in {}",
            executable.display()
        );
        Ok(
            String::from_utf16(std::slice::from_raw_parts(value.cast(), words as usize))?
                .trim_end_matches('\0')
                .to_owned(),
        )
    }
}

#[derive(Deserialize)]
struct Lifecycle {
    pid: u32,
    phase: String,
    role: Option<String>,
    executable: PathBuf,
    data_directory: PathBuf,
    windows: Vec<Window>,
    tray: Option<Tray>,
    quick_hotkey: Option<Hotkey>,
}

#[derive(Deserialize)]
struct Window {
    hwnd: isize,
    visible: bool,
}

#[derive(Deserialize)]
struct Tray {
    ready: bool,
    owner_window: isize,
}

#[derive(Deserialize)]
struct Hotkey {
    registered: bool,
    binding: String,
    thread: u32,
}

struct Running {
    child: Child,
    executable: PathBuf,
    data: PathBuf,
    log: PathBuf,
}

impl Running {
    fn state(&mut self) -> Result<Option<Lifecycle>> {
        if let Some(status) = self.child.try_wait()? {
            bail!(
                "The staged desktop exited with {status}. See {}",
                self.log.display()
            );
        }
        let mut active = None;
        for state in active_receipts(&self.data, &self.executable) {
            if image_process(state.pid, &self.executable, PROCESS_ACCESS_RIGHTS(0)).is_none() {
                continue;
            }
            ensure!(
                active.is_none()
                    && state.role.as_deref() == Some("combined")
                    && state.pid == self.child.id(),
                "The packaged file manager and launcher must share one process"
            );
            active = Some(state);
        }
        Ok(active)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if self.child.try_wait().is_ok_and(|status| status.is_none()) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        // A split-process regression must not leave a process running with the disposable profile.
        for state in active_receipts(&self.data, &self.executable) {
            if let Some(process) = image_process(
                state.pid,
                &self.executable,
                PROCESS_TERMINATE | PROCESS_SYNCHRONIZE,
            ) {
                let handle = HANDLE(process.as_raw_handle());
                unsafe {
                    if TerminateProcess(handle, 1).is_ok() {
                        WaitForSingleObject(handle, 10_000);
                    }
                }
            }
        }
    }
}

fn active_receipts<'a>(
    data: &'a Path,
    executable: &'a Path,
) -> impl Iterator<Item = Lifecycle> + 'a {
    fs::read_dir(data.join("lifecycle"))
        .into_iter()
        .flatten()
        .filter_map(move |entry| {
            let path = entry.ok()?.path();
            if path.extension()? != "json" {
                return None;
            }
            let pid = path
                .file_stem()?
                .to_str()?
                .strip_prefix("process-")?
                .parse::<u32>()
                .ok()?;
            let state: Lifecycle = files::json(&path).ok()?;
            (pid == state.pid
                && matches!(state.phase.as_str(), "running" | "background" | "exiting")
                && same_path(&state.executable, executable)
                && same_path(&state.data_directory, data))
            .then_some(state)
        })
}

pub(crate) fn verify(
    executable: &Path,
    scratch: &Path,
    portable: bool,
    cua: Option<&Path>,
) -> Result<()> {
    let executable = files::existing(executable)?;
    let fixture = tempfile::Builder::new()
        .prefix("preview-smoke-")
        .tempdir_in(scratch)?;
    let fixture_path = files::existing(fixture.path())?;
    let application = executable.parent().unwrap();
    let (data, settings) = if portable {
        let data = application.join("FilesMateData");
        let settings = data.join("settings-v1");
        (data, settings)
    } else {
        (fixture_path.join("data"), fixture_path.join("settings"))
    };
    let roots = [fixture_path.join("east"), fixture_path.join("west")];
    for (root, sample) in roots.iter().zip(SAMPLES) {
        fs::create_dir(root)?;
        fs::write(root.join(sample), "FilesMate packaging fixture\n")?;
    }
    fs::create_dir_all(&settings)?;
    files::write_json(
        &settings.join("settings.json"),
        &json!({"schema": 17, "revision": 1, "preferences": {
            "language": "en-US",
            "runtime": {"keep_background_after_close": true, "hardware_rendering": false},
            "search": {"global_hotkey": HOTKEY},
            "navigation": {"initialized": true, "restore": false, "tabs": []},
            "filesmate_update_v1": {"auto_check": false},
            "native_filename_roots_v1": roots,
        }}),
    )?;

    let mut command = Command::new(&executable);
    command
        .current_dir(application)
        .args(["--open"])
        .arg(&roots[0]);
    if !portable {
        command
            .arg("--settings-dir")
            .arg(&settings)
            .arg("--data-dir")
            .arg(&data);
    }
    for (name, _) in env::vars_os() {
        let upper = name.to_string_lossy().to_ascii_uppercase();
        if ["FM_", "FILESMATE_", "GPUI_", "ONEDRIVE"]
            .iter()
            .any(|prefix| upper.starts_with(prefix))
        {
            command.env_remove(name);
        }
    }
    for (name, folder) in [
        ("LOCALAPPDATA", "local"),
        ("APPDATA", "roaming"),
        ("TEMP", "temp"),
        ("TMP", "temp"),
    ] {
        let path = fixture_path.join(folder);
        fs::create_dir_all(&path)?;
        command.env(name, path);
    }
    let log = scratch.join(if portable {
        "portable-smoke.log"
    } else {
        "desktop-smoke.log"
    });
    let output = File::create(&log)?;
    command
        .stdin(Stdio::null())
        .stdout(output.try_clone()?)
        .stderr(output);
    let mut running = Running {
        child: command.spawn()?,
        executable,
        data,
        log,
    };
    let pid = running.child.id();
    let desktop = if let Some(driver) = cua {
        Desktop::Cua(Cua::start(driver, pid)?)
    } else {
        Desktop::Native(Automation::new()?)
    };
    let state = wait(45, "The desktop, tray, and shortcut did not start", || {
        Ok(running.state()?.filter(|state| {
            state.windows.iter().any(|window| window.visible)
                && state.tray.as_ref().is_some_and(|tray| tray.ready)
                && state
                    .quick_hotkey
                    .as_ref()
                    .is_some_and(|hotkey| hotkey.registered)
        }))
    })?;
    let main = state
        .windows
        .iter()
        .find(|window| window.visible)
        .unwrap()
        .hwnd;
    ensure!(
        window_owner(main) == pid,
        "The main HWND is not owned by the packaged process"
    );
    desktop.close(pid, main)?;
    wait(
        45,
        "The main window was not released while retaining background search",
        || {
            Ok(running.state()?.filter(|state| {
                state.phase == "background" && state.windows.is_empty() && window_owner(main) == 0
            }))
        },
    )?;

    let hotkey = state.quick_hotkey.unwrap();
    ensure!(
        hotkey.binding == HOTKEY,
        "The staged launcher has the wrong hotkey binding"
    );
    desktop.open_launcher(pid, hotkey.thread)?;
    let quick = wait(45, "The launcher's hotkey did not open search", || {
        Ok(running.state()?.and_then(|state| {
            state
                .windows
                .into_iter()
                .find(|window| window.visible && window_owner(window.hwnd) == pid)
        }))
    })?
    .hwnd;
    desktop.search(pid, quick)?;
    wait(
        75,
        "The filename search did not find both fixture roots",
        || {
            let _ = running.state()?;
            Ok(desktop.found(pid, quick, &roots).then_some(()))
        },
    )?;

    let tray = state.tray.unwrap().owner_window;
    ensure!(
        window_owner(tray) == pid,
        "The tray HWND is not owned by the packaged process"
    );
    // The installer and app expose this command on their owned, hidden tray window.
    post(tray, WM_COMMAND, 2, 0)?;
    let exit = wait(25, "The staged desktop did not exit normally", || {
        Ok(running.child.try_wait()?)
    })?;
    ensure!(exit.success(), "The staged desktop exited with {exit}");
    let receipt = running
        .data
        .join("lifecycle")
        .join(format!("process-{pid}.json"));
    wait(15, "Missing normal shutdown receipt", || {
        Ok(files::json::<Lifecycle>(&receipt)
            .ok()
            .filter(|state| state.phase == "exited" && state.pid == pid))
    })?;
    let installed_profile = fixture_path.join("local/FilesMate/profiles/native-default");
    ensure!(
        !installed_profile.exists(),
        "The smoke test created an installed profile outside its data directory"
    );
    if portable {
        println!("Verified portable profile alongside the extracted application");
    }
    println!(
        "Verified single-process desktop and launcher, background filename search, and normal exit"
    );
    Ok(())
}

fn wait<T>(seconds: u64, message: &str, mut check: impl FnMut() -> Result<Option<T>>) -> Result<T> {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    loop {
        if let Some(value) = check()? {
            return Ok(value);
        }
        ensure!(Instant::now() < deadline, "{message}");
        thread::sleep(Duration::from_millis(200));
    }
}

fn same_path(left: &Path, right: &Path) -> bool {
    let left = dunce::simplified(left);
    let right = dunce::simplified(right);
    left.as_os_str().eq_ignore_ascii_case(right.as_os_str())
}

fn image_process(pid: u32, expected: &Path, access: PROCESS_ACCESS_RIGHTS) -> Option<OwnedHandle> {
    let mut name = vec![0u16; 32768];
    let mut len = name.len() as u32;
    // Query the actual image, independent of the persisted lifecycle record.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | access, false, pid).ok()?;
        let process = OwnedHandle::from_raw_handle(handle.0);
        (QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_FORMAT(0),
            PWSTR(name.as_mut_ptr()),
            &mut len,
        )
        .is_ok()
            && same_path(
                Path::new(&std::ffi::OsString::from_wide(&name[..len as usize])),
                expected,
            ))
        .then_some(process)
    }
}

fn window_owner(handle: isize) -> u32 {
    let mut pid = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd(handle), Some(&mut pid));
    }
    pid
}

fn hwnd(value: isize) -> HWND {
    HWND(value as *mut _)
}

fn post(handle: isize, message: u32, wparam: usize, lparam: isize) -> Result<()> {
    unsafe {
        PostMessageW(Some(hwnd(handle)), message, WPARAM(wparam), LPARAM(lparam))?;
    }
    Ok(())
}

enum Desktop<'a> {
    Native(Automation),
    Cua(Cua<'a>),
}

impl Desktop<'_> {
    fn close(&self, pid: u32, handle: isize) -> Result<()> {
        match self {
            Self::Native(_) => post(handle, WM_CLOSE, 0, 0),
            Self::Cua(driver) => driver.close(pid, handle),
        }
    }

    fn open_launcher(&self, pid: u32, hotkey_thread: u32) -> Result<()> {
        // Read back the owner before invoking the same registered thread message as the hosted runner.
        unsafe {
            let thread = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, hotkey_thread)?;
            let _thread = OwnedHandle::from_raw_handle(thread.0);
            ensure!(
                GetProcessIdOfThread(thread) == pid,
                "The hotkey thread is not owned by the packaged process"
            );
            match self {
                Self::Native(_) => PostThreadMessageW(
                    hotkey_thread,
                    WM_HOTKEY,
                    WPARAM(0x4D46),
                    LPARAM((0x74 << 16) | 7),
                )?,
                Self::Cua(driver) => driver.hotkey()?,
            }
        }
        Ok(())
    }

    fn search(&self, pid: u32, handle: isize) -> Result<()> {
        match self {
            Self::Native(_) => {
                for byte in QUERY.bytes() {
                    post(handle, WM_CHAR, byte.into(), 1)?;
                }
                Ok(())
            }
            Self::Cua(driver) => {
                driver.state(pid, handle)?;
                driver.call(
                    "type_text",
                    json!({"pid": pid, "window_id": handle, "text": QUERY}),
                )?;
                Ok(())
            }
        }
    }

    fn found(&self, pid: u32, handle: isize, roots: &[PathBuf; 2]) -> bool {
        let names = match self {
            Self::Native(automation) => automation.names(handle),
            Self::Cua(driver) => driver.state(pid, handle).map(|state| {
                state["elements"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|element| element.get("label")?.as_str().map(str::to_owned))
                    .collect()
            }),
        };
        names.is_ok_and(|names| {
            SAMPLES.iter().zip(roots).all(|(sample, root)| {
                let directory = root.to_string_lossy();
                names.iter().any(|name| {
                    name == sample
                        || name.starts_with("Search this folder and its subfolders")
                            && name
                                .trim_end_matches([' ', '\\'])
                                .ends_with(directory.as_ref())
                })
            })
        })
    }
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
}

struct Automation {
    automation: IUIAutomation,
    _apartment: Apartment,
}

impl Automation {
    fn new() -> Result<Self> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            let apartment = Apartment;
            let automation: IUIAutomation =
                CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
            if let Ok(limits) = automation.cast::<IUIAutomation2>() {
                limits.SetConnectionTimeout(2000)?;
                limits.SetTransactionTimeout(3000)?;
            }
            Ok(Self {
                automation,
                _apartment: apartment,
            })
        }
    }

    fn names(&self, window: isize) -> Result<Vec<String>> {
        unsafe {
            let root = self.automation.ElementFromHandle(hwnd(window))?;
            let items = root.FindAll(
                TreeScope_Descendants,
                &self.automation.CreateTrueCondition()?,
            )?;
            Ok((0..items.Length()?)
                .filter_map(|index| {
                    items
                        .GetElement(index)
                        .ok()?
                        .CurrentName()
                        .ok()
                        .map(|name| name.to_string())
                })
                .collect())
        }
    }
}

struct Cua<'a> {
    driver: &'a Path,
    session: String,
}

impl<'a> Cua<'a> {
    fn start(driver: &'a Path, pid: u32) -> Result<Self> {
        let client = Self {
            driver,
            session: format!("filesmate-packaging-{pid}"),
        };
        client.call("start_session", json!({}))?;
        Ok(client)
    }

    fn call(&self, tool: &str, mut arguments: Value) -> Result<Value> {
        arguments["session"] = json!(&self.session);
        let output = Command::new(self.driver)
            .args(["call", tool, &arguments.to_string()])
            .output()?;
        ensure!(
            output.status.success(),
            "CUA Driver {tool} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let outer: Value = serde_json::from_slice(&output.stdout)
            .with_context(|| format!("Reading CUA Driver {tool} result"))?;
        ensure!(
            outer.get("isError") != Some(&Value::Bool(true)),
            "CUA Driver {tool} failed: {outer}"
        );
        Ok(outer.get("structuredContent").cloned().unwrap_or(outer))
    }

    fn state(&self, pid: u32, window: isize) -> Result<Value> {
        self.call(
            "get_window_state",
            json!({"pid": pid, "window_id": window,
            "include_screenshot": false, "tree_format": "elements", "max_elements": 500}),
        )
    }

    fn close(&self, pid: u32, handle: isize) -> Result<()> {
        let state = self.state(pid, handle)?;
        let token = state["elements"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|element| {
                element["label"]
                    .as_str()
                    .is_some_and(|name| matches!(name, "Close window" | "Close"))
            })
            .and_then(|element| element["element_token"].as_str())
            .context("CUA Driver could not find the main window close button")?;
        self.call("click", json!({"element_token": token}))?;
        Ok(())
    }

    fn hotkey(&self) -> Result<()> {
        self.call("get_desktop_state", json!({"max_image_dimension": 512}))?;
        self.call(
            "hotkey",
            json!({"scope": "desktop", "keys": ["Ctrl", "Alt", "Shift", "F5"]}),
        )?;
        Ok(())
    }
}

impl Drop for Cua<'_> {
    fn drop(&mut self) {
        let _ = self.call("end_session", json!({}));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_only_committed_process_receipts_for_the_fixture() -> Result<()> {
        let root = tempfile::tempdir()?;
        let data = root.path();
        let executable = data.join("filesmate-rust.exe");
        let lifecycles = data.join("lifecycle");
        fs::create_dir(&lifecycles)?;
        let mut receipt = json!({
            "pid": 100, "phase": "running", "role": "combined",
            "executable": executable, "data_directory": data, "windows": [],
        });
        files::write_json(&lifecycles.join("process-100.json"), &receipt)?;
        files::write_json(&lifecycles.join("process-100.json.tmp"), &receipt)?;
        files::write_json(&lifecycles.join("process-101.json"), &receipt)?;
        receipt["pid"] = json!(102);
        receipt["data_directory"] = json!(data.join("other"));
        files::write_json(&lifecycles.join("process-102.json"), &receipt)?;
        assert_eq!(
            active_receipts(data, &executable)
                .map(|state| state.pid)
                .collect::<Vec<_>>(),
            [100]
        );
        Ok(())
    }
}
