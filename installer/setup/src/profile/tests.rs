use super::*;
use crate::ownership::{OwnedFile, Owner, sha_bytes};
use tempfile::tempdir;

fn fixture(root: &Path) -> Result<(Install, Channel)> {
    let channel = Channel::read("FilesMate.TestBeta.StartupP0")?;
    let install = Install::new(&root.join("新 目录"), &channel.profile(&root.join("local")))?;
    fs::create_dir_all(&install.target)?;
    let owner = Owner {
        schema: 2,
        product_id: channel.id.into(),
        version: "0.1.0-test-beta.20261221.polish423".into(),
        install_root: install.target.clone(),
        profile_root: install.profile.clone(),
        manifest_sha256: "1".repeat(64),
        files: vec![OwnedFile {
            path: MAIN.into(),
            sha256: sha_bytes(b"app"),
        }],
    };
    fs::write(install.target.join(MAIN), b"app")?;
    fs::write(install.target.join(MARKER), serde_json::to_vec(&owner)?)?;
    Ok((install, channel))
}

fn seed(install: &Install, channel: Channel, old: &Path) -> Result<Vec<u8>> {
    let data = serde_json::to_vec(&Record {
        schema: 1,
        product_id: channel.id.into(),
        version: "previous".into(),
        manifest_sha256: "2".repeat(64),
        install_root: old.to_owned(),
    })?;
    fs::create_dir_all(&install.profile)?;
    fs::write(install.profile.join(BINDING), &data)?;
    Ok(data)
}

#[test]
fn fresh_and_same_folder_upgrade_keep_a_single_binding() -> Result<()> {
    let root = tempdir()?;
    let (install, channel) = fixture(root.path())?;
    let fresh = inspect(&install, channel)?;
    assert!(!install.profile.exists());
    fresh.commit(&install, channel)?;
    let path = install.profile.join(BINDING);
    let record: Record = serde_json::from_slice(&fs::read(&path)?)?;
    assert_eq!(record.install_root, fs::canonicalize(&install.target)?);
    let first = seed(&install, channel, &record.install_root)?;
    inspect(&install, channel)?.commit(&install, channel)?;
    assert_eq!(fs::read(path)?, first);
    Ok(())
}

#[test]
fn original_folder_can_reinstall_over_only_a_retired_worker() -> Result<()> {
    let root = tempdir()?;
    let (install, channel) = fixture(root.path())?;
    fs::remove_file(install.target.join(MARKER))?;
    fs::remove_file(install.target.join(MAIN))?;
    let worker = install.target.join("filesmate-index-worker.exe");
    fs::write(&worker, b"old helper")?;
    assert!(!retired_helper_only(&install, channel)?);
    seed(&install, channel, &fs::canonicalize(&install.target)?)?;
    assert!(retired_helper_only(&install, channel)?);
    fs::write(install.target.join("other.txt"), b"user")?;
    assert!(!retired_helper_only(&install, channel)?);
    assert_eq!(fs::read(worker)?, b"old helper");
    Ok(())
}

#[test]
fn removed_install_rebinds_even_with_leftover_user_files() -> Result<()> {
    let root = tempdir()?;
    let (install, channel) = fixture(root.path())?;
    let previous = root.path().join("旧安装");
    fs::create_dir(&previous)?;
    let old = fs::canonicalize(&previous)?;
    let original = seed(&install, channel, &old)?;
    fs::write(previous.join("keep.txt"), b"user")?;
    fs::write(install.profile.join("preferences"), b"settings")?;
    let saved = install.profile.join(BINDING);
    let pending = inspect(&install, channel)?;
    assert_eq!(fs::read(&saved)?, original);
    pending.commit(&install, channel)?;
    let record: Record = serde_json::from_slice(&fs::read(saved)?)?;
    assert_eq!(record.install_root, fs::canonicalize(&install.target)?);
    assert_eq!(fs::read(install.profile.join("preferences"))?, b"settings");
    assert_eq!(fs::read(previous.join("keep.txt"))?, b"user");
    Ok(())
}

