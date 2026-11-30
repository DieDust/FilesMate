use super::{
    Checkpoint, Node, NodeWriter, Result, Snapshot, SnapshotInfo, Source, State, create,
    delete_node, finish_postings, name_bytes, open, state, write_state,
};
use crate::ntfs_backend::{Continuity, Cursor, continuity};
use fm_contracts::LocatedFile;
use fm_platform_windows::ntfs::{Batch, Journal, Reader, Record, Volume};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior};
use serde::Serialize;
use std::path::Path;

const CREATED: u32 = 0x100;
const DELETED: u32 = 0x200;
const OLD_NAME: u32 = 0x1000;
const NEW_NAME: u32 = 0x2000;
const HARD_LINK_CHANGED: u32 = 0x10000;
const REPARSE_CHANGED: u32 = 0x100000;

trait VolumeRecords {
    fn journal(&self) -> Result<Journal>;
    fn enumerate(&self, next: u64) -> Result<Option<Batch>>;
    fn changes(&self, from: Checkpoint) -> Result<Batch>;
}

impl VolumeRecords for Reader {
    fn journal(&self) -> Result<Journal> {
        Ok(Reader::journal(self)?)
    }
    fn enumerate(&self, next: u64) -> Result<Option<Batch>> {
        Ok(Reader::enumerate(self, next, i64::MAX)?)
    }
    fn changes(&self, from: Checkpoint) -> Result<Batch> {
        Ok(Reader::changes(self, from.next_usn, from.journal_id)?)
    }
}

pub fn build_volume(root: &Path, store: &Path) -> Result<SnapshotInfo> {
    let (reader, root) = open_volume(root)?;
    // Check read authority and journal availability before creating the destination.
    reader.journal()?;
    let mut db = create(store)?;
    let storage = fm_platform_windows::locate(store)?;
    let mut state = State {
        root: root.path.clone(),
        root_id: root.id.object,
        source: Source::Volume {
            volume: reader.volume.clone(),
            storage: storage.id,
        },
        checkpoint: None,
        revision: 0,
        indexed_entries: None,
    };
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    rebuild(&tx, &mut state, &reader)?;
    fm_platform_windows::verify(&root)?;
    fm_platform_windows::verify(&storage)?;
    tx.commit()?;
    Snapshot::open(store)?.info()
}

pub struct FollowVolume {
    db: Connection,
    reader: Reader,
    root: LocatedFile,
    storage: LocatedFile,
    observed: Option<Checkpoint>,
}

impl FollowVolume {
    pub fn open(store: &Path) -> Result<Self> {
        let (db, _) = open(store, true)?;
        let saved = state(&db)?;
        let Source::Volume { volume, storage } = saved.source else {
            return Err("A directory or corpus snapshot has no NTFS journal cursor".into());
        };
        let (reader, root) = open_volume(&saved.root)?;
        let store = fm_platform_windows::locate(store)?;
        if !same_volume(&volume, &reader.volume)
            || saved.root_id != root.id.object
            || storage != store.id
        {
            return Err("The volume, root or index storage identity has changed".into());
        }
        Ok(Self {
            db,
            reader,
            root,
            storage: store,
            observed: None,
        })
    }

    pub fn sync(&mut self) -> Result<SyncReport> {
        let current = fm_platform_windows::ntfs::volume(&self.root.path)?;
        if !same_volume(&self.reader.volume, &current) {
            return Err("The mounted volume has changed".into());
        }
        fm_platform_windows::verify(&self.root)?;
        fm_platform_windows::verify(&self.storage)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (report, observed) = advance(&tx, &self.reader, self.observed)?;
        fm_platform_windows::verify(&self.root)?;
        fm_platform_windows::verify(&self.storage)?;
        tx.commit()?;
        self.observed = Some(observed);
        Ok(report)
    }
}

#[derive(Debug, Serialize)]
pub struct SyncReport {
    pub records: usize,
    pub changed: usize,
    pub rebuilt: bool,
    pub persisted_usn: i64,
}

fn open_volume(root: &Path) -> Result<(Reader, LocatedFile)> {
    let root = root.canonicalize()?;
    let reader = Reader::open(&root)?;
    if root != reader.volume.mount.canonicalize()? {
        return Err("Volume indexing requires the root of an NTFS mount point".into());
    }
    let root = fm_platform_windows::locate(&root)?;
    if root.id.volume != reader.volume.serial {
        return Err("NTFS reader and root identity differ".into());
    }
    Ok((reader, root))
}

