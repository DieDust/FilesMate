//! On-demand, read-only inventory. Names are pooled in their original UTF-16
//! form. Each directory owns one contiguous range of direct children.
use fm_contracts::{Cancel, FileId, LocatedFile};
use fm_platform_windows::{
    self as platform, directory_snapshot::Reader, shell_commands::features::home::capacity,
};
use std::{
    collections::{HashSet, HashMap},
    ffi::OsString,
    fs,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::MetadataExt,
    },
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU8, AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

const READING: u8 = 1;
const GROUPING: u8 = 2;
const UPDATE: u8 = 3;
const ENABLE: u8 = 4;
const STANDARD: u8 = 5;
#[derive(Default)]
pub struct Progress {
    stage: AtomicU8,
    pub files: AtomicU64,
    pub dirs: AtomicU64,
    pub bytes: AtomicU64,
}
impl Progress {
    pub fn heading(&self) -> &'static str {
        match self.stage.load(Ordering::Relaxed) {
            READING => "space.mft_read",
            GROUPING => "space.mft_group",
            UPDATE | ENABLE | STANDARD => "space.standard_scan",
            _ => "正在扫描…",
        }
    }
    pub fn service_action(&self) -> Option<&'static str> {
        match self.stage.load(Ordering::Relaxed) {
            UPDATE => Some("space.ntfs_update"),
            ENABLE => Some("space.ntfs_enable"),
            _ => None,
        }
    }
    fn send(&self, files: u64, dirs: u64, bytes: u64) {
        self.files.store(files, Ordering::Relaxed);
        self.dirs.store(dirs, Ordering::Relaxed);
        self.bytes.store(bytes, Ordering::Relaxed);
    }
}
// A node needs one directory reference, never two. A file refers to its
// containing directory. A directory refers to its own record, which also
// stores its parent. Node indices, file IDs and byte totals stay full width.
const DIRECTORY: u32 = 1 << 31;

#[derive(Default, Debug)]
pub struct Node {
    branch: u32,
    name: u32,
    pub object: u64,
    pub size: u64,
    pub disk: u64,
}

#[derive(Clone, Copy, Default, Debug)]
pub struct Counts {
    pub files: u32,
    pub folders: u32,
    first: u32,
    end: u32,
    node: u32,
    parent: u32,
}
impl Counts {
    pub fn children(&self) -> std::ops::Range<u32> {
        self.first..self.end
    }
}
impl Node {
    pub fn folder(&self) -> bool {
        self.branch & DIRECTORY != 0
    }
    fn branch_slot(&self) -> usize {
        (self.branch & !DIRECTORY) as usize
    }
    // Files share the immutable counts at slot zero.
    fn counts_slot(&self) -> usize {
        if self.folder() { self.branch_slot() } else { 0 }
    }
    pub fn bytes(&self, physical: bool) -> u64 {
        if physical { self.disk } else { self.size }
    }
}
// Grow by one MiB at a time after the first page. This avoids a second
// entire copy of the tree at capacity boundaries.
type Nodes = platform::ntfs_space::InventoryRows<Node, {32 * 1024}>;

