//! FilesMate filename index. Each searchable snapshot has its own SQLite database.

mod live;
mod packed;
mod postings;
mod query_blocks;
#[cfg(test)]
mod tests;
mod volume;

use fm_contracts::FileId;
use fm_platform_windows::ntfs::Volume;
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, TransactionBehavior, params, params_from_iter,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    error::Error,
    ffi::{OsStr, OsString},
    fmt::Write as _,
    fs,
    io::{self, BufRead},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::MetadataExt,
    },
    path::{Path, PathBuf},
    time::Duration,
};

pub use live::{
    LiveBuildMethod, LiveChangeView, LiveChanges, LiveCheck, LiveIndex, LiveJournalProgress,
    LiveJournalStage, LivePhase, LiveRoot, LiveStatus, MemoryBaseline, NtfsIndexMode,
    RefreshPolicy, deterministic_network_root_id,
};
pub use volume::{FollowVolume, SyncReport, build_volume};

static STORAGE_USAGE_EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Monotonic counter incremented whenever an index rebuild or WAL truncation
/// changes on-disk SQLite/WAL sizes so the Settings UI refreshes immediately.
pub fn storage_usage_epoch() -> u64 {
    STORAGE_USAGE_EPOCH.load(std::sync::atomic::Ordering::Acquire)
}

pub(crate) fn note_storage_usage_changed() {
    STORAGE_USAGE_EPOCH.fetch_add(1, std::sync::atomic::Ordering::Release);
}

pub type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

const APPLICATION_ID: i32 = 0x464d4e49;
const FORMAT_VERSION: i32 = 2;
const BLOCK_LIVE_FORMAT_VERSION: i32 = 3;
const TRIGRAM_LIVE_FORMAT_VERSION: i32 = 4;
const PREVIOUS_LIVE_FORMAT_VERSION: i32 = 5;
const COMPACT_V6_LIVE_FORMAT_VERSION: i32 = 6;
const PACKED_V7_LIVE_FORMAT_VERSION: i32 = 7;
const PACKED_V8_LIVE_FORMAT_VERSION: i32 = 8;
// Version 9 marks indexes built cleanly with the Everything-style NTFS MFT/USN
// engine and persisted directory FRN lookup blocks (`dir_frn_blocks`).
const LIVE_FORMAT_VERSION: i32 = 9;
const LIVE_GRAM_BYTES: usize = 2;
const LIVE_SEARCH_TEXT: &str = "coalesce(folded, lower(cast(name AS TEXT)))";
const DATABASE: &str = "filenames.sqlite";
const DIRECTORY: u32 = 0x10;
const REPARSE_POINT: u32 = 0x400;
const WIN32_PATH_LIMIT: usize = 32_767;

