// The filename index supplies verified candidates from its active sources.
// Read document bodies only for the current query, within the existing extractor limits.
use super::*;
use fm_application::{DirectoryCommand, DirectoryRuntime, SearchScope};
use fm_contracts::{DOCUMENT_CANDIDATE_LIMIT, DirectoryUpdate, Entry, FileId, IndexDirectoryScope, Lane, LoadState,
    MAX_PAGE, SearchSnapshot, Ticket, ViewOptions};
use std::{sync::mpsc::TryRecvError, time::Instant};

const EXTENSIONS: [&str;6]=["txt","md","docx","xlsx","pptx","pdf"];
const RESULTS: usize=50;
const SOURCE_BYTES: u64=64*1024*1024;
const BUDGET: Duration=Duration::from_secs(25);

#[derive(Clone)]
pub(crate) struct Query {
    pub term: String,
    pub ticket: u64,
    pub scope: Option<IndexDirectoryScope>,
    pub hidden: HashSet<FileId>,
    pub show_hidden: bool,
}
pub(crate) struct Answer {
    pub hits: Vec<Hit>,
    pub notice: String,
}

struct CandidateSession {
    runtime: DirectoryRuntime,
    id: u64,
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
    fn collect(&self, query:&Query, filter:&str, generation:u64, deadline:Instant, cancel:&Cancel)
        -> Result<(Vec<Entry>,bool),String> {
        let request=Cancel::default();
        let result=self.collect_active(query,filter,generation,deadline,cancel,&request);
        request.cancel();
        result
    }
    fn collect_active(&self, query:&Query, filter:&str, generation:u64, deadline:Instant,
        cancel:&Cancel, request:&Cancel)->Result<(Vec<Entry>,bool),String> {
        let ticket=Ticket{session:self.id,lane:Lane::Directory,generation};
        let options=ViewOptions{
            query:Some(filter.to_owned()),
            show_hidden:query.show_hidden,
            search:Some(SearchSnapshot::default()),
            document_candidates: true,
            ..Default::default()
        };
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
        let count=view.rows.min(DOCUMENT_CANDIDATE_LIMIT);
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
            entries.extend(rows.into_iter().take(page.len()).filter(|r|r.available
                && !r.entry.is_dir && !r.entry.is_link && !query.hidden.contains(&r.entry.file.id))
                .map(|r|r.entry));
            if short {
                partial = true;
                break;
            }
        }
        Ok((entries,partial))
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

pub(crate) fn names(query: &Query, cancel: &Cancel) -> Result<Vec<Hit>, String> {
    if cancel.is_cancelled() { return Err("文件名搜索已取消".into()); }
    let session = CandidateSession { runtime: DirectoryRuntime::new()?, id: crate::next() };
    let (entries, _) = session.collect(query, &query.term, 1, Instant::now() + BUDGET, cancel)?;
    Ok(entries.into_iter().map(|entry| Hit {
        file: entry.file.clone(), entry, snippet: String::new(), snippet_matches: Vec::new(),
        additional_lines: 0, following_snippets: Vec::new(), epoch: query.ticket,
    }).collect())
}

pub(crate) fn search(query:Query,cancel:&Cancel)->Result<Answer,String> {
    if cancel.is_cancelled(){return Err("正文搜索已取消".into());}
    let session=CandidateSession{runtime:DirectoryRuntime::new()?,id:crate::next()};
    let deadline=Instant::now()+BUDGET;
    let mut result=Answer{hits:Vec::new(),notice:String::new()};
    let mut partial=false;
    let mut scanned=0;
    let mut available=false;
    let mut seen=HashSet::new();
    let mut budget=ScanBudget{bytes:SOURCE_BYTES,pdf_pages:12};
    'scan:for (i,ext) in EXTENSIONS.iter().enumerate() {
        if Instant::now()>=deadline {partial=true;break;}
        let (entries,capped)=match session.collect(&query,&format!("ext:{ext}"),i as u64+1,deadline,cancel) {
            Ok(value)=>value,
            Err(_)=>{partial=true;continue;}
        };
        available=true;
        partial|=capped;
        for entry in entries {
            if cancel.is_cancelled(){return Err("正文搜索已取消".into());}
            if Instant::now()>=deadline || result.hits.len()>=RESULTS {
                partial=true;break 'scan;
            }
            if !seen.insert(entry.file.id){continue;}
            if entry.file.path.extension().and_then(|s|s.to_str())
                .is_none_or(|s|!s.eq_ignore_ascii_case(ext)) {partial=true;continue;}
            if entry.size>budget.bytes {partial=true;continue;}
            match indexed_hit(entry,&query,ext,&mut budget,cancel) {
                Ok(Some(hit))=>{scanned+=1;result.hits.push(hit);}
                Ok(None)=>scanned+=1,
                Err(_)=>partial=true,
            }
        }
    }
    if cancel.is_cancelled(){return Err("正文搜索已取消".into());}
    if !available {return Err("无法从当前 FilesMate 索引取得正文候选。".into());}
    if partial {
        result.notice=format!("已检查 {scanned} 份文档 · 有文档未检索，结果可能不完整");
    }
    Ok(result)
}