pub struct Tree {
    pub root: LocatedFile,
    pub mft: bool,
    mft_names: platform::ntfs_space::NamePool,
    names: platform::ntfs_space::SequentialNames,
    // The read_dir fallback has no file ID without opening every individual file.
    // Only that path keeps an extra write time to validate a subsequent action.
    fallback_times: Vec<u64>,
    nodes: Nodes,
    counts: Vec<Counts>,
    pub folders: u64,
    pub unreadable: u64,
    pub links: u64,
    pub shared: u64,
    pub physical: bool,
    pub capacity: Option<capacity::Capacity>,
    pub elapsed: Duration,
}
impl Tree {
    pub fn heap_bytes(&self) -> usize {
        self.nodes.heap_bytes()
            + self.counts.capacity() * size_of::<Counts>()
            + self.mft_names.heap_bytes()
            + self.names.heap_bytes()
            + self.fallback_times.capacity() * size_of::<u64>()
            + self.root.path.capacity()
    }

    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }
    pub fn get(&self, i: u32) -> &Node {
        &self.nodes[i as usize]
    }
    pub fn counts(&self, i: u32) -> &Counts {
        &self.counts[self.get(i).counts_slot()]
    }
    pub fn directory_node(&self, object: u64) -> Option<u32> {
        self.counts.iter().skip(1).map(|dir| dir.node).find(|&i| self.get(i).object == object)
    }
    pub fn parent(&self, i: u32) -> u32 {
        let node = self.get(i);
        let branch = &self.counts[node.branch_slot()];
        if node.folder() { branch.parent } else { branch.node }
    }
    pub fn name(&self, i: u32) -> &[u16] {
        if self.mft {
            if i == 0 {
                return &[];
            }
            return self.mft_names.name(self.get(i).name);
        }
        let next = self.nodes.get(i as usize + 1).map(|n| n.name);
        self.names.name(self.get(i).name, next)
    }
    pub fn label(&self, i: u32) -> String {
        String::from_utf16_lossy(self.name(i))
    }
    pub fn path(&self, mut i: u32) -> PathBuf {
        let mut chain = Vec::new();
        while i != 0 {
            chain.push(i);
            i = self.parent(i)
        }
        let mut path = self.root.path.clone();
        for j in chain.into_iter().rev() {
            path.push(OsString::from_wide(self.name(j)))
        }
        path
    }
    pub fn location(&self, i: u32) -> LocatedFile {
        LocatedFile {
            path: self.path(i),
            id: FileId {
                volume: self.root.id.volume,
                object: self.get(i).object,
            },
        }
    }
    /// Revalidate on the background worker just before locating or collecting.
    /// A path from a previous scan is only a hint. Never return a synthetic ID.
    pub fn checked_location(&self, i: u32) -> Option<LocatedFile> {
        let node = self.nodes.get(i as usize)?;
        let expected = self.location(i);
        let live = platform::inspect(&expected.path).ok()?;
        if live.is_link
            || live.is_dir != node.folder()
            || live.file.id.volume != self.root.id.volume
            || (expected.id.object != 0 && expected.id != live.file.id)
            || (!live.is_dir && live.size != node.size)
        {
            return None;
        }
        if !self.physical && !live.is_dir {
            let now = fs::symlink_metadata(&expected.path).ok()?;
            if now.file_attributes() & 0x400 != 0
                || now.last_write_time() != *self.fallback_times.get(i as usize)?
            {
                return None;
            }
        }
        // An old name can still resolve via a newly created junction. Check the
        // captured parent chain too, only for this explicit user action.
        let mut path = expected.path;
        let mut current = i;
        while current != 0 {
            if !path.pop() {
                return None;
            }
            current = self.parent(current);
            let dir = platform::inspect(&path).ok()?;
            if dir.is_link
                || !dir.is_dir
                || dir.file.id.volume != self.root.id.volume
                || dir.file.id.object != self.get(current).object
            {
                return None;
            }
        }
        Some(live.file)
    }
    pub fn walk_files(&self, dir: u32, cancel: &Cancel, mut visit: impl FnMut(u32)) {
        let mut dirs = vec![dir];
        while let Some(i) = dirs.pop() {
            for child in self.counts(i).children() {
                if cancel.is_cancelled() {
                    return;
                }
                if self.get(child).folder() {
                    dirs.push(child)
                } else {
                    visit(child)
                }
            }
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum Failure {
    Unavailable,
    Link,
    Cancelled,
    TooLarge,
}
impl Failure {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Unavailable => "无法读取该文件夹",
            Self::Link => "无法分析链接或非目录项目",
            Self::Cancelled => "扫描已取消",
            Self::TooLarge => "此目录超出分析范围",
        }
    }
}

// Extra metadata only for a user-scoped MCP scan. In particular, never
// turn skipped or inaccessible directories into empty-folder candidates.
#[derive(Default)]
pub struct Audit {
    pub modified_ms: Vec<u64>,
    pub skipped: HashMap<u32, (u64, u64)>,
    pub shared: HashMap<u64, u64>,
}

// The common case is one or two hard links among millions of unrelated
// objects. A clear bit proves that the costly set lookup is unnecessary.
// A set bit never proves identity. The full u64 comparison always follows.
#[derive(Default)]
struct DuplicateCandidates(Vec<u64>);
impl DuplicateCandidates {
    fn note(&mut self, id: u64) {
        if self.0.is_empty() {
            self.0.resize(1024, 0);
        }
        self.0[(id as u16 >> 6) as usize] |= 1 << (id & 63);
    }
    fn contains_bucket(&self, id: u64) -> bool {
        self.0.get((id as u16 >> 6) as usize).is_some_and(|bits| bits & (1 << (id & 63)) != 0)
    }
}

