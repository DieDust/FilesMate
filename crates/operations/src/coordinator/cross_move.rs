//! Additional checks for the coordinator's copy / verify / recycle branch.
//! No path-only fallback, source deletion, or journal for a rejected batch.
use super::*;
use platform::move_metadata as native;
use std::collections::HashMap;
use std::sync::OnceLock;

pub(super) const VOLUME: &str = "cross_move.volume";
const LIMIT: &str = "cross_move.budget";
const SPACE: &str = "cross_move.capacity";
const STAGE: &str = "cross_move.stage";
const CHANGED: &str = native::CHANGED;
pub(super) const VERIFY: &str = "cross_move.verify";
pub(super) const HISTORY: &str = "cross_move.history";

fn fixed(file: &LocatedFile) -> io::Result<()> {
    if !source_snapshot::local_fixed_path(&file.path)
        || !platform::ntfs::volume(&file.path)
            .is_ok_and(|v| v.serial == file.id.volume && v.filesystem.eq_ignore_ascii_case("NTFS"))
    {
        return Err(error(VOLUME));
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct Plan(HashMap<FileId, Tree>);

impl Plan {
    pub(super) fn take(&mut self, source: Option<&LocatedFile>) -> Option<Tree> {
        self.0.remove(&source?.id)
    }
}

struct Entry {
    original: native::Metadata,
    created: OnceLock<FileId>,
    different_parent: bool,
}

pub(super) struct Tree {
    target: FileId,
    entries: HashMap<FileId, Entry>,
}

#[derive(Default)]
struct Budget {
    count: usize,
    bytes: u64,
}

impl Coordinator {
    // Test-only routing exercises the real Windows filesystem, staging,
    // recycle, restore and journal even on a machine with just one drive.
    pub(super) fn across(&self, source: &LocatedFile, target: &LocatedFile) -> bool {
        #[cfg(test)]
        if self.exercise_cross_move == Some(source.id) {
            return true;
        }
        source.id.volume != target.id.volume
    }

    pub(super) fn plan_moves(&self, request: &FileRequest, cancel: &Cancel) -> io::Result<Plan> {
        let mut plan = Plan::default();
        let intent = &request.captured;
        let target = &intent.target;
        if !matches!(request.command, FileCommand::Transfer(OperationKind::Move))
            || !intent.sources.iter().any(|s| self.across(s, target))
        {
            return Ok(plan);
        }
        check(cancel)?;
        if intent.sources.len() > DIRECTORY_OPERATION_LIMIT {
            return Err(error(LIMIT));
        }
        let _lease = self.target(target)?;
        fixed(target)?;
        let destination_access = native::parent_access(&target.path)?;
        let mut budget = Budget::default();
        for source in &intent.sources {
            self.sample(source)?;
            if !self.across(source, target) {
                continue;
            }
            fixed(source)?;
            let parent = source.path.parent().ok_or_else(|| error(VOLUME))?;
            let different_parent = native::parent_access(parent)? != destination_access;
            let mut tree = Tree {
                target: target.id,
                entries: HashMap::new(),
            };
            tree.collect(
                source,
                source.id.volume,
                different_parent,
                &mut budget,
                cancel,
                0,
            )?;
            if plan.0.insert(source.id, tree).is_some() {
                return Err(error(native::LINKS));
            }
        }
        self.require_space(&target.path, budget.bytes, budget.count)
            .map_err(|_| error(SPACE))?;
        Ok(plan)
    }
}

impl Tree {
    // Metadata only. Reject a sparse file before hashing its logical size.
    // Keep one directory lease per ancestor, not one handle per file.
    fn collect(
        &mut self,
        file: &LocatedFile,
        volume: u64,
        different_parent: bool,
        budget: &mut Budget,
        cancel: &Cancel,
        depth: usize,
    ) -> io::Result<()> {
        check(cancel)?;
        budget.count += 1;
        if budget.count > ENTRY_LIMIT || depth > 256 || file.path.to_str().is_none() {
            return Err(error(LIMIT));
        }
        if file.id.volume != volume {
            return Err(error(VOLUME));
        }
        let lease = streams::directory_lease(&file.path)?;
        let facts = source_snapshot::read(&lease)?;
        if facts.id != file.id {
            return Err(error(CHANGED));
        }
        let original = native::read(file)?;
        if self
            .entries
            .insert(
                file.id,
                Entry {
                    original,
                    different_parent,
                    created: OnceLock::new(),
                },
            )
            .is_some()
        {
            return Err(error(native::LINKS));
        }
        if facts.attributes & 0x10 == 0 {
            budget.bytes = budget
                .bytes
                .checked_add(facts.bytes)
                .ok_or_else(|| error(SPACE))?;
        }
        for (_, size) in streams::list(&lease)? {
            budget.bytes = budget.bytes.checked_add(size).ok_or_else(|| error(SPACE))?;
        }
        if facts.attributes & 0x10 != 0 {
            for child in fs::read_dir(&file.path)? {
                check(cancel)?;
                let child = platform::locate(&child?.path())?;
                self.collect(&child, volume, false, budget, cancel, depth + 1)?;
            }
        }
        Ok(())
    }

    fn entry(&self, stamp: &Stamp) -> io::Result<&Entry> {
        self.entries
            .get(&stamp.file.id)
            .ok_or_else(|| error(CHANGED))
    }

    pub(super) fn source(&self, stamps: &[Stamp], cancel: &Cancel) -> io::Result<()> {
        if stamps.len() != self.entries.len() {
            return Err(error(CHANGED));
        }
        for stamp in stamps {
            check(cancel)?;
            if native::read(&stamp.file)? != self.entry(stamp)?.original {
                return Err(error(CHANGED));
            }
        }
        Ok(())
    }

    pub(super) fn create(&self, stamp: &Stamp, path: &Path) -> io::Result<Option<File>> {
        let entry = self.entry(stamp)?;
        entry
            .original
            .create(&stamp.file, path, entry.different_parent)
    }

    pub(super) fn bind(&self, stamp: &Stamp, path: &Path, id: FileId) -> io::Result<()> {
        if id.volume != self.target.volume {
            return Err(error(STAGE));
        }
        let entry = self.entry(stamp)?;
        entry.created.set(id).map_err(|_| error(STAGE))?;
        entry.original.prepare_stage(
            &LocatedFile {
                path: path.to_owned(),
                id,
            },
            entry.different_parent,
        )
    }

    fn staged(&self, stamp: &Stamp, root: &Path) -> io::Result<LocatedFile> {
        let id = *self
            .entry(stamp)?
            .created
            .get()
            .ok_or_else(|| error(STAGE))?;
        Ok(LocatedFile {
            id,
            path: tree_path(root, &stamp.relative.path),
        })
    }

    pub(super) fn published(&self, root: &Stamp, file: &LocatedFile) -> io::Result<()> {
        let entry = self.entry(root)?;
        if entry.created.get() != Some(&file.id) {
            return Err(error(VERIFY));
        }
        entry.original.published(file, entry.different_parent)
    }

    pub(super) fn finish(&self, stamps: &[Stamp], stage: &Path, cancel: &Cancel) -> io::Result<()> {
        // Apply directory timestamps only after all children and streams exist.
        for stamp in stamps.iter().rev() {
            check(cancel)?;
            let entry = self.entry(stamp)?;
            entry
                .original
                .apply(&self.staged(stamp, stage)?, entry.different_parent)?;
        }
        Ok(())
    }

    pub(super) fn rollback_attributes(&self, stamps: &[Stamp], stage: &LocatedFile) {
        if platform::verify(stage).is_err() {
            return;
        }
        for stamp in stamps {
            if let Ok(entry) = self.entry(stamp)
                && entry.original.attributes & 1 != 0
                && let Ok(owned) = self.staged(stamp, &stage.path)
            {
                let _ = native::writable_stage(&owned);
            }
        }
    }

    pub(super) fn destination(
        &self,
        source: &[Stamp],
        copy: &[Stamp],
        cancel: &Cancel,
    ) -> io::Result<()> {
        if source.len() != copy.len() {
            return Err(error(VERIFY));
        }
        for (original, actual) in source.iter().zip(copy) {
            check(cancel)?;
            let entry = self.entry(original)?;
            if original.relative.path != actual.relative.path
                || entry.created.get() != Some(&actual.file.id)
                || !entry
                    .original
                    .matches_copy(native::read(&actual.file)?, entry.different_parent)
            {
                return Err(error(VERIFY));
            }
        }
        Ok(())
    }
}

// This field is absent from legacy journals. Never infer cross-volume Redo
// eligibility from a path pair or from a successful-looking history row.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Receipt {
    pub(super) source: FileId,
    pub(super) destination: FileId,
    source_meta: MetadataProof,
    destination_meta: MetadataProof,
}

// The Shell can replace inherited permissions while a file is inside
// $Recycle.Bin. Check content, identities and attributes there, then require
// the original access rights again after restore, before retiring the peer.
#[derive(Clone, Serialize, Deserialize)]
struct MetadataProof {
    attributes: [u8; 32],
    permissions: [u8; 32],
    // One bit per tree entry. Old receipts remain strict, with no repairs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    protected: Vec<u8>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    legacy: Vec<(usize, u64)>,
}

fn metadata_digest(stamps: &[Stamp], cancel: &Cancel) -> io::Result<MetadataProof> {
    project_metadata(stamps, cancel, |_, meta| Ok(meta))
}

fn project_metadata(
    stamps: &[Stamp],
    cancel: &Cancel,
    mut projection: impl FnMut(usize, native::Metadata) -> io::Result<native::Metadata>,
) -> io::Result<MetadataProof> {
    let mut sum = Sha256::new();
    let mut rights = Sha256::new();
    let mut protected = Vec::new();
    let mut legacy = Vec::new();
    for (index, stamp) in stamps.iter().enumerate() {
        check(cancel)?;
        let meta = projection(index, native::read(&stamp.file)?)?;
        sum.update(stamp.file.id.volume.to_le_bytes());
        sum.update(stamp.file.id.object.to_le_bytes());
        sum.update(meta.created.to_le_bytes());
        sum.update(meta.modified.to_le_bytes());
        sum.update(meta.attributes.to_le_bytes());
        rights.update(meta.access);
        let flag = meta.protected;
        if meta.legacy_explicit != 0 {
            legacy.push((index, meta.legacy_explicit));
            rights.update([2]);
            rights.update(meta.legacy_explicit.to_le_bytes());
        }
        if flag {
            protected.resize(index / 8 + 1, 0);
            protected[index / 8] |= 1 << (index % 8);
        }
        rights.update([flag as u8]);
    }
    Ok(MetadataProof {
        attributes: sum.finalize().into(),
        permissions: rights.finalize().into(),
        protected,
        legacy,
    })
}

impl Receipt {
    pub(super) fn capture(original: &[Stamp], copy: &[Stamp], cancel: &Cancel) -> io::Result<Self> {
        Ok(Self {
            source: original[0].file.id,
            destination: copy[0].file.id,
            source_meta: metadata_digest(original, cancel)?,
            destination_meta: metadata_digest(copy, cancel)?,
        })
    }

    pub(super) fn find(tx: &Transaction, id: FileId) -> Option<&Self> {
        tx.cross_moves
            .iter()
            .find(|r| r.source == id || r.destination == id)
    }

    pub(super) fn verify(&self, id: FileId, stamps: &[Stamp], cancel: &Cancel) -> io::Result<()> {
        self.check_metadata(id, stamps, false, cancel)
    }

    /// Only entered for the exact item just returned by the Shell. Neither
    /// preflight nor normal history validation is permitted to repair changes.
    pub(super) fn verify_restored(
        &self,
        tx: &Transaction,
        id: FileId,
        stamps: &[Stamp],
    ) -> io::Result<()> {
        let expected = if id == self.source {
            &self.source_meta
        } else if id == self.destination {
            &self.destination_meta
        } else {
            return Err(error(HISTORY));
        };
        if stamps.first().is_none_or(|s| s.file.id != id) {
            return Err(error(HISTORY));
        }
        let peer = if id == self.source {
            self.destination
        } else {
            self.source
        };
        let counterpart = tx.inverse.iter().find_map(|action| match action {
            Inverse::Remove { file, stamp } if file.id == peer => Some(stamp),
            _ => None,
        });
        let mut fixes = Vec::new();
        let mut legacy = expected.legacy.iter().copied().peekable();
        let projected = project_metadata(stamps, &Cancel::default(), |index, meta| {
            let protected = expected
                .protected
                .get(index / 8)
                .is_some_and(|byte| byte & (1 << (index % 8)) != 0);
            let mode = if let Some((_, mask)) = legacy.next_if(|(i, _)| *i == index) {
                if mask == meta.legacy_explicit {
                    return Ok(meta);
                }
                let other = counterpart
                    .and_then(|tree| tree.get(index))
                    .filter(|s| s.relative.path == stamps[index].relative.path)
                    .ok_or_else(|| error(HISTORY))?;
                native::RestoreLayout::Legacy(mask, &other.file)
            } else if protected && !meta.protected {
                native::RestoreLayout::Protected
            } else {
                return Ok(meta);
            };
            let projected = native::project_restore(&stamps[index].file, mode)?;
            if projected != meta {
                fixes.push((index, meta, projected, mode));
            }
            Ok(projected)
        })?;
        // Never accept a changed ACE, owner, group, timestamp, ID, or a
        // newly protected item. No ACL bytes are loaded from the journal.
        if projected.attributes != expected.attributes
            || projected.permissions != expected.permissions
        {
            return Err(error(HISTORY));
        }
        if fixes.is_empty() {
            return Ok(());
        }
        for (index, meta, projected, mode) in fixes {
            let file = &stamps[index].file;
            native::restore_layout(file, meta, projected, mode)?;
        }
        self.verify(id, stamps, &Cancel::default())
    }

    pub(super) fn check_metadata(
        &self,
        id: FileId,
        stamps: &[Stamp],
        in_bin: bool,
        cancel: &Cancel,
    ) -> io::Result<()> {
        let expected = if id == self.source {
            &self.source_meta
        } else if id == self.destination {
            &self.destination_meta
        } else {
            return Err(error(HISTORY));
        };
        let actual = metadata_digest(stamps, cancel)?;
        if stamps.first().is_none_or(|s| s.file.id != id)
            || actual.attributes != expected.attributes
            || (!in_bin && actual.permissions != expected.permissions)
        {
            return Err(error(HISTORY));
        }
        Ok(())
    }

    /// History restores one side before it recycles the other. In particular,
    /// a cancelled, resumed, or raced Undo must never consume the last copy.
    pub(super) fn guard_retirement(
        &self,
        tx: &Transaction,
        id: FileId,
        stamps: &[Stamp],
        cancel: &Cancel,
    ) -> io::Result<()> {
        let other = if self.source == id {
            self.destination
        } else {
            self.source
        };
        let Some((file, stamp)) = tx.completed.iter().find_map(|action| match action {
            Inverse::Remove { file, stamp } if file.id == other => Some((file, stamp)),
            _ => None,
        }) else {
            return Err(error(HISTORY));
        };
        if !verify_receipt(file, stamp, cancel, None)? || !same_tree(stamps, stamp, false) {
            return Err(error(HISTORY));
        }
        self.verify(file.id, stamp, cancel)?;
        self.verify(id, stamps, cancel)?;
        check(cancel)
    }
}
