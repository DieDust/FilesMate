//! Read NTFS 3.1 file records sequentially. Only live names, file references,
//! type flags and the two sizes of the unnamed data stream leave this module.
//! Never pass a disk offset, an attribute body or a file-record buffer over IPC.
use std::{
    collections::{BTreeMap, HashMap},
    fs::File,
    io,
    os::windows::{fs::FileExt, io::AsRawHandle},
    sync::mpsc,
    thread,
};

const MASK: u64 = (1 << 48) - 1;
const BLOCK: usize = 2 * 1024 * 1024;
pub(crate) const PAGE: usize = 256 * 1024;
const DIRECTORY: u32 = 0x10;
const REPARSE: u32 = 0x400;
const SHARED: u32 = 0x10000;

fn bad() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Invalid NTFS space metadata")
}
fn require(ok: bool) -> io::Result<()> {
    if ok { Ok(()) } else { Err(bad()) }
}
#[inline]
fn w(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes(b[i..i + 2].try_into().unwrap())
}
#[inline]
fn d(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap())
}
#[inline]
fn q(b: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(b[i..i + 8].try_into().unwrap())
}

struct Volume {
    serial: u32,
    cluster: u64,
    clusters: u64,
    record: usize,
    length: u64,
    first: u64,
}
fn control(file: &File, code: u32, input: &[u8], out: &mut [u8]) -> io::Result<usize> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn DeviceIoControl(
            h: std::os::windows::io::RawHandle,
            code: u32,
            input: *const u8,
            n: u32,
            out: *mut u8,
            m: u32,
            size: *mut u32,
            overlap: *mut std::ffi::c_void,
        ) -> i32;
    }
    let mut size = 0;
    // Both buffers stay alive for the synchronous call. The handle is dedicated
    // to this scan and is never shared with an overlapped USN reader.
    let ok = unsafe {
        DeviceIoControl(
            file.as_raw_handle(),
            code,
            input.as_ptr(),
            input.len() as u32,
            out.as_mut_ptr(),
            out.len() as u32,
            &mut size,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(size as usize)
}
impl Volume {
    fn open(file: &File) -> io::Result<Self> {
        let mut info = [0u8; 256];
        require(
            control(file, 0x90064, &[], &mut info)? >= 104
                && w(&info, 100) == 3
                && w(&info, 102) == 1,
        )?;
        let sector = d(&info, 40) as usize;
        let cluster = d(&info, 44) as u64;
        let record = d(&info, 48) as usize;
        let length = q(&info, 56);
        let first = q(&info, 64);
        let clusters = q(&info, 16);
        require(
            sector.is_power_of_two()
                && (512..=4096).contains(&sector)
                && record.is_power_of_two()
                && (sector..=65536).contains(&record)
                && cluster.is_power_of_two()
                && (record as u64..=BLOCK as u64).contains(&cluster)
                && first > 0
                && first < clusters
                && length.is_multiple_of(record as u64)
                && (16..=u32::MAX as u64).contains(&(length / record as u64))
                && clusters
                    .checked_mul(cluster)
                    .is_some_and(|bytes| length <= bytes && bytes <= i64::MAX as u64),
        )?;
        Ok(Self {
            serial: d(&info, 0),
            cluster,
            clusters,
            record,
            length,
            first,
        })
    }
    fn current(&self, file: &File, index: u64) -> io::Result<Vec<u8>> {
        let mut buf = vec![0; self.record + 32];
        let n = control(file, 0x90068, &index.to_le_bytes(), &mut buf)?;
        require(
            n >= 12 + self.record
                && q(&buf, 0) & MASK == index
                && d(&buf, 8) as usize == self.record,
        )?;
        Ok(buf[12..12 + self.record].to_vec())
    }
}

// The update sequence array protects against torn multi-sector transfers.
// NTFS returns repaired records from FSCTL_GET_NTFS_FILE_RECORD. Raw volume
// blocks still contain the sequence word at the end of every 512-byte stride.
fn repair(b: &mut [u8]) -> io::Result<()> {
    let usa = w(b, 4) as usize;
    let count = w(b, 6) as usize;
    require(
        usa >= 42
            && count == 1 + b.len() / 512
            && usa + count * 2 <= w(b, 20) as usize
            && usa + count * 2 <= 510,
    )?;
    let check = w(b, usa);
    for i in 1..count {
        let pos = i * 512 - 2;
        require(w(b, pos) == check)?;
        b.copy_within(usa + i * 2..usa + i * 2 + 2, pos);
    }
    Ok(())
}
fn attributes<'a>(
    b: &'a [u8],
    mut f: impl FnMut(u32, &'a [u8]) -> io::Result<()>,
) -> io::Result<()> {
    let mut at = w(b, 20) as usize;
    let end = d(b, 24) as usize;
    require(at >= 48 && at <= end && end <= b.len() && d(b, 28) as usize == b.len())?;
    while at + 8 <= end {
        let typ = d(b, at);
        if typ == u32::MAX {
            return Ok(());
        }
        let len = d(b, at + 4) as usize;
        require(len >= 24 && len.is_multiple_of(8) && at + len <= end)?;
        let a = &b[at..at + len];
        require(a[8] == 0 || (a[8] == 1 && len >= 64))?;
        f(typ, a)?;
        at += len;
    }
    Err(bad())
}
fn value(a: &[u8]) -> io::Result<&[u8]> {
    let off = w(a, 20) as usize;
    require(a[8] == 0 && off >= 24)?;
    a.get(off..off + d(a, 16) as usize).ok_or_else(bad)
}

#[derive(Default, Clone, PartialEq, Eq)]
struct Runs(BTreeMap<u64, (u64, u64)>);
impl Runs {
    // Only the unnamed $DATA of $MFT itself is used for I/O. LCN deltas
    // are signed and restart at zero for each attribute extent.
    fn extend(&mut self, b: &[u8], vol: &Volume) -> io::Result<()> {
        attributes(b, |typ, a| {
            if typ != 0x80 || a[9] != 0 {
                return Ok(());
            }
            require(a[8] == 1 && w(a, 12) == 0 && w(a, 32) >= 64)?;
            let mut at = w(a, 32) as usize;
            let mut vcn = q(a, 16);
            let mut lcn = 0i64;
            loop {
                let h = *a.get(at).ok_or_else(bad)?;
                if h == 0 {
                    break;
                }
                at += 1;
                let n = (h & 15) as usize;
                let m = (h >> 4) as usize;
                require((1..=8).contains(&n) && (1..=8).contains(&m) && at + n + m <= a.len())?;
                let mut bytes = [0; 8];
                bytes[..n].copy_from_slice(&a[at..at + n]);
                let len = u64::from_le_bytes(bytes);
                at += n;
                let mut bytes = if a[at + m - 1] & 128 != 0 {
                    [255; 8]
                } else {
                    [0; 8]
                };
                bytes[..m].copy_from_slice(&a[at..at + m]);
                lcn = lcn.checked_add(i64::from_le_bytes(bytes)).ok_or_else(bad)?;
                at += m;
                let start = lcn as u64;
                require(
                    len > 0
                        && start > 0
                        && start < vol.clusters
                        && len <= vol.clusters - start
                        && vcn <= vol.clusters - len,
                )?;
                if let Some(prev) = self.0.insert(vcn, (start, len)) {
                    require(prev == (start, len))?
                }
                vcn += len;
            }
            require(vcn > 0 && vcn - 1 == q(a, 24))
        })
    }
}

struct Block {
    data: Vec<u8>,
    index: u64,
    used: usize,
}
impl Block {
    fn new() -> Self {
        Self {
            data: vec![0; BLOCK + 4096],
            index: 0,
            used: 0,
        }
    }
    fn slice(&mut self) -> &mut [u8] {
        let off = self.data.as_ptr().align_offset(4096);
        &mut self.data[off..off + self.used]
    }
}
fn read_blocks(
    file: &File,
    v: &Volume,
    mut send: impl FnMut(Block) -> io::Result<Block>,
) -> io::Result<()> {
    let header = v.current(file, 0)?;
    require(
        &header[..4] == b"FILE"
            && d(&header, 44) == 0
            && q(&header, 32) == 0
            && w(&header, 22) & 1 != 0,
    )?;
    let base = (w(&header, 16) as u64) << 48;
    require(base != 0)?;
    let mut runs = Runs::default();
    runs.extend(&header, v)?;
    require(runs.0.get(&0).is_some_and(|r| r.0 == v.first))?;
    let mut mapped = runs
        .0
        .values()
        .map(|(_, n)| *n as u128 * v.cluster as u128)
        .sum::<u128>();
    let mut block = Block::new();
    let mut pos = 0;
    while pos < v.length {
        let (lcn, count) = *runs.0.get(&(pos / v.cluster)).ok_or_else(bad)?;
        let len = (count * v.cluster).min(v.length - pos);
        let mut off = 0;
        while off < len {
            block.index = pos / v.record as u64;
            block.used = (len - off).min(BLOCK as u64) as usize;
            let actual = file.seek_read(block.slice(), lcn * v.cluster + off)?;
            require(actual == block.used)?;
            // Extension segments of the MFT are reachable in an earlier run.
            // Confirm each mapping against NTFS, never against caller input.
            if mapped < v.length as u128 {
                let index = block.index;
                for (j, b) in block.slice().chunks_exact(v.record).enumerate() {
                    if &b[..4] == b"FILE" && w(b, 22) & 1 != 0 && q(b, 32) == base {
                        let extra = v.current(file, index + j as u64)?;
                        require(
                            &extra[..4] == b"FILE"
                                && q(&extra, 32) == base
                                && w(&extra, 22) & 1 != 0,
                        )?;
                        runs.extend(&extra, v)?;
                        mapped = runs
                            .0
                            .values()
                            .map(|(_, n)| *n as u128 * v.cluster as u128)
                            .sum::<u128>();
                    }
                }
            }
            off += actual as u64;
            pos += actual as u64;
            block = send(block)?;
        }
    }
    let end = Volume::open(file)?;
    let mut now = Runs::default();
    now.extend(&v.current(file, 0)?, &end)?;
    require(
        end.serial == v.serial
            && end.first == v.first
            && end.record == v.record
            && now.0.iter().all(|(key, val)| runs.0.get(key) == Some(val)),
    )
}

#[derive(Default)]
struct Parts {
    attrs: Option<u32>,
    sizes: Option<(u64, u64)>,
    names: Vec<(u64, Vec<u8>)>,
}
fn data_size(a: &[u8]) -> io::Result<Option<(u64, u64)>> {
    if a[8] == 0 {
        return Ok(Some((value(a)?.len() as u64, 0)));
    }
    if q(a, 16) != 0 {
        return Ok(None);
    }
    let alloc = if w(a, 12) & 0x8001 != 0 {
        require(a.len() >= 72 && w(a, 32) >= 72)?;
        q(a, 64)
    } else {
        q(a, 40)
    };
    require(alloc <= i64::MAX as u64 && q(a, 48) <= i64::MAX as u64)?;
    Ok(Some((q(a, 48), alloc)))
}
fn check_name(name: &[u8]) -> io::Result<()> {
    require(
        !name.is_empty()
            && name.len() <= 510
            && name.len().is_multiple_of(2)
            && name != [46, 0]
            && name != [46, 0, 46, 0]
            && !name
                .chunks_exact(2)
                .any(|pair| pair[1] == 0 && matches!(pair[0], 0 | 47 | 58 | 92)),
    )
}
fn encode(out: &mut Vec<u8>, id: u64, parent: u64, attrs: u32, sizes: (u64, u64), name: &[u8]) {
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&parent.to_le_bytes());
    out.extend_from_slice(&sizes.0.to_le_bytes());
    out.extend_from_slice(&sizes.1.to_le_bytes());
    out.extend_from_slice(&attrs.to_le_bytes());
    out.extend_from_slice(&(name.len() as u16).to_le_bytes());
    out.extend_from_slice(name);
}
fn record(
    b: &[u8],
    index: u64,
    parts: &mut HashMap<u64, Parts>,
    out: &mut Vec<u8>,
) -> io::Result<()> {
    if index < 16 || b[..4] == [0; 4] {
        return Ok(());
    }
    require(&b[..4] == b"FILE")?;
    let flags = w(b, 22);
    if flags & 1 == 0 {
        return Ok(());
    }
    let base = q(b, 32);
    if base != 0 && base & MASK < 16 {
        return Ok(());
    }
    require(d(b, 44) as u64 == index && w(b, 16) != 0)?;
    let id = if base != 0 {
        base
    } else {
        index | ((w(b, 16) as u64) << 48)
    };
    let mut first = None;
    let mut attrs = None;
    let mut sizes = None;
    let mut split = base != 0;
    attributes(b, |typ, a| {
        match typ {
            0x10 => {
                let val = value(a)?;
                require(val.len() >= 36)?;
                attrs = Some((d(val, 32) & REPARSE) | if flags & 2 != 0 { DIRECTORY } else { 0 });
            }
            0x20 => split = true,
            0x30 => {
                let val = value(a)?;
                require(val.len() >= 66 && val[65] <= 3)?;
                if val[65] != 2 {
                    let name = val.get(66..66 + val[64] as usize * 2).ok_or_else(bad)?;
                    check_name(name)?;
                    if first.is_none() {
                        first = Some((q(val, 0), name));
                    } else {
                        split = true;
                        parts
                            .entry(id)
                            .or_default()
                            .names
                            .push((q(val, 0), name.to_owned()));
                    }
                }
            }
            0x80 if a[9] == 0 => {
                if let Some(s) = data_size(a)? {
                    sizes = Some(s)
                }
            }
            _ => {}
        }
        Ok(())
    })?;
    if split {
        let p = parts.entry(id).or_default();
        if let Some(a) = attrs {
            p.attrs = Some(a)
        }
        if sizes.is_some() {
            p.sizes = sizes
        }
        if let Some((parent, name)) = first {
            p.names.push((parent, name.to_vec()))
        }
    } else {
        let a = attrs.ok_or_else(bad)?;
        let (parent, name) = first.ok_or_else(bad)?;
        // A file can have only named streams. Directory enumeration reports zero
        // for a missing default stream. Never substitute a stale FILE_NAME size.
        encode(out, id, parent, a, sizes.unwrap_or_default(), name);
    }
    Ok(())
}

