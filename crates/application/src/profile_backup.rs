//! Portable FilesMate user data. The profile owner finishes a queued restore before starting data services.
use crate::tag_metadata::profile_backup::{Catalog, DATABASE};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use fm_contracts::{LocatedFile, SavedRoot, ViewMemory};
use fm_operations::coordinator::history::HistoryEntry;
use fm_settings::{
    Loaded, Preferences, SessionRepository, Snapshot, Store, ViewReference, localization::tr,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

mod restore;
pub use restore::{
    ImportReport, apply_pending, cancel_pending, pending, queue_import, recovery_required,
};

type Result<T> = std::result::Result<T, String>;
const FORMAT: &str = "filesmate-configuration";
const VERSION: u16 = 1;
const BUNDLE_BYTES: u64 = 192 * 1024 * 1024;
const IMAGE_BYTES: u64 = 32 * 1024 * 1024;
const ACTIVITY_BYTES: u64 = 64 * 1024 * 1024;
const FOLDER_BYTES: u64 = 1024 * 1024;
const PDF_BYTES: u64 = 256 * 1024;
const ACTIVITY_LIMIT: usize = 32_768;
const ACTIVITY_FILE: &str = "imported-file-activity-v1.json";
const FOLDERS_FILE: &str = "frecency-folders.json";
const PDF_FILE: &str = "pdf-reading-positions.json";
const RESTORE_ID: &str = "profile_backup_restore_v1";
const COMPATIBILITY: &str = "migration_compat_v1";

#[derive(Clone)]
pub struct Paths {
    pub settings: PathBuf,
    pub data: PathBuf,
}

#[derive(Default)]
pub struct Activity<'a> {
    pub file_history: &'a [HistoryEntry],
    pub folder_history: Option<Value>,
    pub pdf_positions: Option<Value>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Backup {
    format: String,
    version: u16,
    #[serde(default)]
    home: Option<PathBuf>,
    snapshot: Snapshot,
    views: BTreeMap<String, ViewMemory>,
    tags: Option<Catalog>,
    folder_history: Option<Value>,
    pdf_positions: Option<Value>,
    file_activity: Vec<HistoryEntry>,
    wallpaper: Option<Image>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Image {
    content: String,
    sha256: String,
}

impl Image {
    fn load(path: &Path) -> Result<Option<Self>> {
        let Some(bytes) = read_bytes(path, IMAGE_BYTES)? else {
            return Ok(None);
        };
        Self::extension(&bytes)?;
        Ok(Some(Self {
            sha256: digest(&bytes),
            content: STANDARD.encode(bytes),
        }))
    }

    fn bytes(&self) -> Result<Vec<u8>> {
        if self.content.len() as u64 > IMAGE_BYTES.div_ceil(3) * 4 {
            return Err(tr("profile.backup.invalid_wallpaper").into());
        }
        let bytes = STANDARD
            .decode(&self.content)
            .map_err(|_| tr("profile.backup.invalid_wallpaper"))?;
        if bytes.len() as u64 > IMAGE_BYTES || digest(&bytes) != self.sha256 {
            return Err(tr("profile.backup.invalid_wallpaper").into());
        }
        Ok(bytes)
    }

    fn extension(bytes: &[u8]) -> Result<&'static str> {
        if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            return Ok("png");
        }
        if bytes.starts_with(b"\xff\xd8\xff") {
            return Ok("jpg");
        }
        if bytes.starts_with(b"BM") {
            return Ok("bmp");
        }
        if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
            return Ok("webp");
        }
        if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
            return Ok("gif");
        }
        Err(tr("profile.backup.invalid_wallpaper").into())
    }

    fn install(&self, paths: &Paths) -> Result<PathBuf> {
        let bytes = self.bytes()?;
        let extension = Self::extension(&bytes)?;
        let directory = paths.settings.join("profile-assets-v1");
        ensure_directory(&directory)?;
        let path = directory.join(format!("wallpaper-{}.{extension}", self.sha256));
        match read_bytes(&path, IMAGE_BYTES)? {
            Some(existing) if digest(&existing) != self.sha256 => {
                return Err(tr("profile.backup.invalid_wallpaper").into());
            }
            Some(_) => {}
            None => write_bytes(&path, &bytes, false)?,
        }
        Ok(path)
    }
}

