// The filename index supplies verified candidates from its active sources.
// Read document bodies only for the current query, within the existing extractor limits.
use super::*;
#[cfg(feature = "experimental-native-filename-index")]
#[path = "persistent.rs"]
mod persistent;
pub(crate) const INDEX_DIRECTORY: &str = "body-search-v1";
use fm_application::{DirectoryCommand, DirectoryRuntime, SearchScope};
use fm_contracts::{DOCUMENT_CANDIDATE_LIMIT, DirectoryUpdate, Entry, FileId, IndexDirectoryScope, Lane, LoadState,
    MAX_PAGE, SearchSnapshot, Ticket, ViewOptions};
use std::{sync::mpsc::TryRecvError, time::Instant};

const LEGACY_DOCUMENT_LIMIT: usize = 1_000;
const EXTENSIONS: [&str;6]=["txt","md","docx","xlsx","pptx","pdf"];
const RESULTS: usize=50;
const SOURCE_BYTES: u64=64*1024*1024;
const BUDGET: Duration=Duration::from_secs(25);

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Query {
    pub term: String,
    pub ticket: u64,
    pub scope: Option<IndexDirectoryScope>,
    pub hidden: HashSet<FileId>,
    pub show_hidden: bool,
}

impl Query {
    pub(crate) fn same_request(&self, other: &Self) -> bool {
        self.term == other.term && self.hidden == other.hidden && self.show_hidden == other.show_hidden
            && same_directory_scope(self.scope.as_ref(), other.scope.as_ref())
    }
}

pub(crate) fn same_directory_scope(left: Option<&IndexDirectoryScope>, right: Option<&IndexDirectoryScope>) -> bool {
    match (left, right) {
        (None, None) => true,
        (Some(left), Some(right)) => left.directory == right.directory && left.source_key == right.source_key
            && left.authority_epoch == right.authority_epoch,
        _ => false,
    }
}

pub(crate) fn source_epoch() -> Option<u64> {
    #[cfg(feature = "experimental-native-filename-index")]
    return fm_application::lertaro_query::native_document_epoch();
    #[cfg(not(feature = "experimental-native-filename-index"))]
    None
}

pub(super) fn clear_idle_cache(all: bool) {
    #[cfg(feature = "experimental-native-filename-index")]
    persistent::clear_idle(all);
    #[cfg(not(feature = "experimental-native-filename-index"))]
    let _ = all;
}

struct CandidateSet {
    entries: Vec<Entry>,
    partial: bool,
    at_limit: bool,
}

struct CandidateSession {
    runtime: DirectoryRuntime,
    id: u64,
}

fn query_options(query: &Query, filter: &str) -> ViewOptions {
    ViewOptions {
        query: Some(filter.to_owned()),
        show_hidden: query.show_hidden,
        search: Some(SearchSnapshot::default()),
        index_directory: query.scope.clone(),
        ..Default::default()
    }
}

fn eligible(entry: &Entry, query: &Query) -> bool {
    !entry.is_dir && !entry.is_link && !query.hidden.contains(&entry.file.id)
}

fn candidates(query: &Query, filter: &str, deadline: Instant, cancel: &Cancel)
    -> Result<CandidateSet, String> {
    let mut options = query_options(query, filter);
    options.document_candidates = true;
    collect_rows(query, options, deadline, cancel)
}

fn collect_rows(query: &Query, options: ViewOptions, deadline: Instant, cancel: &Cancel)
    -> Result<CandidateSet, String> {
    #[cfg(feature = "experimental-native-filename-index")]
    if let Some(result) = fm_application::lertaro_query::native_document_candidates(&options, cancel) {
        let (mut entries, partial) = result?;
        let at_limit = entries.len() >= DOCUMENT_CANDIDATE_LIMIT;
        entries.retain(|entry| eligible(entry, query));
        return Ok(CandidateSet { entries, partial, at_limit });
    }
    let session = CandidateSession { runtime: DirectoryRuntime::new()?, id: crate::next() };
    session.collect(query, options, 1, deadline, cancel)
}

