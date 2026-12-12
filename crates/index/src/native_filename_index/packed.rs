//! Compact compressed-block filename index (v7).
//!
//! Layout inside `filenames.sqlite`:
//! - `node_blocks`: front-coded, raw-deflate compressed blocks sorted by `(parent, name)`.
//!   Blocks `0 .. dir_blocks_end` hold directories in BFS order (`id` and `parent` both
//!   monotonically non-decreasing). Blocks `dir_blocks_end .. total_blocks` hold files
//!   (`id` and `parent` both monotonically non-decreasing).
//! - `block_grams`: block-level inverted index for 2-byte and 3-byte folded UTF-8 grams
//!   mapping each gram to the compact sorted list (gap-varint or bitset) of `block_id`s.
//! - `live_nodes` + `live_tombstones`: tiny incremental overlay for live watcher / USN
//!   journal edits between periodic background compactions.

use super::{
    DIRECTORY, Node, PostingLayout, REPARSE_POINT, Result, State, WIN32_PATH_LIMIT, fold,
    validate_name,
};
use flate2::read::DeflateDecoder;
use memchr::memmem::Finder;
use rusqlite::{Connection, OptionalExtension, Statement, params};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    ffi::{OsStr, OsString},
    io::{self, Read},
    os::windows::ffi::OsStrExt,
    path::PathBuf,
};

pub(super) const ROOT_ID: u64 = 1;
const DIR_BLOCK_ENTRIES: usize = 1024;
const FILE_BLOCK_ENTRIES: usize = 2048;
const CODEC_RAW: u8 = 0;
const CODEC_DEFLATE: u8 = 1;
const CODEC_LZ4: u8 = 2;
const MAX_DECOMPRESSED_BLOCK_BYTES: usize = 8 * 1024 * 1024;
const GRAM_ENC_GAPS: u8 = 0;
const GRAM_ENC_BITMAP: u8 = 1;
const GRAM3_FLAG: i64 = 0x0100_0000;
const PACK_INMEM_FILE_BYTES: usize = 384 * 1024 * 1024;
const DIR_FRN_BLOCK_ENTRIES: usize = 4096;
const BLOCK_CACHE_SLOTS: usize = 96;
const PARENT_PATH_CACHE_LIMIT: usize = 16_384;
const MAX_INTERSECT_GRAMS: usize = 8;
const BLOOM_BYTES: usize = 2048;
const BLOOM_BITS_MASK: usize = BLOOM_BYTES * 8 - 1;
const BLOOM_MIN_ENTRIES: usize = 64;

/// Approximate inverse frequency score for ASCII filename bytes (lower = rarer = better SIMD reject).
#[inline]
fn ascii_byte_rarity(b: u8) -> u8 {
    match b.to_ascii_lowercase() {
        b'q' | b'z' | b'x' | b'j' => 1,
        b'k' | b'v' | b'w' | b'y' => 2,
        b'b' | b'f' | b'g' | b'h' => 3,
        b'p' | b'u' | b'm' | b'c' => 4,
        b'd' | b'l' | b'r' | b'n' => 5,
        b's' | b'o' | b'i' | b't' => 6,
        b'a' | b'e' => 7,
        b'0'..=b'9' => 5,
        b'.' | b'_' | b'-' | b' ' => 8,
        _ => 0,
    }
}

#[derive(Clone, Copy)]
struct AsciiTermMatcher<'a> {
    needle: &'a [u8],
    rare_off: usize,
    rare_lo: u8,
    rare_hi: u8,
}

impl<'a> AsciiTermMatcher<'a> {
    fn new(needle_lower: &'a [u8]) -> Self {
        let mut best_off = 0usize;
        let mut best_score = u8::MAX;
        for (i, &b) in needle_lower.iter().enumerate() {
            let s = ascii_byte_rarity(b);
            if s < best_score {
                best_score = s;
                best_off = i;
            }
        }
        let lo = needle_lower[best_off];
        let hi = lo.to_ascii_uppercase();
        Self {
            needle: needle_lower,
            rare_off: best_off,
            rare_lo: lo,
            rare_hi: hi,
        }
    }

    #[inline]
    fn matches(&self, hay: &[u8]) -> bool {
        let nlen = self.needle.len();
        if hay.len() < nlen {
            return false;
        }
        let tail = nlen - self.rare_off;
        let mut search_from = self.rare_off;
        let search_end = hay.len() - tail + 1;
        while search_from < search_end {
            let found = if self.rare_lo == self.rare_hi {
                memchr::memchr(self.rare_lo, &hay[search_from..search_end])
            } else {
                memchr::memchr2(self.rare_lo, self.rare_hi, &hay[search_from..search_end])
            };
            let Some(rel) = found else {
                return false;
            };
            let start = search_from + rel - self.rare_off;
            if hay[start..start + nlen].eq_ignore_ascii_case(self.needle) {
                return true;
            }
            search_from += rel + 1;
        }
        false
    }
}

#[inline]
fn bloom4_bits(a: u8, b: u8, c: u8, d: u8) -> (usize, usize) {
    let x = (u32::from(a) << 24) | (u32::from(b) << 16) | (u32::from(c) << 8) | u32::from(d);
    let h1 = x.wrapping_mul(0x9e37_79b1);
    let h2 = (x ^ (x >> 16)).wrapping_mul(0x85eb_ca6b);
    (((h1 >> 16) as usize) & BLOOM_BITS_MASK, ((h2 >> 16) as usize) & BLOOM_BITS_MASK)
}

#[inline]
fn bloom_set_4grams(bloom: &mut [u8; BLOOM_BYTES], folded_bytes: &[u8]) {
    for w in folded_bytes.windows(4) {
        let (b1, b2) = bloom4_bits(w[0], w[1], w[2], w[3]);
        bloom[b1 >> 3] |= 1 << (b1 & 7);
        bloom[b2 >> 3] |= 1 << (b2 & 7);
    }
}

#[inline]
fn bloom_matches_checks(bloom: &[u8], checks: &[(usize, usize)]) -> bool {
    if bloom.len() != BLOOM_BYTES {
        return true;
    }
    for &(b1, b2) in checks {
        if (bloom[b1 >> 3] & (1 << (b1 & 7))) == 0 || (bloom[b2 >> 3] & (1 << (b2 & 7))) == 0 {
            return false;
        }
    }
    true
}

fn invalid(msg: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}

#[inline]
fn put_uvarint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push((value as u8 & 0x7f) | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

#[inline]
fn get_uvarint(input: &[u8], pos: &mut usize) -> io::Result<u64> {
    let mut value = 0u64;
    let mut shift = 0u32;
    loop {
        let &byte = input.get(*pos).ok_or_else(|| invalid("Truncated varint in packed index"))?;
        *pos += 1;
        if shift >= 64 || (shift == 63 && byte > 1) {
            return Err(invalid("Overflow varint in packed index"));
        }
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
        shift += 7;
    }
}

#[inline]
pub(super) fn name_hash(bytes: &[u8]) -> i32 {
    let mut hash = 0x811c_9dc5_u32;
    for &byte in bytes {
        hash = (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193);
    }
    hash as i32
}

#[inline]
fn decode_compact_name(raw: &[u8]) -> Result<OsString> {
    PostingLayout::Compact.filename(raw)
}

#[inline]
fn fold_raw_into(raw: &[u8], out: &mut Vec<u8>) -> Result<()> {
    out.clear();
    if raw.is_ascii() {
        out.extend(raw.iter().map(u8::to_ascii_lowercase));
        return Ok(());
    }
    let decoded = decode_compact_name(raw)?;
    let folded = fold(&decoded.to_string_lossy());
    out.extend_from_slice(folded.as_bytes());
    Ok(())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct PackedMeta {
    pub(super) dir_blocks_end: u32,
    pub(super) max_packed_id: u64,
    pub(super) total_blocks: u32,
}

pub(super) fn load_meta(db: &Connection) -> Result<PackedMeta> {
    let meta = db
        .query_row(
            "SELECT dir_blocks_end, max_packed_id, total_blocks FROM packed_meta WHERE id = 1",
            [],
            |row| {
                Ok(PackedMeta {
                    dir_blocks_end: row.get::<_, i64>(0)? as u32,
                    max_packed_id: row.get::<_, i64>(1)? as u64,
                    total_blocks: row.get::<_, i64>(2)? as u32,
                })
            },
        )
        .optional()?;
    Ok(meta.unwrap_or_default())
}

pub(super) fn load_tombstones(db: &Connection) -> Result<HashSet<u64>> {
    let mut stmt = db.prepare("SELECT id FROM live_tombstones")?;
    let mut rows = stmt.query([])?;
    let mut set = HashSet::new();
    while let Some(row) = rows.next()? {
        set.insert(row.get::<_, i64>(0)? as u64);
    }
    Ok(set)
}

pub(super) fn load_overridden_ids(db: &Connection, max_packed_id: u64) -> Result<HashSet<u64>> {
    let mut stmt = db.prepare("SELECT id FROM live_nodes WHERE id <= ?1")?;
    let mut rows = stmt.query([max_packed_id as i64])?;
    let mut set = HashSet::new();
    while let Some(row) = rows.next()? {
        set.insert(row.get::<_, i64>(0)? as u64);
    }
    Ok(set)
}

pub(super) fn delta_count(db: &Connection) -> Result<usize> {
    let count: i64 = db.query_row(
        "SELECT (SELECT count(*) FROM live_nodes) + (SELECT count(*) FROM live_tombstones)",
        [],
        |row| row.get(0),
    )?;
    Ok(count.max(0) as usize)
}

pub(super) fn count_live_entries(db: &Connection) -> Result<u64> {
    let meta = load_meta(db)?;
    let packed_count = meta.max_packed_id.saturating_sub(ROOT_ID);
    let tombstones: i64 = db.query_row("SELECT count(*) FROM live_tombstones", [], |r| r.get(0))?;
    let new_live: i64 = db.query_row(
        "SELECT count(*) FROM live_nodes WHERE id > ?1",
        [meta.max_packed_id as i64],
        |r| r.get(0),
    )?;
    Ok(packed_count
        .saturating_sub(tombstones.max(0) as u64)
        .saturating_add(new_live.max(0) as u64))
}

/// Compact decoded representation of one `node_blocks` row.
/// All entry names share one flat byte buffer to avoid per-entry heap allocations.
pub(super) struct DecodedBlock {
    pub(super) first_id: u64,
    pub(super) entries: Vec<DecodedEntry>,
    pub(super) names: Vec<u8>,
}

#[derive(Clone, Copy)]
pub(super) struct DecodedEntry {
    pub(super) parent: u64,
    pub(super) name_off: u32,
    pub(super) name_len: u32,
    pub(super) attributes: u32,
}

impl DecodedBlock {
    pub(super) fn name(&self, index: usize) -> &[u8] {
        let e = self.entries[index];
        let start = e.name_off as usize;
        &self.names[start..start + e.name_len as usize]
    }
}

#[inline]
fn lz4_hash4(src: &[u8], pos: usize) -> usize {
    let v = u32::from_le_bytes([src[pos], src[pos + 1], src[pos + 2], src[pos + 3]]);
    (v.wrapping_mul(2_654_435_761) >> 20) as usize // 12-bit = 4096 entries
}

#[inline]
fn lz4_write_len(out: &mut Vec<u8>, mut extra: usize) {
    while extra >= 255 {
        out.push(255);
        extra -= 255;
    }
    out.push(extra as u8);
}

fn lz4_compress_block(src: &[u8], out: &mut Vec<u8>) {
    const HASH_SIZE: usize = 4096;
    const MFLIMIT: usize = 12;
    const LASTLITERALS: usize = 5;
    const MAX_DIST: usize = 65_535;

    let len = src.len();
    if len < MFLIMIT {
        let tok = (len.min(15) as u8) << 4;
        out.push(tok);
        if len >= 15 {
            lz4_write_len(out, len - 15);
        }
        out.extend_from_slice(src);
        return;
    }

    let mut table = [u32::MAX; HASH_SIZE];
    let mut ip = 0usize;
    let mut anchor = 0usize;
    let mflimit = len - MFLIMIT;
    let matchlimit = len - LASTLITERALS;

    while ip <= mflimit {
        let h = lz4_hash4(src, ip);
        let prev = table[h];
        table[h] = ip as u32;
        if prev == u32::MAX {
            ip += 1;
            continue;
        }
        let ref_pos = prev as usize;
        let dist = ip - ref_pos;
        if dist == 0 || dist > MAX_DIST || src[ref_pos..ref_pos + 4] != src[ip..ip + 4] {
            ip += 1;
            continue;
        }

        // Extend match length.
        let mut mlen = 4usize;
        while ip + mlen < matchlimit && src[ref_pos + mlen] == src[ip + mlen] {
            mlen += 1;
        }

        let lit_len = ip - anchor;
        let ml_code = mlen - 4;
        let token = ((lit_len.min(15) as u8) << 4) | (ml_code.min(15) as u8);
        out.push(token);
        if lit_len >= 15 {
            lz4_write_len(out, lit_len - 15);
        }
        out.extend_from_slice(&src[anchor..ip]);
        out.extend_from_slice(&(dist as u16).to_le_bytes());
        if ml_code >= 15 {
            lz4_write_len(out, ml_code - 15);
        }

        ip += mlen;
        anchor = ip;
        if ip > mflimit {
            break;
        }
        // Populate hash for the position right before the new anchor.
        table[lz4_hash4(src, ip - 2)] = (ip - 2) as u32;
    }

    // Emit remaining literals.
    let last_lits = len - anchor;
    let tok = (last_lits.min(15) as u8) << 4;
    out.push(tok);
    if last_lits >= 15 {
        lz4_write_len(out, last_lits - 15);
    }
    out.extend_from_slice(&src[anchor..len]);
}

fn lz4_decompress_block(src: &[u8], expected_len: usize, out: &mut Vec<u8>) -> io::Result<()> {
    if expected_len > MAX_DECOMPRESSED_BLOCK_BYTES {
        return Err(invalid("LZ4 block exceeds maximum allowed size"));
    }
    out.clear();
    if out.capacity() < expected_len {
        out.reserve(expected_len);
    }
    let mut ip = 0usize;
    let slen = src.len();
    while ip < slen {
        let token = src[ip];
        ip += 1;

        let mut lit_len = (token >> 4) as usize;
        if lit_len == 15 {
            loop {
                let &b = src.get(ip).ok_or_else(|| invalid("Truncated LZ4 literal length"))?;
                ip += 1;
                lit_len = lit_len
                    .checked_add(usize::from(b))
                    .ok_or_else(|| invalid("Overflow LZ4 literal length"))?;
                if b != 255 {
                    break;
                }
            }
        }
        let lit_end = ip
            .checked_add(lit_len)
            .filter(|&e| e <= slen)
            .ok_or_else(|| invalid("Truncated LZ4 literal payload"))?;
        if out.len().saturating_add(lit_len) > expected_len {
            return Err(invalid("LZ4 literal overflows expected block length"));
        }
        out.extend_from_slice(&src[ip..lit_end]);
        ip = lit_end;
        if ip == slen {
            break;
        }

        if ip + 2 > slen {
            return Err(invalid("Truncated LZ4 match offset"));
        }
        let offset = usize::from(u16::from_le_bytes([src[ip], src[ip + 1]]));
        ip += 2;
        if offset == 0 || offset > out.len() {
            return Err(invalid("Invalid LZ4 match offset"));
        }

        let mut match_len = (token & 0x0f) as usize + 4;
        if (token & 0x0f) == 15 {
            loop {
                let &b = src.get(ip).ok_or_else(|| invalid("Truncated LZ4 match length"))?;
                ip += 1;
                match_len = match_len
                    .checked_add(usize::from(b))
                    .ok_or_else(|| invalid("Overflow LZ4 match length"))?;
                if b != 255 {
                    break;
                }
            }
        }
        if out.len().saturating_add(match_len) > expected_len {
            return Err(invalid("LZ4 match overflows expected block length"));
        }
        let start = out.len() - offset;
        if offset >= match_len {
            out.extend_from_within(start..start + match_len);
        } else {
            // Overlapping RLE-style copy (period = offset).
            let mut remaining = match_len;
            let cur_start = start;
            let mut cur_span = offset;
            while remaining > 0 {
                let take = remaining.min(cur_span);
                out.extend_from_within(cur_start..cur_start + take);
                remaining -= take;
                cur_span = (cur_span * 2).min(out.len() - cur_start);
            }
        }
    }
    if out.len() != expected_len {
        return Err(invalid("LZ4 decompressed length mismatch"));
    }
    Ok(())
}

fn decompress_block_bytes(blob: &[u8], out: &mut Vec<u8>) -> io::Result<()> {
    out.clear();
    let (&codec, payload) = blob
        .split_first()
        .ok_or_else(|| invalid("Empty packed node block"))?;
    match codec {
        CODEC_RAW => {
            out.extend_from_slice(payload);
            Ok(())
        }
        CODEC_DEFLATE => {
            let mut decoder = DeflateDecoder::new(payload);
            decoder.read_to_end(out)?;
            Ok(())
        }
        CODEC_LZ4 => {
            let mut pos = 0usize;
            let raw_len = get_uvarint(payload, &mut pos)? as usize;
            lz4_decompress_block(&payload[pos..], raw_len, out)
        }
        _ => Err(invalid("Unknown packed node block codec")),
    }
}

fn compress_block_bytes(raw: &[u8], out: &mut Vec<u8>) -> io::Result<()> {
    out.clear();
    if raw.len() < 128 {
        out.push(CODEC_RAW);
        out.extend_from_slice(raw);
        return Ok(());
    }
    out.push(CODEC_LZ4);
    put_uvarint(out, raw.len() as u64);
    lz4_compress_block(raw, out);
    if out.len() >= raw.len() + 1 {
        out.clear();
        out.push(CODEC_RAW);
        out.extend_from_slice(raw);
    }
    Ok(())
}

fn decode_block(first_id: u64, blob: &[u8], scratch: &mut Vec<u8>) -> io::Result<DecodedBlock> {
    decompress_block_bytes(blob, scratch)?;
    let mut pos = 0;
    let count = get_uvarint(scratch, &mut pos)? as usize;
    if count == 0 || count > FILE_BLOCK_ENTRIES * 2 {
        return Err(invalid("Invalid entry count in packed block"));
    }
    let mut entries = Vec::with_capacity(count);
    let mut names = Vec::with_capacity(scratch.len());
    let mut prev_parent = 0u64;
    let mut prev_name_off = 0usize;
    let mut prev_name_len = 0usize;
    for _ in 0..count {
        let pdelta = get_uvarint(scratch, &mut pos)?;
        let parent = prev_parent
            .checked_add(pdelta)
            .ok_or_else(|| invalid("Parent overflow in packed block"))?;
        prev_parent = parent;
        let &lcp_u8 = scratch
            .get(pos)
            .ok_or_else(|| invalid("Truncated lcp in packed block"))?;
        pos += 1;
        let lcp = usize::from(lcp_u8);
        if lcp > prev_name_len {
            return Err(invalid("Invalid prefix length in packed block"));
        }
        let suffix_len = get_uvarint(scratch, &mut pos)? as usize;
        let suffix_end = pos
            .checked_add(suffix_len)
            .filter(|&e| e <= scratch.len())
            .ok_or_else(|| invalid("Truncated filename in packed block"))?;
        let name_off = names.len();
        if lcp > 0 {
            names.extend_from_within(prev_name_off..prev_name_off + lcp);
        }
        names.extend_from_slice(&scratch[pos..suffix_end]);
        pos = suffix_end;
        let attributes = u32::try_from(get_uvarint(scratch, &mut pos)?)
            .map_err(|_| invalid("Invalid attributes in packed block"))?;
        let name_len = lcp + suffix_len;
        prev_name_off = name_off;
        prev_name_len = name_len;
        entries.push(DecodedEntry {
            parent,
            name_off: name_off as u32,
            name_len: name_len as u32,
            attributes,
        });
    }
    if pos != scratch.len() {
        return Err(invalid("Trailing bytes in packed block"));
    }
    Ok(DecodedBlock {
        first_id,
        entries,
        names,
    })
}

fn encode_block_list(
    gaps: &[u8],
    count: u32,
    total_blocks: u32,
    out: &mut Vec<u8>,
) -> io::Result<()> {
    out.clear();
    let bitmap_bytes = (total_blocks as usize).div_ceil(8);
    if bitmap_bytes > 0 && bitmap_bytes < gaps.len() && count > 0 {
        out.resize(1 + bitmap_bytes, 0);
        out[0] = GRAM_ENC_BITMAP;
        let mut pos = 0;
        let mut prev = 0u64;
        while pos < gaps.len() {
            let gap = get_uvarint(gaps, &mut pos)?;
            if gap == 0 {
                return Err(invalid("Zero block gap"));
            }
            prev += gap;
            let block_id = (prev - 1) as usize;
            if block_id < total_blocks as usize {
                out[1 + block_id / 8] |= 1 << (block_id % 8);
            }
        }
        return Ok(());
    }
    out.reserve(1 + gaps.len());
    out.push(GRAM_ENC_GAPS);
    out.extend_from_slice(gaps);
    Ok(())
}

fn decode_block_list(blob: &[u8], out: &mut Vec<u32>) -> io::Result<()> {
    out.clear();
    let (&enc, payload) = blob
        .split_first()
        .ok_or_else(|| invalid("Empty block gram list"))?;
    match enc {
        GRAM_ENC_GAPS => {
            let mut pos = 0;
            let mut prev = 0u64;
            while pos < payload.len() {
                let gap = get_uvarint(payload, &mut pos)?;
                if gap == 0 {
                    return Err(invalid("Zero block gap in block_grams"));
                }
                prev = prev
                    .checked_add(gap)
                    .ok_or_else(|| invalid("Block ID overflow in block_grams"))?;
                let id = u32::try_from(prev - 1)
                    .map_err(|_| invalid("Block ID exceeds u32 in block_grams"))?;
                out.push(id);
            }
        }
        GRAM_ENC_BITMAP => {
            for (byte_idx, &byte) in payload.iter().enumerate() {
                let mut bits = byte;
                while bits != 0 {
                    let bit = bits.trailing_zeros() as usize;
                    out.push((byte_idx * 8 + bit) as u32);
                    bits &= bits - 1;
                }
            }
        }
        _ => return Err(invalid("Unknown block_grams encoding")),
    }
    Ok(())
}

fn intersect_sorted_u32(candidates: &mut Vec<u32>, other: &[u32]) {
    if candidates.len() < other.len() / 8 {
        candidates.retain(|v| other.binary_search(v).is_ok());
        return;
    }
    let mut cursor = 0;
    candidates.retain(|candidate| {
        while other.get(cursor).is_some_and(|v| v < candidate) {
            cursor += 1;
        }
        other.get(cursor) == Some(candidate)
    });
}

/// Bounded LRU cache of decoded blocks keyed by `block_id`.
pub(super) struct BlockCache {
    slots: Vec<(u32, u64, DecodedBlock)>,
    clock: u64,
    scratch: Vec<u8>,
}

impl BlockCache {
    pub(super) fn new() -> Self {
        Self {
            slots: Vec::with_capacity(BLOCK_CACHE_SLOTS),
            clock: 0,
            scratch: Vec::with_capacity(64 * 1024),
        }
    }

    fn get_or_load<'a>(
        &'a mut self,
        block_id: u32,
        first_id: u64,
        load_blob: impl FnOnce() -> Result<Vec<u8>>,
    ) -> Result<&'a DecodedBlock> {
        self.clock = self.clock.wrapping_add(1);
        let tick = self.clock;
        if let Some(pos) = self.slots.iter().position(|(id, _, _)| *id == block_id) {
            self.slots[pos].1 = tick;
            return Ok(&self.slots[pos].2);
        }
        let blob = load_blob()?;
        let decoded = decode_block(first_id, &blob, &mut self.scratch)?;
        if self.slots.len() < BLOCK_CACHE_SLOTS {
            self.slots.push((block_id, tick, decoded));
            return Ok(&self.slots.last().unwrap().2);
        }
        let victim = self
            .slots
            .iter()
            .enumerate()
            .min_by_key(|(_, (_, used, _))| *used)
            .map(|(i, _)| i)
            .unwrap();
        self.slots[victim] = (block_id, tick, decoded);
        Ok(&self.slots[victim].2)
    }
}

