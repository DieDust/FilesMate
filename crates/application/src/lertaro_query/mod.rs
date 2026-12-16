//! Explicit QA-only normal SearchPage route. No source startup/index implementation.
use fm_contracts::*;use fm_index::Command;use fm_directory::service::Command as D;
use std::{collections::{HashMap,HashSet,VecDeque},sync::{Arc,Mutex,OnceLock,atomic::{AtomicU64,Ordering},mpsc::{self,SyncSender}},time::{Instant,Duration}};
use std::path::PathBuf;
mod fanout;mod refresh_policy;mod wire;mod envelope;mod transport;mod backend;mod live_transport;mod live_envelope;
#[cfg(feature = "experimental-native-filename-index")]
mod native;
pub mod broker;
pub use backend::{LiveBinding,activate_live_source,deactivate_live_source,static_serving_for,source_ready_for,source_configured_for};
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Config{pub compound_client:bool,pub endpoint:String,pub server_pid:u32,pub root:LocatedFile}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct QueryEndpoint {
    pub config: Config,
    pub live: Option<LiveBinding>,
    #[cfg(feature = "experimental-native-filename-index")]
    #[serde(default, skip_serializing_if = "is_false")]
    native: bool,
}

#[cfg(feature = "experimental-native-filename-index")]
fn is_false(value: &bool) -> bool { !*value }

