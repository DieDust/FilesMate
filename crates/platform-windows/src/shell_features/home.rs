//! Read-only locations for Home and legacy settings migration. No directory creation.
#[path = "home_capacity.rs"]
pub mod capacity;
#[path = "home_eject.rs"]
pub mod eject;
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
}
