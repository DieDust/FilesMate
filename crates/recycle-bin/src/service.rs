use crate::*;
use fm_contracts::{Cancel, LoadState, OperationProgress, OperationResult};
use std::{
    collections::VecDeque,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

/// Synchronous provider boundary; always called on the service's owned worker.
/// Providers must check cancellation between native calls and honor `false`.
/// COM objects are created, used and dropped on the same thread.
pub trait Provider {
    /// Optional one-scan batch preparation. Candidates must be revalidated by
    /// `restore`; this cache is never authority to mutate an item.
    fn prepare_restore(
        &mut self,
        _: &[RecycleIdentity],
        _: &Cancel,
        _: &mut dyn FnMut(),
    ) -> Result<(), Failure> {
        Ok(())
    }
    fn enumerate(
        &mut self,
        cancel: &Cancel,
        entry: &mut dyn FnMut(RecycleEntry) -> bool,
    ) -> Result<(), Failure>;
    fn restore(
        &mut self,
        selected: &RecycleIdentity,
        cancel: &Cancel,
        progress: &mut dyn FnMut(),
    ) -> RestoreItemReport;
    /// Production intentionally returns Unsupported in this delivery.
    fn empty_confirmed(&mut self, scope: EmptyScope, cancel: &Cancel) -> Result<(), Failure>;
    /// Optional progress-reporting empty path. Providers that cannot observe
    /// incremental deletion keep the default delegation to `empty_confirmed`.
    fn empty_confirmed_with_progress(
        &mut self,
        scope: EmptyScope,
        cancel: &Cancel,
        progress: &(dyn Fn(EmptyProgress) + Send + Sync),
    ) -> Result<(), Failure> {
        let _ = progress;
        self.empty_confirmed(scope, cancel)
    }
}
type Factory = dyn Fn() -> Result<Box<dyn Provider>, Failure> + Send + Sync;
type Wake = dyn Fn() + Send + Sync;
const BATCH: usize = 64;
const MAILBOX: usize = 8;

#[derive(Default)]
struct Events {
    batches: VecDeque<RecycleEvent>,
    progress: Option<RecycleEvent>,
    terminal: Option<RecycleEvent>,
}
struct Mailbox {
    events: Mutex<Events>,
    changed: Condvar,
    wake: Arc<Wake>,
}
impl Mailbox {
    fn batch(&self, event: RecycleEvent, cancel: &Cancel) -> bool {
        let mut events = self.events.lock().unwrap_or_else(|e| e.into_inner());
        while events.batches.len() >= MAILBOX && !cancel.is_cancelled() {
            events = self
                .changed
                .wait_timeout(events, Duration::from_millis(20))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        if cancel.is_cancelled() {
            return false;
        }
        events.batches.push_back(event);
        drop(events);
        self.changed.notify_all();
        (self.wake)();
        true
    }
    fn progress(&self, ticket: RecycleTicket, phase: String) {
        self.progress_with_metrics(ticket, phase, None, 0, 0);
    }
    fn progress_with_metrics(
        &self,
        ticket: RecycleTicket,
        phase: String,
        detail: Option<fm_contracts::OperationProgressDetail>,
        completed_bytes: u64,
        total_bytes: u64,
    ) {
        self.events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .progress = Some(RecycleEvent::Progress {
            ticket,
            progress: OperationProgress {
                operation: ticket.operation,
                detail,
                completed_bytes,
                total_bytes,
                phase,
            },
        });
        self.changed.notify_all();
        (self.wake)();
    }
    fn finish(&self, terminal: RecycleEvent) {
        self.events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .terminal = Some(terminal);
        self.changed.notify_all();
        (self.wake)();
    }
    fn take(events: &mut Events) -> Option<RecycleEvent> {
        events
            .batches
            .pop_front()
            .or_else(|| events.progress.take())
            .or_else(|| events.terminal.take())
    }
}

/// Dropping a job requests cancellation; it never joins or blocks the UI.
pub struct RecycleJob {
    cancel: Cancel,
    mailbox: Arc<Mailbox>,
}
impl RecycleJob {
    pub fn cancel(&self) {
        self.cancel.cancel();
        self.mailbox.changed.notify_all();
    }
    pub fn cancellation(&self) -> Cancel {
        self.cancel.clone()
    }
    pub fn try_next(&self) -> Option<RecycleEvent> {
        let event = Mailbox::take(
            &mut self
                .mailbox
                .events
                .lock()
                .unwrap_or_else(|e| e.into_inner()),
        );
        self.mailbox.changed.notify_all();
        event
    }
    /// For tests/background consumers only. UI hosts use `try_next` and a wake callback.
    pub fn wait_next(&self, timeout: Duration) -> Option<RecycleEvent> {
        let mut events = self
            .mailbox
            .events
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if events.batches.is_empty() && events.progress.is_none() && events.terminal.is_none() {
            events = self
                .mailbox
                .changed
                .wait_timeout(events, timeout)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        let event = Mailbox::take(&mut events);
        self.mailbox.changed.notify_all();
        event
    }
}
impl Drop for RecycleJob {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// One service per process, shared by all Recycle Bin pages. One in-flight job.
/// Refresh/restore are serialized; cancellation does not release the gate early.
#[derive(Clone)]
pub struct RecycleService {
    factory: Arc<Factory>,
    busy: Arc<AtomicBool>,
    wake: Arc<Wake>,
}
enum Command {
    List { limit: usize },
    Restore(RestoreRequest),
    Empty(EmptyConfirmation),
}
impl RecycleService {
    pub fn with_provider(
        factory: impl Fn() -> Result<Box<dyn Provider>, Failure> + Send + Sync + 'static,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self {
            factory: Arc::new(factory),
            busy: Arc::new(AtomicBool::new(false)),
            wake: Arc::new(wake),
        }
    }
    #[cfg(windows)]
    pub fn windows(wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self::with_provider(|| Ok(Box::new(WindowsProvider::new()?)), wake)
    }
    pub fn list(
        &self,
        ticket: RecycleTicket,
        parent: &Cancel,
        limit: usize,
    ) -> Result<RecycleJob, Failure> {
        if limit == 0 || limit > MAX_ENTRIES {
            return Err(Failure::new(
                ErrorKind::InvalidRequest,
                "Entry budget must be 1..=100000",
            ));
        }
        self.start(ticket, parent, Command::List { limit })
    }
    pub fn restore(
        &self,
        ticket: RecycleTicket,
        parent: &Cancel,
        request: RestoreRequest,
    ) -> Result<RecycleJob, Failure> {
        request.validate()?;
        self.start(ticket, parent, Command::Restore(request))
    }
    pub fn empty_after_confirmation(
        &self,
        ticket: RecycleTicket,
        parent: &Cancel,
        confirmation: EmptyConfirmation,
    ) -> Result<RecycleJob, Failure> {
        self.start(ticket, parent, Command::Empty(confirmation))
    }
    pub fn is_busy(&self) -> bool {
        self.busy.load(Ordering::Acquire)
    }
    fn start(
        &self,
        ticket: RecycleTicket,
        parent: &Cancel,
        command: Command,
    ) -> Result<RecycleJob, Failure> {
        if self
            .busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err(Failure::new(
                ErrorKind::Busy,
                "Recycle Bin operation still running",
            ));
        }
        let mailbox = Arc::new(Mailbox {
            events: Mutex::new(Events::default()),
            changed: Condvar::new(),
            wake: self.wake.clone(),
        });
        let job = RecycleJob {
            cancel: parent.child(),
            mailbox: mailbox.clone(),
        };
        let cancel = job.cancel.clone();
        let factory = self.factory.clone();
        let busy = self.busy.clone();
        let worker = std::thread::Builder::new()
            .name("fm-recycle-bin".into())
            .spawn(move || {
                struct Release(Arc<AtomicBool>);
                impl Drop for Release {
                    fn drop(&mut self) {
                        self.0.store(false, Ordering::Release);
                    }
                }
                let release = Release(busy);
                let terminal = catch_unwind(AssertUnwindSafe(|| {
                    if cancel.is_cancelled() {
                        return cancelled_command(ticket, &command);
                    }
                    match factory() {
                        Ok(mut provider) => {
                            execute(provider.as_mut(), ticket, command, &cancel, &mailbox)
                        }
                        Err(error) => RecycleEvent::Failed { ticket, error },
                    }
                }))
                .unwrap_or_else(|_| RecycleEvent::Failed {
                    ticket,
                    error: Failure::new(
                        ErrorKind::OutcomeUnknown,
                        "Recycle worker panicked; inspect current locations before retrying",
                    ),
                });
                // Terminal is separate from the bounded data queue and survives cancellation.
                drop(release);
                mailbox.finish(terminal);
            });
        if let Err(error) = worker {
            self.busy.store(false, Ordering::Release);
            return Err(Failure::new(ErrorKind::Provider, error.to_string()));
        }
        Ok(job)
    }
}
fn cancelled_report(identity: RecycleIdentity) -> RestoreItemReport {
    RestoreItemReport {
        identity,
        result: OperationResult::Cancelled,
        error: Some(Failure::new(
            ErrorKind::Cancelled,
            "Cancelled before restore",
        )),
    }
}
fn cancelled_command(ticket: RecycleTicket, command: &Command) -> RecycleEvent {
    match command {
        Command::List { .. } => RecycleEvent::Listed {
            ticket,
            state: LoadState::Cancelled,
            count: 0,
            error: None,
        },
        Command::Restore(request) => RecycleEvent::Restored {
            ticket,
            items: request
                .selected
                .iter()
                .cloned()
                .map(cancelled_report)
                .collect(),
        },
        Command::Empty(_) => RecycleEvent::EmptyFinished {
            ticket,
            error: Some(Failure::new(
                ErrorKind::Cancelled,
                "Cancelled before emptying",
            )),
        },
    }
}
fn execute(
    provider: &mut dyn Provider,
    ticket: RecycleTicket,
    command: Command,
    cancel: &Cancel,
    mailbox: &Mailbox,
) -> RecycleEvent {
    match command {
        Command::List { limit } => {
            let mut count = 0;
            let mut delivered = 0;
            let mut pending = Vec::with_capacity(BATCH);
            let mut limited = false;
            let mut metadata_errors = 0;
            mailbox.progress(ticket, "Reading Recycle Bin".into());
            let result = provider.enumerate(cancel, &mut |entry| {
                if cancel.is_cancelled() {
                    return false;
                }
                if count == limit {
                    limited = true;
                    return false;
                }
                metadata_errors += usize::from(!entry.errors.is_empty());
                count += 1;
                pending.push(entry);
                if pending.len() == BATCH {
                    mailbox.progress(ticket, format!("Reading Recycle Bin: {count} entries"));
                    let sent = mailbox.batch(
                        RecycleEvent::Entries {
                            ticket,
                            entries: std::mem::take(&mut pending),
                        },
                        cancel,
                    );
                    if sent {
                        delivered += BATCH;
                    }
                    return sent;
                }
                true
            });
            if !pending.is_empty() {
                let length = pending.len();
                if mailbox.batch(
                    RecycleEvent::Entries {
                        ticket,
                        entries: pending,
                    },
                    cancel,
                ) {
                    delivered += length;
                }
            }
            let error = if limited {
                Some(Failure::new(
                    ErrorKind::Limit,
                    format!("Entry budget {limit} reached; listing is incomplete"),
                ))
            } else {
                result.err()
            };
            let state = if cancel.is_cancelled()
                || error
                    .as_ref()
                    .is_some_and(|e| e.kind == ErrorKind::Cancelled)
            {
                LoadState::Cancelled
            } else if let Some(e) = &error {
                if count == 0 {
                    LoadState::Failed(e.message.clone())
                } else {
                    LoadState::Partial(e.message.clone())
                }
            } else if metadata_errors > 0 {
                LoadState::Partial(format!(
                    "{metadata_errors} entries have unavailable metadata"
                ))
            } else if count == 0 {
                LoadState::Empty
            } else {
                LoadState::Complete
            };
            RecycleEvent::Listed {
                ticket,
                state,
                count: delivered,
                error,
            }
        }
        Command::Restore(request) => {
            let total = request.selected.len();
            let mut items = Vec::with_capacity(total);
            mailbox.progress(ticket, "Resolving selected Recycle Bin identities".into());
            let prepared = provider.prepare_restore(&request.selected, cancel, &mut || {
                mailbox.progress(ticket, "Resolving selected Recycle Bin identities".into())
            });
            for (index, selected) in request.selected.into_iter().enumerate() {
                if cancel.is_cancelled() {
                    items.push(cancelled_report(selected));
                    continue;
                }
                if let Err(error) = &prepared {
                    items.push(RestoreItemReport {
                        identity: selected,
                        result: if error.kind == ErrorKind::Cancelled {
                            OperationResult::Cancelled
                        } else {
                            OperationResult::OutcomeUnknown {
                                message: format!("No restore attempted: {}", error.message),
                            }
                        },
                        error: Some(error.clone()),
                    });
                    continue;
                }
                let phase = format!("Restoring Recycle Bin item {}/{total}", index + 1);
                mailbox.progress(ticket, phase.clone());
                items.push(provider.restore(&selected, cancel, &mut || {
                    mailbox.progress(ticket, phase.clone())
                }));
            }
            mailbox.progress(ticket, "Recycle Bin restore finished".into());
            RecycleEvent::Restored { ticket, items }
        }
        Command::Empty(confirmation) => {
            mailbox.progress(ticket, "Emptying Recycle Bin permanently".into());
            let emit_progress = |step: EmptyProgress| {
                mailbox.progress_with_metrics(
                    ticket,
                    "Emptying Recycle Bin permanently".into(),
                    step.to_detail(),
                    step.completed_bytes,
                    step.total_bytes,
                );
            };
            RecycleEvent::EmptyFinished {
                ticket,
                error: provider
                    .empty_confirmed_with_progress(confirmation.scope, cancel, &emit_progress)
                    .err(),
            }
        }
    }
}
