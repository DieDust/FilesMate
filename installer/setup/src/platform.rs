use std::{
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    fs,
    io::{self, Write},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use windows::{
    Win32::{
        Foundation::{ERROR_NO_MORE_FILES, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0},
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                CoTaskMemFree, CoUninitialize, IPersistFile, STGM_READ,
            },
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
                TH32CS_SNAPPROCESS,
            },
            Threading::{
                CreateMutexW, OpenProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
                QueryFullProcessImageNameW, ReleaseMutex, WaitForSingleObject,
            },
        },
        UI::{
            Shell::{
                FOLDERID_LocalAppData, FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86,
                FOLDERID_Programs, FOLDERID_Windows, IShellLinkW, KF_FLAG_DONT_VERIFY,
                SHGetKnownFolderPath, ShellLink,
            },
            WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW},
        },
    },
    core::{GUID, Interface, PCWSTR, PWSTR, w},
};
use winreg::{
    RegKey, RegValue,
    enums::{HKEY_CURRENT_USER, KEY_READ},
};

use crate::ownership::{Channel, full_path, no_reparse, same_path, sha_bytes};

const UNINSTALL_REGISTRATION: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";

pub(crate) struct Environment {
    pub local: PathBuf,
    pub programs: PathBuf,
    pub windows: PathBuf,
    pub fixture: Option<PathBuf>,
}

impl Environment {
    pub(crate) fn load() -> Result<Self> {
        let temp = full_path(&std::env::temp_dir())?;
        if let Some(bound) = option_env!("FILESMATE_SETUP_QA_ROOT") {
            let bound = full_path(Path::new(bound))?;
            let supplied = std::env::var_os("FILESMATE_OWN_SETUP_QA_ROOT")
                .context("A disposable setup test directory is required")?;
            ensure!(
                same_path(&bound, &full_path(Path::new(&supplied))?)
                    && same_path(&temp, &bound.join("temp"))
                    && bound.is_dir(),
                "The setup QA environment does not match its disposable directory"
            );
            no_reparse(&bound)?;
            return Ok(Self {
                local: bound.join("local"),
                programs: bound.join("StartMenu").join("Programs"),
                windows: known_folder(&FOLDERID_Windows)?,
                fixture: Some(bound),
            });
        }
        Ok(Self {
            local: known_folder(&FOLDERID_LocalAppData)?,
            programs: known_folder(&FOLDERID_Programs)?,
            windows: known_folder(&FOLDERID_Windows)?,
            fixture: None,
        })
    }

    pub(crate) fn require_target(&self, target: &Path) -> Result<()> {
        if let Some(fixture) = &self.fixture {
            ensure!(
                target
                    .ancestors()
                    .skip(1)
                    .any(|parent| same_path(parent, fixture)),
                "The installation path escaped the disposable setup fixture"
            );
        }
        for id in [
            FOLDERID_Windows,
            FOLDERID_ProgramFiles,
            FOLDERID_ProgramFilesX86,
        ] {
            let directory = known_folder(&id)?;
            if directory.as_os_str().is_empty() {
                continue;
            }
            ensure!(
                !target
                    .ancestors()
                    .any(|parent| same_path(parent, &directory)),
                "Choose an installation path outside Windows and Program Files"
            );
        }
        no_reparse(target)
    }
}

fn known_folder(id: &GUID) -> Result<PathBuf> {
    // The Shell allocates the UTF-16 buffer with CoTaskMemAlloc.
    unsafe {
        let path = SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY, None)?;
        let result = OsString::from_wide(path.as_wide());
        CoTaskMemFree(Some(path.0.cast()));
        Ok(PathBuf::from(result))
    }
}

pub(crate) fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain([0]).collect()
}

fn from_wide(value: &[u16]) -> OsString {
    OsString::from_wide(
        &value[..value
            .iter()
            .position(|word| *word == 0)
            .unwrap_or(value.len())],
    )
}

pub(crate) struct TargetLock(OwnedHandle);

