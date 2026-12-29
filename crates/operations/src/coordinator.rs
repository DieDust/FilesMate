//! One serialized mutation coordinator, immutable captures and guarded undo.
use fm_contracts::*;
use fm_platform_windows::{self as platform, mutations, source_snapshot};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::os::windows::fs::OpenOptionsExt;
use std::{
    collections::{BTreeSet, VecDeque},
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

pub const RECYCLE_CHECK: &str = "recycle-check";
pub const RECYCLE_VERIFY: &str = "recycle-verify";

pub mod authorization;
pub mod native_move;
mod retirement;
mod recycle_observation;
mod recycle_budget;
mod cross_admission;
mod cross_move;
pub mod permission_history;
mod permission_transfer;
pub use permission_transfer::run_permission_transfer;
#[cfg(test)]
mod cross_move_tests;
pub mod recovery_state;
mod recovery_store;
mod stamp_receipt;
mod streams;
mod copy_stage;
mod copy_name;
mod identity_move;
mod pinned_file;
mod tree_manifest;
mod conflict_comparison;
pub use conflict_comparison::preview_conflict;
mod direct_recycle;
#[cfg(test)]
mod recovery_restart_tests;
pub mod move_completion;
#[cfg(test)]
mod inbound_cross_tests;
#[cfg(test)]
mod production_tests;
#[cfg(test)]
mod fingerprint_tests;
pub use authorization::ExecutionScope;
const ENTRY_LIMIT: usize = 65_536;
mod batch_exec;
mod create_template;
#[cfg(test)]
mod new_file_tests;
pub mod backup;
mod preference_run;
#[cfg(test)]
mod preference_tests;
pub mod history;
pub mod history_availability;
mod external;
#[cfg(test)]
mod history_tests;
const UNDO_LIMIT: usize = 32;
const RETAIN_LIMIT: u64 = 256 * 1024 * 1024;
const TREE_METADATA_LIMIT: usize = 2 * 1024 * 1024;
// The working manifest and the durable receipt have separate memory limits.
const TREE_PATH_MEMORY_LIMIT: usize = 64 * 1024 * 1024;
const UNDO_METADATA_LIMIT: usize = 16 * 1024 * 1024;
const WINDOWS_UNIX_EPOCH_100NS: u64 = 116_444_736_000_000_000;
static IDS: AtomicU64 = AtomicU64::new(1);
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Stamp {
    // LocatedFile uses the shared raw UTF-16 path adapter, including relative names.
    file: LocatedFile,
    relative: LocatedFile,
    directory: bool,
    size: u64,
    modified: u64,
    digest: [u8; 32],
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    streams: Vec<streams::StreamStamp>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Saved {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pair: Option<Box<cross_move::Pair>>,
    #[serde(with = "history::recycled_receipt")]
    shell: mutations::Recycled,
    #[serde(with = "stamp_receipt")]
    stamp: Vec<Stamp>,
    original: PathBuf,
    parent: LocatedFile,
}
#[derive(Clone, Serialize, Deserialize)]
enum Inverse {
    Remove {
        file: LocatedFile,
        #[serde(with = "stamp_receipt")]
        stamp: Vec<Stamp>,
    },
    MoveBack {
        file: LocatedFile,
        #[serde(with = "stamp_receipt")]
        stamp: Vec<Stamp>,
        original: PathBuf,
        parent: LocatedFile,
    },
    MoveBackIdentity {
        file: LocatedFile,
        original: PathBuf,
        parent: LocatedFile,
    },
    Restore(Saved),
    RestoreDirect {
        record: platform::direct_recycle::Receipt,
        parent: LocatedFile,
    },
    RecycleIdentity {
        file: LocatedFile,
        parent: LocatedFile,
    },
}

impl Inverse {
    fn metadata_len(&self) -> io::Result<usize> {
        match self {
            Self::Remove { stamp, .. } | Self::MoveBack { stamp, .. } => metadata_bytes(stamp),
            Self::Restore(saved) => metadata_bytes(&saved.stamp),
            Self::MoveBackIdentity { .. } | Self::RestoreDirect { .. } | Self::RecycleIdentity { .. } => serde_json::to_vec(self)
                .map(|record| record.len() + 512)
                .map_err(io::Error::other),
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
struct Transaction {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    authority: Vec<LocatedFile>,
    relocations: Vec<history::HistoryRelocation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    cross_moves: Vec<cross_move::Receipt>,
    command: FileCommand,
    completed: Vec<Inverse>,
    batch: bool,
    id: u64,
    inverse: Vec<Inverse>,
    retained: u64,
    blocked: bool,
}
pub struct Coordinator {
    provenance: Option<history::successor::Guard>,
    user_captured: bool,
    capture: Option<authorization::Capture>,
    journal_path: PathBuf,
    archived_transactions: u64,
    history_notice: Option<String>,
    active_history_limit: usize,
    #[cfg(test)]
    available_space: Option<u64>,
    #[cfg(test)]
    shell_failure_after_receipt: bool,
    #[cfg(test)]
    direct_recycle_test_enabled: bool,
    #[cfg(test)]
    exercise_cross_move: Option<FileId>,
    #[cfg(test)]
    terminal_probe: Option<Box<dyn FnMut(&FileReport)+Send>>,
    #[cfg(test)]
    observation_probe: Option<Box<dyn FnMut(&mut File, &recovery_state::ShellRecoveryObservation)+Send>>,
    #[cfg(test)]
    restore_publish_probe: Option<Box<dyn FnMut(&Path)+Send>>,
    #[cfg(test)]
    recovery_store_probe: Option<Box<dyn FnMut(&Path,u8)+Send>>,
    #[cfg(test)]
    restore_stage_probe: Option<Box<dyn FnMut(&Path)+Send>>,
    recovery: Vec<recovery_state::Entry>,
    active_operation: Option<u64>,
    backup_run: Option<backup::Run>,
    backup_ledger: PathBuf,
    roots: Vec<PathBuf>,
    journal: File,
    undo: Vec<Transaction>,
    redo: Vec<Transaction>,
    preserved: Vec<Transaction>,
    recent: VecDeque<history::HistoryEntry>,
    seen: BTreeSet<u64>,
    history_relocations: Vec<history::HistoryRelocation>,
    completed_move: Option<move_completion::MoveProof>,
    retained: u64,
    uncertain: bool,
}
fn error(message: impl Into<String>) -> io::Error {
    io::Error::other(message.into())
}
fn check(cancel: &Cancel) -> io::Result<()> {
    if cancel.is_cancelled() {
        Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"))
    } else {
        Ok(())
    }
}
fn path_occupied(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err),
    }
}
fn reparse(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    meta.file_attributes() & 0x400 != 0
}
/// Only reject path-redirecting reparse points (symlinks/junctions), allowing
/// transparent filesystem filter reparse points such as Cloud Files (OneDrive/WPS) and WOF.
fn is_surrogate_reparse(path: &Path, meta: &fs::Metadata) -> bool {
    reparse(meta) && fm_platform_windows::shell_commands::is_name_surrogate_reparse_point(path)
}
/// Advisory only. Creation still checks identity and conflicts at commit.
pub fn numbered_default_name(parent: &Path, name: &str, directory: bool, cancel: &fm_contracts::Cancel) -> Option<String> {
    check(cancel).ok()?;
    fs::symlink_metadata(parent.join(name)).ok()?;
    let candidate = copy_name::numbered(parent, name.as_ref(), directory, 1, cancel).ok()?;
    Some(candidate.path.file_name()?.to_str()?.to_owned())
}

pub fn validate_name(name: &str) -> io::Result<()> {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.ends_with(['.', ' '])
        || name.encode_utf16().count() > 255
        || name.chars().any(|c| c < ' ' || "<>:\"/\\|?*".contains(c))
    {
        return Err(error("invalid Windows file name"));
    }
    let base = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&base.as_str())
        || (base.starts_with("COM") || base.starts_with("LPT"))
            && base.len() == 4
            && "123456789¹²³".contains(&base[3..])
    {
        return Err(error("reserved Windows device name"));
    }
    Ok(())
}
fn fingerprint(file: &mut impl Read, cancel: &Cancel, buffer: &mut Vec<u8>) -> io::Result<[u8; 32]> {
    let mut hash = Sha256::new();
    // One lazy read buffer per manifest, not one allocation/zero-fill per file.
    // resize at the same length preserves initialized storage; never cache a digest.
    buffer.resize(128 * 1024, 0);
    loop {
        check(cancel)?;
        let n = file.read(buffer.as_mut_slice())?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    Ok(hash.finalize().into())
}
fn manifest(root: &LocatedFile, cancel: &Cancel) -> io::Result<Vec<Stamp>> {
    manifest_owned(root, cancel, None)
}
fn manifest_owned(
    root: &LocatedFile,
    cancel: &Cancel,
    owned: Option<&File>,
) -> io::Result<Vec<Stamp>> {
    tree_manifest::Reader::default().read(root, cancel, owned, false)
}
fn verify_receipt(file: &LocatedFile, expected: &[Stamp], cancel: &Cancel, owned: Option<&File>) -> io::Result<bool> {
    let reader = if tree_manifest::summarized(expected) {
        tree_manifest::Reader::for_tree(file, &file.path)
    } else {
        tree_manifest::Reader::default()
    };
    Ok(same_tree(expected, &reader.reread(file, cancel, owned, expected)?, true))
}
fn same_tree(a: &[Stamp], b: &[Stamp], identities: bool) -> bool {
    compare_tree(a, b, identities, 0)
}

fn compare_tree(a: &[Stamp], b: &[Stamp], identities: bool, time_tolerance_ns: u64) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| {
            a.relative.path == b.relative.path
                && a.directory == b.directory
                && a.size == b.size
                && a.digest == b.digest
                && a.streams == b.streams
                && a.modified.abs_diff(b.modified) <= time_tolerance_ns
                && (!identities || a.file.id == b.file.id)
        })
}

fn copy_time_tolerance(filesystem: &str, network: bool) -> u64 {
    if network || ["FAT", "FAT32"].iter().any(|name| filesystem.eq_ignore_ascii_case(name)) {
        // FAT and some network providers store last-write times in two-second units.
        2_000_000_000
    } else if filesystem.eq_ignore_ascii_case("exFAT") {
        10_000_000
    } else {
        0
    }
}

fn same_copied_tree(expected: &[Stamp], actual: &[Stamp], target: &Path) -> bool {
    if same_tree(expected, actual, false) {
        return true;
    }
    use platform::shell_commands::features::home::is_network_path;
    let network = is_network_path(target);
    let tolerance = if network {
        copy_time_tolerance("", true)
    } else {
        platform::ntfs::volume(target)
            .map_or(0, |volume| copy_time_tolerance(&volume.filesystem, false))
    };
    tolerance != 0 && compare_tree(expected, actual, false, tolerance)
}

fn verify_copied_tree(expected: &[Stamp], actual: &[Stamp], target: &Path) -> io::Result<()> {
    if same_copied_tree(expected, actual, target) {
        Ok(())
    } else if compare_tree(expected, actual, false, u64::MAX) {
        Err(error("复制校验失败：目标的修改时间超出文件系统精度范围，已保留原文件"))
    } else {
        Err(error("复制校验失败：目标的文件内容或附加数据与原文件不一致，已保留原文件"))
    }
}

fn tree_bytes(tree: &[Stamp]) -> u64 {
    tree.iter().fold(0u64, |total, stamp| {
        stamp.streams.iter().fold(total.saturating_add(stamp.size), |total, stream| {
            total.saturating_add(stream.size)
        })
    })
}
fn metadata_bytes(tree: &[Stamp]) -> io::Result<usize> {
    serde_json::to_vec(&stamp_receipt::Receipt(tree))
        .map(|v| v.len() + 512)
        .map_err(io::Error::other)
}
fn unique(parent: &Path, prefix: &str, op: u64) -> PathBuf {
    parent.join(format!(
        ".filesmate-{prefix}-{}-{op}-{}",
        std::process::id(),
        IDS.fetch_add(1, Ordering::Relaxed)
    ))
}
fn tree_path(root: &Path, relative: &Path) -> PathBuf {
    if relative.as_os_str().is_empty() {
        root.to_owned()
    } else {
        root.join(relative)
    }
}
fn case_alias(file: &LocatedFile, path: &Path) -> bool {
    file.path
        .file_name()
        .and_then(|n| n.to_str())
        .zip(path.file_name().and_then(|n| n.to_str()))
        .is_some_and(|(a, b)| a != b && a.eq_ignore_ascii_case(b))
        && platform::locate(path).is_ok_and(|p| p.id == file.id)
}
fn relocate_manifest(tree: &[Stamp], new_root: &LocatedFile) -> Vec<Stamp> {
    tree.iter()
        .map(|s| {
            let mut s = s.clone();
            s.file.path = tree_path(&new_root.path, &s.relative.path);
            s
        })
        .collect()
}

fn rename_manifest(tree: &[Stamp], root: &LocatedFile) -> Vec<Stamp> {
    let mut moved = relocate_manifest(tree, root);
    if let Some(root_stamp) = moved.first_mut().filter(|stamp| stamp.relative.path.as_os_str().is_empty()) {
        root_stamp.file.id = root.id;
    }
    moved
}
impl Coordinator {
    pub fn new(roots: Vec<PathBuf>, journal_path: &Path) -> io::Result<Self> {
        if roots.is_empty() || roots.len() > 2 {
            return Err(error("one or two explicit sample roots required"));
        }
        let roots: Vec<_> = roots
            .iter()
            .map(fs::canonicalize)
            .collect::<io::Result<_>>()?;
        Self::create(roots, false, journal_path)
    }
    fn create(roots: Vec<PathBuf>, user_captured: bool, journal_path: &Path) -> io::Result<Self> {
        Self::create_journal(roots, user_captured, journal_path, 0)
    }
    fn create_journal(roots: Vec<PathBuf>, user_captured: bool, journal_path: &Path, flags: u32) -> io::Result<Self> {
        let parent = journal_path
            .parent()
            .ok_or_else(|| error("journal directory missing"))?;
        fs::create_dir_all(parent)?;
        let journal = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .share_mode(1)
            .custom_flags(flags)
            .open(journal_path)?;
        Ok(Self {
            provenance: None,
            #[cfg(test)]
            available_space: None,
            #[cfg(test)]
            shell_failure_after_receipt: false,
            #[cfg(test)]
            direct_recycle_test_enabled: false,
            #[cfg(test)]
            exercise_cross_move: None,
            #[cfg(test)]
            terminal_probe: None,
            user_captured, capture: None, journal_path: journal_path.to_owned(),
            archived_transactions: 0, history_notice: None, active_history_limit: UNDO_LIMIT,
            #[cfg(test)]
            observation_probe: None,
            #[cfg(test)]
            restore_publish_probe: None,
            #[cfg(test)]
            recovery_store_probe: None,
            #[cfg(test)]
            restore_stage_probe: None,
            recovery: Vec::new(), active_operation: None,
            backup_run: None,
            backup_ledger: parent.join(backup::LEDGER_DIRECTORY),
            roots,
            journal,
            undo: vec![],
            redo: vec![],
            preserved: vec![],
            recent: VecDeque::new(),
            seen: BTreeSet::new(),
            history_relocations: Vec::new(),
            completed_move: None,
            retained: 0,
            uncertain: false,
        })
    }
    pub fn undo_depth(&self) -> usize {
        self.undo.len()
    }
    fn log(&mut self, event: impl Serialize) -> io::Result<()> {
        let bytes = serde_json::to_vec(&event).map_err(io::Error::other)?;
        if bytes.len() > 8 * 1024 * 1024
            || self.journal.metadata()?.len() + bytes.len() as u64 > 16 * 1024 * 1024
        {
            return Err(error(
                "durable journal budget reached (8 MiB record / 16 MiB session); no truncation or automatic eviction",
            ));
        }
        let result = (|| {
            self.journal.write_all(&bytes)?;
            self.journal.write_all(b"\n")?;
            self.journal.sync_all()
        })();
        if result.is_err() {
            self.uncertain = true;
        }
        result
    }
    // A link may be dangling or point outside the captured tree. Canonicalizing
    // its name would resolve the target. Only the no-follow recycle path uses this.
    fn recycle_sample(&self, file: &LocatedFile) -> io::Result<()> {
        if !self.user_captured { return self.sample(file); }
        if !self.capture.as_ref().is_some_and(|capture| capture.selected(file)) {
            return Err(error("recycle source outside captured authorization"));
        }
        platform::verify(file)
    }
    fn sample(&self, file: &LocatedFile) -> io::Result<()> {
        platform::verify(file)?;
        let path = fs::canonicalize(&file.path)?;
        let allowed = if self.user_captured {
            self.capture.as_ref().is_some_and(|c| c.file(file))
        } else { self.roots.iter().any(|root| path.starts_with(root) && path != *root) };
        if !allowed
        {
            return Err(error(
                "mutation is restricted to descendants of explicit isolated sample roots",
            ));
        }
        if is_surrogate_reparse(&file.path, &fs::symlink_metadata(&file.path)?) {
            return Err(error("reparse source/target rejected"));
        }
        Ok(())
    }
    fn target(&self, target: &LocatedFile) -> io::Result<File> {
        if target.path.to_str().is_none() {
            return Err(error("M3 mutation target requires Unicode path"));
        }
        platform::verify(target)?;
        let path = fs::canonicalize(&target.path)?;
        let allowed = if self.user_captured {
            self.capture.as_ref().is_some_and(|c| c.parent(target))
        } else { self.roots.iter().any(|r| path.starts_with(r)) };
        if !allowed { return Err(error("target is outside the current captured authorization")); }
        if !fs::symlink_metadata(&target.path)?.is_dir()
            || is_surrogate_reparse(&target.path, &fs::symlink_metadata(&target.path)?)
        {
            return Err(error("target must be a real directory"));
        }
        let lease = platform::directory_lease(&target.path)?;
        if platform::identity(&lease)? != target.id {
            return Err(error("captured target replaced"));
        }
        Ok(lease)
    }
    fn budget(&self, bytes: u64) -> io::Result<()> {
        if !self.user_captured && (self.undo.len() + self.redo.len() + self.preserved.len() >= UNDO_LIMIT
            || self.retained.saturating_add(bytes) > RETAIN_LIMIT)
        {
            return Err(error(
                "undo retention budget reached (32 transactions / 256 MiB); no eviction or permanent deletion",
            ));
        }
        Ok(())
    }
    fn metadata_budget(&self, tx: &Transaction, extra: usize) -> io::Result<()> {
        let mut bytes = extra;
        for transaction in self
            .undo
            .iter()
            .chain(&self.redo)
            .chain(&self.preserved)
            .chain(std::iter::once(tx))
        {
            for inverse in transaction.inverse.iter().chain(&transaction.completed) {
                bytes = bytes.saturating_add(inverse.metadata_len()?);
            }
        }
        if bytes > UNDO_METADATA_LIMIT {
            return Err(error(
                "undo metadata exceeds 16 MiB budget; no eviction or permanent deletion",
            ));
        }
        let checkpoint = self.checkpoint_size()?;
        if checkpoint.saturating_add(bytes) > 8 * 1024 * 1024
            || self.journal.metadata()?.len().saturating_add(
                (checkpoint
                    .saturating_add(bytes.saturating_mul(3))
                    .saturating_add(MAX_FRAME_BYTES * 2 + 4096)) as u64,
            ) > 16 * 1024 * 1024
        {
            return Err(error(
                "projected durable history budget reached; no publication or recycling",
            ));
        }
        Ok(())
    }
    fn run_inner(
        &mut self,
        request: &FileRequest,
        content: Option<&[u8]>,
        cancel: &Cancel,
        mut progress: impl FnMut(OperationProgress),
        mut conflict: impl FnMut(FileConflict) -> ConflictChoice,
        mut moves: cross_move::Plan,
    ) -> FileReport {
        let mut read_scope = if matches!(request.command, FileCommand::BatchRename { .. }) {
            let mut parents = request
                .captured
                .sources
                .iter()
                .filter_map(|f| f.path.parent().map(|p| p.to_path_buf()))
                .collect::<Vec<_>>();
            parents.sort_by_key(|p| path_key(p));
            parents.dedup_by(|a, b| path_key(a) == path_key(b));
            parents
        } else if matches!(request.command, FileCommand::Undo) {
            self.history_read_scope()
        } else {
            request
                .captured
                .sources
                .iter()
                .map(|f| f.path.clone())
                .collect::<Vec<_>>()
        };
        if !matches!(request.command, FileCommand::Undo) {
            read_scope.push(request.captured.target.path.clone());
        }
        let _read_pause = match file_reads().pause(&read_scope, cancel) {
            Ok(pause) => pause,
            Err(message) => {
                return FileReport {
                    operation: request.captured.id,
                    command: request.command.clone(),
                    items: (0..request.captured.sources.len().max(1))
                        .map(|item| ItemReceipt {
                            item,
                            source: request.captured.sources.get(item).cloned(),
                            destination: None,
                            state: ItemState::Failed(message.clone()),
                            source_removed: false,
                            undoable: false,
                        })
                        .collect(),
                    undo_depth: self.undo.len(),
                    changed: Vec::new(),
                };
            }
        };
        if matches!(request.command, FileCommand::Undo) {
            return self.undo(request, cancel, &mut progress);
        }
        if matches!(request.command, FileCommand::BatchRename { .. }) {
            return self.batch_rename(request, cancel, &mut progress);
        }
        let intent = &request.captured;
        let mut report = FileReport {
            operation: intent.id,
            command: request.command.clone(),
            items: vec![],
            undo_depth: self.undo.len(),
            changed: vec![],
        };
        let count = if matches!(request.command, FileCommand::Create { .. } | FileCommand::CreateFromTemplate { .. }) {
            1
        } else {
            intent.sources.len()
        };
        let validity = (|| -> io::Result<()> {
            if request.schema != OPERATION_SCHEMA || count == 0 || count > DIRECTORY_OPERATION_LIMIT
            {
                return Err(error(
                    "unsupported schema or empty/oversized source capture",
                ));
            }
            if serde_json::to_vec(request).map_err(io::Error::other)?.len() > MAX_FRAME_BYTES {
                return Err(error("command exceeds 1 MiB message limit"));
            }
            if self.uncertain {
                return Err(error(
                    "coordinator paused after unknown result; inspect recovery journal before further mutations",
                ));
            }
            if matches!(request.command, FileCommand::Rename { .. }) && count != 1 {
                return Err(error("rename requires exactly one captured item"));
            }
            for source in &intent.sources {
                if matches!(request.command, FileCommand::Recycle) {
                    self.recycle_sample(source)?;
                } else {
                    self.sample(source)?;
                }
            }
            // Reject duplicate/overlapping captures before the first mutation.
            for (i, a) in intent.sources.iter().enumerate() {
                for b in &intent.sources[i + 1..] {
                    if a.id == b.id || a.path.starts_with(&b.path) || b.path.starts_with(&a.path) {
                        return Err(error("duplicate or ancestor/descendant source capture"));
                    }
                }
            }
            if self
                .undo
                .iter()
                .chain(&self.redo)
                .any(|tx| !tx.completed.is_empty())
            {
                return Err(error(
                    "finish the interrupted history action before a new mutation",
                ));
            }
            self.budget(0)?;
            self.log(
                serde_json::json!({"schema":OPERATION_SCHEMA,"event":"accepted","request":request}),
            )
        })();
        if let Err(e) = validity {
            for item in 0..count.max(1) {
                report.items.push(ItemReceipt {
                    item,
                    source: intent.sources.get(item).cloned(),
                    destination: None,
                    state: ItemState::Failed(e.to_string()),
                    source_removed: false,
                    undoable: false,
                });
            }
            return report;
        }
        let mut tx = Transaction {
            authority: self.captured_authority(),
            relocations: Vec::new(),
            cross_moves: Vec::new(),
            batch: false,
            command: request.command.clone(),
            completed: Vec::new(),
            id: intent.id,
            inverse: vec![],
            retained: 0,
            blocked: false,
        };
        for item in 0..count {
            let source = intent.sources.get(item).cloned();
            if cancel.is_cancelled() || self.uncertain {
                report.items.push(ItemReceipt {
                    item,
                    source,
                    destination: None,
                    state: if self.uncertain {
                        ItemState::Skipped
                    } else {
                        ItemState::Cancelled
                    },
                    source_removed: false,
                    undoable: false,
                });
                continue;
            }
            let before = tx.inverse.len();
            let cross = moves.take(source.as_ref());
            let trace = source.as_ref().filter(|_| matches!(request.command, FileCommand::Recycle))
                .and_then(|s| mutations::recycle_diagnostics::begin(intent.id, item, s));
            let outcome = self.one(request, content, &report, cancel, &mut progress, &mut conflict, &mut tx, cross.as_ref());
            let os_error = outcome.as_ref().err().and_then(io::Error::raw_os_error);
            let receipt = match outcome {
                Ok((destination, removed, state)) => ItemReceipt {
                    item,
                    source: source.clone(),
                    destination,
                    state,
                    source_removed: removed,
                    undoable: tx.inverse.len() > before,
                },
                Err(e) => {
                    let unknown = self.uncertain;
                    let destination = tx.inverse[before..].iter().rev().find_map(|a| match a {
                        Inverse::Remove { file, .. } | Inverse::MoveBack { file, .. }
                            | Inverse::MoveBackIdentity { file, .. } | Inverse::RecycleIdentity { file, .. } => {
                            Some(file.clone())
                        }
                            Inverse::Restore(saved) if matches!(request.command, FileCommand::Recycle | FileCommand::DeleteNetwork { .. }) => Some(saved.shell.file.clone()),
                            Inverse::RestoreDirect { record, .. } => Some(record.item.clone()),
                        _ => None,
                    });
                    ItemReceipt {
                        item,
                        source: source.clone(),
                        destination,
                        state: if unknown {
                            ItemState::OutcomeUnknown(e.to_string())
                        } else if e.kind() == io::ErrorKind::Interrupted {
                            ItemState::Cancelled
                        } else if tx.inverse.len() == before
                            && matches!(request.command, FileCommand::Transfer(_) | FileCommand::DeletePermanent | FileCommand::Recycle)
                            && mutations::permission_denied(&e)
                        {
                            ItemState::Failed(mutations::FILE_ACCESS_DENIED.into())
                        } else {
                            ItemState::Failed(e.to_string())
                        },
                        source_removed: source.as_ref().is_some_and(|s|recycle_observation::known_retirement(&tx.inverse[before..],s) || self.recovery_retired(s)),
                        undoable: tx.inverse.len() > before && !unknown,
                    }
                }
            };
            if matches!(
                receipt.state,
                ItemState::Complete | ItemState::OutcomeUnknown(_)
            ) || tx.inverse.len() > before
            {
                report.changed.push(intent.target.clone());
                if let Some(s) = &source {
                    report.changed.push(s.clone());
                }
                if let Some(d) = &receipt.destination {
                    report.changed.push(d.clone());
                }
            }
            if let Some(trace) = trace {
                trace.finish(&receipt, self.uncertain, os_error);
            }
            report.items.push(receipt);
            if self.log(serde_json::json!({"event":"item","operation":intent.id,"receipt":report.items.last()})).is_err() { self.uncertain=true; tx.blocked=true; }
            progress(OperationProgress { operation: intent.id, completed_bytes: 0, total_bytes: 0,
                phase: "item-settled".into(), detail: Some(OperationProgressDetail::ItemFinished { receipt: report.items.last().unwrap().clone() }) });
        }
        if !tx.inverse.is_empty() {
            self.preserved.append(&mut self.redo);
            tx.blocked |= self.uncertain;
            self.retained += tx.retained;
            self.undo.push(tx);
        }
        report.undo_depth = self.undo.len();
        report
    }
    fn destination(
        &mut self,
        request: &FileRequest,
        item: usize,
        source: &LocatedFile,
        name: &std::ffi::OsStr,
        initial: &[Stamp],
        reserved: u64,
        reserved_metadata: usize,
        cancel: &Cancel,
        conflict: &mut impl FnMut(FileConflict) -> ConflictChoice,
        tx: &mut Transaction,
    ) -> io::Result<Option<copy_name::Destination>> {
        if let Some(name) = name.to_str() {
            validate_name(name)?;
        }
        let parent = &request.captured.target.path;
        let path = parent.join(name);
        match fs::symlink_metadata(&path) {
            Ok(_) => (),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Some(copy_name::Destination::fixed(path))),
            Err(e) => return Err(e),
        }
        let existing = platform::locate(&path)?;
        let directory = initial.first().is_some_and(|entry| entry.directory);
        if existing.id == source.id {
            if matches!(request.command, FileCommand::Transfer(OperationKind::Copy)) {
                return copy_name::numbered(parent, name, directory, 1, cancel).map(Some);
            }
            let case_only = matches!(request.command, FileCommand::Rename { .. })
                && source.path.file_name().is_some_and(|old| {
                    old != name
                        && old
                            .to_str()
                            .zip(name.to_str())
                            .is_some_and(|(old, name)| old.eq_ignore_ascii_case(name))
                });
            return if case_only {
                Ok(Some(copy_name::Destination::fixed(path)))
            } else {
                Err(error("source and destination refer to the same object"))
            };
        }
        self.sample(&existing)?;
        let existing_stamp = manifest(&existing, cancel)?;
        let mut comparison = conflict_comparison::compare(initial, &existing_stamp, cancel)?;
        comparison.generated_source = matches!(request.command, FileCommand::CreateFromTemplate { .. });
        let choice = conflict(FileConflict {
            operation: request.captured.id,
            item,
            source: source.clone(),
            directory: comparison.existing.directory,
            existing: existing.clone(),
            comparison: Some(std::sync::Arc::new(comparison)),
            roster: Default::default(),
        });
        // Cancel is a batch control decision, not permission to mutate the
        // conflicting object. Honor it even if that object changed meanwhile.
        if choice == ConflictChoice::Cancel {
            cancel.cancel();
            return Err(io::Error::new(io::ErrorKind::Interrupted, "conflict cancelled"));
        }
        check(cancel)?;
        platform::verify(&existing)?;
        if !same_tree(&existing_stamp, &manifest(&existing, cancel)?, true) {
            return Err(error(
                "conflict object changed while awaiting a decision; command rejected",
            ));
        }
        match choice {
            ConflictChoice::Skip => Ok(None),
            ConflictChoice::Cancel => {
                cancel.cancel();
                Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "conflict cancelled",
                ))
            }
            ConflictChoice::KeepBoth => {
                copy_name::numbered(parent, name, directory, 1, cancel).map(Some)
            }
            ConflictChoice::Replace => {
                let stamp = existing_stamp;
                let bytes = tree_bytes(&stamp);
                self.budget(bytes + reserved + tx.retained)?;
                // Source metadata was reserved before this conflict; retain both versions.
                self.metadata_budget(
                    tx,
                    metadata_bytes(&stamp)?.saturating_add(reserved_metadata),
                )?;
                if matches!(request.command, FileCommand::Transfer(OperationKind::Move))
                    && self.across(source, &request.captured.target)
                {
                    // A cancelled copy or an incompatible target must not displace
                    // the existing item. Revalidate this exact receipt at commit.
                    let mut destination = copy_name::Destination::fixed(path);
                    destination.replace_after_copy = Some((existing, stamp));
                    return Ok(Some(destination));
                }
                self.backup_before_replace(&existing, &stamp, reserved, cancel)?;
                let retired = self.saved(&existing, stamp, cancel)?;
                tx.retained += bytes;
                tx.inverse.push(Inverse::Restore(retired.saved));
                if let Some(message)=retired.failure { return Err(error(message)); }
                Ok(Some(copy_name::Destination::fixed(path)))
            }
        }
    }
    fn one(
        &mut self,
        request: &FileRequest,
        content: Option<&[u8]>,
        report: &FileReport,
        cancel: &Cancel,
        progress: &mut impl FnMut(OperationProgress),
        conflict: &mut impl FnMut(FileConflict) -> ConflictChoice,
        tx: &mut Transaction,
        cross: Option<&cross_move::Tree>,
    ) -> io::Result<(Option<LocatedFile>, bool, ItemState)> {
        let intent = &request.captured;
        let item = report.items.len();
        progress(OperationProgress {
            operation: intent.id,
            detail: Some(OperationProgressDetail::ItemStarted { index: item,
                total: if matches!(request.command, FileCommand::Create { .. } | FileCommand::CreateFromTemplate { .. }) { 1 } else { intent.sources.len() } }),
            completed_bytes: 0,
            total_bytes: 0,
            phase: if matches!(request.command, FileCommand::Recycle) {
                RECYCLE_CHECK.into()
            } else {
                format!("preflight item {}", item + 1)
            },
        });
        check(cancel)?;
        match &request.command {
            FileCommand::CreateFromTemplate { name, format } => {
                self.create_template(request, item, name, format, cancel, progress, conflict, tx)
            }
            FileCommand::Create { name, directory } => {
                if let Some(bytes) = content {
                    return self.create_clipboard_file(intent, name, bytes, cancel, tx);
                }
                self.metadata_budget(tx, 1024)?;
                let _target = self.target(&intent.target)?;
                validate_name(name)?;
                let path = intent.target.path.join(name);
                if path.try_exists()? {
                    return Err(error("new item already exists; no overwrite"));
                }
                let stage = unique(&intent.target.path, "stage", intent.id);
                if *directory {
                    fs::create_dir(&stage)?;
                } else {
                    let f = platform::staging(&stage)?;
                    f.sync_all()?;
                }
                let staged = platform::locate(&stage)?;
                let staged_stamp = match manifest(&staged, cancel) {
                    Ok(tree) => tree,
                    Err(e) => {
                        self.cleanup_stage(&staged)?;
                        return Err(e);
                    }
                };
                if let Err(e) = self.metadata_budget(tx, metadata_bytes(&staged_stamp)?) {
                    self.cleanup_stage(&staged)?;
                    return Err(e);
                }
                let result = (|| {
                    check(cancel)?;
                    platform::verify(&intent.target)?;
                    platform::publish_no_replace(&stage, &path)
                })();
                if let Err(e) = result {
                    self.cleanup_stage(&staged)?;
                    return Err(e);
                }
                // Publication keeps the exclusively created object's identity. Record the inverse
                // before any fallible post-commit I/O so a visible result never loses its receipt.
                let file = LocatedFile {
                    id: staged.id,
                    path,
                };
                let stamp = relocate_manifest(&staged_stamp, &file);
                tx.inverse.push(Inverse::Remove {
                    file: file.clone(),
                    stamp,
                });
                Ok((Some(file), false, ItemState::Complete))
            }
            FileCommand::DeleteNetwork { permanent } if permanent.binary_search(&item).is_ok() => {
                self.remove_confirmed(intent, item, true, cancel)?;
                Ok((None, true, ItemState::Complete))
            }
            FileCommand::DeletePermanent => {
                self.remove_confirmed(intent, item, false, cancel)?;
                Ok((None, true, ItemState::Complete))
            }
            FileCommand::Recycle | FileCommand::DeleteNetwork { .. } => {
                let source = &intent.sources[item];
                self.recycle_sample(source)?;
                mutations::recycle_diagnostics::route("direct_candidate");
                if self.user_captured
                    && let Some(retired) = self.recycle_direct(request, tx, source, cancel, report)?
                {
                    let destination = retired.record.item.clone();
                    tx.retained += retired.record.size;
                    tx.inverse.push(Inverse::RestoreDirect { record: retired.record, parent: retired.parent });
                    return Ok((Some(destination), true, ItemState::Complete));
                }
                if matches!(request.command, FileCommand::Recycle) {
                    progress(OperationProgress {
                        operation: intent.id,
                        detail: None,
                        completed_bytes: 0,
                        total_bytes: 0,
                        phase: RECYCLE_VERIFY.into(),
                    });
                }
                mutations::recycle_diagnostics::route("proof");
                // A writer may deny the read lease before the Shell is even called.
                // Only these read-only checks can classify a sharing error this way.
                let read_error = |error: io::Error| {
                    if matches!(error.raw_os_error(), Some(32 | 33)) && platform::verify(source).is_ok() {
                        mutations::RecycleRefusal::InUse.retained_error()
                    } else {
                        error
                    }
                };
                let pinned = if self.user_captured {
                    pinned_file::PinnedFile::for_recycle(source).map_err(read_error)?
                } else {
                    None
                };
                let reader = if self.user_captured && pinned.is_none() {
                    tree_manifest::Reader::for_tree(source, &source.path)
                } else {
                    tree_manifest::Reader::default()
                };
                let stamp = reader.recycle(source, cancel, pinned.as_ref().map(|p| &p.input)).map_err(read_error)?;
                let bytes = tree_bytes(&stamp);
                let metadata = metadata_bytes(&stamp)?;
                self.budget(bytes + tx.retained)?;
                self.metadata_budget(tx, metadata)?;
                self.recycle_item_budget(request, tx, metadata, Some(report))?;
                mutations::recycle_diagnostics::route("verify_before_shell");
                let retired = self.saved_with_proof(source, stamp, pinned.as_ref(), reader, cancel)?;
                let destination = retired.saved.shell.file.clone();
                tx.retained += bytes;
                tx.inverse.push(Inverse::Restore(retired.saved));
                if let Some(message)=retired.failure { return Err(error(message)); }
                Ok((Some(destination), true, ItemState::Complete))
            }
            FileCommand::Rename { .. } | FileCommand::Transfer(_) => {
                let source = &intent.sources[item];
                self.sample(source)?;
                let _target = self.target(&intent.target)?;
                let transfer = match request.command {
                    FileCommand::Transfer(kind) => Some(kind),
                    _ => None,
                };
                if transfer.is_none() {
                    let parent = source
                        .path
                        .parent()
                        .ok_or_else(|| error("source parent missing"))?;
                    if platform::locate(parent)?.id != intent.target.id {
                        return Err(error("rename target must be captured source parent"));
                    }
                }
                let source_path = fs::canonicalize(&source.path)?;
                let target_path = fs::canonicalize(&intent.target.path)?;
                if target_path.starts_with(&source_path) {
                    return Err(error("target is source or its descendant"));
                }
                let name = if let FileCommand::Rename { name } = &request.command {
                    std::ffi::OsString::from(name)
                } else {
                    source
                        .path
                        .file_name()
                        .ok_or_else(|| error("missing name"))?
                        .to_owned()
                };
                if self.user_captured && transfer.is_none()
                    && let Some(destination) = identity_move::plan_rename(source, &intent.target, &target_path, &name)?
                {
                    return self.move_by_identity(request, source, destination, cancel, progress, tx);
                }
                if (transfer == Some(OperationKind::Move) && self.across(source, &intent.target)) != cross.is_some() {
                    return Err(error(cross_move::VERIFY));
                }
                if cross.is_none() && self.user_captured && transfer == Some(OperationKind::Move)
                    && intent.origin != CommandOrigin::ExternalDrop
                    && let Some(destination) = identity_move::plan(source, &intent.target, &source_path, &target_path, &name)?
                {
                    return self.move_by_identity(request, source, destination, cancel, progress, tx);
                }
                if self.user_captured && transfer == Some(OperationKind::Copy)
                    && intent.origin != CommandOrigin::ExternalDrop
                    && let Some(destination) = identity_move::plan(source, &intent.target, &source_path, &target_path, &name)?
                    && let Some(pinned) = pinned_file::PinnedFile::for_copy(source)?
                {
                    return self.copy_pinned_file(request, source, pinned, destination, cancel, progress, tx);
                }
                let reader = if self.user_captured && transfer == Some(OperationKind::Copy)
                    && intent.origin != CommandOrigin::ExternalDrop
                {
                    tree_manifest::Reader::for_tree(source, &intent.target.path)
                } else {
                    tree_manifest::Reader::default()
                };
                let initial = reader.read(source, cancel, None, false)?;
                let bytes = tree_bytes(&initial);
                // Check real execution capacity before any conflicting object is recycled.
                let same_volume_move = cross.is_none() && (transfer.is_none() || transfer == Some(OperationKind::Move))
                    && source.id.volume == intent.target.id.volume;
                if !same_volume_move {
                    if initial.iter().any(|entry| !entry.streams.is_empty())
                        && !streams::supported(&streams::directory_lease(&intent.target.path)?)?
                    {
                        return Err(error("目标磁盘无法保留文件的附加数据，已保留原文件"));
                    }
                    self.require_space(&intent.target.path, bytes, initial.len())?;
                }
                // Isolated tests keep their historic safety budget; product execution does not use Undo bytes as copy capacity.
                self.budget(bytes + tx.retained)?;
                let metadata = metadata_bytes(&initial)?;
                if let Some(tree) = cross {
                    tree.source(&initial, cancel)?;
                    self.recycle_lifecycle_budget(request, tx, metadata.saturating_mul(2))?;
                }
                self.metadata_budget(tx, metadata.saturating_mul(3))?;
                let Some(copy_name::Destination { path: mut destination, mut suffix, replace_after_copy }) = self.destination(
                    request,
                    item,
                    source,
                    &name,
                    &initial,
                    bytes,
                    metadata.saturating_mul(2),
                    cancel,
                    conflict,
                    tx,
                )?
                else {
                    return Ok((None, false, ItemState::Skipped));
                };
                progress(OperationProgress { operation: intent.id, completed_bytes: 0, total_bytes: 0,
                    phase: "destination-bound".into(), detail: Some(OperationProgressDetail::Destination { path: destination.clone() }) });
                let is_move = transfer.is_none() || transfer == Some(OperationKind::Move);
                if same_volume_move {
                    let parent = platform::locate(
                        source
                            .path
                            .parent()
                            .ok_or_else(|| error("source parent missing"))?,
                    )?;
                    let lease = mutations::batch_lease(&source.path)?;
                    if platform::identity(&lease)? != source.id {
                        return Err(error("captured source changed"));
                    }
                    // Conflict decisions and destination observers run after the initial
                    // manifest. Bind that content proof again under the rename lease,
                    // before moving a source that another writer may have edited.
                    if !same_tree(&initial, &manifest_owned(source, cancel, Some(&lease))?, true) {
                        return Err(error("source tree changed before owned rename; no source mutation performed"));
                    }
                    check(cancel)?;
                    self.log(serde_json::json!({"event":"before_rename","source":source,"destination":destination}))?;
                    mutations::rename_leased(&lease, &destination)?;
                    let file = self.renamed_file(&lease, source, destination)?;
                    let stamp = rename_manifest(&initial, &file);
                    tx.retained += bytes;
                    tx.inverse.push(Inverse::MoveBack {
                        file: file.clone(),
                        stamp: stamp.clone(),
                        original: source.path.clone(),
                        parent,
                    });
                    match manifest_owned(&file, &Cancel::default(), Some(&lease)) {
                        Ok(current) if same_tree(&stamp, &current, true) => {}
                        _ => {
                            self.uncertain = true;
                            return Err(error(
                                "moved tree changed or could not be verified after commit; inspect journal, no retry",
                            ));
                        }
                    }
                    tx.relocations.push(history::HistoryRelocation {
                        source: source.clone(),
                        destination: file.clone(),
                    });
                    return Ok((Some(file), true, ItemState::Complete));
                }
                let stage = unique(&intent.target.path, "stage", intent.id);
                let staged =
                    self.copy_stage(source, &initial, &stage, intent.id, cancel, progress, cross)?;
                let commit = (|| -> io::Result<Vec<Stamp>> {
                    check(cancel)?;
                    platform::verify(&intent.target)?;
                    if cross.is_some() {
                        progress(OperationProgress {operation:intent.id, detail:None, completed_bytes:bytes,
                            total_bytes:bytes, phase:"cross-verify".into()});
                    }
                    if !same_tree(&initial, &reader.read(source, cancel, None, false)?, true) {
                        return Err(error("source tree changed before publication"));
                    }
                    let verified = reader.read(&staged, cancel, None, false)?;
                    verify_copied_tree(&initial, &verified, &intent.target.path)?;
                    if let Some(tree) = cross {
                        tree.source(&initial, cancel)?;
                        tree.destination(&initial, &verified, cancel)?;
                        if let Some((existing, previous)) = replace_after_copy {
                            self.sample(&existing)?;
                            if !verify_receipt(&existing, &previous, cancel, None)? {
                                return Err(error(cross_move::VERIFY));
                            }
                            self.backup_before_replace(&existing, &previous, 0, cancel)?;
                            let previous_bytes = tree_bytes(&previous);
                            let retired = self.saved(&existing, previous, cancel)?;
                            tx.retained += previous_bytes;
                            tx.inverse.push(Inverse::Restore(retired.saved));
                            if let Some(message) = retired.failure { return Err(error(message)); }
                        }
                    }
                    loop {
                        self.log(serde_json::json!({"event":"before_publish","source":source,"stage":staged,"destination":destination}))?;
                        match copy_stage::publish_staged_copy(&stage, &destination, cancel, || {
                            platform::verify(&intent.target)?;
                            if !same_tree(&verified, &reader.read(&staged, cancel, None, false)?, true) {
                                return Err(error("staged copy changed before publication; source retained"));
                            }
                            Ok(())
                        }) {
                            Ok(()) => return Ok(verified),
                            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && suffix.is_some() => {
                                platform::verify(&intent.target)?;
                                let next = copy_name::numbered(&intent.target.path, &name,
                                    initial[0].directory, suffix.unwrap() + 1, cancel)?;
                                destination = next.path;
                                suffix = next.suffix;
                            }
                            Err(e) => return Err(e),
                        }
                    }
                })();
                let verified = match commit {
                    Ok(stamp) => stamp,
                    Err(e) => {
                        if let Some(tree) = cross { tree.rollback_attributes(&initial, &staged); }
                        self.cleanup_stage(&staged)?;
                        return Err(e);
                    }
                };
                let file = LocatedFile {
                    id: staged.id,
                    path: destination,
                };
                let stamp = relocate_manifest(&verified, &file);
                tx.retained += bytes;
                tx.inverse.push(Inverse::Remove {
                    file: file.clone(),
                    stamp: stamp.clone(),
                });
                if let Some(tree) = cross {
                    tree.published(&initial[0], &file)?;
                }
                progress(OperationProgress {
                    operation: intent.id,
                    detail: Some(OperationProgressDetail::Bytes { completed: bytes, total: Some(bytes) }),
                    completed_bytes: bytes,
                    total_bytes: bytes,
                    phase: "verified publication".into(),
                });
                if let Some(tree) = cross {
                    // Cross-volume source retires into the real recycle bin only after full verification.
                    // Cancellation after publication leaves the original plus an undoable published copy.
                    check(cancel)?;
                    // Publication exposes a writable destination. Recheck its actual
                    // content before retiring the only original source location.
                    let mut proof = None;
                    let retired = self.saved_guarded(source, initial, cancel, |original| {
                        platform::verify(&intent.target)?;
                        if !same_tree(&stamp, &manifest(&file, cancel)?, true) {
                            return Err(error(cross_move::VERIFY));
                        }
                        tree.destination(original, &stamp, cancel)?;
                        tree.source(original, cancel)?;
                        proof = Some(cross_move::Receipt::capture(original, &stamp, cancel)?);
                        check(cancel)
                    })?;
                    tx.inverse.push(Inverse::Restore(retired.saved));
                    if let Some(message)=retired.failure { return Err(error(message)); }
                    tx.cross_moves.push(proof.ok_or_else(||error(cross_move::VERIFY))?);
                    tx.relocations.push(history::HistoryRelocation {
                        source: source.clone(),
                        destination: file.clone(),
                    });
                }
                Ok((Some(file), is_move, ItemState::Complete))
            }
            FileCommand::Undo | FileCommand::Redo | FileCommand::BatchRename { .. }
            | FileCommand::RestoreRecycleBin | FileCommand::EmptyRecycleBin => {
                unreachable!()
            }
        }
    }
    fn remove_confirmed(&mut self, intent: &OperationIntent, item: usize, network_only: bool, cancel: &Cancel) -> io::Result<()> {
        let source = &intent.sources[item];
        self.sample(source)?;
        let parent = platform::locate(source.path.parent().ok_or_else(|| error("Cannot delete a volume root"))?)?;
        let _lease = self.target(&parent)?;
        check(cancel)?;
        let event = if network_only { "before_network_delete" } else { "before_permanent_delete" };
        self.log(serde_json::json!({"event":event,"operation":intent.id,"source":source}))?;
        let result = if network_only {
            mutations::delete_network(source, cancel)
        } else {
            mutations::delete_permanently(source, cancel)
        };
        match platform::locate(&source.path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound && platform::verify(&parent).is_ok() && result.is_ok() => Ok(()),
            Ok(file) if file.id == source.id => {
                result?;
                Err(error("The item remains at its original location"))
            }
            _ => {
                self.uncertain = true;
                Err(error("Permanent deletion outcome could not be verified; check the original location before retrying"))
            }
        }
    }

    fn cleanup_stage(&self, stage: &LocatedFile) -> io::Result<()> {
        platform::verify(stage)?;
        let parent = stage
            .path
            .parent()
            .ok_or_else(|| error("stage parent missing"))?;
        // Roots are canonical (extended-length paths on Windows). Compare the
        // parent in the same representation before permitting owned-stage cleanup.
        let parent = fs::canonicalize(parent)?;
        let allowed = if self.user_captured {
            self.capture.as_ref().map(|c| c.stage_parent(&parent)).transpose()?.unwrap_or(false)
        } else { self.roots.iter().any(|r| parent.starts_with(r)) };
        if !allowed
            || !stage
                .path
                .file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with(".filesmate-stage-"))
        {
            return Err(error("stage cleanup boundary rejected"));
        }
        if fs::symlink_metadata(&stage.path)?.is_dir() {
            fs::remove_dir_all(&stage.path)
        } else {
            fs::remove_file(&stage.path)
        }
    }
    fn undo(
        &mut self,
        request: &FileRequest,
        cancel: &Cancel,
        progress: &mut impl FnMut(OperationProgress),
    ) -> FileReport {
        self.apply_history(history::HistoryDirection::Undo, request, cancel, progress)
    }
}