impl QueryEndpoint {
    pub fn is_native(&self) -> bool {
        #[cfg(feature = "experimental-native-filename-index")]
        { self.native }
        #[cfg(not(feature = "experimental-native-filename-index"))]
        { false }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct EndpointSet {
    pub owner: u32,
    pub authority: u64,
    pub endpoints: Vec<QueryEndpoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    native_complete: Option<bool>,
}

pub fn serving_endpoints() -> Vec<QueryEndpoint> {
    backend::serving_endpoints()
}

pub fn endpoint_set() -> EndpointSet {
    backend::endpoint_set()
}

/// A directory window can borrow verified query endpoints from the owner
/// process without opening snapshots or attaching to the control channel.
pub fn replace_borrowed_endpoints(endpoints: EndpointSet) -> Result<(), String> {
    let scope = fm_index::read_scope::ReadScope::ordinary();
    backend::replace_borrowed_endpoints(&endpoints, &scope)?;
    #[cfg(feature = "experimental-native-filename-index")]
    if endpoints.native_complete.is_some() || endpoints.endpoints.iter().any(QueryEndpoint::is_native) {
        let _lock = CONFIGURE_LOCK.lock().map_err(|_| "Query initialization lock poisoned")?;
        if let Err(error) = start_native_actor() {
            let _ = clear_borrowed_endpoints();
            return Err(error);
        }
        wake_native_actor();
        return Ok(());
    }
    if let Some(first) = endpoints.endpoints.into_iter().next()
        && let Err(error) = configure_scoped(first.config, scope.clone(), None, true)
    {
        let _ = clear_borrowed_endpoints();
        return Err(error);
    }
    Ok(())
}
pub fn clear_borrowed_endpoints() -> Result<(), String> {
    let scope = fm_index::read_scope::ReadScope::ordinary();
    let waiting_native = CLIENT.get().is_some_and(|client| client.native).then_some(false);
    backend::replace_borrowed_endpoints(&EndpointSet { owner: 0, authority: 0, endpoints: vec![], native_complete: waiting_native }, &scope)
}

/// Admit early manager queries while the launcher's first source list is in flight.
#[cfg(feature = "experimental-native-filename-index")]
pub fn configure_native_borrower() -> Result<(), String> {
    replace_borrowed_endpoints(EndpointSet { owner: 0, authority: 0, endpoints: vec![], native_complete: Some(false) })
}

pub fn borrow_directory_scope(directory: IndexDirectoryScope) -> Result<IndexDirectoryScope, String> {
    backend::borrow_directory_scope(directory)
}

pub fn release_native_readers_on(volumes: &[PathBuf]) -> Result<(), String> {
    #[cfg(feature = "experimental-native-filename-index")]
    return backend::release_native_readers_on(volumes);
    #[cfg(not(feature = "experimental-native-filename-index"))]
    {
        let _ = volumes;
        Ok(())
    }
}

#[cfg(feature = "experimental-native-filename-index")]
pub fn configure_native_snapshot(storage: &std::path::Path, quick_limit: u32) -> Result<(), String> {
    publish_native_snapshots(&[storage.to_owned()], quick_limit)?;
    set_native_coverage_complete(true);
    Ok(())
}
/// Replace the launcher's ready native sources, including an empty set during first scan.
#[cfg(feature = "experimental-native-filename-index")]
pub fn publish_native_snapshots(paths: &[PathBuf], quick_limit: u32) -> Result<(), String> {
    publish_native_sources(paths, quick_limit, None)
}

#[cfg(feature = "experimental-native-filename-index")]
pub fn publish_native_sources(
    paths: &[PathBuf], quick_limit: u32,
    live: Option<&fm_index::native_filename_index::LiveIndex>,
) -> Result<(), String> {
    let _lock = CONFIGURE_LOCK.lock().map_err(|_| "Query initialization lock poisoned")?;
    let changed = backend::publish_native(paths, quick_limit, live)?;
    start_native_actor()?;
    if changed { wake_native_actor(); }
    Ok(())
}

#[cfg(feature = "experimental-native-filename-index")]
pub fn set_native_coverage_complete(complete: bool) {
    if backend::set_native_coverage_complete(complete) { wake_native_actor(); }
}

#[cfg(feature = "experimental-native-filename-index")]
fn start_native_actor() -> Result<(), String> {
    if let Some(client) = CLIENT.get() {
        if !client.native || client.stop.is_cancelled() {
            return Err("Current session does not serve the native index".into());
        }
        return Ok(());
    }
    spawn_query_actor(native_dispatch_config(), fm_index::read_scope::ReadScope::ordinary(), None, true, Cancel::default())
}

#[cfg(feature = "experimental-native-filename-index")]
fn native_dispatch_config() -> Config {
    // Native dispatch is catalog-wide, including while the first drives open.
    Config { compound_client: false, endpoint: String::new(), server_pid: std::process::id(),
        root: LocatedFile { path: PathBuf::new(), id: FileId { volume: 0, object: 0 } } }
}

#[cfg(feature = "experimental-native-filename-index")]
pub fn native_document_epoch() -> Option<u64> {
    backend::native_limit().map(|_| backend::epoch())
}

#[cfg(feature = "experimental-native-filename-index")]
pub fn release_idle_native_readers() -> usize {
    backend::release_idle_native_readers(Instant::now())
}

#[cfg(feature = "experimental-native-filename-index")]
pub fn release_native_readers_now(drop_connections: bool) -> usize {
    backend::release_native_readers_now(drop_connections)
}

/// Exact native scope identity; shared by the local launcher and its broker clients.
#[cfg(feature = "experimental-native-filename-index")]
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NativeDocumentStamp {
    owner: u32,
    created: u64,
    authority: u64,
    complete: bool,
    sources: Vec<(LocatedFile, u64)>,
    directory: Option<LocatedFile>,
}

#[cfg(feature = "experimental-native-filename-index")]
impl NativeDocumentStamp {
    pub fn admits(&self, file: &LocatedFile) -> bool {
        use std::path::Component;
        file.path.is_absolute()
            && !file.path.components().any(|component| matches!(component, Component::ParentDir))
            && self.sources.iter().any(|(root, _)| file.id.volume == root.id.volume
                && file.path != root.path && file.path.starts_with(&root.path))
            && self.directory.as_ref().is_none_or(|root| file.id.volume == root.id.volume
                && file.path != root.path && file.path.starts_with(&root.path))
    }
}

#[cfg(all(test, feature = "experimental-native-filename-index"))]
mod document_scope_stamp_tests {
    use super::*;

    #[test]
    fn warm_scope_accepts_only_descendants_with_the_current_source_identity() {
        let file = |volume, object, path: &str| LocatedFile {
            id: FileId { volume, object }, path: PathBuf::from(path),
        };
        let directory = file(17, 9, r"C:\work\project");
        let stamp = NativeDocumentStamp {
            owner: 5, created: 7, authority: 2, complete: true,
            sources: vec![(file(17, 2, r"C:\work"), 12)], directory: Some(directory.clone()),
        };
        assert!(stamp.admits(&file(17, 10, r"C:\work\project\日本.md")));
        assert!(!stamp.admits(&directory));
        assert!(!stamp.admits(&file(18, 10, r"C:\work\project\unrelated.md")));
        assert!(!stamp.admits(&file(17, 10, r"C:\work\project-two\unrelated.md")));
        assert!(!stamp.admits(&file(17, 10, r"C:\work\project\..\outside.md")));
    }
}

#[cfg(feature = "experimental-native-filename-index")]
pub fn native_document_stamp(scope: Option<&IndexDirectoryScope>, cancel: &Cancel)
    -> Result<NativeDocumentStamp, String>
{
    backend::document_stamp(scope, cancel)
}

/// A one-shot document candidate read. Reuse the ordinary query, scope and
/// authority checks without creating an interactive panel or paging its rows.
#[cfg(feature = "experimental-native-filename-index")]
pub fn native_document_candidates(
    options: &ViewOptions, cancel: &Cancel,
) -> Option<Result<(Vec<Entry>, bool), String>> {
    if backend::native_limit().is_none() {
        return None;
    }
    Some((|| {
        if cancel.is_cancelled() || CLIENT.get().is_none_or(|client| client.stop.is_cancelled()) {
            return Err("搜索已取消".into());
        }
        if backend::native_pending() {
            return Ok((Vec::new(), true));
        }
        let (_, rows, matched) = query_rows(&native_dispatch_config(), &fm_index::read_scope::ReadScope::ordinary(),
            None, fm_index::Scope::Global, options, cancel, backend::QueryIntent::Initial)?;
        let partial = matched != Some(rows.len()) || !backend::native_coverage_complete();
        Ok((rows.into_iter().map(|row| row.entry).collect(), partial))
    })())
}

#[cfg(feature = "experimental-native-filename-index")]
fn wake_native_actor() {
    if let Some(client) = CLIENT.get() { let _ = client.tx.try_send(Work::NativeChanged); }
}

enum Work{Command(Command),Ancestor{ticket:Ticket,qg:u64,revision:u64,file:LocatedFile,levels_up:usize,reply:SyncSender<Result<IndexDirectoryScope,String>>},Stop(SyncSender<()>),NativeChanged,
    #[cfg(feature = "experimental-native-filename-index")]
    QueryReady,
    PresentationChanged,
}
struct Client{allow_multiple:bool,native:bool,tx:SyncSender<Work>,sessions:Mutex<HashMap<u64, Presentation>>,stop:Cancel}
static SOURCE_HEALTHY:std::sync::atomic::AtomicBool=std::sync::atomic::AtomicBool::new(false);
pub fn source_ready()->bool{SOURCE_HEALTHY.load(Ordering::Acquire)}
static CLIENT:OnceLock<Client>=OnceLock::new();static REVISIONS:AtomicU64=AtomicU64::new(1);
/// Explicit application source binding. Caller owns/verified the companion lifetime.
/// Does not register sources, scan, open legacy stores or elevate the main process.
pub fn configure_explicit_source(c:Config,scope:fm_index::read_scope::ReadScope)->Result<(),String>{
 validate_static_root(&c,&scope)?;configure_scoped(c,scope,None,true)
}
/// The caller owns and verified both process lifetimes and the immutable commit.
/// This path attaches only within the current ordinary multi-source session.
pub fn configure_after_verified_stop(c:Config,stopped:&LiveBinding)->Result<(),String>{
 configure_after_verified_stop_with_commit(c,stopped,||Ok(()))
}
/// The synchronous callback is the *single* prepared atomic local pointer rename.
/// It must not re-enter query state, wait for IPC, perform further validation,
/// or return Err after the rename has taken effect. No user code runs after it.
pub fn configure_after_verified_stop_with_commit(c:Config,stopped:&LiveBinding,commit:impl FnOnce()->Result<(),String>)->Result<(),String>{
 let client=CLIENT.get().filter(|client|client.allow_multiple&&!client.stop.is_cancelled()).ok_or("No active ordinary multi-source query session")?;
 validate_static_root(&c,&fm_index::read_scope::ReadScope::ordinary())?;
 backend::configure_stopped(c,stopped,&client.stop,commit)
}
fn validate_static_root(c:&Config,scope:&fm_index::read_scope::ReadScope)->Result<(),String>{
 let suffix=c.endpoint.strip_prefix("FilesMate-Lertaro-");
 let suffix=suffix.ok_or("Explicit source endpoint required")?;
 if suffix.len()!=32||!suffix.bytes().all(|b|b.is_ascii_hexdigit())||c.server_pid==0{return Err("Source endpoint identity invalid".into())}
 let entry=scope.inspect(&c.root.path).map_err(|_|"Source not visible to ordinary user")?;
 if !entry.is_dir||entry.file!=c.root{return Err("Source identity changed".into())}
 Ok(())
}
static CONFIGURE_LOCK:Mutex<()>=Mutex::new(());
pub(super)fn multiple_sources_allowed()->bool{CLIENT.get().is_none_or(|c|c.allow_multiple)}
fn configure_scoped(c: Config, scope: fm_index::read_scope::ReadScope, expected: Option<LocatedFile>, allow_multiple: bool) -> Result<(), String> {
    let _lock = CONFIGURE_LOCK.lock().map_err(|_| "Query initialization lock poisoned")?;
    if let Some(client) = CLIENT.get() {
        if !client.allow_multiple || !allow_multiple || client.stop.is_cancelled() {
            return Err("This query session does not admit additional sources".into());
        }
        return backend::ensure_configured(&c, &client.stop);
    }
    let stop = Cancel::default();
    backend::ensure_configured(&c, &stop)?;
    spawn_query_actor(c, scope, expected, allow_multiple, stop)
}

fn spawn_query_actor(c: Config, scope: fm_index::read_scope::ReadScope, expected: Option<LocatedFile>,
                     allow_multiple: bool, stop: Cancel) -> Result<(), String> {
    let (tx, rx) = mpsc::sync_channel(32);
    let native = c.endpoint.is_empty();
    let client = Client { allow_multiple, native, tx, sessions: Mutex::new(HashMap::new()), stop: stop.clone() };
    let thread_name = if native { "fm-native-filename-query" } else { "fm-lertaro-query" };
    std::thread::Builder::new().name(thread_name.into()).spawn(move || {
        let mut panels = HashMap::<u64, Panel>::new();
        let mut last = Instant::now();
        let clock = Instant::now();
        loop {
            // A hidden/closed native view has no revision work. Requests still
            // wake this worker immediately and reuse the existing SQLite handle.
            let native_idle = native && panels.values().all(|panel| panel.cancel.is_cancelled());
            let message = if native_idle {
                rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected)
            } else {
                // Completed hidden searches have no frames to service. Commands, new
                // revisions and worker completions still wake the actor immediately.
                let idle = panels.values().all(|p| p.cancel.is_cancelled()
                    || (p.pending.is_empty() && p.options.full_filename_results && p.full.parked()));
                rx.recv_timeout(if idle { Duration::from_millis(500) } else { Duration::from_millis(25) })
            };
             let source_changed = matches!(&message, Ok(Work::NativeChanged | Work::PresentationChanged));
             match message {
                Ok(Work::Ancestor { ticket, qg, revision, file, levels_up, reply }) => {
                    let _ = reply.try_send(ancestor_for(&scope, &panels, ticket, qg, revision, &file, levels_up));
                }
                Ok(Work::Command(command)) => handle(&c, &scope, expected.as_ref(), &mut panels, command),
                #[cfg(feature = "experimental-native-filename-index")]
                Ok(Work::QueryReady) => {} // The regular poll below consumes the result.
                Ok(Work::PresentationChanged) => {} // Coalesced by ticket. Read the latest state below.
                 Ok(Work::NativeChanged) => {
                     let epoch = backend::epoch();
                     for panel in panels.values_mut().filter(|panel| panel.authority_epoch == epoch && !panel.cancel.is_cancelled()) {
                         #[cfg(feature="experimental-native-filename-index")]
                         if panel.full.reordering() { continue; }
                         if panel.options.full_filename_results && background(panel.ticket) {
                             panel.full.deferred_view = true;
                             continue;
                         }
                         panel.emit(DirectoryUpdate::View(panel.view()));
                     }
                 }
                Ok(Work::Stop(reply)) => {
                    for panel in panels.values() { panel.cancel.cancel(); }
                    let _ = reply.try_send(());
                    break;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            for panel in panels.values_mut() {
                #[cfg(feature="experimental-native-filename-index")]
                if panel.options.full_filename_results { full_search::poll(panel); }
                if panel.failed || panel.authority_epoch == backend::epoch() { panel.flush(); }
            }
             if source_changed || last.elapsed() >= Duration::from_millis(500) {
                last = Instant::now();
                if (native || broker::enabled()) && panels.values().all(|panel| panel.cancel.is_cancelled()) {
                    continue;
                }
                let revision = backend::status(&c, &stop);
                SOURCE_HEALTHY.store(revision.is_ok(), Ordering::Release);
                for panel in panels.values_mut().filter(|panel| !panel.cancel.is_cancelled()) {
                    refresh_panel(&c, &scope, expected.as_ref(), panel, &revision, clock.elapsed().as_millis() as u64);
                }
            }
        }
    }).map_err(|error| {
        SOURCE_HEALTHY.store(false, Ordering::Release);
        error.to_string()
    })?;
    CLIENT.set(client).map_err(|_| "搜索查询通道已配置")?;
     SOURCE_HEALTHY.store(!native || !backend::serving_endpoints().is_empty(), Ordering::Release);
    Ok(())
}
pub fn shutdown()->Result<(),String>{backend::shutdown();SOURCE_HEALTHY.store(false,Ordering::Release);if let Some(c)=CLIENT.get(){c.stop.cancel();let(tx,rx)=mpsc::sync_channel(1);c.tx.try_send(Work::Stop(tx)).map_err(|e|e.to_string())?;rx.recv_timeout(Duration::from_secs(10)).map_err(|e|e.to_string())?;}Ok(())}
pub(super) fn capture_ancestor(
    ticket: Ticket, qg: u64, revision: u64, file: LocatedFile, levels_up: usize,
) -> Result<IndexDirectoryScope, String> {
    let client = CLIENT.get().ok_or("没有可用索引")?;
    let (reply, result) = mpsc::sync_channel(1);
    client.tx.try_send(Work::Ancestor { ticket, qg, revision, file, levels_up, reply })
        .map_err(|_| "索引繁忙，未改变范围")?;
    result.recv_timeout(Duration::from_secs(5)).map_err(|_| "范围核验未完成，请重试")?
}
fn ancestor_for(
    scope: &fm_index::read_scope::ReadScope, panels: &HashMap<u64, Panel>, ticket: Ticket,
    qg: u64, revision: u64, file: &LocatedFile, levels_up: usize,
) -> Result<IndexDirectoryScope, String> {
    let panel = panels.get(&ticket.session).filter(|panel| panel.ticket == ticket && panel.qg == qg
        && panel.revision == revision && !panel.stale && !panel.failed
        && !panel.cancel.is_cancelled() && panel.authority_epoch == backend::epoch())
        .ok_or("结果已变化，请重新选择")?;
    let is_dir = panel.rows.file_kind(file, panel.cache_start()).ok_or("目标不是当前索引文件结果")?;
    let entry = scope.inspect(&file.path).map_err(|error| error.to_string())?;
    if entry.file != *file || entry.is_dir != is_dir || entry.is_link {
        return Err("文件已移动或替换".into());
    }
    let ancestor = file.path.ancestors().skip(1).nth(levels_up).filter(|path| path.is_absolute())
        .ok_or("没有上级目录")?;
    let directory = scope.inspect(ancestor).map_err(|error| error.to_string())?;
    if !directory.is_dir || directory.is_link {
        return Err("此父目录不能用于索引范围".into());
    }
    backend::bind_directory(panel.authority_epoch, panel.host_revision, directory.file, &panel.cancel)
}
// The app data root is already excluded from every local filename index.
// Large result sorts must not invalidate the same index that triggered them.
static SEARCH_SCRATCH: OnceLock<PathBuf> = OnceLock::new();

pub fn set_search_scratch_directory(data: &std::path::Path) {
    let _ = SEARCH_SCRATCH.set(data.to_owned());
}

pub fn configured()->bool{CLIENT.get().is_some()}
pub fn can_reorder_full_filename_results() -> bool {
    backend::native_limit().is_some() && !broker::enabled()
}
struct Presentation {
    ticket: Ticket,
    background: bool,
}

impl Presentation {
    fn update(&mut self, ticket: Ticket, foreground: bool) -> bool {
        if self.ticket != ticket || self.background == !foreground { return false; }
        self.background = !foreground;
        true
    }
}

/// Scope visibility to the admitted search generation. A delayed callback from
/// a former tab or window cannot pause a replacement query. The queue is only
/// a wake-up hint; a full queue never loses the latest presentation state.
pub fn present_search(ticket: Ticket, foreground: bool) {
    let Some(client) = CLIENT.get().filter(|c| c.native) else { return; };
    let Ok(mut sessions) = client.sessions.lock() else { return; };
    if sessions.get_mut(&ticket.session).is_some_and(|s| s.update(ticket, foreground)) {
        let _ = client.tx.try_send(Work::PresentationChanged);
    }
}

fn background(ticket: Ticket) -> bool {
    CLIENT.get().and_then(|client| client.sessions.lock().ok()).is_some_and(|sessions| {
        sessions.get(&ticket.session).is_some_and(|s| s.ticket == ticket && s.background)
    })
}

pub(crate) fn route(command: Command) -> Result<Option<Command>, String> {
    let Some(c) = CLIENT.get() else { return Ok(Some(command)); };
    let mut sessions = c.sessions.lock().map_err(|e| e.to_string())?;
    let (dispatch, add, remove) = match &command {
        Command::Search { ticket, .. } => (true, Some(*ticket), None),
        Command::Directory(D::Close(id)) => (sessions.contains_key(id), None, Some(*id)),
        Command::Directory(d) => (ticket(d).is_some_and(|t| sessions.contains_key(&t.session)), None, None),
        _ => (false, None, None),
    };
    if !dispatch { return Ok(Some(command)); }
    c.tx.try_send(Work::Command(command)).map_err(|e| format!("搜索后台忙：{e}"))?;
    if let Some(ticket) = add {
        sessions.insert(ticket.session, Presentation { ticket, background: false });
    }
    if let Some(id) = remove { sessions.remove(&id); }
    Ok(None)
}

fn ticket(d:&D)->Option<Ticket>{match d{D::AlphabetJump{ticket,..}|D::SelectVisibleRow{ticket,..}|D::ToggleVisibleRow{ticket,..}|D::Page{ticket,..}|D::Select{ticket,..}|D::Anchor{ticket,..}|D::Capture{ticket,..}|D::CaptureSelection{ticket,..}|D::Details{ticket,..}|D::Options{ticket,..}|D::Refresh{ticket,..}|D::CaptureMemory{ticket,..}|D::RestoreMemory{ticket,..}|D::RestoreSelectionMemory{ticket,..}|D::CaptureOpenDirectory{ticket,..}=>Some(*ticket),_=>None}}
struct Panel{authority_epoch:u64,ticket:Ticket,qg:u64,revision:u64,host_revision:u64,matched:Option<usize>,cancel:Cancel,reply:SyncSender<DirectoryUpdate>,rows:Rows,selected:HashSet<RowId>,primary:Option<RowId>,selection_revision:u64,failed:bool,options:ViewOptions,offset:usize,viewport_top:Option<usize>,pending:VecDeque<DirectoryUpdate>,stale:bool,refresh:Option<refresh_policy::Refresh>,source_transition:Option<fanout::Reissue>,
 #[cfg(feature = "experimental-native-filename-index")]
 full: full_search::State,
}
impl Panel{
 fn observe_viewport(&mut self, index: usize, row: Option<RowId>) {
     // Explicit result-page offsets are separate from the scroll position in a result page.
     if self.offset == 0 && self.rows.at(index).is_some_and(|entry| row.is_none_or(|id| id == entry.id)) {
         self.viewport_top = Some(index);
     }
 }
 fn viewport_anchor(&self) -> usize {
     self.viewport_top.map_or(self.offset, |top| top.min(self.rows.len().saturating_sub(1)))
 }
 fn cache_start(&self) -> usize {
     if self.viewport_top.is_none() { return self.offset; }
     let aligned = self.viewport_anchor() / DIRECTORY_PAGE * DIRECTORY_PAGE;
     aligned.max(self.offset)
 }
 fn select_result_indices(
     &mut self, revision: u64, expected_selection_revision: u64, indices: &[usize],
     mode: SelectionMode, primary: Option<RowId>,
 ) -> Result<(), &'static str> {
     const PROJECTION_CHANGED: &str = "selection projection changed; retry with current rows";
     if self.failed || self.stale || self.revision != revision || indices.len() > DIRECTORY_MARQUEE_LIMIT {
         return Err(PROJECTION_CHANGED);
     }
     if self.selection_revision != expected_selection_revision {
         return Err("rectangle selection changed before release");
     }
     // The projection revision fixes index-to-row identity for this query.
     // Validate the complete input before changing any selected rows.
     let rows = indices.iter().map(|&index| {
         self.rows.at(index).filter(|row| index >= self.offset && row.available)
             .map(|row| row.id).ok_or(PROJECTION_CHANGED)
     }).collect::<Result<HashSet<_>, _>>()?;
     match mode {
         SelectionMode::Replace => self.selected = rows,
         SelectionMode::Add => self.selected.extend(rows),
         SelectionMode::Toggle => {
             for row in rows {
                 if !self.selected.remove(&row) {
                     self.selected.insert(row);
                 }
             }
         }
     }
     self.primary = primary.filter(|id| self.selected.contains(id));
     self.selection_revision += 1;
     self.publish();
     Ok(())
 }
 fn view(&self) -> ViewSummary {
     let primary = self.primary.and_then(|id| self.rows.find(id));
     let start = self.cache_start();
     let cached_rows = self.rows.page(start, MAX_PAGE).unwrap_or_default().into_iter().enumerate()
         .map(|(index, mut row)| {
             row.selected = self.selected.contains(&row.id);
             row.available &= !self.stale;
             (start + index, row)
         }).collect();
     ViewSummary {
         cache_epoch: 0, selection_revision: self.selection_revision, memory_revision: 0,
         cached_rows, metadata: Default::default(), selection_size: SelectionSize::unknown(self.selected.len()),
         ticket: self.ticket, revision: self.revision, query_generation: self.qg,
         root: RowId(0), root_file: None,
         rows: self.rows.len().saturating_sub(self.offset), total: self.rows.len(),
         selected: self.selected.len(), state: self.load_state(), issues: 0, unknown: 0,
         anchor_index: self.viewport_anchor(), preview_changed: false,
         primary_index: primary.as_ref().map(|(index, _)| *index),
         primary: primary.map(|(_, row)| (row.id, row.entry)),
     }
 }
 fn load_state(&self) -> LoadState {
     if self.failed { return LoadState::Failed("搜索结果已失效，请重新搜索".into()); }
     if self.stale { return LoadState::Partial("索引已更新，正在合并结果".into()); }
     if backend::native_limit().is_some() {
         if self.host_revision == 0 { return LoadState::Loading; }
         if !backend::native_coverage_complete() {
             return LoadState::Partial("部分磁盘的索引尚不可用".into());
         }
         let Some(matched) = self.matched else {
             return LoadState::Partial("当前查询范围较广，已显示时间预算内找到的结果".into());
         };
         if matched > self.rows.len() {
             return LoadState::Partial(format!("已加载 {} / {} 条匹配", self.rows.len(), matched));
         }
         return if self.rows.is_empty() { LoadState::Empty } else { LoadState::Complete };
     }
     LoadState::Partial(batch_notice(self.rows.len()))
 }
 fn flush(&mut self){if !self.failed&&self.authority_epoch!=backend::epoch(){self.fail("来源已切换，旧队列已撤销");return}while let Some(v)=self.pending.pop_front(){match self.reply.try_send(v){Ok(())=>{},Err(mpsc::TrySendError::Full(v))=>{self.pending.push_front(v);break},Err(mpsc::TrySendError::Disconnected(_))=>{self.cancel.cancel();self.pending.clear();break}}}}
 fn emit(&mut self,v:DirectoryUpdate){let before_failed=self.failed;let before_revision=self.revision;self.flush();if (!before_failed&&self.failed)||before_revision!=self.revision{return}if self.pending.len()<64{self.pending.push_back(v);self.flush();}else{self.fail("搜索界面消息拥堵，请重新搜索");}}
 // Reuse a row identity only for the same verified file at the same path.
 // A same-source refresh may change its position without changing the selection.
 fn replace_refreshed_rows(&mut self, mut rows: Rows) {
     let old_ids: HashMap<_, _> = self.rows.inline.iter()
         .map(|row| ((row.entry.file.id, row.entry.file.path.as_path()), row.id))
         .collect();
     let mut last_id = self.rows.inline.iter().map(|row| row.id.0).max().unwrap_or(0);
     let mut selected = HashSet::new();
     for row in &mut rows.inline {
         let file = &row.entry.file;
         row.id = if let Some(&id) = old_ids.get(&(file.id, file.path.as_path())) {
             if self.selected.contains(&id) { selected.insert(id); }
             id
         } else {
             last_id += 1;
             RowId(last_id)
         };
     }
     if selected != self.selected {
         self.primary = self.primary.filter(|id| selected.contains(id));
         self.selected = selected;
         self.selection_revision += 1;
     }
     self.rows = rows;
     self.offset = self.offset.min(self.rows.len().saturating_sub(1) / MAX_PAGE * MAX_PAGE);
 }
 fn publish(&mut self){if !self.failed&&self.authority_epoch!=backend::epoch(){self.fail("来源已切换");return}self.emit(DirectoryUpdate::View(self.view()));self.page(self.cache_start());}
 fn page(&mut self, start: usize) {
     if self.authority_epoch != backend::epoch() || start > self.rows.len() { return; }
     let mut rows = match self.rows.page(start, MAX_PAGE) {
         Ok(rows) => rows,
         Err(error) => { self.fail(&error); return; }
     };
     for row in &mut rows {
         row.selected = self.selected.contains(&row.id);
         row.available &= !self.stale;
     }
     self.emit(DirectoryUpdate::Page { ticket: self.ticket, revision: self.revision,
         query_generation: self.qg, start, rows });
 }
 fn fail(&mut self,s:&str){if self.failed{return}self.failed=true;self.pending.clear();self.rows.clear();self.selected.clear();self.primary=None;self.revision=REVISIONS.fetch_add(1,Ordering::Relaxed);self.emit(DirectoryUpdate::View(self.view()));self.emit(DirectoryUpdate::Error{ticket:self.ticket,message:s.into()});}
}
mod filename_grammar;
mod search_rows;
use search_rows::Rows;
#[cfg(feature = "experimental-native-filename-index")]
mod full_search;
fn batch_notice(rows: usize) -> String {
    #[cfg(feature = "experimental-native-filename-index")]
    if backend::native_limit().is_some() {
        return format!("Rust 文件名索引 · 已加载 {rows} 条结果");
    }
    format!("{}; Lertaro 有限结果：已加载 {rows} 条，全部匹配数量未知；仅已加载结果按名称字典序排列，非全库排序", backend::coverage_label())
}

fn validate(scope: fm_index::Scope, options: &ViewOptions) -> Result<wire::Query, String> {
    if scope != fm_index::Scope::Global {
        return Err("此受控查询桥暂未验证目录范围，请勿静默改为全局搜索".into());
    }
    let search = options.search.as_ref().ok_or("请选择明确的有限结果名称排序搜索")?;
    search.validate()?;
    let text = options.query.clone().unwrap_or_default();
    #[cfg(feature = "experimental-native-filename-index")]
    if let Some(limit) = backend::native_limit() {
        let limit = if options.document_candidates {
            fm_contracts::DOCUMENT_CANDIDATE_LIMIT as u32
        } else {
            limit
        };
        let mut query = wire::Query::filename(text, limit, options.index_directory.clone());
        let mut options = options.clone();
        // Filename and scope are carried as separate typed fields in Query.
        options.query = None;
        options.index_directory = None;
        query.document_candidates = options.document_candidates;
        query.native_options = Some(options);
        return Ok(query);
    }
    if search.sort != "name" || search.descending || options.query_case || options.query_path || options.query_regex
        || !options.filter.is_empty() || !search.conditions.folder.is_empty() || !search.conditions.extensions.is_empty()
        || !search.conditions.size.is_empty() || !search.conditions.modified.is_empty()
        || search.category.builtin.as_deref() != Some("All") || !search.hidden.is_empty() || !search.include_executables
        || search.ranking.secondary_sort.is_some() || search.ranking.secondary_descending || !search.category.extensions.is_empty()
    {
        return Err("此查询范围、过滤或排序尚未接入Lertaro；未忽略条件，也未回落旧索引".into());
    }
    filename_grammar::check(&text)?;
    Ok(wire::Query::filename(text.replace('\t', " "), 1000, options.index_directory.clone()))
}
fn handle(c:&Config,scope:&fm_index::read_scope::ReadScope,expected:Option<&LocatedFile>,panels:&mut HashMap<u64,Panel>,command:Command){match command{
 Command::Search{ticket,scope:query_scope,options,query_generation,cancel,reply,..}=>{
  if cancel.is_cancelled(){return}
  let previous=panels.remove(&ticket.session);if let Some(old)=&previous{old.cancel.cancel();}
  if options.query_offset>0{
   let result=(||{validate(query_scope,&options)?;let old=previous.ok_or("结果快照已失效，请从第一页重新搜索")?;let mut a=old.options.clone();let mut b=options.clone();a.query_offset=0;b.query_offset=0;if old.authority_epoch!=backend::epoch()||old.failed||old.stale||a!=b||options.query_offset%MAX_PAGE!=0||options.query_offset>=old.rows.len(){return Err("结果页与原查询不匹配".into())}if backend::native_limit().is_some(){backend::verify_display_batch(c,old.host_revision,&cancel)?;}else if backend::status(c,&cancel)?!=old.host_revision{return Err("索引已更新，请重新搜索；未混合新旧页面".into())}Ok(Panel{authority_epoch:old.authority_epoch,ticket,qg:query_generation,revision:REVISIONS.fetch_add(1,Ordering::Relaxed),host_revision:old.host_revision,matched:old.matched,cancel:cancel.clone(),reply:reply.clone(),rows:old.rows,selected:HashSet::new(),primary:None,selection_revision:0,failed:false,offset:options.query_offset,options:options.clone(),viewport_top:None,pending:VecDeque::new(),stale:false,refresh:None,source_transition:None,
 #[cfg(feature = "experimental-native-filename-index")]
 full: Default::default(),
 })})();
   match result{Ok(mut p)if !cancel.is_cancelled()=>{p.publish();panels.insert(ticket.session,p);},Ok(_)=>{},Err(message)=>{let _=reply.try_send(DirectoryUpdate::Error{ticket,message});}}return;
  }
  let authority_epoch=backend::epoch();
  let complete_filename_query = options.full_filename_results && backend::native_limit().is_some()
      && !broker::enabled() && !options.document_candidates;
  let result = if backend::native_pending() || complete_filename_query {
      validate(query_scope, &options).map(|_| (0, Vec::new(), None))
  } else {
      query_rows(c,scope,expected,query_scope,&options,&cancel,backend::QueryIntent::Initial)
          .and_then(|v| if authority_epoch==backend::epoch(){Ok(v)}else{Err("搜索来源已切换".into())})
  };
  if cancel.is_cancelled(){return}match result{Ok((host_revision,rows,matched))=>{let mut p=Panel{authority_epoch,ticket,qg:query_generation,revision:REVISIONS.fetch_add(1,Ordering::Relaxed),host_revision,matched,cancel,reply,rows:rows.into(),selected:HashSet::new(),primary:None,selection_revision:0,failed:false,options:options.clone(),offset:0,viewport_top:None,pending:VecDeque::new(),stale:false,refresh:None,source_transition:None,
 #[cfg(feature = "experimental-native-filename-index")]
 full: Default::default(),
 };
 #[cfg(feature = "experimental-native-filename-index")]
 if complete_filename_query && let Some(previous) = previous {
     full_search::reuse_for_sort(&mut p, previous);
 }
 #[cfg(feature = "experimental-native-filename-index")]
 let reordering = p.full.reordering();
 #[cfg(not(feature = "experimental-native-filename-index"))]
 let reordering = false;
 if !reordering { p.publish(); }
 // A newly submitted full search must not wait for the periodic 500 ms
 // revision check. Check only this panel, using the same source, revision,
 // cancellation and worker limits as the regular refresh. Pending sources
 // still wake on publication, and reused/reordered rows need no new scan.
 #[cfg(feature = "experimental-native-filename-index")]
 if complete_filename_query && !reordering && p.host_revision == 0
     && !p.failed && !p.cancel.is_cancelled() && !backend::native_pending()
 {
     let revision = backend::status(c, &p.cancel);
     full_search::refresh(&mut p, &revision);
 }
 panels.insert(ticket.session,p);},Err(message)=>{let _=reply.try_send(DirectoryUpdate::Error{ticket,message});}}
 },Command::Directory(D::Close(id))=>{if let Some(p)=panels.remove(&id){p.cancel.cancel();}},Command::Directory(d)=>{
  let Some(t)=ticket(&d)else{return};let Some(p)=panels.get_mut(&t.session).filter(|p|p.ticket==t)else{reject_old_action(d,t);return};if p.cancel.is_cancelled(){reject_old_action(d,t);return}
  if p.authority_epoch!=backend::epoch(){
   #[cfg(feature = "experimental-native-filename-index")]
   let retaining = p.options.full_filename_results && backend::native_addition_since(p.authority_epoch);
   #[cfg(not(feature = "experimental-native-filename-index"))]
   let retaining = false;
   if !retaining { p.fail("搜索来源已切换，旧结果不可操作，请重新搜索"); }
   reject_old_action(d,t);return
  }
  match d{
   D::AlphabetJump { revision, query_generation, reply, .. } => {
       let reading_current = p.revision == revision && p.qg == query_generation && !p.failed && !p.stale
           && p.offset == 0 && p.options.search.as_ref().is_some_and(|sort| sort.sort == "name");
       let result = if reading_current { Ok(p.rows.alphabet_sections()) }
           else { Err("搜索结果已变化，请重新选择字母".into()) };
       let _ = reply.try_send(result);
   }
   D::Page{revision,start,..}if revision==p.revision&&!p.failed&&!p.stale=>p.page(start),
   D::Select {
       revision, selection: SelectionCommand::Indices { indices, mode, expected_selection_revision },
       primary, ..
   } => {
       if let Err(message) = p.select_result_indices(revision, expected_selection_revision, &indices, mode, primary) {
           p.emit(DirectoryUpdate::Rejected {
               ticket: t, revision: p.revision, query_generation: p.qg, message: message.into(),
           });
       }
   },
   D::Select{revision,selection,primary,..}if revision==p.revision&&!p.failed&&!p.stale=>{match selection{SelectionCommand::One{row,toggle}=>{if p.rows.find(row).is_some(){if !toggle{p.selected.clear();}if toggle&&!p.selected.insert(row){p.selected.remove(&row);}else{p.selected.insert(row);}}},SelectionCommand::Index{index,toggle}=>{if let Some(r)=p.rows.at(index){let row=r.id;if !toggle{p.selected.clear();}if toggle&&!p.selected.insert(row){p.selected.remove(&row);}else{p.selected.insert(row);}}},SelectionCommand::Clear=>p.selected.clear(),_=>{p.emit(DirectoryUpdate::Error{ticket:t,message:"有限查询暂不支持全量/范围选择；未假设完整结果".into()});return}}p.primary=primary.filter(|id|p.selected.contains(id));p.selection_revision+=1;p.publish();},
   D::SelectVisibleRow{query_generation,row,expected,provisional_epoch,reply,..}=>{let result=if p.failed||p.stale||query_generation!=p.qg||provisional_epoch.is_some()||!p.rows.find(row).is_some_and(|(_, r)| r.entry.file == expected){Err("查询行已失效".into())}else if backend::verify_display_batch(c,p.host_revision,&p.cancel).is_err()||!selection_identity_current(scope, &expected){p.fail("查询或文件已变化");Err("查询或文件已变化".into())}else if p.authority_epoch!=backend::epoch(){p.fail("来源已切换");Err("来源已切换".into())}else{p.selected.clear();p.selected.insert(row);p.primary=Some(row);p.selection_revision+=1;p.publish();Ok(Some((p.revision,row)))};let _=reply.try_send(result);},
   D::ToggleVisibleRow{revision,query_generation,row,expected,..}=>{if p.failed||p.stale||revision!=p.revision||query_generation!=p.qg||!p.rows.find(row).is_some_and(|(_, r)| r.entry.file == expected){return}if backend::verify_display_batch(c,p.host_revision,&p.cancel).is_ok()&&selection_identity_current(scope, &expected)&&p.authority_epoch==backend::epoch(){if !p.selected.insert(row){p.selected.remove(&row);}p.primary=p.selected.contains(&row).then_some(row);p.selection_revision+=1;p.publish();}else{p.fail("查询行或文件已变化");}},
   D::CaptureOpenDirectory{revision,query_generation,request,row,expected,reply,..}=>{if query_generation!=p.qg||!p.rows.find(row).is_some_and(|(_, r)| r.entry.file == expected.file && r.entry.is_dir){let _=reply.try_send(DirectoryUpdate::Captured{ticket:t,request,result:Err("目录结果已失效".into())});}else{capture(c,scope,p,revision,None,request,Some(row),reply)}},
   D::Capture{revision,request,one,reply,..}=>capture(c,scope,p,revision,None,request,one,reply),
   D::CaptureSelection{revision,expected_selection_revision,request,one,reply,..}=>capture(c,scope,p,revision,Some(expected_selection_revision),request,one,reply),
   D::Anchor { row, index, .. } => {
       if backend::native_limit().is_some() { p.observe_viewport(index, row); }
   },
   D::Page{..}|D::Select{..}=>{},
   _=>p.emit(DirectoryUpdate::Error{ticket:t,message:"此查询操作尚未接入，未修改结果或切回旧索引".into()}),
  }
 },_=>{}}
}
fn verify_action_scope(c:&Config, scope:&fm_index::read_scope::ReadScope, p:&Panel) -> Result<(),String> {
    let Some(bound) = &p.options.index_directory else { return backend::verify_display_batch(c,p.host_revision,&p.cancel); };
    if scope.inspect(&bound.directory.path).ok().filter(|entry| entry.is_dir && !entry.is_link).map(|entry| entry.file)
        != Some(bound.directory.clone()) {
        return Err("索引目录已变化，请重新选择范围".into());
    }
    let current = backend::bind_directory(p.authority_epoch,p.host_revision,bound.directory.clone(),&p.cancel)?;
    let same = if backend::native_limit().is_some() {
        current.directory == bound.directory && current.authority_epoch == bound.authority_epoch
            && current.source_key == bound.source_key && current.source_revision >= bound.source_revision
    } else {
        current == *bound
    };
    if !same { return Err("索引目录已变化，请重新选择范围".into()); }
    Ok(())
}
/// Indicates that a search result needs an on-demand identity capture before opening.
pub fn is_cached_network_result(file: &LocatedFile) -> bool {
    backend::cached_network_result(file)
}

fn selection_identity_current(scope: &fm_index::read_scope::ReadScope, file: &LocatedFile) -> bool {
    backend::cached_network_result(file) || scope.inspect(&file.path).ok().is_some_and(|entry| entry.file == *file)
}

fn capture(
    config: &Config, scope: &fm_index::read_scope::ReadScope, panel: &mut Panel,
    revision: u64, selection: Option<u64>, request: u64, one: Option<RowId>,
    reply: SyncSender<DirectoryUpdate>,
) {
    let valid = panel.authority_epoch == backend::epoch() && !panel.stale && !panel.failed
        && !panel.cancel.is_cancelled() && revision == panel.revision
        && selection.is_none_or(|value| value == panel.selection_revision);
    let mut ids = match one {
        Some(id) => vec![id],
        None => panel.selected.iter().copied().collect(),
    };
    ids.sort_unstable_by_key(|id| id.0);
    if !valid || ids.is_empty() || ids.len() > fm_contracts::DIRECTORY_OPERATION_LIMIT {
        let _ = reply.try_send(DirectoryUpdate::Captured { ticket: panel.ticket, request,
            result: Err("请求已过期、选择超限或结果正在更新".into()) });
        return;
    }
    let result = (|| {
        let mut rows = ids.into_iter().map(|id| panel.rows.find(id))
            .collect::<Option<Vec<_>>>().ok_or("结果已经变化，请重新选择")?;
        rows.sort_unstable_by_key(|(index, _)| *index);
        verify_action_scope(config, scope, panel)?;
        let mut files = Vec::with_capacity(rows.len());
        for (_, row) in rows {
            let entry = scope.inspect(&row.entry.file.path).map_err(|error| error.to_string())?;
            let indexed_path = backend::cached_network_result(&row.entry.file) && entry.file.path == row.entry.file.path;
            if (!indexed_path && entry.file != row.entry.file) || entry.is_dir != row.entry.is_dir {
                return Err("文件已移动或替换，操作已拒绝".into());
            }
            files.push(entry.file);
        }
        verify_action_scope(config, scope, panel)?;
        if panel.authority_epoch != backend::epoch() {
            return Err("来源已切换，捕获已拒绝".into());
        }
        Ok(files)
    })();
    if result.is_err() { panel.fail("文件或索引已变化，请重新搜索"); }
    let _ = reply.try_send(DirectoryUpdate::Captured { ticket: panel.ticket, request, result });
}

#[cfg(test)]mod tests{
 use super::*;
 fn panel(reply:SyncSender<DirectoryUpdate>)->Panel{Panel{authority_epoch:backend::epoch(),ticket:Ticket{session:1,lane:Lane::Directory,generation:1},qg:1,revision:1,host_revision:1,matched:None,cancel:Cancel::default(),reply,rows:Rows::default(),selected:HashSet::new(),primary:None,selection_revision:0,failed:false,options:ViewOptions::default(),offset:0,viewport_top:None,pending:VecDeque::new(),stale:false,refresh:None,source_transition:None,
 #[cfg(feature = "experimental-native-filename-index")]
 full: Default::default(),
 }}
 fn filename_marquee_panel(reply: SyncSender<DirectoryUpdate>) -> Panel {
     let mut panel = panel(reply);
     panel.rows.inline = (1..=4).map(|id| {
         let name = format!("file-{id}.txt");
         DirectoryRow {
             id: RowId(id), tree_lines: None, depth: 0, expanded: false,
             available: true, selected: false, state: LoadState::Complete,
             entry: Entry {
                 file: LocatedFile {
                     id: FileId { volume: 1, object: id as u64 },
                     path: PathBuf::from(r"C:\owned").join(&name),
                 },
                 name, is_dir: false, is_link: false, size: 0, modified_ms: 0, details: Default::default(),
             },
         }
     }).collect();
     panel
 }

 fn submit_filename_marquee(panels: &mut HashMap<u64, Panel>, command: D) {
     let root = LocatedFile { id: FileId { volume: 1, object: 5 }, path: PathBuf::from(r"C:\owned") };
     let config = Config { compound_client: false, endpoint: "unused-owned-fixture".into(), server_pid: 1, root };
     let scope = fm_index::read_scope::ReadScope::ordinary();
     handle(&config, &scope, None, panels, Command::Directory(command));
 }

 #[test]
 fn filename_marquee_selects_retained_results_atomically() {
     let (reply, updates) = mpsc::sync_channel(8);
     let panel = filename_marquee_panel(reply);
     let ticket = panel.ticket;
     let revision = panel.revision;
     let mut panels = HashMap::from([(ticket.session, panel)]);
     let selections = [
         (vec![0, 2], SelectionMode::Replace, Some(RowId(3)), vec![0, 2]),
         (vec![1], SelectionMode::Add, Some(RowId(2)), vec![0, 1, 2]),
         (vec![1, 1, 3], SelectionMode::Toggle, Some(RowId(4)), vec![0, 2, 3]),
         (vec![], SelectionMode::Replace, None, vec![]),
     ];
     for (version, (indices, mode, primary, expected)) in selections.into_iter().enumerate() {
         let selection = SelectionCommand::Indices { indices, mode, expected_selection_revision: version as u64 };
         submit_filename_marquee(&mut panels, D::Select { ticket, revision, selection, primary });
         let DirectoryUpdate::View(view) = updates.try_recv().unwrap() else { panic!("expected selection view"); };
         assert_eq!(view.ticket, ticket);
         assert_eq!(view.revision, revision);
         assert_eq!(view.selection_revision, version as u64 + 1);
         assert_eq!(view.selected, expected.len());
         assert_eq!(view.primary.map(|(row, _)| row), primary);
         let DirectoryUpdate::Page { rows, .. } = updates.try_recv().unwrap() else { panic!("expected selection page"); };
         let selected = rows.iter().enumerate().filter_map(|(i, row)| row.selected.then_some(i)).collect::<Vec<_>>();
         assert_eq!(selected, expected);
     }
 }

 #[test]
 fn filename_marquee_rejects_partial_or_stale_input_without_failing_results() {
     let (reply, updates) = mpsc::sync_channel(8);
     let mut panel = filename_marquee_panel(reply);
     let (ticket, revision, query_generation) = (panel.ticket, panel.revision, panel.qg);
     panel.offset = 1;
     panel.rows.inline[2].available = false;
     panel.selected.insert(RowId(2));
     panel.primary = Some(RowId(2));
     panel.selection_revision = 1;
     let mut panels = HashMap::from([(ticket.session, panel)]);
     let rejected = [
         (revision + 1, 1, vec![1]), (revision, 0, vec![1]),
         (revision, 1, vec![1, 0]), (revision, 1, vec![1, 2]),
         (revision, 1, vec![1, 4]), (revision, 1, vec![1; DIRECTORY_MARQUEE_LIMIT + 1]),
     ];
     for (request_revision, expected_selection_revision, indices) in rejected {
         let selection = SelectionCommand::Indices { indices, mode: SelectionMode::Replace, expected_selection_revision };
         submit_filename_marquee(&mut panels, D::Select { ticket, revision: request_revision, selection, primary: None });
         assert!(matches!(updates.try_recv().unwrap(),
             DirectoryUpdate::Rejected { ticket: current, revision: data, query_generation: query, .. }
                 if current == ticket && data == revision && query == query_generation));
         assert!(updates.try_recv().is_err());
         let panel = &panels[&ticket.session];
         assert_eq!(panel.selected, HashSet::from([RowId(2)]));
         assert_eq!(panel.primary, Some(RowId(2)));
         assert_eq!(panel.selection_revision, 1);
         assert!(!panel.failed);
     }
 }
 #[test]fn terminal_view_and_error_survive_full_mailbox(){let(tx,rx)=mpsc::sync_channel(1);let mut p=panel(tx.clone());tx.send(DirectoryUpdate::Details{ticket:p.ticket,text:"occupied".into()}).unwrap();p.fail("epoch changed");assert_eq!(p.pending.len(),2);p.fail("again");assert_eq!(p.pending.len(),2);rx.recv().unwrap();p.flush();assert!(matches!(rx.recv().unwrap(),DirectoryUpdate::View(v)if matches!(v.state,LoadState::Failed(_))));p.flush();assert!(matches!(rx.recv().unwrap(),DirectoryUpdate::Error{..}));assert!(p.pending.is_empty());}
 #[test]fn normal_name_sort_admitted_but_other_settings_not_silently_ignored(){let mut o=ViewOptions{grouping:EntryGrouping::Mixed,query:Some("fixture".into()),search:Some(SearchSnapshot::default()),..Default::default()};assert!(validate(fm_index::Scope::Global,&o).is_ok());o.search.as_mut().unwrap().ranking.smart_enabled=true;assert!(validate(fm_index::Scope::Global,&o).is_ok());o.search.as_mut().unwrap().ranking.smart_enabled=false;o.search.as_mut().unwrap().sort="size".into();assert!(validate(fm_index::Scope::Global,&o).is_err());o.search.as_mut().unwrap().sort="name".into();assert!(validate(fm_index::Scope::Subtree,&o).is_err());}
}

fn query_rows(
    c: &Config, scope: &fm_index::read_scope::ReadScope, expected: Option<&LocatedFile>,
    query_scope: fm_index::Scope, options: &ViewOptions, cancel: &Cancel, intent: backend::QueryIntent,
) -> Result<(u64, Vec<DirectoryRow>, Option<usize>), String> {
    let query_epoch = backend::epoch();
    let q = validate(query_scope, options)?;
    if expected.is_some_and(|e| e.path.file_name().and_then(|n| n.to_str()) != Some(q.text.as_str())) {
        return Err("Only explicit owned QA query authorized".into());
    }
    if let Some(d) = &q.directory {
        if expected.is_some() || d.authority_epoch != query_epoch
            || scope.inspect(&d.directory.path).ok().filter(|x| x.is_dir && !x.is_link).map(|x| x.file) != Some(d.directory.clone())
        {
            return Err("目录已变化，未扩大搜索范围".into());
        }
    }

    let revision = if broker::enabled() || backend::native_limit().is_some() {
        0
    } else {
        backend::status(c, cancel)?
    };
    let (revision, hits, matched) = backend::query(c, &q, revision, cancel, intent)?;
    let mut rows = Vec::with_capacity(hits.len());
    for hit in hits {
        if cancel.is_cancelled() { return Err("搜索已取消".into()); }
        let path = PathBuf::from(&hit.path);
        if !path.is_absolute() || path.components().any(|c| matches!(c, std::path::Component::ParentDir))
            || !backend::path_admitted(&path)
        {
            return Err("后台返回索引范围以外的路径，已拒绝".into());
        }
        if q.directory.as_ref().is_some_and(|d| path == d.directory.path || !path.starts_with(&d.directory.path)) {
            return Err("索引返回了范围之外的条目".into());
        }
        if expected.is_some_and(|e| e.path != path) { return Err("Result outside exact QA authorization".into()); }

        let verified = None;
        #[cfg(feature = "experimental-native-filename-index")]
        let verified = if q.native_options.is_some() {
            let entry = hit.native_entry.ok_or("Native results must carry source metadata")?;
            let cached = entry.details.verification == EntryVerification::DirectorySnapshot
                && expected.is_none() && backend::cached_network_result(&entry.file);
            if entry.file.path != path || (!cached && entry.details.verification != EntryVerification::HandleVerified) {
                return Err("Native result metadata identity differs".into());
            }
            Some(entry)
        } else { verified };
        let entry = match verified.map(Ok).unwrap_or_else(|| scope.inspect(&path)) {
            Ok(entry) => entry,
            Err(_) if expected.is_none() => continue,
            Err(_) => return Err("明确选择的测试结果无法核验".into()),
        };
        if !backend::identity_admitted(&entry.file) { return Err("Fresh result belongs to a different volume identity".into()); }
        if expected.is_some_and(|e| entry.file != *e) { return Err("Owned identity changed before display".into()); }
        if !verified_result_kind(entry.is_dir, hit.is_dir, expected.is_some())? { continue; }
        if !options.show_hidden && entry.details.attributes.is_some_and(|a| a & 2 != 0) { continue; }
        if !fm_contracts::matches_allowed_file_patterns(
            entry.is_dir,
            &entry.name,
            &options.allowed_file_patterns,
        ) {
            continue;
        }
        rows.push(DirectoryRow { tree_lines: None, id: RowId(0), entry, depth: 0, expanded: false, selected: false, available: true, state: LoadState::Complete });
    }

    {
        let mut seen = HashSet::with_capacity(rows.len());
        rows.retain(|row| seen.insert((row.entry.file.id, row.entry.file.path.clone())));
    }
    if backend::native_limit().is_none() {
        let snapshot = options.search.as_ref().expect("validated search");
        let literal = if snapshot.ranking.smart_enabled {
            fm_query::ranking::literal_query(&fm_query::conditions::SearchQuery { text: q.text, ..Default::default() })
        } else { None };
        rows.sort_by_cached_key(|row| {
            let entry = &row.entry;
            let rank = literal.as_ref().map(|literal| fm_query::ranking::literal_rank_key(
                literal, &snapshot.usage, &entry.name, entry.is_dir, entry.file.id));
            (fm_index::type_rank(&entry.name, entry.is_dir, &snapshot.ranking),
                rank, batch_group(options.grouping, entry.is_dir), entry.name.to_lowercase(), entry.file.path.clone())
        });
    }
    for (index, row) in rows.iter_mut().enumerate() { row.id = RowId(index as i64 + 1); }
    if let Some(d) = &q.directory
        && scope.inspect(&d.directory.path).ok().filter(|x| x.is_dir && !x.is_link).map(|x| x.file) != Some(d.directory.clone())
    {
        return Err("目录已被替换，旧结果已丢弃".into());
    }
    backend::verify_display_batch(c, revision, cancel)?;
    if query_epoch != backend::epoch() { return Err("搜索来源已切换，旧回复已丢弃".into()); }
    Ok((revision, rows, matched))
}

fn refresh_panel(c:&Config,scope:&fm_index::read_scope::ReadScope,expected:Option<&LocatedFile>,p:&mut Panel,status:&Result<u64,String>,now:u64){
 if p.cancel.is_cancelled(){return}
 #[cfg(feature = "experimental-native-filename-index")]
 if p.options.full_filename_results && backend::native_limit().is_some() && !broker::enabled() && !p.options.document_candidates {
    full_search::refresh(p, status);
    return;
 }
 let new_authority=backend::epoch();
 if p.host_revision == 0 && backend::native_limit().is_some() {
    if p.failed || status.is_err() { return; }
    match query_rows(c,scope,expected,fm_index::Scope::Global,&p.options,&p.cancel,backend::QueryIntent::Initial) {
        Ok((revision,rows,matched)) if !p.cancel.is_cancelled() && backend::epoch()==new_authority => {
            p.pending.clear();p.authority_epoch=new_authority;p.host_revision=revision;p.matched=matched;p.rows=rows.into();
            p.revision=REVISIONS.fetch_add(1,Ordering::Relaxed);p.publish();
        }
        Err(error) if !p.cancel.is_cancelled() && backend::epoch()==new_authority => p.fail(&error),
        _ => {}
    }
    return;
 }
 if p.authority_epoch!=new_authority{
  if p.source_transition.as_ref().is_none_or(|t|t.epoch()!=new_authority){
   p.pending.clear();p.rows.clear();p.selected.clear();p.primary=None;p.selection_revision+=1;p.stale=true;p.failed=false;p.refresh=None;
   p.revision=REVISIONS.fetch_add(1,Ordering::Relaxed);p.source_transition=Some(fanout::Reissue::new(new_authority,now));
   // Empty, non-actionable transition view. Old-epoch pages are never flushed.
   let _=p.reply.try_send(DirectoryUpdate::View(p.view()));return;
  }
  if status.is_err(){p.fail("No healthy source coverage; old captures revoked");return}
  if !p.source_transition.as_mut().unwrap().begin(now){return}
  match query_rows(c,scope,expected,fm_index::Scope::Global,&p.options,&p.cancel,backend::QueryIntent::Initial){
   Ok((revision,rows,matched))if !p.cancel.is_cancelled()&&backend::epoch()==new_authority=>{
    p.pending.clear();p.authority_epoch=new_authority;p.host_revision=revision;p.matched=matched;p.rows=rows.into();p.offset=0;p.failed=false;p.stale=false;p.refresh=None;p.source_transition=None;
    p.revision=REVISIONS.fetch_add(1,Ordering::Relaxed);p.publish();
   },_=>p.fail("Source coverage changed; fresh query did not complete"),
  }
  return;
 }
 if p.failed{return}
 let revision=match status{Ok(r)=>*r,Err(_)=>{p.fail("搜索后台不可用，旧结果已停用");return}};
 let authority=refresh_policy::Authority{incarnation:p.authority_epoch,source:1,policy:1};
 let refresh=p.refresh.get_or_insert_with(||refresh_policy::Refresh::new(authority,p.host_revision));
 if refresh.observe(authority,revision,now)==refresh_policy::Observation::Revoke{p.fail("搜索来源已变更，旧结果已停用");return}
 let token=refresh.begin(now);
 // Content publication is not an authorization change. Keep this finite consistent
 // batch usable while refreshing; every actual selection/capture still rechecks
 // ordinary visibility and complete LocatedFile identity. Source/health loss above revokes.
 let Some(token)=token else{return};
 let result=query_rows(c,scope,expected,fm_index::Scope::Global,&p.options,&p.cancel,backend::QueryIntent::Refresh);
 if p.cancel.is_cancelled(){if let Some(r)=p.refresh.as_mut(){r.stop();}return}
 match result{
 Ok((rev,rows,matched))=>{
  if p.authority_epoch!=backend::epoch(){p.fail("搜索来源已切换");return}if !p.refresh.as_mut().unwrap().finish_revision(token,rev,now){return}
  let counts_changed = p.matched != matched;
  let same=p.rows.len()==rows.len()&&p.rows.inline.iter().zip(&rows).all(|(a,b)|a.entry==b.entry);
  // A time-limited requery can omit files that are still present. Keep the
  // displayed results and their selection until a complete scan can replace
  // them. Explicit searches and actual source revocation take their own paths.
  let incomplete_replacement = backend::native_limit().is_some() && matched.is_none() && !p.rows.is_empty();
  p.host_revision=rev;p.matched=matched;p.stale=false;
   if same || incomplete_replacement {
    // The accepted rows did not change. Only the backend revision advances.
    // Leave the displayed row cache and its scroll position intact.
    if counts_changed || p.rows.inline.iter().any(|row| !row.available) {
     for row in &mut p.rows.inline { row.available=true; }
     p.publish();
    }
   } else {
    p.revision = REVISIONS.fetch_add(1, Ordering::Relaxed);
    p.replace_refreshed_rows(rows.into());
    p.publish();
  }
 },Err(_)=>{p.refresh.as_mut().unwrap().finish(token,false,now);p.emit(DirectoryUpdate::Details{ticket:p.ticket,text:"搜索更新暂未完成，正在有界重试；可取消搜索".into()});}
 }
}

fn reject_old_action(d:D,t:Ticket){match d{
 D::AlphabetJump{reply,..}=>{let _=reply.try_send(Err("搜索结果已变化，请重新选择字母".into()));},
 D::SelectVisibleRow{reply,..}=>{let _=reply.try_send(Err("搜索来源已切换".into()));},
 D::Capture{request,reply,..}|D::CaptureSelection{request,reply,..}|D::CaptureOpenDirectory{request,reply,..}=>{let _=reply.try_send(DirectoryUpdate::Captured{ticket:t,request,result:Err("搜索来源已切换".into())});},_=>{}}}

#[cfg(test)]mod switch_panel_tests{use super::*;
 fn stale_panel(reply:SyncSender<DirectoryUpdate>)->Panel{Panel{authority_epoch:backend::epoch().wrapping_sub(1),ticket:Ticket{session:41,lane:Lane::Directory,generation:1},qg:1,revision:11,host_revision:7,matched:None,cancel:Cancel::default(),reply,rows:Rows::default(),selected:HashSet::new(),primary:None,selection_revision:0,failed:false,options:ViewOptions::default(),offset:0,viewport_top:None,pending:VecDeque::new(),stale:false,refresh:None,source_transition:None,
 #[cfg(feature = "experimental-native-filename-index")]
 full: Default::default(),
 }}
 #[test]fn old_pending_page_replaced_by_terminal_after_mailbox_backpressure(){let(tx,rx)=mpsc::sync_channel(1);let mut p=stale_panel(tx.clone());tx.send(DirectoryUpdate::Details{ticket:p.ticket,text:"occupied".into()}).unwrap();p.pending.push_back(DirectoryUpdate::Page{ticket:p.ticket,revision:11,query_generation:1,start:0,rows:vec![]});p.flush();assert!(p.failed);rx.recv().unwrap();p.flush();assert!(matches!(rx.recv().unwrap(),DirectoryUpdate::View(v)if matches!(v.state,LoadState::Failed(_))));p.flush();assert!(matches!(rx.recv().unwrap(),DirectoryUpdate::Error{..}));assert!(p.pending.is_empty());}
 #[test]fn emit_does_not_append_old_page_after_flush_retires_epoch(){let(tx,rx)=mpsc::sync_channel(8);let mut p=stale_panel(tx);let old=DirectoryUpdate::Page{ticket:p.ticket,revision:p.revision,query_generation:p.qg,start:0,rows:vec![]};p.emit(old);assert!(p.failed);assert!(!rx.try_iter().any(|v|matches!(v,DirectoryUpdate::Page{..})));}
 #[test]fn old_epoch_publish_never_emits_page_even_equal_numeric_host_revision(){let(tx,rx)=mpsc::sync_channel(8);let mut p=stale_panel(tx);p.host_revision=7;p.publish();assert!(p.failed);assert!(!rx.try_iter().any(|v|matches!(v,DirectoryUpdate::Page{..})));}
}