pub(crate) fn stream(
    file: &File,
    serial: u32,
    mut emit: impl FnMut(&[u8]) -> io::Result<()>,
) -> io::Result<()> {
    let v = Volume::open(file)?;
    require(v.serial == serial)?;
    let mut parts = HashMap::new();
    let mut page = Vec::with_capacity(PAGE + 550);
    // Bounded double buffering overlaps sequential volume I/O with decoding.
    // Dropping either endpoint on cancellation releases both threads.
    thread::scope(|scope| {
        let (send, recv) = mpsc::sync_channel(1);
        let (give, take) = mpsc::sync_channel(2);
        give.send(Block::new()).map_err(|_| bad())?;
        give.send(Block::new()).map_err(|_| bad())?;
        let vol = &v;
        let worker = scope.spawn(move || {
            read_blocks(file, vol, |b| {
                send.send(b).map_err(|_| bad())?;
                take.recv().map_err(|_| bad())
            })
        });
        let mut quiet = 0;
        while let Ok(mut block) = recv.recv() {
            let index = block.index;
            for (j, b) in block.slice().chunks_exact_mut(v.record).enumerate() {
                let id = index + j as u64;
                if id < 16 || b[..4] == [0; 4] {
                    continue;
                }
                if &b[..4] != b"FILE" || (w(b, 22) & 1 != 0 && repair(b).is_err()) {
                    // A record may be changing during a live read. Ask NTFS for
                    // that exact record instead of using a torn or older one.
                    let fresh = v.current(file, id)?;
                    record(&fresh, id, &mut parts, &mut page)?;
                } else {
                    record(b, id, &mut parts, &mut page)?;
                }
                if page.len() >= PAGE {
                    emit(&page)?;
                    page.clear();
                    quiet = 0
                }
            }
            quiet += 1;
            if quiet >= 4 {
                emit(&page)?;
                page.clear();
                quiet = 0
            }
            let _ = give.send(block);
        }
        worker.join().map_err(|_| bad())?
    })?;
    for (id, p) in parts {
        let a = p.attrs.ok_or_else(bad)?;
        require(!p.names.is_empty())?;
        let a = a | if p.names.len() > 1 { SHARED } else { 0 };
        for (parent, name) in p.names {
            encode(&mut page, id, parent, a, p.sizes.unwrap_or_default(), &name);
            if page.len() >= PAGE {
                emit(&page)?;
                page.clear()
            }
        }
    }
    if !page.is_empty() {
        emit(&page)?
    }
    Ok(())
}

