//! Own the native receipt before logging, validation, or subsequent mutation.
use super::*;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ShellRecoveryObservation {
    pub operation: Option<u64>,
    #[serde(default, skip_serializing_if="Option::is_none")]
    pub durable_key: Option<String>,
    pub kind: String,
    pub source: LocatedFile,
    pub intended: PathBuf,
    #[serde(default, skip_serializing_if="Option::is_none")]
    pub staging: Option<PathBuf>,
    #[serde(default, skip_serializing_if="Option::is_none")]
    pub source_parsing: Option<String>,
    pub observed: Option<(String, PathBuf)>,
    pub resolved: Option<LocatedFile>,
    pub parsing: Option<String>,
    pub aggregate_failure: Option<String>,
    pub phase: String,
    /// Timeline marker; paths still require identity verification before any action.
    pub latest_for_identity: bool,
    pub frozen: bool,
    pub issue: Option<String>,
}

pub(super) const RECOVERY_LIMIT: usize = 4096;
pub(super) const RETAINED: &str = "recycle refused; original identity and content verified";

impl ShellRecoveryObservation {
    /// Only settled observations may move to a sealed segment. Neither
    /// intermediate native receipts nor uncertain outcomes qualify.
    pub(super) fn can_archive(&self) -> bool {
        self.operation.is_some() && self.durable_key.is_some() && !self.frozen && self.issue.is_none()
            && (self.verified_recycle_refusal()
                || self.aggregate_failure.is_none()
                    && self.resolved.as_ref().is_some_and(|file| file.id == self.source.id)
                    && matches!(self.phase.as_str(),
                        "recycle identity and tree verified" | "restore publication verified"
                        | "direct recycle object verified" | "direct restore object verified"))
    }

    /// A settled refusal has no destination to locate. This only controls display.
    pub fn verified_recycle_refusal(&self) -> bool {
        self.kind == "recycle" && self.phase == RETAINED && !self.frozen && self.issue.is_none()
            && self.observed.is_none() && self.resolved.is_none()
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Entry {
    pub view: ShellRecoveryObservation,
    #[serde(with="stamp_receipt::recovery")]
    pub(super) expected: Vec<Stamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) direct: Option<platform::direct_recycle::Receipt>,
}

impl Entry {
    pub(super) fn metadata_len(&self) -> io::Result<usize> {
        if let Some(record) = &self.direct {
            serde_json::to_vec(record).map(|bytes| bytes.len() + 512).map_err(io::Error::other)
        } else {
            metadata_bytes(&self.expected)
        }
    }

    pub(super) fn valid_proof(&self) -> bool {
        match &self.direct {
            Some(record) => self.expected.is_empty() && record.valid() && match self.view.kind.as_str() {
                "direct_recycle" => self.view.source == record.source && self.view.intended == record.item.path,
                "direct_restore" => self.view.source == record.item && self.view.intended == record.source.path,
                _ => false,
            },
            None => !self.expected.is_empty() && self.expected.len() <= ENTRY_LIMIT
                && matches!(self.view.kind.as_str(), "recycle" | "restore"),
        }
    }
}

impl Coordinator {
    pub(super) fn reserve_recovery(&mut self, kind: &str, source: &LocatedFile, intended: &Path, staging: Option<&Path>, source_parsing: Option<&str>, expected: &[Stamp]) -> io::Result<usize> {
        self.reserve_native(kind, source, intended, staging, source_parsing, expected.to_vec(), None)
    }

    pub(super) fn reserve_direct(&mut self, record: &platform::direct_recycle::Receipt, restoring: bool) -> io::Result<usize> {
        if restoring {
            self.reserve_native("direct_restore", &record.item, &record.source.path, None, None, vec![], Some(record.clone()))
        } else {
            self.reserve_native("direct_recycle", &record.source, &record.item.path, None, None, vec![], Some(record.clone()))
        }
    }

