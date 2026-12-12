use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

const REQUEST: &str = "configuration-import-pending.fmbackup";
const RECOVERY: &str = "configuration-import-rollback-v1";
const TAG_DB_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Clone, Serialize, Deserialize)]
pub struct ImportReport {
    pub missing_locations: usize,
    pub previous_backup: PathBuf,
}

#[derive(Serialize, Deserialize)]
struct Recovery {
    id: String,
    report: ImportReport,
    original: [bool; PARTS.len()],
}

#[derive(Clone, Copy)]
struct Part {
    in_settings: bool,
    path: &'static str,
    max_size: u64,
}

const PARTS: [Part; 7] = [
    Part {
        in_settings: false,
        path: DATABASE,
        max_size: TAG_DB_BYTES,
    },
    Part {
        in_settings: false,
        path: "metadata-v1/tags.sqlite3-wal",
        max_size: TAG_DB_BYTES,
    },
    Part {
        in_settings: false,
        path: "metadata-v1/tags.sqlite3-shm",
        max_size: TAG_DB_BYTES,
    },
    Part {
        in_settings: false,
        path: "metadata-v1/tags.sqlite3-journal",
        max_size: TAG_DB_BYTES,
    },
    Part {
        in_settings: false,
        path: FOLDERS_FILE,
        max_size: FOLDER_BYTES,
    },
    Part {
        in_settings: true,
        path: PDF_FILE,
        max_size: PDF_BYTES,
    },
    Part {
        in_settings: false,
        path: ACTIVITY_FILE,
        max_size: ACTIVITY_BYTES,
    },
];

impl Part {
    fn target(self, paths: &Paths) -> PathBuf {
        let directory = if self.in_settings {
            &paths.settings
        } else {
            &paths.data
        };
        directory.join(self.path)
    }
}

pub fn pending(paths: &Paths) -> Result<bool> {
    paths.settings.join(REQUEST).try_exists().map_err(problem)
}

pub fn recovery_required(paths: &Paths) -> bool {
    !matches!(paths.settings.join(RECOVERY).try_exists(), Ok(false))
}

pub fn queue_import(paths: &Paths, backup: &Backup) -> Result<()> {
    backup.validate()?;
    write_json(&paths.settings.join(REQUEST), backup, BUNDLE_BYTES, false)
}

pub fn cancel_pending(paths: &Paths) -> Result<()> {
    if recovery_required(paths) {
        return Err(tr("profile.backup.restore_busy").into());
    }
    remove_regular(&paths.settings.join(REQUEST))
}

pub fn apply_pending(
    paths: &Paths,
    store: &mut Store,
    loaded: &mut Loaded,
) -> Result<Option<ImportReport>> {
    let recovery_dir = paths.settings.join(RECOVERY);
    if recovery_required(paths) {
        require_writable(loaded)?;
        ensure_directory(&recovery_dir)?;
        let record = recovery_dir.join("recovery.json");
        let recovery: Recovery =
            read_json(&record, 128 * 1024)?.ok_or_else(|| unusable(&record))?;
        let committed = loaded
            .snapshot
            .preferences
            .extensions
            .get(RESTORE_ID)
            .and_then(Value::as_str)
            == Some(recovery.id.as_str());
        if !committed {
            restore_originals(paths, &recovery_dir, &recovery)?;
        }
        finish(paths, &recovery_dir)?;
        return if committed {
            Ok(Some(recovery.report))
        } else {
            Err(tr("profile.backup.interrupted").into())
        };
    }
    if !pending(paths)? {
        return Ok(None);
    }
    require_writable(loaded)?;
    let result = apply(paths, store, loaded);
    if result.is_err() && !recovery_required(paths) {
        remove_regular(&paths.settings.join(REQUEST))?;
    }
    result.map(Some)
}

fn require_writable(loaded: &Loaded) -> Result<()> {
    if loaded.writable {
        Ok(())
    } else {
        Err(tr("profile.backup.readonly").into())
    }
}