// Append whole records to the page containing their starting offset.
// An entry can extend by at most 255 UTF-16 units past the page boundary.
// Keeping the exact starting offset per page avoids padding or changing
// Child::name. Growing a large index never copies all preceding names.
const NAME_PAGE: usize = 1 << 17;
const MAX_NAME_UNITS: usize = 255;

struct NamePage {
    start: u32,
    units: Vec<u16>,
}

#[derive(Default)]
pub struct NamePool {
    pages: Vec<NamePage>,
    len: usize,
}

impl NamePool {
    fn next_page(&mut self, small_first: bool) -> &mut Vec<u16> {
        let index = self.len / NAME_PAGE;
        if index == self.pages.len() {
            let capacity = if index == 0 && small_first {
                0
            } else {
                NAME_PAGE - self.len % NAME_PAGE + MAX_NAME_UNITS
            };
            self.pages.push(NamePage { start: self.len as u32, units: Vec::with_capacity(capacity) });
        }
        &mut self.pages[index].units
    }

    fn push(&mut self, name: &[u8]) {
        let count = name.len() / 2;
        let page = self.next_page(false);
        page.push(count as u16);
        page.extend(name.chunks_exact(2).map(|p| w(p, 0)));
        self.len += count + 1;
    }

    /// Resolve a Child::name offset from the same Index.
    pub fn name(&self, offset: u32) -> &[u16] {
        let page = &self.pages[offset as usize / NAME_PAGE];
        let local = (offset - page.start) as usize;
        let len = page.units[local] as usize;
        &page.units[local + 1..local + 1 + len]
    }

