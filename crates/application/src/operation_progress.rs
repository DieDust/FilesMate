//! Pure telemetry reducer. It cannot authorize, pause, replay or mutate files.
use fm_contracts::*;
use std::collections::BTreeMap;

pub(super) struct Tracker {
    sources: Vec<LocatedFile>,
    value: FileOperationProgress,
    bytes: BTreeMap<usize, ProgressCounter>,
    settled: BTreeMap<usize, ItemReceipt>,
}
impl Tracker {
    pub(super) fn new(request: &FileRequest) -> Self {
        let kind = FileOperationKind::for_command(&request.command);
        let history = matches!(kind, FileOperationKind::Undo | FileOperationKind::Redo);
        let create = matches!(
            kind,
            FileOperationKind::CreateFile | FileOperationKind::CreateFolder
        );
        let sources = request
            .captured
            .sources
            .iter()
            .take(DIRECTORY_OPERATION_LIMIT)
            .cloned()
            .collect::<Vec<_>>();
        let total = if history {
            None
        } else {
            Some(if create {
                1
            } else {
                request.captured.sources.len() as u64
            })
        };
        let target_kind = if kind == FileOperationKind::Recycle {
            ProgressTargetKind::SystemRecycleBin
        } else if history {
            ProgressTargetKind::Unknown
        } else {
            ProgressTargetKind::Directory
        };
        let status = FileProgressStatus::Preparing;
        Self {
            value: FileOperationProgress {
                schema: FILE_PROGRESS_SCHEMA,
                operation: request.captured.id,
                revision: 1,
                kind,
                status,
                phase: "preparing".into(),
                source_count: request.captured.sources.len() as u64,
                current_index: None,
                source: None,
                target_kind,
                target: (target_kind == ProgressTargetKind::Directory)
                    .then(|| request.captured.target.clone()),
                current_destination: None,
                items: ProgressItems {
                    total,
                    ..Default::default()
                },
                bytes: matches!(
                    kind,
                    FileOperationKind::Copy | FileOperationKind::CreateFile
                )
                .then(ProgressCounter::default),
                current_bytes: None,
                steps: None,
                percentage: None,
                indeterminate: true,
                counters_reliable: request.captured.sources.len() <= DIRECTORY_OPERATION_LIMIT,
                cancellation: Default::default(),
                pause: Default::default(),
                controls: ProgressControls::for_status(status),
                errors: vec![],
            },
            sources,
            bytes: BTreeMap::new(),
            settled: BTreeMap::new(),
        }
    }
    pub(super) fn snapshot(&self) -> FileOperationProgress {
        self.value.clone()
    }
    fn set_current(&mut self, index: usize) -> bool {
        if index >= DIRECTORY_OPERATION_LIMIT
            || self.value.items.total.is_some_and(|n| index as u64 >= n)
        {
            self.value.counters_reliable = false;
            return false;
        }
        self.value.current_index = Some(index);
        self.value.source = self.sources.get(index).cloned();
        self.value.current_bytes = self.bytes.get(&index).copied();
        self.value.current_destination = None;
        true
    }
    fn running(&mut self) {
        self.value.status = if self.value.cancellation.requested {
            FileProgressStatus::CancelRequested
        } else {
            FileProgressStatus::Running
        };
    }
    fn refresh(&mut self) {
        self.value.revision = self.value.revision.saturating_add(1);
        let mut items = ProgressItems {
            total: self.value.items.total,
            ..Default::default()
        };
        for receipt in self.settled.values() {
            match receipt.state {
                ItemState::Complete => items.completed += 1,
                ItemState::Skipped => items.skipped += 1,
                ItemState::Cancelled => items.cancelled += 1,
                ItemState::Failed(_) => items.failed += 1,
                ItemState::OutcomeUnknown(_) => items.outcome_unknown += 1,
            }
        }
        self.value.items = items;
        if self.value.bytes.is_some() || !self.bytes.is_empty() {
            let mut sum = ProgressCounter::default();
            let complete_totals = items.total.is_some_and(|n| self.bytes.len() as u64 == n);
            let mut total = complete_totals.then_some(0u64);
            for counter in self.bytes.values() {
                match sum.completed.checked_add(counter.completed) {
                    Some(n) => sum.completed = n,
                    None => {
                        sum.completed = u64::MAX;
                        sum.overflowed = true;
                    }
                }
                total = match (total, counter.total) {
                    (Some(a), Some(b)) => a.checked_add(b),
                    _ => None,
                };
                sum.overflowed |= counter.overflowed;
            }
            if complete_totals && total.is_none() && self.bytes.values().all(|c| c.total.is_some())
            {
                sum.overflowed = true;
            }
            sum.total = total;
            self.value.bytes = Some(sum);
        }
        let fraction = |counter: ProgressCounter, basis| -> Option<ProgressPercentage> {
            let total = counter.total?;
            if total == 0 || counter.overflowed || counter.completed > total {
                return None;
            }
            Some(ProgressPercentage {
                value: ((u128::from(counter.completed) * 100 / u128::from(total)) as u8).min(99),
                basis,
            })
        };
        self.value.percentage = if !self.value.counters_reliable {
            None
        } else if self.value.status == FileProgressStatus::Succeeded {
            Some(ProgressPercentage {
                value: 100,
                basis: ProgressBasis::Items,
            })
        } else if self.value.status.terminal() {
            None
        } else if let Some(bytes) = self.value.bytes {
            fraction(bytes, ProgressBasis::Bytes)
        } else if let Some(steps) = self.value.steps {
            fraction(steps, ProgressBasis::Steps)
        } else {
            fraction(
                ProgressCounter {
                    completed: items.completed,
                    total: items.total,
                    overflowed: false,
                },
                ProgressBasis::Items,
            )
        };
        self.value.indeterminate = !self.value.status.terminal()
            && self.value.status != FileProgressStatus::WaitingForConflict
            && self.value.percentage.is_none();
        self.value.controls = ProgressControls::for_status(self.value.status);
    }
    pub(super) fn observe(&mut self, progress: &OperationProgress) {
        if progress.operation != self.value.operation || self.value.status.terminal() {
            return;
        }
        self.value.phase = progress.phase.clone();
        self.running();
        match &progress.detail {
            Some(OperationProgressDetail::ItemStarted { index, total }) => {
                if self.value.items.total != Some(*total as u64) {
                    self.value.counters_reliable = false;
                }
                self.set_current(*index);
            }
            Some(
                OperationProgressDetail::Bytes { completed, total }
                | OperationProgressDetail::CopyCheckpoint { completed, total },
            ) => {
                if let Some(index) = self.value.current_index {
                    let counter = ProgressCounter {
                        completed: *completed,
                        total: *total,
                        overflowed: false,
                    };
                    if total.is_some_and(|n| *completed > n) {
                        self.value.counters_reliable = false;
                    }
                    if self
                        .bytes
                        .get(&index)
                        .is_none_or(|old| old.completed <= *completed)
                    {
                        self.bytes.insert(index, counter);
                        self.value.current_bytes = Some(counter);
                    }
                }
            }
            Some(OperationProgressDetail::Steps {
                completed,
                total,
                source,
            }) => {
                if completed > total {
                    self.value.counters_reliable = false;
                }
                self.value.steps = Some(ProgressCounter {
                    completed: *completed,
                    total: Some(*total),
                    overflowed: false,
                });
                if source.is_some() {
                    self.value.source = source.clone();
                }
            }
            Some(OperationProgressDetail::Destination { path }) => {
                self.value.current_destination = Some(path.clone())
            }
            Some(OperationProgressDetail::ItemFinished { receipt }) => self.settle(receipt),
            Some(OperationProgressDetail::CopyPhaseEnded) => {}
            None => {} // Never infer units or item identity by parsing phase strings.
        }
        self.refresh();
    }
    fn settle(&mut self, receipt: &ItemReceipt) {
        if self.set_current(receipt.item) {
            if let (Some(expected), Some(actual)) =
                (self.sources.get(receipt.item), &receipt.source)
            {
                if expected.id != actual.id {
                    self.value.counters_reliable = false;
                }
            }
            self.value.current_destination = receipt.destination.as_ref().map(|f| f.path.clone());
            if self.settled.insert(receipt.item, receipt.clone()).is_some() {
                self.value.counters_reliable = false;
            }
        }
    }
    pub(super) fn conflict(&mut self, conflict: &FileConflict) {
        if conflict.operation != self.value.operation || self.value.status.terminal() {
            return;
        }
        self.set_current(conflict.item);
        self.value.current_destination = Some(conflict.existing.path.clone());
        self.value.status = if self.value.cancellation.requested {
            FileProgressStatus::CancelRequested
        } else {
            FileProgressStatus::WaitingForConflict
        };
        self.refresh();
    }
    pub(super) fn request_cancel(&mut self) {
        if self.value.status.terminal() {
            return;
        }
        self.value.cancellation.requested = true;
        self.value.status = FileProgressStatus::CancelRequested;
        self.refresh();
    }
    pub(super) fn finish(&mut self, report: &FileReport) {
        if report.operation != self.value.operation || self.value.status.terminal() {
            return;
        }
        if FileOperationKind::for_command(&report.command) != self.value.kind {
            self.value.counters_reliable = false;
            self.value.status = FileProgressStatus::OutcomeUnknown;
            self.value.errors =
                vec!["Terminal command does not match the captured operation".into()];
            self.refresh();
            return;
        }
        if self.value.items.total.is_none() {
            self.value.items.total = Some(report.items.len() as u64);
        }
        self.settled.clear();
        for receipt in &report.items {
            self.settle(receipt);
        }
        let unknown = report
            .items
            .iter()
            .any(|i| matches!(i.state, ItemState::OutcomeUnknown(_)));
        let failed = report
            .items
            .iter()
            .any(|i| matches!(i.state, ItemState::Failed(_)));
        let cancelled = report
            .items
            .iter()
            .any(|i| matches!(i.state, ItemState::Cancelled));
        let complete = !report.items.is_empty()
            && report
                .items
                .iter()
                .all(|i| matches!(i.state, ItemState::Complete))
            && report.items.len() == self.settled.len()
            && self.value.items.total == Some(self.settled.len() as u64);
        self.value.status = if unknown {
            FileProgressStatus::OutcomeUnknown
        } else if cancelled {
            FileProgressStatus::Cancelled
        } else if failed {
            FileProgressStatus::Failed
        } else if complete {
            FileProgressStatus::Succeeded
        } else {
            FileProgressStatus::CompletedWithIssues
        };
        self.value.cancellation.acknowledged = cancelled;
        self.value.errors = report
            .items
            .iter()
            .filter_map(|i| match &i.state {
                ItemState::Failed(e) | ItemState::OutcomeUnknown(e) => Some(e.clone()),
                _ => None,
            })
            .take(16)
            .collect();
        self.value.phase = "terminal".into();
        self.refresh();
    }
    pub(super) fn fail_start(&mut self, message: String) {
        if self.value.status.terminal() {
            return;
        }
        self.value.status = FileProgressStatus::Failed;
        self.value.phase = "worker-start-failed".into();
        self.value.errors = vec![message];
        self.refresh();
    }
}

#[cfg(test)]
#[path = "operation_progress_tests.rs"]
mod tests;