fn apply(paths: &Paths, store: &mut Store, loaded: &mut Loaded) -> Result<ImportReport> {
    let mut backup = Backup::read(&paths.settings.join(REQUEST))?;
    ensure_directory(&paths.data.join("metadata-v1"))?;
    let sessions = store.sessions();
    let revision = loaded
        .snapshot
        .revision
        .checked_add(1)
        .ok_or("Configuration revision exhausted")?;
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(problem)?
        .as_millis();
    let id = format!("{timestamp}-{revision}");
    let backups = paths.settings.join("configuration-backups");
    ensure_directory(&backups)?;
    let previous_backup = backups.join(format!("Before-import-{id}.fmbackup"));
    Backup::capture(
        paths,
        loaded.snapshot.clone(),
        &sessions,
        Activity::default(),
    )?
    .save(&previous_backup)?;

    let mut locations = Locations::new(backup.home.take());
    let (views, translations) = rebind_views(std::mem::take(&mut backup.views), &mut locations)?;
    let mut preferences = serde_json::to_value(backup.snapshot.preferences).map_err(problem)?;
    for field in [
        "navigation",
        "search_navigation",
        "collection",
        "sidebar",
        "workspace",
    ] {
        locations.references(&mut preferences[field], &translations)?;
    }
    let mut preferences = serde_json::from_value::<Preferences>(preferences).map_err(problem)?;
    if let Some(fm_settings::workspace_policy::StartupTarget::Directory(path)) =
        &mut preferences.workspace.startup
    {
        *path = locations.path(path);
    }
    let transfer = &mut preferences.transfer;
    for path in transfer
        .default_receive_dir
        .iter_mut()
        .chain(transfer.blacklist_paths.iter_mut())
        .chain(
            transfer
                .whitelist_roots
                .iter_mut()
                .map(|root| &mut root.path),
        )
    {
        *path = locations.path(path);
    }
    restore_local_settings(&mut preferences, &loaded.snapshot.preferences);
    preferences
        .extensions
        .insert(RESTORE_ID.into(), Value::String(id.clone()));
    if let Some(image) = backup.wallpaper {
        let mut material = preferences.window_material();
        material.background_image = Some(image.install(paths)?.to_string_lossy().into_owned());
        preferences.set_window_material(material);
    } else if let Some(path) = preferences.window_material().background_image {
        let mut material = preferences.window_material();
        material.background_image = Some(
            locations
                .path(Path::new(&path))
                .to_string_lossy()
                .into_owned(),
        );
        preferences.set_window_material(material);
    }
    let snapshot = Snapshot {
        schema: fm_settings::SCHEMA,
        revision,
        preferences,
    };
    fm_settings::validate_snapshot_bytes(&snapshot)?;
    sessions.install_backup_views(&views)?;

    if let Some(Value::Array(folders)) = &mut backup.folder_history {
        for folder in folders {
            if let Some(path) = folder["path"].as_str() {
                folder["path"] = Value::String(
                    locations
                        .path(Path::new(path))
                        .to_string_lossy()
                        .into_owned(),
                );
            }
        }
    }
    if let Some(positions) = &mut backup.pdf_positions {
        locations.references(positions, &BTreeMap::new())?;
    }
    let staged = tempfile::tempdir_in(&paths.settings).map_err(problem)?;
    let installed_db = if let Some(mut catalog) = backup.tags {
        catalog.rebind(|file| locations.file(file))?;
        Some(catalog.write_database(staged.path())?)
    } else {
        None
    };
    let recovery = Recovery {
        id,
        report: ImportReport {
            missing_locations: locations.missing,
            previous_backup,
        },
        original: copy_originals(paths, staged.path())?,
    };
    write_json(
        &staged.path().join("recovery.json"),
        &recovery,
        128 * 1024,
        false,
    )?;
    let recovery_dir = paths.settings.join(RECOVERY);
    let db_relative = installed_db
        .as_ref()
        .and_then(|path| path.strip_prefix(staged.path()).ok());
    let name_in_recovery = db_relative.map(|path| recovery_dir.join(path));
    fs::rename(staged.path(), &recovery_dir).map_err(problem)?;

    let publish = || -> Result<()> {
        for part in &PARTS[1..4] {
            remove_regular(&part.target(paths))?;
        }
        let database = PARTS[0].target(paths);
        if let Some(path) = name_in_recovery {
            let bytes = read_bytes(&path, TAG_DB_BYTES)?.ok_or_else(|| unusable(&path))?;
            write_bytes(&database, &bytes, true)?;
        } else {
            remove_regular(&database)?;
        }
        replace_section(
            &paths.data.join(FOLDERS_FILE),
            backup.folder_history.as_ref(),
            FOLDER_BYTES,
        )?;
        replace_section(
            &paths.settings.join(PDF_FILE),
            backup.pdf_positions.as_ref(),
            PDF_BYTES,
        )?;
        replace_section(
            &paths.data.join(ACTIVITY_FILE),
            Some(&backup.file_activity),
            ACTIVITY_BYTES,
        )?;
        store.save(&snapshot)
    };
    if let Err(error) = publish() {
        restore_originals(paths, &recovery_dir, &recovery)?;
        finish(paths, &recovery_dir)?;
        return Err(error);
    }
    loaded.snapshot = snapshot;
    finish(paths, &recovery_dir)?;
    Ok(recovery.report)
}

