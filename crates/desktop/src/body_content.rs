//! Bounded, single-directory ContentSearch worker. The filename actor never constructs this object.
mod line_hit;
#[path = "body_content/formats.rs"] mod formats;
#[path = "body_content/cache.rs"] mod cache;
#[cfg(feature = "experimental-native-filename-index")]
#[path = "body_content/postings.rs"] mod postings;
#[path = "body_content/indexed.rs"]
pub(crate) mod indexed;

pub(crate) fn clear_idle_cache(all: bool) {
    cache::clear_idle(all);
    indexed::clear_idle_cache(all);
}
use fm_contracts::{Cancel, LocatedFile};
use rusqlite::{Connection, params};
use windows::Win32::Storage::FileSystem::BY_HANDLE_FILE_INFORMATION;
use std::{
    collections::{HashMap, HashSet},
    fs::{File, OpenOptions},
    io::{self, Read},
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Component, Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    time::Duration,
};

const MAX_BYTES: usize = 256 * 1024;
const MAX_TOTAL: usize = 8 * 1024 * 1024;
const MAX_FILES: usize = 256;
const SCHEMA: &str = include_str!("body_content/schema.sql");
const LONG: &str = include_str!("body_content/long-term.sql");
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetFinalPathNameByHandleW(h: isize, name: *mut u16, length: u32, flags: u32) -> u32;
    fn FindFirstChangeNotificationW(path: *const u16, subtree: i32, filter: u32) -> isize;
    fn FindNextChangeNotification(handle: isize) -> i32;
    fn FindCloseChangeNotification(handle: isize) -> i32;
    fn WaitForSingleObject(handle: isize, timeout: u32) -> u32;
    fn GetFileInformationByHandle(h: isize, info: *mut BY_HANDLE_FILE_INFORMATION) -> i32;
}
struct Watch(isize);
impl Watch {
    fn new(p: &Path) -> io::Result<Self> {
        let name: Vec<u16> = p.as_os_str().encode_wide().chain(Some(0)).collect();
        let h = unsafe {
            FindFirstChangeNotificationW(name.as_ptr(), 0, 0x01 | 0x02 | 0x04 | 0x08 | 0x10 | 0x100)
        };
        if h == -1 {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(h))
        }
    }
    fn changed(&self) -> io::Result<bool> {
        match unsafe { WaitForSingleObject(self.0, 0) } {
            258 => Ok(false),
            0 if unsafe { FindNextChangeNotification(self.0) } != 0 => Ok(true),
            _ => Err(io::Error::last_os_error()),
        }
    }
}
impl Drop for Watch {
    fn drop(&mut self) {
        unsafe {
            FindCloseChangeNotification(self.0);
        }
    }
}

