use std::{
    collections::BTreeSet,
    fs::{self, OpenOptions},
    io::{self, Write},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, ensure};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::{
    file_lock::move_new,
    ownership::{
        Channel, Install, LEGACY_LAUNCHER, LEGACY_UNINSTALLER, MAIN, MARKER, UNINSTALLER,
        full_path, no_reparse, read_limited, relative_path, require_separate, same_path, sha_bytes,
        verify_file,
    },
    platform::{Environment, Registration, Shortcut, TargetLock, require_stopped},
};

#[derive(Debug)]
pub(crate) struct CleanupError;
impl std::fmt::Display for CleanupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Unable to safely remove the FilesMate profile")
    }
}

#[derive(Debug)]
pub(crate) struct AssociationError;
impl std::fmt::Display for AssociationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Could not restore the folder or Recycle Bin handler")
    }
}

// Read the user's per-user handlers independently of the restoration logic,
// first before touching services and again before moving any files.
pub(crate) fn verify_detached(image: &Path) -> Result<()> {
    verify_handlers(&winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER), image)
}

fn verify_handlers(root: &winreg::RegKey, image: &Path) -> Result<()> {
    use winreg::enums::KEY_READ;
    let expected = image.to_str().context("Invalid process path")?.to_uppercase();
    for verb in [
        r"Directory\shell\open",
        r"Directory\shell\explore",
        r"Directory\shell\FilesMate.DefaultFolder",
        r"Directory\shell\FilesMate.OpenFolder",
        r"Folder\shell\FilesMate.DefaultFolder",
        r"Folder\shell\FilesMate.OpenFolder",
        r"CLSID\{645FF040-5081-101B-9F08-00AA002F954E}\shell\open",
    ] {
        for (suffix, name) in [("", "FilesMate.Owner"), (r"\command", "")] {
            let key = format!(r"Software\Classes\{verb}{suffix}");
            let result = root.open_subkey_with_flags(key, KEY_READ)
                .and_then(|k| k.get_value::<String, _>(name));
            match result {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
                Ok(s) => {
                    let text = s.trim().to_uppercase();
                    let exe = text.strip_prefix('"').and_then(|s| s.split_once('"')).map(|(s,_)|s);
                    ensure!(
                        exe != Some(expected.as_str()) && text != expected
                            && !text.starts_with(&format!("{expected} ")),
                        "A Shell handler still uses this installation"
                    );
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
fn run(env: &Environment, channel: Channel, target: &Path) -> Result<()> {
    run_selected(env, channel, target, false)
}

pub(crate) fn run_selected(env: &Environment, channel: Channel, target: &Path, purge: bool) -> Result<()> {
    let installation = Install::new(target, &channel.profile(&env.local))?;
    let target = &installation.target;
    env.require_target(target)?;
    ensure!(
        target.is_dir(),
        "The FilesMate installation folder is missing"
    );
    let _profile_lock = TargetLock::acquire(&installation.profile)?;
    let _lock = TargetLock::acquire(target)?;
    let (owner, marker_bytes) = installation.read_owner(channel)?;
    let owned_paths = owner
        .files
        .iter()
        .map(|entry| installation.owned_path(entry))
        .collect::<Result<Vec<_>>>()?;
    let executables = owned_paths
        .iter()
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
        })
        .cloned()
        .collect::<Vec<_>>();
    let mut menus = Vec::new();
    let mut shortcuts = Vec::new();
    for folder in [Some(channel.display_name), channel.legacy_display_name, channel.alternate_menu()]
        .into_iter().flatten()
    {
        let menu = env.programs.join(folder);
        require_separate(target, &menu)?;
        let name = if Some(folder) == channel.alternate_menu() { channel.display_name } else { folder };
        let owned = owned_shortcuts(env, target, &menu, name)?;
        if !owned.is_empty() {
            menus.push(menu);
            shortcuts.extend(owned);
        }
    }
    let registration = Registration::new(env, channel);
    let snapshot = registration.snapshot(target)?;

    // Validate the installation, shortcuts and registration before asking the
    // matching instance to quit. Recheck for a restart before moving any files.
    crate::process::request_owner_exit(target, &owner, true)?;

    let profile = if purge {
        crate::profile::Removal::prepare(&installation, channel).context(CleanupError)?
    } else { None };

    // Restore shell access before removing any program component. If recovery
    // fails, keep the app and the profile in place, including on silent removal.
    let main_exe = full_path(&owner.install_root)?.join(MAIN);
    if env.fixture.is_none() {
        if executables.iter().any(|image| same_path(image, &main_exe)) {
            crate::system_integration::release(&main_exe).context(AssociationError)?;
        }
        verify_detached(&main_exe).context(AssociationError)?;
    }

    let ntfs_service_exe = target.join("filesmate-ntfs-service.exe");
    if env.fixture.is_none() && executables.iter().any(|image| same_path(image, &ntfs_service_exe)) {
        // Only prompts UAC if the optional NTFS metadata service is actually installed.
        let _ = Command::new(&ntfs_service_exe)
            .arg("--uninstall-if-installed")
            .creation_flags(CREATE_NO_WINDOW.0)
            .status();
    }

    let quarantine = tempfile::Builder::new()
        .prefix(".FilesMate-Uninstall-")
        .tempdir_in(target)?;
    let mut moved = Vec::new();
    let mut registration_removed = false;
    let mut directories = BTreeSet::new();
    let outcome = (|| -> Result<()> {
        require_stopped(&executables)?;
        if env.fixture.is_none() {
            verify_detached(&main_exe).context(AssociationError)?;
        }
        for (entry, source) in owner.files.iter().zip(&owned_paths) {
            let destination = quarantine.path().join(relative_path(&entry.path)?);
            let parent = destination.parent().unwrap();
            no_reparse(parent)?;
            fs::create_dir_all(parent)?;
            verify_file(source, &entry.sha256)?;
            move_new(source, &destination)?;
            moved.push((source.clone(), destination, entry.sha256.clone()));
            directories.extend(
                source
                    .ancestors()
                    .skip(1)
                    .take_while(|parent| !same_path(parent, target)),
            );
        }
        let marker_path = target.join(MARKER);
        ensure!(
            read_limited(&marker_path, 256 * 1024)? == marker_bytes,
            "The installation ownership changed during uninstall"
        );
        let backup_marker = quarantine.path().join(MARKER);
        move_new(&marker_path, &backup_marker)?;
        moved.push((marker_path, backup_marker, sha_bytes(&marker_bytes)));
        for link in &mut shortcuts {
            link.remove()?;
        }
        registration.remove(&snapshot)?;
        registration_removed = true;
        if let Some(ref removal) = profile {
            removal.stage(&installation, channel).context(CleanupError)?;
        }
        Ok(())
    })();
    if let Err(error) = outcome {
        let mut rollback = Vec::new();
        if registration_removed {
            record_error(&mut rollback, registration.restore(&snapshot));
        }
        for link in shortcuts.iter().rev() {
            record_error(&mut rollback, link.restore());
        }
        for (original, saved, digest) in moved.iter().rev() {
            record_error(
                &mut rollback,
                verify_file(saved, digest).and_then(|()| move_new(saved, original)),
            );
        }
        if !rollback.is_empty() {
            let recovery = quarantine.keep();
            return Err(error).context(format!(
                "Uninstall rollback needs attention. Recovery files are at {}. {}",
                recovery.display(),
                rollback.join(" | ")
            ));
        }
        return Err(error);
    }
    if let Some(removal) = profile {
        removal.finish().context(CleanupError)?;
    }
    quarantine
        .close()
        .context("Windows retained some files in the uninstall quarantine")?;
    let mut directories: Vec<_> = directories.into_iter().collect();
    directories.sort_by_key(|path| std::cmp::Reverse(path.components().count()));
    for directory in directories
        .into_iter()
        .chain(menus.iter().map(PathBuf::as_path).chain([target.as_path()]))
    {
        remove_if_empty(directory)?;
    }
    Ok(())
}

fn record_error(errors: &mut Vec<String>, result: Result<()>) {
    if let Err(error) = result {
        errors.push(format!("{error:#}"));
    }
}

fn remove_if_empty(path: &Path) -> Result<()> {
    no_reparse(path)?;
    match fs::remove_dir(path) {
        Ok(()) => Ok(()),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::DirectoryNotEmpty | io::ErrorKind::NotFound
            ) =>
        {
            Ok(())
        }
        Err(error) => {
            Err(error).with_context(|| format!("Removing empty directory {}", path.display()))
        }
    }
}

pub(crate) struct LinkBackup {
    pub(crate) path: PathBuf,
    pub(crate) bytes: Vec<u8>,
    removed: bool,
}

impl LinkBackup {
    fn remove(&mut self) -> Result<()> {
        ensure!(
            read_limited(&self.path, 1024 * 1024)? == self.bytes,
            "A Start menu shortcut changed during uninstall"
        );
        fs::remove_file(&self.path)?;
        self.removed = true;
        Ok(())
    }

    fn restore(&self) -> Result<()> {
        if self.removed {
            no_reparse(&self.path)?;
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&self.path)?
                .write_all(&self.bytes)?;
        }
        Ok(())
    }
}

pub(crate) fn owned_shortcuts(
    env: &Environment,
    target: &Path,
    menu: &Path,
    name: &str,
) -> Result<Vec<LinkBackup>> {
    no_reparse(menu)?;
    let mut owned = Vec::new();
    for (path, uninstall) in [
        (menu.join(format!("{name}.lnk")), false),
        (
            menu.join(format!("Uninstall {name}.lnk")),
            true,
        ),
    ] {
        match fs::symlink_metadata(&path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
            Ok(metadata) if !metadata.is_file() => continue,
            Ok(_) => {}
        }
        let bytes = read_limited(&path, 1024 * 1024)?;
        // An unreadable or customized launcher does not establish ownership.
        let Ok(shortcut) = Shortcut::read(&path) else { continue };
        if !uninstall && !shortcut.arguments.is_empty() {
            continue;
        }
        let Ok(destination) = full_path(&shortcut.target) else {
            continue;
        };
        let matches = if uninstall {
            same_path(&destination, &target.join(UNINSTALLER))
                || (same_path(
                    &destination,
                    &env.windows
                        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe"),
                ) && shortcut
                    .arguments
                    .to_string_lossy()
                    .to_uppercase()
                    .contains(
                        &target
                            .join(LEGACY_UNINSTALLER)
                            .to_string_lossy()
                            .to_uppercase(),
                    ))
        } else {
            [MAIN, LEGACY_LAUNCHER, crate::ownership::LEGACY_MAIN]
                .iter()
                .any(|file| same_path(&destination, &target.join(file)))
        };
        if matches {
            owned.push(LinkBackup {
                path,
                bytes,
                removed: false,
            });
        }
    }
    Ok(owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ownership::{OwnedFile, Owner, sha_bytes};
    use std::os::windows::fs::OpenOptionsExt;

    fn fixture(root: &Path) -> Result<(Environment, Channel, PathBuf)> {
        let channel = Channel::read("FilesMate.TestBeta.StartupP0")?;
        let env = Environment {
            local: root.join("local"),
            programs: root.join("programs"),
            windows: root.join("Windows"),
            fixture: Some(root.to_owned()),
        };
        let target = root.join("install");
        fs::create_dir(&target)?;
        fs::write(target.join("keep.txt"), b"user file")?;
        fs::create_dir_all(channel.profile(&env.local))?;
        fs::write(
            channel.profile(&env.local).join("preferences.txt"),
            b"user settings",
        )?;
        let mut files = Vec::new();
        for (name, content) in [
            (MAIN, "verified image"),
            ("payload.bin", "verified content"),
        ] {
            fs::write(target.join(name), content)?;
            files.push(OwnedFile {
                path: name.into(),
                sha256: sha_bytes(content.as_bytes()),
            });
        }
        let owner = Owner {
            schema: 2,
            product_id: channel.id.into(),
            version: "0.1.0-test-beta.20261206.polish314".into(),
            install_root: target.clone(),
            profile_root: channel.profile(&env.local),
            manifest_sha256: "1".repeat(64),
            files,
        };
        fs::write(target.join(MARKER), serde_json::to_vec(&owner)?)?;
        Ok((env, channel, target))
    }

    #[test]
    fn independent_uninstall_check_catches_intact_or_partial_registrations() -> Result<()> {
        use winreg::{RegKey, enums::HKEY_CURRENT_USER};
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos();
        let name = format!(r"Software\FilesMate-Setup-Verify-QA-{}-{nonce}", std::process::id());
        let user = RegKey::predef(HKEY_CURRENT_USER);
        let (keys, disposition) = user.create_subkey(&name)?;
        assert_eq!(disposition, winreg::enums::REG_CREATED_NEW_KEY);
        let image = Path::new(r"C:\QA runner\filesmate-rust.exe");
        let check = (|| -> Result<()> {
            verify_handlers(&keys, image)?;
            for verb in [r"Folder\shell\FilesMate.OpenFolder", r"Directory\shell\open", r"Directory\shell\explore",
                r"Directory\shell\FilesMate.DefaultFolder",
                r"CLSID\{645FF040-5081-101B-9F08-00AA002F954E}\shell\open"] {
                let (key, _) = keys.create_subkey(format!(r"Software\Classes\{verb}"))?;
                let (command, _) = key.create_subkey("command")?;
                command.set_value("", &r#""C:\QA runner\FILESMATE-RUST.EXE" --installed --open "%1""#)?;
                ensure!(verify_handlers(&keys, image).is_err());
                command.set_value("", &r#""C:\other\filesmate-rust.exe" --installed --open "%1""#)?;
                verify_handlers(&keys, image)?;
                key.set_value("FilesMate.Owner", &image.to_str().unwrap())?;
                ensure!(verify_handlers(&keys, image).is_err());
                key.delete_value("FilesMate.Owner")?;
            }
            Ok(())
        })();
        drop(keys);
        user.delete_subkey_all(&name)?;
        check
    }

    #[test]
    fn locked_second_file_restores_the_first_move() -> Result<()> {
        let workspace = tempfile::tempdir()?;
        let (env, channel, target) = fixture(workspace.path())?;
        let locked = OpenOptions::new()
            .read(true)
            .share_mode(3)
            .open(target.join("payload.bin"))?;
        assert!(run(&env, channel, &target).is_err());
        assert_eq!(fs::read(target.join(MAIN))?, b"verified image");
        assert_eq!(fs::read(target.join("payload.bin"))?, b"verified content");
        assert!(target.join(MARKER).exists());
        drop(locked);

        run(&env, channel, &target)?;
        assert_eq!(fs::read(target.join("keep.txt"))?, b"user file");
        assert_eq!(
            fs::read(channel.profile(&env.local).join("preferences.txt"))?,
            b"user settings"
        );
        assert_eq!(fs::read_dir(target)?.count(), 1);
        Ok(())
    }

    #[test]
    fn uninstall_preserves_an_unrelated_launcher_and_removes_the_alternate() -> Result<()> {
        let workspace = tempfile::tempdir()?;
        let (env, channel, target) = fixture(workspace.path())?;
        let normal = env.programs.join(channel.display_name).join("FilesMate.lnk");
        let alternate = env.programs.join(channel.alternate_menu().unwrap()).join("FilesMate.lnk");
        for link in [&normal, &alternate] {
            fs::create_dir_all(link.parent().unwrap())?;
        }
        let other = target.join("keep.txt");
        Shortcut::write(&normal, &other, &target, "Other application")?;
        let original = fs::read(&normal)?;
        Shortcut::write(&alternate, &target.join(MAIN), &target, channel.display_name)?;
        run(&env, channel, &target)?;
        assert_eq!(fs::read(&normal)?, original);
        assert!(!alternate.exists());
        Ok(())
    }

    #[test]
    fn profile_cleanup_requires_exact_ownership_and_preserves_other_files() -> Result<()> {
        let workspace = tempfile::tempdir()?;
        let (env, channel, target) = fixture(workspace.path())?;
        let profile = channel.profile(&env.local);
        let outside = env.local.join("personal.txt");
        fs::write(&outside, b"personal")?;
        assert!(run_selected(&env, channel, &target, true).is_err());
        assert!(profile.join("preferences.txt").is_file());
        assert!(target.join(MAIN).is_file());
        let marker = profile.join(".filesmate-test-profile-owner.json");
        let mut owner = serde_json::json!({
            "schema":1, "product_id":channel.id, "version":"test",
            "manifest_sha256":"1".repeat(64), "install_root":env.local.join("other"),
        });
        fs::write(&marker,serde_json::to_vec(&owner)?)?;
        assert!(run_selected(&env,channel,&target,true).is_err());
        assert!(target.join(MAIN).is_file());
        owner["install_root"]=serde_json::json!(&target);
        fs::write(&marker,serde_json::to_vec(&owner)?)?;
        fs::create_dir_all(profile.join("data/index"))?;
        fs::write(profile.join("data/index/示例"),b"index")?;
        run_selected(&env,channel,&target,true)?;
        assert!(!profile.exists());
        assert_eq!(fs::read(&outside)?,b"personal");
        assert_eq!(fs::read(target.join("keep.txt"))?,b"user file");
        Ok(())
    }

    #[test]
    fn a_changed_owned_file_is_rejected_before_any_removal() -> Result<()> {
        let workspace = tempfile::tempdir()?;
        let (env, channel, target) = fixture(workspace.path())?;
        fs::write(target.join("payload.bin"), b"external modification")?;
        assert!(run(&env, channel, &target).is_err());
        assert_eq!(fs::read(target.join(MAIN))?, b"verified image");
        assert_eq!(
            fs::read(target.join("payload.bin"))?,
            b"external modification"
        );
        assert!(target.join(MARKER).exists());
        Ok(())
    }
}