#[cfg(test)]mod closed_request_tests{use super::*;
 fn run(cancelled:bool){let root=fm_platform_windows::locate(&std::env::temp_dir()).unwrap();let c=Config{compound_client:false,root,endpoint:"not-contacted".into(),server_pid:1};let scope=fm_index::read_scope::ReadScope::ordinary();let t=Ticket{session:81,lane:Lane::Directory,generation:1};let mut panels=HashMap::new();if cancelled{let(tx,_rx)=mpsc::sync_channel(8);let cancel=Cancel::default();cancel.cancel();panels.insert(81,Panel{authority_epoch:backend::epoch(),ticket:t,qg:1,revision:1,host_revision:1,matched:None,cancel,reply:tx,rows:Rows::default(),selected:HashSet::new(),primary:None,selection_revision:0,failed:false,options:Default::default(),offset:0,viewport_top:None,pending:VecDeque::new(),stale:false,refresh:None,source_transition:None,
 #[cfg(feature = "experimental-native-filename-index")]
 full: Default::default(),
 });}let(tx,rx)=mpsc::sync_channel(1);handle(&c,&scope,None,&mut panels,Command::Directory(D::Capture{ticket:t,revision:1,request:91,one:Some(RowId(1)),reply:tx}));assert!(matches!(rx.try_recv(),Ok(DirectoryUpdate::Captured{request:91,result:Err(_),..})));}
 #[test]fn cancelled_panel_capture_gets_typed_refusal(){run(true)}
 #[test]fn removed_panel_capture_gets_typed_refusal(){run(false)}
}

