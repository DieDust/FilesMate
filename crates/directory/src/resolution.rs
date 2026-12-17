//! Bounded demand resolution; a completed native job never owns navigation state.
use super::*;
use crate::io_pool::Ready;
use std::collections::VecDeque;
const LIMIT: usize = 16;
#[cfg(test)]
#[path = "resolution_progress_tests.rs"]
mod progress_tests;
#[derive(Clone, Copy)]
struct Binding {
    ticket: Ticket,
    revision: u64,
    query_generation: u64,
    epoch: u64,
}
impl Binding {
    fn new(p: &Panel) -> Self {
        Self {
            ticket: p.ticket,
            revision: p.revision,
            query_generation: p.query_generation,
            epoch: p.scan_epoch,
        }
    }
    fn session_matches(self, p: &Panel) -> bool {
        self.ticket == p.ticket && self.query_generation == p.query_generation && !p.cancel.is_cancelled()
    }
    fn matches(self, p: &Panel) -> bool {
        self.ticket == p.ticket
            && self.revision == p.revision
            && self.query_generation == p.query_generation
            && self.epoch == p.scan_epoch
            && !p.cancel.is_cancelled()
    }
}
enum Purpose {
    Page(usize),
    Primary,
    AccessOrder,
    Restore { request:u64 },
    Capture {
        request: u64,
        reply: SyncSender<DirectoryUpdate>,
    },
}
impl Purpose {
    fn name(&self) -> &'static str {
        match self {
            Self::Page(_) => "page",
            Self::Primary => "primary",
            Self::AccessOrder => "access_order",
            Self::Restore { .. } => "restore",
            Self::Capture { .. } => "capture",
        }
    }
}
/// How an operation owns its targets while the native verification is in flight.
#[derive(Clone, Copy)]
pub(super) enum CaptureScope {
    Projection,
    OpenDirectory,
    Selection { root: RowId, selection_revision: u64 },
}