impl Backup {
    pub fn capture(
        paths: &Paths,
        mut snapshot: Snapshot,
        sessions: &SessionRepository,
        activity: Activity<'_>,
    ) -> Result<Self> {
        strip_local_settings(&mut snapshot.preferences);
        let mut views = BTreeMap::new();
        for key in referenced_views(&snapshot) {
            let view = sessions.load(&ViewReference {
                key: Some(key.clone()),
                notice: None,
            })?;
            views.insert(key, view);
        }
        let wallpaper = snapshot
            .preferences
            .window_material()
            .background_image
            .map(|name| Image::load(Path::new(&name)))
            .transpose()?
            .flatten();
        let mut file_activity = read_activity(paths)?;
        let journals = crate::history_runtime::read_history_directory(
            &paths.data.join("operations-v1"),
            || false,
        )?;
        extend_activity(
            &mut file_activity,
            journals
                .into_iter()
                .filter_map(|(_, review)| review.snapshot)
                .flat_map(|snapshot| snapshot.recent)
                .chain(activity.file_history.iter().cloned()),
        );
        let backup = Self {
            format: FORMAT.into(),
            version: VERSION,
            home: home(),
            snapshot,
            views,
            tags: Catalog::capture(&paths.data)?,
            folder_history: match activity.folder_history {
                Some(value) => Some(value),
                None => read_json(&paths.data.join(FOLDERS_FILE), FOLDER_BYTES)?,
            },
            pdf_positions: match activity.pdf_positions {
                Some(value) => Some(value),
                None => read_json(&paths.settings.join(PDF_FILE), PDF_BYTES)?,
            },
            file_activity,
            wallpaper,
        };
        backup.validate()?;
        Ok(backup)
    }

    pub fn read(path: &Path) -> Result<Self> {
        let bytes =
            read_bytes(path, BUNDLE_BYTES)?.ok_or_else(|| tr("profile.backup.invalid_file"))?;
        let backup: Self =
            serde_json::from_slice(&bytes).map_err(|_| tr("profile.backup.invalid_file"))?;
        backup.validate()?;
        Ok(backup)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        self.validate()?;
        write_json(path, self, BUNDLE_BYTES, true)
    }

    fn validate(&self) -> Result<()> {
        if self.format != FORMAT
            || self.version != VERSION
            || !(1..=fm_settings::SCHEMA).contains(&self.snapshot.schema)
        {
            return Err(tr("profile.backup.incompatible").into());
        }
        fm_settings::validate_snapshot_bytes(&self.snapshot)?;
        let refs = referenced_views(&self.snapshot);
        if refs.len() != self.views.len()
            || refs.len() > 4096
            || !refs.iter().all(|key| self.views.contains_key(key))
        {
            return Err(tr("profile.backup.invalid_views").into());
        }
        for (key, memory) in &self.views {
            if SessionRepository::backup_key(memory)? != *key {
                return Err(tr("profile.backup.invalid_views").into());
            }
        }
        if let Some(catalog) = &self.tags {
            catalog.validate()?;
        }
        if let Some(value) = &self.folder_history {
            let entries = value
                .as_array()
                .ok_or_else(|| tr("profile.backup.invalid_history"))?;
            if entries.len() > 200
                || entries.iter().any(|entry| {
                    entry["path"]
                        .as_str()
                        .is_none_or(|s| !Path::new(s).is_absolute())
                        || entry["visits"]
                            .as_f64()
                            .is_none_or(|n| !n.is_finite() || n < 0.)
                        || entry["last_ts"].as_u64().is_none()
                })
            {
                return Err(tr("profile.backup.invalid_history").into());
            }
        }
        if let Some(value) = &self.pdf_positions
            && (value["schema"].as_u64() != Some(1)
                || value["entries"].as_array().is_none_or(|x| x.len() > 32))
        {
            return Err(tr("profile.backup.invalid_history").into());
        }
        if self.file_activity.len() > ACTIVITY_LIMIT
            || serde_json::to_vec(&self.file_activity)
                .map_err(problem)?
                .len() as u64
                > ACTIVITY_BYTES
        {
            return Err(tr("profile.backup.invalid_history").into());
        }
        if let Some(image) = &self.wallpaper {
            Image::extension(&image.bytes()?)?;
        }
        Ok(())
    }
}

pub fn read_activity(paths: &Paths) -> Result<Vec<HistoryEntry>> {
    Ok(read_json(&paths.data.join(ACTIVITY_FILE), ACTIVITY_BYTES)?.unwrap_or_default())
}