#[cfg(test)]mod content_refresh_stability_tests{use super::*;
 fn panel(reply:SyncSender<DirectoryUpdate>)->Panel{Panel{authority_epoch:backend::epoch(),ticket:Ticket{session:77,lane:Lane::Directory,generation:1},qg:1,revision:9,host_revision:10,matched:None,cancel:Cancel::default(),reply,rows:Rows::default(),selected:HashSet::new(),primary:None,selection_revision:0,failed:false,options:ViewOptions::default(),offset:0,viewport_top:None,pending:VecDeque::new(),stale:false,refresh:None,source_transition:None,
 #[cfg(feature = "experimental-native-filename-index")]
 full: Default::default(),
 }}
 fn config()->Config{Config{compound_client:false,endpoint:"unused-owned-fixture".into(),server_pid:1,root:LocatedFile{id:FileId{volume:1,object:1},path:r"C:\owned".into()}}}
 #[test]fn healthy_content_advance_schedules_without_revoking_visible_batch(){let(tx,rx)=mpsc::sync_channel(8);let mut p=panel(tx);p.rows.inline.push(DirectoryRow{tree_lines: None,id:RowId(1),entry:Entry{details:Default::default(),file:LocatedFile{id:FileId{volume:1,object:2},path:r"C:\owned\fixture.txt".into()},name:"fixture.txt".into(),is_dir:false,is_link:false,size:17,modified_ms:0},depth:0,expanded:false,selected:true,available:true,state:LoadState::Complete});p.selected.insert(RowId(1));p.primary=Some(RowId(1));let scope=fm_index::read_scope::ReadScope::ordinary();refresh_panel(&config(),&scope,None,&mut p,&Ok(11),0);assert!(!p.stale&&!p.failed);assert_eq!(p.rows.len(),1);assert!(p.rows.inline[0].available);assert_eq!(p.rows.inline[0].entry.file.id.object,2);assert_eq!(p.revision,9);assert_eq!(p.host_revision,10);assert!(p.selected.contains(&RowId(1)));assert!(p.refresh.as_ref().unwrap().pending());assert!(rx.try_recv().is_err());}
 #[test]fn source_health_loss_still_revokes_instead_of_silently_using_old_rows(){let(tx,_)=mpsc::sync_channel(8);let mut p=panel(tx);let scope=fm_index::read_scope::ReadScope::ordinary();refresh_panel(&config(),&scope,None,&mut p,&Err("unavailable".into()),0);assert!(p.failed);}
}

