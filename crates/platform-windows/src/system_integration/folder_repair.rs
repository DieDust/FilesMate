//! Opt-in repair after an external uninstall. No startup hooks or elevated writes.
//! Reuse the exact registration schema, even if the original install is gone.
use super::super::{
    SERIAL,
    toggle_native::{CurrentUser, FolderRegistrationLock, notify_folder_associations},
};
use super::*;
#[cfg(not(test))]
use crate::shell_commands::features::known_locations::Folder;
use std::{fs::File, io::Write, path::PathBuf, time::SystemTime};

#[derive(Debug, PartialEq, Eq)]
struct Change {
    key: String,
    name: String,
    current: Raw,
    previous: Option<Raw>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Repair {
    changes: Vec<Change>,
    receipt: bool,
    explore: Option<ExploreKeys>,
    context: Context,
}

#[derive(Debug, Default, PartialEq, Eq, Clone)]
struct Context {
    recycle: bool,
    installing: bool,
    // Set only by FilesMate's settings / uninstall entry point, never by command line.
    current: Option<String>,
}

#[derive(Debug)]
pub enum Failure {
    Review,
    Backup,
    Write(PathBuf),
}

impl Repair {
    pub fn has_receipt(&self) -> bool {
        self.receipt
    }

    pub fn inspect() -> Result<Option<Self>, Failure> {
        Self::inspect_target(false)
    }

    pub fn inspect_target(recycle: bool) -> Result<Option<Self>, Failure> {
        let _guard = SERIAL.lock().map_err(|_| Failure::Review)?;
        let _lock = FolderRegistrationLock::acquire().map_err(|_| Failure::Review)?;
        scan(
            &mut CurrentUser,
            &Context {
                recycle,
                current: None,
                installing: false,
            },
        )
        .map_err(|_| Failure::Review)
    }

    /// The prompt runs outside both locks. Do not apply a stale approval.
    pub fn apply(self) -> Result<PathBuf, Failure> {
        let _guard = SERIAL.lock().map_err(|_| Failure::Review)?;
        let _lock = FolderRegistrationLock::acquire().map_err(|_| Failure::Review)?;
        let result = self.apply_locked(&mut CurrentUser);
        if !matches!(result, Err(Failure::Review | Failure::Backup)) {
            notify_folder_associations();
        }
        result
    }

    fn apply_locked(&self, b: &mut impl Backend) -> Result<PathBuf, Failure> {
        self.commit(b, || {
            #[cfg(not(test))]
            let dir = Folder::LocalAppData
                .resolve()
                .map_err(|_| Failure::Backup)?;
            #[cfg(test)]
            let dir = std::env::temp_dir();
            self.backup(&dir).map_err(|_| Failure::Backup)
        })
    }

    #[cfg(test)]
    pub(crate) fn test_commit(&self, b: &mut impl Backend, dir: &Path) -> Result<PathBuf, Failure> {
        self.commit(b, || self.backup(dir).map_err(|_| Failure::Backup))
    }

    fn backup(&self, dir: &Path) -> std::io::Result<PathBuf> {
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default();
        let path = dir.join(format!(
            "FilesMate-FolderRepair-{}-{}.json",
            stamp.as_nanos(),
            std::process::id()
        ));
        let mut file = File::create_new(&path)?;
        let values: Vec<_> = self
            .changes
            .iter()
            .map(|e| {
                serde_json::json!({
                    "key": e.key, "name": e.name, "type": e.current.kind, "bytes": e.current.bytes,
                })
            })
            .collect();
        serde_json::to_writer(
            &mut file,
            &serde_json::json!({"root":"HKCU","values":values}),
        )?;
        file.flush()?;
        file.sync_all()?;
        Ok(path)
    }

    fn commit(
        &self,
        b: &mut impl Backend,
        backup: impl FnOnce() -> Result<PathBuf, Failure>,
    ) -> Result<PathBuf, Failure> {
        if self.changes.is_empty()
            || scan(b, &self.context)
                .map_err(|_| Failure::Review)?
                .as_ref()
                != Some(self)
        {
            return Err(Failure::Review);
        }
        let path = backup()?;
        if scan(b, &self.context)
            .map_err(|_| Failure::Review)?
            .as_ref()
            != Some(self)
        {
            return Err(Failure::Review);
        }
        for (i, entry) in self.changes.iter().enumerate() {
            let clean = if entry.key == JOURNAL {
                self.explore.map_or(Ok(()), |keys| b.restore_explore_keys(keys))
            } else { Ok(()) };
            if clean.is_err() || b.checked_write(
                &entry.key,
                &entry.name,
                Some(&entry.current),
                entry.previous.as_ref(),
            )
            .is_err()
            {
                // A failed write can also be a failed readback. Never undo a third party's edit.
                for undo in self.changes[..=i].iter().rev() {
                    let _ = b.checked_write(
                        &undo.key,
                        &undo.name,
                        undo.previous.as_ref(),
                        Some(&undo.current),
                    );
                }
                return Err(Failure::Write(path));
            }
        }
        if !self.receipt && let Some(keys) = self.explore {
            b.restore_explore_keys(keys).map_err(|_| Failure::Write(path.clone()))?;
        }
        for e in &self.changes {
            if !matches!(b.read(&e.key, &e.name), Ok(value) if value == e.previous) {
                return Err(Failure::Write(path));
            }
        }
        Ok(path)
    }
}

fn is_installed_path(owner: &str) -> bool {
    let path = Path::new(owner);
    path.is_absolute()
        && path
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("filesmate-rust.exe"))
        && !path
            .components()
            .any(|c| c == std::path::Component::ParentDir)
        && !owner.chars().any(char::is_control)
}