#[derive(Clone, Debug, Serialize, Deserialize)]
enum Source {
    Directory,
    Corpus,
    Volume { volume: Volume, storage: FileId },
    Live {
        directory: FileId,
        excluded: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        journal_volume: Option<Volume>,
        #[serde(default)]
        network: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        last_synced_unix_ms: Option<u64>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pending_rescan_dirs: Vec<PathBuf>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Checkpoint {
    journal_id: u64,
    next_usn: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct State {
    root: PathBuf,
    root_id: u64,
    source: Source,
    checkpoint: Option<Checkpoint>,
    revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    indexed_entries: Option<u64>,
}

struct Node {
    id: u64,
    parent: u64,
    name: OsString,
    attributes: u32,
}

#[derive(Debug)]
pub struct Match {
    pub path: PathBuf,
    pub name: OsString,
    pub is_dir: bool,
    pub attributes: u32,
    pub identity: Option<FileId>,
}

#[derive(Debug, Serialize)]
pub struct SnapshotInfo {
    pub entries: u64,
    pub next_usn: Option<i64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PostingLayout {
    Rows,
    Blocks,
    Trigrams,
    Compact,
    Packed,
}

impl PostingLayout {
    fn width(self) -> usize {
        match self {
            Self::Rows | Self::Blocks => 4,
            Self::Trigrams => 3,
            Self::Compact | Self::Packed => LIVE_GRAM_BYTES,
        }
    }

    fn compact_names(self) -> bool {
        matches!(self, Self::Trigrams | Self::Compact | Self::Packed)
    }

    fn filename(self, raw: &[u8]) -> Result<OsString> {
        if !self.compact_names() {
            return decode_name(raw);
        }
        match raw.strip_prefix(&[0xff]) {
            Some(wide) => decode_name(wide),
            None => Ok(OsString::from(std::str::from_utf8(raw)?)),
        }
    }

    fn search_text(self) -> &'static str {
        if self.compact_names() { LIVE_SEARCH_TEXT } else { "folded" }
    }
}

fn obsolete_live_format(version: i32) -> bool {
    matches!(
        version,
        FORMAT_VERSION
            | BLOCK_LIVE_FORMAT_VERSION
            | TRIGRAM_LIVE_FORMAT_VERSION
            | PREVIOUS_LIVE_FORMAT_VERSION
            | COMPACT_V6_LIVE_FORMAT_VERSION
            | PACKED_V7_LIVE_FORMAT_VERSION
            | PACKED_V8_LIVE_FORMAT_VERSION
    )
}

pub struct Snapshot(Connection, PostingLayout);

impl Snapshot {
    pub fn open(storage: &Path) -> Result<Self> {
        let (db, layout) = open(storage, false)?;
        Ok(Self(db, layout))
    }

    pub fn info(&self) -> Result<SnapshotInfo> {
        let view = self.0.unchecked_transaction()?;
        let state = state(&view)?;
        let entries = match state.indexed_entries {
            Some(entries) => entries,
            None if self.1 == PostingLayout::Packed => packed::count_live_entries(&view)?,
            None => view.query_row("SELECT count(*) FROM nodes", [], |row| row.get(0))?,
        };
        Ok(SnapshotInfo {
            entries,
            next_usn: state.checkpoint.map(|cursor| cursor.next_usn),
        })
    }

    pub fn source_root(&self) -> Result<PathBuf> {
        let state = state(&self.0)?;
        if matches!(state.source, Source::Corpus) || !state.root.is_absolute() {
            return Err("A synthetic filename corpus has no filesystem source root".into());
        }
        Ok(state.root)
    }

    /// Returns true if this snapshot belongs to a NAS / network share root.
    pub fn is_network_snapshot(&self) -> Result<bool> {
        let state = state(&self.0)?;
        Ok(matches!(state.source, Source::Live { network: true, .. }))
    }

    /// Last successful sync timestamp (Unix ms) recorded for a network snapshot.
    pub fn last_synced_unix_ms(&self) -> Result<Option<u64>> {
        let state = state(&self.0)?;
        match state.source {
            Source::Live { last_synced_unix_ms, .. } => Ok(last_synced_unix_ms),
            _ => Ok(None),
        }
    }

    /// Live stores bind the persisted paths to the actual directory being watched.
    /// Network snapshots stay searchable offline without pinging SMB.
    pub fn source_identity(&self) -> Result<Option<FileId>> {
        let state = state(&self.0)?;
        if let Source::Live { directory, network, .. } = state.source {
            if network {
                return Ok(Some(directory));
            }
            let entry = fm_platform_windows::inspect(&state.root)?;
            if !entry.is_dir || entry.is_link || entry.file.id != directory {
                return Err("Native index source identity changed".into());
            }
            return Ok(Some(directory));
        }
        Ok(None)
    }

    pub fn revision(&self) -> Result<u64> {
        Ok(state(&self.0)?.revision)
    }

    pub fn release_read_cache(&self) -> Result<()> {
        self.0.release_memory()?;
        Ok(())
    }

    pub fn search(&self, text: &str, limit: usize) -> Result<Vec<Match>> {
        if text.trim().is_empty() {
            return Ok(Vec::new());
        }
        self.search_matching(text, limit, true, |_| true)
    }

    pub fn search_filtered(
        &self,
        text: &str,
        limit: usize,
        accept: impl FnMut(&Match) -> bool,
        cancelled: impl FnMut() -> bool + Send + 'static,
    ) -> Result<Vec<Match>> {
        if self.1 == PostingLayout::Packed {
            if limit > 1000 {
                return Err("Filename search accepts up to 1000 results".into());
            }
            if limit == 0 {
                return Ok(Vec::new());
            }
            let cancel_flag = std::sync::Arc::new(std::sync::Mutex::new(cancelled));
            let sql_cancel = cancel_flag.clone();
            let mut accept = accept;
            let mut hits = Vec::new();
            let check_stop = move || -> Result<bool> {
                if (cancel_flag.lock().unwrap_or_else(|e| e.into_inner()))() {
                    return Err(io::Error::new(
                        io::ErrorKind::Interrupted,
                        "Filename search cancelled",
                    )
                    .into());
                }
                Ok(false)
            };
            self.with_cancel(
                move || (sql_cancel.lock().unwrap_or_else(|e| e.into_inner()))(),
                || {
                    self.visit_packed(
                        text,
                        |_, _| Some(()),
                        |candidate, ()| {
                            if accept(&candidate) {
                                hits.push(candidate);
                            }
                            hits.len() < limit
                        },
                        |_| {},
                        check_stop,
                    )
                },
            )?;
            return Ok(hits);
        }
        self.with_cancel(cancelled, || self.search_matching(text, limit, false, accept))
    }

    /// Visit candidates in a single committed read view. The caller chooses
    /// when to finish and can maintain a bounded result window in memory.
    /// The returned revision is the one supplying the rows, even while the
    /// live writer publishes a newer revision on a different connection.
    pub fn visit_filtered(
        &self,
        text: &str,
        mut visit: impl FnMut(Match) -> bool,
        cancelled: impl FnMut() -> bool + Send + 'static,
    ) -> Result<u64> {
        if self.1 == PostingLayout::Packed {
            let cancel_flag = std::sync::Arc::new(std::sync::Mutex::new(cancelled));
            let sql_cancel = cancel_flag.clone();
            let check_stop = move || -> Result<bool> {
                if (cancel_flag.lock().unwrap_or_else(|e| e.into_inner()))() {
                    return Err(io::Error::new(
                        io::ErrorKind::Interrupted,
                        "Filename search cancelled",
                    )
                    .into());
                }
                Ok(false)
            };
            return self.with_cancel(
                move || (sql_cancel.lock().unwrap_or_else(|e| e.into_inner()))(),
                || self.visit_packed(text, |_, _| Some(()), |hit, ()| visit(hit), |_| {}, check_stop),
            );
        }
        self.with_cancel(cancelled, || {
            self.visit_matching(text, false, |_, _| Some(()), |hit, ()| visit(hit), |_| {})
        })
    }

    /// A time limit can end even a SQL scan that has not found a match. The
    /// returned revision still belongs to the exact read transaction visited.
    pub fn visit_filtered_until(
        &self,
        text: &str,
        deadline: std::time::Instant,
        mut visit: impl FnMut(Match) -> bool,
        cancelled: impl FnMut() -> bool + Send + 'static,
    ) -> Result<(u64, bool)> {
        self.visit_filtered_until_selected(text, deadline, |_, _| Some(()), |hit, ()| visit(hit), cancelled)
    }

    /// Skip proven nonmatches using the stored name and type. For privileged
    /// volume snapshots the selector runs only after the same path access
    /// and identity checks as the visitor.
    pub fn visit_filtered_until_selected<T>(
        &self,
        text: &str,
        deadline: std::time::Instant,
        select: impl FnMut(&OsStr, bool) -> Option<T>,
        visit: impl FnMut(Match, T) -> bool,
        cancelled: impl FnMut() -> bool + Send + 'static,
    ) -> Result<(u64, bool)> {
        if self.1 == PostingLayout::Packed {
            let trimmed = text.trim();
            let terms: &[&str] = if trimmed.is_empty() { &[] } else { &[trimmed] };
            return self.visit_filtered_until_selected_terms(
                terms, Some(deadline), select, visit, cancelled,
            );
        }
        self.visit_filtered_until_selected_legacy(text, Some(deadline), select, visit, cancelled)
    }

    /// Multi-term conjunction query for v7 packed snapshots. Intersects 3-gram/2-gram
    /// block postings and 4-gram Bloom filters across all required fragments.
    pub fn visit_filtered_until_selected_terms<T>(
        &self,
        terms: &[&str],
        deadline: impl Into<Option<std::time::Instant>>,
        mut select: impl FnMut(&OsStr, bool) -> Option<T>,
        mut visit: impl FnMut(Match, T) -> bool,
        cancelled: impl FnMut() -> bool + Send + 'static,
    ) -> Result<(u64, bool)> {
        let deadline = deadline.into();
        if self.1 != PostingLayout::Packed {
            return self.visit_filtered_until_selected_legacy(
                terms.first().copied().unwrap_or(""),
                deadline,
                select,
                visit,
                cancelled,
            );
        }
        use std::sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}};
        let timed_out = Arc::new(AtomicBool::new(false));
        let expired = move |flag: &AtomicBool| {
            if deadline.is_none_or(|deadline| std::time::Instant::now() < deadline) { return false; }
            flag.store(true, Ordering::Relaxed);
            true
        };
        let cancel_fn = Arc::new(Mutex::new(cancelled));
        let sql_cancel = cancel_fn.clone();
        let sql_deadline = timed_out.clone();
        let loop_cancel = cancel_fn;
        let loop_deadline = timed_out.clone();
        let mut revision = None;
        let read = self.with_cancel(
            move || (sql_cancel.lock().unwrap_or_else(|e| e.into_inner()))() || expired(&sql_deadline),
            || {
                self.visit_packed_terms(
                    terms,
                    |name, is_dir| {
                        if expired(&timed_out) { return None; }
                        select(name, is_dir)
                    },
                    |hit, state| !expired(&timed_out) && visit(hit, state),
                    |opened| revision = Some(opened),
                    move || {
                        if (loop_cancel.lock().unwrap_or_else(|e| e.into_inner()))() {
                            return Err(io::Error::new(
                                io::ErrorKind::Interrupted,
                                "Filename search cancelled",
                            )
                            .into());
                        }
                        Ok(expired(&loop_deadline))
                    },
                )
            },
        );
        let complete = !timed_out.load(Ordering::Relaxed);
        match read {
            Ok(revision) => Ok((revision, complete)),
            Err(error) if !complete
                && matches!(error.downcast_ref::<rusqlite::Error>(),
                    Some(rusqlite::Error::SqliteFailure(code, _))
                        if code.code == rusqlite::ErrorCode::OperationInterrupted)
                && let Some(revision) = revision => Ok((revision, false)),
            Err(error) => Err(error),
        }
    }

    fn visit_filtered_until_selected_legacy<T>(
        &self,
        text: &str,
        deadline: Option<std::time::Instant>,
        mut select: impl FnMut(&OsStr, bool) -> Option<T>,
        mut visit: impl FnMut(Match, T) -> bool,
        mut cancelled: impl FnMut() -> bool + Send + 'static,
    ) -> Result<(u64, bool)> {
        use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
        let timed_out = Arc::new(AtomicBool::new(false));
        let expired = move |flag: &AtomicBool| {
            if deadline.is_none_or(|deadline| std::time::Instant::now() < deadline) { return false; }
            flag.store(true, Ordering::Relaxed);
            true
        };
        let sql_deadline = timed_out.clone();
        let mut revision = None;
        let read = self.with_cancel(
            move || cancelled() || expired(&sql_deadline),
            || self.visit_matching(text, false,
                |name, is_dir| {
                    if expired(&timed_out) { return None; }
                    select(name, is_dir)
                },
                |hit, state| !expired(&timed_out) && visit(hit, state),
                |opened| revision = Some(opened)),
        );
        let complete = !timed_out.load(Ordering::Relaxed);
        match read {
            Ok(revision) => Ok((revision, complete)),
            Err(error) if !complete
                && matches!(error.downcast_ref::<rusqlite::Error>(),
                    Some(rusqlite::Error::SqliteFailure(code, _))
                        if code.code == rusqlite::ErrorCode::OperationInterrupted)
                && let Some(revision) = revision => Ok((revision, false)),
            Err(error) => Err(error),
        }
    }

    fn visit_packed<T>(
        &self,
        text: &str,
        select: impl FnMut(&OsStr, bool) -> Option<T>,
        visit: impl FnMut(Match, T) -> bool,
        opened: impl FnOnce(u64),
        check_stop: impl FnMut() -> Result<bool>,
    ) -> Result<u64> {
        let trimmed = text.trim();
        let terms: &[&str] = if trimmed.is_empty() { &[] } else { &[trimmed] };
        self.visit_packed_terms(terms, select, visit, opened, check_stop)
    }

    fn visit_packed_terms<T>(
        &self,
        terms: &[&str],
        select: impl FnMut(&OsStr, bool) -> Option<T>,
        visit: impl FnMut(Match, T) -> bool,
        opened: impl FnOnce(u64),
        check_stop: impl FnMut() -> Result<bool>,
    ) -> Result<u64> {
        let mut folded_owned = Vec::with_capacity(terms.len());
        let mut total_bytes = 0usize;
        for &term in terms {
            let trimmed = term.trim();
            if trimmed.is_empty() {
                continue;
            }
            total_bytes = total_bytes.saturating_add(trimmed.len());
            if total_bytes > 2048 || trimmed.len() > 1024 {
                return Err("Filename search accepts up to 1024 query bytes".into());
            }
            folded_owned.push(fold(trimmed));
        }
        let folded_refs: Vec<&str> = folded_owned.iter().map(String::as_str).collect();
        let view = self.0.unchecked_transaction()?;
        let state = state(&view)?;
        opened(state.revision);
        packed::visit_terms(&view, &state, &folded_refs, select, visit, check_stop)?;
        Ok(state.revision)
    }

    fn with_cancel<T>(
        &self,
        mut cancelled: impl FnMut() -> bool + Send + 'static,
        read: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        if cancelled() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "Filename search cancelled").into());
        }
        self.0.progress_handler(256, Some(cancelled))?;
        let result = read();
        self.0.progress_handler(0, None::<fn() -> bool>)?;
        result
    }

    fn search_matching(
        &self,
        text: &str,
        limit: usize,
        short_postings: bool,
        mut accept: impl FnMut(&Match) -> bool,
    ) -> Result<Vec<Match>> {
        if limit > 1000 { return Err("Filename search accepts up to 1000 results".into()); }
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut hits = Vec::new();
        if self.1 == PostingLayout::Packed {
            self.visit_packed(
                text,
                |_, _| Some(()),
                |candidate, ()| {
                    if accept(&candidate) {
                        hits.push(candidate);
                    }
                    hits.len() < limit
                },
                |_| {},
                || Ok(false),
            )?;
            return Ok(hits);
        }
        self.visit_matching(text, short_postings, |_, _| Some(()), |candidate, ()| {
            if accept(&candidate) { hits.push(candidate); }
            hits.len() < limit
        }, |_| {})?;
        Ok(hits)
    }

    fn visit_matching<T>(
        &self,
        text: &str,
        short_postings: bool,
        mut select: impl FnMut(&OsStr, bool) -> Option<T>,
        mut visit: impl FnMut(Match, T) -> bool,
        opened: impl FnOnce(u64),
    ) -> Result<u64> {
        let text = text.trim();
        if text.len() > 1024 { return Err("Filename search accepts up to 1024 query bytes".into()); }
        let folded = fold(text);
        let view = self.0.unchecked_transaction()?;
        let state = state(&view)?;
        opened(state.revision);
        // A cached v6 connection can outlive the atomic layout upgrade.
        // Use the layout from this read transaction before querying tables.
        let layout = self.1;
        if layout == PostingLayout::Packed {
            let terms: &[&str] = if folded.is_empty() { &[] } else { &[&folded] };
            packed::visit_terms(&view, &state, terms, select, visit, || Ok(false))?;
            return Ok(state.revision);
        }
        let bytes = folded.as_bytes();
        let width = layout.width();
        let prefix_range = (short_postings && (2..width).contains(&bytes.len())).then(|| {
            let first = packed_key(bytes, width);
            let suffix_mask = (1_i64 << (8 * (width - bytes.len()))) - 1;
            (first, first | suffix_mask)
        });
        let grams = packed_windows(&folded, width, width);
        let check_delta = layout == PostingLayout::Compact && !grams.is_empty();
        let mut missing_gram = false;
        let mut ranked_grams = Vec::with_capacity(grams.len());
        if !grams.is_empty() {
            let mut count = view.prepare("SELECT hits FROM gram_counts WHERE gram = ?1")?;
            for gram in grams {
                let Some(hits) = count
                    .query_row([gram], |row| row.get::<_, u64>(0))
                    .optional()?
                else {
                    missing_gram = true;
                    break;
                };
                ranked_grams.push((hits, gram));
            }
        }
        ranked_grams.sort_unstable();
        // Intersect selective posting lists before visiting the wider node table. Using
        // only the smallest list makes a query with common fragments expensive.
        let gram_limit = if ranked_grams.first().is_some_and(|(hits, _)| *hits > 128) {
            5
        } else {
            1
        };
        ranked_grams.truncate(gram_limit);

        let mut paths = ParentPaths {
            lookup: view.prepare("SELECT parent, name, attributes FROM nodes WHERE id = ?1")?,
            state: &state,
            layout: layout,
            root_units: state.root.as_os_str().encode_wide().count(),
            known: HashMap::new(),
        };
        let mut seen = HashSet::new();
        let privileged_volume = matches!(&state.source, Source::Volume { .. });
        let mut visit_node = |node: Node| -> Result<bool> {
            if short_postings && prefix_range.is_some() && seen.contains(&node.id) {
                return Ok(true);
            }
            validate_name(&node.name)?;
            let is_dir = node.attributes & DIRECTORY != 0;
            let selection = if privileged_volume {
                None
            } else {
                let Some(selected) = select(&node.name, is_dir) else {
                    return Ok(true);
                };
                Some(selected)
            };
            let Some(path) = paths.resolve(&node)? else {
                return Ok(true);
            };
            let mut hit = Match {
                path,
                name: node.name,
                is_dir,
                attributes: node.attributes,
                identity: None,
            };
            if let Source::Volume { volume, .. } = &state.source {
                // A cached privileged volume enumeration is not a path-access grant.
                let Ok(current) = fm_platform_windows::locate(&hit.path) else {
                    return Ok(true);
                };
                if current.id != (FileId { volume: volume.serial, object: node.id }) {
                    return Ok(true);
                }
                hit.identity = Some(current.id);
            }
            let Some(selected) = selection.or_else(|| select(&hit.name, is_dir)) else {
                return Ok(true);
            };
            if short_postings && prefix_range.is_some() {
                seen.insert(node.id);
            }
            Ok(visit(hit, selected))
        };
        if check_delta && !query_blocks::visit_pending(&view, &folded, &mut visit_node)? {
            return Ok(state.revision);
        }
        if missing_gram {
            return Ok(state.revision);
        }
        if layout != PostingLayout::Rows && (prefix_range.is_some() || !ranked_grams.is_empty()) {
            query_blocks::visit(&view, &folded, prefix_range, &ranked_grams, layout, visit_node)?;
            return Ok(state.revision);
        }

        let ascii = bytes.first().copied().filter(|byte|
            layout == PostingLayout::Compact && bytes.len() == 1 && byte.is_ascii_alphanumeric(),
        );
        let sql = if prefix_range.is_some() {
            "SELECT n.id, n.parent, n.name, n.attributes FROM postings AS p
             CROSS JOIN nodes AS n ON n.id = p.node
             WHERE p.gram BETWEEN ?2 AND ?3 AND instr(n.folded, ?1) > 0
             ORDER BY p.gram, p.node"
                .to_owned()
        } else if ascii.is_some() {
            // An ASCII byte cannot occur inside a multi-byte UTF-8 character.
            // Match both cases in the stored bytes and check folded overrides
            // for names that need Unicode case mapping.
            "SELECT id, parent, name, attributes FROM nodes
             WHERE instr(coalesce(CAST(folded AS BLOB), name), ?1) > 0
                OR (?1 != ?2 AND folded IS NULL AND instr(name, ?2) > 0)
             ORDER BY id".to_owned()
        } else if ranked_grams.is_empty() {
            format!("SELECT id, parent, name, attributes FROM nodes WHERE instr({}, ?1) > 0 ORDER BY id",
                layout.search_text())
        } else {
            let mut sql =
                String::from("SELECT n.id, n.parent, n.name, n.attributes FROM postings AS p0");
            for i in 1..ranked_grams.len() {
                write!(
                    sql,
                    " CROSS JOIN postings AS p{i} ON p{i}.node = p0.node AND p{i}.gram = ?{}",
                    i + 2
                )?;
            }
            sql.push_str(" CROSS JOIN nodes AS n ON n.id = p0.node WHERE p0.gram = ?2 AND instr(n.folded, ?1) > 0 ORDER BY p0.node");
            sql
        };
        use rusqlite::types::Value;
        let mut values = match ascii {
            Some(lower) => vec![Value::Blob(vec![lower]), Value::Blob(vec![lower.to_ascii_uppercase()])],
            None => vec![Value::Text(folded)],
        };
        if let Some((min, max)) = prefix_range {
            values.extend([
                rusqlite::types::Value::Integer(min),
                rusqlite::types::Value::Integer(max),
            ]);
        }
        values.extend(
            ranked_grams
                .into_iter()
                .map(|(_, gram)| rusqlite::types::Value::Integer(gram)),
        );
        let mut candidates = view.prepare(&sql)?;
        let mut rows = candidates.query(params_from_iter(values))?;
        while let Some(row) = rows.next()? {
            let node = Node {
                id: row.get::<_, i64>(0)? as u64,
                parent: row.get::<_, i64>(1)? as u64,
                name: layout.filename(row.get_ref(2)?.as_blob()?)?,
                attributes: row.get(3)?,
            };
            if !visit_node(node)? { break; }
        }
        Ok(state.revision)
    }
}

