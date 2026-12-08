//! Recover a normal directory snapshot by re-enumerating journal-touched parents.
use super::{
    Batch, Job, LiveCheck, LiveJournalProgress, LiveJournalStage, Result, Scope, Shared, contains, key,
    Snapshot, store, validate_path_shape,
};
use crate::ntfs_backend::{Continuity, Cursor, continuity};
use fm_platform_windows::ntfs::{IdBatch, IdChange, Journal, UnprivilegedJournal, Volume};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    io,
    os::windows::ffi::OsStrExt,
    path::{Component, Path, PathBuf, Prefix},
    sync::Arc,
    time::{Duration, Instant},
};

const CREATE: u32 = 0x0000_0100;
const DELETE: u32 = 0x0000_0200;
const SECURITY: u32 = 0x0000_0800;
const OLD_NAME: u32 = 0x0000_1000;
const NEW_NAME: u32 = 0x0000_2000;
const BASIC_INFO: u32 = 0x0000_8000;
const HARD_LINK: u32 = 0x0001_0000;
const REPARSE: u32 = 0x0010_0000;
const CHANGE_MASK: u32 =
    CREATE | DELETE | SECURITY | OLD_NAME | NEW_NAME | BASIC_INFO | HARD_LINK | REPARSE;
const INTERVAL: Duration = Duration::from_secs(60);
const BACKLOG_YIELD: Duration = Duration::from_millis(200);
const MAX_PAGES: usize = 8;
const MAX_RECORDS: usize = 4_096;
const MAX_HINTS: usize = 512;
const MAX_PATH_UNITS: usize = 256 * 1024;
const CAPACITY_CHECK_INTERVAL: Duration = Duration::from_secs(5);
const CURSOR_SAVE_INTERVAL: Duration = Duration::from_secs(30 * 60);
const MAX_DEFERRED_JOURNAL_BYTES: i64 = 16 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Repair {
    pub(super) batch: Option<Arc<Batch>>,
    pub(super) parents: BTreeSet<PathBuf>,
    pub(super) parent_ids: BTreeMap<PathBuf, u64>,
    pub(super) files: BTreeMap<PathBuf, FileHint>,
    pub(super) moved: BTreeSet<String>,
    pub(super) recheck_subtrees: BTreeSet<String>,
    pub(super) inaccessible: u64,
    pub(super) report_progress: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct FileHint {
    pub(super) object: u64,
    pub(super) may_insert: bool,
}

impl Repair {
    pub(super) fn cursor_only(&self) -> bool {
        self.parents.is_empty() && self.files.is_empty() && self.batch.is_none()
    }
}

struct Replay {
    repair: Repair,
    checkpoint: Cursor,
    #[cfg(test)]
    consumed: usize,
}

struct CatchUp {
    caught_up: bool,
    skipped: Option<u64>,
}

#[derive(Debug)]
struct HintBudget;

impl std::fmt::Display for HintBudget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Filename journal batch exceeded its directory hint budget")
    }
}
impl std::error::Error for HintBudget {}

#[derive(Debug)]
struct JournalGap;

impl std::fmt::Display for JournalGap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Filename journal cannot continue from its saved position")
    }
}
impl std::error::Error for JournalGap {}