/// Fast parent-path resolver for v7 `Snapshot` reads.
struct PackedParentPaths<'db, 'state> {
    live_lookup: Statement<'db>,
    dir_block_by_pk: Statement<'db>,
    dir_block_by_id: Statement<'db>,
    dir_blocks_end: u32,
    has_live_nodes: bool,
    state: &'state State,
    tombstones: &'state HashSet<u64>,
    root_units: usize,
    last_parent: Option<(u64, CachedPath)>,
    known: HashMap<u64, CachedPath>,
    blocks: BlockCache,
}

#[derive(Clone)]
struct CachedPath {
    path: PathBuf,
    units: usize,
}

impl<'db, 'state> PackedParentPaths<'db, 'state> {
    fn new(
        db: &'db Connection,
        state: &'state State,
        tombstones: &'state HashSet<u64>,
        dir_blocks_end: u32,
    ) -> Result<Self> {
        Ok(Self {
            live_lookup: db.prepare("SELECT parent, name, attributes FROM live_nodes WHERE id = ?1")?,
            dir_block_by_pk: db.prepare(
                "SELECT first_id, last_id, data FROM node_blocks WHERE block_id = ?1",
            )?,
            dir_block_by_id: db.prepare(
                "SELECT block_id, first_id, last_id, data FROM node_blocks
                 WHERE first_id <= ?1 ORDER BY first_id DESC LIMIT 1",
            )?,
            dir_blocks_end,
            has_live_nodes: true,
            state,
            tombstones,
            root_units: state.root.as_os_str().encode_wide().count(),
            last_parent: None,
            known: HashMap::with_capacity(64),
            blocks: BlockCache::new(),
        })
    }

    fn lookup_node(&mut self, id: u64) -> Result<Option<(u64, OsString, u32)>> {
        if self.tombstones.contains(&id) {
            return Ok(None);
        }
        if self.has_live_nodes
            && let Some(found) = self
                .live_lookup
                .query_row([id as i64], |row| {
                    Ok((
                        row.get::<_, i64>(0)? as u64,
                        row.get::<_, Vec<u8>>(1)?,
                        row.get::<_, u32>(2)?,
                    ))
                })
                .optional()?
        {
            return Ok(Some((found.0, decode_compact_name(&found.1)?, found.2)));
        }
        // Check cached blocks first before hitting SQLite.
        for (_, tick, blk) in &mut self.blocks.slots {
            if id >= blk.first_id && (id - blk.first_id) < blk.entries.len() as u64 {
                self.blocks.clock = self.blocks.clock.wrapping_add(1);
                *tick = self.blocks.clock;
                let idx = (id - blk.first_id) as usize;
                let entry = blk.entries[idx];
                let name = decode_compact_name(blk.name(idx))?;
                return Ok(Some((entry.parent, name, entry.attributes)));
            }
        }
        // Directory blocks are dense `DIR_BLOCK_ENTRIES`-wide chunks starting at `ROOT_ID + 1`,
        // so direct PRIMARY KEY lookup hits in O(1) without touching the secondary `first_id` index.
        if id > ROOT_ID && self.dir_blocks_end > 0 {
            let guess = ((id - (ROOT_ID + 1)) / DIR_BLOCK_ENTRIES as u64) as u32;
            if guess < self.dir_blocks_end
                && let Some((first_id, last_id, blob)) = self
                    .dir_block_by_pk
                    .query_row([i64::from(guess)], |row| {
                        Ok((
                            row.get::<_, i64>(0)? as u64,
                            row.get::<_, i64>(1)? as u64,
                            row.get::<_, Vec<u8>>(2)?,
                        ))
                    })
                    .optional()?
                && id >= first_id
                && id <= last_id
            {
                let blk = self.blocks.get_or_load(guess, first_id, || Ok(blob))?;
                let idx = (id - first_id) as usize;
                let Some(&entry) = blk.entries.get(idx) else {
                    return Ok(None);
                };
                let name = decode_compact_name(blk.name(idx))?;
                return Ok(Some((entry.parent, name, entry.attributes)));
            }
        }
        let Some((block_id, first_id, last_id, blob)) = self
            .dir_block_by_id
            .query_row([id as i64], |row| {
                Ok((
                    row.get::<_, i64>(0)? as u32,
                    row.get::<_, i64>(1)? as u64,
                    row.get::<_, i64>(2)? as u64,
                    row.get::<_, Vec<u8>>(3)?,
                ))
            })
            .optional()?
        else {
            return Ok(None);
        };
        if id > last_id {
            return Ok(None);
        }
        let blk = self.blocks.get_or_load(block_id, first_id, || Ok(blob))?;
        let idx = (id - first_id) as usize;
        let Some(&entry) = blk.entries.get(idx) else {
            return Ok(None);
        };
        let name = decode_compact_name(blk.name(idx))?;
        Ok(Some((entry.parent, name, entry.attributes)))
    }

    fn resolve(&mut self, node: &Node) -> Result<Option<PathBuf>> {
        let leaf_units = node.name.encode_wide().count();
        if node.parent == self.state.root_id {
            if self.root_units + 1 + leaf_units > WIN32_PATH_LIMIT {
                return Ok(None);
            }
            let mut path = self.state.root.clone();
            path.push(&node.name);
            return Ok(Some(path));
        }
        if let Some((last_id, last)) = &self.last_parent
            && *last_id == node.parent
        {
            if last.units + 1 + leaf_units > WIN32_PATH_LIMIT {
                return Ok(None);
            }
            let mut path = last.path.clone();
            path.push(&node.name);
            return Ok(Some(path));
        }
        let Some(parent) = self.parent_path(node.parent)? else {
            return Ok(None);
        };
        if parent.units + 1 + leaf_units > WIN32_PATH_LIMIT {
            return Ok(None);
        }
        let mut path = parent.path.clone();
        self.last_parent = Some((node.parent, parent));
        path.push(&node.name);
        Ok(Some(path))
    }

    fn parent_path(&mut self, start: u64) -> Result<Option<CachedPath>> {
        if start == self.state.root_id {
            return Ok(Some(CachedPath {
                path: self.state.root.clone(),
                units: self.root_units,
            }));
        }
        if let Some(cached) = self.known.get(&start) {
            return Ok(Some(cached.clone()));
        }
        let mut chain = Vec::with_capacity(8);
        let mut visiting = HashSet::new();
        let mut current = start;
        let base = loop {
            if current == self.state.root_id {
                break CachedPath {
                    path: self.state.root.clone(),
                    units: self.root_units,
                };
            }
            if let Some(cached) = self.known.get(&current) {
                break cached.clone();
            }
            if !visiting.insert(current) {
                return Ok(None);
            }
            let Some((parent, name, attributes)) = self.lookup_node(current)? else {
                return Ok(None);
            };
            if attributes & (DIRECTORY | REPARSE_POINT) != DIRECTORY {
                return Ok(None);
            }
            validate_name(&name)?;
            chain.push((current, name));
            current = parent;
        };
        let mut path = base.path;
        let mut units = base.units;
        let mut last_path = None;
        for (id, name) in chain.into_iter().rev() {
            units += 1 + name.encode_wide().count();
            if units > WIN32_PATH_LIMIT {
                return Ok(None);
            }
            path.push(&name);
            let cached = CachedPath {
                path: path.clone(),
                units,
            };
            if units <= 1024 {
                if self.known.len() >= PARENT_PATH_CACHE_LIMIT {
                    self.known.clear();
                }
                self.known.insert(id, cached.clone());
            }
            last_path = Some(cached);
        }
        Ok(last_path.or_else(|| self.known.get(&start).cloned()))
    }
}

