//! Small snapshot cache and resumable directory cursors; only the actor touches this store.
use super::{Backend, Cancel, Entry, Token, Work};
use fm_preview::thumbnails::{self, DiscoveryBatch, DiscoveryCursor, FolderFileTypes, FolderOccupancy};
use std::{
    collections::{HashSet, VecDeque},
    io,
    time::{Duration, Instant},
};

pub const CURSORS: usize = 8;
pub const ITEMS: usize = 64;
pub const BYTES: usize = 2 * 1024 * 1024;
const IDLE_CURSOR: Duration = Duration::from_secs(2);

pub(super) trait Scan: Send {
    fn step(&mut self, cancel: &Cancel) -> io::Result<DiscoveryBatch>;
    fn is_cancelled(&self) -> bool {
        false
    }
}
impl Scan for DiscoveryCursor {
    fn step(&mut self, cancel: &Cancel) -> io::Result<DiscoveryBatch> {
        self.step(cancel)
    }
    fn is_cancelled(&self) -> bool {
        self.is_cancelled()
    }
}
pub(super) struct Complete(pub Vec<Entry>);
impl Scan for Complete {
    fn step(&mut self, _: &Cancel) -> io::Result<DiscoveryBatch> {
        Ok(DiscoveryBatch {
            candidates: self.0.clone(),
            complete: true,
            scanned: self.0.len(),
            file_types: FolderFileTypes::default(),
            folder_video: None,
            // A legacy/custom backend reports only its media list, not raw EOF.
            occupancy: if self.0.is_empty() { FolderOccupancy::Unknown } else { FolderOccupancy::Nonempty },
        })
    }
}
struct Memo {
    entry: Entry,
    stamp: u128,
    owners: HashSet<u64>,
    candidates: Vec<Entry>,
    scan: Option<Box<dyn Scan>>,
    complete: bool,
    scanned: usize,
    occupancy: FolderOccupancy,
    file_types: FolderFileTypes,
    folder_video: Option<std::path::PathBuf>,
    used: Instant,
}
fn entry_bytes(entry: &Entry) -> usize {
    256 + entry.name.len() + entry.file.path.as_os_str().len() * 2
}
impl Memo {
    fn cursor_bytes(&self) -> usize {
        let root = entry_bytes(&self.entry);
        // Reserve three possible child paths/names before opening a cursor. Deferring a
        // new scan avoids repeatedly evicting and restarting an active long-path scan.
        512 + (root + 3 * (root + 4096)) * 2
    }
    fn bytes(&self) -> usize {
        // Charge both the snapshot and the native cursor's own bounded candidate copy.
        let actual = 512 + self.folder_video.as_ref().map_or(0, |p| 2 * p.as_os_str().len())
            + (entry_bytes(&self.entry) + self.candidates.iter().map(entry_bytes).sum::<usize>())
                * 2;
        if self.scan.is_some() {
            actual.max(self.cursor_bytes())
        } else {
            actual
        }
    }
    fn batch(&self) -> DiscoveryBatch {
        DiscoveryBatch {
            candidates: self.candidates.clone(),
            complete: self.complete,
            scanned: self.scanned,
            occupancy: self.occupancy,
            file_types: self.file_types,
            folder_video: self.folder_video.clone(),
        }
    }
}
#[derive(Default)]
pub(super) struct Store {
    memos: VecDeque<Memo>,
    epoch: u64,
}
impl Store {
    pub fn stats(&self) -> (usize, usize, usize) {
        (
            self.memos.len(),
            self.memos.iter().map(Memo::bytes).sum(),
            self.memos.iter().filter(|m| m.scan.is_some()).count(),
        )
    }
    pub fn remove(&mut self, entry: &Entry) {
        self.memos.retain(|m| m.entry.file != entry.file);
    }
    pub fn maintain(&mut self, owners: &HashSet<u64>, epoch: u64) {
        if self.epoch != epoch {
            self.memos.clear();
            self.epoch = epoch;
        }
        self.memos.retain_mut(|memo| {
            memo.owners.retain(|owner| owners.contains(owner));
            if memo.owners.is_empty() || memo.scan.as_ref().is_some_and(|s| s.is_cancelled()) {
                return false;
            }
            if !memo.complete && memo.used.elapsed() >= IDLE_CURSOR {
                memo.scan = None;
            }
            true
        });
    }
    pub fn next(
        &mut self,
        backend: &dyn Backend,
        request: &Work,
        live: &[(Token, Entry)],
        cancel: &Cancel,
    ) -> io::Result<Option<DiscoveryBatch>> {
        let entry = &request.request.entry;
        let stamp = backend.folder_stamp(entry)?;
        self.memos.retain(|m| {
            m.entry.file != entry.file
                || (thumbnails::same_entry(&m.entry, entry) && m.stamp == stamp)
        });
        let index = self
            .memos
            .iter()
            .position(|m| thumbnails::same_entry(&m.entry, entry));
        let mut memo = if let Some(index) = index {
            self.memos.remove(index).unwrap()
        } else {
            Memo {
                entry: entry.clone(),
                stamp,
                owners: HashSet::new(),
                candidates: vec![],
                scan: None,
                complete: false,
                scanned: 0,
                occupancy: FolderOccupancy::Unknown,
                file_types: FolderFileTypes::default(),
                folder_video: None,
                used: Instant::now(),
            }
        };
        memo.owners.insert(request.request.token.owner);
        memo.used = Instant::now();
        // Partial discoveries stay private until the bounded candidate set is
        // complete. Every continuation (including a new viewport lease) must
        // advance a retained partial cursor even before a manifest is sent.
        let advance = !memo.complete;
        if advance {
            if memo.scan.is_none() {
                let reserved = memo.cursor_bytes();
                if reserved > BYTES {
                    return Err(io::Error::other("discovery root metadata exceeds budget"));
                }
                while self.stats().1 + reserved > BYTES {
                    if let Some(index) = self
                        .memos
                        .iter()
                        .position(|m| m.complete || m.scan.is_none())
                    {
                        self.memos.remove(index);
                    } else {
                        return Ok(None);
                    }
                }
                if self.stats().2 >= CURSORS {
                    if let Some(idle) = self.memos.iter().position(|m| {
                        m.scan.is_some()
                            && !live
                                .iter()
                                .any(|(_, e)| thumbnails::same_entry(e, &m.entry))
                    }) {
                        self.memos[idle].scan = None;
                    } else {
                        self.memos.push_back(memo);
                        self.trim();
                        return Ok(None);
                    }
                }
                memo.scan = Some(backend.begin_discovery(entry, cancel)?);
            }
            let batch = match memo.scan.as_mut().unwrap().step(cancel) {
                Ok(batch) => batch,
                Err(error) => {
                    self.memos.push_back(memo);
                    self.trim();
                    return Err(error);
                }
            };
            if batch.candidates.len() > 3 {
                return Err(io::Error::other("discovery candidate bound exceeded"));
            }
            if backend.folder_stamp(entry)? != stamp {
                return Err(io::Error::other("thumbnail directory changed within slice"));
            }
            if memo.occupancy == FolderOccupancy::Nonempty && batch.occupancy == FolderOccupancy::Empty {
                // A reopened cursor contradicted our previous sample. Drop the old memo.
                return Err(io::Error::other("thumbnail directory contents changed"));
            }
            if batch.occupancy != FolderOccupancy::Unknown {
                memo.occupancy = batch.occupancy;
            }
            // The final list belongs to this cursor's verified folder stamp.
            // A reopened cursor replaces the sample; it never appends old types.
            memo.file_types = batch.file_types;
            memo.folder_video = batch.folder_video;
            // If an idle cursor had to reopen, preserve its previous selected identities.
            // The new enumeration never replaces already-selected images in this snapshot.
            for candidate in batch.candidates {
                if memo.candidates.len() < 3
                    && !memo
                        .candidates
                        .iter()
                        .any(|e| e.file.id == candidate.file.id)
                {
                    memo.candidates.push(candidate);
                }
            }
            memo.candidates.sort_by(thumbnails::candidate_order);
            memo.complete = batch.complete;
            memo.scanned = batch.scanned;
            if memo.complete {
                memo.scan = None;
            }
        }
        let batch = memo.batch();
        self.memos.push_back(memo);
        self.trim();
        Ok(Some(batch))
    }
    fn trim(&mut self) {
        while self.memos.len() > ITEMS || self.stats().1 > BYTES {
            let index = self
                .memos
                .iter()
                .position(|m| m.complete || m.scan.is_none())
                .unwrap_or(0);
            self.memos.remove(index);
        }
    }
}
