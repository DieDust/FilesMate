//! Per-launch working directory. This does not resolve paths or grant scope.
//! Caller must supply the canonical file target from prepare_scoped and keep the
//! returned UTF-16 buffer alive through ShellExecuteExW. Shell association handling
//! and any explicit working directory in a shortcut remain Windows' responsibility.
use std::{os::windows::ffi::OsStrExt, path::{Component, Path}};

pub(super) fn for_verified_file(target: &Path) -> Result<Option<Vec<u16>>, &'static str> {
    if !target.is_absolute()
        || target.file_name().is_none()
        || target.components().any(|c| matches!(c, Component::ParentDir))
    {
        return Err("External Open requires a verified absolute file target");
    }
    // Reject malformed targets even if only their parent would otherwise be used.
    let full: Vec<u16> = target.as_os_str().encode_wide().collect();
    if full.contains(&0) || full.len() > 32767 {
        return Err("External Open target is invalid or too long");
    }
    // Only ordinary EXE launch has been compared with Explorer. Keep existing
    // association/document/shortcut/script behavior until separately verified.
    if !target.extension().and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
    {
        return Ok(None);
    }
    let parent = target.parent().filter(|p| p.is_absolute())
        .ok_or("External Open target has no absolute parent")?;
    let mut directory: Vec<u16> = parent.as_os_str().encode_wide().collect();
    directory.push(0);
    Ok(Some(directory))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};
    fn expected(path: &str) -> Vec<u16> {path.encode_utf16().chain(Some(0)).collect()}
    #[test] fn spaces_and_chinese_preserved() {
        assert_eq!(for_verified_file(Path::new(r"C:\Owned test\中文\probe name.exe")).unwrap(), Some(expected(r"C:\Owned test\中文")));
    }
    #[test] fn drive_root_parent_preserved() {
        assert_eq!(for_verified_file(Path::new(r"C:\probe.exe")).unwrap(), Some(expected(r"C:\")));
    }
    #[test] fn non_executable_open_retains_legacy_cwd() {
        for name in [r"C:\Owned\a.docx",r"C:\Owned\a.pdf",r"C:\Owned\a.lnk",r"C:\Owned\a.com",r"C:\Owned\a.bat",r"C:\Owned\a.cmd"] {
            assert_eq!(for_verified_file(Path::new(name)).unwrap(),None);
        }
    }
    #[test] fn executable_extension_is_ascii_case_insensitive() {
        assert_eq!(for_verified_file(Path::new(r"C:\Owned\a.ExE")).unwrap(),Some(expected(r"C:\Owned")));
    }
    #[test] fn independent_targets_do_not_share_cwd_state() {
        let before=std::env::current_dir().unwrap();
        assert_eq!(for_verified_file(Path::new(r"C:\A\a.exe")).unwrap(),Some(expected(r"C:\A")));
        assert_eq!(for_verified_file(Path::new(r"D:\B\b.exe")).unwrap(),Some(expected(r"D:\B")));
        assert_eq!(std::env::current_dir().unwrap(),before);
    }
    #[test] fn unc_and_verbatim_are_lexical_only_no_network_io() {
        assert_eq!(for_verified_file(Path::new(r"\\server\share\folder\app.exe")).unwrap(),Some(expected(r"\\server\share\folder")));
        assert_eq!(for_verified_file(Path::new(r"\\?\C:\Owned\app.exe")).unwrap(),Some(expected(r"\\?\C:\Owned")));
    }
    #[test] fn malformed_targets_rejected() {
        for path in ["",r"relative.exe",r"C:relative.exe",r"\rooted.exe",r"C:\",r"C:\Owned\..\app.exe","C:\\Owned\\a\0.exe"] {
            assert!(for_verified_file(Path::new(path)).is_err(),"{path:?}");
        }
    }
    #[test] fn excessive_length_rejected() {
        let path=format!("C:\\Owned\\{}.exe","x".repeat(32768));
        assert!(for_verified_file(Path::new(&path)).is_err());
    }
    #[test] fn raw_utf16_parent_not_lossily_decoded() {
        let mut units=r"C:\Owned\".encode_utf16().collect::<Vec<_>>();units.push(0xd800);
        let mut input=units.clone();input.extend(r"\probe.exe".encode_utf16());
        units.push(0);let target=PathBuf::from(OsString::from_wide(&input));
        assert_eq!(for_verified_file(&target).unwrap(),Some(units));
    }
}