impl Drop for CandidateSession {
    fn drop(&mut self) {
        let _=self.runtime.client.send(DirectoryCommand::Close(self.id));
    }
}
impl CandidateSession {
    fn receive(&self, deadline:Instant, cancel:&Cancel)->Result<DirectoryUpdate,String> {
        loop {
            if cancel.is_cancelled() || Instant::now()>=deadline {
                return Err("正文检索已取消或达到时间上限".into());
            }
            match self.runtime.rx.try_recv() {
                Ok(update)=>return Ok(update),
                Err(TryRecvError::Empty)=>std::thread::sleep(Duration::from_millis(8)),
                Err(TryRecvError::Disconnected)=>return Err("FilesMate 文件索引连接已断开".into()),
            }
        }
    }
    fn collect(&self, query:&Query, options: ViewOptions, generation:u64, deadline:Instant, cancel:&Cancel)
        -> Result<CandidateSet,String> {
        let request=Cancel::default();
        let result=self.collect_active(query,options,generation,deadline,cancel,&request);
        request.cancel();
        result
    }
    fn collect_active(&self, query:&Query, options: ViewOptions, generation:u64, deadline:Instant,
        cancel:&Cancel, request:&Cancel)->Result<CandidateSet,String> {
        let ticket=Ticket{session:self.id,lane:Lane::Directory,generation};
        let path=query.scope.as_ref().map(|scope|scope.directory.path.clone()).unwrap_or_default();
        self.runtime.client.search_captured_in_index_directory(ticket,path,None,SearchScope::Global,
            options,generation,request.clone(),self.runtime.reply.clone(),query.scope.clone())?;
        let view=loop {
            match self.receive(deadline,cancel)? {
                DirectoryUpdate::View(v) if v.ticket==ticket && v.query_generation==generation=>{
                    match &v.state {
                        LoadState::Failed(reason)=>return Err(reason.clone()),
                        LoadState::Cancelled=>return Err("文件索引查询已取消".into()),
                        LoadState::Unknown|LoadState::Loading=>continue,
                        _=>break v,
                    }
                }
                DirectoryUpdate::Error{ticket:observed,message} if observed==ticket=>return Err(message),
                _=>{}
            }
        };
        let count=view.rows.min(LEGACY_DOCUMENT_LIMIT);
        let mut partial = matches!(view.state, LoadState::Partial(_)) || view.total > count;
        let mut cached = vec![None; count];
        for (index, row) in view.cached_rows {
            if let Some(slot) = cached.get_mut(index) {
                *slot = Some(row);
            }
        }
        let mut entries = Vec::new();
        for (offset, page) in cached.chunks_mut(MAX_PAGE).enumerate() {
            let start = offset * MAX_PAGE;
            // The compact index publishes the first page in View.cached_rows.
            // Other sources can return a Page when it is explicitly requested.
            let rows = match take_cached_page(page) {
                Some(rows) => rows,
                None => match self.page(ticket, view.revision, start, deadline, cancel) {
                    Ok(rows) => rows,
                    Err(error) if offset == 0 || cancel.is_cancelled() => return Err(error),
                    // Candidate entries already received are still verified
                    // again against opened files before their contents are read.
                    Err(_) => { partial = true; break; }
                }
            };
            let short = rows.len() < page.len();
            entries.extend(rows.into_iter().take(page.len()).filter(|r|r.available && eligible(&r.entry, query))
                .map(|r|r.entry));
            if short {
                partial = true;
                break;
            }
        }
        Ok(CandidateSet { entries, partial, at_limit: count >= LEGACY_DOCUMENT_LIMIT })
    }

    fn page(&self, ticket: Ticket, revision: u64, start: usize, deadline: Instant, cancel: &Cancel)
        -> Result<Vec<fm_contracts::DirectoryRow>, String> {
        self.runtime.client.send(DirectoryCommand::Page { ticket, revision, start })?;
        loop {
            match self.receive(deadline, cancel)? {
                DirectoryUpdate::Page { ticket: observed, revision: version, query_generation, start: received, rows }
                    if observed == ticket && version == revision
                        && query_generation == ticket.generation && received == start => return Ok(rows),
                DirectoryUpdate::View(v) if v.ticket == ticket && v.revision != revision =>
                    return Err("正文搜索期间文件索引已变化".into()),
                DirectoryUpdate::Error { ticket: observed, message } if observed == ticket => return Err(message),
                _ => {}
            }
        }
    }
}