struct Scan<'a> {
    audit: Option<&'a mut Audit>,
    tree: Tree,
    seen: HashSet<u64>,
    candidates: DuplicateCandidates,
    dirs: Vec<u32>,
    files: u64,
    bytes: u64,
    progress: &'a Progress,
}
impl Scan<'_> {
    fn skipped(&mut self, parent: u32, link: bool) {
        self.tree.links += u64::from(link);
        self.tree.unreadable += u64::from(!link);
        if let Some(audit) = &mut self.audit {
            let counts = audit.skipped.entry(parent).or_default();
            counts.0 += u64::from(link);
            counts.1 += u64::from(!link);
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn append(
        &mut self,
        parent: u32,
        name: &[u16],
        object: u64,
        attrs: u32,
        size: u64,
        disk: u64,
        modified_ms: u64,
    ) -> Result<(), Failure> {
        if attrs & 0x400 != 0 {
            self.skipped(parent, true);
            return Ok(());
        }
        let offset = self.tree.names.append(name).ok_or(Failure::TooLarge)?;
        if let Some(audit) = &mut self.audit {
            audit.modified_ms.push(modified_ms);
        }
        self.add(
            parent,
            platform::ntfs_space::Child {
                id: object,
                name: offset,
                size,
                disk,
                attrs,
                shared: self.tree.physical,
            },
        )
    }

    fn add(&mut self, parent: u32, entry: platform::ntfs_space::Child) -> Result<(), Failure> {
        let platform::ntfs_space::Child {
            id: object,
            name,
            attrs,
            size,
            disk,
            shared,
        } = entry;
        if attrs & 0x400 != 0 {
            self.skipped(parent, true);
            return Ok(());
        }
        let folder = attrs & 0x10 != 0;
        let id = self.tree.nodes.len();
        if id >= u32::MAX as usize {
            return Err(Failure::TooLarge);
        }
        let mut node = Node {
            name,
            object,
            ..Default::default()
        };
        if folder {
            if self.tree.counts.len() >= DIRECTORY as usize {
                return Err(Failure::TooLarge);
            }
            node.branch = DIRECTORY | self.tree.counts.len() as u32;
            self.tree.counts.push(Counts {
                node: id as u32,
                parent,
                ..Counts::default()
            });
            self.dirs.push(id as u32);
            self.tree.folders += 1;
        } else {
            node.branch = self.tree.get(parent).counts_slot() as u32;
            debug_assert_ne!(node.branch, 0);
            node.size = size;
            node.disk = disk;
            self.files += 1;
            if !shared || self.seen.insert(object) {
                self.bytes = self.bytes.saturating_add(disk);
            } else {
                self.tree.shared += 1;
                if let Some(audit) = &mut self.audit {
                    audit.shared.insert(object, disk);
                }
                // MFT children are consumed depth-first. Only the ordinary
                // parallel walk has to defer hard-link attribution.
                if self.tree.mft {
                    node.disk = 0;
                } else {
                    self.candidates.note(object);
                }
            }
        }
        self.tree.nodes.push(node);
        if !self.tree.mft && id & 511 == 0 {
            self.progress
                .send(self.files, self.tree.folders, self.bytes)
        }
        Ok(())
    }

    fn assemble(
        &mut self,
        mut index: platform::ntfs_space::Index,
        cancel: &Cancel,
    ) -> Result<(), Failure> {
        self.progress.stage.store(GROUPING, Ordering::Relaxed);
        self.tree.mft = true;
        self.tree.physical = true;
        self.tree.fallback_times.clear();
        while let Some(parent) = self.dirs.pop() {
            let first = self.tree.nodes.len() as u32;
            if cancel.is_cancelled() {
                return Err(Failure::Cancelled);
            }
            for (j, child) in index.children(self.tree.get(parent).object).enumerate() {
                if j & 1023 == 0 && cancel.is_cancelled() {
                    return Err(Failure::Cancelled);
                }
                self.add(parent, child)?;
            }
            self.finish_directory(parent, first, Ok(()))?;
        }
        self.tree.mft_names = index.into_name_pool();
        Ok(())
    }

    fn finish_directory(
        &mut self,
        i: u32,
        first: u32,
        result: Result<(), Failure>,
    ) -> Result<(), Failure> {
        let end = self.tree.nodes.len() as u32;
        match result {
            Err(Failure::Unavailable) if i != 0 || end != first => self.skipped(i, false),
            Err(e) => return Err(e),
            Ok(()) => {}
        }
        let slot = self.tree.get(i).counts_slot();
        debug_assert_ne!(slot, 0);
        self.tree.counts[slot].first = first;
        self.tree.counts[slot].end = end;
        Ok(())
    }

    // Charge a hard link to the same directory as the original depth-first
    // walk, irrespective of read completion order. Reuse the progress ID set.
    fn assign_shared(&mut self, cancel: &Cancel) -> Result<(), Failure> {
        self.dirs.push(0);
        while let Some(i) = self.dirs.pop() {
            for j in self.tree.counts(i).children() {
                if cancel.is_cancelled() {
                    return Err(Failure::Cancelled);
                }
                let child = &mut self.tree.nodes[j as usize];
                if child.folder() {
                    self.dirs.push(j);
                } else if self.candidates.contains_bucket(child.object)
                    && !self.seen.remove(&child.object)
                {
                    child.disk = 0;
                }
            }
        }
        Ok(())
    }

    // Non-NTFS and remote fallback: do not invent physical sizes from file lengths.
    fn portable(&mut self, i: u32, cancel: &Cancel) -> Result<(), Failure> {
        let at = self.tree.location(i);
        let root = platform::inspect(&at.path).map_err(|_| Failure::Unavailable)?;
        if !root.is_dir || root.is_link || root.file.id != at.id {
            return Err(Failure::Unavailable);
        }
        for child in fs::read_dir(&at.path).map_err(|_| Failure::Unavailable)? {
            if cancel.is_cancelled() {
                return Err(Failure::Cancelled);
            }
            let Ok((entry, meta)) = child.and_then(|e| e.metadata().map(|m| (e, m))) else {
                self.skipped(i, false);
                continue;
            };
            let attrs = meta.file_attributes();
            if attrs & 0x400 != 0 {
                self.skipped(i, true);
                continue;
            }
            let object = if meta.is_dir() {
                match platform::locate(&entry.path()) {
                    Ok(v) if v.id.volume == self.tree.root.id.volume => v.id.object,
                    _ => {
                        self.skipped(i, false);
                        continue;
                    }
                }
            } else {
                0
            };
            self.append(
                i,
                &entry.file_name().encode_wide().collect::<Vec<_>>(),
                object,
                attrs,
                meta.len(),
                meta.len(),
                meta.last_write_time().saturating_sub(116_444_736_000_000_000) / 10_000,
            )?;
            self.tree.fallback_times.push(meta.last_write_time());
        }
        Ok(())
    }
}

fn read_directory(
    reader: &mut Reader,
    at: Option<LocatedFile>,
    cancel: &Cancel,
    mut visit: impl FnMut(&[u16], u64, u32, u64, u64, u64) -> Result<(), Failure>,
) -> Result<(), Failure> {
    if let Some(location) = at {
        reader
            .reopen_directory(location)
            .map_err(|_| Failure::Unavailable)?;
    }
    while let Some((name, record, allocated)) = reader
        .next_with_allocation()
        .map_err(|_| Failure::Unavailable)?
    {
        if cancel.is_cancelled() {
            return Err(Failure::Cancelled);
        }
        if allocated > i64::MAX as u64 {
            return Err(Failure::Unavailable);
        }
        visit(
            name,
            record.object,
            record.attributes,
            record.size,
            allocated,
            record.modified_ms,
        )?;
    }
    Ok(())
}

// Each reader owns a single validated handle and returns bounded blocks. Only
// the collector mutates the tree, so children remain contiguous even for very
// large directories. No per-file paths, locks or metadata lookups.
enum Record {
    File {
        end: usize,
        object: u64,
        attrs: u32,
        size: u64,
        disk: u64,
        modified_ms: u64,
    },
    Begin(u32),
    End(Result<(), Failure>),
}

#[derive(Default)]
struct Work {
    dirs: Vec<(u32, LocatedFile)>,
    names: Vec<u16>,
    records: Vec<Record>,
    more: bool,
}

fn prefetch(
    mut reader: Reader,
    cancel: &Cancel,
    jobs: mpsc::Receiver<Work>,
    results: mpsc::SyncSender<Work>,
) {
    for mut work in jobs {
        for (i, at) in work.dirs.drain(..) {
            if cancel.is_cancelled() {
                return;
            }
            work.records.push(Record::Begin(i));
            let result = read_directory(
                &mut reader,
                Some(at),
                cancel,
                |name, object, attrs, size, disk, modified_ms| {
                    work.names.extend_from_slice(name);
                    work.records.push(Record::File {
                        end: work.names.len(),
                        object,
                        attrs,
                        size,
                        disk,
                        modified_ms,
                    });
                    if work.records.len() >= 2048 {
                        results
                            .send(Work {
                                names: std::mem::take(&mut work.names),
                                records: std::mem::take(&mut work.records),
                                more: true,
                                ..Default::default()
                            })
                            .map_err(|_| Failure::Cancelled)?;
                    }
                    Ok(())
                },
            );
            work.records.push(Record::End(result));
        }
        if results.send(work).is_err() {
            return;
        }
    }
}

impl Scan<'_> {
    fn parallel(
        &mut self,
        meta: &fm_contracts::Entry,
        cancel: &Cancel,
        count: usize,
    ) -> Result<(), Failure> {
        thread::scope(|scope| {
            let mut workers = Vec::new();
            for _ in 0..count {
                let Ok(reader) = Reader::open_for_analysis(meta, cancel) else {
                    break;
                };
                let (jobs, rx) = mpsc::sync_channel(1);
                let (tx, results) = mpsc::sync_channel(1);
                if thread::Builder::new()
                    .name("space-reader".into())
                    .spawn_scoped(scope, move || prefetch(reader, cancel, rx, tx))
                    .is_err()
                {
                    break;
                }
                workers.push((jobs, results, Some(Work::default())));
            }
            if workers.len() < 2 {
                return Ok(());
            }
            let n = workers.len();
            let mut pending = 0;
            // Refill each reader as soon as its preceding block has been merged.
            // The queue never owns more than one extra block per reader.
            for slot in (0..n).cycle() {
                let (jobs, results, ready) = &mut workers[slot];
                if cancel.is_cancelled() {
                    return Err(Failure::Cancelled);
                }
                let mut work = if let Some(w) = ready.take() {
                    w
                } else {
                    let (mut i, mut first) = (0, 0);
                    pending -= 1;
                    loop {
                        let mut w = results.recv().map_err(|_| Failure::Cancelled)?;
                        if cancel.is_cancelled() {
                            return Err(Failure::Cancelled);
                        }
                        let mut start = 0;
                        for record in w.records.drain(..) {
                            match record {
                                Record::Begin(parent) => {
                                    i = parent;
                                    first = self.tree.nodes.len() as u32;
                                }
                                Record::File {
                                    end,
                                    object,
                                    attrs,
                                    size,
                                    disk,
                                    modified_ms,
                                } => {
                                    self.append(
                                        i,
                                        &w.names[start..end],
                                        object,
                                        attrs,
                                        size,
                                        disk,
                                        modified_ms,
                                    )?;
                                    start = end;
                                }
                                Record::End(result) => self.finish_directory(i, first, result)?,
                            }
                        }
                        w.names.clear();
                        if !w.more {
                            break w;
                        }
                    }
                };
                if self.dirs.is_empty() {
                    if pending == 0 {
                        break;
                    }
                    *ready = Some(work);
                    continue;
                }
                for _ in 0..(self.dirs.len() / n).clamp(1, 12) {
                    let i = self.dirs.pop().unwrap();
                    work.dirs.push((i, self.tree.location(i)));
                }
                jobs.send(work).map_err(|_| Failure::Cancelled)?;
                pending += 1;
            }
            Ok(())
        })
    }
}

