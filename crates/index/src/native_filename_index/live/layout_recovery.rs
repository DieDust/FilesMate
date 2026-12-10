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
            packed::for_each_live_node(
                db,
                || shared.checkpoint(),
                |id, parent, name, attributes| {
                    if id <= ROOT_ID {
                        return Ok(());
                    }
                    if catalog.rows.len().is_multiple_of(4096) {
                        shared.checkpoint()?;
                    }
                    baseline::reserve(&mut catalog.rows, 1, &mut budget)?;
                    baseline::reserve(&mut catalog.names, name.len(), &mut budget)?;
                    catalog.rows.push(StoredName {
                        parent,
                        id,
                        offset: u32::try_from(catalog.names.len())?,
                        length: u32::try_from(name.len())?,
                        hash: name_hash(name),
                        attributes,
                    });
                    catalog.names.extend_from_slice(name);
                    Ok(())
                },
            )?;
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

    fn missing_ids(self, shared: &Shared) -> Result<Vec<u64>> {
        let mut missing = Vec::new();
        for (index, row) in self.rows.into_iter().enumerate() {
            if index.is_multiple_of(4096) {
                shared.checkpoint()?;
            }
            if row.id & SEEN == 0 {
                missing.push(row.id);
            }
        }
        Ok(missing)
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
        if let Some(progress) = &progress {
            journal::mark_check(shared, progress.index, LiveCheck::VolumeLayout);
        }
        return recover(db, scope, root, shared, volume, progress, Some(&mut read));
    }
    // Standard accounts can still compare exactly once against the stored
    // names without a child-index lookup or a temporary write for every entry.
    if let Some(progress) = &progress {
        journal::mark_check(shared, progress.index, LiveCheck::JournalGap);
    }
    recover(db, scope, root, shared, volume, progress, None)
}

pub(super) fn try_rebuild(
    db: &Connection,
    scope: &Scope,
    root: FileId,
    shared: &Shared,
    reader: &mut LayoutReader,
    mut progress: Option<&mut ScanProgress<'_>>,
) -> Result<Option<Build>> {
    if let Some(progress) = &progress { progress.build_method(LiveBuildMethod::NtfsVolume); }
    let _fast_build = io_budget::suspend_rate_limit();
    let volume = reader.volume.clone();
    let mut read = |directories, visit: Visit<'_>| -> Result<()> {
        Ok(reader.scan(directories, || layout_baseline::cancel(shared), |entry| {
            io_budget::read(96 + entry.name.encode_wide().count() * 2);
            visit(entry).map_err(io::Error::other)
        })?)
    };
    let result = recover(db, scope, root, shared, &volume, progress.as_deref_mut(), Some(&mut read))?;
    if result.is_none() && let Some(progress) = &progress {
        progress.build_method(LiveBuildMethod::Directories);
    }
    Ok(result)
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
        let missing = catalog.missing_ids(shared)?;
        writer.remove_missing_ids(missing, shared)?;
        let (cursor, repaired) = writer.replay_recovery(scope, shared, root.volume, start)?;
        Ok(Build {
            entries: writer.node_delta,
            changed: writer.changed,
            skipped: scanned.saturating_add(repaired),
            cursor,
            pending_rescan_dirs: Vec::new(),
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
