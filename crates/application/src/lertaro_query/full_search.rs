//! Full filename tabs scan complete snapshots off the interactive query actor.
use super::{Cancel, Panel, REVISIONS, backend, search_rows::Rows, validate, wire};
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
    time::{Duration, Instant},
};

type Batch = Result<(u64, Rows, Option<usize>), String>;
const RETRY: Duration = Duration::from_secs(1);
static ACTIVE: AtomicUsize = AtomicUsize::new(0);

#[derive(Default)]
pub(super) struct State {
    job: Option<Job>,
    reorder: Option<Cached>,
    searched_revision: u64,
    retry_after: Option<Instant>,
}

struct Cached {
    rows: Rows,
    revision: u64,
    matched: Option<usize>,
}

impl State {
    pub(super) fn reordering(&self) -> bool {
        self.reorder.is_some() || self.job.as_ref().is_some_and(|job| job.reordering)
    }
}

pub(super) fn reuse_for_sort(panel: &mut Panel, mut previous: Panel) {
    if previous.authority_epoch != panel.authority_epoch || previous.host_revision == 0
        || previous.failed || previous.stale || previous.offset != 0
    { return; }
    let (Some(old), Some(new)) = (previous.options.search.as_mut(), panel.options.search.as_ref()) else { return; };
    let same_column = old.sort == new.sort;
    let same_ranking = old.ranking == new.ranking && old.usage == new.usage;
    if same_column && old.descending == new.descending && same_ranking { return; }
    old.sort.clone_from(&new.sort);
    old.descending = new.descending;
    old.ranking.clone_from(&new.ranking);
    old.usage.clone_from(&new.usage);
    if previous.options != panel.options { return; }

    panel.full.searched_revision = previous.full.searched_revision;
    panel.full.retry_after = previous.full.retry_after;
    if same_column && same_ranking && new.sort == "name" && previous.rows.set_name_direction(new.descending) {
        panel.host_revision = previous.host_revision;
        panel.rows = previous.rows;
        panel.matched = previous.matched;
        panel.selected = previous.selected;
        panel.primary = previous.primary;
        panel.selection_revision = previous.selection_revision;
    } else {
        panel.full.reorder = Some(Cached { rows: previous.rows, revision: previous.host_revision, matched: previous.matched });
    }
}

struct Job {
    requested: u64,
    reordering: bool,
    cancel: Cancel,
    messages: Receiver<Batch>,
}

impl Drop for Job {
    fn drop(&mut self) { self.cancel.cancel(); }
}

struct WorkerSlot;
impl WorkerSlot {
    fn acquire() -> Option<Self> {
        ACTIVE.fetch_update(Ordering::AcqRel, Ordering::Acquire, |count| (count < 2).then_some(count + 1))
            .ok().map(|_| Self)
    }
}
impl Drop for WorkerSlot {
    fn drop(&mut self) { ACTIVE.fetch_sub(1, Ordering::AcqRel); }
}

fn start(query: wire::Query, revision: u64, parent: &Cancel, cached: &mut Option<Cached>) -> Result<Option<Job>, String> {
    let Some(slot) = WorkerSlot::acquire() else { return Ok(None); };
    // Retain the queued reorder until a worker slot is actually available.
    let cached = cached.take();
    let reordering = cached.is_some();
    let cancel = parent.child();
    let worker = cancel.clone();
    let (done, messages) = mpsc::sync_channel(1);
    thread::Builder::new().name("fm-full-filename-query".into()).spawn(move || {
        let _slot = slot;
        let result = match cached {
            Some(cached) => reorder(&query, &worker, cached),
            None => backend::collect_full_query(&query, &worker),
        };
        if !worker.is_cancelled() && done.send(result).is_ok() {
            // Wake the actor without triggering a source refresh. If the queue
            // is already full its next message also polls completed jobs.
            if let Some(client) = super::CLIENT.get() {
                let _ = client.tx.try_send(super::Work::QueryReady);
            }
        }
    }).map_err(|error| error.to_string())?;
    Ok(Some(Job { requested: revision, reordering, cancel, messages }))
}

fn reorder(query: &wire::Query, cancel: &Cancel, cached: Cached) -> Batch {
    let order = super::native::entry_order(query)?;
    let mut sorter = super::search_rows::Sorter::new(&order);
    const BATCH: usize = 1024;
    // Descending name views use an indirect display order. Keep paging
    // those and disk-backed results in that order, including equal names.
    if cached.rows.is_inline() && !cached.rows.descending {
        for row in cached.rows.inline {
            if cancel.is_cancelled() { return Err("Search cancelled".into()); }
            sorter.push(row.entry).map_err(|error| error.to_string())?;
        }
    } else {
        for start in (0..cached.rows.len()).step_by(BATCH) {
            if cancel.is_cancelled() { return Err("Search cancelled".into()); }
            for row in cached.rows.page(start, BATCH)? {
                sorter.push(row.entry).map_err(|error| error.to_string())?;
            }
        }
    }
    let rows = sorter.finish(cancel).map_err(|error| error.to_string())?;
    Ok((cached.revision, rows, cached.matched))
}