pub fn run(path: &Path, cancel: &Cancel, progress: &Progress) -> Result<Tree, Failure> {
    inventory(path, cancel, progress, true, false, None)
}

/// Keep the privileged metadata channel exclusive to the interactive analyzer.
/// Folder scans and external tool calls retain the caller's ordinary visibility.
pub fn run_for_ui(
    path: &Path,
    cancel: &Cancel,
    progress: &Progress,
) -> Result<Tree, Failure> {
    inventory(path, cancel, progress, true, true, None)
}

fn try_mft(
    root: &LocatedFile,
    progress: &Progress,
    cancel: &Cancel,
) -> Result<Option<platform::ntfs_space::Index>, Failure> {
    let path = &root.path;
    if root.id.object & 0x0000_ffff_ffff_ffff != 5
        || !path
            .to_str()
            .is_some_and(|s| platform::ntfs_service::validate_drive_root(s).is_ok())
        || !platform::ntfs::volume(path)
            .is_ok_and(|v| v.serial == root.id.volume && v.filesystem.eq_ignore_ascii_case("NTFS"))
    {
        return Ok(None);
    }
    let result = platform::ntfs_service::space_index(path, root.id.volume, |index| {
        if cancel.is_cancelled() {
            return Err(std::io::ErrorKind::Interrupted.into());
        }
        progress.stage.store(READING, Ordering::Relaxed);
        progress.send(index.files, index.dirs, index.bytes);
        Ok(())
    });
    if cancel.is_cancelled() {
        return Err(Failure::Cancelled);
    }
    let reason = match result {
        Ok(index) if index.has_parent(root.id.object) => {
            if !platform::inspect(path)
                .is_ok_and(|m| m.file.id == root.id && m.is_dir && !m.is_link)
            {
                return Err(Failure::Unavailable);
            }
            return Ok(Some(index));
        }
        Err(e) if e.kind() == std::io::ErrorKind::Unsupported => UPDATE,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => ENABLE,
        _ => STANDARD,
    };
    progress.send(0, 0, 0);
    progress.stage.store(reason, Ordering::Relaxed);
    Ok(None)
}
pub fn audited(path: &Path, cancel: &Cancel) -> Result<(Tree, Audit), Failure> {
    audited_with_progress(path, cancel, &Progress::default())
}