#[test]
fn installed_or_uncertain_owner_cannot_be_taken_over() -> Result<()> {
    let root = tempdir()?;
    let (install, channel) = fixture(root.path())?;
    let previous = root.path().join("previous");
    fs::create_dir(&previous)?;
    let original = seed(&install, channel, &previous)?;
    for file in [MAIN, LEGACY_MAIN, UNINSTALLER, MARKER] {
        fs::write(previous.join(file), b"still owned")?;
        let fault = inspect(&install, channel).unwrap_err();
        assert_eq!(
            fault.downcast_ref::<Problem>().unwrap().path(),
            previous.display().to_string()
        );
        fs::remove_file(previous.join(file))?;
    }
    assert_eq!(fs::read(install.profile.join(BINDING))?, original);
    seed(&install, channel, Path::new(r"\\server\offline\folder"))?;
    assert!(inspect(&install, channel).is_err());
    Ok(())
}

#[test]
fn changed_or_busy_profile_rejected_at_commit_without_overwrite() -> Result<()> {
    let root = tempdir()?;
    let (install, channel) = fixture(root.path())?;
    let path = install.profile.join(BINDING);
    let original = seed(&install, channel, &root.path().join("removed"))?;
    let pending = inspect(&install, channel)?;
    let dir = install.profile.join("settings-v1");
    fs::create_dir(&dir)?;
    let lock = OpenOptions::new()
        .create_new(true)
        .write(true)
        .share_mode(0)
        .open(dir.join("owner.lock"))?;
    assert!(pending.commit(&install, channel).is_err());
    assert_eq!(fs::read(&path)?, original);
    drop(lock);
    let pending = inspect(&install, channel)?;
    let other = seed(&install, channel, &root.path().join("changed"))?;
    assert!(pending.commit(&install, channel).is_err());
    assert_eq!(fs::read(path)?, other);
    Ok(())
}

#[test]
fn foreign_invalid_and_unowned_profiles_are_preserved() -> Result<()> {
    let root = tempdir()?;
    let (install, channel) = fixture(root.path())?;
    let old = root.path().join("missing");
    let foreign = Channel::read("FilesMate.TestBeta.Latest")?;
    let raw = seed(&install, foreign, &old)?;
    let marker = install.profile.join(BINDING);
    let mut unsupported: Record = serde_json::from_slice(&raw)?;
    unsupported.product_id = channel.id.into();
    unsupported.schema += 1;
    for bytes in [
        raw,
        serde_json::to_vec(&unsupported)?,
        vec![b'{'],
        vec![b'x'; LIMIT as usize + 1],
    ] {
        fs::write(&marker, &bytes)?;
        assert!(inspect(&install, channel).is_err());
        assert_eq!(fs::read(&marker)?, bytes);
    }
    fs::remove_file(&marker)?;
    fs::write(install.profile.join("user"), b"data")?;
    assert!(inspect(&install, channel).is_err());
    assert!(!marker.exists());
    Ok(())
}

#[test]
fn profile_messages_cover_all_setup_languages_and_keep_path_placeholder() {
    let strings = include_str!("../../../Languages.nsh");
    for language in ["ENGLISH", "SIMPCHINESE", "TRADCHINESE", "JAPANESE"] {
        for key in ["FM_ProfileConflict", "FM_ProfileError"] {
            let prefix = format!("LangString {key} ${{LANG_{language}}} \"");
            let lines = strings
                .lines()
                .filter(|s| s.starts_with(&prefix))
                .collect::<Vec<_>>();
            assert_eq!(lines.len(), 1, "{prefix}");
            assert_eq!(
                lines[0].matches("$1").count(),
                usize::from(key == "FM_ProfileConflict")
            );
        }
    }
}
