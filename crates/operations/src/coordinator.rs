//! One serialized mutation coordinator, immutable captures and guarded undo.
use fm_contracts::*;
use fm_platform_windows::{self as platform, mutations};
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

pub mod authorization;
pub mod native_move;
mod retirement;
mod recycle_observation;
mod recycle_budget;
mod cross_admission;
pub mod recovery_state;
mod recovery_store;
mod stamp_receipt;
mod streams;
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
// In-memory paths are not the durable receipt encoding. Bound both separately.
const TREE_PATH_MEMORY_LIMIT: usize = 16 * 1024 * 1024;
const UNDO_METADATA_LIMIT: usize = 16 * 1024 * 1024;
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
    Restore(Saved),
}
#[derive(Clone, Serialize, Deserialize)]
struct Transaction {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    authority: Vec<LocatedFile>,
    relocations: Vec<history::HistoryRelocation>,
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
fn reparse(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    meta.file_attributes() & 0x400 != 0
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
    manifest_impl(root, cancel, owned, false)
}
fn recycle_manifest(root: &LocatedFile, cancel: &Cancel) -> io::Result<Vec<Stamp>> {
    manifest_impl(root, cancel, None, true)
}
fn manifest_impl(root:&LocatedFile,cancel:&Cancel,owned:Option<&File>, recycle:bool)->io::Result<Vec<Stamp>> {
    // The OS error otherwise crosses the report boundary without the nested path.
    // Keep unrelated errors and every non-recycle call unchanged.
    let named = |path: &Path, e: io::Error| {
        if recycle && matches!(e.raw_os_error(), Some(5 | 32 | 33)) {
            io::Error::new(e.kind(),format!("{}: {}",path.display(),e))
        } else {e}
    };
    platform::verify(root).map_err(|e|named(&root.path,e))?;
    let mut queue = VecDeque::from([root.path.clone()]);
    let mut stamps = Vec::new();
    let mut path_budget = 0usize;
    let mut hash_buffer = Vec::new();
    while let Some(path) = queue.pop_front() {
        (|| -> io::Result<()> {
        check(cancel)?;
        if stamps.len() + queue.len() >= ENTRY_LIMIT {
            return Err(error(
                "tree exceeds 65536-entry safety budget; nothing silently truncated",
            ));
        }
        let own = if path == root.path { owned } else { None };
        let meta = if let Some(handle) = own {
            handle.metadata()?
        } else {
            fs::symlink_metadata(&path)?
        };
        if reparse(&meta) || !meta.is_file() && !meta.is_dir() {
            return Err(error(
                "reparse points and special files require a separate explicit policy",
            ));
        }
        if path.to_str().is_none() {
            return Err(error(
                "M3 mutation receipts require Unicode paths; raw UTF-16 remains readable and original is retained",
            ));
        }
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x4000 != 0 {
                return Err(error(
                    "encrypted files need security-preserving transfer receipts; original retained",
                ));
            }
        }
        let file = platform::locate(&path)?;
        use std::os::windows::ffi::OsStrExt;
        path_budget = path_budget.saturating_add(path.as_os_str().encode_wide().count() * 4 + 256);
        if path_budget > TREE_PATH_MEMORY_LIMIT {
            return Err(error(
                "tree path/metadata budget reached; original retained, no truncation",
            ));
        }
        let relative = LocatedFile {
            id: file.id,
            path: path
                .strip_prefix(&root.path)
                .map_err(io::Error::other)?
                .to_owned(),
        };
        let modified = if meta.is_file() {
            meta.modified()?
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(io::Error::other)?
                .as_nanos() as u64
        } else {
            0
        };
        let (digest, streams) = if meta.is_file() {
            let mut input = if let Some(handle) = own {
                let mut file = handle.try_clone()?;
                use std::io::Seek;
                file.seek(std::io::SeekFrom::Start(0))?;
                file
            } else {
                platform::source_lease(&path, false)?
            };
            if platform::identity(&input)? != file.id {
                return Err(error("source identity changed while reading"));
            }
            let digest = fingerprint(&mut input, cancel, &mut hash_buffer)?;
            let streams = streams::stamp(&input, &file, cancel, &mut hash_buffer)?;
            let after = input.metadata()?;
            if after.len() != meta.len() || after.modified()? != meta.modified()? {
                return Err(error("source changed while reading"));
            }
            (digest, streams)
        } else {
            let lease;
            let directory = if let Some(handle) = own {
                handle
            } else {
                lease = streams::directory_lease(&path)?;
                &lease
            };
            if platform::identity(directory)? != file.id {
                return Err(error("Directory identity changed while reading"));
            }
            ([0; 32], streams::stamp(directory, &file, cancel, &mut hash_buffer)?)
        };
        if meta.is_dir() {
            for entry in fs::read_dir(&path)? {
                check(cancel)?;
                if stamps.len() + queue.len() >= ENTRY_LIMIT {
                    return Err(error("tree exceeds entry budget"));
                }
                queue.push_back(entry?.path());
            }
        }
        stamps.push(Stamp {
            file,
            relative,
            directory: meta.is_dir(),
            size: if meta.is_file() { meta.len() } else { 0 },
            modified,
            digest,
            streams,
        });
        Ok(())
        })().map_err(|e|named(&path,e))?;
    }
    drop(hash_buffer);
    stamps.sort_by(|a, b| a.relative.path.cmp(&b.relative.path));
    if metadata_bytes(&stamps)? > TREE_METADATA_LIMIT {
        return Err(error(
            "tree receipt exceeds 2 MiB metadata budget; original retained",
        ));
    }
    Ok(stamps)
}
fn same_tree(a: &[Stamp], b: &[Stamp], identities: bool) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| {
            a.relative.path == b.relative.path
                && a.directory == b.directory
                && a.size == b.size
                && a.digest == b.digest
                && a.streams == b.streams
                && a.modified == b.modified
                && (!identities || a.file.id == b.file.id)
        })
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
        let parent = journal_path
            .parent()
            .ok_or_else(|| error("journal directory missing"))?;
        fs::create_dir_all(parent)?;
        let journal = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .share_mode(1)
            .open(journal_path)?;
        Ok(Self {
            provenance: None,
            #[cfg(test)]
            available_space: None,
            #[cfg(test)]
            shell_failure_after_receipt: false,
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
        if reparse(&fs::symlink_metadata(&file.path)?) {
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
            || reparse(&fs::symlink_metadata(&target.path)?)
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
                let stamp = match inverse {
                    Inverse::Remove { stamp, .. } | Inverse::MoveBack { stamp, .. } => stamp,
                    Inverse::Restore(s) => &s.stamp,
                };
                bytes = bytes.saturating_add(metadata_bytes(stamp)?);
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
                self.sample(source)?;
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
            let outcome = self.one(request, content, item, cancel, &mut progress, &mut conflict, &mut tx);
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
                        Inverse::Remove { file, .. } | Inverse::MoveBack { file, .. } => {
                            Some(file.clone())
                        }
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
        reserved: u64,
        reserved_metadata: usize,
        cancel: &Cancel,
        conflict: &mut impl FnMut(FileConflict) -> ConflictChoice,
        tx: &mut Transaction,
    ) -> io::Result<Option<PathBuf>> {
        if let Some(name) = name.to_str() {
            validate_name(name)?;
        }
        let parent = &request.captured.target.path;
        let path = parent.join(name);
        if !path.try_exists()? {
            return Ok(Some(path));
        }
        let existing = platform::locate(&path)?;
        if existing.id == source.id {
            let case_only = matches!(request.command, FileCommand::Rename { .. })
                && source.path.file_name().is_some_and(|old| {
                    old != name
                        && old
                            .to_str()
                            .zip(name.to_str())
                            .is_some_and(|(old, name)| old.eq_ignore_ascii_case(name))
                });
            return if case_only {
                Ok(Some(path))
            } else {
                Err(error("source and destination refer to the same object"))
            };
        }
        self.sample(&existing)?;
        let existing_stamp = manifest(&existing, cancel)?;
        let choice = conflict(FileConflict {
            operation: request.captured.id,
            item,
            source: source.clone(),
            directory: fs::symlink_metadata(&path)?.is_dir(),
            existing: existing.clone(),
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
                let name=name.to_str().ok_or_else(||error("keep-both name requires valid Unicode; plain transfer preserves raw UTF-16"))?;
                let stem = Path::new(name)
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy();
                let ext = Path::new(name)
                    .extension()
                    .map(|e| format!(".{}", e.to_string_lossy()))
                    .unwrap_or_default();
                for n in 1..10_000 {
                    check(cancel)?;
                    let p = parent.join(format!("{stem} ({n}){ext}"));
                    if !p.try_exists()? {
                        return Ok(Some(p));
                    }
                }
                Err(error("keep-both name budget exhausted"))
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
                self.backup_before_replace(&existing, &stamp, reserved, cancel)?;
                let retired = self.saved(&existing, stamp, cancel)?;
                tx.retained += bytes;
                tx.inverse.push(Inverse::Restore(retired.saved));
                if let Some(message)=retired.failure { return Err(error(message)); }
                Ok(Some(path))
            }
        }
    }
    fn one(
        &mut self,
        request: &FileRequest,
        content: Option<&[u8]>,
        item: usize,
        cancel: &Cancel,
        progress: &mut impl FnMut(OperationProgress),
        conflict: &mut impl FnMut(FileConflict) -> ConflictChoice,
        tx: &mut Transaction,
    ) -> io::Result<(Option<LocatedFile>, bool, ItemState)> {
        let intent = &request.captured;
        progress(OperationProgress {
            operation: intent.id,
            detail: Some(OperationProgressDetail::ItemStarted { index: item,
                total: if matches!(request.command, FileCommand::Create { .. } | FileCommand::CreateFromTemplate { .. }) { 1 } else { intent.sources.len() } }),
            completed_bytes: 0,
            total_bytes: 0,
            phase: format!("preflight item {}", item + 1),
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
            FileCommand::Recycle => {
                let source = &intent.sources[item];
                self.sample(source)?;
                let stamp = recycle_manifest(source, cancel)?;
                let bytes = tree_bytes(&stamp);
                self.budget(bytes + tx.retained)?;
                self.metadata_budget(tx, metadata_bytes(&stamp)?)?;
                self.recycle_lifecycle_budget(request, tx, &stamp)?;
                let retired = self.saved(source, stamp, cancel)?;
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
                let initial = manifest(source, cancel)?;
                let bytes = tree_bytes(&initial);
                // Check real execution capacity before any conflicting object is recycled.
                let same_volume_move = (transfer.is_none() || transfer == Some(OperationKind::Move))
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
                self.metadata_budget(tx, metadata_bytes(&initial)?.saturating_mul(3))?;
                let Some(destination) = self.destination(
                    request,
                    item,
                    source,
                    &name,
                    bytes,
                    metadata_bytes(&initial)?.saturating_mul(2),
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
                if is_move && source.id.volume == intent.target.id.volume {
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
                    drop(lease);
                    let file = LocatedFile {
                        id: source.id,
                        path: destination,
                    };
                    let stamp = relocate_manifest(&initial, &file);
                    tx.retained += bytes;
                    tx.inverse.push(Inverse::MoveBack {
                        file: file.clone(),
                        stamp: stamp.clone(),
                        original: source.path.clone(),
                        parent,
                    });
                    match manifest(&file, &Cancel::default()) {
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
                    self.copy_stage(source, &initial, &stage, intent.id, cancel, progress)?;
                let commit = (|| -> io::Result<Vec<Stamp>> {
                    check(cancel)?;
                    platform::verify(&intent.target)?;
                    if !same_tree(&initial, &manifest(source, cancel)?, true) {
                        return Err(error("source tree changed before publication"));
                    }
                    let verified = manifest(&staged, cancel)?;
                    if !same_tree(&initial, &verified, false) {
                        return Err(error("copy verification failed; source retained"));
                    }
                    self.log(serde_json::json!({"event":"before_publish","source":source,"stage":staged,"destination":destination}))?;
                    platform::publish_no_replace(&stage, &destination)?;
                    Ok(verified)
                })();
                let verified = match commit {
                    Ok(stamp) => stamp,
                    Err(e) => {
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
                progress(OperationProgress {
                    operation: intent.id,
                    detail: Some(OperationProgressDetail::Bytes { completed: bytes, total: Some(bytes) }),
                    completed_bytes: bytes,
                    total_bytes: bytes,
                    phase: "verified publication".into(),
                });
                if is_move {
                    // Cross-volume source retires into the real recycle bin only after full verification.
                    // Cancellation after publication leaves the original plus an undoable published copy.
                    check(cancel)?;
                    // Publication exposes a writable destination. Recheck its actual
                    // content before retiring the only original source location.
                    if !same_tree(&stamp,&manifest(&file,cancel)?,true) {
                        return Err(error("published destination changed; original source retained"));
                    }
                    if !same_tree(&initial, &manifest(source, cancel)?, true) {
                        return Err(error("source changed after publication; both retained"));
                    }
                    let retired = self.saved(source, initial, cancel)?;
                    tx.inverse.push(Inverse::Restore(retired.saved));
                    if let Some(message)=retired.failure { return Err(error(message)); }
                    tx.relocations.push(history::HistoryRelocation {
                        source: source.clone(),
                        destination: file.clone(),
                    });
                }
                Ok((Some(file), is_move, ItemState::Complete))
            }
            FileCommand::Undo | FileCommand::Redo | FileCommand::BatchRename { .. } => {
                unreachable!()
            }
        }
    }
    fn copy_stage(
        &self,
        source: &LocatedFile,
        tree: &[Stamp],
        stage: &Path,
        op: u64,
        cancel: &Cancel,
        progress: &mut impl FnMut(OperationProgress),
    ) -> io::Result<LocatedFile> {
        let mut staged = None;
        let result = (|| -> io::Result<LocatedFile> {
            let total = tree_bytes(tree);
            self.require_space(stage.parent().ok_or_else(|| error("Stage parent missing"))?, total, tree.len())?;
            let mut copied = 0;
            let mut buffer = vec![0; 128 * 1024];
            for s in tree {
                progress(OperationProgress { operation: op, completed_bytes: copied, total_bytes: total,
                    phase: "copy-checkpoint".into(), detail: Some(OperationProgressDetail::CopyCheckpoint { completed: copied, total: Some(total) }) });
                check(cancel)?;
                let path = tree_path(stage, &s.relative.path);
                let original = tree_path(&source.path, &s.relative.path);
                let mut advance = |count: u64| {
                    copied += count;
                    progress(OperationProgress {
                        operation: op,
                        detail: Some(OperationProgressDetail::CopyCheckpoint { completed: copied, total: Some(total) }),
                        completed_bytes: copied,
                        total_bytes: total,
                        phase: "copy".into(),
                    });
                };
                if s.directory {
                    fs::create_dir(&path)?;
                    if staged.is_none() {
                        staged = Some(platform::locate(stage)?);
                    }
                    if !s.streams.is_empty() {
                        let directory = streams::directory_lease(&path)?;
                        streams::stage(&original, &path, s, platform::identity(&directory)?, cancel,
                            &mut buffer, &mut advance)?;
                    }
                } else {
                    let mut input = platform::source_lease(&original, false)?;
                    if platform::identity(&input)? != s.file.id {
                        return Err(error("source changed during staged copy"));
                    }
                    let mut output = platform::staging(&path)?;
                    if staged.is_none() {
                        staged = Some(LocatedFile {
                            id: platform::identity(&output)?,
                            path: stage.to_owned(),
                        });
                    }
                    let mut hash = Sha256::new();
                    loop {
                        check(cancel)?;
                        let n = input.read(&mut buffer)?;
                        if n == 0 {
                            break;
                        }
                        output.write_all(&buffer[..n])?;
                        hash.update(&buffer[..n]);
                        advance(n as u64);
                    }
                    if <[u8; 32]>::from(hash.finalize()) != s.digest {
                        return Err(error("source content changed during copy"));
                    }
                    streams::stage(&original, &path, s, platform::identity(&output)?, cancel,
                        &mut buffer, &mut advance)?;
                    output.set_times(
                        fs::FileTimes::new().set_modified(input.metadata()?.modified()?),
                    )?;
                    output.sync_all()?;
                }
                if staged.is_none() {
                    staged = Some(platform::locate(stage)?);
                }
            }
            platform::locate(stage)
        })();
        progress(OperationProgress { operation: op, completed_bytes: 0, total_bytes: 0,
            phase: "copy-pause-window-ended".into(), detail: Some(OperationProgressDetail::CopyPhaseEnded) });
        if result.is_err() {
            // A file stage can exist before the first completed read; capture only the exclusively created object.
            if let Some(file) = staged {
                self.cleanup_stage(&file)?;
            }
        }
        result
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