pub fn build_directory(root: &Path, storage: &Path) -> Result<SnapshotInfo> {
    let root = root.canonicalize()?;
    if !root.is_dir() {
        return Err("The source must be a directory".into());
    }
    let mut db = create(storage)?;
    let storage = storage.canonicalize()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut writer = NodeWriter::new(&tx)?;
    let mut stack = vec![(1, fs::read_dir(&root)?)];
    let mut next_id = 2;
    while let Some((parent, entries)) = stack.last_mut() {
        let Some(entry) = entries.next() else {
            stack.pop();
            continue;
        };
        let entry = entry?;
        let path = entry.path();
        if path == storage {
            continue;
        }
        let attributes = fs::symlink_metadata(&path)?.file_attributes();
        let node = Node {
            id: next_id,
            parent: *parent,
            name: entry.file_name(),
            attributes,
        };
        writer.insert(&node)?;
        next_id += 1;
        if attributes & (DIRECTORY | REPARSE_POINT) == DIRECTORY {
            stack.push((node.id, fs::read_dir(path)?));
        }
    }
    drop(writer);
    finish_postings(&tx)?;
    write_state(
        &tx,
        &State {
            root,
            root_id: 1,
            source: Source::Directory,
            checkpoint: None,
            revision: 1,
            indexed_entries: None,
        },
    )?;
    tx.commit()?;
    Ok(SnapshotInfo {
        entries: next_id - 2,
        next_usn: None,
    })
}

