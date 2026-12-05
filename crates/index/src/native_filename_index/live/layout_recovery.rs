//! Reconcile a compatible store when the NTFS change journal has a gap.
use super::{
    layout_baseline::{self, Build, Visit},
    *,
};
use fm_platform_windows::ntfs::{Reader, Volume};

const DIRECTORY_WORKING_BYTES: usize = 64 * 1024 * 1024;
// SQLite node IDs are positive i64s. Keep the mark in the spare bit so an
// unchanged volume needs no temporary SQLite rows and no extra ID index.
const SEEN: u64 = 1 << 63;

struct StoredName {
    parent: u64,
    id: u64,
    offset: u32,
    length: u32,
    hash: i32,
    attributes: u32,
}

pub(super) struct Catalog {
    rows: Vec<StoredName>,
    names: Vec<u8>,
}

impl Catalog {
    fn load(db: &Connection, shared: &Shared, mut budget: usize) -> Result<Self> {
        let mut catalog = Self {
            rows: Vec::new(),
            names: Vec::new(),
        };
        {
            let _reads = io_budget::catalog_read_scope();
            let mut query = db.prepare(
                "SELECT id, parent, name_hash, attributes, name
                 FROM nodes NOT INDEXED WHERE id > ?1 ORDER BY id",
            )?;
            let mut rows = query.query([ROOT_ID])?;
            while let Some(row) = rows.next()? {
                if catalog.rows.len().is_multiple_of(4096) {
                    shared.checkpoint()?;
                }
                let name = row.get_ref(4)?.as_blob()?;
                baseline::reserve(&mut catalog.rows, 1, &mut budget)?;
                baseline::reserve(&mut catalog.names, name.len(), &mut budget)?;
                catalog.rows.push(StoredName {
                    parent: row.get(1)?,
                    id: row.get(0)?,
                    offset: u32::try_from(catalog.names.len())?,
                    length: u32::try_from(name.len())?,
                    hash: row.get(2)?,
                    attributes: row.get(3)?,
                });
                catalog.names.extend_from_slice(name);
            }
        }
        catalog
            .rows
            .sort_unstable_by_key(|row| (row.parent, row.hash));
        shared.checkpoint()?;
        Ok(catalog)
    }

    fn bytes(&self) -> usize {
        self.rows.capacity() * size_of::<StoredName>() + self.names.capacity()
    }

    pub(super) fn observe(&mut self, parent: u64, name: &[u8]) -> Result<Option<Child>> {
        let wanted = (parent, name_hash(name));
        let first = self
            .rows
            .partition_point(|row| (row.parent, row.hash) < wanted);
        for row in self.rows[first..]
            .iter_mut()
            .take_while(|row| (row.parent, row.hash) == wanted)
        {
            let from = row.offset as usize;
            if &self.names[from..from + row.length as usize] == name {
                if row.id & SEEN != 0 {
                    return Err("Duplicate path during NTFS layout recovery".into());
                }
                let child = Child {
                    id: row.id,
                    attributes: row.attributes,
                };
                row.id |= SEEN;
                return Ok(Some(child));
            }
        }
        Ok(None)
    }

    fn stage_missing(self, db: &Connection, shared: &Shared) -> Result<()> {
        let mut stage = db.prepare("INSERT INTO live_prune VALUES (?1)")?;
        for (index, row) in self.rows.into_iter().enumerate() {
            if index.is_multiple_of(4096) {
                shared.checkpoint()?;
            }
            if row.id & SEEN == 0 {
                stage.execute([row.id])?;
            }
        }
        Ok(())
    }
}

pub(super) fn try_recover(
    db: &Connection,
    scope: &Scope,
    root: FileId,
    shared: &Shared,
    previous_volume: &Cursor,
    progress: Option<&mut ScanProgress<'_>>,
) -> Result<Option<Build>> {
    let volume = &previous_volume.volume;
    if volume.serial != root.volume {
        return Ok(None);
    }
    if let Ok(reader) = Reader::open(&scope.root.root) {
        if &reader.volume != volume {
            return Ok(None);
        }
        let mut read = |directories, visit: Visit<'_>| -> Result<()> {
            Ok(reader.file_layout(
                |attributes| physical_directory(attributes) == directories,
                || layout_baseline::cancel(shared),
                |entry| visit(entry).map_err(io::Error::other),
            )?)
        };
        return recover(db, scope, root, shared, volume, progress, Some(&mut read));
    }
    // Standard accounts can still compare exactly once against the stored
    // names without a child-index lookup or a temporary write for every entry.
    recover(db, scope, root, shared, volume, progress, None)
}