/// Keep MCP inventories in the caller's security context even on indexed volumes.
pub fn audited_with_progress(
    path: &Path,
    cancel: &Cancel,
    progress: &Progress,
) -> Result<(Tree, Audit), Failure> {
    let mut audit = Audit::default();
    audit.modified_ms.push(0);
    let tree = inventory(path, cancel, progress, true, false, Some(&mut audit))?;
    debug_assert_eq!(tree.nodes.len(), audit.modified_ms.len());
    Ok((tree, audit))
}

fn inventory(
    path: &Path,
    cancel: &Cancel,
    progress: &Progress,
    prefer_native: bool,
    interactive: bool,
    audit: Option<&mut Audit>,
) -> Result<Tree, Failure> {
    let start = Instant::now();
    if cancel.is_cancelled() {
        return Err(Failure::Cancelled);
    }
    let cap = capacity::read(path).ok();
    if cancel.is_cancelled() {
        return Err(Failure::Cancelled);
    }
    let guard = fm_contracts::volume_reads()
        .enter(path, true, cancel)
        .map_err(|_| Failure::Cancelled)?;
    let active = guard.cancel.clone();
    let cancel = &active;
    let meta = platform::inspect(path).map_err(|_| Failure::Unavailable)?;
    if !meta.is_dir || meta.is_link {
        return Err(Failure::Link);
    }
    if cancel.is_cancelled() {
        return Err(Failure::Cancelled);
    }
    let mft = if interactive {
        try_mft(&meta.file, progress, cancel)?
    } else {
        None
    };
    let mut cursor = if prefer_native && mft.is_none() {
        Reader::open_for_analysis(&meta, cancel).ok()
    } else {
        None
    };
    let tree = Tree {
        root: meta.file.clone(),
        mft: false,
        mft_names: Default::default(),
        counts: vec![Counts { files: 1, ..Counts::default() }, Counts::default()],
        nodes: {
            let mut nodes = Nodes::default();
            nodes.push(Node {
                branch: DIRECTORY | 1,
                object: meta.file.id.object,
                ..Default::default()
            });
            nodes
        },
        names: Default::default(),
        fallback_times: if cursor.is_some() {
            Vec::new()
        } else {
            vec![0]
        },
        folders: 0,
        links: 0,
        unreadable: 0,
        shared: 0,
        physical: cursor.is_some(),
        capacity: cap,
        elapsed: Duration::ZERO,
    };
    let mut scan = Scan {
        audit,
        tree,
        seen: HashSet::new(),
        candidates: DuplicateCandidates::default(),
        dirs: vec![0],
        files: 0,
        bytes: 0,
        progress,
    };
    if let Some(index) = mft {
        scan.assemble(index, cancel)?;
    }
    let mut tried_parallel = false;
    while !scan.dirs.is_empty() {
        if cancel.is_cancelled() {
            return Err(Failure::Cancelled);
        }
        if !tried_parallel && cursor.is_some() && scan.dirs.len() >= 32 {
            tried_parallel = true;
            let cpus = thread::available_parallelism().map_or(1, usize::from);
            // Reuse the platform's fixed NTFS / no seek penalty probe. Never
            // fan out on spinning disks, network paths or unknown devices.
            if cpus >= 4 && platform::ntfs::supports_parallel_copy(path, path, meta.file.id.volume)
            {
                scan.parallel(&meta, cancel, (cpus * 3 / 4).min(if scan.audit.is_some() { 4 } else { 12 }))?;
            }
        }
        let Some(i) = scan.dirs.pop() else { break };
        let first = scan.tree.nodes.len() as u32;
        let result = match &mut cursor {
            Some(reader) => read_directory(
                reader,
                (i != 0).then(|| scan.tree.location(i)),
                cancel,
                |name, object, attrs, size, disk, modified_ms| scan.append(i, name, object, attrs, size, disk, modified_ms),
            ),
            None => scan.portable(i, cancel),
        };
        if cancel.is_cancelled() {
            return Err(Failure::Cancelled);
        }
        scan.finish_directory(i, first, result)?;
    }
    drop(cursor);
    drop(guard);
    if !scan.tree.mft && scan.tree.shared != 0 {
        scan.assign_shared(cancel)?;
    }
    drop(scan.seen);
    drop(scan.candidates);
    drop(scan.dirs);
    progress.send(scan.files, scan.tree.folders, scan.bytes);
    let mut tree = scan.tree;
    tree.nodes.compact_tail();
    tree.counts.shrink_to_fit();
    tree.names.compact();
    tree.fallback_times.shrink_to_fit();
    for i in (1..tree.nodes.len()).rev() {
        if i & 4095 == 0 && cancel.is_cancelled() {
            return Err(Failure::Cancelled);
        }
        let parent_index = tree.parent(i as u32);
        let child = &tree.nodes[i];
        let child_counts = tree.counts[child.counts_slot()];
        let (size, disk, folder) = (child.size, child.disk, child.folder());
        let parent = &mut tree.nodes[parent_index as usize];
        parent.size = parent.size.saturating_add(size);
        parent.disk = parent.disk.saturating_add(disk);
        debug_assert!(parent.folder());
        let parent_counts = &mut tree.counts[parent.counts_slot()];
        parent_counts.files += child_counts.files;
        parent_counts.folders += child_counts.folders + u32::from(folder);
    }
    if cancel.is_cancelled() {
        return Err(Failure::Cancelled);
    }
    tree.elapsed = start.elapsed();
    Ok(tree)
}

