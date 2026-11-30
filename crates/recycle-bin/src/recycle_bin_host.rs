//! Pure Rust page adapter. Clone one process-wide service into every page host.
//! UI integration: start with `hub_busy`, pump on wake (and reschedule when
//! `budget_exhausted`), publish progress/results to OperationHub, then refresh
//! `refresh.directories` and the recycle view when `refresh.recycle_bin`.
//! Other file commands must also reject while the shared service `is_busy()`.
//! The hub check and start must occur together on the host's serialized thread;
//! a bool snapshot alone is not an atomic lock across independent threads.
use crate::{
    ErrorKind, Failure, RecycleEvent, RecycleJob, RecyclePageState, RecycleService, RecycleTicket,
};
use fm_contracts::{Cancel, OperationProgress, OperationResult};
use std::path::{Path, PathBuf};

#[derive(Default)]
pub struct RecycleRefresh {
    pub recycle_bin: bool,
    /// Includes original parents, published destination parents and any
    /// caller-supplied staging directory. Unknown outcomes require inspection.
    pub directories: Vec<PathBuf>,
    pub outcome_unknown: bool,
}
#[derive(Default)]
pub struct RecyclePump {
    pub applied: usize,
    pub budget_exhausted: bool,
    pub progress: Option<OperationProgress>,
    pub terminal: Option<RecycleTicket>,
    pub results: Vec<OperationResult>,
    /// Preserve full identity and HRESULT for hub-owned receipts after the page closes.
    pub item_reports: Vec<crate::RestoreItemReport>,
    /// Retains typed diagnostics even when an old page no longer accepts events.
    pub errors: Vec<Failure>,
    pub refresh: RecycleRefresh,
}