fn recover(
    db: &Connection,
    scope: &Scope,
    root: FileId,
    shared: &Shared,
    volume: &Volume,
    mut progress: Option<&mut ScanProgress<'_>>,
    read_layout: Option<&mut dyn FnMut(bool, Visit<'_>) -> Result<()>>,
) -> Result<Option<Build>> {
    if let Some(progress) = &progress {
        let check = if read_layout.is_some() {
            LiveCheck::VolumeLayout
        } else {
            LiveCheck::JournalGap
        };
        journal::mark_check(shared, progress.index, check);
    }
    let recovered = atomically(db, || {
        let budget = baseline::memory_budget().saturating_sub(DIRECTORY_WORKING_BYTES);
        let catalog = Catalog::load(db, shared, budget)?;
        let directory_budget = budget.saturating_sub(catalog.bytes());
        // The store read is independent of the current filesystem. Starting
        // here reduces the USN history that must survive the actual scan.
        let start = journal::initial_cursor(scope)
            .filter(|start| &start.volume == volume)
            .ok_or("NTFS change journal unavailable during layout recovery")?;
        let mut writer = Writer::new(db, false)?;
        writer.recovery_catalog = Some(catalog);
        let scanned = if let Some(read) = read_layout {
            apply_layout(
                &mut writer,
                scope,
                root,
                shared,
                directory_budget,
                progress.as_deref_mut(),
                read,
            )?
        } else {
            writer
                .walk(
                    scope,
                    shared,
                    ROOT_ID,
                    &scope.root.root,
                    true,
                    &BTreeSet::new(),
                    progress.as_deref_mut(),
                    None,
                )?
                .0
        };
        if writer.incomplete {
            return Err("Could not read the complete filename tree during index recovery".into());
        }
        if let Some(progress) = &progress {
            progress.publish(LivePhase::Finalizing, scanned);
        }
        let catalog = writer
            .recovery_catalog
            .take()
            .expect("active index recovery");
        catalog.stage_missing(db, shared)?;
        writer.remove_pruned(shared)?;
        let (cursor, repaired) = writer.replay_recovery(scope, shared, root.volume, start)?;
        writer.postings.finish()?;
        Ok(Build {
            entries: writer.node_delta,
            changed: writer.changed,
            skipped: scanned.saturating_add(repaired),
            cursor,
        })
    })?;
    if recovered.is_none() {
        shared.checkpoint()?;
        if let Some(progress) = &mut progress {
            progress.visited = 0;
            journal::mark_check(shared, progress.index, LiveCheck::Full);
            progress.publish(LivePhase::Enumerating, 0);
        }
    }
    Ok(recovered)
}

fn apply_layout(
    writer: &mut Writer<'_>,
    scope: &Scope,
    root: FileId,
    shared: &Shared,
    directory_budget: usize,
    mut progress: Option<&mut ScanProgress<'_>>,
    read_layout: impl FnMut(bool, Visit<'_>) -> Result<()>,
) -> Result<u64> {
    layout_baseline::write_names(
        scope,
        root,
        shared,
        directory_budget,
        |parent, name, attributes, _| {
            shared.checkpoint()?;
            Ok(writer.observe(parent, name, attributes, shared, None)?.0)
        },
        |skipped| {
            if let Some(progress) = &mut progress {
                progress.visit(skipped);
            }
        },
        read_layout,
    )
}

fn atomically<T>(db: &Connection, recover: impl FnOnce() -> Result<T>) -> Result<Option<T>> {
    db.execute_batch("SAVEPOINT layout_recovery")?;
    match recover() {
        Ok(value) => {
            db.execute_batch("RELEASE layout_recovery")?;
            Ok(Some(value))
        }
        Err(_) => {
            db.execute_batch("ROLLBACK TO layout_recovery; RELEASE layout_recovery")?;
            Ok(None)
        }
    }
}

#[cfg(test)]
#[path = "layout_recovery_tests.rs"]
mod tests;
