//! Repair a retained desktop profile only as part of a verified installation.
//! The desktop itself must still refuse to share profiles across installations.
use std::{
    fmt,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::windows::fs::OpenOptionsExt,
    path::{Component, Path, PathBuf, Prefix},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use windows::{Win32::Storage::FileSystem::GetDriveTypeW, core::PCWSTR};

use crate::{
    ownership::{
        Channel, Install, LEGACY_MAIN, MAIN, MARKER, UNINSTALLER, full_path, no_reparse,
        read_limited, require_hash, same_path,
    },
    platform::{persist_bytes, require_stopped, wide},
};

// Matches crates/settings/src/profile_paths.rs. This is distinct from the
// installer's schema-2 marker in the program directory.
const BINDING: &str = ".filesmate-test-profile-owner.json";
const LIMIT: u64 = 16 * 1024;

mod removal;
pub(crate) use removal::Removal;

#[cfg(test)]
mod tests;

#[derive(Serialize, Deserialize)]
struct Record {
    schema: u32,
    product_id: String,
    version: String,
    manifest_sha256: String,
    install_root: PathBuf,
}

#[derive(Debug)]
pub(crate) struct Problem(Option<PathBuf>);

impl Problem {
    pub(crate) fn path(&self) -> String {
        self.0
            .as_deref()
            .map_or_else(String::new, |p| p.display().to_string())
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Some(path) => write!(
                f,
                "Cannot release the FilesMate profile bound to {}",
                path.display()
            ),
            None => f.write_str("Could not verify the FilesMate profile. Keep the existing data."),
        }
    }
}

#[derive(Debug, PartialEq)]
pub(crate) struct Binding(Option<Vec<u8>>);

fn present(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

fn require_removed(old: &Path) -> Result<()> {
    // A disconnected share or removable drive is not evidence of uninstall.
    let Some(Component::Prefix(prefix)) = old.components().next() else {
        anyhow::bail!("Missing volume");
    };
    ensure!(
        matches!(prefix.kind(), Prefix::Disk(_)),
        "Expected a local drive"
    );
    let root = old.ancestors().last().unwrap();
    let volume = wide(root.as_os_str());
    const DRIVE_FIXED: u32 = 3;
    ensure!(
        unsafe { GetDriveTypeW(PCWSTR(volume.as_ptr())) } == DRIVE_FIXED
            && fs::metadata(root)?.is_dir(),
        "Cannot verify the original volume"
    );
    no_reparse(old)?;
    for name in [MARKER, MAIN, LEGACY_MAIN, UNINSTALLER] {
        ensure!(
            !present(&old.join(name))?,
            "Original installation still exists"
        );
    }
    require_stopped(&[old.join(MAIN), old.join(LEGACY_MAIN)])
}

fn read(install: &Install, channel: Channel) -> Result<Binding> {
    let path = install.profile.join(BINDING);
    no_reparse(&path)?;
    if !present(&path)? {
        ensure!(
            !present(&install.profile)? || fs::read_dir(&install.profile)?.next().is_none(),
            "Profile contains unowned files"
        );
        return Ok(Binding(None));
    }
    let bytes = read_limited(&path, LIMIT)?;
    let record: Record = serde_json::from_slice(&bytes)?;
    ensure!(
        record.schema == 1 && record.product_id == channel.id && !record.version.trim().is_empty(),
        "Profile identity mismatch"
    );
    require_hash(&record.manifest_sha256)?;
    let old = full_path(&record.install_root)?;
    ensure!(
        old.parent().is_some(),
        "Invalid former installation directory"
    );
    if !same_path(&old, &install.target) {
        require_removed(&old).context(Problem(Some(old)))?;
    }
    Ok(Binding(Some(bytes)))
}

pub(crate) fn inspect(install: &Install, channel: Channel) -> Result<Binding> {
    read(install, channel).map_err(|e| {
        if e.is::<Problem>() {
            e
        } else {
            e.context(Problem(None))
        }
    })
}

// Some old releases left their retired index helper behind. Accept only that
// one regular file at a retained profile's exact previous location. It is not
// part of the incoming manifest and must never be claimed, loaded or replaced.
pub(crate) fn retired_helper_only(install: &Install, channel: Channel) -> Result<bool> {
    let Some(raw) = read(install, channel)?.0 else { return Ok(false) };
    let record: Record = serde_json::from_slice(&raw)?;
    if !same_path(&full_path(&record.install_root)?, &install.target) {
        return Ok(false);
    }
    let mut entries = fs::read_dir(&install.target)?;
    let Some(entry) = entries.next().transpose()? else { return Ok(false) };
    if entries.next().transpose()?.is_some()
        || !entry.file_name().eq_ignore_ascii_case("filesmate-index-worker.exe")
    {
        return Ok(false);
    }
    no_reparse(&entry.path())?;
    Ok(entry.file_type()?.is_file())
}

// The desktop holds this file exclusively for the lifetime of an open store.
// Do not create a missing lock file or alter any settings.
fn guard_store(profile: &Path) -> Result<Option<File>> {
    let path = profile.join("settings-v1/owner.lock");
    no_reparse(&path)?;
    if !present(&path)? {
        return Ok(None);
    }
    Ok(Some(
        OpenOptions::new().read(true).share_mode(0).open(path)?,
    ))
}

impl Binding {
    pub(crate) fn commit(self, install: &Install, channel: Channel) -> Result<()> {
        self.apply(install, channel).context(Problem(None))
    }

    fn apply(self, install: &Install, channel: Channel) -> Result<()> {
        // Desktop compares the canonical path including the Windows prefix.
        let install_root = fs::canonicalize(&install.target)?;
        if let Some(raw) = &self.0 {
            let record: Record = serde_json::from_slice(raw)?;
            if same_path(&record.install_root, &install_root) {
                ensure!(
                    read(install, channel)? == self,
                    "Profile changed during setup"
                );
                return Ok(());
            }
        }
        let _store = guard_store(&install.profile)?;
        let (owner, _) = install.read_owner(channel)?;
        let record = Record {
            schema: 1,
            product_id: owner.product_id,
            version: owner.version,
            manifest_sha256: owner.manifest_sha256,
            install_root,
        };
        let bytes = serde_json::to_vec(&record)?;
        ensure!(bytes.len() as u64 <= LIMIT, "Profile record is too large");
        let path = install.profile.join(BINDING);
        ensure!(
            read(install, channel)? == self,
            "Profile changed during setup"
        );
        if self.0.is_none() {
            // An upgrade can write its receipt before the first desktop launch.
            // Never let that create a non-empty, unowned profile.
            fs::create_dir_all(&install.profile)?;
            no_reparse(&install.profile)?;
            let mut file = tempfile::NamedTempFile::new_in(&install.profile)?;
            file.write_all(&bytes)?;
            file.as_file().sync_all()?;
            file.persist_noclobber(path)?;
        } else {
            persist_bytes(&path, &bytes)?;
        }
        Ok(())
    }
}
