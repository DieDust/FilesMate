use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, BufReader},
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, ensure};
use serde::Serialize;

use crate::{
    file_lock::{Executable, copy_security, executable, move_new},
    ownership::{
        Install, LEGACY_LAUNCHER, LEGACY_MAIN, LEGACY_UNINSTALLER, MAIN, MARKER, OwnedFile,
        UNINSTALLER, full_path, no_reparse, read_limited, relative_path, require_separate,
        same_path, sha_bytes, verify_file,
    },
    package::{Package, Previous},
    platform::{
        Environment, Registration, RegistrySnapshot, Shortcut, TargetLock, persist_bytes,
        require_stopped,
    },
    profile,
};

pub(crate) struct Setup<'a> {
    pub env: &'a Environment,
    pub package: &'a Package,
}

pub(crate) struct Destination {
    pub install: Install,
    pub previous: Option<Previous>,
}

impl Setup<'_> {
    pub(crate) fn discover(&self) -> Result<Vec<Destination>> {
        let channel = self.package.channel;
        let registered = Registration::new(self.env, channel).location()?;
        let mut entries = Vec::new();
        for path in registered.iter().cloned().chain([
            channel.default_program(&self.env.local),
            channel.legacy_program(&self.env.local),
        ]) {
            if entries
                .iter()
                .any(|entry: &Destination| same_path(&entry.install.target, &path))
            {
                continue;
            }
            let install = self.target(&path)?;
            let explicit = registered
                .as_ref()
                .is_some_and(|value| same_path(value, &path));
            if !explicit && !install.target.join(MARKER).exists() {
                continue;
            }
            let previous = self
                .package
                .previous(&install, explicit)
                .with_context(|| format!("Checking the existing installation {}", path.display()))?;
            entries.push(Destination {
                install,
                previous: Some(previous),
            });
        }
        Ok(entries)
    }

    pub(crate) fn target(&self, path: &Path) -> Result<Install> {
        let install = Install::new(path, &self.package.channel.profile(&self.env.local))?;
        self.env.require_target(&install.target)?;
        let channel = self.package.channel;
        for name in [Some(channel.display_name), channel.legacy_display_name, channel.alternate_menu()].into_iter().flatten() {
            require_separate(&install.target, &self.env.programs.join(name))?;
        }
        Ok(install)
    }

    pub(crate) fn inspect(&self, path: &Path) -> Result<Destination> {
        let install = self.target(path)?;
        // Check before asking a running application to exit.
        profile::inspect(&install, self.package.channel)?;
        let discovered = self.discover()?;
        if let Some(existing) = discovered
            .into_iter()
            .find(|entry| same_path(&entry.install.target, &install.target))
        {
            return Ok(existing);
        }
        let channel = self.package.channel;
        ensure!(
            Registration::new(self.env, channel).location()?.is_none()
                && !channel
                    .default_program(&self.env.local)
                    .join(MARKER)
                    .exists()
                && !channel
                    .legacy_program(&self.env.local)
                    .join(MARKER)
                    .exists(),
            "Choose the existing FilesMate installation folder to upgrade"
        );
        match fs::read_dir(&install.target) {
            Ok(mut entries) => ensure!(
                entries.next().transpose()?.is_none() || profile::retired_helper_only(&install, channel)?,
                "Choose an empty installation folder or the verified original FilesMate folder"
            ),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error).with_context(|| format!("Reading {}", install.target.display()));
            }
        }
        self.check_parent(&install)?;
        Ok(Destination {
            install,
            previous: None,
        })
    }

    pub(crate) fn recommended(&self) -> PathBuf {
        self.package.channel.default_program(&self.env.local)
    }

    fn check_parent(&self, install: &Install) -> Result<()> {
        let parent = install
            .target
            .parent()
            .context("The installation folder needs a parent")?;
        ensure!(
            parent.is_dir() || same_path(&install.target, &self.recommended()),
            "Choose a folder whose parent directory already exists"
        );
        no_reparse(parent)
    }

    pub(crate) fn install(&self, selected: &Destination) -> Result<()> {
        let target = &selected.install.target;
        let _profile_lock = TargetLock::acquire(&selected.install.profile)?;
        let _lock = TargetLock::acquire(target)?;
        let verified = self.inspect(target)?;
        ensure!(
            verified.previous.as_ref().map(|entry| &entry.marker_bytes)
                == selected.previous.as_ref().map(|entry| &entry.marker_bytes),
            "The selected installation changed before setup started"
        );
        self.check_parent(&verified.install)?;
        let payload = self.package.verify_payload(&verified.install)?;
        let previous = verified.previous.as_ref();
        if let Some(previous) = previous {
            // An external client can reconnect during NSIS payload extraction.
            // Repeat the verified exit handshake under the target lock.
            crate::process::request_exit(target, previous)?;
        }
        let paths = previous
            .into_iter()
            .flat_map(|entry| &entry.owner.files)
            .chain(payload.iter().map(|(_, entry)| entry))
            .map(|entry| Ok(target.join(relative_path(&entry.path)?)))
            .collect::<Result<Vec<_>>>()?;
        require_stopped(
            &paths
                .into_iter()
                .filter(|path| executable(path))
                .collect::<Vec<_>>(),
        )?;

        let binding = profile::inspect(&verified.install, self.package.channel)?;
        let mut integration = Integration::take(self.env, self.package, &verified)?;
        let target_existed = target.is_dir();
        if !target_existed {
            if same_path(target, &self.recommended()) {
                fs::create_dir_all(target.parent().unwrap())?;
            }
            fs::create_dir(target)?;
        }
        no_reparse(target)?;
        let work = tempfile::Builder::new()
            .prefix(".FilesMate-Setup-")
            .tempdir_in(target)?;
        let mut journal = Journal::default();
        let result = (|| -> Result<()> {
            self.replace_files(
                &verified,
                payload,
                work.path(),
                &mut journal,
                &mut integration,
            )?;
            // Last commit step. A failed rebind rolls back the installation,
            // registration and shortcuts without changing the previous profile.
            binding.commit(&verified.install, self.package.channel)
        })();
        if let Err(error) = result {
            let mut failures = Vec::new();
            integration.rollback(&mut failures);
            journal.rollback(&mut failures);
            if !failures.is_empty() {
                journal.withhold(work.path(), &mut failures);
                let recovery = work.keep();
                return Err(error).context(format!(
                    "Setup recovery files are at {}. {}",
                    recovery.display(),
                    failures.join(" | ")
                ));
            }
            drop(journal);
            work.close()?;
            if !target_existed {
                let _ = fs::remove_dir(target);
            }
            return Err(error);
        }
        drop(journal);
        work.close()
            .context("The installation committed but Windows retained setup backup files")?;
        if self.env.fixture.is_none() {
            // Run before optional services and even when "launch after install" is off.
            // Keep the new executable installed if a locked Shell entry needs attention.
            let (owner, _) = verified.install.read_owner(self.package.channel)?;
            let main = owner.files.iter().find(|f| f.path.eq_ignore_ascii_case(MAIN))
                .context("Installed application is missing")?;
            let image = verified.install.owned_path(main)?;
            crate::system_integration::repair(&image).context(crate::uninstall::AssociationError)?;
            // A fresh install can revive orphaned commands by recreating the
            // very same path. Do not mistake this for an opted-in upgrade.
            if verified.previous.is_none() {
                crate::system_integration::release(&image).context(crate::uninstall::AssociationError)?;
                crate::uninstall::verify_detached(&image).context(crate::uninstall::AssociationError)?;
            }
        }
        if self.package.uses_native_search() {
            if verified.previous.as_ref().is_some_and(|previous| {
                previous.owner.files.iter().any(|file| {
                    file.path.eq_ignore_ascii_case(
                        "companions/lertaro-live/FilesMate.Lertaro.LiveHost.exe",
                    )
                })
            }) {
                crate::legacy_cache::retire(&verified.install.profile, self.env.fixture.as_deref());
            }
            crate::legacy_cache::retire_obsolete_native_indexes(&verified.install.profile);
            if self.env.fixture.is_none() {
                // Indexing is optional. Keep the committed app even if the user
                // declines UAC, but make the outcome available on first launch.
                let install = &verified.install;
                let result = install.read_owner(self.package.channel).and_then(|(owner, _)| {
                    let service = owner.files.iter()
                        .find(|f| f.path.eq_ignore_ascii_case("filesmate-ntfs-service.exe"))
                        .context("NTFS helper missing from installed package")?;
                    let status = Command::new(install.owned_path(service)?)
                        .arg("--install-if-needed")
                        .status()?;
                    status.code().context("NTFS helper exited without a status")
                });
                if let Err(error) = &result {
                    eprintln!("NTFS service setup failed: {error:#}");
                }
                if let Err(error) = ntfs_receipt(install, &self.package.manifest.version, result.ok()) {
                    eprintln!("Cannot record NTFS setup result: {error:#}");
                }
            }
        }
        Ok(())
    }

    fn replace_files(
        &self,
        destination: &Destination,
        payload: Vec<(PathBuf, OwnedFile)>,
        work: &Path,
        journal: &mut Journal,
        integration: &mut Integration<'_>,
    ) -> Result<()> {
        let install = &destination.install;
        let target = &install.target;
        let originals: BTreeMap<_, _> = destination
            .previous
            .iter()
            .flat_map(|entry| &entry.owner.files)
            .map(|entry| (entry.path.to_lowercase(), entry))
            .collect();
        let mut incoming = Vec::new();
        for (index, (source, entry)) in payload.into_iter().enumerate() {
            let dest = target.join(relative_path(&entry.path)?);
            no_reparse(&dest)?;
            let pending = work.join(format!("incoming-{index}"));
            let old = originals.get(&entry.path.to_lowercase());
            ensure!(
                !dest.exists() || old.is_some(),
                "The install would overwrite an unowned path: {}",
                dest.display()
            );
            let mut copied = File::create_new(&pending)?;
            io::copy(&mut BufReader::new(File::open(&source)?), &mut copied)?;
            copied.sync_all()?;
            drop(copied);
            verify_file(&pending, &entry.sha256)?;
            if old.is_some() {
                copy_security(&dest, &pending).with_context(|| {
                    format!("Retaining Windows permissions for {}", dest.display())
                })?;
            }
            let pin = executable(&dest)
                .then(|| Executable::open(&pending, &entry.sha256))
                .transpose()?;
            let file = Move::new(pending, dest, pin, entry.sha256.clone());
            incoming.push((entry, file));
        }
        let mut outgoing = Vec::new();
        for (index, entry) in originals.values().enumerate() {
            let source = install.owned_path(entry)?;
            let pin = executable(&source)
                .then(|| Executable::open(&source, &entry.sha256))
                .transpose()?;
            outgoing.push(Move::new(
                source,
                work.join(format!("original-{index}")),
                pin,
                entry.sha256.clone(),
            ));
        }
        let marker = target.join(MARKER);
        if let Some(owned) = &destination.previous {
            ensure!(
                read_limited(&marker, 256 * 1024)? == owned.marker_bytes,
                "The previous installation ownership record changed"
            );
        }
        for file in outgoing {
            journal.move_file(file)?;
        }
        let mut new_files = Vec::new();
        for (entry, file) in incoming {
            journal.create_parents(target, file.to.parent().unwrap())?;
            journal.move_file(file)?;
            new_files.push(entry);
        }
        integration.apply()?;
        if self
            .env
            .fixture
            .as_ref()
            .is_some_and(|root| root.join("fail-before-commit").exists())
        {
            anyhow::bail!("Injected failure before committing the installation");
        }
        let contents = serde_json::to_vec(&self.package.make_owner(install, new_files))?;
        let written = work.join("new-owner.json");
        persist_bytes(&written, &contents)?;
        if let Some(previous) = &destination.previous {
            journal.move_file(Move::new(
                marker.clone(),
                work.join("previous-owner.json"),
                None,
                sha_bytes(&previous.marker_bytes),
            ))?;
        }
        journal.move_file(Move::new(written, marker, None, sha_bytes(&contents)))
    }

    pub(crate) fn launch(&self, path: &Path) -> Result<()> {
        let install = self.target(path)?;
        let current = self.package.previous(&install, false)?;
        ensure!(
            current.owner.version == self.package.manifest.version,
            "The installation version changed before launch"
        );
        if self.env.fixture.is_none() {
            Command::new(install.target.join(MAIN))
                .current_dir(&install.target)
                .spawn()?;
        }
        Ok(())
    }
}