/// Stream matching nodes from a v7 packed snapshot for a single folded needle.
pub(super) fn visit<T>(
    db: &Connection,
    state: &State,
    folded: &str,
    select: impl FnMut(&OsStr, bool) -> Option<T>,
    visit_hit: impl FnMut(super::Match, T) -> bool,
    check_stop: impl FnMut() -> Result<bool>,
) -> Result<()> {
    if folded.is_empty() {
        visit_terms(db, state, &[], select, visit_hit, check_stop)
    } else {
        visit_terms(db, state, &[folded], select, visit_hit, check_stop)
    }
}

/// Stream matching nodes from a v7 packed snapshot requiring ALL folded terms
/// (conjunction). Intersects 3-gram / 2-gram block postings and 4-gram Bloom
/// filters across every term so multi-term and wildcard queries touch only
/// blocks that can satisfy all terms simultaneously, with zero false negatives.
pub(super) fn visit_terms<T>(
    db: &Connection,
    state: &State,
    raw_terms: &[&str],
    mut select: impl FnMut(&OsStr, bool) -> Option<T>,
    mut visit_hit: impl FnMut(super::Match, T) -> bool,
    mut check_stop: impl FnMut() -> Result<bool>,
) -> Result<()> {
    let meta = load_meta(db)?;
    let tombstones = load_tombstones(db)?;
    let mut paths = PackedParentPaths::new(db, state, &tombstones, meta.dir_blocks_end)?;
    let mut overridden = HashSet::new();

    let mut offer = |node: Node, paths: &mut PackedParentPaths<'_, '_>| -> Result<bool> {
        validate_name(&node.name)?;
        let is_dir = node.attributes & DIRECTORY != 0;
        let Some(selected) = select(&node.name, is_dir) else {
            return Ok(true);
        };
        let Some(path) = paths.resolve(&node)? else {
            return Ok(true);
        };
        let hit = super::Match {
            path,
            name: node.name,
            is_dir,
            attributes: node.attributes,
            identity: None,
        };
        Ok(visit_hit(hit, selected))
    };

    let mut terms: Vec<&[u8]> = raw_terms
        .iter()
        .map(|s| s.as_bytes())
        .filter(|b| !b.is_empty())
        .collect();
    // Longest UTF-8 byte sequence first: CJK (3 B/char) and long terms reject fastest.
    terms.sort_unstable_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    terms.dedup();

    let finders: Vec<Finder<'_>> = terms.iter().map(|&t| Finder::new(t)).collect();
    let any_non_ascii_term = terms.iter().any(|t| !t.is_ascii());
    let max_term_len = terms.first().map_or(0, |t| t.len());
    let ascii_matchers: Vec<AsciiTermMatcher<'_>> = if any_non_ascii_term {
        Vec::new()
    } else {
        terms.iter().map(|&t| AsciiTermMatcher::new(t)).collect()
    };
    let mut fold_buf = Vec::with_capacity(256);

    let mut bloom_checks: Vec<(usize, usize)> = Vec::new();
    for &t in &terms {
        if t.len() >= 4 {
            for w in t.windows(4) {
                bloom_checks.push(bloom4_bits(w[0], w[1], w[2], w[3]));
            }
        }
    }
    bloom_checks.sort_unstable();
    bloom_checks.dedup();

    // 1. Scan live_nodes overlay (small recent changes since last compaction).
    let mut live_row_count = 0usize;
    {
        let mut stmt = db.prepare(
            "SELECT id, parent, name, folded, attributes FROM live_nodes ORDER BY id",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            live_row_count += 1;
            if check_stop()? {
                return Ok(());
            }
            let id = row.get::<_, i64>(0)? as u64;
            if id <= meta.max_packed_id {
                overridden.insert(id);
            }
            if tombstones.contains(&id) {
                continue;
            }
            let raw = row.get_ref(2)?.as_blob()?;
            let matched = if finders.is_empty() {
                true
            } else if let Some(override_folded) = row.get_ref(3)?.as_str_or_null()? {
                let hay = override_folded.as_bytes();
                finders.iter().all(|f| f.find(hay).is_some())
            } else {
                fold_raw_into(raw, &mut fold_buf)?;
                finders.iter().all(|f| f.find(&fold_buf).is_some())
            };
            if matched {
                let node = Node {
                    id,
                    parent: row.get::<_, i64>(1)? as u64,
                    name: decode_compact_name(raw)?,
                    attributes: row.get(4)?,
                };
                if !offer(node, &mut paths)? {
                    return Ok(());
                }
            }
        }
    }
    paths.has_live_nodes = live_row_count > 0;

    if meta.total_blocks == 0 {
        return Ok(());
    }

    // 2. Select candidate packed blocks via block_grams across ALL required terms.
    let mut gram_keys: Vec<i64> = Vec::new();
    for &t in &terms {
        if t.len() >= 3 {
            for w in t.windows(3) {
                let g = GRAM3_FLAG
                    | (i64::from(w[0]) << 16)
                    | (i64::from(w[1]) << 8)
                    | i64::from(w[2]);
                gram_keys.push(g);
            }
        } else if t.len() == 2 {
            gram_keys.push(i64::from(u16::from_be_bytes([t[0], t[1]])));
        }
    }
    gram_keys.sort_unstable();
    gram_keys.dedup();

    let candidate_blocks: Option<Vec<u32>> = if !gram_keys.is_empty() {
        let mut lookup_count = db.prepare("SELECT count FROM block_grams WHERE gram = ?1")?;
        let mut ranked = Vec::with_capacity(gram_keys.len());
        for g in gram_keys {
            if check_stop()? {
                return Ok(());
            }
            let Some(cnt) = lookup_count
                .query_row([g], |r| r.get::<_, u64>(0))
                .optional()?
            else {
                return Ok(());
            };
            ranked.push((cnt, g));
        }
        ranked.sort_unstable();
        ranked.truncate(MAX_INTERSECT_GRAMS);
        let mut lookup_blocks = db.prepare("SELECT blocks FROM block_grams WHERE gram = ?1")?;
        let mut surviving = Vec::new();
        let mut next_list = Vec::new();
        for (idx, (_, g)) in ranked.into_iter().enumerate() {
            if check_stop()? {
                return Ok(());
            }
            let blob: Vec<u8> = lookup_blocks.query_row([g], |r| r.get(0))?;
            if idx == 0 {
                decode_block_list(&blob, &mut surviving)?;
            } else {
                decode_block_list(&blob, &mut next_list)?;
                intersect_sorted_u32(&mut surviving, &next_list);
                if surviving.is_empty() {
                    return Ok(());
                }
            }
        }
        Some(surviving)
    } else {
        None
    };

    // 3. Stream and decompress surviving blocks, scanning entries in-place.
    let mut raw_buf = Vec::with_capacity(64 * 1024);
    let mut name_buf = Vec::with_capacity(256);
    let mut scan_block =
        |first_id: u64, blob: &[u8], check_stop: &mut dyn FnMut() -> Result<bool>| -> Result<bool> {
            decompress_block_bytes(blob, &mut raw_buf)?;
            let mut pos = 0;
            let count = get_uvarint(&raw_buf, &mut pos)? as usize;
            if count == 0 || count > FILE_BLOCK_ENTRIES * 2 {
                return Err(invalid("Invalid entry count in packed block").into());
            }
            let mut prev_parent = 0u64;
            name_buf.clear();
            for i in 0..count {
                if i & 255 == 0 && check_stop()? {
                    return Ok(false);
                }
                let pdelta = get_uvarint(&raw_buf, &mut pos)?;
                let parent = prev_parent
                    .checked_add(pdelta)
                    .ok_or_else(|| invalid("Parent overflow in packed block"))?;
                prev_parent = parent;
                let &lcp_u8 = raw_buf
                    .get(pos)
                    .ok_or_else(|| invalid("Truncated lcp in packed block"))?;
                pos += 1;
                let lcp = usize::from(lcp_u8);
                if lcp > name_buf.len() {
                    return Err(invalid("Invalid prefix length in packed block").into());
                }
                let suffix_len = get_uvarint(&raw_buf, &mut pos)? as usize;
                let suffix_end = pos
                    .checked_add(suffix_len)
                    .filter(|&e| e <= raw_buf.len())
                    .ok_or_else(|| invalid("Truncated filename in packed block"))?;
                name_buf.truncate(lcp);
                name_buf.extend_from_slice(&raw_buf[pos..suffix_end]);
                pos = suffix_end;
                let attributes = u32::try_from(get_uvarint(&raw_buf, &mut pos)?)
                    .map_err(|_| invalid("Invalid attributes in packed block"))?;
                let id = first_id + i as u64;
                if tombstones.contains(&id) || overridden.contains(&id) {
                    continue;
                }
                let matched = if finders.is_empty() {
                    true
                } else if name_buf.is_ascii() {
                    if any_non_ascii_term || name_buf.len() < max_term_len {
                        false
                    } else {
                        ascii_matchers.iter().all(|m| m.matches(&name_buf))
                    }
                } else {
                    fold_raw_into(&name_buf, &mut fold_buf)?;
                    finders.iter().all(|f| f.find(&fold_buf).is_some())
                };
                if matched {
                    let node = Node {
                        id,
                        parent,
                        name: decode_compact_name(&name_buf)?,
                        attributes,
                    };
                    if !offer(node, &mut paths)? {
                        return Ok(false);
                    }
                }
            }
            Ok(true)
        };

    let mut compressed_buf = Vec::with_capacity(32 * 1024);
    if let Some(blocks) = candidate_blocks {
        if bloom_checks.is_empty() && blocks.len() * 2 >= meta.total_blocks as usize {
            // Sequential table scan avoids thousands of random B-tree lookups when most blocks match.
            let mut fetch = db.prepare("SELECT block_id, first_id, data FROM node_blocks ORDER BY block_id")?;
            let mut rows = fetch.query([])?;
            let mut cursor = 0usize;
            while let Some(row) = rows.next()? {
                if check_stop()? {
                    return Ok(());
                }
                let block_id = row.get::<_, i64>(0)? as u32;
                while cursor < blocks.len() && blocks[cursor] < block_id {
                    cursor += 1;
                }
                if cursor >= blocks.len() {
                    break;
                }
                if blocks[cursor] != block_id {
                    continue;
                }
                cursor += 1;
                let first_id = row.get::<_, i64>(1)? as u64;
                compressed_buf.clear();
                compressed_buf.extend_from_slice(row.get_ref(2)?.as_blob()?);
                if !scan_block(first_id, &compressed_buf, &mut check_stop)? {
                    return Ok(());
                }
            }
        } else {
            let mut fetch_bloom = (!bloom_checks.is_empty())
                .then(|| db.prepare("SELECT bloom FROM block_bloom WHERE block_id = ?1"))
                .transpose()?;
            let mut fetch = db.prepare("SELECT first_id, data FROM node_blocks WHERE block_id = ?1")?;
            for block_id in blocks {
                if check_stop()? {
                    return Ok(());
                }
                if let Some(stmt) = &mut fetch_bloom {
                    let passes = stmt
                        .query_row([i64::from(block_id)], |r| {
                            Ok(bloom_matches_checks(r.get_ref(0)?.as_blob()?, &bloom_checks))
                        })
                        .optional()?
                        .unwrap_or(true);
                    if !passes {
                        continue;
                    }
                }
                let Some(first_id) = fetch
                    .query_row([i64::from(block_id)], |r| {
                        let fid = r.get::<_, i64>(0)? as u64;
                        compressed_buf.clear();
                        compressed_buf.extend_from_slice(r.get_ref(1)?.as_blob()?);
                        Ok(fid)
                    })
                    .optional()?
                else {
                    continue;
                };
                if !scan_block(first_id, &compressed_buf, &mut check_stop)? {
                    return Ok(());
                }
            }
        }
    } else {
        let mut fetch = db.prepare("SELECT first_id, data FROM node_blocks ORDER BY block_id")?;
        let mut rows = fetch.query([])?;
        while let Some(row) = rows.next()? {
            if check_stop()? {
                return Ok(());
            }
            let first_id = row.get::<_, i64>(0)? as u64;
            compressed_buf.clear();
            compressed_buf.extend_from_slice(row.get_ref(1)?.as_blob()?);
            if !scan_block(first_id, &compressed_buf, &mut check_stop)? {
                return Ok(());
            }
        }
    }
    Ok(())
}

/// Incremental lookup helper over `node_blocks` for `Writer` reconciliation.
pub(super) struct PackedLookup<'db> {
    meta: PackedMeta,
    prev_block: Statement<'db>,
    scan_blocks: Statement<'db>,
    cache: BlockCache,
}

impl<'db> PackedLookup<'db> {
    pub(super) fn new(db: &'db Connection) -> Result<Self> {
        let meta = load_meta(db)?;
        Ok(Self {
            meta,
            prev_block: db.prepare(
                "SELECT block_id FROM node_blocks
                 WHERE is_file = ?1 AND first_parent < ?2
                 ORDER BY first_parent DESC, block_id DESC LIMIT 1",
            )?,
            scan_blocks: db.prepare(
                "SELECT block_id, first_id, first_parent, last_parent, data
                 FROM node_blocks
                 WHERE block_id >= ?1 AND block_id < ?2
                 ORDER BY block_id",
            )?,
            cache: BlockCache::new(),
        })
    }

    pub(super) fn max_packed_id(&self) -> u64 {
        self.meta.max_packed_id
    }

