//! Read-only preparation for a future conventional OLE MOVE implementation.
//! No receipt, persisted record or successful review here permits source cleanup.
use super::*;
use std::os::windows::ffi::OsStrExt;

mod journal;
#[cfg(test)]
mod tests;
pub use journal::{RecoveryReview, Store};

#[derive(Clone, Copy)]
struct Limits {
    files: usize,
    per_file: u64,
    total: u64,
}
const LIMITS: Limits = Limits {
    files: 16,
    per_file: 64 * 1024 * 1024,
    total: 256 * 1024 * 1024,
};
// Directory, reparse, encrypted, offline and recall-on-open/access objects.
const UNSUPPORTED_ATTRIBUTES: u32 = 0x10 | 0x400 | 0x4000 | 0x1000 | 0x40000 | 0x400000;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    pub source: LocatedFile,
    pub parent: LocatedFile,
    pub facts: platform::source_snapshot::Facts,
    pub sha256: [u8; 32],
}

/// In-memory binding to one store and capture. This contains metadata, not backup bytes.
pub struct Prepared {
    store: LocatedFile,
    id: u64,
    snapshots: Vec<Snapshot>,
}
impl Prepared {
    pub fn capture_id(&self) -> u64 {
        self.id
    }
    pub fn snapshots(&self) -> &[Snapshot] {
        &self.snapshots
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Completion {
    Synchronous,
    Ended { result: i32, effect: u32 },
    DesktopMoveVerified,
    CopyEffectsVerified,
    TimedOut,
    WaitingCancelled,
    ProtocolError,
}

/// Bind only the actual native result; textual source observations are not integrity evidence.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    capture_id: u64,
    sources: Vec<LocatedFile>,
    returned: i32,
    effect: u32,
    performed: Option<u32>,
    logical: Option<u32>,
    paste_succeeded: Option<u32>,
    completion: Completion,
    feedback_conflict: bool,
    source_cleanup_rejected: bool,
}
impl Receipt {
    pub fn from_outcome(capture_id: u64, outcome: &platform::native_drag::Outcome) -> Self {
        use platform::native_drag::Completion as C;
        Self {
            capture_id,
            sources: outcome.sources.iter().map(|(s, _)| s.clone()).collect(),
            returned: outcome.returned,
            effect: outcome.effect,
            performed: outcome.performed,
            logical: outcome.logical,
            paste_succeeded: outcome.paste_succeeded,
            completion: match outcome.completion {
                C::Synchronous => Completion::Synchronous,
                C::Ended { result, effect } => Completion::Ended { result, effect },
                C::DesktopMoveVerified => Completion::DesktopMoveVerified,
                C::CopyEffectsVerified => Completion::CopyEffectsVerified,
                C::TimedOut => Completion::TimedOut,
                C::WaitingCancelled => Completion::WaitingCancelled,
                C::ProtocolError => Completion::ProtocolError,
            },
            feedback_conflict: outcome.feedback_conflict,
            source_cleanup_rejected: outcome.source_cleanup_rejected,
        }
    }
    fn confirmed(&self, prepared: &Prepared) -> bool {
        self.capture_id == prepared.id
            && self.sources
                == prepared
                    .snapshots
                    .iter()
                    .map(|s| s.source.clone())
                    .collect::<Vec<_>>()
            && self.returned == 0x40100
            && self.effect == 2
            && self.performed == Some(2)
            && self.logical.is_none_or(|n| n == 2)
            && self.paste_succeeded.is_none_or(|n| n == 2)
            && !self.feedback_conflict
            && !self.source_cleanup_rejected
            && matches!(
                self.completion,
                Completion::Synchronous
                    | Completion::Ended {
                        result: 0,
                        effect: 2
                    }
            )
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum ReviewReason {
    PlanningOnly,
    ReceiptUnconfirmed,
    SourceNotVerified,
    Cancelled,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Review {
    pub receipt_confirmed: bool,
    pub content_matches: bool,
    pub reason: ReviewReason,
}
impl Review {
    /// Deliberately constant, including after a fully matching planning review.
    pub fn cleanup_enabled(&self) -> bool {
        false
    }
}

struct OwnedSource {
    source: LocatedFile,
    parent: LocatedFile,
    file: File,
    facts: platform::source_snapshot::Facts,
}
impl OwnedSource {
    fn open(source: &LocatedFile, limits: Limits) -> io::Result<Self> {
        if !platform::source_snapshot::local_fixed_path(&source.path) {
            return Err(error("Snapshot requires a local fixed-drive source"));
        }
        mutations::reject_alternate_streams(&source.path)?;
        let file = platform::source_lease(&source.path, false)?;
        let facts = platform::source_snapshot::read(&file)?;
        if facts.id != source.id
            || facts.links != 1
            || facts.attributes & UNSUPPORTED_ATTRIBUTES != 0
            || facts.bytes > limits.per_file
        {
            return Err(error(
                "Source identity, file kind, links, attributes or byte budget rejected",
            ));
        }
        let parent = platform::locate(
            source
                .path
                .parent()
                .ok_or_else(|| error("No source parent"))?,
        )?;
        Ok(Self {
            source: source.clone(),
            parent,
            file,
            facts,
        })
    }
    fn snapshot(&mut self, cancel: &Cancel) -> io::Result<Snapshot> {
        let mut digest = Sha256::new();
        let mut read = 0u64;
        let mut buffer = [0u8; 128 * 1024];
        loop {
            check(cancel)?;
            let limit = (self.facts.bytes + 1 - read).min(buffer.len() as u64) as usize;
            let count = self.file.read(&mut buffer[..limit])?;
            if count == 0 {
                break;
            }
            read += count as u64;
            if read > self.facts.bytes {
                return Err(error("Source grew during snapshot"));
            }
            digest.update(&buffer[..count]);
        }
        check(cancel)?;
        if read != self.facts.bytes || platform::source_snapshot::read(&self.file)? != self.facts {
            return Err(error("Source facts changed during snapshot"));
        }
        mutations::reject_alternate_streams(&self.source.path)?;
        platform::verify(&self.parent)?;
        Ok(Snapshot {
            source: self.source.clone(),
            parent: self.parent.clone(),
            facts: self.facts,
            sha256: digest.finalize().into(),
        })
    }
}

fn capture(
    scope: &ExecutionScope,
    sources: &[LocatedFile],
    cancel: &Cancel,
    limits: Limits,
) -> io::Result<Vec<Snapshot>> {
    check(cancel)?;
    if sources.is_empty() || sources.len() > limits.files {
        return Err(error("Source count outside snapshot budget"));
    }
    if sources
        .iter()
        .map(|s| s.path.as_os_str().encode_wide().count() * 2)
        .sum::<usize>()
        > 128 * 1024
    {
        return Err(error("Source path budget exceeded"));
    }
    if let ExecutionScope::Isolated(roots) = scope {
        if roots.is_empty() || roots.len() > 16 {
            return Err(error("Explicit fixture roots required"));
        }
        let roots = roots
            .iter()
            .map(fs::canonicalize)
            .collect::<io::Result<Vec<_>>>()?;
        if roots.iter().any(|r| r.parent().is_none()) {
            return Err(error("Drive-wide fixture scope rejected"));
        }
        for source in sources {
            let actual = fs::canonicalize(&source.path)?;
            if !roots.iter().any(|r| actual.starts_with(r)) {
                return Err(error("Source outside captured fixture roots"));
            }
        }
    }
    let _parents = authorization::Capture::external(sources)?;
    let mut ids = BTreeSet::new();
    let mut paths = BTreeSet::new();
    let mut opened = Vec::new();
    let mut bytes = 0u64;
    let volume = sources[0].id.volume;
    for source in sources {
        check(cancel)?;
        if source.id.volume != volume
            || !ids.insert((source.id.volume, source.id.object))
            || !paths.insert(path_key(&source.path))
        {
            return Err(error("Mixed source volumes or duplicate sources rejected"));
        }
        let owned = OwnedSource::open(source, limits)?;
        bytes = bytes
            .checked_add(owned.facts.bytes)
            .ok_or_else(|| error("Snapshot byte overflow"))?;
        if bytes > limits.total {
            return Err(error("Snapshot total byte budget exceeded"));
        }
        opened.push(owned);
    }
    // Open the entire bounded batch before hashing. No DELETE access is requested.
    opened
        .iter_mut()
        .map(|owned| owned.snapshot(cancel))
        .collect()
}

impl Store {
    pub fn prepare(
        &mut self,
        request_id: u64,
        scope: &ExecutionScope,
        sources: &[LocatedFile],
        cancel: &Cancel,
    ) -> io::Result<Prepared> {
        self.prepare_with_limits(request_id, scope, sources, cancel, LIMITS)
    }
    fn prepare_with_limits(
        &mut self,
        request_id: u64,
        scope: &ExecutionScope,
        sources: &[LocatedFile],
        cancel: &Cancel,
        limits: Limits,
    ) -> io::Result<Prepared> {
        check(cancel)?;
        // Bound the initial journal too; rejected capture leaves an honest Started record.
        if sources.is_empty() || sources.len() > limits.files {
            return Err(error("Source count outside snapshot budget"));
        }
        let id = self.start(request_id, sources)?;
        let snapshots = capture(scope, sources, cancel, limits)?;
        self.append(
            id,
            journal::Event::Captured {
                snapshots: snapshots.clone(),
            },
        )?;
        Ok(Prepared {
            store: self.location().clone(),
            id,
            snapshots,
        })
    }
    pub fn review(
        &mut self,
        prepared: Prepared,
        receipt: Receipt,
        cancel: &Cancel,
    ) -> io::Result<Review> {
        if &prepared.store != self.location() {
            return Err(error("Prepared capture belongs to another store"));
        }
        let confirmed = receipt.confirmed(&prepared);
        self.append(prepared.id, journal::Event::TargetReported { receipt })?;
        let review = if cancel.is_cancelled() {
            Review {
                receipt_confirmed: confirmed,
                content_matches: false,
                reason: ReviewReason::Cancelled,
            }
        } else if !confirmed {
            Review {
                receipt_confirmed: false,
                content_matches: false,
                reason: ReviewReason::ReceiptUnconfirmed,
            }
        } else {
            let sources = prepared
                .snapshots
                .iter()
                .map(|s| s.source.clone())
                .collect::<Vec<_>>();
            let matches = capture(&ExecutionScope::UserCaptured, &sources, cancel, LIMITS)
                .is_ok_and(|actual| actual == prepared.snapshots);
            Review {
                receipt_confirmed: true,
                content_matches: matches,
                reason: if cancel.is_cancelled() {
                    ReviewReason::Cancelled
                } else if matches {
                    ReviewReason::PlanningOnly
                } else {
                    ReviewReason::SourceNotVerified
                },
            }
        };
        self.append(
            prepared.id,
            journal::Event::Reviewed {
                review: review.clone(),
            },
        )?;
        Ok(review)
    }
}