fn string(raw: &Raw) -> Option<String> {
    if raw.kind != 1 || raw.bytes.len() % 2 != 0 {
        return None;
    }
    let mut units: Vec<_> = raw
        .bytes
        .chunks_exact(2)
        .map(|v| u16::from_le_bytes([v[0], v[1]]))
        .collect();
    if units.pop() != Some(0) {
        return None;
    }
    String::from_utf16(&units).ok()
}

fn command_owner(value: &str) -> Option<&str> {
    value
        .strip_prefix('"')?
        .strip_suffix(r#"" --installed --open "%1""#)
        .filter(|owner| is_installed_path(owner))
}

#[cfg(test)]
pub(super) fn inspect(b: &mut impl Backend) -> Result<Option<Repair>, String> {
    scan(b, &Context::default())
}

fn scan(b: &mut impl Backend, context: &Context) -> Result<Option<Repair>, String> {
    let mut repair = Repair {
        context: context.clone(),
        ..Default::default()
    };
    let (name, toggle) = if context.recycle {
        ("RecycleBin", Toggle::RecycleBin)
    } else {
        ("DefaultFolders", Toggle::DefaultFolders)
    };
    if let Some(raw) = b.read(JOURNAL, name)? {
        // The application always uses its normal journal restore path. The standalone
        // tool only restores a receipt for a missing installation.
        if context.current.is_some() && !context.installing {
            return Ok(None);
        }
        let (owner, _) = receipt_header(&raw)?;
        let same_install = context.installing
            && context
                .current
                .as_deref()
                .is_some_and(|s| s.eq_ignore_ascii_case(owner));
        if !same_install
            && (!is_installed_path(owner) || !b.installed_target_missing(Path::new(owner))?)
        {
            return Ok(None);
        }
        let plan = Plan::new(owner, toggle)?.resolve_folder(b)?;
        if same_install && matches!(plan.status(b)?, State::On | State::DefaultOnly) {
            return Ok(None);
        }
        let journal = plan.journal(b)?.ok_or("missing receipt")?;
        if raw != journal.raw
            || !if context.recycle {
                b.recycle_contract()?
            } else {
                b.folder_contract(plan.verb)?
            }
        {
            return Err("changed receipt".into());
        }
        repair.receipt = true;
        repair.explore = journal.explore;
        for (entry, prior) in plan.entries.iter().zip(journal.before).rev() {
            let current = b.read(&entry.key, &entry.name)?;
            if current == prior {
                continue;
            }
            if current.as_ref() != Some(&entry.value) {
                if entry.replaceable {
                    continue;
                }
                return Err("foreign handler".into());
            }
            if !entry.replaceable && prior.is_some() {
                return Err("invalid before-image".into());
            }
            repair.changes.push(Change {
                key: entry.key.clone(),
                name: entry.name.clone(),
                current: entry.value.clone(),
                previous: prior,
            });
        }
        if !repair.changes.is_empty() || context.installing {
            repair.changes.push(Change {
                key: JOURNAL.into(),
                name: name.into(),
                current: raw,
                previous: None,
            });
        }
    } else {
        collect_orphans(b, toggle, DEFAULT_VERB, &mut repair)?;
        if !context.recycle {
            collect_orphans(b, toggle, SECONDARY_VERB, &mut repair)?;
        }
    }
    Ok((!repair.changes.is_empty()).then_some(repair))
}

fn collect_orphans(
    b: &mut impl Backend,
    toggle: Toggle,
    verb: &'static str,
    repair: &mut Repair,
) -> Result<(), String> {
    let ctx = &repair.context;
    let shape = Plan::with_verb(
        ctx.current
            .as_deref()
            .unwrap_or(r"C:\FilesMate\filesmate-rust.exe"),
        toggle,
        LaunchMode::Installed,
        verb,
    )?;
    let values = shape.values(b)?;
    let selected =
        shape.entries.iter().zip(&values).any(|(e, v)| {
            matches!(e.key.as_str(), DIRECTORY | FOLDER) && v.as_ref() == Some(&e.value)
        });
    let mut owner = None;
    let mut command_seen = false;
    let mut owner_seen = false;
    for (e, v) in shape.entries.iter().zip(&values) {
        // A bare explore command, even one pointing at this image, is not
        // proof that the user opted into this handler.
        if e.key == DIRECTORY_EXPLORE_COMMAND { continue; }
        let Some(v) = v else { continue };
        if !e.key.ends_with(r"\command") && e.name != "FilesMate.Owner" {
            continue;
        }
        let text = string(v);
        let is_current = ctx.current.is_some() && *v == e.value;
        let candidate = if is_current {
            ctx.current.as_deref()
        } else if e.name == "FilesMate.Owner" {
            text.as_deref().filter(|s| is_installed_path(s))
        } else if ctx.recycle {
            text.as_deref()
                .and_then(|s| {
                    s.strip_prefix('"')?
                        .strip_suffix("\" --installed --open-recycle-bin")
                })
                .filter(|s| is_installed_path(s))
        } else {
            text.as_deref().and_then(command_owner)
        };
        match candidate {
            Some(exe) if owner.as_deref().is_none_or(|prior| prior == exe) => {
                owner = Some(exe.to_string());
                command_seen |= e.name.is_empty();
                owner_seen |= e.name == "FilesMate.Owner";
            }
            None if e.key == DIRECTORY_OPEN_COMMAND => continue,
            _ => return Ok(()), // portable copy, another product or mismatched owner
        }
    }
    if !selected && owner.is_none() {
        return Ok(());
    }
    if !if ctx.recycle {
        b.recycle_contract()?
    } else {
        b.folder_contract(verb)?
    } {
        return Err("extended handler".into());
    }
    let plan = if let Some(exe) = owner {
        let same_copy = ctx
            .current
            .as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case(&exe));
        if !same_copy && !b.installed_target_missing(Path::new(&exe))? {
            // Reinstalling to the same path can resurrect a command but not its
            // undo record. Only the standalone, confirmed repair may clear an
            // exact owner + command pair verified against the installed product.
            if ctx.current.is_some()
                || !owner_seen
                || !command_seen
                || !b.verified_install(Path::new(&exe))?
            {
                return Ok(());
            }
        }
        Plan::with_verb(&exe, toggle, LaunchMode::Installed, verb)?
    } else {
        shape
    };
    for (entry, value) in plan.entries.into_iter().zip(values).rev() {
        let Some(value) = value else { continue };
        // "open" is not product-specific. With no receipt it is never ours to delete.
        if entry.key == RECYCLE_BIN {
            continue;
        }
        // A stripped receipt must not strand a dead handler on uninstall.
        // Require both product-specific fingerprints and an exact command.
        if entry.key == DIRECTORY_EXPLORE_COMMAND && !(owner_seen && command_seen) {
            continue;
        }
        if value == entry.value {
            if entry.key == DIRECTORY_EXPLORE_COMMAND {
                repair.explore = Some(ExploreKeys::Absent);
            }
            repair.changes.push(Change {
                key: entry.key,
                name: entry.name,
                current: value,
                previous: None,
            });
        } else if !entry.replaceable {
            return Err("foreign value".into());
        }
    }
    Ok(())
}