fn same_volume(a: &Volume, b: &Volume) -> bool {
    a.guid == b.guid && a.serial == b.serial && a.filesystem == b.filesystem
}

fn valid_cursor(state: &State, cursor: Checkpoint, journal: &Journal) -> bool {
    let Source::Volume { volume, .. } = &state.source else {
        return false;
    };
    let saved = Cursor {
        volume: volume.clone(),
        journal_id: cursor.journal_id,
        next_usn: cursor.next_usn,
    };
    journal.id != 0
        && journal.first >= 0
        && journal.lowest_valid >= 0
        && continuity(&saved, volume, journal) == Continuity::Continue
}

fn ignored(state: &State, record: &Record) -> bool {
    if record.file == state.root_id {
        return true;
    }
    matches!(&state.source, Source::Volume { volume, storage }
        if storage.volume == volume.serial && (record.file == storage.object || record.parent == storage.object))
}

fn node(record: Record) -> Node {
    Node {
        id: record.file,
        parent: record.parent,
        name: record.name,
        attributes: record.attributes,
    }
}

fn rebuild(db: &Connection, state: &mut State, reader: &impl VolumeRecords) -> Result<Checkpoint> {
    let journal = reader.journal()?;
    let start = Checkpoint {
        journal_id: journal.id,
        next_usn: journal.next,
    };
    if !valid_cursor(state, start, &journal) {
        return Err("Invalid NTFS journal at the start of enumeration".into());
    }
    db.execute_batch(
        "DROP TRIGGER IF EXISTS posting_inserted;
                      DROP TRIGGER IF EXISTS posting_deleted;
                      DELETE FROM postings; DELETE FROM gram_counts; DELETE FROM nodes;",
    )?;
    let mut writer = NodeWriter::new(db)?;
    let mut next = 0;
    while let Some(batch) = reader.enumerate(next)? {
        if batch.records.is_empty() {
            break;
        }
        if batch.next <= next {
            return Err("MFT enumeration did not advance".into());
        }
        next = batch.next;
        for record in batch.records {
            if !ignored(state, &record) {
                writer.insert(&node(record))?;
            }
        }
    }
    drop(writer);
    finish_postings(db)?;
    let (cursor, _, _) = replay(db, state, reader, start, &reader.journal()?)?;
    state.checkpoint = Some(cursor);
    state.revision = state
        .revision
        .checked_add(1)
        .ok_or("Filename index revision exhausted")?;
    write_state(db, state)?;
    Ok(cursor)
}

fn advance(
    db: &Connection,
    reader: &impl VolumeRecords,
    observed: Option<Checkpoint>,
) -> Result<(SyncReport, Checkpoint)> {
    let mut state = state(db)?;
    let saved = state
        .checkpoint
        .ok_or("The volume snapshot has no committed journal cursor")?;
    let journal = reader.journal()?;
    let from = observed
        .filter(|cursor| cursor.journal_id == saved.journal_id && cursor.next_usn >= saved.next_usn)
        .unwrap_or(saved);
    if !valid_cursor(&state, from, &journal) {
        if !valid_cursor(&state, saved, &journal) {
            let cursor = rebuild(db, &mut state, reader)?;
            return Ok((
                SyncReport {
                    records: 0,
                    changed: 0,
                    rebuilt: true,
                    persisted_usn: cursor.next_usn,
                },
                cursor,
            ));
        }
        return Err("An in-memory NTFS journal cursor moved past the current journal".into());
    }
    let (cursor, records, changed) = replay(db, &state, reader, from, &journal)?;
    // Avoid a write-driven polling loop on a volume that also stores its index.
    // Ignored records can safely be replayed after restarting from the last commit.
    let persisted = if changed != 0 || cursor.next_usn - saved.next_usn >= 512 * 1024 {
        state.checkpoint = Some(cursor);
        if changed != 0 {
            state.revision = state
                .revision
                .checked_add(1)
                .ok_or("Filename index revision exhausted")?;
        }
        write_state(db, &state)?;
        cursor
    } else {
        saved
    };
    Ok((
        SyncReport {
            records,
            changed,
            rebuilt: false,
            persisted_usn: persisted.next_usn,
        },
        cursor,
    ))
}