struct Move {
    from: PathBuf,
    to: PathBuf,
    pin: Option<Executable>,
    sha256: String,
}

impl Move {
    fn new(from: PathBuf, to: PathBuf, pin: Option<Executable>, sha256: String) -> Self {
        Self {
            from,
            to,
            pin,
            sha256,
        }
    }

    fn move_between(&self, from: &Path, to: &Path) -> Result<()> {
        if let Some(file) = &self.pin {
            file.move_new(from, to)
        } else {
            verify_file(from, &self.sha256)?;
            move_new(from, to)
        }
    }
}

#[derive(Default)]
struct Journal {
    moves: Vec<Move>,
    created: Vec<PathBuf>,
}

impl Journal {
    fn move_file(&mut self, file: Move) -> Result<()> {
        file.move_between(&file.from, &file.to)?;
        self.moves.push(file);
        Ok(())
    }

    fn create_parents(&mut self, root: &Path, path: &Path) -> Result<()> {
        let relative = path.strip_prefix(root)?;
        let mut directory = root.to_owned();
        for part in relative.components() {
            directory.push(part);
            no_reparse(&directory)?;
            if !directory.is_dir() {
                fs::create_dir(&directory)?;
                self.created.push(directory.clone());
            }
        }
        Ok(())
    }

    fn rollback(&mut self, errors: &mut Vec<String>) {
        for file in self.moves.iter().rev() {
            if let Err(error) = file.move_between(&file.to, &file.from) {
                errors.push(format!("{error:#}"));
            }
        }
        for path in self.created.iter().rev() {
            let _ = fs::remove_dir(path);
        }
    }

