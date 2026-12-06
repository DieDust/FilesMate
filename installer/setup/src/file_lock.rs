use std::{
    fs::{File, OpenOptions},
    io::{BufReader, Seek},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
};

use anyhow::{Context, Result, ensure};
use windows::{
    Win32::{
        Foundation::{GENERIC_READ, GENERIC_WRITE, HANDLE},
        Security::{
            DACL_SECURITY_INFORMATION, EqualSid, GetFileSecurityW, GetSecurityDescriptorControl,
            GetSecurityDescriptorOwner, OWNER_SECURITY_INFORMATION,
            PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SE_DACL_PROTECTED,
            SetFileSecurityW, UNPROTECTED_DACL_SECURITY_INFORMATION,
        },
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, DELETE, FILE_FLAG_OPEN_REPARSE_POINT, FILE_RENAME_INFO,
            FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FileRenameInfoEx,
            GetFileInformationByHandle, MoveFileW, SetFileInformationByHandle,
        },
    },
    core::PCWSTR,
};

use crate::{
    ownership::{no_reparse, sha_stream},
    platform::wide,
};

pub(crate) fn executable(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
}

pub(crate) struct Executable(File);

impl Executable {
    pub(crate) fn open(path: &Path, sha256: &str) -> Result<Self> {
        no_reparse(path)?;
        let mut handle = OpenOptions::new()
            .access_mode(GENERIC_READ.0 | GENERIC_WRITE.0 | DELETE.0)
            .share_mode(FILE_SHARE_DELETE.0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(path)
            .with_context(|| {
                format!(
                    "Close the running executable or release its file handle: {}",
                    path.display()
                )
            })?;
        let attributes = info(&handle)?;
        ensure!(
            attributes.dwFileAttributes & 0x400 == 0,
            "The executable is a reparse point"
        );
        ensure!(
            sha_stream(BufReader::new(&mut handle))?.eq_ignore_ascii_case(sha256),
            "Executable content changed before setup obtained its handle: {}",
            path.display()
        );
        handle.rewind()?;
        Ok(Self(handle))
    }

    pub(crate) fn move_new(&self, source: &Path, destination: &Path) -> Result<()> {
        no_reparse(source)?;
        no_reparse(destination)?;
        let named = OpenOptions::new()
            .access_mode(0)
            .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0 | FILE_SHARE_DELETE.0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(source)?;
        let actual = info(&named)?;
        let expected = info(&self.0)?;
        ensure!(
            actual.dwFileAttributes & 0x400 == 0
                && actual.dwVolumeSerialNumber == expected.dwVolumeSerialNumber
                && actual.nFileIndexLow == expected.nFileIndexLow
                && actual.nFileIndexHigh == expected.nFileIndexHigh,
            "The named executable changed while setup held its original handle"
        );
        let name = wide(destination.as_os_str());
        // FILE_RENAME_INFO contains a variable-length UTF-16 name. Align the allocation
        // for the embedded HANDLE and leave its flags clear to prohibit replacement.
        let offset = std::mem::offset_of!(FILE_RENAME_INFO, FileName);
        let name_bytes = name.len() * 2;
        let mut buffer = vec![0u64; (offset + name_bytes).div_ceil(8)];
        unsafe {
            let header = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
            (*header).FileNameLength = (name_bytes - 2).try_into()?;
            std::ptr::copy_nonoverlapping(
                name.as_ptr(),
                buffer.as_mut_ptr().cast::<u8>().add(offset).cast(),
                name.len(),
            );
            SetFileInformationByHandle(
                HANDLE(self.0.as_raw_handle()),
                FileRenameInfoEx,
                buffer.as_ptr().cast(),
                (offset + name_bytes).try_into()?,
            )
        }
        .with_context(|| {
            format!(
                "Moving locked executable {} to {}",
                source.display(),
                destination.display()
            )
        })
    }
}

fn info(file: &File) -> Result<BY_HANDLE_FILE_INFORMATION> {
    let mut details = BY_HANDLE_FILE_INFORMATION::default();
    unsafe {
        GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut details)?;
    }
    Ok(details)
}

