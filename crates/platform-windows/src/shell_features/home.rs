//! Read-only locations for Home and legacy settings migration. No directory creation.
#[path = "home_capacity.rs"]
pub mod capacity;
#[path = "home_eject.rs"]
pub mod eject;
#[path = "home_network.rs"]
pub mod network;
use std::path::{Path, PathBuf};
use windows::Win32::{Storage::FileSystem::GetLogicalDrives, UI::Shell::FOLDERID_Desktop};

/// Uses the shell's redirected/localized location, never USERPROFILE/Desktop guessing.
pub fn desktop_directory() -> Result<PathBuf, String> {
    super::known_folder(&FOLDERID_Desktop)
}

/// A bounded drive-letter snapshot. Do not probe removable/network media during rendering.
pub fn logical_drives() -> Result<Vec<PathBuf>, String> {
    logical_drive_mask().map(roots_from_mask)
}
pub fn logical_drive_mask() -> Result<u32, String> {
    let mask = unsafe { GetLogicalDrives() };
    if mask == 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    Ok(mask)
}
fn roots_from_mask(mask: u32) -> Vec<PathBuf> {
    (0..26)
        .filter(|i| mask & (1 << i) != 0)
        .map(|i| PathBuf::from(format!("{}:\\", (b'A' + i) as char)))
        .collect()
}
/// Drive-type lookup only. Never enumerate source files or wake network roots.
pub fn local_fixed_drives() -> Result<Vec<PathBuf>, String> {
    use windows::{core::PCWSTR, Win32::Storage::FileSystem::GetDriveTypeW};
    Ok(logical_drives()?.into_iter().filter(|path| {
        let wide: Vec<u16> = path.to_string_lossy().encode_utf16().chain(Some(0)).collect();
        unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) == 3 }
    }).collect())
}

/// Non-blocking snapshot of a Windows mapped network drive (`DRIVE_REMOTE`).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NetworkDrive {
    pub root: PathBuf,
    pub unc: Option<String>,
    pub connected: bool,
}

/// Enumerate mapped Windows network drives (`DRIVE_REMOTE`) without touching remote shares.
pub fn network_drives() -> Result<Vec<NetworkDrive>, String> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows::{core::PCWSTR, Win32::Storage::FileSystem::GetDriveTypeW};

    #[link(name = "mpr")]
    unsafe extern "system" {
        fn WNetGetConnectionW(
            local_name: *const u16,
            remote_name: *mut u16,
            length: *mut u32,
        ) -> u32;
    }

    const DRIVE_REMOTE: u32 = 4;
    const NO_ERROR: u32 = 0;
    const ERROR_CONNECTION_UNAVAIL: u32 = 1201;
    const ERROR_MORE_DATA: u32 = 234;

    let mut out = Vec::new();
    for path in logical_drives()? {
        let wide_root: Vec<u16> = path.to_string_lossy().encode_utf16().chain(Some(0)).collect();
        if unsafe { GetDriveTypeW(PCWSTR(wide_root.as_ptr())) } != DRIVE_REMOTE {
            continue;
        }
        let local = path.to_string_lossy().trim_end_matches('\\').to_owned();
        let wide_local: Vec<u16> = local.encode_utf16().chain(Some(0)).collect();
        let mut len: u32 = 512;
        let mut buf = vec![0u16; len as usize];
        let mut code = unsafe { WNetGetConnectionW(wide_local.as_ptr(), buf.as_mut_ptr(), &mut len) };
        if code == ERROR_MORE_DATA && len > 0 && len <= 32_768 {
            buf.resize(len as usize, 0);
            code = unsafe { WNetGetConnectionW(wide_local.as_ptr(), buf.as_mut_ptr(), &mut len) };
        }
        let (unc, connected) = match code {
            NO_ERROR => {
                let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                let text = OsString::from_wide(&buf[..end]).to_string_lossy().into_owned();
                ((!text.is_empty()).then_some(text), true)
            }
            ERROR_CONNECTION_UNAVAIL => {
                let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                let text = OsString::from_wide(&buf[..end]).to_string_lossy().into_owned();
                ((!text.is_empty()).then_some(text), false)
            }
            _ => (None, false),
        };
        out.push(NetworkDrive { root: path, unc, connected });
    }
    Ok(out)
}