struct ScanBudget {
    bytes: u64,
    pdf_pages: usize,
}
fn open_indexed(entry:&Entry, show_hidden:bool)->io::Result<(File,Vec<File>)> {
    let path=&entry.file.path;
    let parent=path.parent().ok_or_else(||io::Error::other("Missing parent"))?;
    let name=path.file_name().ok_or_else(||io::Error::other("Missing filename"))?;
    let held=hold_directory(parent,true).map_err(io::Error::other)?;
    let physical=final_path(held.last().ok_or_else(||io::Error::other("Missing directory identity"))?)?;
    let f=plain(path)?;
    let meta=f.metadata()?;
    if final_path(&f)?!=physical.join(name) || fm_platform_windows::identity(&f)?!=entry.file.id
        || meta.len()!=entry.size || (!show_hidden && meta.file_attributes()&2!=0) {
        return Err(io::Error::other("Indexed document changed"));
    }
    if !show_hidden && held.iter().skip(1).any(|d|
        d.metadata().map_or(true,|m|m.file_attributes()&2!=0)) {
        return Err(io::Error::other("Hidden directory"));
    }
    let modified=meta.modified()?.duration_since(std::time::UNIX_EPOCH)
        .map_err(io::Error::other)?.as_millis() as u64;
    if modified!=entry.modified_ms {return Err(io::Error::other("Indexed document changed"));}
    Ok((f,held))
}
pub(crate) fn current(entry:&Entry,show_hidden:bool)->bool {
    open_indexed(entry,show_hidden).is_ok()
}

fn indexed_hit(entry:Entry,query:&Query,ext:&str,budget:&mut ScanBudget,cancel:&Cancel)
    ->Result<Option<Hit>,io::Error> {
    let (mut f,_directories)=open_indexed(&entry,query.show_hidden)?;
    if entry.size>formats::source_limit(ext) || entry.size>budget.bytes {
        return Err(io::Error::new(io::ErrorKind::FileTooLarge,"Indexed body read limit"));
    }
    budget.bytes-=entry.size;
    let text=formats::read(&mut f,&entry.file,ext,cancel,&mut budget.pdf_pages)?;
    if text.chars().any(|c|c.is_control() && !matches!(c,'\t'|'\r'|'\n')) {
        return Err(io::Error::new(io::ErrorKind::InvalidData,"Invalid document text"));
    }
    Ok(line_hit::summarize(&text,&query.term).map(|hit|Hit {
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
        let mut budget=ScanBudget{bytes:SOURCE_BYTES,pdf_pages:0};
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
            entry.file.id.object=entry.file.id.object.wrapping_add(1);
            assert!(!current(&entry,true));
            assert!(indexed_hit(entry,&query,"txt",&mut budget,&Cancel::default()).is_err());
        }
        assert_eq!(expected.len(),2);
    }
}