    /// Find all packed blocks (dir or file section) whose parent range may include `parent`.
    fn visit_parent_section(
        &mut self,
        is_file: bool,
        parent: u64,
        mut f: impl FnMut(&DecodedBlock) -> Result<bool>,
    ) -> Result<bool> {
        let (sec_start, sec_end) = if is_file {
            (self.meta.dir_blocks_end, self.meta.total_blocks)
        } else {
            (0, self.meta.dir_blocks_end)
        };
        if sec_start >= sec_end {
            return Ok(true);
        }
        let start_block = self
            .prev_block
            .query_row(params![i64::from(is_file), parent as i64], |r| {
                Ok(r.get::<_, i64>(0)? as u32)
            })
            .optional()?
            .unwrap_or(sec_start);
        // Earlier rows can evict a later hit. Resolve each block while its
        // SQLite row is live, so a miss always has access to the original data.
        let mut rows = self.scan_blocks.query(params![i64::from(start_block), i64::from(sec_end)])?;
        while let Some(row) = rows.next()? {
            let first_parent = row.get::<_, i64>(2)? as u64;
            if first_parent > parent {
                break;
            }
            let last_parent = row.get::<_, i64>(3)? as u64;
            if last_parent < parent {
                continue;
            }
            let block_id = row.get::<_, i64>(0)? as u32;
            let first_id = row.get::<_, i64>(1)? as u64;
            let blk = self.cache.get_or_load(block_id, first_id, || Ok(row.get(4)?))?;
            if !f(blk)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub(super) fn find_child(
        &mut self,
        parent: u64,
        name: &[u8],
        tombstones: &HashSet<u64>,
    ) -> Result<Option<(u64, u32)>> {
        if self.meta.total_blocks == 0 || parent > self.meta.max_packed_id {
            return Ok(None);
        }
        let mut found = None;
        for is_file in [true, false] {
            self.visit_parent_section(is_file, parent, |blk| {
                let start = blk.entries.partition_point(|e| e.parent < parent);
                let end = blk.entries[start..]
                    .partition_point(|e| e.parent == parent)
                    + start;
                if start < end {
                    let slice = &blk.entries[start..end];
                    if let Ok(rel) = slice.binary_search_by(|e| {
                        let n = &blk.names[e.name_off as usize..(e.name_off + e.name_len) as usize];
                        n.cmp(name)
                    }) {
                        let idx = start + rel;
                        let id = blk.first_id + idx as u64;
                        if !tombstones.contains(&id) {
                            found = Some((id, blk.entries[idx].attributes));
                            return Ok(false);
                        }
                    }
                }
                Ok(true)
            })?;
            if found.is_some() {
                break;
            }
        }
        Ok(found)
    }

    pub(super) fn visit_children(
        &mut self,
        parent: u64,
        tombstones: &HashSet<u64>,
        mut cb: impl FnMut(&[u8], u64, u32) -> Result<bool>,
    ) -> Result<()> {
        if self.meta.total_blocks == 0 || parent > self.meta.max_packed_id {
            return Ok(());
        }
        for is_file in [false, true] {
            let keep_going = self.visit_parent_section(is_file, parent, |blk| {
                let start = blk.entries.partition_point(|e| e.parent < parent);
                let end = blk.entries[start..]
                    .partition_point(|e| e.parent == parent)
                    + start;
                for idx in start..end {
                    let id = blk.first_id + idx as u64;
                    if tombstones.contains(&id) {
                        continue;
                    }
                    let e = blk.entries[idx];
                    let name = &blk.names[e.name_off as usize..(e.name_off + e.name_len) as usize];
                    if !cb(name, id, e.attributes)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            })?;
            if !keep_going {
                break;
            }
        }
        Ok(())
    }
}

/// Stream every currently live node `(id, parent, raw_name, attributes)` across
/// `node_blocks` (excluding tombstones & live overrides) + `live_nodes`.
pub(super) fn for_each_live_node(
    db: &Connection,
    mut checkpoint: impl FnMut() -> Result<()>,
    mut cb: impl FnMut(u64, u64, &[u8], u32) -> Result<()>,
) -> Result<()> {
    let meta = load_meta(db)?;
    let tombstones = load_tombstones(db)?;
    let mut overridden = HashSet::new();
    let mut seen = 0usize;
    {
        let mut stmt = db.prepare("SELECT id, parent, name, attributes FROM live_nodes ORDER BY id")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            if seen.is_multiple_of(4096) {
                checkpoint()?;
            }
            seen += 1;
            let id = row.get::<_, i64>(0)? as u64;
            if id <= meta.max_packed_id {
                overridden.insert(id);
            }
            if tombstones.contains(&id) {
                continue;
            }
            cb(
                id,
                row.get::<_, i64>(1)? as u64,
                row.get_ref(2)?.as_blob()?,
                row.get(3)?,
            )?;
        }
    }
    if meta.total_blocks == 0 {
        return Ok(());
    }
    let mut raw_buf = Vec::with_capacity(64 * 1024);
    let mut name_buf = Vec::with_capacity(256);
    let mut stmt = db.prepare("SELECT first_id, data FROM node_blocks ORDER BY block_id")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        checkpoint()?;
        let first_id = row.get::<_, i64>(0)? as u64;
        let blob = row.get_ref(1)?.as_blob()?;
        decompress_block_bytes(blob, &mut raw_buf)?;
        let mut pos = 0;
        let count = get_uvarint(&raw_buf, &mut pos)? as usize;
        let mut prev_parent = 0u64;
        name_buf.clear();
        for i in 0..count {
            let pdelta = get_uvarint(&raw_buf, &mut pos)?;
            let parent = prev_parent
                .checked_add(pdelta)
                .ok_or_else(|| invalid("Parent overflow in packed block"))?;
            prev_parent = parent;
            let lcp = usize::from(*raw_buf.get(pos).ok_or_else(|| invalid("Truncated lcp"))?);
            pos += 1;
            let suffix_len = get_uvarint(&raw_buf, &mut pos)? as usize;
            let suffix_end = pos + suffix_len;
            if lcp > name_buf.len() || suffix_end > raw_buf.len() {
                return Err(invalid("Corrupt packed block entry").into());
            }
            name_buf.truncate(lcp);
            name_buf.extend_from_slice(&raw_buf[pos..suffix_end]);
            pos = suffix_end;
            let attributes = u32::try_from(get_uvarint(&raw_buf, &mut pos)?)
                .map_err(|_| invalid("Invalid attributes"))?;
            let id = first_id + i as u64;
            if tombstones.contains(&id) || overridden.contains(&id) {
                continue;
            }
            cb(id, parent, &name_buf, attributes)?;
        }
    }
    Ok(())
}

struct GramAcc {
    last_plus_1: u32,
    count: u32,
    gaps: Vec<u8>,
}

struct GramIndexBuilder {
    grams: HashMap<i64, GramAcc>,
    block_seen: HashSet<i64>,
    fold_buf: Vec<u8>,
    bloom: Box<[u8; BLOOM_BYTES]>,
    bloom_has_bits: bool,
}

impl GramIndexBuilder {
    fn new() -> Self {
        Self {
            grams: HashMap::new(),
            block_seen: HashSet::with_capacity(4096),
            fold_buf: Vec::with_capacity(256),
            bloom: Box::new([0u8; BLOOM_BYTES]),
            bloom_has_bits: false,
        }
    }

    fn record_name(&mut self, raw_name: &[u8]) -> Result<()> {
        fold_raw_into(raw_name, &mut self.fold_buf)?;
        let bytes = &self.fold_buf;
        for w in bytes.windows(2) {
            self.block_seen
                .insert(i64::from(u16::from_be_bytes([w[0], w[1]])));
        }
        for w in bytes.windows(3) {
            let g3 = GRAM3_FLAG
                | (i64::from(w[0]) << 16)
                | (i64::from(w[1]) << 8)
                | i64::from(w[2]);
            self.block_seen.insert(g3);
        }
        if bytes.len() >= 4 {
            bloom_set_4grams(&mut self.bloom, bytes);
            self.bloom_has_bits = true;
        }
        Ok(())
    }

    fn flush_block(
        &mut self,
        block_id: u32,
        entry_count: usize,
        bloom_insert: &mut Statement<'_>,
    ) -> Result<()> {
        let next = block_id + 1;
        for gram in self.block_seen.drain() {
            let entry = self.grams.entry(gram).or_insert_with(|| GramAcc {
                last_plus_1: 0,
                count: 0,
                gaps: Vec::new(),
            });
            let gap = next - entry.last_plus_1;
            debug_assert!(gap > 0);
            put_uvarint(&mut entry.gaps, u64::from(gap));
            entry.last_plus_1 = next;
            entry.count += 1;
        }
        if self.bloom_has_bits && entry_count >= BLOOM_MIN_ENTRIES {
            bloom_insert.execute(params![i64::from(block_id), self.bloom.as_slice()])?;
        }
        if self.bloom_has_bits {
            self.bloom.fill(0);
            self.bloom_has_bits = false;
        }
        Ok(())
    }

    fn record_precomputed_block(&mut self, block_id: u32, grams: &[i64]) {
        let next = block_id + 1;
        for &gram in grams {
            let entry = self.grams.entry(gram).or_insert_with(|| GramAcc {
                last_plus_1: 0,
                count: 0,
                gaps: Vec::new(),
            });
            let gap = next - entry.last_plus_1;
            debug_assert!(gap > 0);
            put_uvarint(&mut entry.gaps, u64::from(gap));
            entry.last_plus_1 = next;
            entry.count += 1;
        }
    }

    fn write_to(self, db: &Connection, total_blocks: u32, mut checkpoint: impl FnMut() -> Result<()>) -> Result<()> {
        let mut items: Vec<(i64, GramAcc)> = self.grams.into_iter().collect();
        items.sort_unstable_by_key(|(g, _)| *g);
        let mut insert = db.prepare("INSERT INTO block_grams (gram, count, blocks) VALUES (?1, ?2, ?3)")?;
        let mut encoded = Vec::with_capacity(512);
        for (idx, (gram, acc)) in items.into_iter().enumerate() {
            if idx.is_multiple_of(2048) {
                checkpoint()?;
            }
            encode_block_list(&acc.gaps, acc.count, total_blocks, &mut encoded)?;
            insert.execute(params![gram, i64::from(acc.count), &encoded])?;
        }
        Ok(())
    }
}

struct BlockEmitter<'db> {
    insert: Statement<'db>,
    bloom_insert: Statement<'db>,
    grams: GramIndexBuilder,
    block_id: u32,
    next_id: u64,
    is_file: bool,
    max_entries: usize,
    pending_count: usize,
    first_id: u64,
    first_parent: u64,
    last_parent: u64,
    prev_parent: u64,
    prev_name: Vec<u8>,
    raw_entries: Vec<u8>,
    block_buf: Vec<u8>,
    compressed: Vec<u8>,
}

impl<'db> BlockEmitter<'db> {
    fn new(db: &'db Connection) -> Result<Self> {
        Ok(Self {
            insert: db.prepare(
                "INSERT INTO node_blocks (block_id, is_file, first_id, last_id, first_parent, last_parent, data)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?,
            bloom_insert: db.prepare(
                "INSERT INTO block_bloom (block_id, bloom) VALUES (?1, ?2)",
            )?,
            grams: GramIndexBuilder::new(),
            block_id: 0,
            next_id: ROOT_ID + 1,
            is_file: false,
            max_entries: DIR_BLOCK_ENTRIES,
            pending_count: 0,
            first_id: 0,
            first_parent: 0,
            last_parent: 0,
            prev_parent: 0,
            prev_name: Vec::with_capacity(256),
            raw_entries: Vec::with_capacity(64 * 1024),
            block_buf: Vec::with_capacity(64 * 1024),
            compressed: Vec::with_capacity(32 * 1024),
        })
    }

    fn begin_files(&mut self) -> Result<u32> {
        self.flush()?;
        self.is_file = true;
        self.max_entries = FILE_BLOCK_ENTRIES;
        Ok(self.block_id)
    }

    fn push(&mut self, parent: u64, name: &[u8], attributes: u32) -> Result<u64> {
        if self.pending_count >= self.max_entries {
            self.flush()?;
        }
        let id = self.next_id;
        self.next_id = self
            .next_id
            .checked_add(1)
            .ok_or("Native index has exhausted its node IDs")?;
        if self.pending_count == 0 {
            self.first_id = id;
            self.first_parent = parent;
            self.prev_parent = 0;
            self.prev_name.clear();
            self.raw_entries.clear();
        }
        let pdelta = parent
            .checked_sub(self.prev_parent)
            .ok_or("Packed emitter received unsorted parent")?;
        self.prev_parent = parent;
        self.last_parent = parent;

        let max_lcp = self.prev_name.len().min(name.len()).min(255);
        let mut lcp = 0usize;
        while lcp < max_lcp && self.prev_name[lcp] == name[lcp] {
            lcp += 1;
        }
        let suffix = &name[lcp..];
        put_uvarint(&mut self.raw_entries, pdelta);
        self.raw_entries.push(lcp as u8);
        put_uvarint(&mut self.raw_entries, suffix.len() as u64);
        self.raw_entries.extend_from_slice(suffix);
        put_uvarint(&mut self.raw_entries, u64::from(attributes));

        self.prev_name.truncate(lcp);
        self.prev_name.extend_from_slice(suffix);
        self.grams.record_name(name)?;
        self.pending_count += 1;
        Ok(id)
    }

    fn flush(&mut self) -> Result<()> {
        if self.pending_count == 0 {
            return Ok(());
        }
        self.block_buf.clear();
        put_uvarint(&mut self.block_buf, self.pending_count as u64);
        self.block_buf.extend_from_slice(&self.raw_entries);
        compress_block_bytes(&self.block_buf, &mut self.compressed)?;
        let last_id = self.first_id + self.pending_count as u64 - 1;
        self.insert.execute(params![
            i64::from(self.block_id),
            i64::from(self.is_file),
            self.first_id as i64,
            last_id as i64,
            self.first_parent as i64,
            self.last_parent as i64,
            &self.compressed,
        ])?;
        self.grams
            .flush_block(self.block_id, self.pending_count, &mut self.bloom_insert)?;
        self.block_id += 1;
        self.pending_count = 0;
        Ok(())
    }

    fn write_preencoded_block(
        &mut self,
        block: &PreencodedFileBlock,
    ) -> Result<()> {
        debug_assert_eq!(self.pending_count, 0);
        debug_assert!(self.is_file);
        self.insert.execute(params![
            i64::from(block.block_id),
            1i64,
            block.first_id as i64,
            block.last_id as i64,
            block.first_parent as i64,
            block.last_parent as i64,
            &block.compressed,
        ])?;
        if let Some(bloom) = &block.bloom {
            self.bloom_insert
                .execute(params![i64::from(block.block_id), bloom.as_slice()])?;
        }
        self.grams
            .record_precomputed_block(block.block_id, &block.grams);
        self.block_id = block.block_id + 1;
        self.next_id = block.last_id + 1;
        Ok(())
    }

    fn finish(mut self, db: &Connection, checkpoint: impl FnMut() -> Result<()>) -> Result<PackedMeta> {
        self.flush()?;
        let total_blocks = self.block_id;
        let max_packed_id = self.next_id - 1;
        let dir_blocks_end = if self.is_file {
            // Recorded by caller via begin_files(); return placeholder 0 here and let caller store.
            0
        } else {
            total_blocks
        };
        self.grams.write_to(db, total_blocks, checkpoint)?;
        Ok(PackedMeta {
            dir_blocks_end,
            max_packed_id,
            total_blocks,
        })
    }
}

struct PreencodedFileBlock {
    block_id: u32,
    first_id: u64,
    last_id: u64,
    first_parent: u64,
    last_parent: u64,
    compressed: Vec<u8>,
    bloom: Option<Box<[u8; BLOOM_BYTES]>>,
    grams: Vec<i64>,
}

#[derive(Clone, Copy)]
struct OrderedFileEntry {
    parent: u32,
    name_off: u32,
    name_len: u32,
    attributes: u32,
}

fn encode_file_block_slice(
    block_id: u32,
    first_id: u64,
    slice: &[OrderedFileEntry],
    file_names: &[u8],
    raw_entries: &mut Vec<u8>,
    block_buf: &mut Vec<u8>,
    prev_name: &mut Vec<u8>,
    fold_buf: &mut Vec<u8>,
    seen_grams: &mut HashSet<i64>,
) -> Result<PreencodedFileBlock> {
    raw_entries.clear();
    prev_name.clear();
    seen_grams.clear();
    let count = slice.len();
    let first_parent = u64::from(slice[0].parent);
    let last_parent = u64::from(slice[count - 1].parent);
    let mut prev_parent = 0u64;
    let use_bloom = count >= BLOOM_MIN_ENTRIES;
    let mut bloom = use_bloom.then(|| Box::new([0u8; BLOOM_BYTES]));
    let mut bloom_has_bits = false;

    for entry in slice {
        let parent = u64::from(entry.parent);
        let pdelta = parent
            .checked_sub(prev_parent)
            .ok_or("Packed emitter received unsorted parent")?;
        prev_parent = parent;
        let name = &file_names[entry.name_off as usize..(entry.name_off + entry.name_len) as usize];
        let max_lcp = prev_name.len().min(name.len()).min(255);
        let mut lcp = 0usize;
        while lcp < max_lcp && prev_name[lcp] == name[lcp] {
            lcp += 1;
        }
        let suffix = &name[lcp..];
        put_uvarint(raw_entries, pdelta);
        raw_entries.push(lcp as u8);
        put_uvarint(raw_entries, suffix.len() as u64);
        raw_entries.extend_from_slice(suffix);
        put_uvarint(raw_entries, u64::from(entry.attributes));
        prev_name.truncate(lcp);
        prev_name.extend_from_slice(suffix);

        fold_raw_into(name, fold_buf)?;
        let bytes = fold_buf.as_slice();
        for w in bytes.windows(2) {
            seen_grams.insert(i64::from(u16::from_be_bytes([w[0], w[1]])));
        }
        for w in bytes.windows(3) {
            let g3 = GRAM3_FLAG
                | (i64::from(w[0]) << 16)
                | (i64::from(w[1]) << 8)
                | i64::from(w[2]);
            seen_grams.insert(g3);
        }
        if let Some(b) = bloom.as_deref_mut()
            && bytes.len() >= 4
        {
            bloom_set_4grams(b, bytes);
            bloom_has_bits = true;
        }
    }

    block_buf.clear();
    put_uvarint(block_buf, count as u64);
    block_buf.extend_from_slice(raw_entries);
    let mut compressed = Vec::with_capacity(block_buf.len() / 2 + 64);
    compress_block_bytes(block_buf, &mut compressed)?;
    let grams: Vec<i64> = seen_grams.drain().collect();
    Ok(PreencodedFileBlock {
        block_id,
        first_id,
        last_id: first_id + count as u64 - 1,
        first_parent,
        last_parent,
        compressed,
        bloom: bloom.filter(|_| bloom_has_bits),
        grams,
    })
}

/// Write compressed `(frn -> packed_dir_id)` lookup blocks (`dir_frn_blocks`) for O(1)
/// USN parent-FRN resolution with zero `OpenFileById` syscalls.
pub(super) fn write_dir_frn_blocks(
    db: &Connection,
    pairs: &mut [(u64, u64)],
    mut checkpoint: impl FnMut() -> Result<()>,
) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS dir_frn_blocks (
            first_frn INTEGER PRIMARY KEY,
            data BLOB NOT NULL
         ) STRICT;
         DELETE FROM dir_frn_blocks;",
    )?;
    if pairs.is_empty() {
        return Ok(());
    }
    pairs.sort_unstable_by_key(|&(frn, _)| frn);
    let mut insert = db.prepare("INSERT INTO dir_frn_blocks (first_frn, data) VALUES (?1, ?2)")?;
    let mut raw = Vec::with_capacity(32 * 1024);
    let mut compressed = Vec::with_capacity(16 * 1024);
    for (idx, chunk) in pairs.chunks(DIR_FRN_BLOCK_ENTRIES).enumerate() {
        if idx.is_multiple_of(16) {
            checkpoint()?;
        }
        raw.clear();
        let first_frn = chunk[0].0;
        put_uvarint(&mut raw, chunk.len() as u64);
        let mut prev_frn = first_frn;
        for (i, &(frn, node_id)) in chunk.iter().enumerate() {
            let delta = if i == 0 { 0 } else { frn - prev_frn };
            prev_frn = frn;
            put_uvarint(&mut raw, delta);
            put_uvarint(&mut raw, node_id);
        }
        compress_block_bytes(&raw, &mut compressed)?;
        insert.execute(params![first_frn as i64, &compressed])?;
    }
    Ok(())
}