    fn withhold(&self, recovery: &Path, errors: &mut Vec<String>) {
        for (index, file) in self.moves.iter().enumerate() {
            let Some(pin) = &file.pin else { continue };
            for path in [&file.from, &file.to] {
                if path.exists() && !path.starts_with(recovery) {
                    let disabled = recovery.join(format!("executable-{index}.disabled"));
                    if pin.move_new(path, &disabled).is_ok() {
                        errors.push(format!(
                            "Executable retained for recovery: {}",
                            path.display()
                        ));
                        break;
                    }
                }
            }
        }
    }
}

struct Integration<'a> {
    env: &'a Environment,
    package: &'a Package,
    target: PathBuf,
    menu: PathBuf,
    links: Vec<Link>,
    registered: Registration,
    snapshot: RegistrySnapshot,
    changed: bool,
    menu_created: bool,
}

struct Link {
    path: PathBuf,
    before: Option<Vec<u8>>,
    after: Option<Option<Vec<u8>>>,
    write: Option<(PathBuf, String)>,
}

impl<'a> Integration<'a> {
    fn can_replace(
        env: &Environment, destination: &Destination, path: &Path,
        destination_path: &Path, removing: bool,
    ) -> bool {
        let target = &destination.install.target;
        let Ok(link) = Shortcut::read(path) else { return false };
        let Ok(current) = full_path(&link.target) else { return false };
        let owned_legacy_app = !removing
            && [LEGACY_MAIN, LEGACY_LAUNCHER].iter().any(|name| {
                same_path(&target.join(name), &current)
                    && destination.previous.as_ref().is_some_and(|entry| {
                        entry
                            .owner
                            .files
                            .iter()
                            .any(|file| file.path.eq_ignore_ascii_case(name))
                    })
            });
        let legacy_uninstall = removing
            && destination.previous.is_some()
            && same_path(
                &current,
                &env.windows
                    .join(r"System32\WindowsPowerShell\v1.0\powershell.exe"),
            )
            && link.arguments.to_string_lossy().to_uppercase().contains(
                &target
                    .join(LEGACY_UNINSTALLER)
                    .to_string_lossy()
                    .to_uppercase(),
            );
        (same_path(&current, destination_path) || owned_legacy_app || legacy_uninstall)
            && (removing || link.arguments.is_empty())
    }