impl Plan {
    fn orphans(&self, b: &mut impl Backend) -> Result<Option<Repair>, String> {
        if self.launch != LaunchMode::Installed || self.toggle == Toggle::Startup {
            return Ok(None);
        }
        scan(
            b,
            &Context {
                recycle: self.toggle == Toggle::RecycleBin,
                current: Some(self.owner.clone()),
                installing: false,
            },
        )
    }

    pub(in crate::system_integration) fn can_repair(&self, b: &mut impl Backend) -> bool {
        matches!(self.orphans(b), Ok(Some(_)))
    }

    // Installer-only. Leave working, opted-in registrations intact, restore an
    // abandoned installation and never infer new opt-in from a leftover verb.
    pub(in crate::system_integration) fn repair_after_install(
        &self,
        b: &mut impl Backend,
    ) -> Result<(), String> {
        let ctx = Context {
            recycle: self.toggle == Toggle::RecycleBin,
            current: Some(self.owner.clone()),
            installing: true,
        };
        if let Some(repair) = scan(b, &ctx)? {
            repair.finish_repair(b)?;
        }
        if self.toggle == Toggle::DefaultFolders
            && let Some(receipt) = b.read(JOURNAL, self.journal_name())?
            && receipt_header(&receipt)?.0 == self.owner
        {
            self.clone().resolve_folder(b)?.upgrade_default_folders(b)?;
        }
        Ok(())
    }

    // Only invoked by an explicit toggle or the uninstaller. Never run at startup.
    pub(in crate::system_integration) fn repair_unowned(
        &self,
        b: &mut impl Backend,
    ) -> Result<(), String> {
        if let Some(repair) = self.orphans(b).map_err(|_| "integration.repair_review")? {
            repair.finish_repair(b)?;
        }
        Ok(())
    }
}

impl Repair {
    fn finish_repair(self, b: &mut impl Backend) -> Result<(), String> {
        let _path = self
            .apply_locked(b)
            .map_err(|_| "integration.repair_review")?;
        #[cfg(test)]
        std::fs::remove_file(_path).unwrap();
        Ok(())
    }
}
