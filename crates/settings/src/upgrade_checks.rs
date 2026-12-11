//! Cooperative stop/inspection interfaces for explicit synthetic profile copies.
//! These APIs neither stop a process nor grant permission to perform a live upgrade.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, Metadata, OpenOptions},
    io::Read,
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Component, Path, PathBuf},
    sync::Arc,
};

pub const FIXTURE_MARKER: &str = ".filesmate-upgrade-fixture.json";
pub const STOP_GATE: &str = "upgrade-gate-v1.lock";
const MAX_DEPTH: usize = 64;
const MAX_VIEWS: usize = 128;
const MAX_VIEW_BYTES: usize = 16 * 1024 * 1024;
const OPEN_REPARSE: u32 = 0x00200000;
const BACKUP_SEMANTICS: u32 = 0x02000000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Marker {
    schema_version: u16,
    fixture_only: bool,
    nonce: String,
}
struct ScopeInner {
    root: PathBuf,
    nonce: String,
    _leases: Vec<File>,
}
#[derive(Clone)]
pub struct FixtureScope(Arc<ScopeInner>);
pub struct RuntimePermit {
    _scope: Arc<ScopeInner>,
    _gate: File,
}
pub struct UpgradePermit {
    scope: Arc<ScopeInner>,
    _gate: File,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeHealthEvidence {
    pub schema_version: u16,
    pub fixture_only: bool,
    pub fixture_nonce: String,
    pub settings_sha256: String,
    pub native_schema: u16,
    pub revision: u64,
    pub checked_views: Vec<String>,
    pub cooperative_gate_held: bool,
    pub store_owner_lock_reserved: bool,
    pub saved_identities_rebound: bool,
    pub product_startup_integrated: bool,
    pub live_upgrade_ready: bool,
}
pub struct NativeHealthLease<'a> {
    evidence: NativeHealthEvidence,
    _upgrade: &'a UpgradePermit,
    _leases: Vec<File>,
}
impl NativeHealthLease<'_> {
    pub fn evidence(&self) -> &NativeHealthEvidence {
        &self.evidence
    }
}

