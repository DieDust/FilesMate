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
    background: bool,
    pub(super) deferred_view: bool,
}

struct Cached {
    rows: Rows,
    revision: u64,
    matched: Option<usize>,
}

impl State {
    pub(super) fn parked(&self) -> bool {
        self.background && self.job.is_none() && self.reorder.is_none()
    }

    // Never cancel an explicit first search or a user-requested sort. Only
    // speculative replacement jobs can be dropped without losing the view.
    fn park_refresh(&mut self, background: bool, loaded: bool) -> bool {
        self.background = background;
        if !background || !loaded { return false; }
        if !self.reordering() { self.job = None; }
        true
    }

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
    let top = panel.viewport_top.filter(|index| *index > 0);
    let order = (top.is_some() || !panel.selected.is_empty()).then(|| {
        validate(fm_index::Scope::Global, &panel.options)
            .and_then(|query| super::native::entry_order(&query)).ok()
    }).flatten();
    // At the top, show newly arrived results. Below it, keep the file the user
    // was reading in place. The desktop still rejects anchors after a newer scroll.
    let mut shift = 0;
    if let (Some(index), Some(order)) = (top, &order)
        && let Some(old) = panel.rows.at(index)
        && let Some((new, _)) = rows.relocate(&old, index, order)
    {
        panel.viewport_top = Some(new);
        shift = new as isize - index as isize;
    }
    if rows.is_inline() && panel.rows.is_inline() {
        panel.replace_refreshed_rows(rows);
    } else {
        let mut primary = None;
        let retained = panel.selected.iter().filter_map(|id| {
            let (index, old) = panel.rows.find(*id)?;
            let (new, replacement) = rows.relocate(&old, index.saturating_add_signed(shift), order.as_ref()?)?;
            shift = new as isize - index as isize;
            if Some(*id) == panel.primary { primary = Some(replacement); }
            Some(replacement)
        }).collect();
        if retained != panel.selected || primary != panel.primary {
            panel.primary = primary;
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
    // Keep checking source revocation and health above, even when hidden.
    // The accepted revision stays frozen, so resume needs just one fresh query.
    if panel.full.park_refresh(super::background(panel.ticket), panel.host_revision != 0 || panel.stale) {
        return;
    }
    if !panel.full.background && std::mem::take(&mut panel.full.deferred_view) && !panel.full.reordering() {
        panel.emit(super::DirectoryUpdate::View(panel.view()));
    }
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

#[cfg(test)]
mod background_tests {
    use super::*;
    use crate::lertaro_query::Presentation;
    use fm_contracts::{Lane, Ticket};

    #[test]
    fn late_focus_callbacks_cannot_pause_a_replacement_search() {
        let ticket = Ticket { session: 4, lane: Lane::Directory, generation: 2 };
        let mut session = Presentation { ticket, background: false };
        assert!(!session.update(Ticket { generation: 1, ..ticket }, false));
        assert!(!session.update(ticket, true));
        assert!(session.update(ticket, false));
        assert!(!session.update(ticket, false));
        assert!(session.update(ticket, true));
    }

    #[test]
    fn park_cancels_only_automatic_work_and_preserves_the_accepted_revision() {
        let root = Cancel::default();
        let cancel = root.child();
        let (_, messages) = mpsc::sync_channel(1);
        let mut state = State {
            job: Some(Job { requested: 44, reordering: false, cancel: cancel.clone(), messages }),
            searched_revision: 39,
            ..State::default()
        };
        assert!(!state.park_refresh(true, false));
        assert!(!cancel.is_cancelled() && !state.parked());
        assert!(state.park_refresh(true, true));
        assert!(state.parked() && cancel.is_cancelled() && !root.is_cancelled());
        assert_eq!(state.searched_revision, 39);
        assert!(!state.park_refresh(false, true));
        assert!(!state.parked());
    }

    #[test]
    fn switching_windows_does_not_cancel_requested_sort() {
        let cancel = Cancel::default();
        let (_, messages) = mpsc::sync_channel(1);
        let mut state = State {
            job: Some(Job { requested: 9, reordering: true, cancel: cancel.clone(), messages }),
            ..State::default()
        };
        assert!(state.park_refresh(true, true));
        assert!(state.reordering() && !state.parked() && !cancel.is_cancelled());
    }
}