    fn reserve_native(&mut self, kind: &str, source: &LocatedFile, intended: &Path, staging: Option<&Path>,
        source_parsing: Option<&str>, expected: Vec<Stamp>, direct: Option<platform::direct_recycle::Receipt>) -> io::Result<usize> {
        if self.recovery.len() >= RECOVERY_LIMIT { return Err(error("recovery observation budget exhausted; no eviction or mutation")); }
        let entry = Entry { expected, direct, view: ShellRecoveryObservation {
            operation: self.active_operation, durable_key: Some(recovery_store::key()?), kind: kind.into(), source: source.clone(), intended: intended.to_owned(),
            staging: staging.map(Path::to_owned), source_parsing: source_parsing.map(str::to_owned),
            observed: None, resolved: None, parsing: None, aggregate_failure: None,
            phase: "reserved before native operation".into(), latest_for_identity: true, frozen: false, issue: None,
        }};
        let metadata = self.recovery.iter().try_fold(entry.metadata_len()?, |n, existing|
            existing.metadata_len().map(|m| n.saturating_add(m)))?;
        if metadata > UNDO_METADATA_LIMIT || !entry.valid_proof() { return Err(error("recovery proof or metadata reservation invalid")); }
        self.recovery.try_reserve(1).map_err(io::Error::other)?;
        let slot = self.recovery.len();
        self.recovery.push(entry);
        self.persist_recovery(slot,0).map_err(|e|self.freeze_recovery(slot,format!("durable intent failed before native operation: {e}")))?;
        Ok(slot)
    }
    pub(super) fn direct_outcome(&mut self, slot: usize, file: &LocatedFile, phase: &str) -> io::Result<()> {
        for (index, entry) in self.recovery.iter_mut().enumerate() {
            if index != slot && entry.view.resolved.as_ref().is_some_and(|prior| prior.id == file.id) {
                entry.view.latest_for_identity = false;
            }
        }
        let view = &mut self.recovery[slot].view;
        view.resolved = Some(file.clone());
        view.phase = phase.into();
        self.record_recovery(slot, 1, "direct_recycle_observation")
    }
    pub(super) fn own_observation(&mut self, slot: usize, observation: mutations::ShellObservation) {
        let source_id = self.recovery[slot].view.source.id;
        for (index, entry) in self.recovery.iter_mut().enumerate() {
            if index != slot && entry.view.resolved.as_ref().is_some_and(|file| file.id == source_id) {
                entry.view.latest_for_identity = false;
            }
        }
        let view = &mut self.recovery[slot].view;
        // Move every native result into recovery state. No fallible I/O precedes this.
        view.observed = observation.observed;
        if let Some(completed) = observation.completed {
            view.resolved = Some(completed.file);
            view.parsing = Some(completed.parsing);
        }
        view.aggregate_failure = observation.failure;
        view.phase = "native observation owned; validation pending".into();
    }
    pub(super) fn freeze_recovery(&mut self, slot: usize, issue: impl std::fmt::Display) -> io::Error {
        self.uncertain = true;
        let view = &mut self.recovery[slot].view;
        view.frozen = true;
        view.issue = Some(issue.to_string());
        error(format!("{}; frozen recovery observation retained: resolved={:?}, raw={:?}, intended={:?}; no retry", issue, view.resolved, view.observed, view.intended))
    }
    pub(super) fn log_observation(&mut self, slot: usize) -> io::Result<()> {
        #[cfg(test)]
        if let Some(probe) = self.observation_probe.as_mut() { probe(&mut self.journal, &self.recovery[slot].view); }
        self.record_recovery(slot,1,"shell_item_observation")
    }
    pub(super) fn persist_recovery(&mut self,slot:usize,version:u8)->io::Result<()> {
        #[cfg(test)]
        let path=recovery_store::record_path(&self.journal_path,&self.recovery[slot],version)?;
        #[cfg(test)]
        if let Some(probe)=self.recovery_store_probe.as_mut(){probe(&path,version);}
        recovery_store::write(&self.journal_path,&self.recovery[slot],version)
    }
    pub(super) fn record_recovery(&mut self,slot:usize,version:u8,event:&str)->io::Result<()> {
        // Both stores are attempted independently; neither failure discards memory.
        let secondary=self.persist_recovery(slot,version);
        let primary=self.log(serde_json::json!({"event":event,"recovery":self.recovery[slot].view}));
        if secondary.is_ok() && primary.is_ok(){return Ok(());}
        Err(self.freeze_recovery(slot,format!("recovery stores: secondary={}; primary={}",
            secondary.err().map_or_else(||"synced".into(),|e|e.to_string()),
            primary.err().map_or_else(||"synced".into(),|e|e.to_string()))))
    }
    pub(super) fn recovery_shell(&self, slot: usize) -> io::Result<mutations::Recycled> {
        let view = &self.recovery[slot].view;
        match (&view.resolved, &view.parsing) {
            (Some(file), Some(parsing)) => Ok(mutations::Recycled { file: file.clone(), parsing: parsing.clone() }),
            _ => Err(error(view.aggregate_failure.clone().unwrap_or_else(|| "Shell item unresolved".into()))),
        }
    }
    pub(super) fn recovery_retired(&self, source: &LocatedFile) -> bool {
        matches!(fs::symlink_metadata(&source.path), Err(e) if e.kind() == io::ErrorKind::NotFound)
            && self.recovery.iter().any(|entry| entry.view.operation == self.active_operation
                && entry.view.source == *source && entry.view.resolved.as_ref().is_some_and(|f| f.id == source.id))
    }
    pub(super) fn freeze_active_recovery(&mut self, issue: &str) {
        for entry in &mut self.recovery {
            if entry.view.operation == self.active_operation {
                entry.view.frozen = true;
                if entry.view.issue.is_none() { entry.view.issue = Some(issue.into()); }
            }
        }
    }
}