    pub fn heap_bytes(&self) -> usize {
        self.pages.capacity() * std::mem::size_of::<NamePage>()
            + self.pages.iter().map(|page| page.units.capacity() * 2).sum::<usize>()
    }

    fn into_flat(self) -> Vec<u16> {
        let mut out = Vec::with_capacity(self.len);
        for page in self.pages {
            out.extend_from_slice(&page.units);
        }
        out
    }
}

/// Names returned by directory enumeration already appear in tree order.
/// Their lengths come from consecutive offsets, so there is no per-file
/// length field. The MFT format instead needs a prefix for random lookups.
#[derive(Default)]
pub struct SequentialNames(NamePool);

impl SequentialNames {
    pub fn append(&mut self, name: &[u16]) -> Option<u32> {
        let start = self.0.len;
        let end = start.checked_add(name.len())?;
        if name.len() > NAME_PAGE || end > u32::MAX as usize {
            return None;
        }
        if !name.is_empty() {
            self.0.next_page(true).extend_from_slice(name);
            self.0.len = end;
        }
        Some(start as u32)
    }

    /// Use the next row's offset or None for the final row.
    pub fn name(&self, start: u32, next: Option<u32>) -> &[u16] {
        let end = next.map_or(self.0.len, |n| n as usize);
        if start as usize == end {
            return &[];
        }
        let page = &self.0.pages[start as usize / NAME_PAGE];
        let base = page.start as usize;
        &page.units[start as usize - base..end - base]
    }