fn decode_dir_frn_block(first_frn: u64, blob: &[u8], scratch: &mut Vec<u8>) -> io::Result<Vec<(u64, u64)>> {
    decompress_block_bytes(blob, scratch)?;
    let mut pos = 0usize;
    let count = get_uvarint(scratch, &mut pos)? as usize;
    if count > DIR_FRN_BLOCK_ENTRIES * 2 {
        return Err(invalid("Invalid dir_frn_blocks entry count"));
    }
    let mut out = Vec::with_capacity(count);
    let mut cur_frn = first_frn;
    for _ in 0..count {
        let delta = get_uvarint(scratch, &mut pos)?;
        cur_frn = cur_frn
            .checked_add(delta)
            .ok_or_else(|| invalid("Overflow FRN in dir_frn_blocks"))?;
        let node_id = get_uvarint(scratch, &mut pos)?;
        out.push((cur_frn, node_id));
    }
    Ok(out)
}

/// Read all persisted `(packed_dir_id -> frn)` entries before background compaction so
/// Load all `(packed_node_id -> frn)` pairs from `dir_frn_blocks` and `live_dir_frns` so
/// directory FRN mappings survive compaction without a full MFT rebuild.
fn load_dir_frns_by_node(db: &Connection) -> Result<HashMap<u64, u64>> {
    let mut map = HashMap::new();
    let has_blocks: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='dir_frn_blocks')",
        [],
        |r| r.get(0),
    )?;
    if has_blocks {
        let mut stmt = db.prepare("SELECT first_frn, data FROM dir_frn_blocks ORDER BY first_frn")?;
        let mut rows = stmt.query([])?;
        let mut scratch = Vec::with_capacity(32 * 1024);
        while let Some(row) = rows.next()? {
            let first_frn = row.get::<_, i64>(0)? as u64;
            let blob = row.get_ref(1)?.as_blob()?;
            for (frn, node_id) in decode_dir_frn_block(first_frn, blob, &mut scratch)? {
                map.insert(node_id, frn);
            }
        }
    }
    let has_live: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='live_dir_frns')",
        [],
        |r| r.get(0),
    )?;
    if has_live {
        let mut stmt = db.prepare("SELECT frn, node_id FROM live_dir_frns")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let frn = row.get::<_, i64>(0)? as u64;
            let node_id = row.get::<_, i64>(1)? as u64;
            map.insert(node_id, frn);
        }
    }
    Ok(map)
}

/// Fast, bounded-memory lookup from NTFS directory `FRN` -> `node_id` -> full `PathBuf`.
pub(super) struct DirFrnPathResolver<'db, 'state> {
    has_table: bool,
    fetch_live_frn: Option<Statement<'db>>,
    fetch_frn_block: Option<Statement<'db>>,
    frn_cache: Vec<(u64, u64, Vec<(u64, u64)>)>,
    frn_clock: u64,
    scratch: Vec<u8>,
    paths: PackedParentPaths<'db, 'state>,
}

impl<'db, 'state> DirFrnPathResolver<'db, 'state> {
    pub(super) fn new(
        db: &'db Connection,
        state: &'state State,
        tombstones: &'state HashSet<u64>,
    ) -> Result<Self> {
        let meta = load_meta(db)?;
        let has_table: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='dir_frn_blocks')",
            [],
            |r| r.get(0),
        )?;
        let has_blocks = has_table
            && db
                .query_row("SELECT EXISTS(SELECT 1 FROM dir_frn_blocks)", [], |r| {
                    r.get::<_, bool>(0)
                })
                .unwrap_or(false);
        let has_live_frns: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='live_dir_frns')",
            [],
            |r| r.get(0),
        )?;
        let fetch_live_frn = has_live_frns
            .then(|| db.prepare("SELECT node_id FROM live_dir_frns WHERE frn = ?1"))
            .transpose()?;
        let fetch_frn_block = has_blocks
            .then(|| {
                db.prepare(
                    "SELECT first_frn, data FROM dir_frn_blocks
                     WHERE first_frn <= ?1 ORDER BY first_frn DESC LIMIT 1",
                )
            })
            .transpose()?;
        let mut paths = PackedParentPaths::new(db, state, tombstones, meta.dir_blocks_end)?;
        let has_live: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM live_nodes)",
            [],
            |r| r.get(0),
        )?;
        paths.has_live_nodes = has_live;
        Ok(Self {
            has_table: has_blocks,
            fetch_live_frn,
            fetch_frn_block,
            frn_cache: Vec::with_capacity(16),
            frn_clock: 0,
            scratch: Vec::with_capacity(32 * 1024),
            paths,
        })
    }

    pub(super) fn has_frn_index(&self) -> bool {
        self.has_table
    }

    pub(super) fn lookup_node_id(&mut self, frn: u64) -> Result<Option<u64>> {
        if let Some(stmt) = &mut self.fetch_live_frn
            && let Some(node_id) = stmt
                .query_row([frn as i64], |r| Ok(r.get::<_, i64>(0)? as u64))
                .optional()?
        {
            return Ok(Some(node_id));
        }
        let Some(stmt) = &mut self.fetch_frn_block else {
            return Ok(None);
        };
        for (_, tick, entries) in &mut self.frn_cache {
            if let (Some(first), Some(last)) = (entries.first(), entries.last())
                && frn >= first.0
                && frn <= last.0
            {
                self.frn_clock = self.frn_clock.wrapping_add(1);
                *tick = self.frn_clock;
                return Ok(entries
                    .binary_search_by_key(&frn, |&(f, _)| f)
                    .ok()
                    .map(|idx| entries[idx].1));
            }
        }
        let Some((first_frn, blob)) = stmt
            .query_row([frn as i64], |r| {
                Ok((r.get::<_, i64>(0)? as u64, r.get::<_, Vec<u8>>(1)?))
            })
            .optional()?
        else {
            return Ok(None);
        };
        let entries = decode_dir_frn_block(first_frn, &blob, &mut self.scratch)?;
        let found = entries
            .binary_search_by_key(&frn, |&(f, _)| f)
            .ok()
            .map(|idx| entries[idx].1);
        self.frn_clock = self.frn_clock.wrapping_add(1);
        if self.frn_cache.len() < 16 {
            self.frn_cache.push((first_frn, self.frn_clock, entries));
        } else if let Some((victim, _)) = self
            .frn_cache
            .iter()
            .enumerate()
            .min_by_key(|(_, (_, t, _))| *t)
        {
            self.frn_cache[victim] = (first_frn, self.frn_clock, entries);
        }
        Ok(found)
    }

    pub(super) fn resolve_dir_path(&mut self, frn: u64) -> Result<Option<PathBuf>> {
        let Some(node_id) = self.lookup_node_id(frn)? else {
            return Ok(None);
        };
        Ok(self.paths.parent_path(node_id)?.map(|c| c.path))
    }
}

struct BuildDir {
    old_id: u64,
    old_parent: u64,
    name_off: u32,
    name_len: u32,
    attributes: u32,
}

#[derive(Clone, Copy)]
struct BuildFile {
    parent: u64,
    name_off: u32,
    name_len: u32,
    attributes: u32,
}

/// High-throughput memory-bounded builder for fresh v7/MFT builds and compaction.
/// Uses O(N) counting sort + multi-core wave-based LZ4/Bloom/Gram packing in RAM
/// (up to `PACK_INMEM_FILE_BYTES`), eliminating SQLite temp-table spill on volumes
/// up to ~10M files while preserving automatic spill safety on extreme volumes.
pub(super) struct PackedBuilder<'db> {
    db: &'db Connection,
    dirs: Vec<BuildDir>,
    dir_names: Vec<u8>,
    files: Vec<BuildFile>,
    file_names: Vec<u8>,
    spilled_insert: Option<Statement<'db>>,
    next_temp_id: u64,
    root_old_id: u64,
    track_dir_frns: bool,
    allow_duplicate_skip: bool,
    preserved_frns_by_old_id: Option<HashMap<u64, u64>>,
    root_key: Option<String>,
    excluded_keys: Vec<String>,
    sqlite_temp_key: Option<String>,
}

impl<'db> PackedBuilder<'db> {
    pub(super) fn new(db: &'db Connection) -> Self {
        Self {
            db,
            dirs: Vec::new(),
            dir_names: Vec::new(),
            files: Vec::new(),
            file_names: Vec::new(),
            spilled_insert: None,
            next_temp_id: ROOT_ID + 1,
            root_old_id: ROOT_ID,
            track_dir_frns: false,
            allow_duplicate_skip: false,
            preserved_frns_by_old_id: None,
            root_key: None,
            excluded_keys: Vec::new(),
            sqlite_temp_key: None,
        }
    }

    /// Configure builder for direct NTFS MFT ingestion:
    /// - `root_frn` is mapped to `ROOT_ID`
    /// - every BFS-reachable directory's `(frn -> packed_dir_id)` is persisted into `dir_frn_blocks`
    /// - rare mid-scan duplicate names are safely skipped (USN replay catches up right after).
    pub(super) fn configure_mft(&mut self, root_frn: u64) {
        self.root_old_id = root_frn;
        self.track_dir_frns = true;
        self.allow_duplicate_skip = true;
    }

    /// Exclude specified lowercase path prefixes and SQLite temp files (`etilqs_*`)
    /// directly during BFS with zero overhead on unrelated branches.
    pub(super) fn set_exclusions(
        &mut self,
        root_key: String,
        excluded_keys: Vec<String>,
        sqlite_temp_key: Option<String>,
    ) {
        self.root_key = Some(root_key);
        self.excluded_keys = excluded_keys;
        self.sqlite_temp_key = sqlite_temp_key;
    }

    pub(super) fn add(&mut self, parent: u64, raw_name: &[u8], attributes: u32) -> Result<u64> {
        let id = self.next_temp_id;
        self.next_temp_id = self
            .next_temp_id
            .checked_add(1)
            .ok_or("Native index has exhausted its node IDs")?;
        self.add_with_id(id, parent, raw_name, attributes)?;
        Ok(id)
    }

    pub(super) fn add_with_id(
        &mut self,
        id: u64,
        parent: u64,
        raw_name: &[u8],
        attributes: u32,
    ) -> Result<()> {
        if attributes & DIRECTORY != 0 {
            let name_off = u32::try_from(self.dir_names.len())
                .map_err(|_| "Directory name buffer exceeded 4 GiB")?;
            let name_len = u32::try_from(raw_name.len())?;
            self.dir_names.extend_from_slice(raw_name);
            self.dirs.push(BuildDir {
                old_id: id,
                old_parent: parent,
                name_off,
                name_len,
                attributes,
            });
            return Ok(());
        }
        if let Some(insert) = &mut self.spilled_insert {
            insert.execute(params![parent as i64, raw_name, attributes])?;
            return Ok(());
        }
        let approx_bytes = self.files.len() * size_of::<BuildFile>() + self.file_names.len();
        if approx_bytes + raw_name.len() + size_of::<BuildFile>() > PACK_INMEM_FILE_BYTES {
            self.spill_files()?;
            self.spilled_insert
                .as_mut()
                .expect("spilled temp table")
                .execute(params![parent as i64, raw_name, attributes])?;
            return Ok(());
        }
        let name_off = u32::try_from(self.file_names.len())
            .map_err(|_| "File name buffer exceeded 4 GiB")?;
        let name_len = u32::try_from(raw_name.len())?;
        self.file_names.extend_from_slice(raw_name);
        self.files.push(BuildFile {
            parent,
            name_off,
            name_len,
            attributes,
        });
        Ok(())
    }

