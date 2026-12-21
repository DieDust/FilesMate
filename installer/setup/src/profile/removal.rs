//! Optional local profile removal. Only a verified, exact profile is eligible.
//! Stage after all reversible uninstall steps, on the same volume.
use super::*;
use crate::file_lock::move_new;
use std::os::windows::fs::MetadataExt;

pub(crate) struct Removal {
    expected: Binding,
    parent: PathBuf,
    location: tempfile::TempDir,
}

fn verify_tree(root: &Path) -> Result<()> {
    no_reparse(root)?;
    let mut pending = vec![root.to_owned()];
    while let Some(dir) = pending.pop() {
        no_reparse(&dir)?;
        for entry in fs::read_dir(dir)? {
            let child = entry?.path();
            let metadata = fs::symlink_metadata(&child)?;
            ensure!(
                metadata.file_attributes() & 0x400 == 0,
                "Linked profile item"
            );
            if metadata.is_dir() {
                pending.push(child);
            } else {
                ensure!(metadata.is_file(), "Unexpected profile item");
            }
        }
    }
    Ok(())
}

impl Removal {
    pub(crate) fn prepare(install: &Install, channel: Channel) -> Result<Option<Self>> {
        let root = &install.profile;
        no_reparse(root)?;
        if !present(root)? {
            return Ok(None);
        }
        let expected = read(install, channel)?;
        if let Some(raw) = &expected.0 {
            let record: Record = serde_json::from_slice(raw)?;
            ensure!(
                same_path(&full_path(&record.install_root)?, &install.target),
                "Different installation"
            );
        }
        let parent = root.parent().context("Missing profile parent")?.to_owned();
        ensure!(
            root.file_name() == Some(std::ffi::OsStr::new("Profile")),
            "Unexpected profile directory"
        );
        let _guard = guard_store(root)?;
        verify_tree(root)?;
        let location = tempfile::Builder::new()
            .prefix(".FilesMate-Remove-")
            .tempdir_in(&parent)?;
        Ok(Some(Self {
            expected,
            parent,
            location,
        }))
    }

    pub(crate) fn stage(&self, install: &Install, channel: Channel) -> Result<()> {
        ensure!(
            read(install, channel)? == self.expected,
            "Profile changed during removal"
        );
        ensure!(
            install.profile == self.parent.join("Profile"),
            "Profile path changed"
        );
        verify_tree(&install.profile)?;
        drop(guard_store(&install.profile)?);
        // The move is the last step of the reversible operation. It cannot
        // replace an existing directory or follow a profile junction.
        move_new(&install.profile, &self.location.path().join("Profile"))
    }

    pub(crate) fn finish(self) -> Result<()> {
        // Keep the staged directory on verification failure. Do not let a
        // destructor remove a path that no longer belongs to this operation.
        let staging = self.location.keep();
        let profile = staging.join("Profile");
        ensure!(
            staging.parent() == Some(self.parent.as_path()),
            "Invalid cleanup root"
        );
        no_reparse(&staging)?;
        ensure!(
            fs::canonicalize(&profile)?
                == fs::canonicalize(&self.parent)?
                    .join(staging.file_name().context("Missing staged path")?)
                    .join("Profile"),
            "Cleanup target changed"
        );
        verify_tree(&profile)?;
        if let Some(raw) = self.expected.0 {
            ensure!(
                read_limited(&profile.join(BINDING), LIMIT)? == raw,
                "Profile owner changed"
            );
        } else {
            ensure!(fs::read_dir(&profile)?.next().is_none(), "Unowned data");
        }
        fs::remove_dir_all(&profile)?;
        fs::remove_dir(staging)?;
        // The product's parent may include unrelated data. Only remove it if empty.
        let _ = fs::remove_dir(self.parent);
        Ok(())
    }
}