    pub fn compact(&mut self) {
        if let Some(first) = self.0.pages.first_mut() {
            first.units.shrink_to_fit();
        }
        if self.0.pages.len() > 1 {
            self.0.pages.last_mut().unwrap().units.shrink_to_fit();
        }
    }

    pub fn heap_bytes(&self) -> usize {
        self.0.heap_bytes()
    }
}

// Group by full parent reference, including the sequence number. A reused
// record number cannot adopt a deleted directory's children.
#[derive(Default)]
pub struct Index {
    heads: HashMap<u64, u32>,
    rows: InventoryRows<Row, PAGE_ROWS>,
    names: NamePool,
    pub files: u64,
    pub dirs: u64,
    pub bytes: u64,
}
struct Row {
    id: u64,
    size: u64,
    disk: u64,
    next: u32,
    name: u32,
}

// Grow the record table without reallocating all previously read rows.
// The wire format accepts only nonnegative i64 sizes. Each record also uses
// at least two UTF-16 units (length + nonempty name) in a u32-sized pool,
// so the largest possible row index is 2^31-2. Keep that last 31-bit value
// as the end marker and use the three spare bits for the validated flags.
const PAGE_ROWS: usize = 256 * 1024;
const NO_NEXT: u32 = i32::MAX as u32;
const FLAG: u64 = 1 << 63;

/// Append-only inventory with stable logical indexes. Large scans allocate
/// one page at a time instead of copying all earlier rows during growth.
/// Used by both native NTFS ingestion and the desktop analysis tree.
pub struct InventoryRows<T, const ROWS: usize> {
    pages: Vec<Vec<T>>,
    len: usize,
}

impl<T, const ROWS: usize> Default for InventoryRows<T, ROWS> {
    fn default() -> Self {
        const { assert!(ROWS > 0); }
        Self { pages: Vec::new(), len: 0 }
    }
}
impl<T, const ROWS: usize> InventoryRows<T, ROWS> {
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    pub fn push(&mut self, row: T) {
        let page = self.len / ROWS;
        if page == self.pages.len() {
            // Scale the first allocation to small directories.
            self.pages.push(Vec::with_capacity(if page == 0 { 4 } else { ROWS }));
        }
        self.pages[page].push(row);
        self.len += 1;
    }
    pub fn get(&self, i: usize) -> Option<&T> {
        self.pages.get(i / ROWS)?.get(i % ROWS)
    }
    pub fn compact_tail(&mut self) {
        if let Some(page) = self.pages.last_mut() {
            page.shrink_to_fit();
        }
    }
    pub fn heap_bytes(&self) -> usize {
        self.pages.capacity() * std::mem::size_of::<Vec<T>>()
            + self.pages.iter().map(|p| p.capacity() * std::mem::size_of::<T>()).sum::<usize>()
    }
}
impl<T, const ROWS: usize> std::ops::Index<usize> for InventoryRows<T, ROWS> {
    type Output = T;
    fn index(&self, i: usize) -> &T {
        &self.pages[i / ROWS][i % ROWS]
    }
}
impl<T, const ROWS: usize> std::ops::IndexMut<usize> for InventoryRows<T, ROWS> {
    fn index_mut(&mut self, i: usize) -> &mut T {
        &mut self.pages[i / ROWS][i % ROWS]
    }
}