// Grouping/ranking applies only to the bounded returned batch, never a global-count promise.
// An ordinary result is only a hint from a possibly older name snapshot.
fn verified_result_kind(actual: bool, indexed: bool, require_exact: bool) -> Result<bool, String> {
    if actual == indexed {
        Ok(true)
    } else if require_exact {
        Err("结果类型已变化".into())
    } else {
        Ok(false)
    }
}
#[cfg(test)]
#[test]
fn stale_index_kind_skips_one_row_without_accepting_the_wrong_kind() {
    assert_eq!(verified_result_kind(true, true, false), Ok(true));
    assert_eq!(verified_result_kind(true, false, false), Ok(false));
    assert!(verified_result_kind(true, false, true).is_err());
}
fn batch_group(group:EntryGrouping,is_dir:bool)->u8{match group{EntryGrouping::Mixed=>0,EntryGrouping::FoldersFirst=>u8::from(!is_dir),EntryGrouping::FilesFirst=>u8::from(is_dir)}}
#[cfg(test)]mod default_query_tests{use super::*;
 #[test]fn raw_or_extended_use_the_same_bounded_filename_language(){let mut o=ViewOptions{query:Some("历史 2025 ext:PDF".into()),search:Some(SearchSnapshot::default()),..Default::default()};for extended in [false,true]{o.query_extended=extended;assert_eq!(validate(fm_index::Scope::Global,&o).unwrap().text,"历史 2025 ext:PDF");}o.query=Some("size:4".into());assert!(validate(fm_index::Scope::Global,&o).is_err());o.query=Some("历史".into());o.query_regex=true;assert!(validate(fm_index::Scope::Global,&o).is_err());}
 #[test]fn actual_fresh_profile_default_dto_is_supported(){let mut o=ViewOptions{grouping:EntryGrouping::FoldersFirst,query:Some("fmqaowned".into()),search:Some(SearchSnapshot::default()),..Default::default()};o.search.as_mut().unwrap().ranking.smart_enabled=true;assert!(validate(fm_index::Scope::Global,&o).is_ok());for g in [EntryGrouping::Mixed,EntryGrouping::FoldersFirst,EntryGrouping::FilesFirst]{o.grouping=g;assert!(validate(fm_index::Scope::Global,&o).is_ok());}o.search.as_mut().unwrap().ranking.secondary_sort=Some("size".into());assert!(validate(fm_index::Scope::Global,&o).is_err());}
 #[test]fn grouping_preserves_requested_folders_files_or_mixed(){assert!(batch_group(EntryGrouping::FoldersFirst,true)<batch_group(EntryGrouping::FoldersFirst,false));assert!(batch_group(EntryGrouping::FilesFirst,false)<batch_group(EntryGrouping::FilesFirst,true));assert_eq!(batch_group(EntryGrouping::Mixed,false),batch_group(EntryGrouping::Mixed,true));}
}