/// Builds an isolated comparison snapshot from one UTF-8 filename per line.
pub fn build_corpus(names: impl BufRead, storage: &Path) -> Result<SnapshotInfo> {
    let mut db = create(storage)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut writer = NodeWriter::new(&tx)?;
    let mut entries = 0;
    for line in names.lines() {
        let name = line?;
        writer.insert(&Node {
            id: entries + 2,
            parent: 1,
            name: name.into(),
            attributes: 0,
        })?;
        entries += 1;
    }
    drop(writer);
    finish_postings(&tx)?;
    write_state(
        &tx,
        &State {
            root: PathBuf::new(),
            root_id: 1,
            source: Source::Corpus,
            checkpoint: None,
            revision: 1,
            indexed_entries: None,
        },
    )?;
    tx.commit()?;
    Ok(SnapshotInfo {
        entries,
        next_usn: None,
    })
}

fn open_file(path: &Path, flags: OpenFlags) -> Result<Connection> {
    // SQLite also opens sidecars by appending to this name. Use an extended
    // Windows path before the database itself reaches the traditional limit.
    if path.as_os_str().encode_wide().count() < 240 {
        return live::io_budget::open(path, flags, false);
    }
    let parent = path.parent().ok_or("An index database needs a parent directory")?;
    let name = path.file_name().ok_or("An index database needs a file name")?;
    let absolute = parent.canonicalize()?.join(name);
    live::io_budget::open(&absolute, flags, true)
}

