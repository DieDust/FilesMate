//! Explicit, detached wayfinding commit. No normal launch or installer calls this API.
use super::{admit, digest, error, health, lease, IdentityLease, Reference, Result, Witness};
use super::import_gate::{self, Gate};
pub use super::import_gate::Status;
use fm_settings::{profile_paths::{self, Mode, Plan, Request, RequestedMode}, Loaded, Store};
use std::{
    fs::{self, File, OpenOptions}, io::{self, Read, Write}, os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

const SETTINGS_LIMIT: u64 = 1 << 20;
const TAG_LIMIT: u64 = 64 << 20;
const TAG_NAMES: [&str; 3] = ["tags.sqlite3-wal", "tags.sqlite3-shm", "tags.sqlite3-journal"];

/// The pre-existing *native* profile receipt, captured during explicit review.
/// Appearance already in current Rust settings is preserved, not imported from C#.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Baseline {
    pub settings_sha256: String,
    pub native_tags_sha256: Option<String>,
}

fn existing(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(error(e)),
    }
}

fn owner(path: &Path) -> Result<File> {
    let file = OpenOptions::new().read(true).share_mode(0).custom_flags(0x00200000)
        .open(path.join("owner.lock")).map_err(|e| format!("Close the native profile before attempting import: {e}"))?;
    lease::ordinary_file(&file)?;
    Ok(file)
}

fn read_held(path: &Path, limit: u64) -> Result<(File, Vec<u8>)> {
    let file = fm_platform_windows::source_lease(path, false).map_err(error)?;
    lease::ordinary_file(&file)?;
    if file.metadata().map_err(error)?.len() > limit { return Err("Native input exceeds staging budget".into()); }
    let mut out = Vec::new();
    (&file).take(limit + 1).read_to_end(&mut out).map_err(error)?;
    if out.len() as u64 > limit { return Err("Native input exceeds staging budget".into()); }
    Ok((file, out))
}

fn copy_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path).map_err(error)?;
    file.write_all(bytes).and_then(|_| file.sync_all()).map_err(error)
}

fn no_tag_sidecars(data: &Path) -> Result<()> {
    for name in TAG_NAMES {
        if existing(&data.join("metadata-v1").join(name))? {
            return Err("Native tags have a WAL/SHM/journal; close cleanly and obtain a new review".into());
        }
    }
    Ok(())
}

struct Base {
    _dirs: Vec<File>, _owner: File, _settings: File, _tag: Option<File>,
    settings: Vec<u8>, tags: Option<Vec<u8>>,
}
impl Base {
    fn hold(plan: &Plan) -> Result<Self> {
        if plan.mode != Mode::Explicit {
            return Err("Only an explicitly named, stopped native baseline can be selected".into());
        }
        let mut dirs = lease::directories(&plan.data_directory)?;
        dirs.extend(lease::directories(&plan.settings_directory)?);
        let owner = owner(&plan.settings_directory)?;
        let (settings, bytes) = read_held(&plan.settings_directory.join("settings.json"), SETTINGS_LIMIT)?;
        plan.admit_startup(None)?;
        let snapshot = plan.validate_prepared_settings()?;
        if Reference::from_preferences(&snapshot.preferences)?.is_some()
            || !snapshot.preferences.navigation.referenced_views().is_empty()
            || !snapshot.preferences.search_navigation.referenced_views().is_empty()
        {
            // This narrow copier does not clone the compatibility/session object graphs.
            return Err("This baseline references existing compatibility or session files; keep using it unchanged".into());
        }
        let metadata = plan.data_directory.join("metadata-v1");
        if existing(&metadata)? { dirs.extend(lease::directories(&metadata)?); }
        no_tag_sidecars(&plan.data_directory)?;
        let db = metadata.join("tags.sqlite3");
        let (tag, tags) = if existing(&db)? {
            let (tag, tags) = read_held(&db, TAG_LIMIT)?;
            // Health checks inspect a bounded scratch copy, not the live input via SQLite.
            health::inspect_existing_tags(&plan.data_directory)?;
            (Some(tag), Some(tags))
        } else { (None, None) };
        no_tag_sidecars(&plan.data_directory)?;
        Ok(Self { _dirs: dirs, _owner: owner, _settings: settings, _tag: tag, settings: bytes, tags })
    }
    fn receipt(&self) -> Baseline {
        Baseline { settings_sha256: digest(&self.settings), native_tags_sha256: self.tags.as_deref().map(digest) }
    }
    fn seed(&self, development_profile: &Plan) -> Result<()> {
        fs::create_dir(&development_profile.settings_directory).map_err(error)?;
        copy_new(&development_profile.settings_directory.join("settings.json"), &self.settings)?;
        if let Some(tags) = &self.tags {
            let directory = development_profile.data_directory.join("metadata-v1");
            fs::create_dir(&directory).map_err(error)?;
            copy_new(&directory.join("tags.sqlite3"), tags)?;
        }
        Ok(())
    }
}