fn extend_activity(
    destination: &mut Vec<HistoryEntry>,
    source: impl IntoIterator<Item = HistoryEntry>,
) {
    destination.extend(source);
    destination.sort_by_key(|entry| std::cmp::Reverse(entry.recorded_at_ms.unwrap_or(0)));
    let mut seen = HashSet::new();
    destination.retain(|entry| seen.insert(serde_json::to_string(entry).unwrap_or_default()));
}

fn referenced_views(snapshot: &Snapshot) -> HashSet<String> {
    let mut keys = snapshot.preferences.navigation.referenced_views();
    keys.extend(snapshot.preferences.search_navigation.referenced_views());
    keys
}

fn strip_local_settings(prefs: &mut Preferences) {
    for field in [
        RESTORE_ID,
        COMPATIBILITY,
        fm_settings::runtime_preferences::DESKTOP_RECYCLE_BIN,
    ] {
        prefs.extensions.remove(field);
    }
    let transfer = &mut prefs.transfer;
    transfer.pin.clear();
    transfer.trusted_peers.clear();
    transfer.default_target_peer_id = None;
    transfer.recent_custom_targets.clear();
    for server in &mut transfer.webdav_servers {
        server.encrypted_password.clear();
    }
    for server in &mut transfer.sftp_servers {
        server.identity_file = None;
    }
}

fn restore_local_settings(imported: &mut Preferences, local: &Preferences) {
    strip_local_settings(imported);
    // A backup cannot grant permission to run an executable on this machine.
    for tool in &mut imported.external_tools {
        tool.enabled = false;
    }
    let old = &local.transfer;
    let transfer = &mut imported.transfer;
    transfer.pin.clone_from(&old.pin);
    transfer.trusted_peers.clone_from(&old.trusted_peers);
    transfer
        .default_target_peer_id
        .clone_from(&old.default_target_peer_id);
    transfer
        .recent_custom_targets
        .clone_from(&old.recent_custom_targets);
    if transfer.require_pin && transfer.pin.is_empty() {
        transfer.enabled = false;
    }
    for server in &mut transfer.webdav_servers {
        if let Some(current) = old
            .webdav_servers
            .iter()
            .find(|current| current.url == server.url && current.username == server.username)
        {
            server
                .encrypted_password
                .clone_from(&current.encrypted_password);
        }
    }
    for server in &mut transfer.sftp_servers {
        if let Some(current) = old.sftp_servers.iter().find(|current| {
            current.host == server.host
                && current.port == server.port
                && current.username == server.username
        }) {
            server.identity_file.clone_from(&current.identity_file);
        }
    }
    for field in [
        COMPATIBILITY,
        fm_settings::runtime_preferences::DESKTOP_RECYCLE_BIN,
    ] {
        if let Some(value) = local.extensions.get(field) {
            imported.extensions.insert(field.into(), value.clone());
        }
    }
}

fn home() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

struct Locations {
    home: Option<(PathBuf, PathBuf)>,
    known: HashMap<PathBuf, Option<LocatedFile>>,
    missing: usize,
}

impl Locations {
    fn new(source: Option<PathBuf>) -> Self {
        Self {
            home: source.filter(|p| p.is_absolute()).zip(home()),
            known: HashMap::new(),
            missing: 0,
        }
    }

    fn path(&self, path: &Path) -> PathBuf {
        if let Some((source, destination)) = &self.home {
            let mut rest = path.components();
            if source.components().all(|expected| {
                rest.next()
                    .is_some_and(|part| part.as_os_str().eq_ignore_ascii_case(expected.as_os_str()))
            }) {
                return destination.join(rest.as_path());
            }
        }
        path.to_owned()
    }