fn create(storage: &Path) -> Result<Connection> {
    fs::create_dir(storage)?;
    let db = open_file(&storage.join(DATABASE), OpenFlags::default())?;
    configure(&db)?;
    db.execute_batch(
        "PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL; PRAGMA cache_size = -8192;",
    )?;
    db.execute_batch(include_str!("schema.sql"))?;
    Ok(db)
}

fn open(storage: &Path, write: bool) -> Result<(Connection, PostingLayout)> {
    let flags = if write {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    };
    let db = open_file(&storage.join(DATABASE), flags)?;
    configure(&db)?;
    let application_id =
        db.pragma_query_value(None, "application_id", |row| row.get::<_, i32>(0))?;
    let version = db.pragma_query_value(None, "user_version", |row| row.get::<_, i32>(0))?;
    let layout = match (application_id, version, write) {
        (APPLICATION_ID, FORMAT_VERSION, _) => PostingLayout::Rows,
        (APPLICATION_ID, BLOCK_LIVE_FORMAT_VERSION, false) => PostingLayout::Blocks,
        (APPLICATION_ID, TRIGRAM_LIVE_FORMAT_VERSION, false) => PostingLayout::Trigrams,
        (APPLICATION_ID, PREVIOUS_LIVE_FORMAT_VERSION | COMPACT_V6_LIVE_FORMAT_VERSION, false) => {
            PostingLayout::Compact
        }
        (
            APPLICATION_ID,
            PACKED_V7_LIVE_FORMAT_VERSION | PACKED_V8_LIVE_FORMAT_VERSION | LIVE_FORMAT_VERSION,
            false,
        ) => PostingLayout::Packed,
        _ => return Err("The directory is not a supported FilesMate filename snapshot".into()),
    };
    if write {
        db.execute_batch("PRAGMA synchronous = FULL; PRAGMA cache_size = -4096;")?;
    }
    if matches!(
        version,
        COMPACT_V6_LIVE_FORMAT_VERSION
            | PACKED_V7_LIVE_FORMAT_VERSION
            | PACKED_V8_LIVE_FORMAT_VERSION
            | LIVE_FORMAT_VERSION
    ) {
        db.set_db_config(rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
    }
    let saved = state(&db)?;
    if layout != PostingLayout::Rows && !matches!(saved.source, Source::Live { .. }) {
        return Err("The compact filename snapshot is not a live store".into());
    }
    Ok((db, layout))
}

fn configure(db: &Connection) -> Result<()> {
    db.busy_timeout(Duration::from_secs(2))?;
    // Bound the resident per-source page cache. The OS can still cache disk pages without
    // mapping an entire snapshot into the launcher's working set.
    db.execute_batch(
        "PRAGMA trusted_schema = OFF; PRAGMA cache_size = -1024; PRAGMA mmap_size = 0;",
    )?;
    Ok(())
}

fn state(db: &Connection) -> Result<State> {
    let encoded: String = db
        .query_row("SELECT state FROM snapshot WHERE id = 1", [], |row| {
            row.get(0)
        })
        .optional()?
        .ok_or("No complete filename snapshot has been committed")?;
    Ok(serde_json::from_str(&encoded)?)
}

fn write_state(db: &Connection, state: &State) -> Result<()> {
    db.execute(
        "INSERT INTO snapshot VALUES(1, ?1) ON CONFLICT(id) DO UPDATE SET state = excluded.state",
        [serde_json::to_string(state)?],
    )?;
    Ok(())
}

fn fold(text: &str) -> String {
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    text.chars().flat_map(char::to_lowercase).collect()
}

// Share one posting table between short prefixes and exact fixed-width keys.
// Final matching uses the full folded UTF-8 string.
fn packed_key(bytes: &[u8], width: usize) -> i64 {
    let mut key = [0; 4];
    key[..bytes.len()].copy_from_slice(bytes);
    i64::from(u32::from_be_bytes(key) >> (8 * (4 - width)))
}

fn packed_keys(text: &str, minimum: usize) -> Vec<i64> {
    packed_windows(text, minimum, 4)
}

fn packed_windows(text: &str, minimum: usize, width: usize) -> Vec<i64> {
    let mut keys = Vec::new();
    collect_packed_windows(text, minimum, width, &mut keys);
    keys
}

fn collect_packed_windows(text: &str, minimum: usize, width: usize, keys: &mut Vec<i64>) {
    keys.clear();
    let last = text.len().saturating_add(1).saturating_sub(minimum);
    let bytes = text.as_bytes();
    keys.extend((0..last)
        .map(|offset| packed_key(&bytes[offset..(offset + width).min(bytes.len())], width)));
    keys.sort_unstable();
    keys.dedup();
}

fn finish_postings(db: &Connection) -> Result<()> {
    db.execute_batch("INSERT INTO gram_counts SELECT gram, count(*) FROM postings GROUP BY gram;")?;
    db.execute_batch(include_str!("posting_triggers.sql"))?;
    Ok(())
}

fn validate_name(name: &OsStr) -> Result<()> {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.encode_wide().any(|c| matches!(c, 0 | 47 | 58 | 92))
    {
        return Err("A filename must be one Windows path component".into());
    }
    Ok(())
}

fn name_bytes(name: &OsStr) -> Result<Vec<u8>> {
    validate_name(name)?;
    Ok(name.encode_wide().flat_map(u16::to_le_bytes).collect())
}

fn decode_name(bytes: &[u8]) -> Result<OsString> {
    if bytes.len() % 2 != 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Invalid UTF-16 filename").into());
    }
    let words = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect::<Vec<_>>();
    Ok(OsString::from_wide(&words))
}