impl TargetLock {
    pub(crate) fn acquire(target: &Path) -> Result<Self> {
        let name = format!(
            "Local\\FilesMate.Install.{}",
            sha_bytes(target.to_string_lossy().to_uppercase().as_bytes())
        );
        let name = wide(OsStr::new(&name));
        unsafe {
            let handle = CreateMutexW(None, false, PCWSTR(name.as_ptr()))?;
            let owned = OwnedHandle::from_raw_handle(handle.0);
            ensure!(
                matches!(
                    WaitForSingleObject(handle, 0),
                    WAIT_OBJECT_0 | WAIT_ABANDONED
                ),
                "Another FilesMate installation operation is in progress"
            );
            Ok(Self(owned))
        }
    }
}

impl Drop for TargetLock {
    fn drop(&mut self) {
        let _ = unsafe { ReleaseMutex(HANDLE(self.0.as_raw_handle())) };
    }
}

pub(crate) struct Registration {
    key: String,
    fixture: Option<PathBuf>,
}

pub(crate) enum RegistrySnapshot {
    System(Vec<(String, RegValue<'static>)>),
    Fixture(Vec<u8>),
    Missing,
}

impl Registration {
    pub(crate) fn new(env: &Environment, channel: Channel) -> Self {
        Self {
            key: format!("{UNINSTALL_REGISTRATION}\\{}", channel.id),
            fixture: env
                .fixture
                .as_ref()
                .map(|root| root.join(format!("registered-{}.txt", channel.id))),
        }
    }

    pub(crate) fn snapshot(&self, target: &Path) -> Result<RegistrySnapshot> {
        if let Some(file) = &self.fixture {
            no_reparse(file)?;
            return match fs::read_to_string(file) {
                Ok(value) => {
                    validate_registered_path(Path::new(value.trim()), target)?;
                    Ok(RegistrySnapshot::Fixture(value.into_bytes()))
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    Ok(RegistrySnapshot::Missing)
                }
                Err(error) => Err(error.into()),
            };
        }
        let hive = RegKey::predef(HKEY_CURRENT_USER);
        let key = match hive.open_subkey_with_flags(&self.key, KEY_READ) {
            Ok(key) => key,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(RegistrySnapshot::Missing);
            }
            Err(error) => return Err(error.into()),
        };
        let location: OsString = key.get_value("InstallLocation")?;
        validate_registered_path(Path::new(&location), target)?;
        Ok(RegistrySnapshot::System(
            key.enum_values().collect::<io::Result<_>>()?,
        ))
    }

    pub(crate) fn location(&self) -> Result<Option<PathBuf>> {
        if let Some(path) = &self.fixture {
            no_reparse(path)?;
            return match fs::read_to_string(path) {
                Ok(value) => Ok(Some(full_path(Path::new(value.trim()))?)),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(error) => Err(error.into()),
            };
        }
        let root = RegKey::predef(HKEY_CURRENT_USER);
        match root.open_subkey_with_flags(&self.key, KEY_READ) {
            Ok(key) => {
                let value: OsString = key.get_value("InstallLocation")?;
                Ok(Some(full_path(Path::new(&value))?))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    pub(crate) fn apply(&self, target: &Path, channel: Channel, version: &str) -> Result<()> {
        let _ = self.snapshot(target)?;
        if let Some(file) = &self.fixture {
            return persist_bytes(
                file,
                target
                    .to_str()
                    .context("Install path must use Unicode")?
                    .as_bytes(),
            );
        }
        let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(&self.key)?;
        for (name, value) in [
            ("DisplayName", channel.display_name.to_owned()),
            ("DisplayVersion", version.to_owned()),
            ("Publisher", "FilesMate".into()),
            ("InstallLocation", target.to_string_lossy().into_owned()),
            (
                "DisplayIcon",
                format!("\"{}\",0", target.join(crate::ownership::MAIN).display()),
            ),
            (
                "UninstallString",
                format!(
                    "\"{}\"",
                    target.join(crate::ownership::UNINSTALLER).display()
                ),
            ),
            (
                "QuietUninstallString",
                format!(
                    "\"{}\" /S",
                    target.join(crate::ownership::UNINSTALLER).display()
                ),
            ),
        ] {
            key.set_value(name, &value)?;
        }
        key.set_value("NoModify", &1u32)?;
        key.set_value("NoRepair", &1u32)?;
        Ok(())
    }

    pub(crate) fn rollback_install(
        &self,
        snapshot: &RegistrySnapshot,
        target: &Path,
    ) -> Result<()> {
        let current = self.location()?;
        if let Some(current) = current {
            validate_registered_path(&current, target)?;
        }
        match snapshot {
            RegistrySnapshot::System(values) => {
                let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(&self.key)?;
                for name in [
                    "DisplayName",
                    "DisplayVersion",
                    "Publisher",
                    "InstallLocation",
                    "DisplayIcon",
                    "UninstallString",
                    "QuietUninstallString",
                    "NoModify",
                    "NoRepair",
                ] {
                    if let Some((_, value)) = values
                        .iter()
                        .find(|(key, _)| key.eq_ignore_ascii_case(name))
                    {
                        key.set_raw_value(name, value)?;
                    } else {
                        ignore_missing(key.delete_value(name))?;
                    }
                }
            }
            RegistrySnapshot::Fixture(bytes) => {
                persist_bytes(self.fixture.as_ref().unwrap(), bytes)?
            }
            RegistrySnapshot::Missing => {
                if let Some(path) = &self.fixture {
                    ignore_missing(fs::remove_file(path))?;
                } else {
                    ignore_missing(RegKey::predef(HKEY_CURRENT_USER).delete_subkey(&self.key))?;
                }
            }
        }
        Ok(())
    }

    pub(crate) fn remove(&self, snapshot: &RegistrySnapshot) -> Result<()> {
        match snapshot {
            RegistrySnapshot::System(_) => {
                RegKey::predef(HKEY_CURRENT_USER).delete_subkey(&self.key)?
            }
            RegistrySnapshot::Fixture(_) => fs::remove_file(self.fixture.as_ref().unwrap())?,
            RegistrySnapshot::Missing => {}
        }
        Ok(())
    }

    pub(crate) fn restore(&self, snapshot: &RegistrySnapshot) -> Result<()> {
        match snapshot {
            RegistrySnapshot::System(values) => {
                let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(&self.key)?;
                for (name, value) in values {
                    key.set_raw_value(name, value)?;
                }
            }
            RegistrySnapshot::Fixture(bytes) => {
                let path = self.fixture.as_ref().unwrap();
                no_reparse(path)?;
                fs::OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .open(path)?
                    .write_all(bytes)?;
            }
            RegistrySnapshot::Missing => {}
        }
        Ok(())
    }
}

fn validate_registered_path(location: &Path, target: &Path) -> Result<()> {
    ensure!(
        same_path(&full_path(location)?, target),
        "Windows uninstall registration belongs to another folder"
    );
    Ok(())
}

struct ComApartment;

impl ComApartment {
    fn open() -> Result<Self> {
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        }
        Ok(Self)
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
}

pub(crate) struct Shortcut {
    pub target: PathBuf,
    pub arguments: OsString,
}

impl Shortcut {
    pub(crate) fn read(path: &Path) -> Result<Self> {
        no_reparse(path)?;
        let _apartment = ComApartment::open()?;
        let file = wide(path.as_os_str());
        let mut target = vec![0u16; 32768];
        let mut arguments = vec![0u16; 32768];
        // SLGP_RAWPATH reads the link without executing or resolving its target.
        unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            let persist: IPersistFile = link.cast()?;
            persist.Load(PCWSTR(file.as_ptr()), STGM_READ)?;
            link.GetPath(&mut target, std::ptr::null_mut(), 4)?;
            link.GetArguments(&mut arguments)?;
        }
        Ok(Self {
            target: from_wide(&target).into(),
            arguments: from_wide(&arguments),
        })
    }

    pub(crate) fn write(
        path: &Path,
        target: &Path,
        directory: &Path,
        description: &str,
    ) -> Result<()> {
        no_reparse(path)?;
        let _apartment = ComApartment::open()?;
        let parent = path
            .parent()
            .context("The shortcut needs a parent directory")?;
        let pending = tempfile::Builder::new()
            .suffix(".lnk")
            .tempfile_in(parent)?
            .into_temp_path();
        let temporary = wide(pending.as_os_str());
        let application = wide(target.as_os_str());
        let directory = wide(directory.as_os_str());
        let description = wide(OsStr::new(description));
        unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.SetPath(PCWSTR(application.as_ptr()))
                .context("Setting the Start menu shortcut target")?;
            link.SetWorkingDirectory(PCWSTR(directory.as_ptr()))
                .context("Setting the Start menu shortcut directory")?;
            link.SetDescription(PCWSTR(description.as_ptr()))
                .context("Setting the Start menu shortcut text")?;
            link.SetIconLocation(PCWSTR(application.as_ptr()), 0)
                .context("Setting the Start menu shortcut icon")?;
            let persist: IPersistFile = link.cast()?;
            persist
                .Save(PCWSTR(temporary.as_ptr()), false)
                .context("Saving the Start menu shortcut")?;
        }
        pending.persist(path)?;
        Ok(())
    }
}

pub(crate) fn require_stopped(paths: &[PathBuf]) -> Result<()> {
    for pid in matching_processes(paths)? {
        if let Some(image) = process_path(pid) {
            ensure!(
                !paths.iter().any(|path| same_path(path, &image)),
                "Close FilesMate and its background processes before continuing (PID {pid})"
            );
        }
    }
    Ok(())
}

pub(crate) fn matching_processes(paths: &[PathBuf]) -> Result<Vec<u32>> {
    let names: BTreeSet<_> = paths
        .iter()
        .filter_map(|path| path.file_name())
        .map(|name| name.to_string_lossy().to_uppercase())
        .collect();
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let mut matches = Vec::new();
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    unsafe {
        let handle = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)?;
        let _snapshot = OwnedHandle::from_raw_handle(handle.0);
        Process32FirstW(handle, &mut entry)?;
        loop {
            let name = from_wide(&entry.szExeFile).to_string_lossy().to_uppercase();
            if names.contains(&name) {
                matches.push(entry.th32ProcessID);
            }
            if let Err(error) = Process32NextW(handle, &mut entry) {
                if error.code() == windows::core::HRESULT::from_win32(ERROR_NO_MORE_FILES.0) {
                    break;
                }
                return Err(error.into());
            }
        }
    }
    Ok(matches)
}

fn process_path(pid: u32) -> Option<PathBuf> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let _handle = OwnedHandle::from_raw_handle(handle.0);
        let mut path = vec![0u16; 32768];
        let mut size = path.len() as u32;
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_FORMAT(0),
            PWSTR(path.as_mut_ptr()),
            &mut size,
        )
        .ok()?;
        Some(OsString::from_wide(&path[..size as usize]).into())
    }
}

pub(crate) fn write_status(message: &str) -> Result<()> {
    write_fields(&[("message", message)])
}

pub(crate) fn write_fields(fields: &[(&str, &str)]) -> Result<()> {
    let image = std::env::current_exe()?;
    let parent = image
        .parent()
        .context("The setup worker has no parent directory")?;
    let status = parent.join("status.ini");
    let mut contents = "\u{feff}[result]\r\n".to_owned();
    for (key, value) in fields {
        use std::fmt::Write as _;
        write!(contents, "{key}={}\r\n", value.replace(['\r', '\n'], "  "))?;
    }
    let bytes: Vec<_> = contents.encode_utf16().flat_map(u16::to_le_bytes).collect();
    persist_bytes(&status, &bytes)
}

pub(crate) fn persist_bytes(path: &Path, bytes: &[u8]) -> Result<()> {
    no_reparse(path)?;
    let parent = path
        .parent()
        .context("Setup output needs a parent directory")?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

fn ignore_missing(result: io::Result<()>) -> Result<()> {
    match result {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

pub(crate) fn show_error(message: &str) {
    let text = wide(OsStr::new(message));
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(text.as_ptr()),
            w!("FilesMate"),
            MB_OK | MB_ICONERROR,
        );
    }
}
