//! Host-owned rendering can reuse this reducer with the existing list/selection UI.
use crate::*;
use fm_contracts::{LoadState, OperationProgress, OperationResult};
use std::collections::HashSet;

pub struct RecyclePageState {
    pub ticket: Option<RecycleTicket>,
    pub entries: Vec<RecycleEntry>,
    pub load: LoadState,
    pub progress: Option<OperationProgress>,
    pub error: Option<Failure>,
    pub results: Vec<RestoreItemReport>,
    pub running: bool,
    selected: HashSet<RecycleIdentity>,
}
impl Default for RecyclePageState {
    fn default() -> Self {
        Self {
            ticket: None,
            entries: vec![],
            load: LoadState::Unknown,
            progress: None,
            error: None,
            results: vec![],
            running: false,
            selected: HashSet::new(),
        }
    }
}
impl RecyclePageState {
    pub fn is_selected(&self, identity: &RecycleIdentity) -> bool { self.selected.contains(identity) }
    pub fn selected_count(&self) -> usize { self.selected.len() }
    /// Apply a captured batch atomically with one list scan, bounded selection storage.
    pub fn replace_selection(&mut self, identities: &[RecycleIdentity]) -> bool {
        // A running job already owns its restore request. A filter can clear
        // the visible selection without adding or changing any job targets.
        if identities.is_empty() {
            self.selected.clear();
            return true;
        }
        if self.running || identities.len() > MAX_SELECTION { return false; }
        let requested: HashSet<_> = identities.iter().cloned().collect();
        if requested.len() != identities.len() { return false; }
        let found = self.entries.iter().filter_map(|e|e.identity.as_ref())
            .filter(|id|requested.contains(*id)).collect::<HashSet<_>>();
        if found.len() != requested.len() { return false; }
        self.selected = requested;
        true
    }
    pub fn begin_list(&mut self, ticket: RecycleTicket) {
        self.ticket = Some(ticket);
        self.entries.clear();
        self.selected.clear();
        self.load = LoadState::Loading;
        self.error = None;
        self.progress = None;
        self.running = true;
    }
    pub fn begin_restore(&mut self, ticket: RecycleTicket) {
        self.ticket = Some(ticket);
        self.results.clear();
        self.error = None;
        self.progress = None;
        self.running = true;
    }
    /// Returns false for stale generations; old completion cannot close a new job.
    pub fn apply(&mut self, event: RecycleEvent) -> bool {
        if Some(event.ticket()) != self.ticket {
            return false;
        }
        if event.terminal() {
            self.running = false;
            self.progress = None;
        }
        match event {
            RecycleEvent::Entries { entries, .. } => self.entries.extend(entries),
            RecycleEvent::Progress { progress, .. } => self.progress = Some(progress),
            RecycleEvent::Listed { state, error, .. } => {
                self.load = state;
                self.error = error;
            }
            RecycleEvent::Restored { items, .. } => {
                let removed: HashSet<_> = items
                    .iter()
                    .filter(|i| {
                        matches!(
                            &i.result,
                            OperationResult::Complete { .. }
                                | OperationResult::Failed {
                                    source_retained: false,
                                    ..
                                }
                        )
                    })
                    .map(|i| i.identity.clone())
                    .collect();
                self.entries
                    .retain(|e| e.identity.as_ref().is_none_or(|id| !removed.contains(id)));
                self.selected.retain(|id| !removed.contains(id));
                self.results = items;
                // Host must refresh after OutcomeUnknown; never retry automatically.
            }
            RecycleEvent::Failed { error, .. }
            | RecycleEvent::EmptyFinished {
                error: Some(error), ..
            } => {
                if matches!(self.load, LoadState::Loading) {
                    self.load = LoadState::Failed(error.message.clone());
                }
                self.error = Some(error);
            }
            RecycleEvent::EmptyFinished { error: None, .. } => {
                self.entries.clear();
                self.selected.clear();
                self.load = LoadState::Empty;
            }
        }
        true
    }
    pub fn select(&mut self, identity: &RecycleIdentity, selected: bool) -> bool {
        if self.running
            || !self
                .entries
                .iter()
                .any(|e| e.identity.as_ref() == Some(identity))
        {
            return false;
        }
        if selected {
            self.selected.insert(identity.clone());
        } else {
            self.selected.remove(identity);
        }
        true
    }
    /// Capture selection in visible-row order, independent of row index or name.
    pub fn restore_request(&self) -> Result<RestoreRequest, Failure> {
        if self.running {
            return Err(Failure::new(ErrorKind::Busy, "Recycle page is busy"));
        }
        let request = RestoreRequest {
            schema: SCHEMA,
            selected: self
                .entries
                .iter()
                .filter_map(|e| e.identity.as_ref())
                .filter(|id| self.selected.contains(*id))
                .cloned()
                .collect(),
        };
        request.validate()?;
        Ok(request)
    }
}