pub(crate) fn move_new(source: &Path, destination: &Path) -> Result<()> {
    no_reparse(source)?;
    no_reparse(destination)?;
    let from = wide(source.as_os_str());
    let to = wide(destination.as_os_str());
    unsafe { MoveFileW(PCWSTR(from.as_ptr()), PCWSTR(to.as_ptr())) }
        .with_context(|| format!("Moving {} to {}", source.display(), destination.display()))
}

pub(crate) fn copy_security(source: &Path, destination: &Path) -> Result<()> {
    no_reparse(source)?;
    no_reparse(destination)?;
    let source = wide(source.as_os_str());
    let destination = wide(destination.as_os_str());
    let mut original = security_descriptor(
        &source,
        DACL_SECURITY_INFORMATION.0 | OWNER_SECURITY_INFORMATION.0,
    )?;
    let mut candidate = security_descriptor(&destination, OWNER_SECURITY_INFORMATION.0)?;
    let old = PSECURITY_DESCRIPTOR(original.as_mut_ptr().cast());
    let new = PSECURITY_DESCRIPTOR(candidate.as_mut_ptr().cast());
    unsafe {
        let (mut original_owner, mut candidate_owner) = (PSID::default(), PSID::default());
        let mut defaulted = Default::default();
        GetSecurityDescriptorOwner(old, &mut original_owner, &mut defaulted)?;
        GetSecurityDescriptorOwner(new, &mut candidate_owner, &mut defaulted)?;
        let (mut control, mut revision) = (0, 0);
        GetSecurityDescriptorControl(old, &mut control, &mut revision)?;
        let inheritance = if control & SE_DACL_PROTECTED.0 != 0 {
            PROTECTED_DACL_SECURITY_INFORMATION
        } else {
            UNPROTECTED_DACL_SECURITY_INFORMATION
        };
        let mut flags = DACL_SECURITY_INFORMATION | inheritance;
        // A new file usually has the same owner. Setting owner unnecessarily
        // asks Windows for additional rights even though nothing would change.
        if EqualSid(original_owner, candidate_owner).is_err() {
            flags |= OWNER_SECURITY_INFORMATION;
        }
        SetFileSecurityW(PCWSTR(destination.as_ptr()), flags, old)
            .ok()
            .context("Applying the previous file's access control list")?;
    }
    Ok(())
}

fn security_descriptor(path: &[u16], fields: u32) -> Result<Vec<u64>> {
    let mut size = 0;
    unsafe {
        let _ = GetFileSecurityW(PCWSTR(path.as_ptr()), fields, None, 0, &mut size);
        ensure!(
            size != 0,
            "Could not read the owned file's security descriptor"
        );
        let mut bytes = vec![0u64; (size as usize).div_ceil(8)];
        GetFileSecurityW(
            PCWSTR(path.as_ptr()),
            fields,
            Some(PSECURITY_DESCRIPTOR(bytes.as_mut_ptr().cast())),
            size,
            &mut size,
        )
        .ok()?;
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn carries_permissions_and_moves_a_locked_executable() -> Result<()> {
        let root = tempfile::tempdir()?;
        let source = root.path().join("filesmate-rust.exe");
        fs::write(&source, b"A file owned by this setup test")?;
        let nested = root.path().join("work");
        fs::create_dir(&nested)?;
        let replacement = nested.join("replacement");
        fs::write(&replacement, b"A verified replacement file")?;
        copy_security(&source, &replacement).context("Copying permissions onto the replacement")?;
        let original_digest = crate::ownership::sha_bytes(b"A file owned by this setup test");
        let original = Executable::open(&source, &original_digest)?;
        let backup = nested.join("old");
        original.move_new(&source, &backup)?;
        original.move_new(&backup, &source)?;
        Ok(())
    }
}
