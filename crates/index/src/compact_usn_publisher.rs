//! Opt-in journal handoff. The R7 private publisher and default routes are unchanged.
//! Enumeration remains staged until the first bounded journal chase commits.
use super::*;
use crate::compact_persistent_store::{OwnedStore, Failure};
use crate::compact_scan_publisher::{Budgets, Mode, Outcome};
use crate::compact_store_bridge::{Limits, metadata, verification, relative_parts, object_id, project_entry};
use crate::compact_contract_adapter::{CandidatePage, CandidateRow, QueryRequest, evaluate};
use crate::compact_usn_reader::{self as reader, JournalReader, NativeReader, ReadBudgets};
use crate::read_scope::ReadLease;
use filesmate_compact_index_slice::{self as core, durable::{Namespace, DurableState, GenerationToken, PublishedToken, Terminal, State}};
use filesmate_compact_index_slice::durable_journal::{JournalSeed, JournalAdvance, JournalWriteToken, PublishedJournalToken, MetadataRefresh, JournalLocation};
use std::{collections::BTreeMap, os::windows::ffi::OsStrExt};
pub(super) use filesmate_compact_index_slice::durable::Start;
const SUPPORTED_REASONS: u32 = 0x00000001 | 0x00000002 | 0x00000004 | 0x00008000 | 0x80000000;
const MAX_REFRESHES: usize = 128;