fn ordinary(meta: &Metadata, directory: bool) -> Result<(), String> {
    if meta.file_attributes() & 0x400 != 0
        || if directory {
            !meta.is_dir()
        } else {
            !meta.is_file()
        }
    {
        return Err("Upgrade checks require ordinary, non-reparse fixture paths".into());
    }
    Ok(())
}
fn absolute(path: &Path) -> Result<(), String> {
    if !path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, Component::ParentDir))
    {
        return Err("Upgrade fixture root must be absolute without parent traversal".into());
    }
    Ok(())
}
fn relative(path: &Path) -> Result<(), String> {
    if path.as_os_str().is_empty()
        || path
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
        || path.components().count() > MAX_DEPTH
    {
        return Err("Upgrade inspection path must stay inside the fixture root".into());
    }
    for component in path.components() {
        let Component::Normal(name) = component else {
            unreachable!()
        };
        let text = name.to_str().ok_or("Non-Unicode fixture component")?;
        if text.contains(':') || text.ends_with('.') || text.ends_with(' ') {
            return Err("Ambiguous upgrade fixture component".into());
        }
    }
    Ok(())
}
fn directories(path: &Path) -> Result<Vec<File>, String> {
    absolute(path)?;
    let mut ancestors: Vec<_> = path.ancestors().collect();
    if ancestors.len() > MAX_DEPTH {
        return Err("Upgrade fixture ancestor budget exceeded".into());
    }
    ancestors.reverse();
    let mut leases = Vec::new();
    for ancestor in ancestors {
        let file = OpenOptions::new()
            .read(true)
            .share_mode(3)
            .custom_flags(BACKUP_SEMANTICS | OPEN_REPARSE)
            .open(ancestor)
            .map_err(|error| error.to_string())?;
        ordinary(&file.metadata().map_err(|error| error.to_string())?, true)?;
        leases.push(file);
    }
    Ok(leases)
}
#[repr(C)]
#[derive(Default)]
struct Information {
    attributes: u32,
    creation: [u32; 2],
    access: [u32; 2],
    write: [u32; 2],
    volume: u32,
    size_high: u32,
    size_low: u32,
    links: u32,
    index_high: u32,
    index_low: u32,
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetFileInformationByHandle(
        handle: *mut std::ffi::c_void,
        information: *mut Information,
    ) -> i32;
}
fn single_link(file: &File) -> Result<(), String> {
    let mut information = Information::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut information) } == 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    if information.links != 1 {
        return Err("Hard-linked upgrade fixture file rejected".into());
    }
    Ok(())
}
fn read_lease(path: &Path, limit: usize) -> Result<(File, Vec<u8>), String> {
    let mut file = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .custom_flags(OPEN_REPARSE)
        .open(path)
        .map_err(|error| error.to_string())?;
    let meta = file.metadata().map_err(|error| error.to_string())?;
    ordinary(&meta, false)?;
    single_link(&file)?;
    if meta.len() > limit as u64 {
        return Err("Upgrade inspection file exceeds budget".into());
    }
    let mut bytes = Vec::new();
    Read::by_ref(&mut file)
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() > limit || bytes.len() as u64 != meta.len() {
        return Err("Upgrade inspection file changed or exceeded budget".into());
    }
    Ok((file, bytes))
}
impl FixtureScope {
    /// The marker is an explicit fixture boundary, not a security credential or live-upgrade approval.
    pub fn open(root: PathBuf, nonce: &str, fixture_only: bool) -> Result<Self, String> {
        if !fixture_only
            || nonce.len() != 64
            || !nonce
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        {
            return Err("Only explicitly marked fixture checks are implemented".into());
        }
        let mut leases = directories(&root)?;
        let (marker_file, bytes) = read_lease(&root.join(FIXTURE_MARKER), 4096)?;
        let marker: Marker = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
        if marker.schema_version != 1 || !marker.fixture_only || marker.nonce != nonce {
            return Err("Upgrade fixture marker mismatch".into());
        }
        leases.push(marker_file);
        Ok(Self(Arc::new(ScopeInner {
            root,
            nonce: nonce.into(),
            _leases: leases,
        })))
    }
    fn gate(&self, upgrade: bool) -> Result<File, String> {
        // Open an existing, empty gate only. Merely checking never initializes a live profile.
        let file = OpenOptions::new()
            .read(true)
            .write(upgrade)
            .share_mode(if upgrade { 0 } else { 1 })
            .custom_flags(OPEN_REPARSE)
            .open(self.0.root.join(STOP_GATE))
            .map_err(|error| format!("Cooperative stop gate unavailable: {error}"))?;
        let meta = file.metadata().map_err(|error| error.to_string())?;
        ordinary(&meta, false)?;
        single_link(&file)?;
        if meta.len() != 0 {
            return Err("Upgrade fixture gate must be empty".into());
        }
        Ok(file)
    }
    /// A participating process must keep this permit for its entire profile access lifetime.
    pub fn try_runtime(&self) -> Result<RuntimePermit, String> {
        Ok(RuntimePermit {
            _scope: self.0.clone(),
            _gate: self.gate(false)?,
        })
    }
    /// Fails while a participant is running; holding it prevents new participating starts.
    pub fn try_upgrade(&self) -> Result<UpgradePermit, String> {
        Ok(UpgradePermit {
            scope: self.0.clone(),
            _gate: self.gate(true)?,
        })
    }
}
impl UpgradePermit {
    /// Read-only native validation. Leases keep settings and referenced sessions stable until dropped.
    pub fn inspect_native(
        &self,
        settings_relative: &Path,
    ) -> Result<NativeHealthLease<'_>, String> {
        relative(settings_relative)?;
        let directory = self.scope.root.join(settings_relative);
        let mut leases = directories(&directory)?;
        let owner = directory.join("owner.lock");
        let owner_reserved = match std::fs::symlink_metadata(&owner) {
            Ok(_) => {
                let (file, _) = read_lease(&owner, 4096)?;
                leases.push(file);
                true
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => return Err(error.to_string()),
        };
        let (settings_file, bytes) =
            read_lease(&directory.join("settings.json"), crate::LIMIT as usize)?;
        let snapshot: crate::Snapshot =
            serde_json::from_value(crate::json(&bytes)?).map_err(|error| error.to_string())?;
        if snapshot.schema != crate::SCHEMA {
            return Err(
                "Health inspection requires current native output; no schema conversion performed"
                    .into(),
            );
        }
        snapshot.preferences.validate()?;
        let mut roots = std::collections::HashMap::<String, Vec<fm_contracts::SavedRoot>>::new();
        for navigation in [
            &snapshot.preferences.navigation,
            &snapshot.preferences.search_navigation,
        ] {
            for tab in navigation.tabs.iter().chain(navigation.closed.iter().map(|closed| &closed.tab)) {
                for point in std::iter::once(tab.point())
                    .chain(tab.back.iter().cloned())
                    .chain(tab.forward.iter().cloned())
                {
                    if let Some(key) = point.view.and_then(|view| view.key) {
                        roots.entry(key).or_default().push(point.directory);
                    }
                }
            }
        }
        let views: std::collections::HashSet<_> = roots.keys().cloned().collect();
        if views.len() > MAX_VIEWS {
            return Err("Upgrade health view-count budget exceeded".into());
        }
        let mut keys: Vec<_> = views.into_iter().collect();
        keys.sort();
        let mut total = 0usize;
        if !keys.is_empty() {
            leases.extend(directories(&directory.join("sessions-v1"))?);
        }
        for key in &keys {
            let (file, view_bytes) = read_lease(
                &directory.join("sessions-v1").join(format!("{key}.json")),
                fm_contracts::VIEW_MEMORY_BYTES,
            )?;
            total = total
                .checked_add(view_bytes.len())
                .ok_or("Upgrade health byte count overflow")?;
            if total > MAX_VIEW_BYTES {
                return Err("Upgrade health view-byte budget exceeded".into());
            }
            if format!("{:x}", Sha256::digest(&view_bytes)) != *key {
                return Err("Upgrade health session content hash mismatch".into());
            }
            let memory: fm_contracts::ViewMemory =
                serde_json::from_slice(&view_bytes).map_err(|error| error.to_string())?;
            memory.validate()?;
            if roots[key]
                .iter()
                .any(|root| root.id != Some(memory.root.id) || root.path != memory.root.path)
            {
                return Err(
                    "Upgrade health session root binding is mismatched or unverified".into(),
                );
            }
            leases.push(file);
        }
        let evidence = NativeHealthEvidence {
            schema_version: 1,
            fixture_only: true,
            fixture_nonce: self.scope.nonce.clone(),
            settings_sha256: format!("{:x}", Sha256::digest(&bytes)),
            native_schema: snapshot.schema,
            revision: snapshot.revision,
            checked_views: keys,
            cooperative_gate_held: true,
            store_owner_lock_reserved: owner_reserved,
            saved_identities_rebound: false,
            product_startup_integrated: false,
            live_upgrade_ready: false,
        };
        leases.push(settings_file);
        Ok(NativeHealthLease {
            evidence,
            _upgrade: self,
            _leases: leases,
        })
    }
}