struct NodeWriter<'db> {
    node: rusqlite::Statement<'db>,
    posting: rusqlite::Statement<'db>,
}

impl<'db> NodeWriter<'db> {
    fn new(db: &'db Connection) -> Result<Self> {
        Ok(Self {
            node: db.prepare(
                "INSERT INTO nodes VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT(id) DO NOTHING",
            )?,
            posting: db.prepare("INSERT INTO postings VALUES (?1, ?2)")?,
        })
    }

    fn insert(&mut self, node: &Node) -> Result<bool> {
        let raw = name_bytes(&node.name)?;
        let folded = fold(&node.name.to_string_lossy());
        let inserted = self.node.execute(params![
            node.id as i64,
            node.parent as i64,
            raw,
            folded,
            node.attributes
        ])?;
        if inserted != 0 {
            for gram in packed_keys(&folded, 2) {
                self.posting.execute(params![gram, node.id as i64])?;
            }
        }
        Ok(inserted != 0)
    }
}

fn delete_node(db: &Connection, id: u64, folded: &str) -> Result<()> {
    let mut remove = db.prepare("DELETE FROM postings WHERE gram = ?1 AND node = ?2")?;
    for gram in packed_keys(folded, 2) {
        remove.execute(params![gram, id as i64])?;
    }
    db.execute("DELETE FROM nodes WHERE id = ?1", [id as i64])?;
    Ok(())
}

