use super::*;

impl Coordinator {
    pub(super) fn create_clipboard_file(
        &mut self,
        intent: &OperationIntent,
        name: &str,
        bytes: &[u8],
        cancel: &Cancel,
        tx: &mut Transaction,
    ) -> io::Result<(Option<LocatedFile>, bool, ItemState)> {
        validate_name(name)?;
        let parent = &intent.target.path;
        let _target = self.target(&intent.target)?;
        self.require_space(parent, bytes.len() as u64, 1)?;
        self.budget(bytes.len() as u64 + tx.retained)?;
        self.metadata_budget(tx, 1024)?;
        check(cancel)?;
        let stage = unique(parent, "stage", intent.id);
        let staged = self.prepare_template_stage(&stage, false, |file| write_content(file, bytes, cancel))?;
        let publication = (|| {
            let stamp = manifest(&staged, cancel)?;
            self.metadata_budget(tx, metadata_bytes(&stamp)?)?;
            for suffix in 0..10_000 {
                check(cancel)?;
                let path = parent.join(clipboard_name(name, suffix));
                if occupied(&path)? {
                    continue;
                }
                platform::verify(&intent.target)?;
                if !same_tree(&stamp, &manifest(&staged, cancel)?, true) {
                    return Err(error("new file stage changed before publication"));
                }
                self.log(serde_json::json!({"event":"before_create_clipboard",
                    "operation":intent.id,"stage":staged,"destination":path}))?;
                match platform::publish_no_replace(&stage, &path) {
                    Ok(()) => return Ok((stamp, path)),
                    // A different writer may claim this name after the check.
                    // MoveFileW still refuses to replace it.
                    Err(_) if occupied(&path).unwrap_or(false) => continue,
                    Err(e) => return Err(e),
                }
            }
            Err(error("clipboard file name budget exhausted"))
        })();
        let (stamp, path) = match publication {
            Ok(value) => value,
            Err(e) => {
                self.cleanup_template_stage(&staged)?;
                return Err(e);
            }
        };
        let file = LocatedFile { id: staged.id, path };
        tx.inverse.push(Inverse::Remove {
            stamp: relocate_manifest(&stamp, &file),
            file: file.clone(),
        });
        Ok((Some(file), false, ItemState::Complete))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn create_template(
        &mut self,
        request: &FileRequest,
        item: usize,
        name: &str,
        format: &NewFileFormat,
        cancel: &Cancel,
        progress: &mut impl FnMut(OperationProgress),
        conflict: &mut impl FnMut(FileConflict) -> ConflictChoice,
        tx: &mut Transaction,
    ) -> io::Result<(Option<LocatedFile>, bool, ItemState)> {
        if !request.captured.sources.is_empty() {
            return Err(error("template creation must not capture source files"));
        }
        validate_name(name)?;
        if !format.matches_extension(name) {
            return Err(error("file extension does not match the selected template"));
        }
        let intent = &request.captured;
        let _target = self.target(&intent.target)?;
        let bytes = crate::new_file_templates::content(format);
        self.require_space(&intent.target.path, bytes.len() as u64, 1)?;
        self.budget(bytes.len() as u64 + tx.retained)?;
        self.metadata_budget(tx, 1024)?;
        check(cancel)?;
        let stage = unique(&intent.target.path, "stage", intent.id);
        let staged = self.prepare_template_stage(&stage, *format == NewFileFormat::Folder, |file| {
            write_content(file, &bytes, cancel)
        })?;
        let preparation = (|| {
            let stamp = manifest(&staged, cancel)?;
            let metadata = metadata_bytes(&stamp)?;
            self.metadata_budget(tx, metadata)?;
            progress(OperationProgress {
                operation: intent.id,
                detail: Some(OperationProgressDetail::Bytes { completed: bytes.len() as u64, total: Some(bytes.len() as u64) }),
                completed_bytes: bytes.len() as u64,
                total_bytes: bytes.len() as u64,
                phase: "template staged".into(),
            });
            check(cancel)?;
            // Reuse all four conflict decisions and their guarded replacement receipt.
            let path = self.destination(
                request,
                item,
                &staged,
                name.as_ref(),
                &stamp,
                bytes.len() as u64,
                metadata,
                cancel,
                conflict,
                tx,
            )?;
            Ok::<_, io::Error>((stamp, path))
        })();
        let (stamp, path) = match preparation {
            Ok(value) => value,
            Err(e) => {
                self.cleanup_template_stage(&staged)?;
                return Err(e);
            }
        };
        let Some(copy_name::Destination { path, .. }) = path else {
            self.cleanup_template_stage(&staged)?;
            return Ok((None, false, ItemState::Skipped));
        };
        let publication = (|| {
            progress(OperationProgress {
                operation: intent.id,
                detail: Some(OperationProgressDetail::Bytes { completed: bytes.len() as u64, total: Some(bytes.len() as u64) }),
                completed_bytes: bytes.len() as u64,
                total_bytes: bytes.len() as u64,
                phase: "template ready".into(),
            });
            check(cancel)?;
            platform::verify(&intent.target)?;
            if !same_tree(&stamp, &manifest(&staged, cancel)?, true) {
                return Err(error("template stage changed before publication"));
            }
            self.log(serde_json::json!({"event":"before_create_template",
                "operation":intent.id,"stage":staged,"destination":path,"format":format}))?;
            platform::publish_no_replace(&stage, &path)
        })();
        if let Err(e) = publication {
            self.cleanup_template_stage(&staged)?;
            return Err(e);
        }
        let file = LocatedFile {
            id: staged.id,
            path,
        };
        // Keep the existing inverse/history/changed-locations pipeline intact.
        tx.inverse.push(Inverse::Remove {
            stamp: relocate_manifest(&stamp, &file),
            file: file.clone(),
        });
        Ok((Some(file), false, ItemState::Complete))
    }

    fn cleanup_template_stage(&mut self, staged: &LocatedFile) -> io::Result<()> {
        self.cleanup_stage(staged).map_err(|e| {
            self.uncertain = true;
            error(format!(
                "template stage cleanup failed; inspect journal before retry: {e}"
            ))
        })
    }

    fn prepare_template_stage(
        &mut self,
        path: &Path,
        directory: bool,
        write: impl FnOnce(&mut File) -> io::Result<()>,
    ) -> io::Result<LocatedFile> {
        let mut file = if directory {
            fs::create_dir(path)?;
            None
        } else {
            Some(platform::staging(path)?)
        };
        let located = match platform::locate(path) {
            Ok(located) => located,
            Err(e) => {
                // Without identity, never delete an object by a guessed path.
                self.uncertain = true;
                return Err(error(format!("cannot identify new template stage: {e}")));
            }
        };
        let result = file.as_mut().map_or(Ok(()), write);
        drop(file);
        if let Err(e) = result {
            self.cleanup_template_stage(&located)?;
            return Err(e);
        }
        Ok(located)
    }
}

fn write_content(file: &mut File, bytes: &[u8], cancel: &Cancel) -> io::Result<()> {
    for chunk in bytes.chunks(64 * 1024) {
        check(cancel)?;
        file.write_all(chunk)?;
    }
    file.sync_all()
}

fn occupied(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn clipboard_name(name: &str, number: usize) -> String {
    if number == 0 {
        return name.to_owned();
    }
    let (stem, extension) = name.rsplit_once('.').unwrap_or((name, ""));
    let tail = if extension.is_empty() { format!(" ({number})") } else { format!(" ({number}).{extension}") };
    let mut remaining = 255usize.saturating_sub(tail.encode_utf16().count());
    let stem: String = stem.chars().take_while(|ch| {
        let Some(left) = remaining.checked_sub(ch.len_utf16()) else { return false; };
        remaining = left;
        true
    }).collect();
    format!("{stem}{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_template_write_is_cleaned_without_publishing() {
        let root = std::env::temp_dir().join(format!(
            "fm-template-write-failure-{}-{}",
            std::process::id(),
            IDS.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        let mut coordinator =
            Coordinator::new(vec![root.clone()], &root.join("journal.jsonl")).unwrap();
        let stage = unique(&root, "stage", 1);
        let result = coordinator.prepare_template_stage(&stage, false, |file| {
            file.write_all(b"partial payload")?;
            Err(io::Error::other("injected disk write failure"))
        });
        assert!(result.is_err());
        assert!(!stage.exists());
        assert!(!coordinator.uncertain);
        assert_eq!(coordinator.undo_depth(), 0);
        drop(coordinator);
        assert_eq!(root.parent(), Some(std::env::temp_dir().as_path()));
        fs::remove_dir_all(root).unwrap();
    }
}