fn take_cached_page<T>(page: &mut [Option<T>]) -> Option<Vec<T>> {
    if page.iter().any(Option::is_none) {
        return None;
    }
    Some(page.iter_mut().filter_map(Option::take).collect())
}

pub(crate) fn names(query: &Query, ranking: fm_contracts::SearchRanking, cancel: &Cancel) -> Result<Vec<Hit>, String> {
    if cancel.is_cancelled() { return Err("文件名搜索已取消".into()); }
    let mut options = query_options(query, &query.term);
    if let Some(snapshot) = options.search.as_mut() {
        snapshot.ranking = ranking;
    }
    let entries = collect_rows(query, options, Instant::now() + BUDGET, cancel)?.entries;
    Ok(entries.into_iter().map(|entry| Hit {
        file: entry.file.clone(), entry, snippet: String::new(), snippet_matches: Vec::new(),
        additional_lines: 0, following_snippets: Vec::new(), epoch: query.ticket,
    }).collect())
}

fn document_extension(entry: &Entry) -> Option<(usize, &'static str)> {
    let suffix = entry.file.path.extension()?.to_str()?;
    EXTENSIONS.iter().copied().enumerate().find(|(_, ext)| suffix.eq_ignore_ascii_case(ext))
}

pub(crate) fn preload(query: &Query) {
    #[cfg(feature = "experimental-native-filename-index")]
    if let Some(source) = fm_application::lertaro_query::native_document_epoch() {
        persistent::preload(query, source);
    }
    #[cfg(not(feature = "experimental-native-filename-index"))]
    let _ = query;
}

pub(crate) fn search(query: Query, cancel: &Cancel, publish: impl FnMut(Vec<Hit>),
    _progress: impl FnMut(String)) -> Result<String, String>
{
    let source = source_epoch();
    crate::record(serde_json::json!({
        "event": "body_search_started", "ticket": query.ticket, "indexed": source.is_some(),
    }));
    #[cfg(feature = "experimental-native-filename-index")]
    if let Some(source) = source {
        return persistent::search(query, cancel, source, publish, _progress);
    }
    scan(query, cancel, publish)
}

fn scan(query: Query, cancel: &Cancel, mut publish: impl FnMut(Vec<Hit>)) -> Result<String, String> {
    if cancel.is_cancelled() { return Err("正文搜索已取消".into()); }
    let started = Instant::now();
    let deadline = started + BUDGET;
    let mut batch = Vec::new();
    let mut publish_at = started;
    let mut first_hit = None;
    let mut found = 0;
    let mut partial = false;
    let mut scanned = 0;
    let mut available = false;
    let mut seen = HashSet::new();
    let mut budget = ScanBudget { bytes: SOURCE_BYTES, pdf_pages: 12, cache_hits: 0 };
    let mut candidate_count = 0;
    let mut candidate_time = Duration::ZERO;
    let mut retry_by_extension = true;

    // One index request usually supplies all formats. If that shared page is
    // full, keep the original per-format coverage for documents beyond it.
    let passes = std::iter::once(None).chain(EXTENSIONS.into_iter().map(Some));
    'scan: for extension in passes {
        if extension.is_some() && !retry_by_extension { break; }
        if cancel.is_cancelled() { return Err("正文搜索已取消".into()); }
        if Instant::now() >= deadline || found >= RESULTS { partial = true; break; }
        if !batch.is_empty() {
            publish(std::mem::take(&mut batch));
            publish_at = Instant::now() + Duration::from_millis(40);
        }

        let filter = match extension {
            Some(ext) => format!("ext:{ext}"),
            None => format!("ext:{}", EXTENSIONS.join(";")),
        };
        let query_start = Instant::now();
        let candidates = candidates(&query, &filter, deadline, cancel);
        candidate_time += query_start.elapsed();
        candidate_count += 1;
        let Ok(mut candidates) = candidates else {
            if extension.is_some() { partial = true; }
            continue;
        };
        available = true;
        if extension.is_none() {
            retry_by_extension = candidates.at_limit;
            partial |= candidates.partial && !candidates.at_limit;
            candidates.entries.sort_by_key(|entry| document_extension(entry).map_or(usize::MAX, |(rank, _)| rank));
        } else {
            partial |= candidates.partial;
        }

        for entry in candidates.entries {
            if cancel.is_cancelled() { return Err("正文搜索已取消".into()); }
            if Instant::now() >= deadline || found >= RESULTS { partial = true; break 'scan; }
            let Some((_, ext)) = document_extension(&entry) else { continue; };
            if extension.is_some_and(|requested| requested != ext) { continue; }
            if !seen.insert(entry.file.id) { continue; }
            if entry.size > budget.bytes || entry.size > formats::source_limit(ext) { partial = true; continue; }
            match indexed_hit(entry, &query, ext, &mut budget, cancel) {
                Ok(Some(hit)) => {
                    scanned += 1;
                    found += 1;
                    batch.push(hit);
                    if found == 1 { first_hit = Some(started.elapsed().as_millis()); }
                    if found == 1 || Instant::now() >= publish_at {
                        publish(std::mem::take(&mut batch));
                        publish_at = Instant::now() + Duration::from_millis(40);
                    }
                }
                Ok(None) => scanned += 1,
                Err(_) => partial = true,
            }
        }
    }
    if cancel.is_cancelled() { return Err("正文搜索已取消".into()); }
    if !available { return Err("无法从当前 FilesMate 索引取得正文候选。".into()); }
    if !batch.is_empty() { publish(batch); }
    crate::record(serde_json::json!({
        "event": "body_search_finished", "ticket": query.ticket, "candidate_queries": candidate_count,
        "candidate_ms": candidate_time.as_millis(), "first_result_ms": first_hit,
        "elapsed_ms": started.elapsed().as_millis(), "scanned": scanned,
        "cache_hits": budget.cache_hits, "hits": found, "partial": partial,
    }));
    Ok(if partial { fm_settings::localization::format("已检查 {scanned} 份文档 · 有文档未检索，结果可能不完整", &[("scanned", scanned.to_string())]) }
        else { String::new() })
}