#[derive(Clone, Debug)]
pub struct Hit {
    pub file: LocatedFile,
    pub entry: fm_contracts::Entry,
    pub snippet: String,
    pub snippet_matches: Vec<std::ops::Range<usize>>,
    pub additional_lines: usize,
    pub(crate) following_snippets: Vec<line_hit::Excerpt>,
    pub epoch: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SkipReason { Unsupported, Denied, Busy, Unavailable, Unverified, Moved, TooLarge, Decode, NoText }
impl SkipReason {
    pub fn label(self) -> &'static str {
        match self {
            Self::Unsupported => fm_settings::localization::tr("不支持的文档格式"), Self::Denied => fm_settings::localization::tr("没有读取权限"),
            Self::Busy => fm_settings::localization::tr("文件正被占用"), Self::Unavailable => fm_settings::localization::tr("无法读取"),
            Self::Unverified => fm_settings::localization::tr("无法验证本地文件身份"), Self::Moved => fm_settings::localization::tr("文件位置已变更"),
            Self::TooLarge => fm_settings::localization::tr("超过读取限额"), Self::Decode => fm_settings::localization::tr("无法解码正文"), Self::NoText => fm_settings::localization::tr("无可检索文本"),
        }
    }
    fn io(error: &io::Error, fallback: Self) -> Self {
        match error.raw_os_error() {
            Some(32 | 33) => Self::Busy, Some(5) => Self::Denied,
            Some(2 | 3) => Self::Moved, _ => fallback,
        }
    }
}
#[derive(Clone, Debug)]
pub struct SkippedFile { pub name: String, pub reason: SkipReason }
impl Hit {
    pub(crate) fn display_lines(&self, limit: usize) -> impl Iterator<Item=(&str,&[std::ops::Range<usize>])> {
        std::iter::once((self.snippet.as_str(), self.snippet_matches.as_slice()))
            .chain(self.following_snippets.iter().map(|s|(s.text.as_str(),s.ranges.as_slice())))
            .filter(|(_,ranges)|!ranges.is_empty()).take(limit.min(10))
    }
    pub(crate) fn visible_line_count(&self, limit: usize) -> usize {
        if self.snippet_matches.is_empty(){0}else{(1+self.following_snippets.len()).min(limit)}
    }
    pub(crate) fn remaining_lines(&self, shown: usize) -> usize {
        if self.snippet_matches.is_empty(){0}else{(1+self.additional_lines).saturating_sub(shown)}
    }
}
#[derive(Debug)]
pub enum Update {
    Changed,
    Ready(usize, Vec<SkippedFile>),
    Rows(u64, Vec<Hit>),
    Error(String),
}
pub struct Session {
    tx: Sender<(u64, String)>,
    pub rx: Receiver<Update>,
    active: Arc<AtomicBool>,
    cancel: Cancel,
    pub epoch: Arc<AtomicU64>,
}
impl Session {
    pub fn start(root: PathBuf) -> Self {
        let (tx, queries) = mpsc::channel();
        let (events, rx) = mpsc::channel();
        let active = Arc::new(AtomicBool::new(true));
        let epoch = Arc::new(AtomicU64::new(1));
        let a = active.clone();
        let cancel = Cancel::default();
        let worker_cancel = cancel.clone();
        let epoch2 = epoch.clone();
        std::thread::spawn(move || {
            if let Err(e) = run(root, &a, &worker_cancel, &epoch2, queries, &events) {
                epoch2.fetch_add(1, Ordering::AcqRel);
                let _ = events.send(Update::Error(e));
            }
        });
        Self {
            tx,
            rx,
            active,
            cancel,
            epoch,
        }
    }
    pub fn revoke(&self) {
        self.cancel.cancel();
        self.active.store(false, Ordering::Release);
        self.epoch.fetch_add(1, Ordering::AcqRel);
    }
    pub fn query(&self, ticket: u64, term: String) -> bool {
        self.tx.send((ticket, term)).is_ok()
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.revoke();
    }
}
fn scope(root: &Path) -> Result<Vec<File>, String> {
    hold_directory(root, false)
}
fn hold_directory(root: &Path, allow_volume_root: bool) -> Result<Vec<File>, String> {
    if !matches!(root.components().next(), Some(Component::Prefix(p))
        if matches!(p.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)))
        || !root.is_absolute()
        || (!allow_volume_root && root.parent().is_none())
        || root
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return Err(fm_settings::localization::tr("请选择本地磁盘上的普通子目录").into());
    }
    let mut dirs: Vec<_> = root.ancestors().collect();
    dirs.reverse();
    let mut held = Vec::new();
    for d in dirs {
        let fd = OpenOptions::new()
            .access_mode(0x80)
            .share_mode(3)
            .custom_flags(0x02000000 | 0x00200000)
            .open(d)
            .map_err(|e| e.to_string())?;
        let m = fd.metadata().map_err(|e| e.to_string())?;
        if !m.is_dir() || m.file_attributes() & 0x400 != 0 {
            return Err(fm_settings::localization::tr("不支持链接或重解析目录").into());
        }
        held.push(fd);
    }
    Ok(held)
}
fn final_path(f: &File) -> io::Result<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    let h = f.as_raw_handle() as isize;
    let mut buffer = [0u16; 512];
    let count = unsafe { GetFinalPathNameByHandleW(h, buffer.as_mut_ptr(), buffer.len() as u32, 0) };
    if count == 0 || count > 32768 {
        return Err(io::Error::last_os_error());
    }
    if (count as usize) < buffer.len() {
        return Ok(PathBuf::from(std::ffi::OsString::from_wide(&buffer[..count as usize])));
    }
    let mut name = vec![0u16; count as usize];
    let len = unsafe { GetFinalPathNameByHandleW(h, name.as_mut_ptr(), count, 0) };
    if len == 0 || len >= count {
        return Err(io::Error::last_os_error());
    }
    Ok(PathBuf::from(std::ffi::OsString::from_wide(
        &name[..len as usize],
    )))
}
fn plain(path: &Path) -> io::Result<File> {
    plain_with_information(path).map(|(file, _)| file)
}
fn plain_with_information(path: &Path) -> io::Result<(File, BY_HANDLE_FILE_INFORMATION)> {
    let f = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .custom_flags(0x00200000)
        .open(path)?;
    let mut information = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(f.as_raw_handle() as isize, &mut information) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if information.dwFileAttributes & (0x400 | 0x10 | 0x1000 | 0x40000 | 0x400000) != 0 || information.nNumberOfLinks != 1 {
        return Err(io::Error::other(fm_settings::localization::tr("不是单链接的本地常规文件")));
    }
    Ok((f, information))
}
pub fn current(file: &LocatedFile) -> bool {
    let Some(parent) = file.path.parent() else {
        return false;
    };
    let Some(name) = file.path.file_name() else {
        return false;
    };
    let Ok(held) = scope(parent) else {
        return false;
    };
    let Some(root) = held.last() else {
        return false;
    };
    let Ok(physical) = final_path(root) else {
        return false;
    };
    let Ok(f) = plain(&file.path) else {
        return false;
    };
    final_path(&f).ok().as_deref() == Some(physical.join(name).as_path())
        && fm_platform_windows::identity(&f).is_ok_and(|id| id == file.id)
}
struct Index {
    db: Connection,
    files: HashMap<String, fm_contracts::Entry>,
    names: Vec<std::ffi::OsString>,
    skipped: Vec<SkippedFile>,
}
fn build(root: &Path, physical: &Path, active: &AtomicBool, cancel: &Cancel) -> Result<Index, String> {
    let db = Connection::open_in_memory().map_err(|e| e.to_string())?;
    db.execute_batch("PRAGMA temp_store=MEMORY;")
        .map_err(|e| e.to_string())?;
    db.execute_batch(SCHEMA).map_err(|e| e.to_string())?;
    let mut files = HashMap::new();
    let mut names = Vec::new();
    let mut total = 0;
    let mut items = 0;
    let mut candidates = 0usize;
    let mut admitted_bytes = 0u64;
    let mut pdf_pages = 12usize;
    let mut skipped = Vec::new();
    for item in std::fs::read_dir(root).map_err(|e| e.to_string())? {
        if !active.load(Ordering::Acquire) {
            return Err(fm_settings::localization::tr("目录已撤销").into());
        }
        items += 1;
        if items > 4096 {
            return Err(fm_settings::localization::tr("本次范围超过 4096 个目录项").into());
        }
        let item = item.map_err(|e| e.to_string())?;
        if !item.file_type().is_ok_and(|kind| kind.is_file()) {continue;}
        let path=item.path();
        // Filenames share the bounded body enumeration. No content reads for unsupported types.
        names.push(item.file_name());
        let Some(ext) = path.extension().and_then(|x| x.to_str()).map(str::to_ascii_lowercase) else {continue};
        let mut skip = |reason| skipped.push(SkippedFile {
            name: item.file_name().to_string_lossy().into_owned(), reason,
        });
        if !formats::supported(&ext) {
            if matches!(ext.as_str(),"doc"|"xls"|"ppt"|"wps"|"et"|"dps") {skip(SkipReason::Unsupported);}
            continue;
        }
        candidates += 1;
        if candidates > MAX_FILES {return Err(fm_settings::localization::tr("超过 256 个候选文档，请选择较小目录").into());}
        let Some(key) = path.file_name().and_then(|x| x.to_str()).map(str::to_owned)
            else {skip(SkipReason::Unverified);continue};
        let mut f=match plain(&path) {Ok(file)=>file,Err(e)=>{skip(SkipReason::io(&e,SkipReason::Unverified));continue}};
        match final_path(&f) {
            Ok(actual) if actual==physical.join(&key)=>{},
            Ok(_)=>{skip(SkipReason::Moved);continue},
            Err(e)=>{skip(SkipReason::io(&e,SkipReason::Unverified));continue}
        }
        let meta=match f.metadata(){Ok(value)=>value,Err(e)=>{skip(SkipReason::io(&e,SkipReason::Unavailable));continue}};
        if meta.len()>formats::source_limit(&ext) {skip(SkipReason::TooLarge);continue;}
        admitted_bytes += meta.len();
        if admitted_bytes>32*1024*1024 {return Err(fm_settings::localization::tr("候选文档合计超过 32 MiB，请缩小范围").into());}
        let Ok(id)=fm_platform_windows::identity(&f) else {skip(SkipReason::Unverified);continue};
        let located=LocatedFile {id,path};
        let text=match formats::read(&mut f,&located,&ext,cancel,&mut pdf_pages) {
            Ok(value)=>value,
            Err(e)=>{
                let reason=if e.kind()==io::ErrorKind::FileTooLarge {SkipReason::TooLarge}
                    else if matches!(ext.as_str(),"txt"|"md") && e.kind()!=io::ErrorKind::InvalidData {SkipReason::Unavailable}
                    else {SkipReason::Decode};
                skip(SkipReason::io(&e,reason));continue
            }
        };
        if text.trim().is_empty(){skip(SkipReason::NoText);continue;}
        if text.chars().any(|c|c.is_control() && !matches!(c,'\t'|'\r'|'\n')){skip(SkipReason::Decode);continue;}
        total+=text.len();
        if total>MAX_TOTAL {return Err(fm_settings::localization::tr("索引正文超过 8 MiB，请缩小范围").into());}
        db.execute(
            "INSERT INTO files(path,last_modified,file_size,indexed_at) VALUES(?1,?2,?3,0)",
            params![key, meta.last_write_time() as i64, meta.len() as i64],
        )
        .map_err(|e| e.to_string())?;
        let row = db.last_insert_rowid();
        db.execute(
            "INSERT INTO files_fts(rowid,content) VALUES(?1,?2)",
            params![row, text],
        )
        .map_err(|e| e.to_string())?;
        let entry = verified_entry(located,key.clone(),&meta);
        files.insert(key, entry);
    }
    Ok(Index { db, files, names, skipped })
}
fn verified_entry(located:LocatedFile, name:String, meta:&std::fs::Metadata)->fm_contracts::Entry {
    let millis = |v: std::io::Result<std::time::SystemTime>| v.ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64);
    fm_contracts::Entry {
        file: located, name, is_dir: false, is_link: false,
        size: meta.len(), modified_ms: millis(meta.modified()).unwrap_or(0),
        details: fm_contracts::EntryDetails {
            verification: fm_contracts::EntryVerification::HandleVerified,
            created_ms: millis(meta.created()), accessed_ms: millis(meta.accessed()),
            attributes: Some(meta.file_attributes()),
        },
    }
}
// The worker holds the original root and ancestor leases until this query returns.
fn matched_name_entry(root:&Path,physical:&Path,name:&std::ffi::OsStr)->Option<fm_contracts::Entry> {
    let path=root.join(name);
    let file=plain(&path).ok()?;
    if final_path(&file).ok()?!=physical.join(name){return None;}
    let id=fm_platform_windows::identity(&file).ok()?;
    if id.volume==0 || id.object==0 {return None;}
    Some(verified_entry(LocatedFile{id,path},name.to_string_lossy().into_owned(),&file.metadata().ok()?))
}
pub fn literal(q: &str) -> Result<String, String> {
    let s = q.trim();
    if s.is_empty() {
        return Ok(String::new());
    }
    if s.chars().count() > 96 || s.chars().any(|c| c.is_control() || (c.is_whitespace() && c != ' ')) {
        return Err(fm_settings::localization::tr("请输入不超过 96 个字符的词语或短语（普通空格可用）").into());
    }
    Ok(s.to_owned())
}
pub fn mark(text: &str, term: &str) -> Vec<std::ops::Range<usize>> {
    if term.is_empty() {
        return vec![];
    }
    text.to_ascii_lowercase()
        .match_indices(&term.to_ascii_lowercase())
        .map(|(i, s)| i..i + s.len())
        .collect()
}
impl Index {
    fn search(&self, q: &str, epoch: u64, root:&Path, physical:&Path, active:&AtomicBool) -> Result<Vec<Hit>, String> {
        let term = literal(q)?;
        if term.is_empty() {
            return Ok(vec![]);
        }
        let short = term.chars().count() < 3;
        let sql = if short {
            "SELECT f.id,f.path FROM files_fts JOIN files f ON f.id=files_fts.rowid WHERE files_fts.content LIKE ?1 ESCAPE '\\' LIMIT ?2"
        } else {
            LONG
        };
        let mut st = self.db.prepare(sql).map_err(|e| e.to_string())?;
        if short {
            let escaped = term
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_");
            st.raw_bind_parameter(2, MAX_FILES as i64).map_err(|e|e.to_string())?;
            st.raw_bind_parameter(1, format!("%{escaped}%"))
                .map_err(|e| e.to_string())?;
        } else {
            st.raw_bind_parameter(
                st.parameter_index("@query").unwrap().unwrap(),
                format!("\"{}\"", term.replace('"', "\"\"")),
            )
            .map_err(|e| e.to_string())?;
            st.raw_bind_parameter(st.parameter_index("@limit").unwrap().unwrap(), MAX_FILES as i64)
                .map_err(|e| e.to_string())?;
        }
        let mut out = Vec::new();
        let mut ids = HashSet::new();
        let mut rows = st.raw_query();
        while let Some(r) = rows.next().map_err(|e| e.to_string())? {
            if !active.load(Ordering::Acquire){return Ok(Vec::new());}
            let key: String = r.get(1).map_err(|e| e.to_string())?;
            if let Some(entry) = self.files.get(&key) {
                let file = &entry.file;
                if !current(file) {
                    continue;
                }
                // The upstream trigram snippet is a ranking aid, not a complete matching-line count.
                // Read the bounded, already-indexed source in this worker, never reopen it in paint.
                let rowid: i64 = r.get(0).map_err(|e| e.to_string())?;
                let content: String=self.db.query_row(
                    "SELECT content FROM files_fts WHERE rowid=(SELECT coalesce(content_ref,id) FROM files WHERE id=?1)",
                    [rowid],|r|r.get(0)).map_err(|e|e.to_string())?;
                if let Some(hit)=line_hit::summarize(&content,&term) {
                    if !ids.insert(file.id){continue;}
                    out.push(Hit {
                        file: file.clone(),
                        entry: entry.clone(),
                        snippet: hit.text,
                        snippet_matches: hit.ranges,
                        additional_lines: hit.additional,
                        following_snippets: hit.following,
                        epoch,
                    })
                }
            }
        }
        let folded=term.to_ascii_lowercase();
        let mut added=false;
        for name in &self.names {
            if !active.load(Ordering::Acquire){return Ok(Vec::new());}
            if !name.to_string_lossy().to_ascii_lowercase().contains(&folded){continue;}
            if name.to_str().and_then(|key|self.files.get(key)).is_some_and(|entry|ids.contains(&entry.file.id)){continue;}
            let Some(entry)=matched_name_entry(root,physical,name) else{continue};
            if !ids.insert(entry.file.id){continue;}
            out.push(Hit{file:entry.file.clone(),entry,snippet:String::new(),
                snippet_matches:Vec::new(),additional_lines:0,following_snippets:Vec::new(),epoch});
            added=true;
        }
        // Interleave sources in a stable file-name order; retain the established ranking for body-only results.
        if added {out.sort_by_cached_key(|h|(h.entry.name.to_ascii_lowercase(),h.entry.name.clone()));}
        Ok(out)
    }
}
// A notification observed inside one explicit query invalidates its work. Keep that
// query for a bounded retry; the normal receive timeout coalesces burst notifications.
fn retry_changed_query(epoch: &AtomicU64, remaining: &mut u8, events: &Sender<Update>) -> bool {
    epoch.fetch_add(1, Ordering::AcqRel);
    if *remaining == 0 {
        let _ = events.send(Update::Changed);
        return false;
    }
    *remaining -= 1;
    true
}