    fn take(env: &'a Environment, package: &'a Package, destination: &Destination) -> Result<Self> {
        let target = &destination.install.target;
        let channel = package.channel;
        let mut menu = env.programs.join(channel.display_name);
        no_reparse(&menu)?;
        let registered = Registration::new(env, channel);
        let snapshot = registered.snapshot(target)?;
        let mut links = Vec::new();
        for (name, file, removing) in [
            (channel.display_name.to_owned(), MAIN, false),
            (
                format!("Uninstall {}", channel.display_name),
                UNINSTALLER,
                true,
            ),
        ] {
            if removing && channel.legacy_display_name.is_some() {
                continue;
            }
            let destination_path = target.join(file);
            let mut alternate = channel.alternate_menu().filter(|_| !removing);
            let (path, before) = loop {
                let path = menu.join(format!("{name}.lnk"));
                let before = optional_bytes(&path)?;
                if before.is_none() || Self::can_replace(
                    env, destination, &path, &destination_path, removing,
                ) {
                    break (path, before);
                }
                // Never replace or back up a foreign link as part of our journal.
                let folder = alternate.take().with_context(|| format!(
                    "A Start menu shortcut name already belongs to another target: {}",
                    path.display()
                ))?;
                menu = env.programs.join(folder);
                no_reparse(&menu)?;
            };
            links.push(Link {
                path,
                before,
                after: None,
                write: Some((destination_path, name)),
            });
        }
        if destination.previous.is_some() && let Some(name) = channel.legacy_display_name {
            let old_menu = env.programs.join(name);
            let mut old_links = crate::uninstall::owned_shortcuts(env, target, &old_menu, name)?;
            // The collision may have disappeared since the last upgrade.
            if let Some(folder) = channel.alternate_menu() {
                let alternate = env.programs.join(folder);
                if menu != alternate {
                    old_links.extend(crate::uninstall::owned_shortcuts(
                        env, target, &alternate, channel.display_name,
                    )?);
                }
            }
            links.extend(old_links.into_iter().map(|link| Link {
                path: link.path,
                before: Some(link.bytes),
                after: None,
                write: None,
            }));
        }
        Ok(Self {
            env,
            package,
            target: target.clone(),
            menu,
            links,
            registered,
            snapshot,
            changed: false,
            menu_created: false,
        })
    }