    fn locate(&mut self, path: &Path) -> Option<LocatedFile> {
        if let Some(cached) = self.known.get(path) {
            return cached.clone();
        }
        // A mapped/network path stays in the backup as a reference for its usual navigation flow.
        let parsed = path.components().next();
        let local = matches!(parsed, Some(std::path::Component::Prefix(prefix))
            if matches!(prefix.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)));
        let result = if local
            && path.is_absolute()
            && !fm_platform_windows::thumbnail_preview::network_volume(path)
        {
            fm_platform_windows::locate(path).ok()
        } else {
            None
        };
        if result.is_none() {
            self.missing += 1;
        }
        self.known.insert(path.to_owned(), result.clone());
        result
    }

    fn file(&mut self, file: &LocatedFile) -> LocatedFile {
        let path = self.path(&file.path);
        self.locate(&path)
            .unwrap_or(LocatedFile { id: file.id, path })
    }

    fn references(&mut self, value: &mut Value, keys: &BTreeMap<String, String>) -> Result<()> {
        match value {
            Value::Object(object) if object.contains_key("path") && object.contains_key("id") => {
                if let Ok(mut saved) =
                    serde_json::from_value::<SavedRoot>(Value::Object(object.clone()))
                {
                    saved.path = self.path(&saved.path);
                    if let Some(file) = self.locate(&saved.path) {
                        saved.id = Some(file.id);
                        saved.path = file.path;
                    }
                    let encoded = serde_json::to_value(saved).map_err(problem)?;
                    object.insert("path".into(), encoded["path"].clone());
                    object.insert("id".into(), encoded["id"].clone());
                }
            }
            Value::Object(object) => {
                for (name, field) in object {
                    if name == "view"
                        && let Some(key) = field["key"].as_str().and_then(|key| keys.get(key))
                    {
                        field["key"] = Value::String(key.clone());
                    }
                    self.references(field, keys)?;
                }
            }
            Value::Array(items) => {
                for item in items {
                    self.references(item, keys)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

fn problem(error: impl std::fmt::Display) -> String {
    error.to_string()
}
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn regular(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    metadata.is_file() && metadata.file_attributes() & 0x400 == 0
}

fn ensure_directory(path: &Path) -> Result<()> {
    fs::create_dir_all(path).map_err(problem)?;
    use std::os::windows::fs::MetadataExt;
    let metadata = fs::symlink_metadata(path).map_err(problem)?;
    if !metadata.is_dir() || metadata.file_attributes() & 0x400 != 0 {
        return Err(unusable(path));
    }
    Ok(())
}

fn read_bytes(path: &Path, limit: u64) -> Result<Option<Vec<u8>>> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(problem(error)),
    };
    if !regular(&metadata) || metadata.len() > limit {
        return Err(unusable(path));
    }
    let source = fm_platform_windows::source_lease(path, false).map_err(problem)?;
    if !regular(&source.metadata().map_err(problem)?) {
        return Err(unusable(path));
    }
    let mut bytes = Vec::new();
    source
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(problem)?;
    if bytes.len() as u64 > limit {
        return Err(unusable(path));
    }
    Ok(Some(bytes))
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path, limit: u64) -> Result<Option<T>> {
    read_bytes(path, limit)?
        .map(|bytes| serde_json::from_slice(&bytes).map_err(problem))
        .transpose()
}

fn atomic_file(
    path: &Path,
    replace: bool,
    emit: impl FnOnce(&mut File) -> Result<()>,
) -> Result<()> {
    let parent = path.parent().ok_or_else(|| unusable(path))?;
    if !path.is_absolute() {
        return Err(unusable(path));
    }
    if replace
        && let Ok(metadata) = fs::symlink_metadata(path)
        && !regular(&metadata)
    {
        return Err(unusable(path));
    }
    let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(problem)?;
    emit(temp.as_file_mut())?;
    temp.as_file().sync_all().map_err(problem)?;
    if replace {
        temp.persist(path).map_err(problem)?;
    } else {
        temp.persist_noclobber(path).map_err(problem)?;
    }
    Ok(())
}

fn write_bytes(path: &Path, bytes: &[u8], replace: bool) -> Result<()> {
    atomic_file(path, replace, |file| file.write_all(bytes).map_err(problem))
}

fn write_json<T: Serialize>(path: &Path, value: &T, limit: u64, replace: bool) -> Result<()> {
    atomic_file(path, replace, |file| {
        let mut writer = io::BufWriter::new(&mut *file);
        serde_json::to_writer(&mut writer, value).map_err(problem)?;
        writer.flush().map_err(problem)?;
        drop(writer);
        if file.metadata().map_err(problem)?.len() > limit {
            return Err(tr("profile.backup.backup_size").into());
        }
        Ok(())
    })
}

fn unusable(path: &Path) -> String {
    fm_settings::localization::format(
        "profile.backup.invalid_location",
        &[("path", path.display().to_string())],
    )
}
