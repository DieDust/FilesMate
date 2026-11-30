//! Filename postings with an independently writable range of node IDs per row.
use super::{LIVE_GRAM_BYTES, Result, packed_windows};
use rusqlite::{Connection, OptionalExtension, Statement, params};
use std::io;

pub(super) mod delta;

pub(super) const BLOCK_SIZE: u64 = 4096;
const BITMAP_BYTES: usize = BLOCK_SIZE as usize / 8;
const BUILD_PAIRS: usize = 128 * 1024;
const UPDATE_CHANGES: usize = 16 * 1024;
const GRAM_VALUES: usize = 1 << u16::BITS;
const SEEN_WORDS: usize = GRAM_VALUES / u64::BITS as usize;
const OFFSET_BITS: u32 = BLOCK_SIZE.trailing_zeros();
const OFFSET_MASK: u32 = (BLOCK_SIZE - 1) as u32;
const _: () = assert!(LIVE_GRAM_BYTES == 2 && BLOCK_SIZE.is_power_of_two());

// A short payload contains positive varint gaps. The first gap starts at
// offset -1. A payload exactly as wide as the bitmap uses little-endian bits.
pub(super) fn decode(bytes: &[u8]) -> Result<Vec<u16>> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "Invalid filename posting block");
    if bytes.is_empty() || bytes.len() > BITMAP_BYTES {
        return Err(invalid().into());
    }
    let mut offsets = Vec::new();
    if bytes.len() == BITMAP_BYTES {
        for (byte_offset, &byte) in bytes.iter().enumerate() {
            let mut bits = byte;
            while bits != 0 {
                offsets.push((byte_offset * 8 + bits.trailing_zeros() as usize) as u16);
                bits &= bits - 1;
            }
        }
    } else {
        let mut bytes = bytes.iter().copied();
        let mut seen = 0;
        while let Some(low) = bytes.next() {
            let mut gap = usize::from(low & 0x7f);
            if low & 0x80 != 0 {
                let high = bytes
                    .next()
                    .filter(|n| (1..128).contains(n))
                    .ok_or_else(invalid)?;
                gap += usize::from(high) << 7;
            }
            seen += gap;
            if gap == 0 || seen > BLOCK_SIZE as usize {
                return Err(invalid().into());
            }
            offsets.push((seen - 1) as u16);
        }
    }
    if offsets.is_empty() {
        return Err(invalid().into());
    }
    Ok(offsets)
}

fn encode_into(offsets: &[u16], bytes: &mut Vec<u8>) {
    debug_assert!(!offsets.is_empty() && offsets.windows(2).all(|pair| pair[0] < pair[1]));
    bytes.clear();
    if offsets.len() < BITMAP_BYTES {
        let mut previous = 0;
        for &offset in offsets {
            let next = offset + 1;
            let gap = next - previous;
            if gap >= 128 {
                bytes.push(gap as u8 | 0x80);
                bytes.push((gap >> 7) as u8);
            } else {
                bytes.push(gap as u8);
            }
            previous = next;
        }
        if bytes.len() < BITMAP_BYTES {
            return;
        }
        bytes.clear();
    }
    bytes.resize(BITMAP_BYTES, 0);
    for &offset in offsets {
        bytes[usize::from(offset / 8)] |= 1 << (offset % 8);
    }
}

pub(super) struct Writer<'db> {
    db: &'db Connection,
    mode: Mode<'db>,
}