struct ScanBudget {
    bytes: u64,
    pdf_pages: usize,
    cache_hits: usize,
}
struct IndexedDirectory {
    path: PathBuf,
    physical: PathBuf,
    handles: Vec<File>,
}

impl IndexedDirectory {
    fn hold(path: &Path) -> io::Result<Self> {
        let handles = hold_directory(path, true).map_err(io::Error::other)?;
        let physical = final_path(handles.last().ok_or_else(|| io::Error::other("Missing directory identity"))?)?;
        Ok(Self { path: path.to_owned(), physical, handles })
    }

    fn open(&self, entry: &Entry, show_hidden: bool) -> io::Result<File> {
        let path = &entry.file.path;
        let Some(name) = path.file_name().filter(|_| path.parent() == Some(self.path.as_path())) else {
            return Err(io::Error::other("Missing filename or directory changed"));
        };
        let (file, info) = plain_with_information(path)?;
        // BY_HANDLE_FILE_INFORMATION returned by the same no-follow handle.
        let words = |high, low| (u64::from(high) << 32) | u64::from(low);
        let id = FileId { volume: u64::from(info.dwVolumeSerialNumber), object: words(info.nFileIndexHigh, info.nFileIndexLow) };
        let modified = words(info.ftLastWriteTime.dwHighDateTime, info.ftLastWriteTime.dwLowDateTime)
            .checked_sub(116_444_736_000_000_000).map(|ticks| ticks / 10_000);
        if id != entry.file.id || words(info.nFileSizeHigh, info.nFileSizeLow) != entry.size || modified != Some(entry.modified_ms)
            || (!show_hidden && info.dwFileAttributes & 2 != 0) || final_path(&file)? != self.physical.join(name)
        {
            return Err(io::Error::other("Indexed document changed"));
        }
        // Recheck attributes even when several documents share the same held directory.
        for (index, handle) in self.handles.iter().enumerate() {
            let metadata = handle.metadata()?;
            let attributes = metadata.file_attributes();
            if !metadata.is_dir() || attributes & 0x400 != 0 || (!show_hidden && index > 0 && attributes & 2 != 0) {
                return Err(io::Error::other("Indexed document directory changed"));
            }
        }
        Ok(file)
    }
}

