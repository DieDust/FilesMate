//! Bounded replacement safety copies. Reuses Coordinator::copy_stage and its verification.
//! No version policy, custom destinations, scheduling, automatic cleanup, or configuration-backup access.
use super::*;
pub const DIRECTORY: &str = ".filesmate-backups";
pub const LEDGER_DIRECTORY: &str = "replacement-backup-ledger";
mod ledger;
pub use ledger::{BudgetUsage, inspect_budget};
const OWNER: &str = "owner.json";
pub const MAX_RETAINED_FILES: usize = 256;
pub const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_TOTAL_BYTES: u64 = 256 * 1024 * 1024;
const RECORD_BYTES: u64 = 3 * 1024 * 1024;
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BackupArtifact {
    pub operation: u64,
    pub source: LocatedFile,
    pub container: LocatedFile,
    pub payload: Option<LocatedFile>,
    pub bytes: u64,
    pub reserved_bytes: u64,
    pub complete: bool,
}
pub(super) struct Run {
    pub operation: u64,
    pub artifacts: Vec<BackupArtifact>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ownership {
    schema: u16,
    parent: LocatedFile,
    directory: LocatedFile,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pending {
    schema: u16,
    operation: u64,
    source: LocatedFile,
    container: LocatedFile,
    bytes: u64,
    reserved_bytes: u64,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Complete {
    schema: u16,
    artifact: BackupArtifact,
    #[serde(with = "stamp_receipt")]
    tree: Vec<Stamp>,
}
#[derive(Clone, Debug)]
pub struct RetainedUsage {
    pub entries: Vec<BackupArtifact>,
    pub reserved_bytes: u64,
    pub at_capacity: bool,
}
fn read_json<T: for<'a> Deserialize<'a>>(path: &Path) -> io::Result<T> {
    let meta = fs::symlink_metadata(path)?;
    if reparse(&meta) || !meta.is_file() || meta.len() > RECORD_BYTES {
        return Err(error("Backup receipt is not a bounded regular file"));
    }
    let mut file = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .custom_flags(0x00200000)
        .open(path)?;
    if reparse(&file.metadata()?) || !file.metadata()?.is_file() {
        return Err(error("Backup receipt reparse race rejected"));
    }
    if file.metadata()?.len() > RECORD_BYTES {
        return Err(error("Backup receipt grew beyond its budget"));
    }
    let mut bytes = Vec::new();
    (&mut file).take(RECORD_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > RECORD_BYTES {
        return Err(error("Backup receipt exceeds budget"));
    }
    serde_json::from_slice(&bytes).map_err(io::Error::other)
}
fn write_new(path: &Path, value: &impl Serialize) -> io::Result<()> {
    let bytes = serde_json::to_vec(value).map_err(io::Error::other)?;
    if bytes.len() as u64 > RECORD_BYTES {
        return Err(error("Backup receipt exceeds budget"));
    }
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .share_mode(1)
        .open(path)?;
    file.write_all(&bytes)?;
    file.sync_all()
}
fn source_key(file: &LocatedFile) -> String {
    format!("{:x}", Sha256::digest(path_key(&file.path).as_bytes()))
}
fn own_root(parent: &LocatedFile, directory: &LocatedFile) -> io::Result<()> {
    platform::verify(parent)?;
    platform::verify(directory)?;
    platform::private_directory::verify(&directory.path)?;
    if reparse(&fs::symlink_metadata(&directory.path)?) {
        return Err(error("Reparse backup directory rejected"));
    }
    let owner: Ownership = read_json(&directory.path.join(OWNER))?;
    if owner.schema != 1 || owner.parent != *parent || owner.directory != *directory {
        return Err(error(
            "Backup directory ownership or parent identity changed",
        ));
    }
    Ok(())
}
fn scan(parent: &LocatedFile, directory: &LocatedFile) -> io::Result<Vec<Pending>> {
    own_root(parent, directory)?;
    let mut found = Vec::new();
    for entry in fs::read_dir(&directory.path)? {
        let entry = entry?;
        if entry.file_name() == OWNER || entry.file_name() == "lock" {
            continue;
        }
        if found.len() >= MAX_RETAINED_FILES {
            return Err(error(
                "Backup inventory budget reached; retained versions were not cleaned",
            ));
        }
        let meta = fs::symlink_metadata(entry.path())?;
        if reparse(&meta) || !meta.is_dir() {
            return Err(error(
                "Unrecognized entry in backup directory; inspect without automatic cleanup",
            ));
        }
        let container = platform::locate(&entry.path())?;
        let _lease = platform::directory_lease(&container.path)?;
        let pending: Pending = read_json(&entry.path().join("pending.json"))?;
        let key = source_key(&pending.source);
        let name = entry.file_name();
        if pending.schema != 1
            || pending.container != container
            || pending.reserved_bytes > MAX_FILE_BYTES
            || pending.bytes > pending.reserved_bytes
            || pending.source.path.parent() != Some(parent.path.as_path())
            || !name.to_string_lossy().starts_with(&format!("{key}-"))
        {
            return Err(error(
                "Backup retained-copy receipt mismatch; no automatic cleanup",
            ));
        }
        found.push(pending);
    }
    Ok(found)
}
/// Read-only, bounded usage for one explicitly supplied parent. No user-folder scan.
/// Completion receipts indicate ownership, not a fresh content proof.
pub fn inspect_retained(parent: &LocatedFile) -> io::Result<RetainedUsage> {
    platform::verify(parent)?;
    let parent = platform::locate(&fs::canonicalize(&parent.path)?)?;
    let _parent = platform::directory_lease(&parent.path)?;
    let directory_path = parent.path.join(DIRECTORY);
    if !directory_path.try_exists()? {
        return Ok(RetainedUsage {
            entries: vec![],
            reserved_bytes: 0,
            at_capacity: false,
        });
    }
    let directory = platform::locate(&directory_path)?;
    let _directory = platform::directory_lease(&directory.path)?;
    let pending = scan(&parent, &directory)?;
    let reserved_bytes = pending.iter().try_fold(0u64, |sum, p| {
        sum.checked_add(p.reserved_bytes)
            .ok_or_else(|| error("Backup byte accounting overflow"))
    })?;
    let mut entries = Vec::new();
    for pending in pending {
        let mut artifact = BackupArtifact {
            operation: pending.operation,
            source: pending.source.clone(),
            container: pending.container.clone(),
            payload: None,
            bytes: pending.bytes,
            reserved_bytes: pending.reserved_bytes,
            complete: false,
        };
        if pending.container.path.join("complete.json").try_exists()? {
            let complete: Complete = read_json(&pending.container.path.join("complete.json"))?;
            validate_complete(&pending, &complete)?;
            artifact = complete.artifact;
        }
        entries.push(artifact);
    }
    entries.sort_by(|a, b| a.container.path.cmp(&b.container.path));
    Ok(RetainedUsage {
        at_capacity: entries.len() >= MAX_RETAINED_FILES || reserved_bytes >= MAX_TOTAL_BYTES,
        entries,
        reserved_bytes,
    })
}
fn validate_complete(pending: &Pending, complete: &Complete) -> io::Result<()> {
    let a = &complete.artifact;
    if complete.schema != 1
        || !a.complete
        || a.operation != pending.operation
        || a.source != pending.source
        || a.container != pending.container
        || a.bytes != pending.bytes
        || a.reserved_bytes != pending.reserved_bytes
        || complete.tree.len() > ENTRY_LIMIT
        || complete.tree.iter().any(|s| {
            s.relative
                .path
                .components()
                .any(|c| !matches!(c, std::path::Component::Normal(_)))
        })
    {
        return Err(error("Completed backup receipt mismatch"));
    }
    let payload = a
        .payload
        .as_ref()
        .ok_or_else(|| error("Completed backup payload missing"))?;
    if payload.path != a.container.path.join("payload") {
        return Err(error("Backup payload escaped its retained-copy directory"));
    }
    Ok(())
}
/// Fresh identity/content validation before using a backup as a normal captured Copy source.
/// Restoration still goes through the shared coordinator, with explicit user intent.
pub fn verify_retained(artifact: &BackupArtifact, cancel: &Cancel) -> io::Result<LocatedFile> {
    let _container = platform::directory_lease(&artifact.container.path)?;
    platform::verify(&artifact.container)?;
    let pending: Pending = read_json(&artifact.container.path.join("pending.json"))?;
    let complete: Complete = read_json(&artifact.container.path.join("complete.json"))?;
    validate_complete(&pending, &complete)?;
    let parent_path = complete
        .artifact
        .source
        .path
        .parent()
        .ok_or_else(|| error("Original parent missing"))?;
    let parent = platform::locate(parent_path)?;
    let directory = platform::locate(&parent.path.join(DIRECTORY))?;
    let _directory = platform::directory_lease(&directory.path)?;
    own_root(&parent, &directory)?;
    if artifact.container.path.parent() != Some(directory.path.as_path()) {
        return Err(error("Backup container escaped its owned directory"));
    }
    if complete.artifact.container != artifact.container
        || complete.artifact.source != artifact.source
        || complete.artifact.operation != artifact.operation
        || complete.artifact.payload != artifact.payload
    {
        return Err(error("Selected backup changed"));
    }
    let payload = complete.artifact.payload.as_ref().unwrap();
    if !same_tree(&complete.tree, &manifest(payload, cancel)?, true) {
        return Err(error("Backup content changed; restoration rejected"));
    }
    Ok(payload.clone())
}
impl Coordinator {
    fn backup_parent_leases(&self, source: &LocatedFile) -> io::Result<(LocatedFile, Vec<File>)> {
        self.sample(source)?;
        let canonical = fs::canonicalize(&source.path)?;
        let parent = platform::locate(
            canonical
                .parent()
                .ok_or_else(|| error("Backup source parent missing"))?,
        )?;
        let root = self
            .roots
            .iter()
            .filter(|r| parent.path.starts_with(r))
            .max_by_key(|r| r.components().count())
            .ok_or_else(|| error("Backup parent outside authorized roots"))?;
        let mut leases = Vec::new();
        for path in parent.path.ancestors() {
            if leases.len() >= 64 {
                return Err(error("Backup ancestry budget exceeded"));
            }
            if reparse(&fs::symlink_metadata(path)?) {
                return Err(error("Backup ancestry contains a reparse point"));
            }
            leases.push(platform::directory_lease(path)?);
            if path == root {
                break;
            }
        }
        Ok((parent, leases))
    }
    pub(super) fn backup_before_replace(
        &mut self,
        source: &LocatedFile,
        stamp: &[Stamp],
        incoming_bytes: u64,
        cancel: &Cancel,
    ) -> io::Result<()> {
        let Some(run) = self.backup_run.as_ref() else {
            return Ok(());
        };
        let operation = run.operation;
        check(cancel)?;
        let reserved_bytes = tree_bytes(stamp).max(incoming_bytes);
        if stamp.len() != 1 || stamp[0].directory || reserved_bytes > MAX_FILE_BYTES {
            return Err(error(
                "Local replacement backup supports regular files up to 64 MiB (larger of incoming/existing); original retained",
            ));
        }
        let (parent, _leases) = self.backup_parent_leases(source)?;
        // Never recursively back up a retained backup root or data stored inside it.
        if source.path.components().any(|part| {
            part.as_os_str()
                .to_string_lossy()
                .eq_ignore_ascii_case(DIRECTORY)
        }) || stamp.iter().any(|s| {
            s.relative.path.components().any(|part| {
                part.as_os_str()
                    .to_string_lossy()
                    .eq_ignore_ascii_case(DIRECTORY)
            })
        }) {
            return Err(error(
                "Automatic backup of a backup directory is rejected; original retained",
            ));
        }
        let canonical = LocatedFile {
            id: source.id,
            path: parent.path.join(
                source
                    .path
                    .file_name()
                    .ok_or_else(|| error("Source name missing"))?,
            ),
        };
        let directory_path = parent.path.join(DIRECTORY);
        match platform::private_directory::create(&directory_path) {
            Ok(()) => {
                let directory = platform::locate(&directory_path)?;
                let _root = platform::directory_lease(&directory.path)?;
                write_new(
                    &directory.path.join(OWNER),
                    &Ownership {
                        schema: 1,
                        parent: parent.clone(),
                        directory: directory.clone(),
                    },
                )?;
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
        let directory = platform::locate(&directory_path)?;
        let _root = platform::directory_lease(&directory.path)?;
        own_root(&parent, &directory)?;
        // A directory-wide exclusive lease serializes independent FilesMate instances.
        let _lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .custom_flags(0x00200000)
            .open(directory.path.join("lock"))?;
        if reparse(&_lock.metadata()?) || !_lock.metadata()?.is_file() {
            return Err(error("Backup lock is not a regular file"));
        }
        // Lock is a known infrastructure entry, not a version.
        let ledger = ledger::ReservationGate::open(&self.backup_ledger)?;
        ledger.check(reserved_bytes)?;
        let pending = scan(&parent, &directory)?;
        let key = source_key(&canonical);
        let retained = pending.iter().try_fold(0u64, |sum, p| {
            sum.checked_add(p.reserved_bytes)
                .ok_or_else(|| error("Backup byte accounting overflow"))
        })?;
        if pending.len() >= MAX_RETAINED_FILES
            || retained.saturating_add(reserved_bytes) > MAX_TOTAL_BYTES
        {
            return Err(error(
                "Backup retention limit reached; old versions retained and original not recycled",
            ));
        }
        check(cancel)?;
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos();
        let version = directory.path.join(format!(
            "{key}-{nonce}-{}-{}",
            std::process::id(),
            IDS.fetch_add(1, Ordering::Relaxed)
        ));
        platform::private_directory::create(&version)?;
        let container = platform::locate(&version)?;
        let _version = platform::directory_lease(&version)?;
        let index = self.backup_run.as_ref().unwrap().artifacts.len();
        self.backup_run
            .as_mut()
            .unwrap()
            .artifacts
            .push(BackupArtifact {
                operation,
                source: canonical.clone(),
                container: container.clone(),
                payload: None,
                bytes: tree_bytes(stamp),
                reserved_bytes,
                complete: false,
            });
        write_new(
            &version.join("pending.json"),
            &Pending {
                schema: 1,
                operation,
                source: canonical.clone(),
                container: container.clone(),
                bytes: tree_bytes(stamp),
                reserved_bytes,
            },
        )?;
        ledger.reserve(&self.backup_run.as_ref().unwrap().artifacts[index])?;
        let stage = unique(&version, "stage", operation);
        let staged = self.copy_stage(&canonical, stamp, &stage, operation, cancel, &mut |_| {}, None)?;
        if !same_tree(stamp, &manifest(&staged, cancel)?, false)
            || !same_tree(stamp, &manifest(&canonical, cancel)?, true)
        {
            return Err(error(
                "Backup copy/source verification failed; retained version requires inspection",
            ));
        }
        check(cancel)?;
        let payload = LocatedFile {
            id: staged.id,
            path: version.join("payload"),
        };
        platform::publish_no_replace(&staged.path, &payload.path)?;
        self.backup_run.as_mut().unwrap().artifacts[index].payload = Some(payload.clone());
        let tree = manifest(&payload, cancel)?;
        if !same_tree(stamp, &tree, false) {
            return Err(error(
                "Published backup verification failed; original retained",
            ));
        }
        let mut artifact = self.backup_run.as_ref().unwrap().artifacts[index].clone();
        artifact.complete = true;
        write_new(
            &version.join("complete.json"),
            &Complete {
                schema: 1,
                artifact: artifact.clone(),
                tree,
            },
        )?;
        self.backup_run.as_mut().unwrap().artifacts[index] = artifact.clone();
        self.log(serde_json::json!({"event":"user_file_backup_retained","artifact":artifact}))?;
        Ok(())
    }
}