fn source_policy(exclusions: &exclusions::Compiled, cache: &Path) -> Result<Vec<u8>, String> {
    let mut snapshot = exclusions.snapshot.clone();
    snapshot.rules.sort_by_key(|r| r.id);
    // Both full exclusion contents and the exact own-cache exclusion are bound.
    let bytes = serde_json::to_vec(&(1u32, snapshot, cache.as_os_str().encode_wide().collect::<Vec<_>>())).map_err(error)?;
    if bytes.is_empty() || bytes.len() > 65536 { return Err("Source policy snapshot exceeds bound".into()); }
    Ok(bytes)
}
fn state_of(s: &DurableState) -> LoadState {
    match s.state {
        State::Unknown => LoadState::Unknown, State::Building => LoadState::Loading,
        State::Complete => LoadState::Complete, State::Empty => LoadState::Empty,
        State::Cancelled => LoadState::Cancelled,
        State::Failed => LoadState::Failed(s.failure.clone().unwrap_or_else(|| "Journal generation failed".into())),
        State::Partial => LoadState::Partial(s.failure.clone().unwrap_or_else(|| "Journal generation incomplete".into())),
    }
}
struct Stage { cap: GenerationToken, seed: JournalSeed, rows: usize, bytes: usize, cancel: Cancel }
struct Planned { refreshes: Vec<MetadataRefresh>, leases: Vec<(ReadLease, LocatedFile)> }
impl Planned {
    fn verify(&self) -> Result<(), String> {
        for (lease, file) in &self.leases { lease.verify(file).map_err(error)?; }
        Ok(())
    }
}
/// Shared production/injected planner. USN payloads supply invalidation identity
/// only; no journal timestamp, size, or claimed attributes become file metadata.
fn plan(scope: &ReadScope, root: &Entry, records: &[fm_platform_windows::ntfs::Record],
    mut lookup: impl FnMut([u8;16]) -> Result<Vec<JournalLocation>, String>) -> Result<Planned, String> {
    let mut relevant = BTreeMap::<i64, JournalLocation>::new();
    for record in records {
        let locations = lookup(object_id(record.file))?;
        let parents = lookup(object_id(record.parent))?;
        if locations.is_empty() && parents.is_empty() { continue; }
        if locations.len() != 1 || parents.len() != 1 || record.file == root.file.id.object
            || record.reason == 0 || record.reason & !SUPPORTED_REASONS != 0 || record.attributes & (0x10 | 0x400) != 0 {
            return Err("Relevant topology/alias/unsupported USN change; explicit rebuild required".into());
        }
        let location = locations.into_iter().next().unwrap();
        let parent = &parents[0].entry;
        let entry = &location.entry;
        let name = record.name.encode_wide().collect::<Vec<_>>();
        if entry.metadata.is_dir || entry.metadata.is_link || entry.metadata.attributes.unwrap_or(0) & 0x400 != 0
            || entry.parent != Some(parent.location) || location.parent_file_id != Some(object_id(record.parent))
            || entry.file_id != object_id(record.file) || entry.name != name
            || !parent.metadata.is_dir || parent.metadata.is_link {
            return Err("Journal location/name/parent binding differs; explicit rebuild required".into());
        }
        if relevant.insert(entry.location, location).is_none() && relevant.len() > MAX_REFRESHES {
            return Err("Journal refresh transaction budget exceeded; explicit rebuild required".into());
        }
    }
    let mut refreshes = Vec::new();
    let mut leases = Vec::new();
    let mut bytes = 0usize;
    for location in relevant.into_values() {
        let expected = project_entry(location.entry.clone(), root.file.id.volume)?;
        relative_parts(&root.file.path, &expected.file.path).map_err(|e| e.message)?;
        let lease = scope.authorize(&expected.file.path)?;
        let actual = lease.inspect(&expected.file.path).map_err(error)?;
        let chain = lease.compact_chain()?;
        let parent = chain.iter().rev().nth(1).ok_or("Pinned target parent missing")?;
        if actual.file != expected.file || actual.is_dir || actual.is_link
            || actual.details.attributes.unwrap_or(0) & (0x10 | 0x400) != 0
            || actual.details.verification != EntryVerification::HandleVerified
            || location.parent_file_id != Some(object_id(parent.id.object)) || parent.id.volume != root.file.id.volume
            || actual.file.path.file_name().ok_or("Target name missing")?.encode_wide().collect::<Vec<_>>() != location.entry.name
            || !chain.iter().any(|f| f == &root.file) {
            return Err("Fresh handle identity/parent/provenance changed; explicit rebuild required".into());
        }
        bytes = bytes.checked_add(256 + location.entry.name.len() * 2).ok_or("Refresh payload overflow")?;
        if bytes > 1024 * 1024 { return Err("Journal metadata payload budget exceeded".into()); }
        refreshes.push(MetadataRefresh { location: location.entry.location, parent: location.entry.parent.ok_or("Root metadata refresh forbidden")?,
            file_id: location.entry.file_id, parent_file_id: location.parent_file_id.ok_or("Parent identity missing")?,
            name: location.entry.name, metadata: metadata(&actual), verification: verification(&actual.details.verification) });
        leases.push((lease, actual.file));
    }
    Ok(Planned { refreshes, leases })
}