fn open_indexed(entry:&Entry, show_hidden:bool)->io::Result<(File,IndexedDirectory)> {
    let parent = entry.file.path.parent().ok_or_else(|| io::Error::other("Missing parent"))?;
    let held = IndexedDirectory::hold(parent)?;
    let file = held.open(entry, show_hidden)?;
    Ok((file, held))
}
pub(crate) fn current(entry:&Entry,show_hidden:bool)->bool {
    open_indexed(entry,show_hidden).is_ok()
}

fn indexed_hit(entry:Entry,query:&Query,ext:&'static str,budget:&mut ScanBudget,cancel:&Cancel)
    ->Result<Option<Hit>,io::Error> {
    let (mut f,_directories)=open_indexed(&entry,query.show_hidden)?;
    if entry.size>formats::source_limit(ext) || entry.size>budget.bytes {
        return Err(io::Error::new(io::ErrorKind::FileTooLarge,"Indexed body read limit"));
    }
    budget.bytes-=entry.size;
    let version = cache::Version::verified(&f, &entry, ext);
    let cached = version.as_ref().and_then(cache::get);
    let excerpt = if let Some((text, pages)) = cached {
        let Some(remaining) = budget.pdf_pages.checked_sub(pages) else {
            budget.pdf_pages = budget.pdf_pages.saturating_sub(1);
            return Err(io::Error::other("PDF scan budget"));
        };
        budget.pdf_pages = remaining;
        budget.cache_hits += 1;
        line_hit::summarize(&text, &query.term)
    } else {
        let previous = budget.pdf_pages;
        let text = formats::read(&mut f, &entry.file, ext, cancel, &mut budget.pdf_pages)?;
        if text.chars().any(|c| c.is_control() && !matches!(c, '\t' | '\r' | '\n')) {
            return Err(io::Error::new(io::ErrorKind::InvalidData,"Invalid document text"));
        }
        let excerpt = line_hit::summarize(&text, &query.term);
        if let Some(version) = version {
            cache::store(version, text.into(), previous - budget.pdf_pages);
        }
        excerpt
    };
    Ok(excerpt.map(|hit|Hit {
        file:entry.file.clone(),entry,snippet:hit.text,snippet_matches:hit.ranges,
        additional_lines:hit.additional,following_snippets:hit.following,epoch:query.ticket,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_candidate_uses_the_view_embedded_page_in_order() {
        let mut page = [Some(8), None, Some(3)];
        assert!(take_cached_page(&mut page).is_none());
        assert_eq!(page[0], Some(8));
        page[1] = Some(6);
        assert_eq!(take_cached_page(&mut page), Some(vec![8, 6, 3]));
    }
    #[test]
    fn indexed_body_reads_two_directories_and_matches_body_only() {
        let root=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("own fixture root"));
        let folders=[root.join("content-a"),root.join("content-b")];
        let query=Query{term:"only in body 8980".into(),ticket:42,scope:None,hidden:HashSet::new(),show_hidden:true};
        let mut budget=ScanBudget{bytes:SOURCE_BYTES,pdf_pages:0,cache_hits:0};
        let mut expected=HashSet::new();
        for folder in folders {
            std::fs::create_dir(&folder).unwrap();
            let file=folder.join("neutral.txt");
            std::fs::write(&file,"before\nONLY IN BODY 8980\nother\n").unwrap();
            let handle=plain(&file).unwrap();
            let located=LocatedFile{id:fm_platform_windows::identity(&handle).unwrap(),path:file};
            let mut entry=verified_entry(located,"neutral.txt".into(),&handle.metadata().unwrap());
            drop(handle);
            let hit=indexed_hit(entry.clone(),&query,"txt",&mut budget,&Cancel::default()).unwrap().unwrap();
            assert_eq!(hit.epoch,42);
            assert_eq!(hit.snippet,"ONLY IN BODY 8980");
            assert!(expected.insert(hit.file.id));
            assert!(current(&entry,true));
            let warm = indexed_hit(entry.clone(),&query,"txt",&mut budget,&Cancel::default()).unwrap().unwrap();
            assert_eq!(warm.snippet, hit.snippet);
            entry.file.id.object=entry.file.id.object.wrapping_add(1);
            assert!(!current(&entry,true));
            assert!(indexed_hit(entry,&query,"txt",&mut budget,&Cancel::default()).is_err());
        }
        assert_eq!(expected.len(),2);
        assert_eq!(budget.cache_hits,2);
    }
}
