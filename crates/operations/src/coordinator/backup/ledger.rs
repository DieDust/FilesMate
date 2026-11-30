//! One durable bounded budget alongside the existing coordinator journals.
//! Receipts are immutable. Missing/offline payloads still consume capacity; no cleanup.
use super::*;
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BudgetUsage {
    pub retained_files: usize,
    pub reserved_bytes: u64,
    pub locations: Vec<LocatedFile>,
    pub at_capacity: bool,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reservation {
    schema: u16,
    artifact: BackupArtifact,
}
fn scan_budget(directory: &Path) -> io::Result<BudgetUsage> {
    let mut result = BudgetUsage {
        retained_files: 0,
        reserved_bytes: 0,
        locations: vec![],
        at_capacity: false,
    };
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if entry.file_name() == OWNER || entry.file_name() == "lock" {
            continue;
        }
        if result.retained_files >= MAX_RETAINED_FILES {
            return Err(error(
                "Replacement backup ledger exceeds file budget; no cleanup",
            ));
        }
        let entry_name = entry.file_name();
        let reservation: Reservation = read_json(&entry.path())?;
        let artifact = reservation.artifact;
        if reservation.schema != 1
            || artifact.reserved_bytes > MAX_FILE_BYTES
            || artifact.bytes > artifact.reserved_bytes
            || !artifact.container.path.is_absolute()
            || !artifact.source.path.is_absolute()
            || entry_name.to_str()
                != Some(format!("{}.json", source_key(&artifact.container)).as_str())
        {
            return Err(error(
                "Replacement backup ledger entry is invalid; no further copies",
            ));
        }
        result.retained_files += 1;
        result.reserved_bytes = result
            .reserved_bytes
            .checked_add(artifact.reserved_bytes)
            .ok_or_else(|| error("Backup accounting overflow"))?;
        result.locations.push(artifact.container);
    }
    if result.reserved_bytes > MAX_TOTAL_BYTES {
        return Err(error(
            "Replacement backup ledger exceeds byte budget; no cleanup",
        ));
    }
    result.at_capacity =
        result.retained_files >= MAX_RETAINED_FILES || result.reserved_bytes >= MAX_TOTAL_BYTES;
    Ok(result)
}
pub fn inspect_budget(directory: &Path) -> io::Result<BudgetUsage> {
    if !directory.try_exists()? {
        return Ok(BudgetUsage {
            retained_files: 0,
            reserved_bytes: 0,
            locations: vec![],
            at_capacity: false,
        });
    }
    let parent = platform::locate(&fs::canonicalize(
        directory
            .parent()
            .ok_or_else(|| error("Ledger parent missing"))?,
    )?)?;
    let directory = platform::locate(
        &parent.path.join(
            directory
                .file_name()
                .ok_or_else(|| error("Ledger name missing"))?,
        ),
    )?;
    let _lease = platform::directory_lease(&directory.path)?;
    own_root(&parent, &directory)?;
    scan_budget(&directory.path)
}
pub(super) struct ReservationGate {
    directory: LocatedFile,
    _lease: File,
    _lock: File,
}
impl ReservationGate {
    pub(super) fn open(path: &Path) -> io::Result<Self> {
        let parent = platform::locate(&fs::canonicalize(
            path.parent()
                .ok_or_else(|| error("Backup ledger parent missing"))?,
        )?)?;
        let _parent = platform::directory_lease(&parent.path)?;
        let path = parent.path.join(
            path.file_name()
                .ok_or_else(|| error("Ledger name missing"))?,
        );
        match platform::private_directory::create(&path) {
            Ok(()) => {
                let directory = platform::locate(&path)?;
                let _lease = platform::directory_lease(&path)?;
                write_new(
                    &path.join(OWNER),
                    &Ownership {
                        schema: 1,
                        parent: parent.clone(),
                        directory,
                    },
                )?;
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
        let directory = platform::locate(&path)?;
        let lease = platform::directory_lease(&path)?;
        own_root(&parent, &directory)?;
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .custom_flags(0x00200000)
            .open(path.join("lock"))?;
        if reparse(&lock.metadata()?) || !lock.metadata()?.is_file() {
            return Err(error("Backup ledger lock is not a regular file"));
        }
        Ok(Self {
            directory,
            _lease: lease,
            _lock: lock,
        })
    }
    pub(super) fn check(&self, bytes: u64) -> io::Result<()> {
        let usage = scan_budget(&self.directory.path)?;
        if bytes > MAX_FILE_BYTES
            || usage.retained_files >= MAX_RETAINED_FILES
            || usage.reserved_bytes.saturating_add(bytes) > MAX_TOTAL_BYTES
        {
            return Err(error(
                "Shared replacement backup budget reached (256 files / 256 MiB / 64 MiB per file); retained data untouched",
            ));
        }
        Ok(())
    }
    pub(super) fn reserve(&self, artifact: &BackupArtifact) -> io::Result<()> {
        self.check(artifact.reserved_bytes)?;
        let file = self
            .directory
            .path
            .join(format!("{}.json", source_key(&artifact.container)));
        write_new(
            &file,
            &Reservation {
                schema: 1,
                artifact: artifact.clone(),
            },
        )
    }
}