    fn spill_files(&mut self) -> Result<()> {
        self.db.execute_batch(
            "CREATE TEMP TABLE temp_pack_files (
                parent INTEGER NOT NULL,
                name BLOB NOT NULL,
                attributes INTEGER NOT NULL
             ) STRICT;",
        )?;
        let mut insert = self
            .db
            .prepare("INSERT INTO temp_pack_files (parent, name, attributes) VALUES (?1, ?2, ?3)")?;
        for f in self.files.drain(..) {
            let name = &self.file_names[f.name_off as usize..(f.name_off + f.name_len) as usize];
            insert.execute(params![f.parent as i64, name, f.attributes])?;
        }
        self.files.shrink_to_fit();
        self.file_names.clear();
        self.file_names.shrink_to_fit();
        self.spilled_insert = Some(insert);
        Ok(())
    }

    /// Pack all collected entries into `node_blocks`, `block_grams`, `block_bloom`,
    /// optional `dir_frn_blocks`, and `packed_meta`. Returns the exact count of packed entries.
    pub(super) fn finish(
        mut self,
        mut checkpoint: impl FnMut() -> Result<()>,
    ) -> Result<u64> {
        let mut emitter = BlockEmitter::new(self.db)?;
        let mut remap = HashMap::<u64, u64>::with_capacity(self.dirs.len() + 1);
        remap.insert(self.root_old_id, ROOT_ID);

        let mut dir_frn_pairs: Vec<(u64, u64)> = if self.track_dir_frns || self.preserved_frns_by_old_id.is_some() {
            let mut v = Vec::with_capacity(self.dirs.len() + 1);
            if self.track_dir_frns {
                v.push((self.root_old_id, ROOT_ID));
            } else if let Some(map) = &self.preserved_frns_by_old_id
                && let Some(&root_frn) = map.get(&ROOT_ID)
            {
                v.push((root_frn, ROOT_ID));
            }
            v
        } else {
            Vec::new()
        };

        // Track `(new_parent, name_hash)` of emitted directories to detect any
        // file colliding with a sibling directory name in O(1) without extra index.
        let mut dir_hashes = HashSet::<(u64, i32)>::with_capacity(self.dirs.len());
        let mut dir_exact = HashMap::<(u64, i32), Vec<Vec<u8>>>::new();

        // 1. BFS-order directories so both `id` and `parent` increase monotonically.
        let mut by_parent: HashMap<u64, Vec<usize>> = HashMap::with_capacity(self.dirs.len() / 2 + 16);
        for (idx, d) in self.dirs.iter().enumerate() {
            if d.old_id == self.root_old_id {
                continue;
            }
            by_parent.entry(d.old_parent).or_default().push(idx);
        }
        let path_contains = |parent: &str, candidate: &str| -> bool {
            candidate == parent
                || candidate
                    .strip_prefix(parent)
                    .is_some_and(|tail| tail.starts_with('\\'))
        };
        let has_exclusions_below = |dir_key: &str| -> bool {
            self.excluded_keys
                .iter()
                .any(|ex| path_contains(dir_key, ex))
                || self
                    .sqlite_temp_key
                    .as_deref()
                    .is_some_and(|tmp| path_contains(dir_key, tmp))
        };
        let is_excluded_key = |candidate: &str| -> bool {
            self.excluded_keys
                .iter()
                .any(|ex| path_contains(ex, candidate))
        };
        let decode_folded_key = |raw: &[u8]| -> String {
            if let Ok(s) = std::str::from_utf8(raw) {
                fold(s)
            } else {
                fold(&PostingLayout::Packed.filename(raw).unwrap_or_default().to_string_lossy())
            }
        };

        let mut file_excl_parents = HashMap::<u64, String>::new();
        let root_excl_key = self
            .root_key
            .as_deref()
            .filter(|rk| has_exclusions_below(rk))
            .map(str::to_owned);
        if let Some(rk) = &root_excl_key {
            file_excl_parents.insert(ROOT_ID, rk.clone());
        }

        let mut queue = VecDeque::new();
        queue.push_back((self.root_old_id, ROOT_ID, root_excl_key));
        let mut emitted = 0u64;
        while let Some((old_parent, new_parent, parent_excl_key)) = queue.pop_front() {
            let Some(mut children) = by_parent.remove(&old_parent) else {
                continue;
            };
            if children.len() > 1 {
                children.sort_unstable_by(|&a, &b| {
                    let na = &self.dir_names[self.dirs[a].name_off as usize
                        ..(self.dirs[a].name_off + self.dirs[a].name_len) as usize];
                    let nb = &self.dir_names[self.dirs[b].name_off as usize
                        ..(self.dirs[b].name_off + self.dirs[b].name_len) as usize];
                    na.cmp(nb)
                });
            }
            let mut prev_name: Option<&[u8]> = None;
            for idx in children {
                if emitted.is_multiple_of(4096) {
                    checkpoint()?;
                }
                let d = &self.dirs[idx];
                let name = &self.dir_names[d.name_off as usize..(d.name_off + d.name_len) as usize];
                if prev_name == Some(name) {
                    if self.allow_duplicate_skip {
                        continue;
                    }
                    return Err("A live filename changed during initial enumeration".into());
                }
                prev_name = Some(name);
                let child_excl_key = if let Some(pk) = &parent_excl_key {
                    let ck = format!("{pk}\\{}", decode_folded_key(name));
                    if is_excluded_key(&ck) {
                        continue;
                    }
                    has_exclusions_below(&ck).then_some(ck)
                } else {
                    None
                };
                let new_id = emitter.push(new_parent, name, d.attributes)?;
                emitted += 1;
                remap.insert(d.old_id, new_id);
                if let Some(ck) = &child_excl_key {
                    file_excl_parents.insert(new_id, ck.clone());
                }
                if self.track_dir_frns {
                    dir_frn_pairs.push((d.old_id, new_id));
                } else if let Some(map) = &self.preserved_frns_by_old_id
                    && let Some(&frn) = map.get(&d.old_id)
                {
                    dir_frn_pairs.push((frn, new_id));
                }
                let h = name_hash(name);
                let _ = dir_hashes.insert((new_parent, h));
                let is_physical_dir = d.attributes & (DIRECTORY | REPARSE_POINT) == DIRECTORY;
                if is_physical_dir && by_parent.contains_key(&d.old_id) {
                    queue.push_back((d.old_id, new_id, child_excl_key));
                }
            }
        }
        drop(by_parent);
        let max_dir_id = emitter.next_id - 1;
        let dir_blocks_end = emitter.begin_files()?;

        let file_is_excluded = |new_parent: u64, raw_name: &[u8]| -> bool {
            let Some(pk) = file_excl_parents.get(&new_parent) else {
                return false;
            };
            let fname = decode_folded_key(raw_name);
            if self.sqlite_temp_key.as_deref() == Some(pk.as_str()) && fname.starts_with("etilqs_") {
                return true;
            }
            let ck = format!("{pk}\\{fname}");
            is_excluded_key(&ck)
        };

        let mut dirs_for_collision = |parent: u64, h: i32, raw_name: &[u8]| -> bool {
            if !dir_hashes.contains(&(parent, h)) {
                return false;
            }
            let list = dir_exact.entry((parent, h)).or_insert_with(|| {
                let mut found = Vec::new();
                for d in &self.dirs {
                    if remap.get(&d.old_parent) == Some(&parent) {
                        let dn = &self.dir_names
                            [d.name_off as usize..(d.name_off + d.name_len) as usize];
                        if name_hash(dn) == h {
                            found.push(dn.to_vec());
                        }
                    }
                }
                found
            });
            list.iter().any(|dn| dn.as_slice() == raw_name)
        };

        // 2. Emit files sorted by `(new_parent, name)`.
        if self.spilled_insert.is_some() {
            drop(self.spilled_insert.take());
            self.db.execute_batch(
                "CREATE TEMP TABLE temp_pack_files_sorted (
                    parent INTEGER NOT NULL,
                    name BLOB NOT NULL,
                    attributes INTEGER NOT NULL
                 ) STRICT;",
            )?;
            {
                let mut read = self
                    .db
                    .prepare("SELECT parent, name, attributes FROM temp_pack_files")?;
                let mut write = self.db.prepare(
                    "INSERT INTO temp_pack_files_sorted (parent, name, attributes) VALUES (?1, ?2, ?3)",
                )?;
                let mut rows = read.query([])?;
                let mut moved = 0u64;
                while let Some(row) = rows.next()? {
                    if moved.is_multiple_of(8192) {
                        checkpoint()?;
                    }
                    moved += 1;
                    let old_parent = row.get::<_, i64>(0)? as u64;
                    let Some(&new_parent) = remap.get(&old_parent) else {
                        continue;
                    };
                    let name_blob = row.get_ref(1)?.as_blob()?;
                    if !file_excl_parents.is_empty() && file_is_excluded(new_parent, name_blob) {
                        continue;
                    }
                    write.execute(params![
                        new_parent as i64,
                        name_blob,
                        row.get::<_, u32>(2)?,
                    ])?;
                }
            }
            self.db.execute_batch("DROP TABLE temp_pack_files;")?;
            {
                let mut read = self.db.prepare(
                    "SELECT parent, name, attributes FROM temp_pack_files_sorted ORDER BY parent, name",
                )?;
                let mut rows = read.query([])?;
                let mut prev_parent = 0u64;
                let mut prev_name = Vec::<u8>::new();
                let mut has_prev = false;
                while let Some(row) = rows.next()? {
                    if emitted.is_multiple_of(4096) {
                        checkpoint()?;
                    }
                    let parent = row.get::<_, i64>(0)? as u64;
                    let name = row.get_ref(1)?.as_blob()?;
                    let attributes: u32 = row.get(2)?;
                    if has_prev && parent == prev_parent && prev_name.as_slice() == name {
                        if self.allow_duplicate_skip {
                            continue;
                        }
                        return Err("A live filename changed during initial enumeration".into());
                    }
                    if dirs_for_collision(parent, name_hash(name), name) {
                        if self.allow_duplicate_skip {
                            continue;
                        }
                        return Err("A live filename changed during initial enumeration".into());
                    }
                    prev_parent = parent;
                    prev_name.clear();
                    prev_name.extend_from_slice(name);
                    has_prev = true;
                    emitter.push(parent, name, attributes)?;
                    emitted += 1;
                }
            }
            self.db.execute_batch("DROP TABLE temp_pack_files_sorted;")?;
        } else if !self.files.is_empty() {
            // Fast in-memory O(N) counting sort by dense `new_parent` (1..=max_dir_id),
            // followed by per-directory sibling sort and multi-core wave-parallel LZ4 packing!
            let max_parent = usize::try_from(max_dir_id).map_err(|_| "Directory count overflow")?;
            let has_file_excls = !file_excl_parents.is_empty();
            let mut counts = vec![0u32; max_parent + 1];
            let mut total_valid = 0usize;
            for f in &self.files {
                if let Some(&new_parent) = remap.get(&f.parent) {
                    if has_file_excls {
                        let name = &self.file_names[f.name_off as usize..(f.name_off + f.name_len) as usize];
                        if file_is_excluded(new_parent, name) {
                            continue;
                        }
                    }
                    counts[new_parent as usize] += 1;
                    total_valid += 1;
                }
            }
            let mut offsets = vec![0u32; max_parent + 2];
            let mut sum = 0u32;
            for p in 0..=max_parent {
                offsets[p] = sum;
                sum += counts[p];
            }
            offsets[max_parent + 1] = sum;
            let mut write_pos = offsets[..=max_parent].to_vec();
            let mut ordered = vec![
                OrderedFileEntry {
                    parent: 0,
                    name_off: 0,
                    name_len: 0,
                    attributes: 0,
                };
                total_valid
            ];
            for f in self.files.drain(..) {
                if let Some(&new_parent) = remap.get(&f.parent) {
                    if has_file_excls {
                        let name = &self.file_names[f.name_off as usize..(f.name_off + f.name_len) as usize];
                        if file_is_excluded(new_parent, name) {
                            continue;
                        }
                    }
                    let p = new_parent as usize;
                    let idx = write_pos[p] as usize;
                    write_pos[p] += 1;
                    ordered[idx] = OrderedFileEntry {
                        parent: new_parent as u32,
                        name_off: f.name_off,
                        name_len: f.name_len,
                        attributes: f.attributes,
                    };
                }
            }
            self.files.shrink_to_fit();
            drop(write_pos);
            drop(counts);

            // Sort each directory's small sibling slice and validate/deduplicate.
            let file_names = &self.file_names;
            let mut skipped_any = false;
            for p in 1..=max_parent {
                if p & 4095 == 0 {
                    checkpoint()?;
                }
                let start = offsets[p] as usize;
                let end = offsets[p + 1] as usize;
                if start == end {
                    continue;
                }
                let slice = &mut ordered[start..end];
                if slice.len() > 1 {
                    slice.sort_unstable_by(|a, b| {
                        let na = &file_names[a.name_off as usize..(a.name_off + a.name_len) as usize];
                        let nb = &file_names[b.name_off as usize..(b.name_off + b.name_len) as usize];
                        na.cmp(nb)
                    });
                }
                let parent_u64 = p as u64;
                let mut prev: Option<&[u8]> = None;
                for entry in slice.iter_mut() {
                    let name = &file_names[entry.name_off as usize..(entry.name_off + entry.name_len) as usize];
                    let dup = prev == Some(name);
                    let col = !dup && dirs_for_collision(parent_u64, name_hash(name), name);
                    if dup || col {
                        if self.allow_duplicate_skip {
                            entry.name_len = u32::MAX;
                            skipped_any = true;
                            continue;
                        }
                        return Err("A live filename changed during initial enumeration".into());
                    }
                    prev = Some(name);
                }
            }
            if skipped_any {
                ordered.retain(|e| e.name_len != u32::MAX);
            }
            drop(offsets);

            // Release directory staging buffers early before parallel block encoding.
            drop(dir_exact);
            drop(dir_hashes);
            drop(remap);
            self.dirs.clear();
            self.dirs.shrink_to_fit();
            self.dir_names.clear();
            self.dir_names.shrink_to_fit();

            let total_files = ordered.len();
            let block_count = total_files.div_ceil(FILE_BLOCK_ENTRIES);
            let workers = std::thread::available_parallelism()
                .map_or(1, |n| n.get().clamp(1, 6));
            let base_block_id = emitter.block_id;
            let base_file_id = emitter.next_id;

            if workers == 1 || block_count <= 4 {
                let mut raw_entries = Vec::with_capacity(64 * 1024);
                let mut block_buf = Vec::with_capacity(64 * 1024);
                let mut prev_name = Vec::with_capacity(256);
                let mut fold_buf = Vec::with_capacity(256);
                let mut seen_grams = HashSet::with_capacity(4096);
                for b in 0..block_count {
                    checkpoint()?;
                    let start = b * FILE_BLOCK_ENTRIES;
                    let end = (start + FILE_BLOCK_ENTRIES).min(total_files);
                    let pre = encode_file_block_slice(
                        base_block_id + b as u32,
                        base_file_id + start as u64,
                        &ordered[start..end],
                        &self.file_names,
                        &mut raw_entries,
                        &mut block_buf,
                        &mut prev_name,
                        &mut fold_buf,
                        &mut seen_grams,
                    )?;
                    emitter.write_preencoded_block(&pre)?;
                }
            } else {
                // Wave-parallel multi-core encoding bounds temporary RAM to ~4 MiB per wave.
                let wave_blocks = workers * 16;
                let mut b = 0usize;
                while b < block_count {
                    checkpoint()?;
                    let wave_end = (b + wave_blocks).min(block_count);
                    let wave_len = wave_end - b;
                    let chunk_per_worker = wave_len.div_ceil(workers);
                    let file_names_ref = self.file_names.as_slice();
                    let ordered_ref = ordered.as_slice();

                    let mut wave_results: Vec<Result<Vec<PreencodedFileBlock>>> = std::thread::scope(|s| {
                        let mut handles = Vec::with_capacity(workers);
                        for w in 0..workers {
                            let w_start = b + w * chunk_per_worker;
                            if w_start >= wave_end {
                                break;
                            }
                            let w_end = (w_start + chunk_per_worker).min(wave_end);
                            handles.push(s.spawn(move || -> Result<Vec<PreencodedFileBlock>> {
                                let mut raw_entries = Vec::with_capacity(64 * 1024);
                                let mut block_buf = Vec::with_capacity(64 * 1024);
                                let mut prev_name = Vec::with_capacity(256);
                                let mut fold_buf = Vec::with_capacity(256);
                                let mut seen_grams = HashSet::with_capacity(4096);
                                let mut out = Vec::with_capacity(w_end - w_start);
                                for blk_idx in w_start..w_end {
                                    let start = blk_idx * FILE_BLOCK_ENTRIES;
                                    let end = (start + FILE_BLOCK_ENTRIES).min(total_files);
                                    out.push(encode_file_block_slice(
                                        base_block_id + blk_idx as u32,
                                        base_file_id + start as u64,
                                        &ordered_ref[start..end],
                                        file_names_ref,
                                        &mut raw_entries,
                                        &mut block_buf,
                                        &mut prev_name,
                                        &mut fold_buf,
                                        &mut seen_grams,
                                    )?);
                                }
                                Ok(out)
                            }));
                        }
                        handles
                            .into_iter()
                            .map(|h| h.join().unwrap_or_else(|_| Err("Worker thread panicked during block pack".into())))
                            .collect()
                    });
                    for part in wave_results.drain(..) {
                        for pre in part? {
                            emitter.write_preencoded_block(&pre)?;
                        }
                    }
                    b = wave_end;
                }
            }
            emitted += total_files as u64;
            drop(ordered);
            self.file_names.clear();
            self.file_names.shrink_to_fit();

            let mut meta = emitter.finish(self.db, &mut checkpoint)?;
            meta.dir_blocks_end = dir_blocks_end;
            if !dir_frn_pairs.is_empty() {
                write_dir_frn_blocks(self.db, &mut dir_frn_pairs, &mut checkpoint)?;
            }
            self.db.execute(
                "INSERT INTO packed_meta (id, dir_blocks_end, max_packed_id, total_blocks)
                 VALUES (1, ?1, ?2, ?3)
                 ON CONFLICT(id) DO UPDATE SET
                    dir_blocks_end = excluded.dir_blocks_end,
                    max_packed_id = excluded.max_packed_id,
                    total_blocks = excluded.total_blocks",
                params![
                    i64::from(meta.dir_blocks_end),
                    meta.max_packed_id as i64,
                    i64::from(meta.total_blocks),
                ],
            )?;
            return Ok(emitted);
        }

        // Release directory staging buffers before writing block_grams.
        drop(dir_exact);
        drop(dir_hashes);
        drop(remap);
        self.dirs.clear();
        self.dirs.shrink_to_fit();
        self.dir_names.clear();
        self.dir_names.shrink_to_fit();

        let mut meta = emitter.finish(self.db, &mut checkpoint)?;
        meta.dir_blocks_end = dir_blocks_end;
        if !dir_frn_pairs.is_empty() {
            write_dir_frn_blocks(self.db, &mut dir_frn_pairs, &mut checkpoint)?;
        }
        self.db.execute(
            "INSERT INTO packed_meta (id, dir_blocks_end, max_packed_id, total_blocks)
             VALUES (1, ?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET
                dir_blocks_end = excluded.dir_blocks_end,
                max_packed_id = excluded.max_packed_id,
                total_blocks = excluded.total_blocks",
            params![
                i64::from(meta.dir_blocks_end),
                meta.max_packed_id as i64,
                i64::from(meta.total_blocks),
            ],
        )?;
        Ok(emitted)
    }
}