fn rebind_views(
    views: BTreeMap<String, ViewMemory>,
    locations: &mut Locations,
) -> Result<(BTreeMap<String, ViewMemory>, BTreeMap<String, String>)> {
    let mut installed = BTreeMap::new();
    let mut translations = BTreeMap::new();
    for (key, mut view) in views {
        view.root = locations.file(&view.root);
        for files in [&mut view.selected, &mut view.expanded, &mut view.parents] {
            let mut seen = HashSet::new();
            for file in &mut *files {
                *file = locations.file(file);
            }
            files.retain(|file| seen.insert(fm_contracts::path_key(&file.path)));
        }
        for file in [&mut view.primary, &mut view.anchor].into_iter().flatten() {
            *file = locations.file(file);
        }
        let new_key = SessionRepository::backup_key(&view)?;
        translations.insert(key, new_key.clone());
        installed.insert(new_key, view);
    }
    Ok((installed, translations))
}

fn replace_section(path: &Path, value: Option<&impl Serialize>, limit: u64) -> Result<()> {
    match value {
        Some(value) => write_json(path, value, limit, true),
        None => remove_regular(path),
    }
}

fn copy_originals(paths: &Paths, directory: &Path) -> Result<[bool; PARTS.len()]> {
    let mut original = [false; PARTS.len()];
    for (index, part) in PARTS.into_iter().enumerate() {
        if let Some(bytes) = read_bytes(&part.target(paths), part.max_size)? {
            write_bytes(&directory.join(format!("original-{index}")), &bytes, false)?;
            original[index] = true;
        }
    }
    Ok(original)
}

fn restore_originals(paths: &Paths, directory: &Path, recovery: &Recovery) -> Result<()> {
    for (index, part) in PARTS.into_iter().enumerate() {
        let target = part.target(paths);
        if recovery.original[index] {
            let original = directory.join(format!("original-{index}"));
            let bytes = read_bytes(&original, part.max_size)?.ok_or_else(|| unusable(&original))?;
            write_bytes(&target, &bytes, true)?;
        } else {
            remove_regular(&target)?;
        }
    }
    Ok(())
}

fn finish(paths: &Paths, recovery_dir: &Path) -> Result<()> {
    remove_regular(&paths.settings.join(REQUEST))?;
    let discarded = tempfile::tempdir_in(&paths.settings).map_err(problem)?;
    // Detach the complete recovery record, so interruption during temporary cleanup
    // can never leave a directory whose contents look like an incomplete restore.
    fs::rename(recovery_dir, discarded.path().join(RECOVERY)).map_err(problem)
}

fn remove_regular(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if regular(&metadata) => fs::remove_file(path).map_err(problem),
        Ok(_) => Err(unusable(path)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(problem(error)),
    }
}