enum Mode<'db> {
    Build(Build<'db>),
    Update(Vec<Change>),
    Deferred { recorder: delta::Recorder<'db>, overflow: Vec<Change> },
}

impl<'db> Writer<'db> {
    pub(super) fn for_live_store(db: &'db Connection, fresh: bool) -> Result<Self> {
        if fresh {
            return Self::new(db, true);
        }
        Ok(Self { db, mode: Mode::Deferred {
            recorder: delta::Recorder::new(db)?,
            overflow: Vec::new(),
        } })
    }

    pub(super) fn new(db: &'db Connection, fresh: bool) -> Result<Self> {
        Ok(Self {
            db,
            mode: if fresh {
                Mode::Build(Build::new(db)?)
            } else {
                Mode::Update(Vec::new())
            },
        })
    }

    pub(super) fn add(&mut self, id: u64, folded: &str) -> Result<()> {
        match &mut self.mode {
            Mode::Build(build) => build.add(id, folded),
            Mode::Update(pending) => enqueue(self.db, pending, id, folded, true),
            Mode::Deferred { recorder, overflow } => {
                if !recorder.add(id, folded)? {
                    enqueue(self.db, overflow, id, folded, true)?;
                }
                Ok(())
            }
        }
    }

    pub(super) fn remove(&mut self, id: u64, folded: &str) -> Result<()> {
        match &mut self.mode {
            Mode::Build(_) => Err("Cannot remove postings from the first enumeration".into()),
            Mode::Update(pending) => enqueue(self.db, pending, id, folded, false),
            Mode::Deferred { recorder, overflow } => {
                if !recorder.remove(id, folded)? {
                    enqueue(self.db, overflow, id, folded, false)?;
                }
                Ok(())
            }
        }
    }

    pub(super) fn finish(&mut self) -> Result<()> {
        match &mut self.mode {
            Mode::Build(build) => {
                build.flush()?;
                finish_build(self.db, &build.counts)
            }
            Mode::Update(pending) => flush_updates(self.db, pending),
            Mode::Deferred { overflow, .. } => flush_updates(self.db, overflow),
        }
    }
}

// Encode near the source. Only one node ID range is being assembled and its
// pair buffer is capped. Even when it fills, the staging sort still sees one
// compact row per gram and ID range rather than every occurrence.
struct Build<'db> {
    bucket: u64,
    spilled: bool,
    pairs: Vec<u32>,
    counts: Box<[u64]>,
    block_ends: Box<[u32]>,
    active_grams: Vec<u16>,
    grouped_offsets: Vec<u16>,
    grams: Vec<u16>,
    seen: [u64; SEEN_WORDS],
    read: Statement<'db>,
    write: Statement<'db>,
}