// In-process Rust actor and a real separately authenticated snapshot companion.
// Requires explicit synthetic inputs. It cannot create an index or start an observer.
#[cfg(test)]mod bound_parent_actor21{use super::*;
 #[test]#[ignore="requires fresh owned test snapshot and matched verified host"]
 fn actual_index_queries_scope_switch_and_revoke_old_capture(){
 use std::{io::{BufRead,BufReader},process::{Command as Process,Stdio},os::windows::process::CommandExt};
 let fx=std::path::PathBuf::from(std::env::var("FM_SCOPE21_FIXTURE").unwrap());let fixture:serde_json::Value=serde_json::from_slice(&std::fs::read(&fx).unwrap()).unwrap();assert_eq!(fixture["fixture_only"],true);assert_eq!(fixture["complete_drive_scan"],false);
 let ep=format!("FilesMate-Lertaro-{:032x}",std::process::id());let mut h=Process::new(std::env::var("FM_SCOPE21_HOST").unwrap()).args(["--source-commit-host",fixture["authority_path"].as_str().unwrap(),&ep,&std::process::id().to_string()]).stdin(Stdio::piped()).stdout(Stdio::piped()).creation_flags(0x08000000).spawn().unwrap();
 let mut line=String::new();BufReader::new(h.stdout.take().unwrap()).read_line(&mut line).unwrap();let j:serde_json::Value=serde_json::from_str(&line).unwrap();assert_eq!(j["ready"],true);assert_eq!(j["pid"],h.id());assert_eq!(j["endpoint"],ep);
 let root=fm_platform_windows::locate(std::path::Path::new(fixture["source_root"].as_str().unwrap())).unwrap();let cfg=Config{compound_client:true,server_pid:h.id(),endpoint:ep,root:root.clone()};configure_explicit_source(cfg,fm_index::read_scope::ReadScope::ordinary()).unwrap();
 let run=|qgen:u64,ds:Option<IndexDirectoryScope>|{let ticket=Ticket{session:73421,lane:Lane::Directory,generation:qgen};let(tx,rx)=mpsc::sync_channel(16);let o=ViewOptions{query:Some("scope needle".into()),search:Some(SearchSnapshot::default()),index_directory:ds,..Default::default()};
 assert!(route(Command::Search{ticket,scope:fm_index::Scope::Global,path:root.path.clone(),expected:Some(root.id),options:o,query_generation:qgen,cancel:Cancel::default(),reply:tx}).unwrap().is_none());
 loop{match rx.recv_timeout(Duration::from_secs(16)).unwrap(){DirectoryUpdate::View(v)=>break(ticket,v),DirectoryUpdate::Error{message,..}=>panic!("{message}"),_=>{}}}};
 let(t1,g)=run(1,None);let item=g.cached_rows.iter().find(|(_,r)|r.entry.name=="scope needle parent.txt").unwrap().1.entry.file.clone();assert_eq!(g.cached_rows.len(),3);
 let selected=super::super::capture_index_parent_scope(t1,1,g.revision,&item).unwrap();assert_eq!(selected.directory.path,item.path.parent().unwrap());
 let(t2,v)=run(2,Some(selected));assert_eq!(v.cached_rows.len(),2);assert!(v.cached_rows.iter().all(|(_,r)|!r.entry.name.contains("sibling")));
 assert!(super::super::capture_index_parent_scope(t1,1,g.revision,&item).is_err());let(t3,new)=run(3,None);assert_eq!(new.cached_rows.len(),3);assert!(new.cached_rows.iter().any(|(_,r)|r.entry.file==item));assert!(super::super::capture_index_parent_scope(t2,2,v.revision,&item).is_err());assert!(super::super::capture_index_parent_scope(t3,3,new.revision,&item).is_ok());shutdown().unwrap();
 drop(h.stdin.take());assert!(h.wait().unwrap().success());}
}
