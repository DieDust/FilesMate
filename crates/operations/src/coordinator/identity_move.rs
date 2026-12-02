//! An ordinary same-volume move relocates one existing NTFS object. Its inverse
//! restores that same object, including edits made at the new location.
use super::*;
use std::ffi::OsStr;

pub(super) fn plan(
    source: &LocatedFile,
    target: &LocatedFile,
    source_path: &Path,
    target_path: &Path,
    name: &OsStr,
) -> io::Result<Option<PathBuf>> {
    if source.id.volume != target.id.volume
        || !platform::source_snapshot::local_fixed_path(source_path)
        || !platform::source_snapshot::local_fixed_path(target_path)
    {
        return Ok(None);
    }
    let Some(name) = name.to_str() else {
        return Ok(None);
    };
    let destination = target.path.join(name);
    if !matches!(fs::symlink_metadata(&destination), Err(e) if e.kind() == io::ErrorKind::NotFound)
    {
        return Ok(None);
    }
    let (Ok(from), Ok(to)) = (
        platform::ntfs::volume(source_path),
        platform::ntfs::volume(target_path),
    ) else {
        return Ok(None);
    };
    if from.serial != source.id.volume
        || !from.filesystem.eq_ignore_ascii_case("NTFS")
        || !from.guid.eq_ignore_ascii_case(&to.guid)
    {
        return Ok(None);
    }
    validate_name(name)?;
    Ok(Some(destination))
}

fn handle_at(file: &File, expected: &Path) -> bool {
    platform::path_of_handle(file).is_ok_and(|path| path_key(&path) == path_key(expected))
}

impl Coordinator {
    pub(super) fn move_by_identity(
        &mut self,
        request: &FileRequest,
        source: &LocatedFile,
        destination: PathBuf,
        cancel: &Cancel,
        progress: &mut impl FnMut(OperationProgress),
        transaction: &mut Transaction,
    ) -> io::Result<(Option<LocatedFile>, bool, ItemState)> {
        let parent = platform::locate(
            source
                .path
                .parent()
                .ok_or_else(|| error("source parent missing"))?,
        )?;
        let file = LocatedFile {
            id: source.id,
            path: destination,
        };
        let inverse = Inverse::MoveBackIdentity {
            file: file.clone(),
            original: source.path.clone(),
            parent,
        };
        self.metadata_budget(transaction, inverse.metadata_len()?)?;
        progress(OperationProgress {
            operation: request.captured.id,
            completed_bytes: 0,
            total_bytes: 0,
            phase: "destination-bound".into(),
            detail: Some(OperationProgressDetail::Destination {
                path: file.path.clone(),
            }),
        });
        let lease = self.rename_identity(source, &file.path, cancel, "before_rename")?;
        transaction.inverse.push(inverse);
        self.confirm_identity_rename(&lease, &file.path)?;
        transaction.relocations.push(history::HistoryRelocation {
            source: source.clone(),
            destination: file.clone(),
        });
        Ok((Some(file), true, ItemState::Complete))
    }

    pub(super) fn rename_identity(
        &mut self,
        source: &LocatedFile,
        destination: &Path,
        cancel: &Cancel,
        event: &str,
    ) -> io::Result<File> {
        check(cancel)?;
        let lease = mutations::batch_lease(&source.path)?;
        let (id, attributes) = platform::identity_and_attributes(&lease)?;
        if id != source.id
            || attributes & (0x400 | 0x4000 | 0x40) != 0
            || !handle_at(&lease, &source.path)
        {
            return Err(error(
                "captured rename source changed or requires special handling",
            ));
        }
        check(cancel)?;
        self.log(serde_json::json!({"event":event,"source":source,"destination":destination}))?;
        if let Err(error) = mutations::rename_leased(&lease, destination) {
            if !handle_at(&lease, &source.path) {
                self.uncertain = true;
            }
            return Err(error);
        }
        Ok(lease)
    }

    pub(super) fn confirm_identity_rename(
        &mut self,
        lease: &File,
        destination: &Path,
    ) -> io::Result<()> {
        if !handle_at(lease, destination) {
            self.uncertain = true;
            return Err(error(
                "rename destination could not be verified; inspect journal, no retry",
            ));
        }
        Ok(())
    }
}