impl<'db> Build<'db> {
    fn new(db: &'db Connection) -> Result<Self> {
        db.execute_batch(
            "CREATE TEMP TABLE live_gram_stage (
                bucket INTEGER NOT NULL, gram INTEGER NOT NULL, ids BLOB NOT NULL,
                PRIMARY KEY (bucket, gram)
            ) WITHOUT ROWID, STRICT;",
        )?;
        Ok(Self {
            bucket: 0,
            spilled: false,
            pairs: Vec::new(),
            counts: vec![0; GRAM_VALUES].into_boxed_slice(),
            block_ends: vec![0; GRAM_VALUES].into_boxed_slice(),
            active_grams: Vec::new(),
            grouped_offsets: Vec::new(),
            grams: Vec::new(),
            seen: [0; SEEN_WORDS],
            read: db.prepare("SELECT ids FROM live_gram_stage WHERE bucket=?1 AND gram=?2")?,
            write: db.prepare(
                "INSERT INTO live_gram_stage VALUES (?1, ?2, ?3)
                 ON CONFLICT (bucket, gram) DO UPDATE SET ids=excluded.ids",
            )?,
        })
    }

    fn add(&mut self, id: u64, folded: &str) -> Result<()> {
        let bucket = id / BLOCK_SIZE;
        if bucket != self.bucket {
            self.flush()?;
            self.bucket = bucket;
            self.spilled = false;
        }
        let offset = (id % BLOCK_SIZE) as u32;
        self.grams.clear();
        // Record each raw UTF-8 byte pair once per name.
        for window in folded.as_bytes().windows(2) {
            let gram = u16::from_be_bytes([window[0], window[1]]);
            let word = &mut self.seen[usize::from(gram / 64)];
            let bit = 1_u64 << (gram % 64);
            if *word & bit == 0 {
                *word |= bit;
                self.grams.push(gram);
            }
        }
        for index in 0..self.grams.len() {
            if self.pairs.len() == BUILD_PAIRS {
                self.flush()?;
            }
            let gram = self.grams[index];
            self.seen[usize::from(gram / 64)] &= !(1_u64 << (gram % 64));
            self.counts[usize::from(gram)] += 1;
            let end = &mut self.block_ends[usize::from(gram)];
            if *end == 0 {
                self.active_grams.push(gram);
            }
            *end += 1;
            self.pairs.push((u32::from(gram) << OFFSET_BITS) | offset);
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<()> {
        if self.pairs.is_empty() {
            return Ok(());
        }
        self.active_grams.sort_unstable();
        self.grouped_offsets.resize(self.pairs.len(), 0);
        let mut end = 0;
        for &gram in &self.active_grams {
            let bound = &mut self.block_ends[usize::from(gram)];
            end += *bound;
            *bound = end;
        }
        // IDs arrive in increasing order. Fill each gram's range backwards
        // so the offsets remain ordered without sorting all pairs.
        for &pair in self.pairs.iter().rev() {
            let bound = &mut self.block_ends[(pair >> OFFSET_BITS) as usize];
            *bound -= 1;
            self.grouped_offsets[*bound as usize] = (pair & OFFSET_MASK) as u16;
        }
        let mut offsets = Vec::new();
        let mut encoded = Vec::new();
        for (index, &gram) in self.active_grams.iter().enumerate() {
            let start = self.block_ends[usize::from(gram)] as usize;
            let end = self
                .active_grams
                .get(index + 1)
                .map_or(self.grouped_offsets.len(), |&next| {
                    self.block_ends[usize::from(next)] as usize
                });
            self.block_ends[usize::from(gram)] = 0;
            let gram = i64::from(gram);
            let key = params![self.bucket as i64, gram];
            offsets.clear();
            if self.spilled
                && let Some(bytes) = self
                    .read
                    .query_row(key, |row| row.get::<_, Vec<u8>>(0))
                    .optional()?
            {
                offsets.extend(decode(&bytes)?);
            }
            let grouped = &self.grouped_offsets[start..end];
            if offsets.is_empty() {
                encode_into(grouped, &mut encoded);
            } else {
                offsets.extend_from_slice(grouped);
                encode_into(&offsets, &mut encoded);
            }
            self.write
                .execute(params![self.bucket as i64, gram, &encoded])?;
        }
        self.pairs.clear();
        self.active_grams.clear();
        self.spilled = true;
        Ok(())
    }
}

fn finish_build(db: &Connection, counts: &[u64]) -> Result<()> {
    db.execute_batch(
        "INSERT INTO gram_blocks
         SELECT gram,bucket,ids FROM live_gram_stage ORDER BY gram,bucket;",
    )?;
    let mut insert = db.prepare("INSERT INTO gram_counts VALUES (?1,?2)")?;
    for (gram, &hits) in counts.iter().enumerate() {
        if hits != 0 {
            insert.execute(params![gram as i64, hits as i64])?;
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Change {
    id: u64,
    gram: u32,
    present: bool,
}

fn enqueue(
    db: &Connection,
    pending: &mut Vec<Change>,
    id: u64,
    folded: &str,
    present: bool,
) -> Result<()> {
    for gram in packed_windows(folded, 2, LIVE_GRAM_BYTES) {
        if pending.len() == UPDATE_CHANGES {
            flush_updates(db, pending)?;
        }
        pending.push(Change {
            id,
            gram: gram as u32,
            present,
        });
    }
    Ok(())
}

fn flush_updates(db: &Connection, pending: &mut Vec<Change>) -> Result<()> {
    if pending.is_empty() {
        return Ok(());
    }
    // Stable ordering preserves the last mutation for a node added or
    // removed more than once during a reconciliation transaction.
    pending.sort_by_key(|change| (change.gram, change.id));
    let mut read = db.prepare("SELECT ids FROM gram_blocks WHERE gram=?1 AND bucket=?2")?;
    let mut write = db.prepare(
        "INSERT INTO gram_blocks VALUES (?1,?2,?3)
         ON CONFLICT(gram,bucket) DO UPDATE SET ids=excluded.ids",
    )?;
    let mut erase = db.prepare("DELETE FROM gram_blocks WHERE gram=?1 AND bucket=?2")?;
    let mut increase = db.prepare(
        "INSERT INTO gram_counts VALUES (?1,?2)
         ON CONFLICT(gram) DO UPDATE SET hits=hits+excluded.hits",
    )?;
    let mut decrease = db.prepare("UPDATE gram_counts SET hits=hits+?2 WHERE gram=?1")?;
    let mut forget = db.prepare("DELETE FROM gram_counts WHERE gram=?1 AND hits=0")?;
    let mut encoded = Vec::new();
    for entries in pending.chunk_by(|a, b| a.gram == b.gram) {
        let gram = i64::from(entries[0].gram);
        let mut delta = 0;
        for block in entries.chunk_by(|a, b| a.id / BLOCK_SIZE == b.id / BLOCK_SIZE) {
            let bucket = (block[0].id / BLOCK_SIZE) as i64;
            let before = read
                .query_row(params![gram, bucket], |row| row.get::<_, Vec<u8>>(0))
                .optional()?
                .map(|bytes| decode(&bytes))
                .transpose()?
                .unwrap_or_default();
            let after = merge_block(&before, block);
            if before == after {
                continue;
            }
            if after.is_empty() {
                erase.execute(params![gram, bucket])?;
            } else {
                encode_into(&after, &mut encoded);
                write.execute(params![gram, bucket, &encoded])?;
            }
            delta += after.len() as i64 - before.len() as i64;
        }
        if delta > 0 {
            increase.execute(params![gram, delta])?;
        } else if delta < 0 {
            if decrease.execute(params![gram, delta])? != 1 {
                return Err("Missing filename posting count".into());
            }
            forget.execute([gram])?;
        }
    }
    pending.clear();
    Ok(())
}

fn merge_block(before: &[u16], changes: &[Change]) -> Vec<u16> {
    let mut prior = before.iter().copied().peekable();
    let mut result = Vec::with_capacity(before.len().max(changes.len()).min(BLOCK_SIZE as usize));
    for duplicate in changes.chunk_by(|a, b| a.id == b.id) {
        let change = duplicate.last().unwrap();
        let offset = (change.id % BLOCK_SIZE) as u16;
        while prior.peek().is_some_and(|old| *old < offset) {
            result.push(prior.next().unwrap());
        }
        prior.next_if_eq(&offset);
        if change.present {
            result.push(offset);
        }
    }
    result.extend(prior);
    result
}

#[cfg(test)]
mod tests {
    use super::super::packed_key;
    use super::*;

    fn encode(offsets: &[u16]) -> Vec<u8> {
        let mut encoded = Vec::new();
        encode_into(offsets, &mut encoded);
        encoded
    }

    #[test]
    fn sparse_and_dense_postings_keep_order_and_reject_invalid_gaps() {
        let sparse = [0, 126, 254, 1024, 4095];
        assert_eq!(decode(&encode(&sparse)).unwrap(), sparse);
        let dense = (0..4096).step_by(2).collect::<Vec<_>>();
        let bitmap = encode(&dense);
        assert_eq!(bitmap.len(), BITMAP_BYTES);
        assert_eq!(decode(&bitmap).unwrap(), dense);
        for corrupt in [
            &[][..],
            &[0],
            &[0x80],
            &[0x81, 0],
            &[0x81, 0x20],
            &[0; 513],
            &[0; 512],
        ] {
            assert!(decode(corrupt).is_err());
        }
    }

    #[test]
    fn a_flushed_initial_bucket_accepts_more_nodes_and_preserves_exact_counts() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("live/schema.sql")).unwrap();
        let mut builder = Build::new(&db).unwrap();
        let folded = "校对报告";
        builder.add(4094, folded).unwrap();
        builder.flush().unwrap();
        builder.add(4095, folded).unwrap();
        builder.add(4096, folded).unwrap();
        builder.flush().unwrap();
        finish_build(&db, &builder.counts).unwrap();
        let gram = packed_key(&folded.as_bytes()[..LIVE_GRAM_BYTES], LIVE_GRAM_BYTES);
        let offsets = |bucket| -> Vec<u16> {
            let raw: Vec<u8> = db
                .query_row(
                    "SELECT ids FROM gram_blocks WHERE gram=?1 AND bucket=?2",
                    params![gram, bucket],
                    |row| row.get(0),
                )
                .unwrap();
            decode(&raw).unwrap()
        };
        let hits = || {
            db.query_row(
                "SELECT hits FROM gram_counts WHERE gram=?1",
                [gram],
                |row| row.get::<_, i64>(0),
            )
            .unwrap()
        };
        assert_eq!(hits(), 3);
        assert_eq!(offsets(0), [4094, 4095]);
        assert_eq!(offsets(1), [0]);
        let mut writer = Writer::new(&db, false).unwrap();
        writer.remove(4094, folded).unwrap();
        writer.add(4097, folded).unwrap();
        writer.remove(4097, folded).unwrap();
        writer.add(4098, folded).unwrap();
        writer.finish().unwrap();
        assert_eq!(hits(), 3);
        assert_eq!(offsets(0), [4095]);
        assert_eq!(offsets(1), [0, 2]);
        writer.remove(4095, folded).unwrap();
        writer.remove(4096, folded).unwrap();
        writer.remove(4098, folded).unwrap();
        writer.finish().unwrap();
        assert_eq!(
            db.query_row("SELECT count(*) FROM gram_blocks", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
        assert_eq!(
            db.query_row("SELECT count(*) FROM gram_counts", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
}