/// Fast local check for whether a path points to a UNC share or mapped network drive (`DRIVE_REMOTE`).
/// Never performs network I/O.
pub fn is_network_path(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    use windows::{core::PCWSTR, Win32::Storage::FileSystem::GetDriveTypeW};

    const DRIVE_REMOTE: u32 = 4;
    match path.components().next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::UNC(_, _) | Prefix::VerbatimUNC(_, _) => true,
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
                let root = format!("{}:\\\0", letter as char);
                let wide: Vec<u16> = root.encode_utf16().collect();
                unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) == DRIVE_REMOTE }
            }
            _ => false,
        },
        _ => false,
    }
}

/// Capture metadata/identity on explicit activation, before the normal SystemCommand::Open.
pub fn capture_directory(path: &Path) -> Result<fm_contracts::LocatedFile, String> {
    let entry = crate::inspect(path).map_err(|error| error.to_string())?;
    if !entry.is_dir {
        return Err("Home target is no longer a directory".into());
    }
    Ok(entry.file)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mask_is_ordered_bounded_and_keeps_only_windows_drive_letters() {
        assert!(roots_from_mask(0).is_empty());
        assert_eq!(
            roots_from_mask((1 << 2) | (1 << 25) | (1 << 31)),
            vec![PathBuf::from(r"C:\"), PathBuf::from(r"Z:\")]
        );
        assert_eq!(roots_from_mask(u32::MAX).len(), 26);
        assert_eq!(roots_from_mask((1<<2)|(1<<3)|(1<<4)),
            vec![PathBuf::from(r"C:\"),PathBuf::from(r"D:\"),PathBuf::from(r"E:\")]);
    }
    #[test]
    fn platform_locations_are_absolute_read_only_snapshots() {
        let desktop = desktop_directory().expect("Windows Desktop KnownFolder");
        assert!(desktop.is_absolute());
        assert!(!desktop.as_os_str().is_empty());
        let drives = logical_drives().expect("Windows drive-letter mask");
        assert!(!drives.is_empty() && drives.len() <= 26);
        assert!(drives.iter().all(|path| path.is_absolute()));
        // No enumeration of user files or write to these paths.
    }
    #[test]
    fn home_capture_uses_existing_open_verifier_and_rejects_replaced_directory() {
        use fm_contracts::*;
        let root = std::env::temp_dir().join(format!(
            "fm-home-open-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        let directory = root.join("original");
        std::fs::create_dir(&directory).unwrap();
        std::fs::write(directory.join("retained.txt"), b"unchanged").unwrap();
        let captured = capture_directory(&directory).unwrap();
        let request = SystemRequest {
            schema: SYSTEM_COMMAND_SCHEMA,
            id: 1,
            origin: CommandOrigin::Sidebar,
            session: 9,
            command: SystemCommand::Open,
            files: vec![captured.clone()],
        };
        let execute = || crate::shell_commands::execute(0, &request, &[], &Cancel::default());
        assert!(matches!(execute(), SystemOutcome::Navigate(file) if file == captured));
        // Only relocate this test's freshly created directory; no user location is touched.
        let retained = root.join("retained-original");
        std::fs::rename(&directory, &retained).unwrap();
        std::fs::create_dir(&directory).unwrap();
        assert!(matches!(execute(), SystemOutcome::Failed(_)));
        assert_eq!(
            std::fs::read(retained.join("retained.txt")).unwrap(),
            b"unchanged"
        );
        assert_eq!(std::fs::read_dir(&directory).unwrap().count(), 0);
    }
    #[test]
    fn activation_captures_fixture_identity_and_rejects_files_and_missing_paths() {
        let root = std::env::temp_dir().join(format!(
            "fm-home-capture-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        let directory = root.join("folder");
        std::fs::create_dir(&directory).unwrap();
        let file = root.join("retained.txt");
        std::fs::write(&file, b"unchanged").unwrap();
        assert_eq!(
            capture_directory(&directory).unwrap(),
            crate::locate(&directory).unwrap()
        );
        assert!(capture_directory(&file).is_err());
        assert!(capture_directory(&root.join("missing")).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"unchanged");
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 2);
        // Retain this exclusive fixture as evidence; never clean user locations.
    }

    #[test]
    fn network_path_detection_handles_unc_and_local_drives() {
        assert!(is_network_path(Path::new(r"\\192.168.1.88\Media")));
        assert!(is_network_path(Path::new(r"\\?\UNC\synology\photos\2026")));
        assert!(!is_network_path(Path::new(r"C:\Windows")));
        assert!(!is_network_path(Path::new("relative\\path")));
        let _ = network_drives().expect("network_drives succeeds without probing offline shares");
    }
}