impl Row {
    fn with_flags(mut self, flags: u32) -> Self {
        debug_assert!(self.size < FLAG && self.disk < FLAG && self.next <= NO_NEXT);
        self.size |= u64::from(flags & DIRECTORY != 0) << 63;
        self.disk |= u64::from(flags & REPARSE != 0) << 63;
        self.next |= u32::from(flags & SHARED != 0) << 31;
        self
    }
}

pub struct Child {
    pub id: u64,
    pub size: u64,
    pub disk: u64,
    pub name: u32,
    pub attrs: u32,
    pub shared: bool,
}
impl Index {
    pub fn push(&mut self, mut page: &[u8]) -> io::Result<()> {
        while !page.is_empty() {
            require(page.len() >= 38 && self.rows.len() < NO_NEXT as usize)?;
            let len = w(page, 36) as usize;
            let name = page.get(38..38 + len).ok_or_else(bad)?;
            check_name(name)?;
            let id = q(page, 0);
            let parent = q(page, 8);
            let flags = d(page, 32);
            let size = q(page, 16);
            let disk = q(page, 24);
            require(
                id & MASK >= 16
                    && id != parent
                    && flags & !(DIRECTORY | REPARSE | SHARED) == 0
                    && self.names.len + 1 + len / 2 <= u32::MAX as usize
                    && size <= i64::MAX as u64
                    && disk <= i64::MAX as u64,
            )?;
            let next = self
                .heads
                .insert(parent, self.rows.len() as u32)
                .unwrap_or(NO_NEXT);
            self.rows.push(
                Row {
                    id,
                    size,
                    disk,
                    next,
                    name: self.names.len as u32,
                }.with_flags(flags),
            );
            self.names.push(name);
            if flags & REPARSE == 0 {
                if flags & DIRECTORY != 0 {
                    self.dirs += 1
                } else {
                    self.files += 1;
                    if flags & SHARED == 0 {
                        self.bytes = self.bytes.saturating_add(disk)
                    }
                }
            }
            page = &page[38 + len..];
        }
        Ok(())
    }
    pub fn has_parent(&self, id: u64) -> bool {
        self.heads.contains_key(&id)
    }
    pub fn count(&self) -> usize {
        self.rows.len()
    }
    // Keep the original UTF-16 pool when reordering rows for the tree.
    pub fn into_name_pool(self) -> NamePool {
        self.names
    }
    /// Preserve the flat representation for callers that need it.
    pub fn into_names(self) -> Vec<u16> {
        self.into_name_pool().into_flat()
    }
    pub fn children(&mut self, parent: u64) -> impl Iterator<Item = Child> + '_ {
        let mut i = self.heads.remove(&parent).unwrap_or(NO_NEXT);
        let rows = &self.rows;
        std::iter::from_fn(move || {
            let r = rows.get(i as usize)?;
            i = r.next & NO_NEXT;
            Some(Child {
                id: r.id,
                size: r.size & !FLAG,
                disk: r.disk & !FLAG,
                name: r.name,
                attrs: (u32::from(r.size & FLAG != 0) * DIRECTORY)
                    | (u32::from(r.disk & FLAG != 0) * REPARSE),
                shared: r.next & !NO_NEXT != 0,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directory_names_retain_contiguous_offsets_across_exact_and_split_boundaries() {
        let mut pool = SequentialNames::default();
        assert!(pool.name(0, None).is_empty());
        let mut cases = Vec::new();
        for (len, unit) in [(NAME_PAGE-1, 88), (3, 0xdaba), (NAME_PAGE-2, 0x6d4b),
                            (2, 0x65e5), (255, 0x0080), (0, 0), (1, 89)] {
            let data = vec![unit; len];
            let offset = pool.append(&data).unwrap();
            cases.push((offset, data));
        }
        assert_eq!(cases[3].0, (2 * NAME_PAGE) as u32);
        assert_eq!(pool.append(&vec![0; NAME_PAGE + 1]), None);
        let old = pool.heap_bytes();
        pool.compact();
        assert!(pool.heap_bytes() <= old);
        for (i, (start, name)) in cases.iter().enumerate() {
            assert_eq!(pool.name(*start, cases.get(i+1).map(|v| v.0)), name.as_slice());
        }
    }

    #[test]
    fn inventory_rows_keep_indices_and_account_for_partial_pages() {
        let mut rows = InventoryRows::<u64, 32>::default();
        assert!(rows.is_empty());
        assert_eq!(rows.heap_bytes(), 0);
        for n in 0..98 { rows.push(n); }
        assert_eq!(rows.len(), 98);
        rows[32] = 999;
        rows.compact_tail();
        for n in 0..98 {
            assert_eq!(rows.get(n).copied(), Some(if n == 32 { 999 } else { n as u64 }));
        }
        assert_eq!(rows.get(98), None);
        assert!(rows.heap_bytes() >= 98 * 8);
        rows.push(98);
        assert_eq!(rows[98], 98);
    }

    fn put16(b: &mut [u8], i: usize, n: u16) {
        b[i..i + 2].copy_from_slice(&n.to_le_bytes())
    }
    fn put32(b: &mut [u8], i: usize, n: u32) {
        b[i..i + 4].copy_from_slice(&n.to_le_bytes())
    }
    fn put64(b: &mut [u8], i: usize, n: u64) {
        b[i..i + 8].copy_from_slice(&n.to_le_bytes())
    }
    fn sample() -> Vec<u8> {
        let mut b = vec![0; 1024];
        b[..4].copy_from_slice(b"FILE");
        for (i, x) in [
            (4, 48),
            (6, 3),
            (16, 9),
            (20, 56),
            (22, 1),
            (48, 987),
            (50, 3),
            (52, 7),
            (510, 987),
            (1022, 987),
        ] {
            put16(&mut b, i, x)
        }
        for (i, x) in [
            (24, 272),
            (28, 1024),
            (44, 88),
            (56, 0x10),
            (60, 64),
            (72, 36),
            (120, 0x30),
            (124, 96),
            (136, 68),
            (216, 0x80),
            (220, 48),
            (232, 9),
            (264, u32::MAX),
        ] {
            put32(&mut b, i, x)
        }
        for i in [76, 140, 236] {
            put16(&mut b, i, 24)
        }
        put64(&mut b, 144, 5);
        b[208..212].copy_from_slice(&[1, 1, 0x01, 0xd8]);
        b[240..249].copy_from_slice(b"not-public".get(..9).unwrap());
        b
    }
    #[test]
    fn live_names_only_without_resident_data_or_dos_aliases() {
        let mut b = sample();
        repair(&mut b).unwrap();
        assert_eq!((w(&b, 510), w(&b, 1022)), (3, 7));
        let mut parts = HashMap::new();
        let mut page = Vec::new();
        record(&b, 88, &mut parts, &mut page).unwrap();
        assert_eq!(page.len(), 40);
        assert!(!page.windows(5).any(|s| s == b"not-p"));
        let mut index = Index::default();
        index.push(&page).unwrap();
        assert!(index.children(5 | (1 << 48)).next().is_none());
        let child = index.children(5).next().unwrap();
        assert_eq!((child.id, child.size, child.disk), (88 | (9 << 48), 9, 0));
        assert_eq!(index.into_names(), [1, 0xd801]);
        page.clear();
        b[22] = 0;
        record(&b, 88, &mut parts, &mut page).unwrap();
        assert!(page.is_empty());
        b[22] = 1;
        b[209] = 2;
        assert!(record(&b, 88, &mut parts, &mut page).is_err());
        assert!(page.is_empty());
    }
    #[test]
    fn inventory_retains_ids_flags_and_names_across_pages_and_reallocation() {
        assert_eq!(size_of::<Row>(), 32);
        let mut index = Index::default();
        let mut page = Vec::new();
        let flags = [
            0, DIRECTORY, REPARSE, SHARED, DIRECTORY | REPARSE,
            REPARSE | SHARED, DIRECTORY | SHARED, DIRECTORY | REPARSE | SHARED,
        ];
        let count = PAGE_ROWS + 17;
        for i in 0..count {
            let id = (7 << 48) + 16 + i as u64;
            let parent = if i % 2 == 0 { 5 } else { (6 << 48) | 5 };
            encode(&mut page, id, parent, flags[i % flags.len()], (i as u64, 3), b"X\0");
            if i % 997 == 0 {
                index.push(&page).unwrap();
                page.clear();
            }
        }
        index.push(&page).unwrap();
        assert_eq!(index.count(), count);
        for (parity, parent) in [(1, (6 << 48) | 5), (0, 5)] {
            let mut children = index.children(parent);
            for i in (parity..count).step_by(2).rev() {
                let c = children.next().unwrap();
                assert_eq!(c.id, (7 << 48) + 16 + i as u64);
                assert_eq!((c.size, c.disk, c.name), (i as u64, 3, i as u32 * 2));
                let bits = flags[i % flags.len()];
                assert_eq!(c.attrs, bits & (DIRECTORY | REPARSE));
                assert_eq!(c.shared, bits & SHARED != 0);
            }
            assert!(children.next().is_none());
            drop(children);
            assert!(index.children(parent).next().is_none());
        }
        assert!(index.into_names().chunks_exact(2).all(|pair| pair == [1, 88]));
    }

    #[test]
    fn split_pages_keep_utf16_names_and_all_bits_of_valid_record_fields() {
        let mut index = Index::default();
        let mut wire = Vec::new();
        let max = i64::MAX as u64;
        let mut names = Vec::new();
        let mut offsets = Vec::new();
        let mut units = 0u32;
        for i in 0..2400 {
            let mut name: Vec<_> = format!("目录 · 資料 🔍 {i}").encode_utf16().collect();
            name.resize(if i % 2 == 0 { 255 } else { 108 }, 0x6a94);
            if i % 97 == 0 {
                *name.last_mut().unwrap() = 0xd800;
            }
            let flags = if i % 2 == 0 { DIRECTORY | SHARED } else { REPARSE };
            let bytes: Vec<_> = name.iter().flat_map(|u| u.to_le_bytes()).collect();
            encode(&mut wire, u64::MAX - i as u64, 5, flags, (max - i as u64, max), &bytes);
            offsets.push(units);
            units += 1 + name.len() as u32;
            names.push(name);
            if wire.len() >= 200_000 {
                index.push(&wire).unwrap();
                wire.clear();
            }
        }
        index.push(&wire).unwrap();
        let children: Vec<_> = index.children(5).collect();
        let pool = index.into_name_pool();
        assert!(pool.pages.len() >= 3);
        assert!(pool.pages[1].start as usize > NAME_PAGE);
        assert!(pool.heap_bytes() >= units as usize * 2);
        assert_eq!(children.len(), names.len());
        for (i, child) in children.iter().rev().enumerate() {
            assert_eq!((child.id, child.name), (u64::MAX - i as u64, offsets[i]));
            assert_eq!((child.size, child.disk), (max - i as u64, max));
            assert_eq!(child.shared, i % 2 == 0);
            assert_eq!(child.attrs, if i % 2 == 0 { DIRECTORY } else { REPARSE });
            assert_eq!(pool.name(child.name), names[i].as_slice());
        }
    }

    #[test]
    fn missing_default_stream_does_not_count_alternate_data() {
        let mut b = sample();
        b[225] = 1;
        let mut page = Vec::new();
        record(&b, 88, &mut HashMap::new(), &mut page).unwrap();
        assert_eq!((q(&page, 16), q(&page, 24)), (0, 0));
        let mut index = Index::default();
        index.push(&page).unwrap();
        assert_eq!(index.files, 1);
    }
    #[test]
    fn sparse_and_compressed_sizes_use_actual_allocation() {
        let mut b = vec![0; 88];
        b[8] = 1;
        put16(&mut b, 32, 72);
        put64(&mut b, 40, 65536);
        put64(&mut b, 48, 63543);
        put64(&mut b, 64, 4096);
        assert_eq!(data_size(&b).unwrap(), Some((63543, 65536)));
        for flags in [1, 0x8000] {
            put16(&mut b, 12, flags);
            assert_eq!(data_size(&b).unwrap(), Some((63543, 4096)));
        }
        put64(&mut b, 16, 1);
        assert_eq!(data_size(&b).unwrap(), None);
    }
    #[test]
    fn malformed_records_and_untrusted_page_lengths_fail_closed() {
        let mut b = sample();
        b[1023] ^= 1;
        assert!(repair(&mut b).is_err());
        for (i, n) in [(60, 0), (28, 700), (124, 65536), (136, 2), (232, u32::MAX)] {
            let mut b = sample();
            put32(&mut b, i, n);
            assert!(record(&b, 88, &mut HashMap::new(), &mut Vec::new()).is_err());
        }
        for name in [
            b".\0" as &[u8],
            b".\0.\0",
            b"\\\0",
            b":\0",
            b"/\0",
            b"\0\0",
            b"x",
        ] {
            let mut out = Vec::new();
            encode(&mut out, 17, 5, 0, (0, 0), name);
            assert!(Index::default().push(&out).is_err());
        }
        assert!(Index::default().push(&[0; 37]).is_err());
    }
    #[test]
    fn fragmented_mft_signed_delta_cannot_escape_the_volume() {
        let v = Volume {
            serial: 1,
            cluster: 4096,
            clusters: 100,
            record: 1024,
            length: 24576,
            first: 40,
        };
        let mut b = sample();
        put32(&mut b, 220, 80);
        put32(&mut b, 24, 304);
        put32(&mut b, 296, u32::MAX);
        b[224] = 1;
        b[232..296].fill(0);
        put64(&mut b, 240, 5);
        put16(&mut b, 248, 64);
        b[280..287].copy_from_slice(&[0x11, 4, 40, 0x11, 2, 0xf8, 0]);
        let mut runs = Runs::default();
        runs.extend(&b, &v).unwrap();
        assert_eq!(runs.0.get(&4), Some(&(32, 2)));
        for invalid in [99, 0, 128] {
            b[282] = invalid;
            assert!(Runs::default().extend(&b, &v).is_err());
        }
    }
}
