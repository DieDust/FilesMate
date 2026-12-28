//! Cold-directory first-batch state machine, isolated from the product service.
//!
//! This module deliberately handles only one cold directory level. It never
//! mutates Catalog membership. A caller supplies native entries, displays the
//! provisional projection, then commits the final snapshot through Catalog.
//! `Complete` is withheld until both scan and Catalog commit succeed.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};

const MAX_CHANNEL_EVENTS: usize = 8;
const MAX_PUBLISHED_BATCH: usize = 256;
const MAX_PENDING_ROWS: usize = 8192;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct NativeIdentity {
    pub volume: u64,
    pub file: u128,
}

/// A path member, not a physical file: hard links at distinct paths stay distinct.
/// `normalized_absolute_path` is an absolute `PathBuf` so Windows paths stay
/// lossless. Preserve exact member spelling; case folding can merge distinct
/// members on case-sensitive directories.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct MemberKey {
    pub parent: NativeIdentity,
    pub normalized_absolute_path: PathBuf,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NativeEntry<T> {
    pub member: MemberKey,
    pub identity: NativeIdentity,
    pub name: String,
    pub is_directory: bool,
    pub sort_key: String,
    pub payload: T,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct TemporaryRowId {
    pub browse_id: u64,
    pub epoch: u64,
    pub slot: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProvisionalRow<T> {
    pub id: TemporaryRowId,
    pub entry: NativeEntry<T>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ScanEnd {
    Success,
    Error(String),
    Cancelled,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProgressEvent<T> {
    Batch {
        browse_id: u64,
        epoch: u64,
        root: NativeIdentity,
        rows: Vec<NativeEntry<T>>,
    },
    Finished {
        browse_id: u64,
        epoch: u64,
        root: NativeIdentity,
        end: ScanEnd,
    },
}

/// Bounded producer for native progress. The first nonempty batch is immediate.
/// Later batches are path-coalesced and rate-limited; a full channel retains its
/// entries in the bounded pending map instead of dropping them.
pub struct ProgressProducer<T> {
    tx: SyncSender<ProgressEvent<T>>,
    browse_id: u64,
    epoch: u64,
    root: NativeIdentity,
    interval: Duration,
    max_batch: usize,
    max_pending: usize,
    pending: BTreeMap<MemberKey, NativeEntry<T>>,
    pending_finish: Option<ScanEnd>,
    finish_requested: bool,
    first_sent: bool,
    last_sent: Option<Instant>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PublishError {
    PendingLimit,
    Disconnected,
    WrongParent,
    AlreadyFinished,
}

impl<T: Clone> ProgressProducer<T> {
    pub fn channel(
        capacity: usize,
        interval: Duration,
        max_batch: usize,
        max_pending: usize,
        browse_id: u64,
        epoch: u64,
        root: NativeIdentity,
    ) -> (Self, Receiver<ProgressEvent<T>>) {
        let (tx, rx) = mpsc::sync_channel(capacity.clamp(1, MAX_CHANNEL_EVENTS));
        (
            Self {
                tx,
                browse_id,
                epoch,
                root,
                interval,
                max_batch: max_batch.clamp(1, MAX_PUBLISHED_BATCH),
                max_pending: max_pending.clamp(1, MAX_PENDING_ROWS),
                pending: BTreeMap::new(),
                pending_finish: None,
                finish_requested: false,
                first_sent: false,
                last_sent: None,
            },
            rx,
        )
    }

    /// `rows` stays owned by the caller on error, so backpressure cannot discard
    /// an input batch. Native adapters should pass bounded iterator buffers.
    pub fn push(&mut self, rows: &[NativeEntry<T>], now: Instant) -> Result<(), PublishError> {
        if self.finish_requested {
            return Err(PublishError::AlreadyFinished);
        }
        if rows.len() > self.max_pending {
            return Err(PublishError::PendingLimit);
        }
        if rows.iter().any(|e| e.member.parent != self.root) {
            return Err(PublishError::WrongParent);
        }
        let new_keys: BTreeSet<_> = rows
            .iter()
            .map(|e| e.member.clone())
            .filter(|key| !self.pending.contains_key(key))
            .collect();
        let additions = new_keys.len();
        if self.pending.len().saturating_add(additions) > self.max_pending {
            return Err(PublishError::PendingLimit);
        }
        for e in rows {
            self.pending.insert(e.member.clone(), e.clone());
        }
        self.flush(now)
    }

    pub fn finish(&mut self, end: ScanEnd, now: Instant) -> Result<(), PublishError> {
        if self.finish_requested {
            return Err(PublishError::AlreadyFinished);
        }
        self.finish_requested = true;
        self.pending_finish = Some(end);
        self.flush(now)
    }

    /// At scan completion, deliver every retained row before the terminal
    /// record. This may wait for the actor to drain the bounded channel, but it
    /// runs on the I/O worker, never the UI thread. Without this drain, a full
    /// channel could leave retained rows inside a producer that is dropped when
    /// the scan returns.
    pub fn finish_blocking(&mut self, end: ScanEnd) -> Result<(), PublishError> {
        if self.finish_requested {
            return Err(PublishError::AlreadyFinished);
        }
        self.finish_requested = true;
        while !self.pending.is_empty() {
            let keys: Vec<_> = self.pending.keys().take(self.max_batch).cloned().collect();
            let rows: Vec<_> = keys.iter().filter_map(|key| self.pending.remove(key)).collect();
            let event = ProgressEvent::Batch {
                browse_id: self.browse_id,
                epoch: self.epoch,
                root: self.root,
                rows: rows.clone(),
            };
            match self.tx.send(event) {
                Ok(()) => {
                    self.first_sent = true;
                    self.last_sent = Some(Instant::now());
                }
                Err(mpsc::SendError(ProgressEvent::Batch { rows, .. })) => {
                    for row in rows {
                        self.pending.insert(row.member.clone(), row);
                    }
                    return Err(PublishError::Disconnected);
                }
                Err(mpsc::SendError(_)) => unreachable!("producer sends only a batch here"),
            }
        }
        let event = ProgressEvent::Finished {
            browse_id: self.browse_id,
            epoch: self.epoch,
            root: self.root,
            end,
        };
        self.tx.send(event).map_err(|_| PublishError::Disconnected)
    }

    /// Call from the actor's bounded tick to flush a due batch or terminal event.
    pub fn flush(&mut self, now: Instant) -> Result<(), PublishError> {
        self.flush_inner(now, false)
    }

    /// Complete the bounded first-screen window without waiting for EOF or the
    /// normal update cadence. Never blocks; full channels retain their rows.
    #[cfg(test)]
    pub(crate) fn flush_first_screen(&mut self, now: Instant) -> Result<(), PublishError> {
        self.flush_inner(now, true)
    }

    fn flush_inner(&mut self, now: Instant, first_screen: bool) -> Result<(), PublishError> {
        let due = first_screen || !self.first_sent
            || self
                .last_sent
                .is_some_and(|t| now.saturating_duration_since(t) >= self.interval);
        if !self.pending.is_empty() && due {
            let keys: Vec<_> = self.pending.keys().take(self.max_batch).cloned().collect();
            let rows: Vec<_> = keys.iter().filter_map(|k| self.pending.remove(k)).collect();
            let event = ProgressEvent::Batch {
                browse_id: self.browse_id,
                epoch: self.epoch,
                root: self.root,
                rows: rows.clone(),
            };
            match self.tx.try_send(event) {
                Ok(()) => {
                    self.first_sent = true;
                    self.last_sent = Some(now);
                }
                Err(TrySendError::Full(ProgressEvent::Batch { rows, .. })) => {
                    for e in rows {
                        self.pending.insert(e.member.clone(), e);
                    }
                    return Ok(());
                }
                Err(TrySendError::Disconnected(_)) => {
                    for e in rows {
                        self.pending.insert(e.member.clone(), e);
                    }
                    return Err(PublishError::Disconnected);
                }
                Err(TrySendError::Full(_)) => unreachable!("producer sends only a batch here"),
            }
            return Ok(());
        }
        if self.pending.is_empty() {
            if let Some(end) = self.pending_finish.take() {
                let event = ProgressEvent::Finished {
                    browse_id: self.browse_id,
                    epoch: self.epoch,
                    root: self.root,
                    end: end.clone(),
                };
                match self.tx.try_send(event) {
                    Ok(()) => return Ok(()),
                    Err(TrySendError::Full(_)) => {
                        self.pending_finish = Some(end);
                    }
                    Err(TrySendError::Disconnected(_)) => {
                        self.pending_finish = Some(end);
                        return Err(PublishError::Disconnected);
                    }
                }
            }
        }
        Ok(())
    }

    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }

    /// True after the terminal event and every retained row have entered the
    /// bounded channel. The receiver may still have events waiting to be read.
    pub fn is_drained(&self) -> bool {
        self.pending.is_empty() && self.pending_finish.is_none()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Phase {
    Scanning,
    AwaitingCatalog,
    Complete,
    Partial(String),
    Failed(String),
    Cancelled,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Ingest {
    Accepted(usize),
    WrongBrowse,
    StaleEpoch,
    WrongRoot,
    Cancelled,
    InvalidParent,
    AfterFinish,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OpenObservation {
    pub root: NativeIdentity,
    pub parent: NativeIdentity,
    pub target: NativeIdentity,
    pub normalized_absolute_path: PathBuf,
}

/// Ephemeral view for a single cold root. It does not delete or overwrite cached
/// Catalog members. The caller must route only cold roots here; hot directories
/// continue using their existing cached Catalog path.
pub struct FirstBatchSession<T> {
    browse_id: u64,
    epoch: u64,
    root: NativeIdentity,
    cancel: Arc<AtomicBool>,
    phase: Phase,
    rows: BTreeMap<MemberKey, ProvisionalRow<T>>,
    slots: HashMap<MemberKey, u64>,
    next_slot: u64,
    scan_end: Option<ScanEnd>,
}

impl<T: Clone> FirstBatchSession<T> {
    pub fn new(browse_id: u64, epoch: u64, root: NativeIdentity, cancel: Arc<AtomicBool>) -> Self {
        Self {
            browse_id,
            epoch,
            root,
            cancel,
            phase: Phase::Scanning,
            rows: BTreeMap::new(),
            slots: HashMap::new(),
            next_slot: 1,
            scan_end: None,
        }
    }

    pub fn ingest(&mut self, event: ProgressEvent<T>) -> Ingest {
        if self.cancel.load(Ordering::Acquire) {
            return Ingest::Cancelled;
        }
        match event {
            ProgressEvent::Batch {
                browse_id,
                epoch,
                root,
                rows,
            } => {
                if browse_id != self.browse_id {
                    return Ingest::WrongBrowse;
                }
                if epoch != self.epoch {
                    return Ingest::StaleEpoch;
                }
                if root != self.root {
                    return Ingest::WrongRoot;
                }
                if self.scan_end.is_some() {
                    return Ingest::AfterFinish;
                }
                if rows.iter().any(|e| e.member.parent != self.root) {
                    return Ingest::InvalidParent;
                }
                let mut accepted = 0;
                for entry in rows {
                    let key = entry.member.clone();
                    let slot = *self.slots.entry(key.clone()).or_insert_with(|| {
                        let slot = self.next_slot;
                        self.next_slot += 1;
                        slot
                    });
                    self.rows.insert(
                        key,
                        ProvisionalRow {
                            id: TemporaryRowId {
                                browse_id: self.browse_id,
                                epoch: self.epoch,
                                slot,
                            },
                            entry,
                        },
                    );
                    accepted += 1;
                }
                Ingest::Accepted(accepted)
            }
            ProgressEvent::Finished {
                browse_id,
                epoch,
                root,
                end,
            } => {
                if browse_id != self.browse_id {
                    return Ingest::WrongBrowse;
                }
                if epoch != self.epoch {
                    return Ingest::StaleEpoch;
                }
                if root != self.root {
                    return Ingest::WrongRoot;
                }
                self.scan_end = Some(end.clone());
                self.phase = match end {
                    ScanEnd::Success => Phase::AwaitingCatalog,
                    ScanEnd::Error(e) if self.rows.is_empty() => Phase::Failed(e),
                    ScanEnd::Error(e) => Phase::Partial(e),
                    ScanEnd::Cancelled => Phase::Cancelled,
                };
                Ingest::Accepted(0)
            }
        }
    }

    /// Bounded projection of only currently visible provisional rows.
    pub fn visible_projection(
        &self,
        start: usize,
        count: usize,
        directories_first: bool,
    ) -> Vec<ProvisionalRow<T>> {
        self.visible_projection_with(start, count, |a, b| {
            let dir_order = if directories_first {
                b.is_directory.cmp(&a.is_directory)
            } else {
                std::cmp::Ordering::Equal
            };
            dir_order
                .then_with(|| crate::catalog::natural(&a.sort_key, &b.sort_key))
                .then_with(|| a.member.normalized_absolute_path.cmp(&b.member.normalized_absolute_path))
        })
    }

    pub(crate) fn visible_projection_with(
        &self, start: usize, count: usize,
        compare: impl Fn(&NativeEntry<T>, &NativeEntry<T>) -> std::cmp::Ordering,
    ) -> Vec<ProvisionalRow<T>> {
        let mut rows: Vec<_> = self.rows.values().collect();
        // Preserve the producer's tiebreaker even when MemberKey order differs.
        rows.sort_by(|a, b| compare(&a.entry, &b.entry).then_with(|| a.id.slot.cmp(&b.id.slot)));
        rows.into_iter().skip(start).take(count).cloned().collect()
    }

    /// Opens and re-resolves root, parent, and target identities in one callback.
    /// The callback must return identity values read from the operation's native
    /// handles. If any check fails, its opened resource is dropped with the error.
    pub fn open_verified<F, R>(&self, id: TemporaryRowId, open: F) -> Result<R, String>
    where
        F: FnOnce(&Path) -> Result<(OpenObservation, R), String>,
    {
        if self.cancel.load(Ordering::Acquire)
            || id.browse_id != self.browse_id
            || id.epoch != self.epoch
        {
            return Err("navigation changed".into());
        }
        if !matches!(
            &self.phase,
            Phase::Scanning | Phase::AwaitingCatalog | Phase::Complete | Phase::Partial(_)
        ) {
            return Err("provisional directory is no longer openable".into());
        }
        let row = self
            .rows
            .values()
            .find(|r| r.id == id)
            .ok_or("provisional row expired")?;
        if !row.entry.is_directory {
            return Err("provisional row is not a directory".into());
        }
        let path = row.entry.member.normalized_absolute_path.as_path();
        let (now, opened) = open(path)?;
        if now.normalized_absolute_path.as_path() != path {
            return Err("path member changed".into());
        }
        if now.root != self.root {
            return Err("directory root identity changed".into());
        }
        if now.parent != row.entry.member.parent {
            return Err("parent identity changed".into());
        }
        if now.target != row.entry.identity {
            return Err("target identity changed".into());
        }
        Ok(opened)
    }

    /// Mark Complete only after the native scan succeeded and final Catalog
    /// commit succeeded with a stable watcher interval and unchanged root.
    pub fn catalog_committed(
        &mut self,
        epoch: u64,
        root: NativeIdentity,
        committed: Result<(), String>,
        watcher_stable: bool,
    ) -> Result<(), String> {
        if epoch != self.epoch || root != self.root || self.cancel.load(Ordering::Acquire) {
            return Err("navigation changed before Catalog commit".into());
        }
        if self.phase != Phase::AwaitingCatalog {
            return Err("Catalog commit is not eligible for this scan state".into());
        }
        if !matches!(self.scan_end, Some(ScanEnd::Success)) {
            return Err("Catalog cannot complete before successful scan end".into());
        }
        if let Err(error) = committed {
            self.phase = if self.rows.is_empty() {
                Phase::Failed(error.clone())
            } else {
                Phase::Partial(error.clone())
            };
            return Err(error);
        }
        if !watcher_stable {
            let error = "watcher changed during provisional scan; refresh required".to_owned();
            self.phase = Phase::Partial(error.clone());
            return Err(error);
        }
        self.phase = Phase::Complete;
        Ok(())
    }

    pub fn cancel(&mut self) {
        self.cancel.store(true, Ordering::Release);
        self.phase = Phase::Cancelled;
    }
    pub fn cancellation_token(&self) -> Arc<AtomicBool> {
        self.cancel.clone()
    }
    pub fn phase(&self) -> &Phase {
        &self.phase
    }
    pub fn row_count(&self) -> usize {
        self.rows.len()
    }
    pub fn browse_id(&self) -> u64 {
        self.browse_id
    }
    pub fn epoch(&self) -> u64 {
        self.epoch
    }
    pub fn root_identity(&self) -> NativeIdentity {
        self.root
    }
    pub fn row(&self, id: TemporaryRowId) -> Option<&NativeEntry<T>> {
        self.rows.get(&id_member(&self.rows, id)?).map(|row| &row.entry)
    }
    pub fn temporary_id(&self, slot: u64) -> Option<TemporaryRowId> {
        let id = TemporaryRowId { browse_id: self.browse_id, epoch: self.epoch, slot };
        self.rows.values().any(|row| row.id == id).then_some(id)
    }
}

fn id_member<T>(rows: &BTreeMap<MemberKey, ProvisionalRow<T>>, id: TemporaryRowId) -> Option<MemberKey> {
    rows.iter().find_map(|(member, row)| (row.id == id).then(|| member.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn root() -> NativeIdentity {
        NativeIdentity {
            volume: 1,
            file: 100,
        }
    }
    fn id(file: u128) -> NativeIdentity {
        NativeIdentity { volume: 1, file }
    }
    fn entry(path: &str, file: u128, is_directory: bool) -> NativeEntry<&'static str> {
        NativeEntry {
            member: MemberKey {
                parent: root(),
                normalized_absolute_path: path.into(),
            },
            identity: id(file),
            name: path.rsplit('\\').next().unwrap_or(path).into(),
            is_directory,
            sort_key: path.to_ascii_lowercase(),
            payload: "native",
        }
    }
    #[test]
    fn first_nonempty_batch_is_immediate_and_later_updates_are_rate_limited() {
        let base = Instant::now();
        let during_interval = base + Duration::from_millis(1);
        let after_interval = base + Duration::from_millis(25);
        let (mut p, rx) =
            ProgressProducer::channel(8, Duration::from_millis(25), 64, 256, 1, 7, root());
        p.push(&[entry("C:\\r\\a", 1, false)], base).unwrap();
        assert!(matches!(rx.try_recv(), Ok(ProgressEvent::Batch { rows, .. }) if rows.len() == 1));
        for n in 0..100 {
            p.push(
                &[entry(&format!("C:\\r\\{n:03}"), n + 2, false)],
                during_interval,
            )
            .unwrap();
        }
        assert!(
            rx.try_recv().is_err(),
            "watcher burst must not publish every event"
        );
        p.flush(after_interval).unwrap();
        assert!(matches!(rx.try_recv(), Ok(ProgressEvent::Batch { rows, .. }) if rows.len() == 64));
        assert_eq!(p.pending_len(), 36);
    }

    #[test]
    fn bounded_first_screen_flushes_all_64_before_eof_without_completing_scan() {
        let now=Instant::now();
        let (mut p,rx)=ProgressProducer::channel(8,Duration::from_secs(1),64,256,1,7,root());
        for n in 0..64 {p.push(&[entry(&format!("C:\\r\\{n:03}"),n+1,false)],now).unwrap();}
        let first=rx.try_recv().unwrap();
        assert!(matches!(&first,ProgressEvent::Batch{rows,..} if rows.len()==1));
        assert_eq!(p.pending_len(),63);
        p.flush_first_screen(now).unwrap();
        let rest=rx.try_recv().unwrap();
        assert!(matches!(&rest,ProgressEvent::Batch{rows,..} if rows.len()==63));
        assert_eq!(p.pending_len(),0);
        assert!(rx.try_recv().is_err(),"a first screen is not EOF or Complete");
        let mut session=FirstBatchSession::new(1,7,root(),Arc::new(AtomicBool::new(false)));
        session.ingest(first);session.ingest(rest);
        assert_eq!(session.row_count(),64);
        session.cancel();
        assert!(matches!(session.phase(),Phase::Cancelled));
    }

    #[test]
    fn first_screen_flush_backpressure_is_nonblocking_and_retry_has_no_duplicates() {
        let now=Instant::now();
        let(mut p,rx)=ProgressProducer::channel(1,Duration::from_secs(1),64,256,1,7,root());
        for n in 0..64 {p.push(&[entry(&format!("C:\\r\\{n:03}"),n+1,false)],now).unwrap();}
        p.flush_first_screen(now).unwrap(); // channel remains full: retain 63.
        assert_eq!(p.pending_len(),63);
        let mut members=match rx.try_recv().unwrap(){ProgressEvent::Batch{rows,..}=>rows,_=>panic!()};
        p.flush_first_screen(now).unwrap();
        match rx.try_recv().unwrap(){ProgressEvent::Batch{rows,..}=>members.extend(rows),_=>panic!()}
        p.flush_first_screen(now).unwrap();
        assert!(rx.try_recv().is_err());assert_eq!(members.len(),64);
        let unique: BTreeSet<_>=members.into_iter().map(|row|row.member).collect();
        assert_eq!(unique.len(),64);
    }

    #[test]
    fn flushed_first_screen_cannot_enter_cancelled_or_replacement_browse() {
        let now=Instant::now();
        let(mut p,rx)=ProgressProducer::channel(8,Duration::from_secs(1),64,256,1,7,root());
        for n in 0..64 {p.push(&[entry(&format!("C:\\r\\{n:03}"),n+1,false)],now).unwrap();}
        rx.try_recv().unwrap();p.flush_first_screen(now).unwrap();
        let delayed=rx.try_recv().unwrap();
        let mut cancelled=FirstBatchSession::new(1,7,root(),Arc::new(AtomicBool::new(false)));
        cancelled.cancel();assert_eq!(cancelled.ingest(delayed.clone()),Ingest::Cancelled);
        assert_eq!(cancelled.row_count(),0);
        let mut replacement=FirstBatchSession::new(1,8,root(),Arc::new(AtomicBool::new(false)));
        assert_eq!(replacement.ingest(delayed.clone()),Ingest::StaleEpoch);
        assert_eq!(replacement.row_count(),0);
        let mut other=FirstBatchSession::new(2,7,root(),Arc::new(AtomicBool::new(false)));
        assert_eq!(other.ingest(delayed),Ingest::WrongBrowse);assert_eq!(other.row_count(),0);
    }

    #[test]
    fn terminal_drain_preserves_rows_when_channel_backpressure_retains_them() {
        let base = Instant::now();
        let (mut producer, receiver) =
            ProgressProducer::channel(1, Duration::from_secs(1), 2, 8, 1, 7, root());
        producer.push(&[entry("C:\\r\\first", 1, false)], base).unwrap();
        for n in 0..4 {
            producer
                .push(&[entry(&format!("C:\\r\\{n}"), n + 2, false)], base)
                .unwrap();
        }
        let drain = std::thread::spawn(move || {
            let mut rows = Vec::new();
            let mut finished = false;
            while let Ok(event) = receiver.recv() {
                match event {
                    ProgressEvent::Batch { rows: batch, .. } => rows.extend(batch),
                    ProgressEvent::Finished { .. } => {
                        finished = true;
                        break;
                    }
                }
            }
            (rows, finished)
        });
        producer.finish_blocking(ScanEnd::Success).unwrap();
        let (rows, finished) = drain.join().unwrap();
        assert!(finished);
        let mut members = rows
            .into_iter()
            .map(|row| row.member.normalized_absolute_path)
            .collect::<Vec<_>>();
        members.sort();
        assert_eq!(members.len(), 5);
        assert!(members.iter().any(|path| path.ends_with("first")));
    }

    #[test]
    fn hardlink_paths_get_distinct_temporary_members() {
        let (mut p, rx) =
            ProgressProducer::channel(4, Duration::from_millis(25), 64, 64, 1, 1, root());
        p.push(
            &[
                entry("C:\\r\\left", 77, false),
                entry("C:\\r\\right", 77, false),
            ],
            Instant::now(),
        )
        .unwrap();
        let event = rx.try_recv().unwrap();
        let mut s = FirstBatchSession::new(1, 1, root(), Arc::new(AtomicBool::new(false)));
        assert_eq!(s.ingest(event), Ingest::Accepted(2));
        let rows = s.visible_projection(0, 8, false);
        assert_eq!(rows.len(), 2);
        assert_ne!(rows[0].id, rows[1].id);
        assert_eq!(rows[0].entry.identity, rows[1].entry.identity);
    }

    #[test]
    fn stale_epoch_cancel_and_wrong_root_batches_are_rejected() {
        let cancel = Arc::new(AtomicBool::new(false));
        let mut s = FirstBatchSession::<&str>::new(1, 3, root(), cancel.clone());
        assert_eq!(
            s.ingest(ProgressEvent::Batch {
                browse_id: 99,
                epoch: 3,
                root: root(),
                rows: vec![]
            }),
            Ingest::WrongBrowse
        );
        assert_eq!(
            s.ingest(ProgressEvent::Batch {
                browse_id: 1,
                epoch: 2,
                root: root(),
                rows: vec![]
            }),
            Ingest::StaleEpoch
        );
        assert_eq!(
            s.ingest(ProgressEvent::Batch {
                browse_id: 1,
                epoch: 3,
                root: id(999),
                rows: vec![]
            }),
            Ingest::WrongRoot
        );
        s.ingest(ProgressEvent::Finished {
            browse_id: 1,
            epoch: 3,
            root: root(),
            end: ScanEnd::Success,
        });
        assert_eq!(
            s.ingest(ProgressEvent::Batch {
                browse_id: 1,
                epoch: 3,
                root: root(),
                rows: vec![]
            }),
            Ingest::AfterFinish
        );
        let session_cancel = s.cancellation_token();
        s.cancel();
        assert!(session_cancel.load(Ordering::Acquire));
        assert_eq!(
            s.ingest(ProgressEvent::Batch {
                browse_id: 1,
                epoch: 3,
                root: root(),
                rows: vec![]
            }),
            Ingest::Cancelled
        );
    }

    #[test]
    fn provisional_page_interleaves_pinyin_latin_and_numbers() {
        let (mut producer, rx) =
            ProgressProducer::channel(2, Duration::from_millis(1), 64, 64, 1, 9, root());
        let names = ["北京", "上海", "Apple", "安徽", "Banana", "北京10", "北京2"];
        let rows: Vec<_> = names.iter().enumerate()
            .map(|(i, name)| entry(&format!(r"C:\r\{name}"), i as u128 + 1, true))
            .collect();
        producer.push(&rows, Instant::now()).unwrap();
        let mut session = FirstBatchSession::new(1, 9, root(), Arc::new(AtomicBool::new(false)));
        session.ingest(rx.try_recv().unwrap());
        let page = session.visible_projection(0, 10, true);
        assert_eq!(page.iter().map(|r| r.entry.name.as_str()).collect::<Vec<_>>(),
            ["安徽", "Apple", "Banana", "北京", "北京2", "北京10", "上海"]);
    }

    #[test]
    fn visible_projection_is_sorted_and_bounded() {
        let (mut p, rx) =
            ProgressProducer::channel(2, Duration::from_millis(1), 64, 64, 1, 9, root());
        p.push(
            &[
                entry("C:\\r\\z", 1, false),
                entry("C:\\r\\b-dir", 2, true),
                entry("C:\\r\\a", 3, false),
            ],
            Instant::now(),
        )
        .unwrap();
        let mut s = FirstBatchSession::new(1, 9, root(), Arc::new(AtomicBool::new(false)));
        s.ingest(rx.try_recv().unwrap());
        let rows = s.visible_projection(0, 2, true);
        assert_eq!(rows.len(), 2);
        assert!(rows[0].entry.is_directory);
        assert_eq!(rows[1].entry.name, "a");
        assert_eq!(s.visible_projection(2, 2, true).len(), 1);
    }

    #[test]
    fn complete_requires_scan_then_catalog_commit_and_stable_watcher() {
        let mut s = FirstBatchSession::<()>::new(1, 5, root(), Arc::new(AtomicBool::new(false)));
        assert!(s.catalog_committed(5, root(), Ok(()), true).is_err());
        s.ingest(ProgressEvent::Finished {
            browse_id: 1,
            epoch: 5,
            root: root(),
            end: ScanEnd::Success,
        });
        assert_eq!(s.phase(), &Phase::AwaitingCatalog);
        assert!(s.catalog_committed(5, root(), Ok(()), false).is_err());
        assert!(matches!(s.phase(), Phase::Partial(_)));
        let mut s = FirstBatchSession::<()>::new(1, 6, root(), Arc::new(AtomicBool::new(false)));
        s.ingest(ProgressEvent::Finished {
            browse_id: 1,
            epoch: 6,
            root: root(),
            end: ScanEnd::Success,
        });
        s.catalog_committed(6, root(), Ok(()), true).unwrap();
        assert_eq!(s.phase(), &Phase::Complete);
    }

    #[test]
    fn partial_error_keeps_rows_and_never_becomes_complete() {
        let (mut p, rx) =
            ProgressProducer::channel(4, Duration::from_millis(25), 64, 64, 1, 2, root());
        p.push(&[entry("C:\\r\\ok", 4, false)], Instant::now())
            .unwrap();
        let mut s = FirstBatchSession::new(1, 2, root(), Arc::new(AtomicBool::new(false)));
        s.ingest(rx.try_recv().unwrap());
        s.ingest(ProgressEvent::Finished {
            browse_id: 1,
            epoch: 2,
            root: root(),
            end: ScanEnd::Error("access denied".into()),
        });
        assert_eq!(s.row_count(), 1);
        assert_eq!(s.phase(), &Phase::Partial("access denied".into()));
        assert!(s.catalog_committed(2, root(), Ok(()), true).is_err());
    }

    #[test]
    fn failed_catalog_commit_keeps_provisional_rows_partial() {
        let (mut p, rx) =
            ProgressProducer::channel(4, Duration::from_millis(25), 64, 64, 1, 10, root());
        p.push(&[entry("C:\\r\\seen", 20, false)], Instant::now())
            .unwrap();
        let mut s = FirstBatchSession::new(1, 10, root(), Arc::new(AtomicBool::new(false)));
        s.ingest(rx.try_recv().unwrap());
        s.ingest(ProgressEvent::Finished {
            browse_id: 1,
            epoch: 10,
            root: root(),
            end: ScanEnd::Success,
        });
        assert!(s
            .catalog_committed(10, root(), Err("catalog write failed".into()), true)
            .is_err());
        assert_eq!(s.row_count(), 1);
        assert_eq!(s.phase(), &Phase::Partial("catalog write failed".into()));
    }

    #[test]
    fn provisional_open_rechecks_path_root_parent_and_target_identity() {
        let (mut p, rx) =
            ProgressProducer::channel(2, Duration::from_millis(1), 8, 8, 1, 4, root());
        p.push(&[entry("C:\\r\\child", 11, true)], Instant::now())
            .unwrap();
        let mut s = FirstBatchSession::new(1, 4, root(), Arc::new(AtomicBool::new(false)));
        s.ingest(rx.try_recv().unwrap());
        let row = s.visible_projection(0, 1, true).pop().unwrap();
        let good = |path: &Path| {
            Ok((
                OpenObservation {
                    root: root(),
                    parent: root(),
                    target: id(11),
                    normalized_absolute_path: path.into(),
                },
                path.to_path_buf(),
            ))
        };
        assert_eq!(s.open_verified(row.id, good).unwrap(), PathBuf::from("C:\\r\\child"));
        let replaced = |_path: &Path| {
            Ok((
                OpenObservation {
                    root: root(),
                    parent: root(),
                    target: id(12),
                    normalized_absolute_path: "C:\\r\\child".into(),
                },
                (),
            ))
        };
        assert!(s
            .open_verified(row.id, replaced)
            .unwrap_err()
            .contains("target identity"));
        let replaced_root = |_path: &Path| {
            Ok((
                OpenObservation {
                    root: id(90),
                    parent: root(),
                    target: id(11),
                    normalized_absolute_path: "C:\\r\\child".into(),
                },
                (),
            ))
        };
        assert!(s
            .open_verified(row.id, replaced_root)
            .unwrap_err()
            .contains("root identity"));
        let reparented = |_path: &Path| {
            Ok((
                OpenObservation {
                    root: root(),
                    parent: id(999),
                    target: id(11),
                    normalized_absolute_path: "C:\\r\\child".into(),
                },
                (),
            ))
        };
        assert!(s
            .open_verified(row.id, reparented)
            .unwrap_err()
            .contains("parent identity"));
        let moved = |_path: &Path| {
            Ok((
                OpenObservation {
                    root: root(),
                    parent: root(),
                    target: id(11),
                    normalized_absolute_path: "C:\\other\\child".into(),
                },
                (),
            ))
        };
        assert!(s
            .open_verified(row.id, moved)
            .unwrap_err()
            .contains("path member"));
    }

    #[test]
    fn full_channel_preserves_pending_rows_and_finish_until_drained() {
        let (mut p, rx) =
            ProgressProducer::channel(1, Duration::from_millis(1), 2, 8, 1, 8, root());
        let base = Instant::now();
        p.push(&[entry("C:\\r\\a", 1, false)], base).unwrap();
        p.push(
            &[entry("C:\\r\\b", 2, false)],
            base + Duration::from_millis(2),
        )
        .unwrap();
        p.finish(ScanEnd::Success, base + Duration::from_millis(3))
            .unwrap();
        assert_eq!(p.pending_len(), 1);
        assert!(matches!(rx.try_recv(), Ok(ProgressEvent::Batch { .. })));
        p.flush(base + Duration::from_millis(4)).unwrap();
        assert!(
            matches!(rx.try_recv(), Ok(ProgressEvent::Batch { rows, .. }) if rows[0].name == "b")
        );
        p.flush(base + Duration::from_millis(5)).unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(ProgressEvent::Finished {
                end: ScanEnd::Success,
                ..
            })
        ));
    }

    #[test]
    fn pending_limit_reports_backpressure_without_dropping_prior_rows() {
        let base = Instant::now();
        let (mut p, rx) =
            ProgressProducer::channel(1, Duration::from_millis(25), 1, 1, 1, 11, root());
        p.push(&[entry("C:\\r\\first", 1, false)], base).unwrap();
        p.push(
            &[entry("C:\\r\\second", 2, false)],
            base + Duration::from_millis(1),
        )
        .unwrap();
        assert_eq!(p.pending_len(), 1);
        assert_eq!(
            p.push(
                &[entry("C:\\r\\third", 3, false)],
                base + Duration::from_millis(2)
            ),
            Err(PublishError::PendingLimit)
        );
        assert_eq!(p.pending_len(), 1);
        assert!(matches!(rx.try_recv(), Ok(ProgressEvent::Batch { .. })));
    }
}