pub struct RecycleBinHost {
    service: RecycleService,
    page: RecyclePageState,
    session: u64,
    generation: u64,
    cancel: Cancel,
    job: Option<RecycleJob>,
    restore_paths: Vec<PathBuf>,
    staging: Option<PathBuf>,
    restoring: bool,
    emptying: bool,
}
impl RecycleBinHost {
    pub fn new(service: RecycleService, session: u64, session_cancel: &Cancel) -> Self {
        Self {
            service,
            page: RecyclePageState::default(),
            session,
            generation: 0,
            cancel: session_cancel.child(),
            job: None,
            restore_paths: vec![],
            staging: None,
            restoring: false,
            emptying: false,
        }
    }
    pub fn page(&self) -> &RecyclePageState {
        &self.page
    }
    pub fn select(&mut self, identity: &crate::RecycleIdentity, selected: bool) -> bool {
        self.page.select(identity, selected)
    }
    pub fn replace_selection(&mut self, identities: &[crate::RecycleIdentity]) -> bool {
        self.page.replace_selection(identities)
    }
    /// Includes a cancelled worker whose terminal event has not been consumed.
    pub fn is_busy(&self) -> bool {
        self.job.is_some() || self.service.is_busy()
    }
    pub fn cancel(&self) {
        if let Some(job) = &self.job {
            job.cancel();
        }
    }
    /// Cancels the old page without joining its worker. The service gate remains
    /// held until that worker exits. Keep its mailbox and restore context until
    /// pump delivers the old terminal to the hub; only page rendering resets.
    pub fn reset_session(&mut self, session: u64, parent: &Cancel) {
        self.cancel.cancel();
        self.cancel = parent.child();
        self.session = session;
        // Keep generation monotonic even when the caller reuses a session ID.
        self.page = RecyclePageState::default();
    }
    fn ticket(&mut self, hub_busy: bool, operation: u64) -> Result<RecycleTicket, Failure> {
        if hub_busy || self.is_busy() {
            return Err(Failure::new(
                ErrorKind::Busy,
                "A global file operation is running",
            ));
        }
        if self.cancel.is_cancelled() {
            return Err(Failure::new(
                ErrorKind::Cancelled,
                "Recycle page session is cancelled",
            ));
        }
        self.generation = self
            .generation
            .checked_add(1)
            .ok_or_else(|| Failure::new(ErrorKind::Limit, "Recycle generation exhausted"))?;
        Ok(RecycleTicket {
            session: self.session,
            generation: self.generation,
            operation,
        })
    }
    pub fn start_list(
        &mut self,
        hub_busy: bool,
        operation: u64,
        limit: usize,
    ) -> Result<RecycleTicket, Failure> {
        let ticket = self.ticket(hub_busy, operation)?;
        self.page.begin_list(ticket);
        match self.service.list(ticket, &self.cancel, limit) {
            Ok(job) => {
                self.job = Some(job);
                self.restoring = false;
                Ok(ticket)
            }
            Err(error) => {
                self.fail_start(ticket, error.clone());
                Err(error)
            }
        }
    }
    /// Selection comes exclusively from exact identities in visible entries.
    /// `staging` is a directory owned by the caller's operation infrastructure;
    /// this adapter never creates or traverses it.
    pub fn start_restore(
        &mut self,
        hub_busy: bool,
        operation: u64,
        staging: Option<PathBuf>,
    ) -> Result<RecycleTicket, Failure> {
        let ticket = self.ticket(hub_busy, operation)?;
        let request = self.page.restore_request()?;
        let paths = request
            .selected
            .iter()
            .map(|id| id.original_path.clone())
            .collect();
        self.page.begin_restore(ticket);
        match self.service.restore(ticket, &self.cancel, request) {
            Ok(job) => {
                self.job = Some(job);
                self.restore_paths = paths;
                self.staging = staging;
                self.restoring = true;
                Ok(ticket)
            }
            Err(error) => {
                self.fail_start(ticket, error.clone());
                Err(error)
            }
        }
    }
    /// Only a consumed current confirmation can enter the existing service gate.
    pub fn start_empty(&mut self,hub_busy:bool,operation:u64,confirmation:crate::EmptyConfirmation)->Result<RecycleTicket,Failure> {
        let ticket=self.ticket(hub_busy,operation)?;
        self.page.begin_restore(ticket);
        match self.service.empty_after_confirmation(ticket,&self.cancel,confirmation) {
            Ok(job)=>{self.job=Some(job);self.restoring=false;self.emptying=true;Ok(ticket)}
            Err(error)=>{self.fail_start(ticket,error.clone());Err(error)}
        }
    }
    fn fail_start(&mut self, ticket: RecycleTicket, error: Failure) {
        self.page.apply(RecycleEvent::Failed { ticket, error });
        self.restore_paths.clear();
        self.staging = None;
        self.restoring = false;
        self.emptying = false;
    }
    /// Nonblocking and bounded by event count. A zero budget makes no progress.
    /// No automatic refresh job or retry is started, including OutcomeUnknown.
    pub fn pump(&mut self, budget: usize) -> RecyclePump {
        let mut output = RecyclePump::default();
        for _ in 0..budget {
            let Some(event) = self.job.as_ref().and_then(RecycleJob::try_next) else {
                break;
            };
            let terminal = event.terminal();
            if let RecycleEvent::Progress { progress, .. } = &event {
                output.progress = Some(progress.clone());
            }
            if terminal {
                output.terminal = Some(event.ticket());
                if self.emptying {
                    output.refresh.recycle_bin=true;
                    if let RecycleEvent::EmptyFinished{error:Some(error),..}|RecycleEvent::Failed{error,..}=&event {
                        output.errors.push(error.clone());output.refresh.outcome_unknown=true;
                    }
                }
                if self.restoring {
                    output.refresh.recycle_bin = true;
                    for path in &self.restore_paths {
                        parent(&mut output.refresh.directories, path);
                    }
                    if let Some(path) = &self.staging {
                        unique(&mut output.refresh.directories, path);
                    }
                    match &event {
                        RecycleEvent::Restored { items, .. } => {
                            for item in items {
                                if let Some(error) = &item.error {
                                    output.errors.push(error.clone());
                                }
                                match &item.result {
                                    OperationResult::Complete { destination, .. } => {
                                        parent(&mut output.refresh.directories, destination)
                                    }
                                    OperationResult::Failed {
                                        published: Some(path),
                                        ..
                                    } => parent(&mut output.refresh.directories, path),
                                    OperationResult::OutcomeUnknown { .. } => {
                                        output.refresh.outcome_unknown = true
                                    }
                                    _ => {}
                                }
                                output.results.push(item.result.clone());
                                output.item_reports.push(item.clone());
                            }
                        }
                        RecycleEvent::Failed { error, .. } => {
                            output.errors.push(error.clone());
                            // A command-level failure does not verify the source.
                            output.refresh.outcome_unknown = error.kind != ErrorKind::Cancelled;
                            for _ in &self.restore_paths {
                                output.results.push(if output.refresh.outcome_unknown {
                                    OperationResult::OutcomeUnknown {
                                        message: error.message.clone(),
                                    }
                                } else {
                                    OperationResult::Cancelled
                                });
                            }
                        }
                        _ => {}
                    }
                }
            }
            // Hub bookkeeping always consumes the owned job. Rendering alone
            // filters old tickets after navigation/session replacement.
            if Some(event.ticket()) == self.page.ticket {
                self.page.apply(event);
            }
            output.applied += 1;
            if terminal {
                self.job = None;
                self.restoring = false;
                self.emptying = false;
                self.restore_paths.clear();
                self.staging = None;
                output.progress = None;
                break;
            }
        }
        output.budget_exhausted = budget > 0 && output.applied == budget && self.job.is_some();
        output
    }
}
impl Drop for RecycleBinHost {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}
fn unique(paths: &mut Vec<PathBuf>, path: &Path) {
    if !paths.iter().any(|existing| existing == path) {
        paths.push(path.to_path_buf());
    }
}
fn parent(paths: &mut Vec<PathBuf>, path: &Path) {
    if let Some(directory) = path.parent() {
        unique(paths, directory);
    }
}

