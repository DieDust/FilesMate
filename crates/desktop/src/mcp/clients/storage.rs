use super::{Problem, Result, detect};
use std::{
    fs,
    io::{ErrorKind, Read, Write},
    os::windows::fs::MetadataExt,
    path::Path,
};
use windows::{
    Win32::Storage::FileSystem::{REPLACE_FILE_FLAGS, ReplaceFileW},
    core::{HSTRING, PCWSTR},
};

// Never follow an unexpected junction from an integration directory to another profile.
pub(crate) fn check(path: &Path) -> Result<()> {
    if !detect::local(path) {
        return Err(Problem::Location);
    }
    for part in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
        match fs::symlink_metadata(part) {
            Ok(m) if m.file_attributes() & 0x400 != 0 => return Err(Problem::Location),
            Ok(_) => (),
            Err(e) if e.kind() == ErrorKind::NotFound => break,
            Err(_) => return Err(Problem::Access),
        }
    }
    Ok(())
}

pub(in crate::mcp) fn read(path: &Path) -> Result<Option<String>> {
    check(path)?;
    let f = match fs::File::open(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        r => r.map_err(|_| Problem::Access)?,
    };
    let mut buf = Vec::new();
    const MAX: u64 = 16 * 1024 * 1024;
    f.take(MAX + 1)
        .read_to_end(&mut buf)
        .map_err(|_| Problem::Access)?;
    if buf.len() > MAX as usize {
        return Err(Problem::Invalid);
    }
    Ok(Some(String::from_utf8(buf).map_err(|_| Problem::Invalid)?))
}

pub(in crate::mcp) fn swap(path: &Path, before: Option<&str>, after: Option<&str>) -> Result<()> {
    if before == after {
        return Ok(());
    }
    check(path)?;
    let parent = path.parent().ok_or(Problem::Location)?;
    let Some(contents) = after else {
        if read(path)?.as_deref() != before {
            return Err(Problem::Changed);
        }
        return fs::remove_file(path).map_err(|_| Problem::Access);
    };
    fs::create_dir_all(parent).map_err(|_| Problem::Access)?;
    check(path)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent).map_err(|_| Problem::Access)?;
    tmp.write_all(contents.as_bytes())
        .and_then(|_| tmp.as_file().sync_all())
        .map_err(|_| Problem::Access)?;
    if read(path)?.as_deref() != before {
        return Err(Problem::Changed);
    }
    if before.is_none() {
        tmp.persist_noclobber(path).map_err(|_| Problem::Access)?;
    } else {
        // ReplaceFile keeps the existing file's access control, unlike renaming over it.
        let staged = tmp.into_temp_path();
        let dest = HSTRING::from(path.as_os_str());
        let source = HSTRING::from(staged.as_os_str());
        // SAFETY: both NUL-terminated buffers live through the call. No backup or callbacks.
        unsafe {
            ReplaceFileW(
                &dest,
                &source,
                PCWSTR::null(),
                REPLACE_FILE_FLAGS(0),
                None,
                None,
            )
        }
        .map_err(|_| Problem::Access)?;
    }
    Ok(())
}