pub(super) struct Publisher<R: JournalReader = NativeReader> {
    store: OwnedStore, id: i64, scope: ReadScope, root: Entry, exclusions: Arc<exclusions::Compiled>,
    cache: PathBuf, policy: Vec<u8>, budgets: Budgets, read_budgets: ReadBudgets, reader: R,
    durable: DurableState, state: LoadState, stage: Option<Stage>, writer: Option<JournalWriteToken>, closed: bool,
    #[cfg(test)] before_commit: Option<Box<dyn FnOnce()>>,
}
impl Publisher<NativeReader> {
    pub(super) fn new(store: OwnedStore, id: i64, authority: ReadScope, root: Entry,
        exclusions: Arc<exclusions::Compiled>, budgets: Budgets) -> Result<Self, String> {
        // NativeReader rejects Private and InspectStore before any native call.
        let reader = NativeReader::open(authority, root.clone())?;
        let scope = reader.metadata_scope();
        Self::construct(store, id, scope, root, exclusions, budgets, reader)
    }
}
impl<R: JournalReader> Publisher<R> {
    fn construct(mut store: OwnedStore, id: i64, scope: ReadScope, root: Entry,
        exclusions: Arc<exclusions::Compiled>, budgets: Budgets, reader: R) -> Result<Self, String> {
        if scope.volume_allowed() || scope.inspect_only() { return Err("Narrowed metadata scope required".into()); }
        if [budgets.batch_rows, budgets.batch_bytes].contains(&0) || budgets.generation_rows == Some(0) || budgets.generation_bytes == Some(0) {
            return Err("Nonzero scan budgets required".into());
        }
        scope.authorize(&root.file.path)?.verify(&root.file).map_err(error)?;
        if !root.is_dir || root.is_link { return Err("Captured directory root required".into()); }
        let cache = store.path().to_path_buf();
        let policy = source_policy(&exclusions, &cache)?;
        let durable = store.register_namespace(id, Namespace { anchor: root.file.path.as_os_str().encode_wide().collect(),
            volume: root.file.id.volume, file_id: object_id(root.file.id.object) }).map_err(error)?;
        let state = state_of(&durable);
        Ok(Self { store, id, scope, root, exclusions, cache, policy, budgets, read_budgets: ReadBudgets::default(), reader,
            durable, state, stage: None, writer: None, closed: false, #[cfg(test)] before_commit: None })
    }
    pub(super) fn state(&self) -> &LoadState { &self.state }
    pub(super) fn closed(&self) -> bool { self.closed }
    pub(super) fn token(&self) -> Option<PublishedToken> { self.durable.published.clone() }
    pub(super) fn journal_token(&self) -> Option<PublishedJournalToken> { self.writer.as_ref().map(|w| w.expected().clone()) }
    pub(super) fn cancel(&self) -> Option<Cancel> { self.stage.as_ref().map(|s| s.cancel.clone()) }
    pub(super) fn scan_scope(&self) -> ReadScope { self.scope.clone() }
    pub(super) fn into_store(mut self) -> OwnedStore { if let Some(s) = self.stage.take() { s.cancel.cancel(); } self.store }
    fn root_lease(&self) -> Result<ReadLease, String> {
        if self.closed { return Err("Journal publisher closed".into()); }
        if source_policy(&self.exclusions, &self.cache)? != self.policy { return Err("Source policy changed; explicit rebuild required".into()); }
        let lease = self.scope.authorize(&self.root.file.path)?;
        lease.verify(&self.root.file).map_err(error)?;
        Ok(lease)
    }
    fn stopped(&mut self, message: String) -> Outcome {
        self.closed = true; self.writer = None;
        if let Some(s) = self.stage.take() { s.cancel.cancel(); }
        self.state = LoadState::Failed(message); Outcome::Failed
    }
    fn storage_failure(&mut self, e: Failure) -> Outcome {
        if self.store.stopped() || matches!(&e, Failure::Core(e) if e.must_close()) { return self.stopped(e.to_string()); }
        self.reject(&e.to_string())
    }
    fn reject(&mut self, message: &str) -> Outcome {
        if self.store.stopped() { return self.stopped(message.into()); }
        let message: String = message.chars().take(4096).collect();
        if self.stage.is_some() { return self.finish_terminal(Terminal::Failed(message), 1); }
        if let Some(writer) = self.writer.take() {
            match self.store.defer_published_journal(&writer, Terminal::Failed(message), 1) {
                Ok(state) => { self.state = state_of(&state); self.durable = state; },
                Err(e) => { return self.stopped(e.to_string()); },
            }
        } else { self.state = LoadState::Failed(message); }
        Outcome::Failed
    }
    fn rebuild(&mut self, message: &str) -> Outcome {
        // A failed lookup may have an unknown native transaction outcome. Do
        // not issue a second statement merely to record a rebuild diagnostic.
        if self.store.stopped() { return self.stopped(message.into()); }
        let message = format!("RebuildRequired: {}", message.chars().take(4000).collect::<String>());
        if self.stage.is_some() { return self.finish_terminal(Terminal::Partial(message), 1); }
        if let Some(writer) = self.writer.take() {
            match self.store.defer_published_journal(&writer, Terminal::Partial(message), 1) {
                Ok(state) => { self.state = state_of(&state); self.durable = state; },
                Err(e) => return self.stopped(e.to_string()),
            }
        } else { self.state = LoadState::Partial(message); }
        Outcome::Deferred
    }
    fn finish_terminal(&mut self, terminal: Terminal, issues: usize) -> Outcome {
        let Some(stage) = self.stage.take() else { return Outcome::Ignored; };
        stage.cancel.cancel();
        let failed = matches!(&terminal, Terminal::Failed(_));
        let advance = JournalAdvance { journal_id: stage.seed.journal_id, from_usn: stage.seed.next_usn, next_usn: stage.seed.next_usn };
        match self.store.finish_journal_generation(&stage.cap, &advance, &[], terminal, issues) {
            Ok((state, _)) => { self.state = state_of(&state); self.durable = state; if failed { Outcome::Failed } else { Outcome::Deferred } },
            Err(e) => self.stopped(format!("Journal terminal write failed: {e}")),
        }
    }
    pub(super) fn cancel_current(&mut self) -> Outcome { self.finish_terminal(Terminal::Cancelled, 0) }
    fn cancelled(&self) -> bool { self.stage.as_ref().is_some_and(|s| s.cancel.is_cancelled()) }
    pub(super) fn begin(&mut self, epoch: i64, start: Start, mode: Mode) -> Result<(), String> {
        if self.closed || !matches!(mode, Mode::Normal) { return Err("Closed publisher or unsupported provisional enumeration".into()); }
        if epoch <= 0 || epoch <= self.durable.last_epoch { return Err("Strictly newer scan epoch required".into()); }
        if matches!(start, Start::Automatic) && (self.stage.is_some() || matches!(self.state, LoadState::Failed(_) | LoadState::Loading)) {
            return Err("Active/failed generation requires explicit rebuild".into());
        }
        let root_lease = self.root_lease()?;
        let fresh_root = root_lease.inspect(&self.root.file.path).map_err(error)?;
        let observed = self.reader.observe()?;
        let volume = reader::binding(&observed.volume);
        reader::verify_observation(&volume, observed.journal.id, observed.journal.next, &observed)?;
        if volume.serial != self.root.file.id.volume { return Err("Captured root/native volume differs".into()); }
        // C0 is captured before the caller receives a scan capability or can start
        // enumeration for this generation. The normal scanner must use scan_scope.
        let seed = JournalSeed { volume, journal_id: observed.journal.id, next_usn: observed.journal.next, source_policy: self.policy.clone() };
        root_lease.verify(&self.root.file).map_err(error)?;
        let cap = match self.store.begin_journal_generation(self.id, epoch, metadata(&fresh_root), verification(&fresh_root.details.verification), start, seed.clone()) {
            Ok(cap) => cap, Err(e) => { let message = e.to_string(); self.storage_failure(e); return Err(message); },
        };
        if let Some(old) = self.stage.take() { old.cancel.cancel(); }
        self.writer = None;
        self.durable.last_epoch = epoch; self.durable.state = State::Building; self.state = LoadState::Loading;
        self.stage = Some(Stage { cap, seed, rows: 0, bytes: 0, cancel: Cancel::default() });
        Ok(())
    }
    /// A recovered storage receipt is not native authority. Fresh root, complete
    /// policy and reader continuity proofs precede the connection-local write cap.
    /// A failed proof returns no writer and leaves the persisted tuple unchanged.
    /// The caller must start a normal rebuild, not continue incremental updates.
    /// Unlike a live writer's Partial transition, refusal cannot mint a writer
    /// merely to persist a diagnostic about the failed source proof.
    pub(super) fn resume(&mut self) -> Result<(), String> {
        // Revalidation replaces, rather than supplements, any prior authority.
        self.writer = None;
        if self.stage.is_some() || !matches!(self.state, LoadState::Complete | LoadState::Empty) { return Err("Only a clean published generation can resume".into()); }
        let lease = self.root_lease()?;
        let token = self.store.published_journal_token(self.id).map_err(error)?.ok_or("No journal publication")?;
        if token.namespace.anchor != self.root.file.path.as_os_str().encode_wide().collect::<Vec<_>>()
            || token.namespace.file_id != object_id(self.root.file.id.object) || token.namespace.volume != self.root.file.id.volume
            || token.source_policy != self.policy { return Err("Recovered source binding/policy differs; explicit rebuild required".into()); }
        let observed = self.reader.observe()?;
        reader::verify_observation(&token.volume, token.published.token.journal, token.published.token.next_usn, &observed)?;
        lease.verify(&self.root.file).map_err(error)?;
        self.writer = Some(self.store.resume_journal_writer(&token).map_err(error)?); Ok(())
    }
    pub(super) fn accept(&mut self, event: Scan) -> Outcome {
        let (root, epoch) = match &event { Scan::Backend { root, epoch, .. } | Scan::NormalBaseline { root, epoch } | Scan::Remove { root, epoch, .. }
            | Scan::Batch { root, epoch, .. } | Scan::End { root, epoch, .. } | Scan::ObservedEnd { root, epoch, .. } => (root, *epoch) };
        if self.closed || self.stage.is_none() || epoch != self.durable.last_epoch || raw(root) != raw(&self.root.file.path) { return Outcome::Ignored; }
        if self.cancelled() { return self.cancel_current(); }
        let _lease = match self.root_lease() { Ok(lease) => lease, Err(e) => return self.reject(&e) };
        match event {
            Scan::ObservedEnd { .. } => Outcome::Ignored,
            Scan::Backend { cursor, mode, .. } => {
                if cursor.is_some() || mode.to_ascii_lowercase().contains("mft") { self.reject("Foreign native cursor/MFT input; use pre-captured journal seed") } else { Outcome::Staged }
            },
            Scan::NormalBaseline { .. } => Outcome::Ignored,
            Scan::Remove { .. } => self.reject("Topology removal requires explicit rebuild"),
            Scan::Batch { entries, .. } => self.append(entries),
            Scan::End { state, issues, .. } => match state {
                LoadState::Complete | LoadState::Empty if issues == 0 => self.publish(matches!(state, LoadState::Empty)),
                LoadState::Complete | LoadState::Empty => self.finish_terminal(Terminal::Partial("Enumeration has unresolved issues".into()), issues),
                LoadState::Cancelled => self.cancel_current(),
                LoadState::Partial(s) => self.finish_terminal(Terminal::Partial(s), issues),
                LoadState::Failed(s) => self.reject(&s),
                _ => self.reject("Nonterminal state in scan End"),
            },
        }
    }
    fn append(&mut self, entries: Vec<Entry>) -> Outcome {
        let bytes = entries.iter().try_fold(0usize, |n, e| n.checked_add(raw(&e.file.path).len())?.checked_add(e.name.len())?
            .checked_add(std::mem::size_of::<Entry>())?.checked_add(match &e.details.verification { EntryVerification::Failed(s) => s.len(), _ => 0 }));
        if entries.len() > self.budgets.batch_rows || bytes.is_none_or(|n| n > self.budgets.batch_bytes) { return self.reject("Scan batch budget exceeded"); }
        let stage = self.stage.as_ref().unwrap();
        let rows = stage.rows.checked_add(entries.len()); let total = stage.bytes.checked_add(bytes.unwrap());
        if rows.is_none_or(|n| self.budgets.generation_rows.is_some_and(|limit| n > limit)) || total.is_none_or(|n| self.budgets.generation_bytes.is_some_and(|limit| n > limit)) { return self.reject("Scan generation budget exceeded"); }
        let mut inputs = Vec::new();
        for entry in entries {
            if path_key(&entry.file.path) == path_key(&self.cache) || path_key(&entry.file.path).starts_with(&(path_key(&self.cache) + "005c"))
                || self.exclusions.excludes(&entry.file.path, self.root.file.id.volume, entry.is_dir) { continue; }
            if entry.file.id.volume != self.root.file.id.volume { return self.reject("Enumeration volume mismatch"); }
            let components = match relative_parts(&self.root.file.path, &entry.file.path) { Ok(p) => p, Err(e) => return self.reject(&e.message) };
            inputs.push(core::SnapshotEntry { components, display_name: entry.name.clone(), file_id: object_id(entry.file.id.object), metadata: metadata(&entry), verification: verification(&entry.details.verification) });
        }
        inputs.sort_by_key(|e| e.components.len());
        for chunk in inputs.chunks(128) {
            if self.cancelled() { return self.cancel_current(); }
            let cap = match self.store.append_generation(&self.stage.as_ref().unwrap().cap, chunk) { Ok(cap) => cap, Err(e) => return self.storage_failure(e) };
            self.stage.as_mut().unwrap().cap = cap;
        }
        let stage = self.stage.as_mut().unwrap(); stage.rows = rows.unwrap(); stage.bytes = total.unwrap(); Outcome::Staged
    }
    fn publish(&mut self, empty: bool) -> Outcome {
        let stage = self.stage.as_ref().unwrap();
        let (seed, cap, cancel) = (stage.seed.clone(), stage.cap.clone(), stage.cancel.clone());
        let interval = match reader::read_interval(&mut self.reader, &seed.volume, seed.journal_id, seed.next_usn, self.read_budgets, &cancel) {
            Ok(interval) => interval, Err(e) => { if cancel.is_cancelled() { return self.cancel_current(); } return self.rebuild(&e); },
        };
        let planned = match plan(&self.scope, &self.root, &interval.records, |id| self.store.journal_generation_locations(&cap, id).map_err(error)) {
            Ok(planned) => planned, Err(e) => return self.rebuild(&e),
        };
        if let Err(e) = planned.verify() { return self.rebuild(&e); }
        #[cfg(test)] if let Some(hook) = self.before_commit.take() { hook(); }
        if self.cancelled() { return self.cancel_current(); }
        let lease = match self.root_lease() { Ok(lease) => lease, Err(e) => return self.reject(&e) };
        // This is the final live journal validation boundary, not an atomic
        // filesystem/SQLite transaction. Never use this observation as a cursor.
        let proof = self.reader.observe().and_then(|observed| {
            reader::verify_observation(&seed.volume, seed.journal_id, interval.advance.from_usn, &observed)?;
            reader::verify_observation(&seed.volume, seed.journal_id, interval.advance.next_usn, &observed)
        }).and_then(|_| planned.verify()).and_then(|_| lease.verify(&self.root.file).map_err(error));
        if let Err(e) = proof { return self.rebuild(&e); }
        if self.cancelled() { return self.cancel_current(); }
        // Retain root + every target/ancestor metadata lease through atomic commit.
        let terminal = if empty { Terminal::Empty } else { Terminal::Complete };
        let result = self.store.finish_journal_generation(&cap, &interval.advance, &planned.refreshes, terminal, 0);
        drop(lease); drop(planned);
        match result {
            Ok((state, writer)) => {
                self.stage = None; self.state = state_of(&state); self.durable = state; self.writer = writer;
                // Immediately continue at the committed actual endpoint. A
                // post-read journal query never supplies an unprocessed cursor.
                let followup = self.chase(&cancel);
                if matches!(followup, Outcome::Failed | Outcome::Deferred) { followup } else { Outcome::Published }
            },
            Err(e) => self.storage_failure(e),
        }
    }
    pub(super) fn chase(&mut self, cancel: &Cancel) -> Outcome {
        if self.closed || self.stage.is_some() || !matches!(self.state, LoadState::Complete | LoadState::Empty) || self.writer.is_none() { return Outcome::Ignored; }
        if cancel.is_cancelled() { return Outcome::Deferred; }
        let lease = match self.root_lease() { Ok(lease) => lease, Err(e) => return self.reject(&e) };
        let expected = self.writer.as_ref().unwrap().expected().clone();
        if expected.source_policy != self.policy { return self.reject("Source policy changed; explicit rebuild required"); }
        let interval = match reader::read_interval(&mut self.reader, &expected.volume, expected.published.token.journal,
            expected.published.token.next_usn, self.read_budgets, cancel) {
            Ok(interval) => interval, Err(e) => { if cancel.is_cancelled() { return Outcome::Deferred; } return self.rebuild(&e); },
        };
        let writer = self.writer.as_ref().unwrap();
        let planned = match plan(&self.scope, &self.root, &interval.records, |id| self.store.published_journal_locations(writer, id).map_err(error)) {
            Ok(planned) => planned, Err(e) => return self.rebuild(&e),
        };
        if let Err(e) = planned.verify().and_then(|_| lease.verify(&self.root.file).map_err(error)) { return self.rebuild(&e); }
        #[cfg(test)] if let Some(hook) = self.before_commit.take() { hook(); }
        if cancel.is_cancelled() { return Outcome::Deferred; }
        let proof = self.reader.observe().and_then(|observed| {
            reader::verify_observation(&expected.volume, interval.advance.journal_id, interval.advance.from_usn, &observed)?;
            reader::verify_observation(&expected.volume, interval.advance.journal_id, interval.advance.next_usn, &observed)
        }).and_then(|_| planned.verify()).and_then(|_| lease.verify(&self.root.file).map_err(error));
        if let Err(e) = proof { return self.rebuild(&e); }
        if cancel.is_cancelled() { return Outcome::Deferred; }
        if interval.advance.next_usn == interval.advance.from_usn && planned.refreshes.is_empty() { return Outcome::Ignored; }
        let result = self.store.apply_published_journal(self.writer.as_ref().unwrap(), &interval.advance, &planned.refreshes);
        drop(planned); drop(lease);
        match result {
            Ok(writer) => { self.durable.published = Some(writer.expected().published.clone()); self.writer = Some(writer); Outcome::Published },
            Err(e) => self.storage_failure(e),
        }
    }
    pub(super) fn query(&mut self, token: &PublishedToken, request: &QueryRequest, limits: Limits) -> Result<CandidatePage, String> {
        let _lease = self.root_lease()?;
        if token.logical_id != self.id { return Err("Foreign logical root token".into()); }
        if self.store.durable_state(self.id).map_err(error)?.published.as_ref() != Some(token) { return Err("Stale publication token".into()); }
        let _ = evaluate(&[], &[], request)?;
        if limits.rows == 0 || limits.logical_bytes == 0 { return Err("Nonzero query budgets required".into()); }
        let mut rows = Vec::new(); let mut bytes = 0usize; let mut after = 0;
        loop {
            let page = self.store.published_page(token, after, 128).map_err(error)?;
            if page.token != token.token { return Err("Mixed compact journal page".into()); }
            for entry in page.entries {
                if rows.len() == limits.rows { return Err("Query row budget exceeded".into()); }
                let id = entry.location; let entry = project_entry(entry, self.root.file.id.volume)?;
                bytes = bytes.checked_add(raw(&entry.file.path).len() + raw(&self.root.file.path).len() + entry.name.len() + std::mem::size_of::<CandidateRow>()
                    + match &entry.details.verification { EntryVerification::Failed(s) => s.len(), _ => 0 }).ok_or("Query payload overflow")?;
                if bytes > limits.logical_bytes { return Err("Query payload budget exceeded".into()); }
                rows.push(CandidateRow { id, entry, root: self.root.file.path.clone(), epoch: token.token.epoch, refresh: 0 });
            }
            if page.done { break; }
            if page.after_id <= after { return Err("Nonadvancing compact query page".into()); } after = page.after_id;
        }
        if self.store.durable_state(self.id).map_err(error)?.published.as_ref() != Some(token) { return Err("Publication changed during query".into()); }
        evaluate(&rows, &[(self.root.file.path.clone(), token.token.epoch)], request)
    }
}

#[cfg(test)]
#[path="compact_usn_publisher_tests.rs"]
mod tests;

#[cfg(test)]
#[path="compact_usn_native_tests.rs"]
mod native_tests;