/// Compact `live_nodes` and `live_tombstones` back into fresh packed `node_blocks`
/// and `block_grams` inside an open write transaction. Preserves `snapshot.revision`
/// and any persisted `dir_frn_blocks` mappings.
pub(super) fn compact(db: &Connection, mut checkpoint: impl FnMut() -> Result<()>) -> Result<usize> {
    if delta_count(db)? == 0 {
        return Ok(0);
    }
    let preserved = load_dir_frns_by_node(db)?;
    let mut builder = PackedBuilder::new(db);
    if !preserved.is_empty() {
        builder.preserved_frns_by_old_id = Some(preserved);
    }
    for_each_live_node(
        db,
        || checkpoint(),
        |id, parent, raw_name, attributes| builder.add_with_id(id, parent, raw_name, attributes),
    )?;
    db.execute_batch(
        "DELETE FROM node_blocks;
         DELETE FROM block_grams;
         DELETE FROM block_bloom;
         DELETE FROM live_nodes;
         DELETE FROM live_tombstones;
         DELETE FROM packed_meta;",
    )?;
    let _ = db.execute_batch("DELETE FROM live_dir_frns;");
    builder.finish(checkpoint)?;
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn test_db() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("live/schema_v7.sql")).unwrap();
        db
    }

    #[test]
    fn repeated_parent_walk_can_evict_blocks_needed_later_in_the_same_scan() {
        let db = test_db();
        let mut writer = BlockEmitter::new(&db).unwrap();
        writer.begin_files().unwrap();
        let count = BLOCK_CACHE_SLOTS + 2;
        for n in 0..count {
            writer.push(ROOT_ID, format!("{n:04}.txt").as_bytes(), 32).unwrap();
            writer.flush().unwrap();
        }
        let meta = writer.finish(&db, || Ok(())).unwrap();
        db.execute("INSERT INTO packed_meta (id, dir_blocks_end, max_packed_id, total_blocks) VALUES (1,0,?1,?2)",
            params![meta.max_packed_id as i64, meta.total_blocks as i64]).unwrap();
        let mut lookup = PackedLookup::new(&db).unwrap();
        for _ in 0..3 {
            let mut seen = 0;
            lookup.visit_children(ROOT_ID, &HashSet::new(), |name, id, _| {
                assert_eq!(name, format!("{seen:04}.txt").as_bytes());
                assert_eq!(id, ROOT_ID + 1 + seen as u64);
                seen += 1;
                Ok(true)
            }).unwrap();
            assert_eq!(seen, count);
            assert_eq!(lookup.find_child(ROOT_ID, b"0003.txt", &HashSet::new()).unwrap().unwrap().0, ROOT_ID + 4);
        }
    }

    #[test]
    fn lz4_roundtrip_edge_cases() {
        let mut cases: Vec<Vec<u8>> = vec![
            vec![],
            vec![0],
            b"hello".to_vec(),
            b"0123456789abcdef".to_vec(),
            vec![0xAB; 5_000],
            b"ABC".repeat(1_200),
            (0..8_192).map(|i| ((i * 73 + 19) & 0xff) as u8).collect(),
        ];
        let mut mixed = Vec::new();
        for i in 0..400u32 {
            mixed.extend_from_slice(&i.to_le_bytes());
        }
        mixed.extend_from_slice(b"report-2026-001.pdf\0".repeat(40).as_slice());
        mixed.extend_from_slice(&(0..500u16).flat_map(u16::to_le_bytes).collect::<Vec<_>>());
        mixed.extend_from_slice(b"report-2026-001.pdf\0".repeat(5).as_slice());
        cases.push(mixed);

        let mut comp = Vec::new();
        let mut dec = Vec::new();
        for (idx, raw) in cases.iter().enumerate() {
            compress_block_bytes(raw, &mut comp).unwrap();
            decompress_block_bytes(&comp, &mut dec).unwrap();
            assert_eq!(&dec, raw, "LZ4 block roundtrip failed for case {idx} (len={})", raw.len());
        }
    }

    #[test]
    fn packed_v7_roundtrips_search_unicode_surrogates_and_compaction() {
        let mut db = test_db();
        let tx = db.transaction().unwrap();
        let mut builder = PackedBuilder::new(&tx);
        let dir_a = builder.add(ROOT_ID, b"Docs", DIRECTORY).unwrap();
        let dir_b = builder.add(dir_a, "研究目录".as_bytes(), DIRECTORY).unwrap();
        builder.add(dir_b, "周杰伦-晴天.flac".as_bytes(), 0x20).unwrap();
        builder.add(dir_a, b"REPORT-2026.PDF", 0x20).unwrap();
        builder.add(ROOT_ID, "Kelvin.txt".as_bytes(), 0x20).unwrap();
        // Unpaired UTF-16 surrogate encoded with 0xff marker
        let mut raw_surrogate = vec![0xff];
        for u in "raw-".encode_utf16().chain([0xd800]).chain(".txt".encode_utf16()) {
            raw_surrogate.extend_from_slice(&u.to_le_bytes());
        }
        builder.add(ROOT_ID, &raw_surrogate, 0x20).unwrap();
        let emitted = builder.finish(|| Ok(())).unwrap();
        assert_eq!(emitted, 6);
        let state = State {
            root: PathBuf::from(r"X:\"),
            root_id: ROOT_ID,
            source: super::super::Source::Directory,
            checkpoint: None,
            revision: 3,
            indexed_entries: Some(emitted),
        };
        super::super::write_state(&tx, &state).unwrap();
        tx.commit().unwrap();

        let search = |conn: &Connection, q: &str| -> Vec<PathBuf> {
            let mut hits = Vec::new();
            visit(
                conn,
                &state,
                &fold(q),
                |_, _| Some(()),
                |m, ()| {
                    hits.push(m.path);
                    true
                },
                || Ok(false),
            )
            .unwrap();
            hits
        };

        assert_eq!(search(&db, "周杰伦"), [PathBuf::from(r"X:\Docs\研究目录\周杰伦-晴天.flac")]);
        assert_eq!(search(&db, "晴"), [PathBuf::from(r"X:\Docs\研究目录\周杰伦-晴天.flac")]);
        assert_eq!(search(&db, ".pdf"), [PathBuf::from(r"X:\Docs\REPORT-2026.PDF")]);
        assert_eq!(search(&db, "k"), [PathBuf::from(r"X:\Kelvin.txt")]);
        assert_eq!(search(&db, "raw-\u{fffd}").len(), 1);
        assert_eq!(search(&db, "do"), [PathBuf::from(r"X:\Docs")]);
        assert!(search(&db, "nonexistent_xyz").is_empty());

        // Add live overlay + tombstone, verify search sees overlay immediately, then compact!
        let tx = db.transaction().unwrap();
        let meta = load_meta(&tx).unwrap();
        let mut lookup = PackedLookup::new(&tx).unwrap();
        let docs_dir = lookup.find_child(ROOT_ID, b"Docs", &HashSet::new()).unwrap().unwrap();
        let pdf = lookup
            .find_child(docs_dir.0, b"REPORT-2026.PDF", &HashSet::new())
            .unwrap()
            .unwrap();
        drop(lookup);
        tx.execute("INSERT INTO live_tombstones VALUES (?1)", [pdf.0 as i64]).unwrap();
        tx.execute(
            "INSERT INTO live_nodes VALUES (?1, ?2, ?3, NULL, 32, ?4)",
            params![(meta.max_packed_id + 1) as i64, docs_dir.0 as i64, b"Fresh-Live.md".as_slice(), name_hash(b"Fresh-Live.md")],
        ).unwrap();
        tx.commit().unwrap();

        assert!(search(&db, "report-2026").is_empty());
        assert_eq!(search(&db, "fresh-live"), [PathBuf::from(r"X:\Docs\Fresh-Live.md")]);
        assert_eq!(delta_count(&db).unwrap(), 2);

        let tx = db.transaction().unwrap();
        assert_eq!(compact(&tx, || Ok(())).unwrap(), 0);
        tx.commit().unwrap();

        assert_eq!(delta_count(&db).unwrap(), 0);
        assert!(search(&db, "report-2026").is_empty());
        assert_eq!(search(&db, "fresh-live"), [PathBuf::from(r"X:\Docs\Fresh-Live.md")]);
        assert_eq!(search(&db, "周杰伦"), [PathBuf::from(r"X:\Docs\研究目录\周杰伦-晴天.flac")]);
        assert_eq!(count_live_entries(&db).unwrap(), 6);
        let _ = Path::new("");
    }

    #[test]
    fn packed_v7_bloom_and_simd_scan_never_miss_matches_across_thousands_of_entries() {
        let mut db = test_db();
        let tx = db.transaction().unwrap();
        let mut builder = PackedBuilder::new(&tx);
        let mut dirs = Vec::new();
        for d in 0..40 {
            let id = builder
                .add(ROOT_ID, format!("Folder-{d:03}").as_bytes(), DIRECTORY)
                .unwrap();
            dirs.push(id);
        }
        let mut all_names = Vec::new();
        for i in 0..5_000 {
            let parent = dirs[i % dirs.len()];
            let name = match i % 7 {
                0 => format!("Report-2026-{i:05}.PDF"),
                1 => format!("周杰伦_作品_{i:05}.flac"),
                2 => format!("Settings_{i:05}.json"),
                3 => format!("Index-{i:05}.html"),
                4 => format!("Kelvin_Case_{i:05}.txt"),
                5 => format!("Config_ÉCOLE_{i:05}.yaml"),
                _ => format!("misc_asset_{i:05}.bin"),
            };
            builder.add(parent, name.as_bytes(), 0x20).unwrap();
            all_names.push(name);
        }
        let emitted = builder.finish(|| Ok(())).unwrap();
        assert_eq!(emitted, 5_040);
        let bloom_rows: i64 = tx
            .query_row("SELECT count(*) FROM block_bloom", [], |r| r.get(0))
            .unwrap();
        assert!(bloom_rows >= 2, "expected multi-block 4-gram bloom rows");
        let state = State {
            root: PathBuf::from(r"X:\"),
            root_id: ROOT_ID,
            source: super::super::Source::Directory,
            checkpoint: None,
            revision: 1,
            indexed_entries: Some(emitted),
        };
        super::super::write_state(&tx, &state).unwrap();
        tx.commit().unwrap();

        // Verify 100% EXACT recall & precision against ground-truth brute-force scan!
        for q in [
            "report-2026-00007",
            ".pdf",
            "周杰伦",
            "作品",
            "settings_",
            "index-0001",
            "kelvin",
            "école",
            "k",
            "fl",
            "folder-01",
        ] {
            let fq = fold(q);
            let mut expected: Vec<String> = all_names
                .iter()
                .filter(|n| fold(n).contains(&fq))
                .cloned()
                .collect();
            for d in 0..40 {
                let dn = format!("Folder-{d:03}");
                if fold(&dn).contains(&fq) {
                    expected.push(dn);
                }
            }
            expected.sort();

            let mut got = Vec::new();
            visit(
                &db,
                &state,
                &fq,
                |_, _| Some(()),
                |m, ()| {
                    got.push(m.name.to_string_lossy().into_owned());
                    true
                },
                || Ok(false),
            )
            .unwrap();
            got.sort();
            assert_eq!(got, expected, "recall/precision mismatch for query {q:?}");
        }

        // Verify multi-term AND intersection (including CJK + ASCII, extension + prefix,
        // and multi-segment wildcard spans) achieves 100% exact recall & precision!
        for multi in [
            vec!["周杰伦", ".flac"],
            vec!["report-2026", ".pdf", "0007"],
            vec!["settings", ".json", "002"],
            vec!["kelvin", ".txt"],
            vec!["config", "école", ".yaml"],
            vec!["folder", "01"],
            vec!["周杰伦", "nonexistent"],
        ] {
            let folded_terms: Vec<String> = multi.iter().map(|t| fold(t)).collect();
            let refs: Vec<&str> = folded_terms.iter().map(String::as_str).collect();
            let mut expected: Vec<String> = all_names
                .iter()
                .filter(|n| {
                    let fnm = fold(n);
                    folded_terms.iter().all(|t| fnm.contains(t.as_str()))
                })
                .cloned()
                .collect();
            for d in 0..40 {
                let dn = format!("Folder-{d:03}");
                let fdn = fold(&dn);
                if folded_terms.iter().all(|t| fdn.contains(t.as_str())) {
                    expected.push(dn);
                }
            }
            expected.sort();

            let mut got = Vec::new();
            visit_terms(
                &db,
                &state,
                &refs,
                |_, _| Some(()),
                |m, ()| {
                    got.push(m.name.to_string_lossy().into_owned());
                    true
                },
                || Ok(false),
            )
            .unwrap();
            got.sort();
            assert_eq!(got, expected, "multi-term recall/precision mismatch for {multi:?}");
        }
    }

    #[test]
    fn packed_v7_mft_dir_frn_blocks_exclusions_and_compaction() {
        let mut db = test_db();
        let tx = db.transaction().unwrap();
        let root_frn = 0x0005_0000_0000_0005u64;
        let mut builder = PackedBuilder::new(&tx);
        builder.configure_mft(root_frn);
        builder.set_exclusions(
            "c:".into(),
            vec!["c:\\excluded".into(), "c:\\users\\me\\secret.txt".into()],
            Some("c:\\temp".into()),
        );
        // Feed records OUT OF ORDER (child before parent, plus orphan and excluded subtrees)
        let dir_users = 0x0001_0000_0000_0100u64;
        let dir_me = 0x0002_0000_0000_0200u64;
        let dir_excl = 0x0003_0000_0000_0300u64;
        let dir_temp = 0x0004_0000_0000_0400u64;
        let dir_orphan = 0x0009_0000_0000_0999u64;
        builder.add_with_id(0x1111, dir_me, b"hello.txt", 0x20).unwrap();
        builder.add_with_id(0x1112, dir_me, b"secret.txt", 0x20).unwrap(); // excluded file
        builder.add_with_id(0x1113, dir_excl, b"ignored.txt", 0x20).unwrap(); // inside excluded dir
        builder.add_with_id(0x1114, dir_temp, b"etilqs_12345", 0x20).unwrap(); // sqlite temp
        builder.add_with_id(0x1115, dir_temp, b"keep.tmp", 0x20).unwrap();
        builder.add_with_id(0x1116, dir_orphan, b"orphan.txt", 0x20).unwrap();
        builder.add_with_id(dir_me, dir_users, b"Me", DIRECTORY).unwrap();
        builder.add_with_id(dir_users, root_frn, b"Users", DIRECTORY).unwrap();
        builder.add_with_id(dir_excl, root_frn, b"Excluded", DIRECTORY).unwrap();
        builder.add_with_id(dir_temp, root_frn, b"Temp", DIRECTORY).unwrap();
        // Duplicate filename under same parent skipped safely in MFT mode
        builder.add_with_id(0x1117, dir_me, b"hello.txt", 0x20).unwrap();
        let emitted = builder.finish(|| Ok(())).unwrap();
        // Expect: Users, Temp, Me, hello.txt, keep.tmp = 5 entries
        assert_eq!(emitted, 5);
        let state = State {
            root: PathBuf::from(r"C:\"),
            root_id: ROOT_ID,
            source: super::super::Source::Directory,
            checkpoint: None,
            revision: 1,
            indexed_entries: Some(emitted),
        };
        super::super::write_state(&tx, &state).unwrap();
        tx.commit().unwrap();

        // Verify DirFrnPathResolver resolves every retained directory FRN in O(1) without OpenFileById!
        let empty_tombstones = HashSet::new();
        {
            let mut resolver = DirFrnPathResolver::new(&db, &state, &empty_tombstones).unwrap();
            assert!(resolver.has_frn_index());
            assert_eq!(resolver.resolve_dir_path(root_frn).unwrap(), Some(PathBuf::from(r"C:\")));
            assert_eq!(resolver.resolve_dir_path(dir_users).unwrap(), Some(PathBuf::from(r"C:\Users")));
            assert_eq!(resolver.resolve_dir_path(dir_me).unwrap(), Some(PathBuf::from(r"C:\Users\Me")));
            assert_eq!(resolver.resolve_dir_path(dir_temp).unwrap(), Some(PathBuf::from(r"C:\Temp")));
            assert_eq!(resolver.resolve_dir_path(dir_excl).unwrap(), None);
            assert_eq!(resolver.resolve_dir_path(dir_orphan).unwrap(), None);
        }

        // Verify compact() preserves dir_frn_blocks + live_dir_frns across re-packing!
        let new_dir_frn = 0x0007_0000_0000_0777u64;
        {
            let tx = db.transaction().unwrap();
            let meta = load_meta(&tx).unwrap();
            let new_dir_id = meta.max_packed_id + 1;
            tx.execute(
                "INSERT INTO live_nodes VALUES (?1, ?2, ?3, NULL, ?4, ?5)",
                params![new_dir_id as i64, ROOT_ID as i64, b"FreshDir".as_slice(), DIRECTORY, name_hash(b"FreshDir")],
            ).unwrap();
            tx.execute(
                "INSERT INTO live_dir_frns VALUES (?1, ?2)",
                params![new_dir_frn as i64, new_dir_id as i64],
            ).unwrap();
            assert_eq!(compact(&tx, || Ok(())).unwrap(), 0);
            tx.commit().unwrap();
        }
        {
            let mut resolver = DirFrnPathResolver::new(&db, &state, &empty_tombstones).unwrap();
            assert!(resolver.has_frn_index());
            assert_eq!(resolver.resolve_dir_path(root_frn).unwrap(), Some(PathBuf::from(r"C:\")));
            assert_eq!(resolver.resolve_dir_path(dir_me).unwrap(), Some(PathBuf::from(r"C:\Users\Me")));
            assert_eq!(resolver.resolve_dir_path(dir_temp).unwrap(), Some(PathBuf::from(r"C:\Temp")));
            assert_eq!(resolver.resolve_dir_path(new_dir_frn).unwrap(), Some(PathBuf::from(r"C:\FreshDir")));
        }
    }

    #[test]
    #[ignore = "real-data local benchmark; requires FM_BENCH_V6_DB and FM_BENCH_OUT_DIR"]
    fn bench_real_v6_vs_v7() {
        use std::time::{Duration, Instant};

        let src_dir = PathBuf::from(
            std::env::var("FM_BENCH_V6_DB").expect("set FM_BENCH_V6_DB to v6 index directory"),
        );
        let out_dir = PathBuf::from(
            std::env::var("FM_BENCH_OUT_DIR").expect("set FM_BENCH_OUT_DIR to temp output directory"),
        );
        std::fs::create_dir(&out_dir).expect("FM_BENCH_OUT_DIR must be a new directory");

        let src_db_path = src_dir.join(super::super::DATABASE);
        let src_wal_path = src_dir.join(format!("{}-wal", super::super::DATABASE));
        let v6_db_bytes = std::fs::metadata(&src_db_path).map(|m| m.len()).unwrap_or(0);
        let v6_wal_bytes = std::fs::metadata(&src_wal_path).map(|m| m.len()).unwrap_or(0);

        let src_conn = Connection::open_with_flags(
            &src_db_path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .unwrap();
        let v6_state = super::super::state(&src_conn).unwrap();
        let total_v6: i64 = src_conn
            .query_row("SELECT count(*) FROM nodes WHERE id != ?1", [v6_state.root_id as i64], |r| r.get(0))
            .unwrap();
        eprintln!(
            "V6 SOURCE: rows={total_v6}, db={:.2} MB, wal={:.2} MB, total={:.2} MB ({:.2} B/file)",
            v6_db_bytes as f64 / 1_048_576.0,
            v6_wal_bytes as f64 / 1_048_576.0,
            (v6_db_bytes + v6_wal_bytes) as f64 / 1_048_576.0,
            (v6_db_bytes + v6_wal_bytes) as f64 / total_v6.max(1) as f64,
        );

        let dst_db_path = out_dir.join(super::super::DATABASE);
        let mut dst_conn = Connection::open(&dst_db_path).unwrap();
        dst_conn
            .execute_batch(
                "PRAGMA page_size = 8192;
                 PRAGMA auto_vacuum = INCREMENTAL;
                 PRAGMA journal_mode = WAL;
                 PRAGMA synchronous = NORMAL;
                 PRAGMA temp_store = FILE;
                 PRAGMA cache_size = -16384;
                 PRAGMA application_id = 1179471433;
                 PRAGMA user_version = 9;",
            )
            .unwrap();
        dst_conn
            .execute_batch(include_str!("live/schema_v7.sql"))
            .unwrap();
        dst_conn
            .execute("INSERT INTO live_format (id) VALUES (?1)", [super::super::LIVE_FORMAT_VERSION])
            .unwrap();

        let build_start = Instant::now();
        let tx = dst_conn.transaction().unwrap();
        let mut builder = PackedBuilder::new(&tx);
        let bench_mft_frn = std::env::var("FM_BENCH_MFT_FRN").is_ok_and(|v| v == "1");
        if bench_mft_frn {
            builder.configure_mft(ROOT_ID);
        }
        let mut sample_dir_ids = Vec::new();
        {
            let mut stmt = src_conn
                .prepare("SELECT id, parent, name, attributes FROM nodes WHERE id != ?1")
                .unwrap();
            let mut rows = stmt.query([v6_state.root_id as i64]).unwrap();
            let mut read_count = 0u64;
            while let Some(row) = rows.next().unwrap() {
                let id = row.get::<_, i64>(0).unwrap() as u64;
                let parent_raw = row.get::<_, i64>(1).unwrap() as u64;
                let parent = if parent_raw == v6_state.root_id { ROOT_ID } else { parent_raw };
                let name = row.get_ref(2).unwrap().as_blob().unwrap();
                let attributes = row.get::<_, u32>(3).unwrap();
                if bench_mft_frn && attributes & DIRECTORY != 0 && sample_dir_ids.len() < 1000 && read_count.is_multiple_of(500) {
                    sample_dir_ids.push(id);
                }
                builder.add_with_id(id, parent, name, attributes).unwrap();
                read_count += 1;
                if read_count.is_multiple_of(1_000_000) {
                    eprintln!("  read {read_count} rows in {:.1}s...", build_start.elapsed().as_secs_f64());
                }
            }
        }
        let read_elapsed = build_start.elapsed();
        let pack_start = Instant::now();
        let emitted = builder.finish(|| Ok(())).unwrap();
        let pack_elapsed = pack_start.elapsed();
        let v7_state = State {
            root: v6_state.root.clone(),
            root_id: ROOT_ID,
            source: v6_state.source.clone(),
            checkpoint: v6_state.checkpoint.clone(),
            revision: v6_state.revision,
            indexed_entries: Some(emitted),
        };
        super::super::write_state(&tx, &v7_state).unwrap();
        tx.commit().unwrap();
        let _ = dst_conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        let build_elapsed = build_start.elapsed();
        let meta = load_meta(&dst_conn).unwrap();

        let v7_db_bytes = std::fs::metadata(&dst_db_path).map(|m| m.len()).unwrap_or(0);
        let dst_wal_path = out_dir.join(format!("{}-wal", super::super::DATABASE));
        let v7_wal_bytes = std::fs::metadata(&dst_wal_path).map(|m| m.len()).unwrap_or(0);
        eprintln!(
            "V7 PACKED (mft_frn={bench_mft_frn}): rows={emitted}, blocks={} (dirs_end={}), read={:.2}s, pack={:.2}s, total_build={:.2}s, db={:.2} MB, wal={:.2} MB, total={:.2} MB ({:.2} B/file, {:.2}x smaller than v6 total, {:.2}x smaller than v6 db-only)",
            meta.total_blocks,
            meta.dir_blocks_end,
            read_elapsed.as_secs_f64(),
            pack_elapsed.as_secs_f64(),
            build_elapsed.as_secs_f64(),
            v7_db_bytes as f64 / 1_048_576.0,
            v7_wal_bytes as f64 / 1_048_576.0,
            (v7_db_bytes + v7_wal_bytes) as f64 / 1_048_576.0,
            (v7_db_bytes + v7_wal_bytes) as f64 / emitted.max(1) as f64,
            (v6_db_bytes + v6_wal_bytes) as f64 / (v7_db_bytes + v7_wal_bytes).max(1) as f64,
            v6_db_bytes as f64 / v7_db_bytes.max(1) as f64,
        );

        let nb_sum: i64 = dst_conn.query_row("SELECT coalesce(sum(length(data)),0) FROM node_blocks", [], |r| r.get(0)).unwrap();
        let bg_sum: i64 = dst_conn.query_row("SELECT coalesce(sum(length(blocks)),0) FROM block_grams", [], |r| r.get(0)).unwrap();
        let bb_sum: i64 = dst_conn.query_row("SELECT coalesce(sum(length(bloom)),0) FROM block_bloom", [], |r| r.get(0)).unwrap();
        let df_sum: i64 = dst_conn.query_row("SELECT coalesce(sum(length(data)),0) FROM dir_frn_blocks", [], |r| r.get(0)).unwrap();
        let bg_rows: i64 = dst_conn.query_row("SELECT count(*) FROM block_grams", [], |r| r.get(0)).unwrap();
        let bb_rows: i64 = dst_conn.query_row("SELECT count(*) FROM block_bloom", [], |r| r.get(0)).unwrap();
        let df_rows: i64 = dst_conn.query_row("SELECT count(*) FROM dir_frn_blocks", [], |r| r.get(0)).unwrap();
        eprintln!(
            "V7 BREAKDOWN (payload): node_blocks={:.2} MB, block_grams={:.2} MB ({bg_rows} keys), block_bloom={:.2} MB ({bb_rows} blocks), dir_frn_blocks={:.2} MB ({df_rows} blocks)",
            nb_sum as f64 / 1_048_576.0,
            bg_sum as f64 / 1_048_576.0,
            bb_sum as f64 / 1_048_576.0,
            df_sum as f64 / 1_048_576.0,
        );
        if bench_mft_frn && !sample_dir_ids.is_empty() {
            let empty_tb = HashSet::new();
            let mut resolver = DirFrnPathResolver::new(&dst_conn, &v7_state, &empty_tb).unwrap();
            let t_frn = Instant::now();
            let mut resolved = 0usize;
            for &frn in &sample_dir_ids {
                if resolver.resolve_dir_path(frn).unwrap().is_some() {
                    resolved += 1;
                }
            }
            let us_per = t_frn.elapsed().as_secs_f64() * 1_000_000.0 / sample_dir_ids.len() as f64;
            eprintln!(
                "DIR FRN RESOLVER: resolved={resolved}/{} dirs in {:.2} ms ({us_per:.1} us/dir, 0 OpenFileById syscalls)",
                sample_dir_ids.len(),
                t_frn.elapsed().as_secs_f64() * 1000.0,
            );
        }
        drop(dst_conn);
        drop(src_conn);

        // Now benchmark queries via production Snapshot::open on BOTH v6 and v7!
        let v6_snap = super::super::Snapshot::open(&src_dir).unwrap();
        let v7_snap = super::super::Snapshot::open(&out_dir).unwrap();

        let queries: &[(&str, &[&str])] = &[
            ("report", &["report"]),
            ("license", &["license"]),
            ("settings.json", &["settings.json"]),
            ("deepseek", &["deepseek"]),
            (".pdf", &[".pdf"]),
            (".flac", &[".flac"]),
            ("周杰伦", &["周杰伦"]),
            ("报告", &["报告"]),
            ("report + .pdf", &["report", ".pdf"]),
            ("settings + .json", &["settings", ".json"]),
            ("周杰伦 + .flac", &["周杰伦", ".flac"]),
            ("py (2-char)", &["py"]),
            ("nonexistent", &["zzzz_nonexistent_9999"]),
        ];

        eprintln!("QUERY BENCHMARK (ALL matches counted, deadline=30s):");
        for &(label, terms) in queries {
            let folded_terms: Vec<String> = terms.iter().map(|t| fold(t)).collect();
            let primary = terms[0];

            // v6: visit via primary term and filter remaining terms in selector (how v6 had to work)
            let t0 = Instant::now();
            let mut v6_count = 0usize;
            let (_, v6_complete) = v6_snap
                .visit_filtered_until_selected(
                    primary,
                    Instant::now() + Duration::from_secs(30),
                    |name, _| {
                        if folded_terms.len() == 1 {
                            return Some(());
                        }
                        let lower = fold(&name.to_string_lossy());
                        folded_terms.iter().all(|t| lower.contains(t.as_str())).then_some(())
                    },
                    |_, ()| {
                        v6_count += 1;
                        true
                    },
                    || false,
                )
                .unwrap();
            let v6_ms = t0.elapsed().as_secs_f64() * 1000.0;

            // v7 cold + warm: multi-term block intersection!
            let t1 = Instant::now();
            let mut v7_count = 0usize;
            let (_, v7_complete) = v7_snap
                .visit_filtered_until_selected_terms(
                    terms,
                    Instant::now() + Duration::from_secs(30),
                    |_, _| Some(()),
                    |_, ()| {
                        v7_count += 1;
                        true
                    },
                    || false,
                )
                .unwrap();
            let v7_cold_ms = t1.elapsed().as_secs_f64() * 1000.0;

            let t2 = Instant::now();
            let mut v7_warm_count = 0usize;
            let (_, _) = v7_snap
                .visit_filtered_until_selected_terms(
                    terms,
                    Instant::now() + Duration::from_secs(30),
                    |_, _| Some(()),
                    |_, ()| {
                        v7_warm_count += 1;
                        true
                    },
                    || false,
                )
                .unwrap();
            let v7_warm_ms = t2.elapsed().as_secs_f64() * 1000.0;

            // Also measure first-200 latency (typical UI quick-search experience!)
            let t3 = Instant::now();
            let mut v6_top = 0usize;
            let _ = v6_snap
                .visit_filtered_until_selected(
                    primary,
                    Instant::now() + Duration::from_secs(30),
                    |name, _| {
                        if folded_terms.len() == 1 {
                            return Some(());
                        }
                        let lower = fold(&name.to_string_lossy());
                        folded_terms.iter().all(|t| lower.contains(t.as_str())).then_some(())
                    },
                    |_, ()| {
                        v6_top += 1;
                        v6_top < 200
                    },
                    || false,
                )
                .unwrap();
            let v6_top_ms = t3.elapsed().as_secs_f64() * 1000.0;

            let t4 = Instant::now();
            let mut v7_top = 0usize;
            let _ = v7_snap
                .visit_filtered_until_selected_terms(
                    terms,
                    Instant::now() + Duration::from_secs(30),
                    |_, _| Some(()),
                    |_, ()| {
                        v7_top += 1;
                        v7_top < 200
                    },
                    || false,
                )
                .unwrap();
            let v7_top_ms = t4.elapsed().as_secs_f64() * 1000.0;

            eprintln!(
                "  {label:<18} | hits: v6={v6_count:<7} v7={v7_count:<7} | all: v6={v6_ms:7.1}ms v7_cold={v7_cold_ms:6.1}ms v7_warm={v7_warm_ms:6.1}ms ({:5.1}x) | top200: v6={v6_top_ms:6.1}ms v7={v7_top_ms:5.1}ms",
                v6_ms / v7_warm_ms.max(0.05),
            );
            assert!(v6_complete && v7_complete);
            assert_eq!(v7_count, v7_warm_count);
            assert_eq!(
                v7_count, v6_count,
                "RECALL MISMATCH on real 7.45M DB for {label}: v6={v6_count}, v7={v7_count}"
            );
        }
        drop(v6_snap);
        drop(v7_snap);
    }
}