fn replay(
    db: &Connection,
    state: &State,
    reader: &impl VolumeRecords,
    start: Checkpoint,
    fence: &Journal,
) -> Result<(Checkpoint, usize, usize)> {
    if !valid_cursor(state, start, fence) {
        return Err("NTFS journal changed during the index transaction".into());
    }
    let mut cursor = start;
    let mut records = 0;
    let mut changed = 0;
    while cursor.next_usn < fence.next {
        let batch = reader.changes(cursor)?;
        let next = i64::try_from(batch.next)?;
        if next <= cursor.next_usn {
            return Err("NTFS journal did not advance".into());
        }
        let mut previous = cursor.next_usn;
        for record in batch.records {
            if record.usn < previous || record.usn >= next {
                return Err("Invalid NTFS journal record range".into());
            }
            previous = record.usn;
            records += 1;
            if !ignored(state, &record) {
                changed += usize::from(apply(db, record)?);
            }
        }
        cursor.next_usn = next;
    }
    if !valid_cursor(state, cursor, &reader.journal()?) {
        return Err("NTFS journal changed before the index could commit".into());
    }
    Ok((cursor, records, changed))
}

fn apply(db: &Connection, record: Record) -> Result<bool> {
    if record.reason & HARD_LINK_CHANGED != 0 {
        return Err("Hard-link topology changes require alias reconciliation".into());
    }
    if record.reason & (CREATED | DELETED | OLD_NAME | NEW_NAME | REPARSE_CHANGED) == 0 {
        return Ok(false);
    }
    let reason = record.reason;
    let entry = node(record);
    let raw = name_bytes(&entry.name)?;
    let old = db
        .query_row(
            "SELECT parent, name, folded, attributes FROM nodes WHERE id = ?1",
            [entry.id as i64],
            |row| {
                Ok((
                    row.get::<_, i64>(0)? as u64,
                    row.get::<_, Vec<u8>>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, u32>(3)?,
                ))
            },
        )
        .optional()?;
    let same_location = old
        .as_ref()
        .is_some_and(|(parent, name, _, _)| *parent == entry.parent && *name == raw);
    let remove = reason & DELETED != 0 || (reason & OLD_NAME != 0 && reason & NEW_NAME == 0);
    if remove {
        if let Some((_, _, folded, _)) = old.filter(|_| same_location) {
            delete_node(db, entry.id, &folded)?;
            return Ok(true);
        }
        return Ok(false);
    }
    if same_location {
        if old
            .as_ref()
            .is_some_and(|(_, _, _, attrs)| *attrs == entry.attributes)
        {
            return Ok(false);
        }
        db.execute(
            "UPDATE nodes SET attributes = ?1 WHERE id = ?2",
            rusqlite::params![entry.attributes, entry.id as i64],
        )?;
        return Ok(true);
    }
    if reason & (CREATED | NEW_NAME) == 0 {
        return Ok(false);
    }
    if let Some((_, _, folded, _)) = old {
        delete_node(db, entry.id, &folded)?;
    }
    NodeWriter::new(db)?.insert(&entry)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_contracts::FileId;
    use std::path::PathBuf;

    struct SimulatedVolume {
        journal: Journal,
        files: Vec<Record>,
        events: Vec<Record>,
    }

    impl VolumeRecords for SimulatedVolume {
        fn journal(&self) -> Result<Journal> {
            Ok(self.journal.clone())
        }
        fn enumerate(&self, next: u64) -> Result<Option<Batch>> {
            Ok((next == 0).then(|| Batch {
                next: 100,
                records: self.files.clone(),
            }))
        }
        fn changes(&self, from: Checkpoint) -> Result<Batch> {
            assert_eq!(from.journal_id, self.journal.id);
            Ok(Batch {
                next: self.journal.next as u64,
                records: self
                    .events
                    .iter()
                    .filter(|event| event.usn >= from.next_usn)
                    .cloned()
                    .collect(),
            })
        }
    }

    fn record(file: u64, parent: u64, name: &str, usn: i64, reason: u32) -> Record {
        Record {
            file,
            parent,
            name: name.into(),
            usn,
            reason,
            timestamp: 0,
            attributes: 0,
        }
    }

    fn initial() -> Connection {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("schema.sql")).unwrap();
        let tx = db.transaction().unwrap();
        let mut state = State {
            root: r"X:\".into(),
            root_id: 1,
            source: Source::Volume {
                volume: Volume {
                    mount: r"X:\".into(),
                    guid: "fixture".into(),
                    serial: 2,
                    filesystem: "NTFS".into(),
                },
                storage: FileId {
                    volume: 2,
                    object: 90,
                },
            },
            checkpoint: None,
            revision: 0,
            indexed_entries: None,
        };
        rebuild(
            &tx,
            &mut state,
            &SimulatedVolume {
                journal: Journal {
                    id: 7,
                    first: 0,
                    lowest_valid: 0,
                    next: 100,
                },
                files: vec![
                    record(3, 1, "report.txt", 0, 0),
                    record(91, 90, "filenames.sqlite", 0, 0),
                ],
                events: vec![],
            },
        )
        .unwrap();
        tx.commit().unwrap();
        db
    }

    #[test]
    fn committed_create_rename_and_delete_update_postings_and_resume_cursor() {
        let mut db = initial();
        let tx = db.transaction().unwrap();
        let (report, _) = advance(
            &tx,
            &SimulatedVolume {
                journal: Journal {
                    id: 7,
                    first: 0,
                    lowest_valid: 0,
                    next: 200,
                },
                files: vec![],
                events: vec![
                    record(3, 1, "report.txt", 101, OLD_NAME),
                    record(3, 1, "renamed.txt", 102, NEW_NAME),
                    record(4, 1, "new.pdf", 103, CREATED),
                    record(4, 1, "new.pdf", 104, DELETED),
                    record(91, 90, "filenames.sqlite-wal", 105, CREATED),
                ],
            },
            None,
        )
        .unwrap();
        assert_eq!(report.changed, 4);
        tx.commit().unwrap();
        assert_eq!(state(&db).unwrap().checkpoint.unwrap().next_usn, 200);
        assert_eq!(state(&db).unwrap().revision, 2);
        let indexed: (i64, String) = db
            .query_row("SELECT count(*), min(folded) FROM nodes", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .unwrap();
        assert_eq!(indexed, (1, "renamed.txt".into()));
        let counts: i64 = db
            .query_row("SELECT count(*) FROM postings", [], |row| row.get(0))
            .unwrap();
        assert_eq!(
            counts as usize,
            super::super::packed_keys("renamed.txt", 2).len()
        );
    }

    #[test]
    fn unusable_journal_rebuilds_and_failed_mutation_preserves_the_last_commit() {
        let mut db = initial();
        let tx = db.transaction().unwrap();
        assert!(
            advance(
                &tx,
                &SimulatedVolume {
                    journal: Journal {
                        id: 7,
                        first: 0,
                        lowest_valid: 0,
                        next: 120
                    },
                    files: vec![],
                    events: vec![
                        record(6, 1, "temporary.txt", 105, CREATED),
                        record(7, 1, "alias", 106, HARD_LINK_CHANGED)
                    ],
                },
                None
            )
            .is_err()
        );
        drop(tx);
        let before: String = db
            .query_row("SELECT folded FROM nodes", [], |row| row.get(0))
            .unwrap();
        assert_eq!(before, "report.txt");
        assert_eq!(state(&db).unwrap().checkpoint.unwrap().next_usn, 100);
        let tx = db.transaction().unwrap();
        let (report, _) = advance(
            &tx,
            &SimulatedVolume {
                journal: Journal {
                    id: 8,
                    first: 300,
                    lowest_valid: 300,
                    next: 350,
                },
                files: vec![record(6, 1, "replacement.txt", 301, 0)],
                events: vec![],
            },
            None,
        )
        .unwrap();
        assert!(report.rebuilt);
        tx.commit().unwrap();
        assert_eq!(
            state(&db).unwrap().checkpoint.unwrap(),
            Checkpoint {
                journal_id: 8,
                next_usn: 350
            }
        );
        let after: String = db
            .query_row("SELECT folded FROM nodes", [], |row| row.get(0))
            .unwrap();
        assert_eq!(after, "replacement.txt");
    }
}
