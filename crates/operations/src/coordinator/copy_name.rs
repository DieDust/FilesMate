//! The copy transaction owns publication. This module only chooses candidates.
use std::{
    ffi::{OsStr, OsString},
    fs, io,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

pub(super) struct Destination {
    pub(super) path: PathBuf,
    pub(super) suffix: Option<u16>,
    pub(super) replace_after_copy: Option<(super::LocatedFile, Vec<super::Stamp>)>,
}

impl Destination {
    pub(super) fn fixed(path: PathBuf) -> Self { Self { path, suffix: None, replace_after_copy: None } }
}

fn split(name: &OsStr, directory: bool) -> (&OsStr, &OsStr) {
    if directory { return (name, OsStr::new("")); }
    if let Some(name) = name.to_str() {
        let lower = name.to_ascii_lowercase();
        if let Some(ext) = [".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst", ".tar.lzma"]
            .into_iter().find(|ext| lower.ends_with(ext) && name.len() > ext.len())
        {
            let boundary = name.len() - ext.len();
            return (OsStr::new(&name[..boundary]), OsStr::new(&name[boundary..]));
        }
    }
    let path = Path::new(name);
    (path.file_stem().unwrap_or(name), path.extension().unwrap_or_default())
}

pub(super) fn numbered(
    parent: &Path, name: &OsStr, directory: bool, start: u16, cancel: &fm_contracts::Cancel,
) -> io::Result<Destination> {
    let (stem, extension) = split(name, directory);
    let stem: Vec<u16> = stem.encode_wide().collect();
    let compound = extension.as_encoded_bytes().starts_with(b".");
    for suffix in start..10_000 {
        super::check(cancel)?;
        let number = format!(" ({suffix})");
        let fixed = number.len() + extension.encode_wide().count() + usize::from(!extension.is_empty() && !compound);
        let room = 255usize.checked_sub(fixed).filter(|room| *room > 0)
            .ok_or_else(|| super::error("filename extension leaves no room for a numbered copy"))?;
        let mut end = stem.len().min(room);
        if end < stem.len() && end > 0 && (0xd800..=0xdbff).contains(&stem[end - 1]) { end -= 1; }
        let mut candidate = OsString::from_wide(&stem[..end]);
        candidate.push(number);
        if !extension.is_empty() {
            if !compound { candidate.push("."); }
            candidate.push(extension);
        }
        let path = parent.join(candidate);
        match fs::symlink_metadata(&path) {
            Ok(_) => (),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Destination { path, suffix: Some(suffix), replace_after_copy: None }),
            Err(e) => return Err(e),
        }
    }
    Err(super::error("keep-both name budget exhausted"))
}