fn run(
    root: PathBuf,
    active: &AtomicBool,
    cancel: &Cancel,
    epoch: &AtomicU64,
    queries: Receiver<(u64, String)>,
    events: &Sender<Update>,
) -> Result<(), String> {
    let held = scope(&root)?;
    let admitted = fm_application::input_path::resolve_normalized(&root)?;
    if admitted.selected.is_some()
        || fm_platform_windows::identity(held.last().ok_or(fm_settings::localization::tr("缺少目录句柄"))?)
            .map_err(|e| e.to_string())?
            != admitted.directory.id
    {
        return Err(fm_settings::localization::tr("选择的目录身份已改变").into());
    }
    let physical = final_path(held.last().ok_or(fm_settings::localization::tr("缺少目录句柄"))?).map_err(|e| e.to_string())?;
    let watcher = Watch::new(&root).map_err(|e| e.to_string())?;
    const MAX_CHANGED_RETRIES: u8 = 2;
    let mut retry_pending = false;
    let mut retries_remaining = 0;
    let mut request: Option<(u64,String)> = None;
    let mut index: Option<Index> = None;
    while active.load(Ordering::Acquire) {
        // Only examine a signalled directory handle while idle; never reread documents
        // on a timer or repeatedly rebuild a busy folder without a new user query.
        if watcher.changed().map_err(|e| e.to_string())? {
            epoch.fetch_add(1, Ordering::AcqRel);
            index = None;
            if !retry_pending {
                let _ = events.send(Update::Changed);
            }
        }
        let mut got = false;
        match queries.recv_timeout(Duration::from_millis(60)) {
            Ok(req) => {
                request = Some(req);
                got = true
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
            Err(_) => {}
        }
        while let Ok(req) = queries.try_recv() {
            request = Some(req);
            got = true
        }
        if got {
            retries_remaining = MAX_CHANGED_RETRIES;
            retry_pending = false;
        } else {
            got = std::mem::take(&mut retry_pending);
        }
        if !active.load(Ordering::Acquire) {return Ok(());}
        if let Some((ticket, q)) = &request {
            if got {
                if q.trim().is_empty() { let _=events.send(Update::Rows(*ticket,vec![]));continue; }
                if let Err(e)=literal(q) { let _=events.send(Update::Error(e));continue; }
                if index.is_none() {
                    let mut built=match build(&root,&physical,active,cancel){
                        Ok(value)=>value,
                        Err(_) if cancel.is_cancelled()=>return Ok(()),
                        Err(e)=>{let _=events.send(Update::Error(e));continue;}
                    };
                    if watcher.changed().map_err(|e|e.to_string())? {
                        retry_pending = retry_changed_query(epoch, &mut retries_remaining, events);
                        continue;
                    }
                    let _=events.send(Update::Ready(built.files.len(),std::mem::take(&mut built.skipped)));
                    index=Some(built);
                }
                let generation = epoch.load(Ordering::Acquire);
                let db = index.as_ref().unwrap();
                match db.search(q, generation, &root, &physical, active) {
                    Ok(rows) => {
                        if watcher.changed().map_err(|e| e.to_string())? {
                            retry_pending = retry_changed_query(epoch, &mut retries_remaining, events);
                            index = None;
                            continue;
                        }
                        let _ = events.send(Update::Rows(*ticket, rows));
                    }
                    Err(e) => {
                        let _ = events.send(Update::Error(e));
                    }
                }

            }
        }
    }
    Ok(())
}