fn compare_paths(left: &Path, right: &Path) -> bool {
    fn key(p: &Path) -> String {
        p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase()
    }
    let a = key(left); let b = key(right);
    a == b || a.starts_with(&format!("{b}\\")) || b.starts_with(&format!("{a}\\"))
}

pub fn review_native_baseline(explicit: &Plan) -> Result<Baseline> { Ok(Base::hold(explicit)?.receipt()) }

pub fn attempt_status(parent: &Path, attempt: &str, reviewed_sha256: &str) -> Result<Status> {
    let _dirs = lease::directories(parent)?;
    let root = import_gate::slot(parent, attempt, reviewed_sha256).map_err(error)?;
    if existing(&root)? { let _dirs = lease::directories(&root)?; return import_gate::status(&root, attempt, reviewed_sha256).map_err(error); }
    Ok(Status::Missing)
}

/// Build using the already reviewed metadata-only decoder/merger and current
/// selection witnesses. That merger must recheck its own envelope digest, use
/// only confirmed choices and finish/close every tag writer before returning.
/// It receives only paths to the new profile. The digest binds its reviewed
/// envelope, file choices and baseline receipt at the calling UI or tool.
/// This is not an active profile selector; old routes never change.
pub fn stage_explicit_import<T>(
    parent: &Path, attempt: &str, reviewed_sha256: &str, envelope_sha256: &str,
    baseline: Option<(&Plan, &Baseline)>, choices: &[Witness], merge: impl FnOnce(&Plan, &mut Store, &Loaded) -> Result<T>,
) -> Result<(Plan, T)> {
    if !super::valid_key(envelope_sha256) || choices.len() > 4096 {
        return Err("Invalid detached envelope digest or explicit selection budget exceeded".into());
    }
    let _parent = lease::directories(parent)?;
    let slot = import_gate::slot(parent, attempt, reviewed_sha256).map_err(error)?;
    let base = match baseline {
        None => None,
        Some((source, reviewed)) => {
            let base = Base::hold(source)?;
            // Canonicalizing existing parents also resolves device-letter aliases.
            let target = fs::canonicalize(parent).map_err(error)?.join(slot.file_name().ok_or("Invalid attempt slot")?);
            for source_root in [&source.data_directory, &source.settings_directory] {
                if compare_paths(&fs::canonicalize(source_root).map_err(error)?, &target) {
                    return Err("Detached import would overlap its retained native profile".into());
                }
            }
            if &base.receipt() != reviewed { return Err("Native settings or tags changed; request a new review".into()); }
            Some(base)
        }
    };

    let gate = Gate::begin(parent, attempt, reviewed_sha256).map_err(error)?;
    let _root = lease::directories(gate.root())?;
    let plan = profile_paths::resolve(&parent.join("FilesMate.exe"), &Request {
        mode: RequestedMode::Auto, data_override: Some(gate.root().to_owned()),
        settings_override: None, local_app_data: None,
    })?;
    if let Some(base) = &base { base.seed(&plan)?; }
    let (mut store, loaded) = Store::open(plan.settings_directory.clone(), None)?;
    if !loaded.writable { return Err("Detached native store is not writable".into()); }
    // Both stores may change here. No normal host can see either in this slot yet.
    let result = merge(&plan, &mut store, &loaded)?;

    let settings_path = plan.settings_directory.join("settings.json");
    let (settings_lease, _) = read_held(&settings_path, SETTINGS_LIMIT)?;
    let snapshot = plan.validate_prepared_settings()?;
    let state = admit(&plan.data_directory, &snapshot.preferences)?
        .ok_or("No reviewed compatibility state was persisted in this attempt")?;
    if state.origin.snapshot_sha256 != envelope_sha256 {
        return Err("The saved compatibility state does not identify the reviewed metadata envelope".into());
    }
    // Guard native tags even for a bookmark-only seed with an existing tag catalog.
    let metadata = plan.data_directory.join("metadata-v1");
    no_tag_sidecars(&plan.data_directory)?;
    let tag_file = metadata.join("tags.sqlite3");
    let (_tag_dir, _tag_lease) = if existing(&tag_file)? {
        let dir = lease::directories(&metadata)?;
        let db = fm_platform_windows::source_lease(&tag_file, false).map_err(error)?;
        lease::ordinary_file(&db)?;
        health::inspect_existing_tags(&plan.data_directory)?;
        no_tag_sidecars(&plan.data_directory)?;
        (Some(dir), Some(db))
    } else { (None, None) };
    let identity_leases = choices.iter().map(IdentityLease::reopen).collect::<Result<Vec<_>>>()?;
    for lease in &identity_leases { lease.check()?; }

    // Store holds exclusive owner.lock. Settings, tag DB and selected file
    // identities remain leased across this one marker replacement.
    gate.commit().map_err(error)?;
    drop((identity_leases, _tag_dir, _tag_lease, settings_lease, store, base));
    Ok((plan, result))
}


#[cfg(test)]
#[path = "isolated_import_tests.rs"]
mod tests;
