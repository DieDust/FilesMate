//! Serialize a Shell link into memory. The operations coordinator owns every disk write.
//! Caller must hold the coordinator's verified source/ancestor leases while encoding.
use super::super::{Apartment, shell_path};
use fm_contracts::LocatedFile;
use std::{ffi::OsString, os::windows::ffi::OsStrExt};
use windows::{
    Win32::{
        System::Com::{
            CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistStream, STATFLAG_NONAME, STATSTG,
            STREAM_SEEK_SET,
        },
        UI::Shell::{IShellLinkW, SHCreateMemStream, ShellLink},
    },
    core::{Interface, PCWSTR},
};
pub const MAX_SHORTCUT_BYTES: usize = 64 * 1024;

/// No IPersistFile::Save, file creation, collision handling or index notifications here.
pub fn encode_shortcut(source: &LocatedFile) -> Result<Vec<u8>, String> {
    if !source.path.is_absolute() {
        return Err("Shortcut target must be absolute".into());
    }
    let path = wide(&source.path)?;
    let parent = source.path.parent().map(wide).transpose()?;
    let _apartment = Apartment::new().map_err(|e| e.to_string())?;
    let result = unsafe {
        let link: IShellLinkW =
            CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(|e| e.to_string())?;
        link.SetPath(PCWSTR(path.as_ptr()))
            .map_err(|e| format!("Shortcut target encoding: {e}"))?;
        if let Some(parent) = &parent {
            link.SetWorkingDirectory(PCWSTR(parent.as_ptr()))
                .map_err(|e| e.to_string())?;
        }
        let stream = SHCreateMemStream(None).ok_or("Cannot allocate shortcut memory stream")?;
        let persistence: IPersistStream = link.cast().map_err(|e| e.to_string())?;
        persistence.Save(&stream, true).map_err(|e| e.to_string())?;
        let mut stat = STATSTG::default();
        stream
            .Stat(&mut stat, STATFLAG_NONAME)
            .map_err(|e| e.to_string())?;
        let size = usize::try_from(stat.cbSize).map_err(|_| "Shortcut size overflow")?;
        if !(76..=MAX_SHORTCUT_BYTES).contains(&size) {
            return Err("Shortcut content exceeds budget or has an invalid header".into());
        }
        stream
            .Seek(0, STREAM_SEEK_SET, None)
            .map_err(|e| e.to_string())?;
        let mut bytes = vec![0u8; size];
        let mut read = 0;
        stream
            .Read(bytes.as_mut_ptr().cast(), size as u32, Some(&mut read))
            .ok()
            .map_err(|e| e.to_string())?;
        if read as usize != size || bytes[..4] != [76, 0, 0, 0] {
            return Err("Incomplete shortcut stream".into());
        }
        Ok(bytes)
    };
    result
}
fn wide(path: &std::path::Path) -> Result<Vec<u16>, String> {
    shell_path(path)
}

/// A suggestion only; the coordinator resolves conflicts under its captured target identity.
pub fn suggested_name(source: &LocatedFile) -> Result<OsString, String> {
    let mut name = source
        .path
        .file_name()
        .ok_or("Drive roots need an explicit shortcut name")?
        .to_owned();
    name.push(" - Shortcut.lnk");
    if name.encode_wide().count() > 255 {
        return Err("Shortcut name exceeds the component budget; choose a shorter name".into());
    }
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_shortcut_is_encoded_in_memory_without_creating_a_link() {
        let root = std::path::PathBuf::from(
            std::env::var_os("FM_SYSTEM_TEST_ROOT").expect("explicit private test root required"),
        );
        let root = std::fs::canonicalize(root).unwrap();
        let fixture = root.join(format!(
            "shortcut-memory-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&fixture).unwrap();
        let source = fixture.join("source,; sample.txt");
        std::fs::write(&source, b"isolated source").unwrap();
        let source = crate::locate(&source).unwrap();
        let before = std::fs::read_dir(&fixture).unwrap().count();
        let bytes = encode_shortcut(&source).unwrap();
        assert_eq!(&bytes[..4], &[76, 0, 0, 0]);
        assert_eq!(
            &bytes[4..20],
            &[1, 20, 2, 0, 0, 0, 0, 0, 192, 0, 0, 0, 0, 0, 0, 70]
        );
        assert!(bytes.len() <= MAX_SHORTCUT_BYTES);
        assert_eq!(
            suggested_name(&source).unwrap(),
            "source,; sample.txt - Shortcut.lnk"
        );
        assert_eq!(std::fs::read_dir(&fixture).unwrap().count(), before);
        assert_eq!(std::fs::read(&source.path).unwrap(), b"isolated source");
        assert_eq!(crate::locate(&source.path).unwrap().id, source.id);
    }
}