    fn apply(&mut self) -> Result<()> {
        no_reparse(&self.menu)?;
        if !self.menu.is_dir() {
            fs::create_dir_all(&self.env.programs)?;
            fs::create_dir(&self.menu)?;
            self.menu_created = true;
        }
        for link in &mut self.links {
            ensure!(
                optional_bytes(&link.path)? == link.before,
                "A Start menu shortcut changed during setup"
            );
            link.after = Some(if let Some((target, description)) = &link.write {
                Shortcut::write(&link.path, target, &self.target, description)?;
                optional_bytes(&link.path)?
            } else {
                fs::remove_file(&link.path)?;
                None
            });
        }
        self.changed = true;
        self.registered.apply(
            &self.target,
            self.package.channel,
            &self.package.manifest.version,
        )
    }

    fn rollback(&self, errors: &mut Vec<String>) {
        if self.changed {
            if let Err(error) = self
                .registered
                .rollback_install(&self.snapshot, &self.target)
            {
                errors.push(format!("{error:#}"));
            }
        }
        for (link, after) in self.links.iter().rev().filter_map(|link| link.after.as_ref().map(|after| (link, after))) {
            let restore = (|| -> Result<()> {
                ensure!(
                    optional_bytes(&link.path)?.as_ref() == after.as_ref(),
                    "A shortcut changed before rollback: {}",
                    link.path.display()
                );
                match &link.before {
                    Some(bytes) => persist_bytes(&link.path, bytes)?,
                    None => fs::remove_file(&link.path)?,
                }
                Ok(())
            })();
            if let Err(error) = restore {
                errors.push(format!("{error:#}"));
            }
        }
        if self.menu_created {
            let _ = fs::remove_dir(&self.menu);
        }
    }
}

fn optional_bytes(path: &Path) -> Result<Option<Vec<u8>>> {
    no_reparse(path)?;
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(Some(read_limited(path, 1024 * 1024)?)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn ntfs_receipt(install: &Install, version: &str, exit_code: Option<i32>) -> Result<()> {
    let directory = install.profile.join("data").join("updates-v1");
    let path = directory.join("ntfs-service.json");
    no_reparse(&path)?;
    fs::create_dir_all(&directory)?;
    let receipt = serde_json::json!({"version": version, "exit_code": exit_code});
    persist_bytes(&path, &serde_json::to_vec(&receipt)?)
}

#[derive(Serialize)]
pub(crate) struct UpdateReceipt<'a> {
    pub from_version: &'a str,
    pub to_version: &'a str,
    pub notes: &'a str,
}

pub(crate) fn update_receipt(install: &Install, from: &str, to: &str, notes: &str) -> Result<()> {
    let directory = install.profile.join("data").join("updates-v1");
    no_reparse(&directory)?;
    fs::create_dir_all(&directory)?;
    let receipt = UpdateReceipt {
        from_version: from,
        to_version: to,
        notes,
    };
    persist_bytes(
        &directory.join("applied.json"),
        &serde_json::to_vec(&receipt)?,
    )
}