// A committed read has an immutable graph. Cache validated parent paths only
// in that view and continue to apply the same Win32 length budget to each leaf.
struct ParentPaths<'db, 'state> {
    lookup: rusqlite::Statement<'db>,
    state: &'state State,
    layout: PostingLayout,
    root_units: usize,
    known: HashMap<u64, (PathBuf, usize)>,
}

impl ParentPaths<'_, '_> {
    fn resolve(&mut self, node: &Node) -> Result<Option<PathBuf>> {
        let leaf_units = 1 + node.name.encode_wide().count();
        let mut units = self.root_units + leaf_units;
        if units > WIN32_PATH_LIMIT {
            return Ok(None);
        }
        if node.parent == self.state.root_id {
            return Ok(Some(self.state.root.join(&node.name)));
        }
        if let Some((path, parent_units)) = self.known.get(&node.parent) {
            return Ok((parent_units + leaf_units <= WIN32_PATH_LIMIT).then(|| path.join(&node.name)));
        }
        let mut parts = Vec::new();
        let mut parent = node.parent;
        let mut seen = HashSet::from([node.id]);
        while parent != self.state.root_id {
            if !seen.insert(parent) {
                return Ok(None);
            }
            let Some((next, raw, attributes)) = self.lookup
                .query_row([parent as i64], |row| {
                    Ok((
                        row.get::<_, i64>(0)? as u64,
                        row.get::<_, Vec<u8>>(1)?,
                        row.get::<_, u32>(2)?,
                    ))
                })
                .optional()?
            else {
                return Ok(None);
            };
            if attributes & (DIRECTORY | REPARSE_POINT) != DIRECTORY {
                return Ok(None);
            }
            let name = self.layout.filename(&raw)?;
            validate_name(&name)?;
            units += 1 + name.encode_wide().count();
            if units > WIN32_PATH_LIMIT {
                return Ok(None);
            }
            parts.push(name);
            parent = next;
        }
        let mut path = self.state.root.clone();
        path.extend(parts.into_iter().rev());
        let parent_units = units - leaf_units;
        if parent_units <= 1024 {
            if self.known.len() == 256 {
                self.known.clear();
            }
            self.known.insert(node.parent, (path.clone(), parent_units));
        }
        path.push(&node.name);
        Ok(Some(path))
    }
}