#[cfg(test)]
mod tests {
    use super::super::view::{Mode, Rows, Scope};
    use super::*;

    #[test]
    fn cross_page_links_use_full_identity_and_depth_first_charging() {
        let root = std::env::temp_dir().join(format!("fm-space-pages-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let progress = Progress::default();
        let mut tree = run(&root, &Cancel::default(), &progress).unwrap();
        fs::remove_dir(&root).unwrap();
        tree.physical = true;
        let mut scan = Scan {
            tree,
            progress: &progress,
            audit: None,
            seen: HashSet::new(),
            candidates: DuplicateCandidates::default(),
            dirs: Vec::new(),
            files: 0,
            bytes: 0,
        };
        let first = [0x6587, 0x4ef6];
        let last = [0x1e00, 0xd800];
        scan.append(0, &first, 500, 0x10, 0, 0, 0).unwrap();
        scan.append(0, &last, 501, 0x10, 0, 0, 0).unwrap();
        scan.finish_directory(0, 1, Ok(())).unwrap();
        let link = 0xff01_0000_0070_00c5;
        let other = link ^ (1 << 48);
        // Simulate parallel read completion in inverse depth-first order.
        scan.append(1, &first, link, 0, 80, 64, 0).unwrap();
        scan.append(1, &first, other, 0, 80, 64, 0).unwrap();
        for i in 0..33_000u64 {
            scan.append(1, &[0xdffe, 0x65e5, i as u16, 65, 66], 1000+i, 0, 1, 4, 0).unwrap();
        }
        scan.finish_directory(1, 3, Ok(())).unwrap();
        let tail = scan.tree.nodes.len() as u32;
        scan.append(2, &last, link, 0, 80, 64, 0).unwrap();
        scan.finish_directory(2, tail, Ok(())).unwrap();
        scan.dirs.clear();
        scan.assign_shared(&Cancel::default()).unwrap();
        assert_eq!(scan.tree.shared, 1);
        assert_eq!(scan.bytes, 128 + 33_000 * 4);
        assert_eq!(scan.tree.get(3).disk, 0);
        assert_eq!(scan.tree.get(4).disk, 64);
        assert_eq!(scan.tree.get(tail).disk, 64);
        assert_eq!(scan.tree.parent(tail), 2);
        assert_eq!(scan.tree.parent(tail - 1), 1);
        assert_eq!(scan.tree.name(tail), last);
        assert_eq!(scan.tree.name(tail - 1), [0xdffe, 0x65e5, 32999, 65, 66]);
        assert_eq!(scan.tree.directory_node(501), Some(2));
        assert_eq!(scan.tree.directory_node(link), None);
    }

    #[test]
    fn files_share_counts_without_losing_empty_directories_or_file_identity() {
        assert_eq!(size_of::<Node>(), 32);
        assert_eq!(size_of::<Counts>(), 24);
        let root = std::env::temp_dir().join(format!("fm-space-leaves-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join("empty")).unwrap();
        for id in 0..128 {
            fs::write(root.join(format!("file-{id}.txt")), [id as u8]).unwrap();
        }
        let tree = run(&root, &Cancel::default(), &Progress::default()).unwrap();
        assert_eq!(tree.counts.len(), 3);
        assert_eq!(tree.parent(0), 0);
        assert_eq!(tree.counts(0).node, 0);
        let counts = tree.counts(0);
        assert_eq!((counts.files, counts.folders, counts.children().len()), (128, 1, 129));
        for id in counts.children() {
            let n = tree.get(id);
            assert_eq!(n.folder(), tree.label(id) == "empty");
            assert_eq!(tree.parent(id), 0);
            if n.folder() {
                assert_eq!(tree.counts(id).node, id);
            }
            assert_eq!(tree.counts(id).files, u32::from(!n.folder()));
            assert!(tree.counts(id).children().is_empty());
            assert_eq!(tree.path(id), root.join(tree.label(id)));
        }
        assert_eq!(tree.heap_bytes(), tree.nodes.heap_bytes()
            + tree.counts.capacity() * size_of::<Counts>()
            + tree.mft_names.heap_bytes()
            + tree.names.heap_bytes()
            + tree.fallback_times.capacity() * size_of::<u64>() + tree.root.path.capacity());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn dense_flat_list_keeps_every_row_and_drills_into_exact_type_totals() {
        let dir = std::env::temp_dir().join(format!("fm-space-dense-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let suffixes = [".TXT", ".txt", ".Md", ".csv", ".資料", ""];
        for i in 0..600 {
            let suffix = suffixes[i % suffixes.len()];
            fs::write(dir.join(format!("data-測試-{i:03}{suffix}")), [1u8; 64]).unwrap();
        }
        let cancel = Cancel::default();
        let tree = run(&dir, &cancel, &Progress::default()).unwrap();
        let scope = Scope::root(false);
        let rows = Rows::query(&tree, &scope, &cancel);
        assert_eq!((rows.len(), rows.total), (600, 600 * 64));
        assert!(rows.tiles.is_empty());
        assert_eq!(rows.overview.len(), 5);
        assert_eq!(rows.overview[0].kind.as_deref(), Some(".txt"));
        assert_eq!(rows.overview[0].files, 200);
        assert_eq!(rows.overview.iter().map(|g| g.bytes).sum::<u64>(), rows.total);
        assert_eq!(rows.overview.iter().map(|g| g.files).sum::<u32>(), 600);
        assert!(rows.slice_for(&tree, 600).is_none());
        for (pos, group) in rows.overview.iter().enumerate() {
            let detail = Scope { mode: Mode::Types, extension: group.kind.clone(), ..scope.clone() };
            let drill = Rows::query(&tree, &detail, &cancel);
            assert_eq!((drill.count, drill.total), (group.files.into(), group.bytes));
            let expected: Vec<_> = (0..rows.len()).filter(|&i| rows.slice_for(&tree, i) == Some(pos))
                .map(|i| rows.id(i).unwrap()).collect();
            assert_eq!((0..drill.len()).map(|i| drill.id(i).unwrap()).collect::<Vec<_>>(), expected);
        }
        let filter = Scope { filter: "  DATA-測試-01  ".into(), ..scope.clone() };
        assert!(filter.path_rows());
        let filtered = Rows::query(&tree, &filter, &cancel);
        assert_eq!(filtered.len(), 10);
        assert!(filtered.overview.is_empty());
        assert!(!filtered.tiles.is_empty());
        let stop = Cancel::default();
        stop.cancel();
        assert_eq!(Rows::query(&tree, &filter, &stop).len(), 0);
        fs::create_dir(dir.join("subfolder")).unwrap();
        let nested = run(&dir, &cancel, &Progress::default()).unwrap();
        assert!(Rows::query(&nested, &scope, &cancel).overview.is_empty());
        fs::write(dir.join("large.txt"), [1; 8192]).unwrap();
        let dominant = run(&dir, &cancel, &Progress::default()).unwrap();
        let largest = Scope { mode: Mode::Largest, ..scope };
        let top = Rows::query(&dominant, &largest, &cancel);
        assert!(top.overview.is_empty());
        assert_eq!(top.name(&dominant, 0), "large.txt");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn broad_inventory_preserves_ranges_and_depth_first_hard_link_ownership() {
        let dir = std::env::temp_dir().join(format!("fm-space-wide-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let dirs = (0..48)
            .map(|i| dir.join(format!("folder-{i:02}")))
            .collect::<Vec<_>>();
        for path in &dirs {
            fs::create_dir(path).unwrap();
        }
        let file = dirs[1].join("data.bin");
        fs::write(&file, vec![13u8; 65536]).unwrap();
        for path in dirs.iter().skip(2) {
            fs::hard_link(&file, path.join("data.bin")).unwrap();
        }
        let tree = run(&dir, &Cancel::default(), &Progress::default()).unwrap();
        let root = tree.get(0);
        assert_eq!((tree.counts(0).files, tree.counts(0).folders, root.size), (47, 48, 47 * 65536));
        assert_eq!(tree.counts(0).children().len(), 48);
        assert_eq!(tree.unreadable, 0);
        let mut first = true;
        for i in tree.counts(0).children().rev() {
            let node = tree.get(i);
            assert!(node.folder());
            assert_eq!(tree.counts(i).children().len(), usize::from(tree.path(i) != dirs[0]));
            for child in tree.counts(i).children() {
                assert_eq!(tree.parent(child), i);
                assert_eq!(tree.label(child), "data.bin");
                if tree.physical {
                    assert_eq!(node.disk, if first { root.disk } else { 0 });
                }
                first = false;
            }
        }
        if tree.physical {
            assert_eq!(tree.shared, 46);
        }
        for (i, path) in dirs.iter().enumerate() {
            if i != 0 {
                fs::remove_file(path.join("data.bin")).unwrap();
            }
            fs::remove_dir(path).unwrap();
        }
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn inventory_deep_counts_and_reclassification() {
        let dir = std::env::temp_dir().join(format!(
            "fm-space-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        assert!(dir.is_absolute());
        fs::create_dir(&dir).unwrap();
        let a = dir.join("甲");
        let b = a.join("乙");
        fs::create_dir(&a).unwrap();
        fs::create_dir(&b).unwrap();
        let first = b.join("图.ABC");
        let second = dir.join("copy.abc");
        let empty = a.join(".noext");
        fs::write(&first, vec![79u8; 65536]).unwrap();
        fs::hard_link(&first, &second).unwrap();
        fs::write(&empty, []).unwrap();
        let cancel = Cancel::default();
        let t = run(&dir, &cancel, &Progress::default()).unwrap();
        assert_eq!(t.folders, 2);
        assert_eq!(t.counts(0).folders, 2);
        assert_eq!(t.counts.iter().filter(|n| n.folders == 1).count(), 1);
        assert_eq!(t.counts(0).files, 3);
        assert_eq!(t.get(0).size, 131072);
        if t.physical {
            assert_eq!(t.shared, 1);
            assert_eq!(t.get(0).disk, 65536);
            for i in 0..t.nodes.len() as u32 {
                let known = t.location(i);
                assert_eq!(known.id, platform::locate(&known.path).unwrap().id);
            }
        }
        assert_eq!(
            t.path(
                (0..t.nodes.len() as u32)
                    .find(|&i| t.label(i) == "图.ABC")
                    .unwrap()
            ),
            first
        );
        let mut scope = Scope::root(false);
        scope.mode = Mode::Types;
        let types = Rows::query(&t, &scope, &cancel);
        assert_eq!(types.len(), 2);
        assert_eq!(types.kind(0), Some(".abc"));
        assert_eq!(types.files(&t, 0), 2);
        scope.extension = Some(".abc".into());
        let subset = Rows::query(&t, &scope, &cancel);
        assert_eq!(subset.len(), 2);
        assert_eq!(subset.total, 131072);
        scope = scope.up(&t).unwrap();
        assert!(scope.extension.is_none());
        scope.mode = Mode::Largest;
        let sorted = Rows::query(&t, &scope, &cancel);
        assert_eq!(sorted.len(), 3);
        assert_eq!(sorted.bytes(&t, &scope, 2), 0);
        assert!(matches!(
            run(&first, &cancel, &Progress::default()),
            Err(Failure::Link)
        ));
        let other = inventory(&dir, &cancel, &Progress::default(), false, false, None).unwrap();
        assert!(!other.physical);
        assert_eq!(other.get(0).size, t.get(0).size);
        assert_eq!(other.counts(0).files, t.counts(0).files);
        let find = |tree: &Tree| {
            (1..tree.nodes.len() as u32)
                .find(|&i| tree.path(i) == first)
                .unwrap()
        };
        let id = find(&t);
        let fallback_id = find(&other);
        let sub = t.parent(id);
        let mut prior = Scope::root(true);
        prior.mode = Mode::Largest;
        prior.dir = u32::MAX; // stale indices must never reach a refreshed tree
        let resumed = prior.clone().resume(&other, t.location(sub).id);
        assert_eq!(other.path(resumed.dir), b);
        for tree in [&t, &other] {
            for i in 1..tree.nodes.len() as u32 {
                let parent = tree.parent(i);
                assert!(parent < i && tree.get(parent).folder());
                assert!(tree.counts(parent).children().contains(&i));
                assert_eq!(tree.path(i).parent(), Some(tree.path(parent).as_path()));
                if tree.get(i).folder() {
                    assert_eq!(tree.counts(i).node, i);
                }
            }
        }
        assert!(!resumed.disk);
        assert_eq!(resumed.mode, Mode::Largest);
        assert_eq!(prior.resume(&other, t.location(id).id).dir, 0);
        assert_eq!(t.checked_location(id).unwrap().path, first);
        assert_eq!(other.checked_location(fallback_id).unwrap().path, first);
        let moved = b.join("moved.abc");
        fs::rename(&first, &moved).unwrap();
        assert!(t.checked_location(id).is_none());
        assert!(other.checked_location(fallback_id).is_none());
        // Same name and length, but a different on-disk object.
        fs::write(&first, vec![32u8; 65536]).unwrap();
        if t.physical {
            assert!(t.checked_location(id).is_none())
        }
        fs::write(&first, b"changed").unwrap();
        assert!(t.checked_location(id).is_none());
        assert!(other.checked_location(fallback_id).is_none());
        fs::remove_file(&first).unwrap();
        fs::rename(&moved, &first).unwrap();
        assert!(t.checked_location(id).is_some());
        cancel.cancel();
        assert!(matches!(
            run(&dir, &cancel, &Progress::default()),
            Err(Failure::Cancelled)
        ));
        for f in [first, second, empty] {
            fs::remove_file(f).unwrap()
        }
        for d in [b, a, dir] {
            fs::remove_dir(d).unwrap()
        }
    }
}