fn settle(panel: &mut Panel, outcome: Batch, requested: u64, now: Instant) {
    let (revision, rows, matched) = match outcome {
        Ok(batch) => batch,
        Err(error) => {
            if panel.host_revision == 0 && panel.rows.is_empty() {
                panel.fail(&error);
            } else {
                panel.full.retry_after = Some(now + RETRY);
                panel.emit(super::DirectoryUpdate::Details { ticket: panel.ticket, text: error });
            }
            return;
        }
    };
    panel.full.searched_revision = revision.max(requested);
    panel.full.retry_after = Some(now + RETRY);
    let was_loading = panel.host_revision == 0;
    panel.host_revision = revision;
    let was_stale = std::mem::replace(&mut panel.stale, false);
    let counts_changed = panel.matched != matched;
    panel.matched = matched;
    if (matched.is_none() && !was_stale && !panel.rows.is_empty()) || panel.rows.same_contents(&rows) {
        if counts_changed || was_stale || was_loading { panel.publish(); }
        return;
    }
    panel.revision = REVISIONS.fetch_add(1, Ordering::Relaxed);
    if rows.is_inline() && panel.rows.is_inline() {
        panel.replace_refreshed_rows(rows);
    } else {
        // Result ids in the temporary file are positions. Retain a selection
        // only when the document at that position has the same identity.
        let retained: std::collections::HashSet<_> = panel.selected.iter().copied().filter(|id| {
            panel.rows.find(*id).zip(rows.find(*id)).is_some_and(|((_, old), (_, new))| old.entry.file == new.entry.file)
        }).collect();
        if retained != panel.selected {
            panel.primary = panel.primary.filter(|id| retained.contains(id));
            panel.selected = retained;
            panel.selection_revision += 1;
        }
        panel.rows = rows;
        panel.offset = panel.offset.min(panel.rows.len().saturating_sub(1) / super::MAX_PAGE * super::MAX_PAGE);
    }
    panel.publish();
}

pub(super) fn refresh(panel: &mut Panel, status: &Result<u64, String>) {
    let epoch = backend::epoch();
    if panel.authority_epoch != epoch {
        let grown = backend::native_addition_since(panel.authority_epoch);
        panel.authority_epoch = epoch;
        panel.host_revision = 0;
        panel.pending.clear();
        panel.full = State::default();
        panel.failed = false;
        if !grown {
            panel.rows.clear();
            panel.selected.clear();
            panel.primary = None;
            panel.selection_revision += 1;
            panel.offset = 0;
        } else if let Some(directory) = &mut panel.options.index_directory {
            directory.authority_epoch = epoch;
        }
        panel.stale = grown && !panel.rows.is_empty();
        panel.revision = REVISIONS.fetch_add(1, Ordering::Relaxed);
        panel.publish();
    }
    if panel.failed || panel.cancel.is_cancelled() { return; }
    let Ok(revision) = status else {
        panel.full.job = None;
        if panel.host_revision != 0 {
            panel.fail("搜索后台不可用，旧结果已停用");
        }
        return;
    };
    if panel.full.job.is_some() || panel.full.reorder.is_some() || panel.full.searched_revision >= *revision
        || panel.full.retry_after.is_some_and(|time| time > Instant::now()) { return; }
    let outcome = validate(fm_index::Scope::Global, &panel.options)
        .and_then(|query| start(query, *revision, &panel.cancel, &mut None));
    match outcome {
        Ok(job) => panel.full.job = job,
        Err(error) => panel.fail(&error),
    }
}

pub(super) fn poll(panel: &mut Panel) {
    if panel.failed || panel.cancel.is_cancelled() || panel.authority_epoch != backend::epoch() { return; }
    if let Some(job) = &panel.full.job {
        let outcome = match job.messages.try_recv() {
            Ok(outcome) => outcome,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("Filename search stopped before completing".into()),
        };
        let requested = job.requested;
        panel.full.job = None;
        settle(panel, outcome, requested, Instant::now());
        return;
    }
    if panel.full.reorder.is_none() { return; }
    let outcome = validate(fm_index::Scope::Global, &panel.options)
        .and_then(|query| start(query, panel.full.searched_revision, &panel.cancel, &mut panel.full.reorder));
    match outcome {
        Ok(Some(job)) => panel.full.job = Some(job),
        Ok(None) => {}
        Err(error) => panel.fail(&error),
    }
}