#[cfg(test)]
mod host_tests {
    use super::*;
    use crate::{EmptyScope, Provider, RecycleEntry, RecycleIdentity, RestoreItemReport};
    use fm_contracts::{FileId, LoadState};
    struct Mock;
    fn identity() -> RecycleIdentity {
        RecycleIdentity {
            parsing_name: vec![65],
            file_id: FileId {
                volume: 1,
                object: 2,
            },
            deleted_filetime: 1,
            original_path: std::env::temp_dir().join("mock-only.txt"),
        }
    }
    impl Provider for Mock {
        fn enumerate(
            &mut self,
            _: &Cancel,
            entry: &mut dyn FnMut(RecycleEntry) -> bool,
        ) -> Result<(), Failure> {
            let id = identity();
            entry(RecycleEntry {
                original_path: Some(id.original_path.clone()),
                identity: Some(id),
                name: "mock-only.txt".into(),
                deleted_filetime: Some(1),
                size: Some(0),
                directory: Some(false),
                errors: vec![],
            });
            Ok(())
        }
        fn restore(
            &mut self,
            id: &RecycleIdentity,
            _: &Cancel,
            _: &mut dyn FnMut(),
        ) -> RestoreItemReport {
            RestoreItemReport {
                identity: id.clone(),
                result: OperationResult::OutcomeUnknown {
                    message: "mock unknown".into(),
                },
                error: None,
            }
        }
        fn empty_confirmed(&mut self, _: EmptyScope, _: &Cancel) -> Result<(), Failure> {
            panic!("host must never empty")
        }
    }
    fn host() -> RecycleBinHost {
        RecycleBinHost::new(
            RecycleService::with_provider(|| Ok(Box::new(Mock)), || {}),
            7,
            &Cancel::default(),
        )
    }
    fn finish(host: &mut RecycleBinHost) -> RecyclePump {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            let output = host.pump(1);
            assert!(output.applied <= 1);
            if output.terminal.is_some() {
                return output;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "mock terminal timed out"
            );
            std::thread::yield_now();
        }
    }
    #[test]
    fn synchronous_failure_closes_loading_and_global_busy_rejects() {
        let mut host = host();
        assert_eq!(
            host.start_list(true, 1, 10).unwrap_err().kind,
            ErrorKind::Busy
        );
        assert!(matches!(host.page().load, LoadState::Unknown));
        assert!(host.start_list(false, 1, 0).is_err());
        assert!(!host.page().running);
        assert!(matches!(host.page().load, LoadState::Failed(_)));
        assert!(!host.is_busy());
    }
    #[test]
    fn bounded_pump_unknown_restore_refreshes_without_retry() {
        let mut host = host();
        host.start_list(false, 1, 10).unwrap();
        assert_eq!(host.pump(0).applied, 0);
        finish(&mut host);
        assert!(host.select(&identity(), true));
        let staging = std::env::temp_dir().join("mock-staging");
        host.start_restore(false, 2, Some(staging.clone())).unwrap();
        let output = finish(&mut host);
        assert!(output.refresh.recycle_bin && output.refresh.outcome_unknown);
        assert!(output.refresh.directories.contains(&staging));
        assert!(
            output
                .refresh
                .directories
                .contains(&identity().original_path.parent().unwrap().to_path_buf())
        );
        assert!(matches!(
            output.results.as_slice(),
            [OperationResult::OutcomeUnknown { .. }]
        ));
        assert!(!host.is_busy());
        assert!(!host.page().running);
        assert_eq!(host.pump(1).applied, 0);
    }
    #[test]
    fn cancelled_session_rejects_and_reset_keeps_generation_monotonic() {
        let parent = Cancel::default();
        let service = RecycleService::with_provider(|| Ok(Box::new(Mock)), || {});
        let mut host = RecycleBinHost::new(service, 7, &parent);
        let first = host.start_list(false, 1, 10).unwrap();
        finish(&mut host);
        parent.cancel();
        assert_eq!(
            host.start_list(false, 2, 10).unwrap_err().kind,
            ErrorKind::Cancelled
        );
        host.reset_session(7, &Cancel::default());
        let second = host.start_list(false, 3, 10).unwrap();
        assert!(second.generation > first.generation);
        finish(&mut host);
    }
    #[test]
    fn reset_during_restore_delivers_old_terminal_without_polluting_new_page() {
        use std::sync::{Arc, Mutex, mpsc};
        struct Gated {
            entered: mpsc::Sender<()>,
            release: Arc<Mutex<mpsc::Receiver<()>>>,
        }
        impl Provider for Gated {
            fn enumerate(
                &mut self,
                cancel: &Cancel,
                entry: &mut dyn FnMut(RecycleEntry) -> bool,
            ) -> Result<(), Failure> {
                Mock.enumerate(cancel, entry)
            }
            fn restore(
                &mut self,
                id: &RecycleIdentity,
                cancel: &Cancel,
                progress: &mut dyn FnMut(),
            ) -> RestoreItemReport {
                self.entered.send(()).unwrap();
                self.release
                    .lock()
                    .unwrap()
                    .recv_timeout(std::time::Duration::from_secs(2))
                    .unwrap();
                Mock.restore(id, cancel, progress)
            }
            fn empty_confirmed(&mut self, _: EmptyScope, _: &Cancel) -> Result<(), Failure> {
                panic!("no empty")
            }
        }
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let release = Arc::new(Mutex::new(release_rx));
        let service = RecycleService::with_provider(
            move || {
                Ok(Box::new(Gated {
                    entered: entered_tx.clone(),
                    release: release.clone(),
                }))
            },
            || {},
        );
        let mut host = RecycleBinHost::new(service, 7, &Cancel::default());
        host.start_list(false, 1, 10).unwrap();
        finish(&mut host);
        assert!(host.select(&identity(), true));
        let staging = std::env::temp_dir().join("mock-staging");
        let old = host.start_restore(false, 2, Some(staging.clone())).unwrap();
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        host.reset_session(8, &Cancel::default());
        assert!(host.is_busy());
        release_tx.send(()).unwrap();
        let output = finish(&mut host);
        assert_eq!(output.terminal, Some(old));
        assert!(matches!(
            output.results.as_slice(),
            [OperationResult::OutcomeUnknown { .. }]
        ));
        assert!(output.refresh.recycle_bin && output.refresh.outcome_unknown);
        assert!(output.refresh.directories.contains(&staging));
        assert!(!host.is_busy());
        assert!(host.page().ticket.is_none());
        assert!(host.page().entries.is_empty() && host.page().results.is_empty());
        assert!(matches!(host.page().load, LoadState::Unknown));
        let next = host.start_list(false, 3, 10).unwrap();
        assert_eq!(next.session, 8);
        finish(&mut host);
    }
    #[test]
    fn reset_during_list_consumes_old_terminal_and_releases_busy() {
        let mut host = host();
        let old = host.start_list(false, 1, 10).unwrap();
        host.reset_session(8, &Cancel::default());
        assert!(host.is_busy());
        assert_eq!(finish(&mut host).terminal, Some(old));
        assert!(!host.is_busy());
        assert!(host.page().entries.is_empty());
        assert!(host.page().ticket.is_none());
        assert!(matches!(host.page().load, LoadState::Unknown));
    }
    #[test]
    fn command_failure_preserves_diagnostic_without_claiming_source_retained() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let calls = Arc::new(AtomicUsize::new(0));
        let service = RecycleService::with_provider(
            move || {
                if calls.fetch_add(1, Ordering::Relaxed) == 0 {
                    Ok(Box::new(Mock))
                } else {
                    Err(Failure::new(ErrorKind::Permission, "mock factory denied"))
                }
            },
            || {},
        );
        let mut host = RecycleBinHost::new(service, 7, &Cancel::default());
        host.start_list(false, 1, 10).unwrap();
        finish(&mut host);
        assert!(host.select(&identity(), true));
        host.start_restore(false, 2, None).unwrap();
        let output = finish(&mut host);
        assert!(
            matches!(output.results.as_slice(), [OperationResult::OutcomeUnknown {message}] if message == "mock factory denied")
        );
        assert_eq!(output.errors[0].kind, ErrorKind::Permission);
        assert!(output.refresh.outcome_unknown);
        assert!(!host.is_busy());
    }
}