fn journal_gap(error: &(dyn std::error::Error + 'static)) -> bool {
    const JOURNAL_NOT_ACTIVE: i32 = 1179;
    const JOURNAL_ENTRY_DELETED: i32 = 1181;
    error.is::<JournalGap>()
        || error.downcast_ref::<io::Error>().is_some_and(|e| {
            matches!(e.raw_os_error(), Some(JOURNAL_NOT_ACTIVE | JOURNAL_ENTRY_DELETED))
        })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Reconcile {
    Required,
    Forced,
    Periodic,
}

pub(super) enum Outcome {
    Complete(Result<u64>),
    Pending,
    DeferredFull,
    WaitForWatcher,
    Gap,
    Idle,
}

#[derive(Default)]
pub(super) struct Recovery {
    next_check: Option<Instant>,
    next_capacity_check: Option<Instant>,
    capacity_pressure: bool,
    required: Option<RequiredReplay>,
    position: Option<ReplayPosition>,
    waiting_for_full: bool,
}

struct ReplayPosition {
    durable: Cursor,
    checked: Cursor,
    deferred_since: Option<Instant>,
    buffered: Option<BufferedChanges>,
    observed_parents: HashMap<u64, i64>,
}

struct BufferedChanges {
    end: Cursor,
    records: Vec<IdChange>,
    first: usize,
}

impl ReplayPosition {
    fn new(cursor: Cursor) -> Self {
        Self {
            durable: cursor.clone(),
            checked: cursor,
            deferred_since: None,
            buffered: None,
            observed_parents: HashMap::new(),
        }
    }

    fn next_changes(
        &mut self,
        volume: &Volume,
        observation: &Journal,
        read: impl FnMut(i64) -> Result<IdBatch>,
        cancel: impl FnMut() -> Result<()>,
    ) -> Result<&BufferedChanges> {
        let covered = match &self.buffered {
            Some(batch) => valid_buffered_interval(&self.checked, &batch.end, volume, observation),
            None => valid(&self.checked, volume, observation),
        };
        if !covered {
            self.buffered = None;
            self.observed_parents.clear();
            return Err(JournalGap.into());
        }
        if self.buffered.is_none() {
            let (end, records) = read_interval(&self.checked, volume, observation, read, cancel)?;
            self.buffered = Some(BufferedChanges { end, records, first: 0 });
        }
        Ok(self.buffered.as_ref().expect("journal records or a validated empty interval"))
    }

    fn should_save(
        &self, next: &Cursor, journal: &Journal, capacity: u64, defer_cursor_only: bool, now: Instant,
    ) -> bool {
        next != &self.durable
            && (!defer_cursor_only
                || self.deferred_since.is_some_and(|since| now.duration_since(since) >= CURSOR_SAVE_INTERVAL)
                || next.next_usn.saturating_sub(self.durable.next_usn) >= MAX_DEFERRED_JOURNAL_BYTES
                || near_retention_limit(&self.durable, &next.volume, journal, capacity))
    }

    fn record(&mut self, checked: Cursor, durable: Option<Cursor>, now: Instant) {
        self.checked = checked;
        if let Some(stored) = durable.filter(|stored| *stored != self.durable) {
            if stored.next_usn >= self.checked.next_usn {
                self.checked = stored.clone();
            }
            self.durable = stored;
            self.deferred_since = None;
        }
        if self.checked == self.durable {
            self.deferred_since = None;
        } else {
            self.deferred_since.get_or_insert(now);
        }
        if let Some(batch) = &mut self.buffered {
            if self.checked.next_usn >= batch.end.next_usn {
                self.buffered = None;
            } else {
                batch.first += batch.records[batch.first..]
                    .partition_point(|record| record.usn < self.checked.next_usn);
            }
        }
        self.observed_parents.retain(|_, through| *through > self.checked.next_usn);
    }

    fn remember_listings(&mut self, parents: Vec<u64>, through: i64) {
        if through <= self.checked.next_usn {
            return;
        }
        for parent in parents {
            if self.observed_parents.len() < MAX_RECORDS || self.observed_parents.contains_key(&parent) {
                self.observed_parents.insert(parent, through);
            }
        }
    }
}

fn near_retention_limit(saved: &Cursor, volume: &Volume, journal: &Journal, capacity: u64) -> bool {
    !valid(saved, volume, journal)
        || capacity != 0 && journal.next.saturating_sub(saved.next_usn) as u64 >= capacity / 2
}

struct RequiredReplay {
    journal_id: u64,
    start: i64,
    end: i64,
    skipped: u64,
    checkpoint_reader: Option<Snapshot>,
}

impl RequiredReplay {
    fn observation(&self, current: &Journal, checked: i64) -> Journal {
        // A busy volume can keep appending while this job runs. Finish the
        // interval we were asked to cover, then let its watcher/idle check run.
        let mut bounded = current.clone();
        // Another valid publication can already be past this pass's target.
        // Keep the cursor in range so that case finishes without a rebuild.
        let end = self.end.max(checked).min(current.next);
        if current.id == self.journal_id && current.first.max(current.lowest_valid) <= end {
            bounded.next = end;
        }
        bounded
    }

    fn report(&self, shared: &Shared, index: usize, checked: i64) {
        let total_bytes = self.end.saturating_sub(self.start).max(0) as u64;
        let processed_bytes = checked.saturating_sub(self.start).max(0) as u64;
        shared.edit(|mail| {
            if let Some(progress) = &mut mail[index].status.journal_progress {
                progress.processed_bytes = processed_bytes.min(total_bytes);
                progress.total_bytes = total_bytes;
            }
        });
    }
}

impl Recovery {
    fn load_position(
        &mut self,
        scope: &Scope,
        replay_reader: &mut Option<Snapshot>,
    ) -> Result<Option<&mut ReplayPosition>> {
        let stored = store::read_journal_checkpoint(scope, replay_reader)?;
        if stored.as_ref() != self.position.as_ref().map(|position| &position.durable) {
            self.position = stored.map(ReplayPosition::new);
        }
        Ok(self.position.as_mut())
    }

    pub(super) fn has_checkpoint(&self) -> bool {
        self.next_check.is_some()
    }

    pub(super) fn periodic_due(&self, now: Instant, disk_busy: bool) -> bool {
        self.next_check.is_some_and(|next| self.capacity_pressure || (!disk_busy && now >= next))
    }

    pub(super) fn pending(&self) -> bool { self.required.is_some() }

    pub(super) fn waiting_for_full(&self) -> bool { self.waiting_for_full }

    pub(super) fn under_pressure(&self) -> bool {
        self.capacity_pressure
    }

    fn schedule_replay(&mut self, caught_up: bool) {
        let delay = if caught_up { INTERVAL } else { BACKLOG_YIELD };
        self.next_check = Some(Instant::now() + delay);
        if caught_up {
            self.capacity_pressure = false;
        }
    }

    pub(super) fn save_position(&self, scope: &Scope) -> Result<()> {
        let Some(position) = &self.position else { return Ok(()) };
        if position.checked == position.durable {
            return Ok(());
        }
        let reader = open(scope)?;
        if valid(&position.checked, &reader.volume, &reader.journal()?) {
            store::save_journal_checkpoint(scope, &position.durable, &position.checked)?;
        }
        Ok(())
    }

    pub(super) fn refresh_pressure(&mut self, scope: &Scope, now: Instant) {
        if !self.has_checkpoint() && !self.pending() {
            self.capacity_pressure = false;
            return;
        }
        if self.next_capacity_check.is_some_and(|next| now < next) {
            return;
        }
        self.next_capacity_check = Some(now + CAPACITY_CHECK_INTERVAL);
        self.capacity_pressure = (|| {
            let saved = &self.position.as_ref()?.durable;
            let reader = open(scope).ok()?;
            let (journal, capacity) = reader.journal_with_capacity().ok()?;
            Some(near_retention_limit(saved, &reader.volume, &journal, capacity))
        })().unwrap_or(false);
    }

    pub(super) fn update(
        &mut self, scope: &Scope, index: usize, shared: &Arc<Shared>, batch: Arc<Batch>,
    ) -> Result<u64> {
        let mut batch = Some(batch);
        if self.has_checkpoint() {
            let replay = (|| {
                let mut replay_reader = None;
                let position = self.load_position(scope, &mut replay_reader)?.ok_or(JournalGap)?;
                let mut reader = open(scope)?;
                let observation = reader.journal()?;
                replay_step(scope, &mut reader, position, &observation, shared, true, None, |mut repair, cursor, persist| {
                    repair.batch = batch.take();
                    store::publish(scope, Job::Journal(repair), index, shared.clone(), Some(cursor.clone()), persist)
                })
            })();
            match replay {
                Ok(replayed) => {
                    self.schedule_replay(replayed.caught_up);
                    if let Some(skipped) = replayed.skipped { return Ok(skipped); }
                }
                Err(error) if batch.is_none() => return Err(error),
                Err(error) if journal_gap(error.as_ref()) => self.next_check = Some(Instant::now()),
                // Keep the saved cursor on transient journal failures. Known
                // watcher paths can still be published independently.
                Err(_) => {}
            }
        }
        store::update(scope, Job::Changes(batch.expect("uncommitted watcher batch")), index, shared.clone())
    }

    pub(super) fn run(
        &mut self,
        scope: &Scope,
        index: usize,
        shared: &Arc<Shared>,
        reconcile: Reconcile,
        watcher_initialized: bool,
        defer_full: bool,
    ) -> Outcome {
        self.waiting_for_full = false;
        self.next_check = None;
        let periodic = reconcile == Reconcile::Periodic;
        if periodic
            && let Some(position) = &mut self.position
            && let Ok((mut reader, observation)) = observe(scope)
            && let Ok(Some(caught_up)) =
                defer_empty_periodic_replay(scope, &mut reader, position, &observation, shared)
        {
            self.schedule_replay(caught_up);
            return if caught_up { Outcome::Idle } else { Outcome::Pending };
        }
        if scope.is_network() {
            self.position = None;
            if periodic {
                return Outcome::Idle;
            }
            if !watcher_initialized {
                return Outcome::WaitForWatcher;
            }
            mark_check(shared, index, LiveCheck::Full);
            let result = store::publish(scope, Job::Full, index, shared.clone(), None, true);
            return Outcome::Complete(result.map(|publication| publication.skipped));
        }
        let mut required = self.required.take();
        let mut replay_reader = required.as_mut().and_then(|target| target.checkpoint_reader.take());
        if !periodic && required.is_some() {
            set_stage(shared, index, LiveJournalStage::ReadingJournal);
        }
        let position = if reconcile == Reconcile::Forced {
            self.position = None;
            None
        } else {
            match self.load_position(scope, &mut replay_reader) {
                Ok(position) => position,
                Err(error) => {
                    return Outcome::Complete(Err(error));
                }
            }
        };
        if position.is_some() && !periodic && required.is_none() {
            mark_check(shared, index, LiveCheck::Incremental);
        }
        let mut journal = match observe(scope) {
            Ok(journal) => Some(journal),
            Err(error) if position.is_some() && !journal_gap(error.as_ref()) => {
                // Keep the existing cursor during temporary journal access failures.
                return Outcome::Complete(Err(error));
            }
            Err(_) => None,
        };
        let recover_gap = position.is_some() && journal.is_some();
        if let (Some(position), Some((reader, observation))) = (position, &mut journal) {
            let target = (!periodic).then(|| required.get_or_insert(RequiredReplay {
                journal_id: observation.id, start: position.checked.next_usn, end: observation.next, skipped: 0,
                checkpoint_reader: None,
            }));
            if let Some(target) = target.as_ref() {
                target.report(shared, index, position.checked.next_usn);
            }
            let bounded = target.as_ref().map_or_else(|| observation.clone(),
                |target| target.observation(observation, position.checked.next_usn));
            let report_progress = target.is_some().then_some(index);
            let replay = replay_step(scope, reader, position, &bounded, shared, periodic, report_progress, |repair, cursor, persist| {
                store::publish(scope, Job::Journal(repair), index, shared.clone(), Some(cursor.clone()), persist)
            });
            if let (Ok(_), Some(target)) = (&replay, target.as_ref()) {
                target.report(shared, index, position.checked.next_usn);
            }
            if !replay.as_ref().is_err_and(|error| journal_gap(error.as_ref())) {
                return match replay {
                    Ok(replayed) if replayed.caught_up => {
                        self.schedule_replay(true);
                        if periodic { Outcome::Idle } else {
                            Outcome::Complete(Ok(replayed.skipped.unwrap_or(0)
                                .saturating_add(target.map_or(0, |target| target.skipped))))
                        }
                    }
                    Ok(replayed) => {
                        if let Some(target) = target {
                            target.skipped = target.skipped.saturating_add(replayed.skipped.unwrap_or(0));
                            set_stage(shared, index, LiveJournalStage::WaitingForBatch);
                            target.checkpoint_reader = replay_reader;
                            self.required = required;
                        } else {
                            self.schedule_replay(false);
                        }
                        Outcome::Pending
                    }
                    Err(error) => Outcome::Complete(Err(error)),
                };
            }
        }
        drop(replay_reader);
        self.position = None;
        if periodic { return Outcome::Gap; }
        if !watcher_initialized { return Outcome::WaitForWatcher; }
        if defer_full && reconcile == Reconcile::Required {
            self.waiting_for_full = true;
            return Outcome::DeferredFull;
        }
        let start = journal.and_then(|(reader, _)| {
            reader.journal().ok().and_then(|journal| capture(&reader.volume, &journal))
        });
        mark_check(shared, index, LiveCheck::Full);
        let job = if recover_gap { Job::RecoverJournalGap } else { Job::Full };
        let result = store::publish(scope, job, index, shared.clone(), start, true);
        // A scan can keep a usable snapshot after an incomplete enumeration.
        // Only the checkpoint actually committed with that scan enables replay.
        if let Ok(publication) = &result {
            let delay = if recover_gap { Duration::ZERO } else { INTERVAL };
            self.note_baseline(publication, delay);
        }
        Outcome::Complete(result.map(|publication| publication.skipped))
    }

    pub(super) fn note_baseline(&mut self, publication: &store::Publication, delay: Duration) {
        if let Some(saved) = &publication.checkpoint {
            self.position = Some(ReplayPosition::new(saved.clone()));
            self.next_check = Some(Instant::now() + delay);
        }
    }
}

pub(super) fn mark_check(shared: &Shared, index: usize, kind: LiveCheck) {
    shared.edit(|mail| {
        mail[index].status.check = Some(kind);
        mail[index].status.entries = 0;
        mail[index].status.skipped = 0;
        mail[index].status.journal_progress = (kind == LiveCheck::Incremental).then_some(LiveJournalProgress {
            stage: LiveJournalStage::ReadingJournal, processed_bytes: 0, total_bytes: 0,
        });
    });
}

pub(super) fn set_stage(shared: &Shared, index: usize, stage: LiveJournalStage) {
    shared.edit(|mail| {
        if let Some(progress) = &mut mail[index].status.journal_progress {
            progress.stage = stage;
        }
    });
}

fn observe(scope: &Scope) -> Result<(UnprivilegedJournal, Journal)> {
    let reader = open(scope)?;
    let observation = reader.journal()?;
    Ok((reader, observation))
}

fn buffer_replay_changes(
    reader: &mut UnprivilegedJournal,
    position: &mut ReplayPosition,
    observation: &Journal,
    shared: &Shared,
) -> Result<()> {
    let journal_id = position.checked.journal_id;
    position.next_changes(
        &reader.volume.clone(),
        observation,
        |next| {
            super::io_budget::read(fm_platform_windows::ntfs::BUFFER_BYTES);
            match reader.changes(next, journal_id, CHANGE_MASK) {
                Ok(batch) => Ok(batch),
                Err(error) if journal_gap(&error) => Err(error.into()),
                Err(error) => Err(io::Error::new(
                    error.kind(),
                    format!("Could not read the NTFS change journal at {next:#x}: {error}"),
                )
                .into()),
            }
        },
        || shared.checkpoint(),
    )?;
    Ok(())
}

fn validate_replay_interval(
    scope: &Scope,
    reader: &UnprivilegedJournal,
    saved: &Cursor,
    buffered_end: &Cursor,
) -> Result<(Journal, u64)> {
    let (after, capacity) = reader.journal_with_capacity()?;
    let mounted = fm_platform_windows::ntfs::volume(&scope.root.root)?;
    if !valid_buffered_interval(saved, buffered_end, &mounted, &after)
        || scope.inspect_root()? != reader.directory
    {
        return Err(JournalGap.into());
    }
    Ok((after, capacity))
}

fn defer_empty_periodic_replay(
    scope: &Scope,
    reader: &mut UnprivilegedJournal,
    position: &mut ReplayPosition,
    observation: &Journal,
    shared: &Shared,
) -> Result<Option<bool>> {
    shared.checkpoint()?;
    buffer_replay_changes(reader, position, observation, shared)?;
    let batch = position.buffered.as_ref().expect("validated journal interval");
    if batch.first != batch.records.len() {
        return Ok(None);
    }
    let end = batch.end.clone();
    let (after, capacity) = validate_replay_interval(scope, reader, &position.checked, &end)?;
    let now = Instant::now();
    if position.should_save(&end, &after, capacity, true, now) {
        return Ok(None);
    }
    // This only advances the in-memory cursor. The regular path checks the
    // saved cursor before publishing and reuses the buffered journal records.
    let caught_up = end.next_usn >= observation.next;
    position.record(end, None, now);
    Ok(Some(caught_up))
}

fn replay_step(
    scope: &Scope,
    reader: &mut UnprivilegedJournal,
    position: &mut ReplayPosition,
    observation: &Journal,
    shared: &Shared,
    periodic: bool,
    progress: Option<usize>,
    mut apply: impl FnMut(Repair, &Cursor, bool) -> Result<store::Publication>,
) -> Result<CatchUp> {
    shared.checkpoint()?;
    if let Some(index) = progress {
        set_stage(shared, index, LiveJournalStage::ReadingJournal);
    }
    let saved = position.checked.clone();
    buffer_replay_changes(reader, position, observation, shared)?;
    if let Some(index) = progress {
        set_stage(shared, index, LiveJournalStage::ResolvingPaths);
    }
    let batch = position.buffered.as_ref().expect("validated journal interval");
    let mut replay = bound_repair(
        scope, &reader.volume.mount, reader.directory.object,
        batch.end.clone(), &batch.records[batch.first..],
        &position.observed_parents,
        |id, single_file| if single_file {
            reader.single_file_hint(id)
        } else {
            reader.path_hint(id)
        },
        || shared.checkpoint(),
    )?;
    let (after, capacity) = validate_replay_interval(scope, reader, &saved, &batch.end)?;
    let caught_up = replay.checkpoint.next_usn >= observation.next;
    let now = Instant::now();
    let defer_cursor_only = periodic || !caught_up;
    let persist = position.should_save(&replay.checkpoint, &after, capacity, defer_cursor_only, now);
    if replay.repair.cursor_only() && replay.repair.inaccessible == 0 && !persist {
        // No index rows changed in this prefix. Continue from it in this
        // process and keep the earlier durable position for restart recovery.
        position.record(replay.checkpoint, None, now);
        return Ok(CatchUp { caught_up, skipped: None });
    }
    replay.repair.report_progress = progress.is_some();
    if let Some(index) = progress {
        let stage = if replay.repair.cursor_only() { LiveJournalStage::SavingIndex }
            else { LiveJournalStage::UpdatingFiles };
        set_stage(shared, index, stage);
    }
    let publication = apply(replay.repair, &replay.checkpoint, persist)?;
    position.record(replay.checkpoint, publication.checkpoint, now);
    // A complete listing sees preceding changes in this parent, including
    // records beyond the published prefix. Use the head from *before* that
    // listing and remember it only after the transaction has succeeded.
    position.remember_listings(publication.observed_parents, after.next);
    Ok(CatchUp { caught_up, skipped: Some(publication.skipped) })
}

pub(super) fn replay_baseline(scope: &Scope, shared: &Shared, start: Cursor,
    mut apply: impl FnMut(Repair) -> Result<(u64, Vec<u64>)>) -> Result<(Cursor, u64)>
{
    let mut reader = open(scope)?;
    let observation = reader.journal()?;
    let mut position = ReplayPosition::new(start);
    let mut skipped = 0_u64;
    loop {
        let replayed = replay_step(scope, &mut reader, &mut position, &observation, shared, false, None, |repair, cursor, _| {
            let (skipped, observed_parents) = apply(repair)?;
            Ok(store::Publication {
                skipped,
                checkpoint: Some(cursor.clone()),
                observed_parents,
            })
        })?;
        skipped = skipped.saturating_add(replayed.skipped.unwrap_or(0));
        if replayed.caught_up {
            return Ok((position.checked, skipped));
        }
    }
}

pub(super) fn initial_cursor(scope: &Scope) -> Option<Cursor> {
    if scope.is_network() {
        return None;
    }
    let reader = open(scope).ok()?;
    capture(&reader.volume, &reader.journal().ok()?)
}

pub(super) fn verify_cursor(scope: &Scope, cursor: &Cursor) -> Result<()> {
    let reader = open(scope)?;
    if !valid(cursor, &reader.volume, &reader.journal()?) {
        return Err(JournalGap.into());
    }
    Ok(())
}

fn open(scope: &Scope) -> Result<UnprivilegedJournal> {
    // The ordinary handle sees identities across its NTFS volume. Only a
    // configured whole drive authorizes using that volume for recovery.
    let mut components = scope.root.root.components();
    if !matches!(components.next(), Some(Component::Prefix(prefix))
        if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        || components.next() != Some(Component::RootDir)
        || components.next().is_some()
    {
        return Err("Filename journal recovery requires a whole local drive".into());
    }
    let directory = scope.inspect_root()?;
    let reader = UnprivilegedJournal::open(&scope.root.root)?;
    if reader.directory != directory || key(&reader.volume.mount) != scope.root_key {
        return Err("Filename journal source binding changed".into());
    }
    Ok(reader)
}

fn capture(volume: &Volume, journal: &Journal) -> Option<Cursor> {
    let cursor = Cursor {
        volume: volume.clone(),
        journal_id: journal.id,
        next_usn: journal.next,
    };
    valid(&cursor, volume, journal).then_some(cursor)
}

fn valid(cursor: &Cursor, volume: &Volume, journal: &Journal) -> bool {
    cursor.volume.filesystem == volume.filesystem
        && journal.id != 0
        && journal.first >= 0
        && journal.lowest_valid >= 0
        && journal.next >= journal.first.max(journal.lowest_valid)
        && continuity(cursor, volume, journal) == Continuity::Continue
}

fn valid_buffered_interval(start: &Cursor, end: &Cursor, volume: &Volume, journal: &Journal) -> bool {
    // Successfully read pages cover the interval through end, even after NTFS
    // trims its start. A new journal or a trim past the buffer loses coverage.
    // A read starting at zero can silently begin at the current oldest record.
    valid(end, volume, journal)
        && start.next_usn >= journal.lowest_valid
        && (start.next_usn != 0 || journal.first == 0)
}

fn read_interval(
    saved: &Cursor,
    volume: &Volume,
    initial: &Journal,
    mut read: impl FnMut(i64) -> Result<IdBatch>,
    mut cancel: impl FnMut() -> Result<()>,
) -> Result<(Cursor, Vec<IdChange>)> {
    if !valid(saved, volume, initial) {
        return Err(JournalGap.into());
    }
    let mut next = saved.next_usn;
    let mut records = Vec::new();
    let mut pages = 0;
    while next < initial.next && pages < MAX_PAGES && records.len() < MAX_RECORDS {
        cancel()?;
        let page = read(next)?;
        if page.next <= next {
            return Err("Filename journal page did not advance".into());
        }
        let mut previous = None;
        for record in &page.records {
            if record.usn < next || previous.is_some_and(|previous| previous >= record.usn)
                || record.usn >= page.next
            {
                return Err("Filename journal record is outside its page".into());
            }
            previous = Some(record.usn);
        }
        let in_interval = page.records.partition_point(|record| record.usn < initial.next);
        // The platform already bounds each response to one buffer. Keep the
        // entire last page so the next window doesn't read its tail again.
        records.extend(page.records.into_iter().take(in_interval));
        next = page.next.min(initial.next);
        pages += 1;
    }
    Ok((
        Cursor {
            next_usn: next,
            ..saved.clone()
        },
        records,
    ))
}

fn bound_repair(
    scope: &Scope,
    mount: &Path,
    root: u64,
    mut checkpoint: Cursor,
    mut records: &[IdChange],
    observed_parents: &HashMap<u64, i64>,
    mut resolve: impl FnMut(u64, bool) -> io::Result<PathBuf>,
    mut cancel: impl FnMut() -> Result<()>,
) -> Result<Replay> {
    loop {
        match repair(
            scope, mount, root, records.iter().filter(|record| {
                // Directory and link events may require repairs beyond this
                // parent listing. Keep their usual handling.
                record.file == root || record.file == 0
                    || record.attributes & (super::DIRECTORY | super::REPARSE_POINT) != 0
                    || record.reason & (HARD_LINK | REPARSE) != 0
                    || !observed_parents.get(&record.parent).is_some_and(|through| record.usn < *through)
            }), &mut resolve, &mut cancel,
        ) {
            Ok(repair) => return Ok(Replay { repair, checkpoint, #[cfg(test)] consumed: records.len() }),
            Err(error) if error.is::<HintBudget>() && records.len() > 1 => {
                let covered = records.len() / 2;
                checkpoint.next_usn = records[covered].usn;
                records = &records[..covered];
            }
            Err(error) => return Err(error),
        }
    }
}

fn repair<'a>(
    scope: &Scope,
    mount: &Path,
    root: u64,
    records: impl IntoIterator<Item = &'a IdChange>,
    mut resolve: impl FnMut(u64, bool) -> io::Result<PathBuf>,
    mut cancel: impl FnMut() -> Result<()>,
) -> Result<Repair> {
    let mut parent_ids = BTreeSet::new();
    let mut list_parents = BTreeSet::new();
    let mut file_paths = BTreeMap::<_, bool>::new();
    let mut deep_ids = HashSet::new();
    let mut deleted = HashSet::new();
    let mut directory_parents = HashMap::new();
    let mut security_changed = HashSet::new();
    for record in records {
        cancel()?;
        let reason = record.reason & CHANGE_MASK;
        if reason == 0 {
            continue;
        }
        if record.file == root {
            if reason & (CREATE | DELETE | SECURITY | OLD_NAME | NEW_NAME | REPARSE) != 0 {
                return Err(JournalGap.into());
            }
            continue;
        }
        if record.parent == 0 || record.file == 0 {
            return Err("Filename journal record has no file or parent identity".into());
        }
        parent_ids.insert(record.parent);
        // A current file can supply its exact spelling for creation and the
        // destination of a rename. The old-name record is handled separately.
        if reason & !(CREATE | NEW_NAME | BASIC_INFO) == 0
            && record.attributes & (super::DIRECTORY | super::REPARSE_POINT) == 0
        {
            *file_paths.entry((record.parent, record.file)).or_default() |=
                reason & (CREATE | NEW_NAME) != 0;
        } else {
            list_parents.insert(record.parent);
        }
        if record.attributes & super::DIRECTORY != 0 {
            directory_parents.insert(record.file, record.parent);
            if reason & SECURITY != 0 {
                security_changed.insert(record.file);
            }
            if reason & DELETE != 0 {
                deleted.insert(record.file);
                deep_ids.remove(&record.file);
            } else if record.attributes & super::REPARSE_POINT == 0
                && reason & (CREATE | NEW_NAME | SECURITY | REPARSE) != 0
            {
                deep_ids.insert(record.file);
            }
        }
    }
    // Listing a parent covers all its file hints in the same prefix. Count
    // the remaining lookups after coalescing instead of splitting the prefix
    // before a later rename or deletion makes those file hints redundant.
    file_paths.retain(|(parent, _), _| !list_parents.contains(parent));
    if parent_ids.iter().filter(|id| !deep_ids.contains(*id)).count() + deep_ids.len()
        + file_paths.len() > MAX_HINTS
    {
        return Err(HintBudget.into());
    }

    let mut result = Repair::default();
    let mut inaccessible = HashSet::new();
    let mut hints = HashMap::new();
    let mut units = 0;
    for id in parent_ids.iter().copied().chain(deep_ids.iter().copied()) {
        cancel()?;
        if hints.contains_key(&id) || inaccessible.contains(&id) || deleted.contains(&id) {
            continue;
        }
        let resolved = if id == root {
            scope.root.root.clone()
        } else {
            match resolve(id, false) {
                Ok(path) => path,
                // An extinct file reference has no directory left to read.
                // The deletion's own record visits its surviving parent,
                // including when that record is in a later committed batch.
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    hints.insert(id, None);
                    continue;
                }
                // A single directory denied to this account should not block
                // the change journal of the entire volume.
                Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                    inaccessible.insert(id);
                    continue;
                }
                Err(error) => {
                    return Err(io::Error::new(
                        error.kind(),
                        format!("Could not resolve NTFS directory identity {id:#x}: {error}"),
                    )
                    .into());
                }
            }
        };
        let path = rebase(scope, mount, &resolved)?;
        if let Some(path) = &path {
            units += path.as_os_str().encode_wide().count();
            if units > MAX_PATH_UNITS {
                return Err(HintBudget.into());
            }
        }
        hints.insert(id, path);
    }
    result.inaccessible = inaccessible.len() as u64;
    // A directory can become unreadable because its ACL changed. If its
    // ancestry is known, revisit from the nearest readable ancestor so an
    // existing indexed subtree can be pruned through normal directory reads.
    for id in inaccessible.intersection(&security_changed) {
        let mut current = *id;
        for _ in 0..directory_parents.len() {
            cancel()?;
            let Some(parent) = directory_parents.get(&current) else { break };
            if let Some(Some(path)) = hints.get(parent) {
                result.recheck_subtrees.insert(key(path));
                result.parents.insert(path.clone());
                break;
            }
            current = *parent;
        }
    }
    for ((parent, object), may_insert) in file_paths {
        cancel()?;
        let Some(Some(folder)) = hints.get(&parent) else { continue };
        if result.parents.contains(folder) {
            continue;
        }
        let candidate = resolve(object, true).ok().and_then(|path| rebase(scope, mount, &path).ok().flatten());
        if let Some(path) = candidate.filter(|path| path.parent().is_some_and(|p| key(p) == key(folder))) {
            units += path.as_os_str().encode_wide().count();
            if units > MAX_PATH_UNITS {
                return Err(HintBudget.into());
            }
            result.files.insert(path, FileHint { object, may_insert });
        } else {
            // Multiple links, a moved file, or an unavailable identity still
            // need the original parent to be checked.
            result.parents.insert(folder.clone());
        }
    }
    for (id, path) in hints {
        let Some(path) = path else {
            continue;
        };
        if parent_ids.contains(&id) {
            result.parent_ids.insert(path.clone(), id);
        }
        if deep_ids.contains(&id) {
            result.moved.insert(key(&path));
            if let Some(parent) = path
                .parent()
                .filter(|parent| contains(&scope.root_key, &key(parent)))
            {
                result.parents.insert(parent.to_owned());
            }
        } else if list_parents.contains(&id) {
            result.parents.insert(path);
        }
    }
    Ok(result)
}

fn rebase(scope: &Scope, mount: &Path, path: &Path) -> Result<Option<PathBuf>> {
    let normalized = key(path);
    if !contains(&scope.root_key, &normalized) || scope.excluded(path) {
        return Ok(None);
    }
    validate_path_shape(path)?;
    if normalized == scope.root_key {
        return Ok(Some(scope.root.root.clone()));
    }
    let relative = path.strip_prefix(mount)?;
    let root_path_parts = scope.root.root.components().skip(2).count();
    let tail: PathBuf = relative.components().skip(root_path_parts).collect();
    Ok(Some(scope.root.root.join(tail)))
}

#[cfg(test)]
#[path = "journal_tests.rs"]
mod tests;