struct Task {
    scope: CaptureScope,
    binding: Binding,
    root: PathBuf,
    cancel: Cancel,
    entries: Vec<(RowId, Entry)>,
    purpose: Purpose,
    // Capture replies bypass the viewport queue. Wake its current owner
    // only after the direct reply has reached the bounded channel.
    capture_wake: Option<Arc<dyn Fn(u64) + Send + Sync>>,
}
impl Task {
    fn new(p: &Panel, entries: Vec<(RowId, Entry)>, purpose: Purpose) -> Self {
        Self {
            scope: CaptureScope::Projection,
            binding: Binding::new(p),
            root: p.path.clone(),
            cancel: p.cancel.child(),
            entries,
            capture_wake: p.browse_ready.as_ref()
                .filter(|ready| ready.ongoing && matches!(purpose, Purpose::Capture { .. }))
                .map(|ready| ready.notify.clone()),
            purpose,
        }
    }
    fn matches(&self, p: &Panel) -> bool {
        if self.cancel.is_cancelled() || !self.binding.session_matches(p) {
            return false;
        }
        match self.purpose {
            Purpose::Restore { request } => p.restore.as_ref().is_some_and(|r| r.request == request),
            Purpose::Capture { .. } => match self.scope {
                CaptureScope::Projection => self.binding.matches(p),
                CaptureScope::OpenDirectory => true,
                CaptureScope::Selection { root, selection_revision } => {
                    p.root == root && p.path == self.root && p.selection_revision == selection_revision
                }
            },
            _ => true,
        }
    }
    fn finish_capture(&self, result: Result<Vec<LocatedFile>, String>) {
        if let Purpose::Capture { request, reply } = &self.purpose {
            let ticket = self.binding.ticket;
            if reply.send(DirectoryUpdate::Captured { ticket, request: *request, result }).is_ok()
                && let Some(wake) = &self.capture_wake
            {
                wake(ticket.session);
            }
        }
    }
    fn fail_capture(&self, message: &str) {
        self.finish_capture(Err(message.into()));
    }
    fn trace(&self, phase: &str) {
        if fm_contracts::directory_timing::enabled() {
            fm_contracts::directory_timing::emit(
                phase,
                &self.root,
                serde_json::json!({"ticket":self.binding.ticket,"revision":self.binding.revision,"epoch":self.binding.epoch,"purpose":self.purpose.name(),"count":self.entries.len()}),
            );
        }
    }
}
enum Outcome {
    Interrupted,
    Resolved(Result<Vec<Result<Entry, String>>, String>),
}
struct Completion {
    task: Task,
    outcome: Outcome,
}
struct Publication {
    binding: Binding,
    rows: VecDeque<RowMetadata>,
}
impl Publication {
    fn next_page(&mut self) -> Vec<RowMetadata> {
        let mut rows = Vec::new();
        let mut bytes = 4096;
        while rows.len() < DIRECTORY_PAGE {
            let Some(row) = self.rows.front() else { break };
            let cost = serde_json::to_vec(row).map_or(MAX_FRAME_BYTES, |s| s.len() + 1);
            if !rows.is_empty() && bytes + cost > MAX_FRAME_BYTES {
                break;
            }
            bytes += cost;
            rows.push(self.rows.pop_front().unwrap());
        }
        rows
    }
}
#[derive(Default)]
pub(super) struct State {
    queued: VecDeque<Task>,
    active: HashMap<u64, Task>,
    complete: VecDeque<Completion>,
    publications: VecDeque<Publication>,
}
impl State {
    fn len(&self) -> usize {
        self.queued.len() + self.active.len() + self.complete.len() + self.publications.len()
    }
    pub(super) fn busy(&self) -> bool {
        self.len() != 0
    }
    pub(super) fn owns(&self, id: u64) -> bool {
        self.active.contains_key(&id)
    }
    fn contains_entry(&self, binding: Binding, row: RowId, entry:&Entry) -> bool {
        self.queued
            .iter()
            .chain(self.active.values())
            .chain(self.complete.iter().map(|c| &c.task))
            .any(|t| {
                t.binding.ticket == binding.ticket
                    && t.binding.query_generation == binding.query_generation
                    && !t.cancel.is_cancelled()
                    && t.entries.iter().any(|(id, expected)| *id == row && expected.same_file_version(entry))
            })
    }
}
pub(super) fn page(reads: &mut Reads, p: &Panel, start: usize, rows: &[DirectoryRow]) -> bool {
    let entries = rows
        .iter()
        .filter(|r| // Basic listing fields already originate in the native parent record.
        // Keep that provenance unverified for operations; only missing listing
        // fields require a passive child-handle read. Explicit Capture/Primary
        // and actual directory opening retain their separate strict paths.
        r.entry.details.verification.pending() && r.entry.details.attributes.is_none() && !reads.resolution.contains_entry(Binding::new(p),r.id,&r.entry))
        .map(|r| (r.id, r.entry.clone()))
        .collect::<Vec<_>>();
    if entries.is_empty() {
        return true;
    }
    if reads.resolution.len() >= LIMIT {
        return false;
    }
    let task = Task::new(p, entries, Purpose::Page(start));
    task.trace("metadata_requested");
    reads.resolution.queued.push_back(task);
    true
}
pub(super) fn capture(
    reads: &mut Reads,
    p: &Panel,
    entries: Vec<(RowId, Entry)>,
    scope: CaptureScope,
    request: u64,
    reply: SyncSender<DirectoryUpdate>,
) {
    let mut task = Task::new(p, entries, Purpose::Capture { request, reply });
    task.scope = scope;
    if reads.resolution.len() >= LIMIT {
        task.fail_capture(if matches!(scope, CaptureScope::OpenDirectory) {
            "Directory verification queue is busy; retry"
        } else {
            "信息核实队列繁忙，请稍后重试"
        });
        return;
    }
    task.trace("metadata_requested");
    reads.resolution.queued.push_front(task);
}
pub(super) fn restore(reads:&mut Reads,p:&Panel,entries:Vec<(RowId,Entry)>,request:u64)->bool {
    if reads.resolution.len()>=LIMIT { return false; }
    let task=Task::new(p,entries,Purpose::Restore {request});task.trace("metadata_requested");
    reads.resolution.queued.push_front(task);true
}
pub(super) fn ready(reads: &mut Reads, ready: Ready) {
    let Some(task) = reads.resolution.active.remove(&ready.meta.id) else {
        return;
    };
    let outcome = if ready.interrupted() {
        ready.trace.event("read_result_interrupted",serde_json::json!({"purpose":task.purpose.name(),"returned_error":ready.result.as_ref().err()}));
        Outcome::Interrupted
    } else {
        ready.trace.event("read_result_selected",serde_json::json!({"purpose":task.purpose.name(),"returned_error":ready.result.as_ref().err()}));
        Outcome::Resolved(ready.result.and_then(|r| match r {
            ReadResult::Metadata(rows) => Ok(rows),
            _ => Err("invalid metadata response".into()),
        }))
    };
    reads
        .resolution
        .complete
        .push_back(Completion { task, outcome });
}
pub(super) fn deadline(reads: &mut Reads, id: u64) -> bool {
    if let Some(task) = reads.resolution.active.remove(&id) {
        reads.resolution.complete.push_back(Completion {
            task,
            outcome: Outcome::Resolved(Err("信息核实超时；原生读取返回前仍保留预算".into())),
        });
        true
    } else {
        false
    }
}
pub(super) fn pump(c: &mut Catalog, panels: &mut HashMap<u64, Panel>, reads: &mut Reads) {
    for _ in 0..reads.resolution.complete.len() {
        let Some(completed) = reads.resolution.complete.pop_front() else {
            break;
        };
        let Completion { mut task, outcome } = completed;
        let Some(p) = panels
            .get(&task.binding.ticket.session)
            .filter(|p| task.matches(p))
        else {
            task.trace("metadata_discarded");
            task.fail_capture("捕获的目录/视图已变化，未执行操作");
            continue;
        };
        if p.pending.is_some() {
            reads
                .resolution
                .complete
                .push_back(Completion { task, outcome });
            continue;
        }
        if matches!(task.scope, CaptureScope::OpenDirectory) {
            let valid=task.entries.first().filter(|_|task.entries.len()==1).is_some_and(|(row,expected)| {
                c.capture_entries(task.binding.ticket.session,Some(*row))
                    .and_then(|current|crate::bound_open::validate(*row,expected,&current)).is_ok()
            });
            if !valid {task.fail_capture("Directory target or visible scope changed; no operation");continue;}
        }
        if matches!(task.scope, CaptureScope::Selection { .. }) {
            // Background scans and metadata publications may refresh the view.
            // Dispatch still requires the entire originally selected set at
            // the same versions, in addition to fresh native verification.
            match c.capture_entries(p.ticket.session, None) {
                Ok(current) if current.len() == task.entries.len()
                    && current.iter().zip(&task.entries).all(|((row, entry), (id, expected))|
                        row == id && entry.same_file_version(expected)) => {}
                Ok(_) => {
                    task.fail_capture("captured source selection changed; no partial operation");
                    continue;
                }
                Err(error) => {
                    task.fail_capture(&error);
                    continue;
                }
            }
        }
        if matches!(outcome, Outcome::Interrupted)
            && !matches!(task.purpose, Purpose::Capture { .. })
        {
            task.cancel = p.cancel.child();
            reads.resolution.queued.push_back(task);
            continue;
        }
        let result = match outcome {
            Outcome::Interrupted => Err("信息核实被文件操作中断，未执行新的操作".into()),
            Outcome::Resolved(r) => r,
        };
        let values = match result {
            Ok(values) if values.len() == task.entries.len() => values,
            Ok(_) => vec![Err("invalid metadata result length".into()); task.entries.len()],
            Err(reason) => vec![Err(reason); task.entries.len()],
        };
        let mut patches = Vec::new();
        let mut captured = Ok(Vec::new());
        let mut restore_verified = Vec::new();
        let mut order_changed = false;
        let mut grouping_changed = false;
        let mut hidden_attribute_changed = false;
        let metadata_apply_timing = fm_contracts::directory_timing::Span::new("metadata_apply", &task.root);
        let transaction = match c.metadata_transaction() {
            Ok(transaction) => transaction,
            Err(message) => {
                task.fail_capture(&message);
                if let Some(p) = panels.get_mut(&task.binding.ticket.session) {
                    output(p, DirectoryUpdate::Error { ticket: task.binding.ticket, message });
                }
                continue;
            }
        };
        for ((row, expected), value) in task.entries.iter().zip(values) {
            // Captured operations require the same file version observed at dispatch;
            // the display path below may still return a newer, already committed value.
            if matches!(task.purpose, Purpose::Capture { .. }) && c.entry(*row).map_or(true,|current| !current.same_file_version(expected)) {
                captured = Err("captured file version changed; no partial operation".into());
            }
            match &value {
                Ok(exact)
                    if exact.file == expected.file && exact.details.verification.verified()
                        && (!matches!(task.purpose,Purpose::Capture{..}) || exact.same_file_version(expected)) =>
                {
                    restore_verified.push(exact.file.clone());
                    if let Ok(files) = &mut captured {
                        files.push(exact.file.clone());
                    }
                }
                Ok(_) => captured = Err("文件身份校验不匹配，未执行部分操作".into()),
                Err(reason) => captured = Err(reason.clone()),
            }
            match c.apply_metadata(*row, expected, value) {
                Ok(Some((patch, sort_changed))) => {
                    order_changed |= sort_changed;
                    hidden_attribute_changed |= (patch.entry.details.attributes.unwrap_or(0)&2) != (expected.details.attributes.unwrap_or(0)&2);
                    grouping_changed |= patch.entry.is_dir != expected.is_dir;
                    patches.push(patch);
                }
                Ok(None) => captured = Err("捕获的目录条目已被替换，未执行操作".into()),
                Err(reason) => captured = Err(reason),
            }
        }
        if let Err(error) = transaction.commit() {
            let message = format!("metadata cache commit failed: {error}");
            task.fail_capture(&message);
            if let Some(p) = panels.get_mut(&task.binding.ticket.session) {
                output(p, DirectoryUpdate::Error { ticket: task.binding.ticket, message });
            }
            continue;
        }
        drop(metadata_apply_timing);
        task.trace("metadata_ready");
        if let Some(p) = panels.get_mut(&task.binding.ticket.session) {
            let status = c.metadata_status(p.ticket.session).unwrap_or_default();
            p.metadata = status;
            // A changed file version may make this completed observation obsolete.
            // Requeue only still-pending current rows, without waiting for another Page request.
            let retry=patches.iter().filter(|r|r.entry.details.verification.pending()).map(|r|(r.row,r.entry.clone())).collect::<Vec<_>>();
            if !retry.is_empty() && !matches!(task.purpose,Purpose::Capture{..}|Purpose::Restore{..}) && reads.resolution.len()<LIMIT {
                let purpose=match task.purpose {Purpose::Page(start)=>Purpose::Page(start),Purpose::AccessOrder=>Purpose::AccessOrder,_=>Purpose::Primary};
                reads.resolution.queued.push_back(Task::new(p,retry,purpose));
            }
            if !(grouping_changed || (hidden_attribute_changed && !p.options.show_hidden) || (order_changed && requires_exact(&p.options))) {
                reads.resolution.publications.push_back(Publication {
                    binding: Binding::new(p),
                    rows: patches.clone().into(),
                });
            }
        }
        // Pending -> terminal failure has verified()==false on both sides.
        // Exact ordering still needs a new View to expose its Partial state.
        let terminal_failure=patches.iter().any(|patch|matches!(patch.entry.details.verification,EntryVerification::Failed(_)));
        if order_changed || hidden_attribute_changed || terminal_failure {
            for p in panels.values_mut() {
                if (grouping_changed || (hidden_attribute_changed && !p.options.show_hidden) || requires_exact(&p.options))
                    && patches
                        .iter()
                        .any(|r| c.contains(p.root, r.row).unwrap_or(false))
                {
                    if hidden_attribute_changed && !p.options.show_hidden {
                        let _=c.select(p.ticket.session,SelectionCommand::Clear);
                        p.primary=None;p.preview_changed=true;
                    }
                    p.dirty = true;
                    p.projection_dirty = true;
                }
            }
        }
        if let Purpose::Restore { request } = task.purpose {
            if let Some(p)=panels.get_mut(&task.binding.ticket.session) {
                if let Some(r)=p.restore.as_mut().filter(|r|r.request==request) {
                    let wanted=r.memory.selected.len();
                    r.memory.selected.retain(|file|restore_verified.contains(file));
                    r.unavailable_selected+=wanted-r.memory.selected.len();
                    if r.memory.primary.as_ref().is_some_and(|file|!restore_verified.contains(file)) {r.memory.primary=None;}
                    r.verification=Some(true);
                }
            }
        }
        task.finish_capture(captured);
    }
    // Large operation captures also publish bounded pages; the actor never overwrites
    // its backpressure slot or emits a multi-megabyte row patch.
    for _ in 0..reads.resolution.publications.len() {
        let Some(mut update) = reads.resolution.publications.pop_front() else {
            break;
        };
        let Some(p) = panels
            .get_mut(&update.binding.ticket.session)
            .filter(|p| update.binding.session_matches(p))
        else {
            continue;
        };
        if p.pending.is_none() {
            let rows = update.next_page().into_iter().filter(|patch|
                c.entry(patch.row).is_ok_and(|current|current == patch.entry)).collect();
            let status=c.metadata_status(p.ticket.session).unwrap_or_default();
            output(
                p,
                DirectoryUpdate::Metadata {
                    ticket: p.ticket,
                    revision: p.revision,
                    query_generation: p.query_generation,
                    rows,
                    status,
                    selection_size: c.selection_size(p.ticket.session).unwrap_or_else(|_| SelectionSize::unknown(1)),
                },
            );
        }
        if !update.rows.is_empty() {
            reads.resolution.publications.push_back(update);
        }
    }
    // Access ordering revalidates only ignored access observations. Refill at
    // most one existing 128-row task per panel; completed rows leave the private
    // mark table, so subsequent bounded batches make progress without a scan or
    // retrying terminal failures. Other pending metadata keeps exact recovery.
    for p in panels.values().filter(|p|p.options.sort==SortKey::Accessed && p.sort_waiting && !p.running) {
        if reads.resolution.len()>=LIMIT {break;}
        if p.pending.is_some() || p.cancel.is_cancelled() {continue;}
        let Ok(entries)=c.access_order_batch(p.root) else {continue};
        let entries=entries.into_iter().filter(|(row,entry)|!reads.resolution.contains_entry(Binding::new(p),*row,entry)).collect::<Vec<_>>();
        if !entries.is_empty() {let task=Task::new(p,entries,Purpose::AccessOrder);task.trace("metadata_requested");reads.resolution.queued.push_back(task);}
    }
    // A selected item outside the currently cached page also uses this resolver.
    for p in panels.values() {
        if reads.resolution.len() >= LIMIT {
            break;
        }
        if p.pending.is_some() || p.cancel.is_cancelled() {
            continue;
        }
        if let Some(row) = p.primary {
            if let Ok(entry) = c.entry(row) {
                if entry.details.verification.pending()
                    && !reads.resolution.contains_entry(Binding::new(p), row, &entry)
                {
                    let task = Task::new(p, vec![(row, entry)], Purpose::Primary);
                    task.trace("metadata_requested");
                    reads.resolution.queued.push_front(task);
                }
            }
        }
    }
    for _ in 0..reads.resolution.queued.len() {
        let Some(task) = reads.resolution.queued.pop_front() else {
            break;
        };
        let Some(p) = panels
            .get(&task.binding.ticket.session)
            .filter(|p| task.matches(p))
        else {
            task.cancel.cancel();
            task.trace("metadata_discarded");
            task.fail_capture("目录导航或排序已变化，未执行操作");
            continue;
        };
        if p.pending.is_some()
            || !reads.pool.available()
            || file_reads().paused(&task.root, true)
            || reads
                .resolution
                .active
                .values()
                .any(|a| a.binding.ticket.session == task.binding.ticket.session)
        {
            reads.resolution.queued.push_back(task);
            continue;
        }
        match reads.pool.resolve_entries(
            task.binding.ticket,
            task.root.clone(),
            task.entries.clone(),
            task.cancel.clone(),
            reads.lease.clone(),
            task.binding.revision,
            task.binding.query_generation,
        ) {
            Ok(id) => {
                reads.resolution.active.insert(id, task);
            }
            Err(reason) => {
                reads.resolution.complete.push_back(Completion {
                    task,
                    outcome: Outcome::Resolved(Err(reason)),
                });
            }
        }
    }
}
pub(super) fn requires_exact(options: &ViewOptions) -> bool {
    options.sort.requires_exact_metadata()
}

#[cfg(test)]
#[path = "admission_binding_tests.rs"]
mod tests;
