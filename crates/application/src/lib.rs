#[cfg(all(windows,feature="experimental-native-filename-index"))]
mod local_directory_query;
#[cfg(all(windows,feature="experimental-native-filename-index"))]
pub mod lertaro_query;
pub use fm_directory::service::FolderSizePendingReceipt;
pub mod input_path;
#[cfg(windows)]
pub mod space_analysis;
pub use fm_directory::enable_product_foreground_retirement;
pub use fm_directory::service::FolderSizePage;
mod product_index_route;
#[cfg(all(windows,feature="experimental-compact-index"))]
pub mod compact_product_owner;
#[cfg(all(windows,feature="experimental-compact-index"))]
static PRODUCT_INDEX: std::sync::OnceLock<compact_product_owner::Client> = std::sync::OnceLock::new();
#[cfg(all(windows,feature="experimental-compact-index"))]
pub fn configure_product_index(client:compact_product_owner::Client)->Result<(),String>{
    if LEGACY_INDEX_ALLOWED.load(std::sync::atomic::Ordering::Acquire){return Err("Legacy test route already selected".into());}
    if SHARED_DIRECTORY.get().is_some(){return Err("Product index must be bound before directory runtime".into());}
    PRODUCT_INDEX.set(client).map_err(|_|"Product index already configured".into())
}
#[cfg(all(windows,feature="experimental-compact-index"))]
static LEGACY_INDEX_ALLOWED:std::sync::atomic::AtomicBool=std::sync::atomic::AtomicBool::new(false);
/// Explicit sample/experimental compatibility route. Normal product startup must bind its owner.
#[cfg(all(windows,feature="experimental-compact-index"))]
pub fn configure_legacy_index_route()->Result<(),String>{
    if SHARED_DIRECTORY.get().is_some()||PRODUCT_INDEX.get().is_some(){return Err("Index route already configured".into());}
    LEGACY_INDEX_ALLOWED.store(true,std::sync::atomic::Ordering::Release);Ok(())
}
pub mod tag_search;
pub mod tag_workflow;
pub mod tag_commands;
pub mod tag_metadata;
pub mod profile_compat;
pub mod profile_backup;
#[cfg(windows)]
pub mod cloud_locations;
pub mod context_menu;
pub mod index_exclusions;
pub mod index_management_flow;
#[cfg(all(test,windows))]
mod index_startup_bridge_tests;
#[cfg(all(test, windows))]
mod search_index_user_paths_tests;
pub mod directory_diagnostics_route;
pub mod file_drop;
pub mod inbound_move;
pub mod external_operation;
#[cfg(windows)]
pub mod native_shell_menu;
mod data_paths;
mod root_binding_diagnostics;
pub mod folder_sizes;
pub mod preview_folder_size;
pub mod collection;
pub use data_paths::{configure_data_directory, data_directory};
/// Pure standard-start route, shared with output notification registration.
/// The resolved data/custom parent must already exist before storage admission.
pub fn standard_index_directory(cache: &std::path::Path) -> Result<std::path::PathBuf, String> {
    let configured = data_paths::configured_directory();
    let override_path = std::env::var_os("FM_INDEX_CACHE_DIR").map(std::path::PathBuf::from);
    fm_index::fresh_generation::select(cache, configured.as_deref(), override_path.as_deref())
}
#[cfg(test)]
mod history_acceptance;
mod history_runtime;
mod history_check_runtime;
#[cfg(all(test,windows))]
mod history_check_runtime_tests;
mod operation_preferences_runtime;
mod operation_progress;
mod copy_pause_runtime;
#[cfg(all(test, windows))]
mod operation_progress_runtime_tests;
#[cfg(all(test, windows))]
mod production_operation_runtime_tests;
#[cfg(all(test,windows))]
mod operation_preferences_runtime_tests;
pub mod operation_policy;
#[cfg(all(test, windows))]
mod m14_location_tests;
mod panel_mailbox;
mod runtime_events;
pub mod view_thumbnails;
pub use runtime_events::{RuntimeEventListener, RuntimeEventWait, RuntimeWake, RuntimeWakeHandle};
use runtime_events::RuntimeEventSender;
use fm_contracts::*;
pub use fm_directory::service::Command as DirectoryCommand;
pub use fm_directory::service::{FileFocus, FocusViewport};
pub use fm_directory::watch::register_diagnostic_file as register_directory_diagnostic_file;
pub use fm_directory::watch::register_owned_output_directories as register_directory_output_directories;
pub use fm_directory::diagnostic_failure::NativeReadFailure;
pub use fm_index::Scope as SearchScope;
pub use fm_index::read_scope::ReadScope;
static INDEX_READ_SCOPE:std::sync::OnceLock<ReadScope>=std::sync::OnceLock::new();
/// Configure once before any shared directory runtime. No environment inference.
pub fn configure_index_read_scope(scope:ReadScope)->Result<(),String>{
    if SHARED_DIRECTORY.get().is_some(){return Err("Index read scope must precede directory runtime".into());}
    INDEX_READ_SCOPE.set(scope).map_err(|_|"Index read scope already bound".into())
}
#[cfg(all(windows,feature="experimental-native-filename-index"))]
pub fn index_parent_scope_available()->bool{lertaro_query::configured()&&lertaro_query::source_ready()}
#[cfg(not(all(windows,feature="experimental-native-filename-index")))]
pub fn index_parent_scope_available()->bool{false}
/// Worker-only: resolves the exact CURRENT emitted file and its parent from the ordinary capability.
pub fn capture_index_parent_scope(ticket:Ticket,query_generation:u64,revision:u64,file:&LocatedFile)->Result<IndexDirectoryScope,String>{
 capture_index_ancestor_scope(ticket, query_generation, revision, file, 0)
}

/// Bind a directory that is an ancestor of a current result. Zero is its parent.
pub fn capture_index_ancestor_scope(
    ticket: Ticket, query_generation: u64, revision: u64, file: &LocatedFile, levels_up: usize,
) -> Result<IndexDirectoryScope, String> {
    #[cfg(all(windows, feature = "experimental-native-filename-index"))]
    { return lertaro_query::capture_ancestor(ticket, query_generation, revision, file.clone(), levels_up); }
    #[allow(unreachable_code)]
    Err("此构建没有已验证的索引目录范围".into())
}
pub fn activation_directory(path:&std::path::Path)->Result<LocatedFile,String>{
    let scope=INDEX_READ_SCOPE.get().ok_or("Directory read capability is not configured")?;
    activation_directory_with(scope,path)
}
fn activation_directory_with(scope:&ReadScope,path:&std::path::Path)->Result<LocatedFile,String>{
    let entry=scope.inspect(path).map_err(|e|e.to_string())?;
    if !entry.is_dir||entry.is_link{return Err("Only a physical ordinary folder can be opened".into());}
    Ok(entry.file)
}
#[cfg(test)] mod activation_directory_tests {
    use super::*;
    #[test] fn receiving_scope_checks_folder_file_missing_and_unadmitted_sibling(){
        let base=std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let root=base.join(format!("activation-folder-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&root).unwrap();let inside=root.join("inside");let outside=root.join("outside");std::fs::create_dir(&inside).unwrap();std::fs::create_dir(&outside).unwrap();std::fs::write(inside.join("file.txt"),b"owned").unwrap();
        let scope=ReadScope::private(vec![inside.clone()]).unwrap();assert!(!scope.volume_allowed());
        let found=activation_directory_with(&scope,&inside).unwrap();assert_eq!(found.path,inside);
        assert!(activation_directory_with(&scope,&inside.join("file.txt")).is_err());
        assert!(activation_directory_with(&scope,&inside.join("missing")).is_err());
        let refusal=activation_directory_with(&scope,&outside).unwrap_err();assert!(refusal.contains("outside explicit private roots"));
    }
}
pub use fm_index::management::{Action as IndexAction, Reply as IndexReply, Status as IndexStatus};
pub use fm_index::ipc::broker::{StartupWitness as IndexStartup,StartupPhase as IndexStartupPhase,StartupKey as IndexStartupKey};
pub use index_exclusions::{Editor as IndexExclusionEditor, IndexExclusionKind,
    IndexExclusionNameTarget, IndexExclusionRule, IndexExclusionSnapshot, INDEX_EXCLUSION_RULE_LIMIT};
pub use history_runtime::owned_history_directory;
pub use panel_mailbox::PanelReceiver;
static SHARED_DIRECTORY: std::sync::OnceLock<Result<DirectoryClient, String>> =
    std::sync::OnceLock::new();
pub use fm_preview::Pixels as PreviewPixels;
pub use fm_preview::Animation as PreviewAnimation;
pub use fm_preview::catalog::Catalog as PreviewCatalog;
pub use fm_preview::PdfOptions as PdfPreviewOptions;
pub use fm_preview::pdf_content::{Content as PdfContent, Operation as PdfContentOperation};
pub use fm_preview::model as preview_model;
pub mod image_preview {
    pub use fm_preview::image_region::{
        Source, Region, View, Frame, model, visible, source_changed, fit_is_prefetched, clear_prefetched_fits,
    };
    pub fn prefetch(file: &fm_contracts::LocatedFile, edge: u32, cancel: &fm_contracts::Cancel) -> std::io::Result<()> {
        let read = super::file_reads().enter(&file.path, false, cancel).map_err(std::io::Error::other)?;
        fm_preview::image_region::prefetch_fit(file, edge, &read.cancel, &mut super::observe_decoder)
    }
    pub fn render(view:&View,cancel:&fm_contracts::Cancel,observe:&mut impl FnMut(fm_preview::decoder::Metrics))->std::io::Result<Frame> {
        let read=super::file_reads().enter(&view.source.file.path,false,cancel).map_err(std::io::Error::other)?;
        let result=fm_preview::image_region::render(view,&read.cancel,observe);
        drop(read);result
    }
}
pub use fm_preview::decoder::Metrics as DecoderMetrics;
pub use fm_preview::media::Handle as MediaHandle;
static DECODER_OBSERVER: std::sync::OnceLock<std::sync::Arc<dyn Fn(DecoderMetrics) + Send + Sync>> =
    std::sync::OnceLock::new();
pub fn set_decoder_observer(observer: impl Fn(DecoderMetrics) + Send + Sync + 'static) {
    let _ = DECODER_OBSERVER.set(std::sync::Arc::new(observer));
}
fn observe_decoder(metrics: DecoderMetrics) {
    if let Some(observer) = DECODER_OBSERVER.get() {
        observer(metrics);
    }
}
pub fn preview_worker() -> i32 {
    fm_preview::decoder::worker()
}
pub fn preview_worker_session() -> i32 {
    fm_preview::decoder::worker_session()
}
pub fn shutdown_preview_workers() {
    fm_preview::decoder::shutdown_workers();
}
pub use fm_query::format_modified;

/// Wake the shared directory actor once per commit, even if no transfer panel
/// is visible. A later first open will already see the file on disk.
pub fn received_file(root: &std::path::Path, file: &std::path::Path) {
    if let Some(Ok(client)) = SHARED_DIRECTORY.get() {
        client.directory.received_file(root, file);
    }
}

pub fn reconcile_directory_file_report(report: &FileReport, verified: bool) {
    let rename = match report.items.as_slice() {
        [item] if verified && matches!(item.state, ItemState::Complete) && item.source_removed
            && matches!(report.command, FileCommand::Rename { .. } | FileCommand::Undo | FileCommand::Redo) =>
        {
            item.source.clone().zip(item.destination.clone())
        }
        _ => None,
    };
    reconcile_directory_changes(report.changed.iter().map(|file| file.path.clone()).collect(), rename);
}

pub fn reconcile_directory_changes(paths: Vec<PathBuf>, rename: Option<(LocatedFile, LocatedFile)>) {
    if paths.is_empty() {
        return;
    }
    if let Some(Ok(client)) = SHARED_DIRECTORY.get() {
        let _ = client.directory.send(DirectoryCommand::FileOperationChanged { paths, rename });
    }
}

#[derive(Clone)]
pub struct DirectoryClient {
    directory: fm_directory::service::Client,
    index: product_index_route::IndexRoute,
    searches: Arc<std::sync::Mutex<std::collections::HashSet<u64>>>,
    mailbox: Arc<panel_mailbox::Mailbox>,
    owner: Option<u64>,
    read_scope:ReadScope,
}
impl DirectoryClient {
    pub fn start(cache: PathBuf) -> Result<Self, String> {
        #[cfg(all(windows,feature="experimental-compact-index"))]
        {
            if PRODUCT_INDEX.get().is_none() {
                if !LEGACY_INDEX_ALLOWED.load(std::sync::atomic::Ordering::Acquire){return Err("Product index owner must be configured before normal browsing".into());}
                let configured=data_paths::configured_directory();
                let index_cache=standard_index_directory(&cache)?;
                let worker=std::env::var_os("FM_INDEX_WORKER_EXE").map(PathBuf::from).unwrap_or_else(||std::env::current_exe().unwrap().with_file_name("filesmate-index-worker.exe"));
                return Self::start_bound(cache,index_cache,worker,configured,true);
            }
            let index=PRODUCT_INDEX.get().cloned().ok_or("Product index is not configured")?;
            let read_scope=INDEX_READ_SCOPE.get().cloned().unwrap_or_else(ReadScope::ordinary);
            let tag_root=if read_scope.volume_allowed(){data_paths::configured_directory()}else{None};
            let mailbox = panel_mailbox::Mailbox::new();
            return Ok(Self {
                directory: Self::browse_directory(cache, tag_root, &mailbox)?,
                index:product_index_route::IndexRoute::Product(index),
                searches:Arc::new(std::sync::Mutex::new(Default::default())),
                mailbox,owner:None,read_scope,
            });
        }
        #[cfg(not(all(windows,feature="experimental-compact-index")))]
        {
            let configured = data_paths::configured_directory();
            let index_cache = standard_index_directory(&cache)?;
            let worker = std::env::var_os("FM_INDEX_WORKER_EXE").map(PathBuf::from)
                .unwrap_or_else(||std::env::current_exe().unwrap().with_file_name("filesmate-index-worker.exe"));
            Self::start_bound(cache,index_cache,worker,configured,true)
        }
    }
    pub fn uses_product_index(&self)->bool {self.index.is_product()}

    fn browse_directory(cache: PathBuf, tag_root: Option<PathBuf>, mailbox: &Arc<panel_mailbox::Mailbox>)
        -> Result<fm_directory::service::Client, String>
    {
        let mailbox = Arc::downgrade(mailbox);
        fm_directory::service::Client::start_for_browsing_with_delivery(cache, tag_root, move |session| {
            if let Some(mailbox) = mailbox.upgrade() {
                mailbox.notify_viewport(session);
            }
        })
    }

    /// Start an independent client with explicit absolute cache and worker paths.
    /// This does not read or modify configured application paths or environment overrides.
    pub fn start_with_index(cache: PathBuf, index_cache: PathBuf, worker: PathBuf) -> Result<Self, String> {
        if !cache.is_absolute() || !index_cache.is_absolute() || !worker.is_absolute() {
            return Err("Explicit directory/index cache and worker paths must be absolute".into());
        }
        Self::start_bound(cache, index_cache, worker,None,false)
    }
    /// Explicit fixture/profile binding; does not inspect global configured paths.
    pub fn start_with_index_and_tag_catalog(cache:PathBuf,index_cache:PathBuf,worker:PathBuf,tag_root:PathBuf)->Result<Self,String> {
        if !cache.is_absolute()||!index_cache.is_absolute()||!worker.is_absolute()||!tag_root.is_absolute(){return Err("Explicit index/tag paths must be absolute".into());}
        Self::start_bound(cache,index_cache,worker,Some(tag_root),false)
    }
    fn start_bound(cache: PathBuf, index_cache: PathBuf, worker: PathBuf,tag_root:Option<PathBuf>,fresh_generation:bool) -> Result<Self, String> {
        let read_scope=INDEX_READ_SCOPE.get().cloned().unwrap_or_else(ReadScope::ordinary);
        let tag_root=if read_scope.volume_allowed(){tag_root}else{None};
        // Admit the new namespace before a directory cache or worker can start.
        let index = if fresh_generation {
            fm_index::ipc::broker::Client::start_with_fresh_generation(index_cache, worker,tag_root.clone(),read_scope.clone())?
        } else {
            fm_index::ipc::broker::Client::start_with_read_scope(index_cache, worker,tag_root.clone(),read_scope.clone())?
        };
        let mailbox = panel_mailbox::Mailbox::new();
        let directory = if fresh_generation {
            Self::browse_directory(cache, tag_root, &mailbox)?
        } else {
            fm_directory::service::Client::start_with_tag_catalog(cache, tag_root)?
        };
        Ok(Self {
            directory,
            index: product_index_route::IndexRoute::Legacy(index),
            searches: Arc::new(std::sync::Mutex::new(Default::default())),
            mailbox,
            owner: None,
            read_scope,
        })
    }
    pub fn manage_index(
        &self,
        request: u64,
        action: IndexAction,
        reply: SyncSender<IndexReply>,
    ) -> Result<(), String> {
        self.index.send(fm_index::Command::Manage {
            request,
            action,
            reply,
        })
    }
    pub fn index_pid(&self) -> u32 {
        self.index.pid()
    }
    pub fn inspect_index_before(&self,request:u64,reply:SyncSender<IndexReply>,deadline:std::time::Instant)->Result<(),String> {
        self.index.inspect_before(request,reply,deadline)
    }
    pub fn index_opening(&self)->bool {self.index.opening()}
    pub fn index_startup(&self)->Option<IndexStartup> {self.index.startup()}
    pub fn reconcile_index_before(&self,request:u64,reply:SyncSender<IndexReply>,deadline:std::time::Instant,owner:IndexStartupKey)->Result<(),String> {
        self.index.inspect_connected_before(request,reply,deadline,owner)
    }
    pub fn reset_index_background(&self) -> Result<(), String> {
        self.index.abort_background()
    }
    pub fn register(&self, path: PathBuf) -> Result<(), String> {
        self.index.send(fm_index::Command::Register(path))
    }
    pub fn invalidate(&self) -> Result<(), String> {
        self.index.send(fm_index::Command::Invalidate)
    }
    pub fn resume(&self, ticket: Ticket, cancel: Cancel) -> Result<(), String> {
        self.index
            .send(fm_index::Command::Resume { ticket, cancel })
    }
    pub fn locations(&self, changes: Vec<LocationChange>) -> Result<(), String> {
        if changes.len() > DIRECTORY_OPERATION_LIMIT {
            return Err("root-location message count exceeded".into());
        }
        #[cfg(windows)]
        use std::os::windows::ffi::OsStrExt;
        let bytes = changes
            .iter()
            .map(|c| {
                #[cfg(windows)]
                let n = c.source.path.as_os_str().encode_wide().count()
                    + c.destination
                        .as_ref()
                        .map(|d| d.path.as_os_str().encode_wide().count())
                        .unwrap_or(0);
                #[cfg(not(windows))]
                let n = c.source.path.to_string_lossy().len()
                    + c.destination
                        .as_ref()
                        .map(|d| d.path.to_string_lossy().len())
                        .unwrap_or(0);
                n * 6 + 256
            })
            .sum::<usize>();
        if bytes > MAX_FRAME_BYTES {
            return Err("root-location message exceeds 1 MiB".into());
        }
        self.index.send(fm_index::Command::RootChanges(
            changes
                .into_iter()
                .map(|c| (c.source, c.destination))
                .collect(),
        ))
    }
    pub fn changed(&self, paths: Vec<PathBuf>) -> Result<(), String> {
        self.index.send(fm_index::Command::Changed(paths))
    }
    pub fn search(
        &self,
        ticket: Ticket,
        path: PathBuf,
        scope: SearchScope,
        options: ViewOptions,
        query_generation: u64,
        cancel: Cancel,
        reply: SyncSender<DirectoryUpdate>,
    ) -> Result<(), String> {
        self.search_captured(
            ticket,
            path,
            None,
            scope,
            options,
            query_generation,
            cancel,
            reply,
        )
    }
    pub fn search_captured_in_index_directory(&self,ticket:Ticket,path:PathBuf,expected:Option<FileId>,scope:SearchScope,mut options:ViewOptions,query_generation:u64,cancel:Cancel,reply:SyncSender<DirectoryUpdate>,directory:Option<IndexDirectoryScope>)->Result<(),String>{
        options.index_directory=directory;self.search_captured(ticket,path,expected,scope,options,query_generation,cancel,reply)
    }
    pub fn search_captured(
        &self,
        ticket: Ticket,
        path: PathBuf,
        expected: Option<FileId>,
        scope: SearchScope,
        options: ViewOptions,
        query_generation: u64,
        cancel: Cancel,
        mut reply: SyncSender<DirectoryUpdate>,
    ) -> Result<(), String> {
        #[cfg(all(windows,feature="experimental-native-filename-index"))] if options.index_directory.is_some()&&!self.index.is_external_only(){return Err("非独立索引来源，范围查询已拒绝".into())}
        if options.index_directory.is_some() && (scope!=SearchScope::Global||!index_parent_scope_available()){return Err("索引范围不可用，未退回全局或目录扫描".into())}
        #[cfg(all(windows,feature="experimental-native-filename-index"))]
        if self.index.is_external_only() && scope != SearchScope::Global {
            let mut options=options;
            options.query_subtree=scope==SearchScope::Subtree;
            let options=local_directory_query::prepare(options)?;
            return self.open_configured(ticket,path,expected,cancel,reply,query_generation,options)
                .and_then(|accepted|if accepted{Ok(())}else{Err("目录搜索队列繁忙，尚未开始，请重试".into())});
        }
        if let Some(owner) = self.owner {
            self.mailbox.register(ticket.session, owner)?;
            reply = self.mailbox.reply.clone();
        }
        let mut searches = self.searches.lock().map_err(|e| e.to_string())?;
        if !searches.contains(&ticket.session) {
            self.directory
                .send(DirectoryCommand::Close(ticket.session))?;
        }
        self.index.send(fm_index::Command::Search {
            ticket,
            path,
            expected,
            scope,
            options,
            query_generation,
            cancel,
            reply,
        })?;
        searches.insert(ticket.session);
        Ok(())
    }
    pub fn handoff_to(&self, session: u64, destination: &Self) -> Result<(), String> {
        if !Arc::ptr_eq(&self.mailbox, &destination.mailbox) {
            return Err("不同应用实例的目录会话不能直接转移".into());
        }
        let from = self.owner.ok_or("来源不是窗口会话")?;
        let to = destination.owner.ok_or("目标不是窗口会话")?;
        self.mailbox.transfer(session, from, to)
    }
    /// Atomically move a bounded group of sessions between owners of the shared mailbox.
    pub fn handoff_many_to(&self, sessions: &[u64], destination: &Self) -> Result<(), String> {
        if !Arc::ptr_eq(&self.mailbox, &destination.mailbox) {
            return Err("Directory sessions belong to different application mailboxes".into());
        }
        let from = self.owner.ok_or("Source is not a window session")?;
        let to = destination.owner.ok_or("Destination is not a window session")?;
        self.mailbox.transfer_many(sessions, from, to)
    }
    pub fn owns_session(&self, session: u64) -> bool {
        self.owner
            .is_some_and(|owner| self.mailbox.owns(session, owner))
    }
    /// Visibility is owned by the same window mailbox as directory commands.
    pub fn presentation(&self,ticket:Ticket,visible:bool) {
        if self.owner.is_some_and(|owner|!self.mailbox.owns(ticket.session,owner)){return;}
        self.directory.presentation(ticket,visible);
    }
    pub fn folder_size_epoch(&self,root:RowId) -> Option<u64> {self.directory.folder_size_epoch(root)}
    pub fn size_validate_pending(&self,original:folder_sizes::Binding,binding:folder_sizes::Binding,
        request:u64,root:LocatedFile,target:LocatedFile)
        ->Result<Receiver<Result<fm_directory::service::FolderSizePendingReceipt,String>>,String> {
        let(reply,rx)=mpsc::sync_channel(1);
        self.send(DirectoryCommand::FolderSizeValidatePending{original,binding,request,root,target,reply})?;Ok(rx)
    }
    pub fn size_candidates(&self, binding: folder_sizes::Binding, root: LocatedFile, after: i64)
        -> Result<Receiver<Result<FolderSizePage,String>>,String> {
        let (reply,rx)=mpsc::sync_channel(1);
        self.send(DirectoryCommand::FolderSizeCandidates {binding,root,after,reply})?;Ok(rx)
    }
    /// Queue one ordinary-directory startup without bypassing application ownership or scope.
    /// False means backpressure, not admission; existing search routing is unchanged.
    pub fn open_configured(&self, ticket: Ticket, path: PathBuf, expected: Option<FileId>,
        cancel: Cancel, reply: SyncSender<DirectoryUpdate>, query_generation: u64,
        options: ViewOptions) -> Result<bool, String> {
        self.open_focused(ticket, path, expected, cancel, reply, query_generation, options, None)
    }
    pub fn open_focused(&self, ticket: Ticket, path: PathBuf, expected: Option<FileId>,
        cancel: Cancel, reply: SyncSender<DirectoryUpdate>, query_generation: u64,
        options: ViewOptions, focus: Option<FileFocus>) -> Result<bool, String> {
        let command = DirectoryCommand::Open { ticket, path, expected, cancel, reply };
        let _scope_lease = self.read_scope.directory_command(&command)?;
        if let Some(focus) = &focus {
            let _ = self.read_scope.directory_command(&DirectoryCommand::FocusFile { ticket, focus: focus.clone() })?;
        }
        let DirectoryCommand::Open { ticket, path, expected, cancel, mut reply } = command else {
            unreachable!()
        };
        let mut searches = self.searches.lock().map_err(|e| e.to_string())?;
        let accepted = if let Some(owner) = self.owner {
            reply = self.mailbox.reply.clone();
            self.mailbox.register_admitted(ticket.session, owner, || {
                self.directory.open_focused(ticket, path, expected, cancel, reply,
                    query_generation, options, focus)
            })?
        } else {
            self.directory.open_focused(ticket, path, expected, cancel, reply,
                query_generation, options, focus)?
        };
        if accepted && searches.remove(&ticket.session) {
            let _ = self.index.send(fm_index::Command::Directory(
                DirectoryCommand::Close(ticket.session)));
        }
        Ok(accepted)
    }
    pub fn send_options_with_size_order(&self, options:ViewOptions, publication:folder_sizes::OrderPublication,
        reply:SyncSender<Result<folder_sizes::OrderReceipt,String>>)->Result<(),String>{
        let ticket=publication.binding.ticket;
        if !self.owns_session(ticket.session) || self.searches.lock().map_err(|e|e.to_string())?.contains(&ticket.session) {
            return Err("No ordinary directory session for folder-size sort".into());
        }
        let cmd=DirectoryCommand::Options{ticket,query_generation:publication.query_generation,options};
        let order=DirectoryCommand::FolderSizeOrder{publication,reply};
        // Same scope validations as independent commands, no synthetic proof.
        { let _lease=self.read_scope.directory_command(&order)?; }
        let _lease=self.read_scope.directory_command(&cmd)?;
        self.directory.send_options_with_size_order(cmd,order)
    }
    pub fn send(&self, mut command: DirectoryCommand) -> Result<(), String> {
        let _scope_lease=self.read_scope.directory_command(&command)?;
        if let Some(owner) = self.owner {
            match &mut command {
                DirectoryCommand::Compare { ticket, .. } if !self.mailbox.owns(ticket.session, owner) =>
                    return Err("Comparison directory session transferred".into()),
                DirectoryCommand::Open { ticket, reply, .. } => {
                    self.mailbox.register(ticket.session, owner)?;
                    *reply = self.mailbox.reply.clone();
                }
                DirectoryCommand::FolderSizeOrder { publication, .. } if !self.mailbox.owns(publication.binding.ticket.session, owner) => return Err("Folder-size ordering session transferred".into()),
                DirectoryCommand::FolderSizeValidatePending { binding, .. } | DirectoryCommand::FolderSizeCandidates { binding, .. } if !self.mailbox.owns(binding.ticket.session, owner) => return Err("Folder-size session transferred; old owner refused".into()),
                DirectoryCommand::AlphabetJump { ticket, .. } | DirectoryCommand::Diagnostics { ticket, .. } if !self.mailbox.owns(ticket.session, owner) => return Err("目录会话已转移，未读取旧窗口的详情".into()),
                DirectoryCommand::SelectVisibleRow {ticket,..} | DirectoryCommand::FocusFile {ticket,..}
                    if !self.mailbox.owns(ticket.session,owner)=>return Err("Selection session transferred; old owner refused".into()),
                DirectoryCommand::Close(session) => self.mailbox.close(*session, owner)?,
                _ => {}
            }
        }
        if let DirectoryCommand::Rebind {
            previous, bound, ..
        } = &command
        {
            // External search has no legacy index to relocate. The ordinary
            // directory actor below still receives the full verified Rebind.
            // Do not let a deliberately disabled index veto normal Refresh.
            if !self.index.is_external_only() {
                self.index.send(fm_index::Command::Relocate {
                    previous: previous.clone(),
                    bound: bound.clone(),
                })?;
            }
        }
        let (session, open, close) = match &command {
            DirectoryCommand::FileOperationChanged { .. } => return Err("File operation receipts belong to the local directory actor".into()),
            DirectoryCommand::Close(s) => (*s, false, true),
            DirectoryCommand::Open { ticket, .. } => (ticket.session, true, false),
            DirectoryCommand::FolderSizeValidatePending { binding, .. } | DirectoryCommand::FolderSizeCandidates { binding, .. } => (binding.ticket.session, false, false),
            DirectoryCommand::FolderSizeOrder { publication, .. } => (publication.binding.ticket.session, false, false),
            DirectoryCommand::Rebind { ticket, .. }
            | DirectoryCommand::Refresh { ticket, .. }
            | DirectoryCommand::Options { ticket, .. }
            | DirectoryCommand::Expand { ticket, .. }
            | DirectoryCommand::ExpandObserved { ticket, .. }
            | DirectoryCommand::Page { ticket, .. }
            | DirectoryCommand::Anchor { ticket, .. }
            | DirectoryCommand::Select { ticket, .. }
            | DirectoryCommand::FocusFile { ticket, .. }
            | DirectoryCommand::AlphabetJump { ticket, .. } | DirectoryCommand::Diagnostics { ticket, .. }
            | DirectoryCommand::Compare { ticket, .. }
            | DirectoryCommand::Details { ticket, .. }
            | DirectoryCommand::Capture { ticket, .. }
            | DirectoryCommand::CaptureSelection { ticket, .. }
            | DirectoryCommand::SelectVisibleRow { ticket, .. }
            | DirectoryCommand::ToggleVisibleRow { ticket, .. }
            | DirectoryCommand::CaptureOpenDirectory { ticket, .. }
            | DirectoryCommand::CaptureMemory { ticket, .. }
            | DirectoryCommand::RestoreSelectionMemory { ticket, .. }
            | DirectoryCommand::RestoreMemory { ticket, .. } => (ticket.session, false, false),
        };
        let mut searches = self.searches.lock().map_err(|e| e.to_string())?;
        if open || close {
            if searches.remove(&session) {
                let _ = self
                    .index
                    .send(fm_index::Command::Directory(DirectoryCommand::Close(
                        session,
                    )));
            }
        }
        if searches.contains(&session) {
            if matches!(command, DirectoryCommand::FocusFile { .. }) {
                return Err("File focus requires an ordinary directory".into());
            }
            if matches!(command, DirectoryCommand::Compare { .. }) {
                return Err("Folder comparison requires an ordinary directory".into());
            }
            #[cfg(all(windows,feature="experimental-native-filename-index"))]
            if lertaro_query::configured() && matches!(&command,DirectoryCommand::SelectVisibleRow{..}) {return self.index.send(fm_index::Command::Directory(command));}
            if let DirectoryCommand::SelectVisibleRow{reply,..}=command {
                let _=reply.try_send(Err("Bound selection intent belongs to a directory panel".into()));
                return Err("Bound selection intent belongs to a directory panel".into());
            }
            if let DirectoryCommand::FolderSizeOrder {reply,..}=command {let _=reply.try_send(Err("Folder-size ordering requires a directory".into()));return Err("Folder-size ordering requires a directory".into());}
            if let DirectoryCommand::FolderSizeValidatePending{reply,..}=command {
                let _=reply.try_send(Err("Folder-size validation requires a directory, not search".into()));
                return Err("Folder-size validation requires a directory, not search".into());
            }
            if let DirectoryCommand::FolderSizeCandidates {reply,..}=command {
                let _=reply.try_send(Err("Folder-size discovery requires a directory, not search".into()));
                return Err("Folder-size discovery requires a directory, not search".into());
            }
            if let DirectoryCommand::ExpandObserved { reply, .. } = command {
                // Disconnect only this request's completion; search state is unchanged.
                drop(reply);
                return Err("Observed expansion requires a live directory panel, not a search session".into());
            }
            self.index.send(fm_index::Command::Directory(command))
        } else {
            self.directory.send(command)
        }
    }
}
pub struct DirectoryRuntime {
    pub client: DirectoryClient,
    pub reply: SyncSender<DirectoryUpdate>,
    pub rx: PanelReceiver,
    _owner: panel_mailbox::Owner,
}
impl DirectoryRuntime {
    pub fn event_listener(&self) -> RuntimeEventListener {
        self._owner.wake.listener()
    }

    pub fn wake_handle(&self) -> RuntimeWakeHandle {
        self._owner.wake.clone()
    }

    pub fn new() -> Result<Self, String> {
        let mut client = SHARED_DIRECTORY
            .get_or_init(|| {
                let root = data_directory().join("directories-v2");
                // Never touch a different process's cache or live database. Crash remnants remain bounded.
                let client =
                    DirectoryClient::start(root.join(format!("process-{}", std::process::id())))?;
                client.index.attach_remote_reads()?;
                Ok(client)
            })
            .clone()?;
        let owner = client.mailbox.owner()?;
        client.owner = Some(owner.id);
        let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
        let rx = PanelReceiver::new(client.mailbox.clone(), owner.id, rx);
        Ok(Self {
            client,
            reply,
            rx,
            _owner: owner,
        })
    }
}
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    thread,
};

pub struct Session {
    pub id: u64,
    generations: [u64; 3],
    cancellations: [Cancel; 3],
    pub directory: PathBuf,
    pub state: LoadState,
}
impl Session {
    pub fn new(id: u64, directory: PathBuf) -> Self {
        Self {
            id,
            generations: [0; 3],
            cancellations: std::array::from_fn(|_| Cancel::default()),
            directory,
            state: LoadState::Unknown,
        }
    }
    fn index(lane: Lane) -> usize {
        match lane {
            Lane::Directory => 0,
            Lane::Query => 1,
            Lane::Preview => 2,
        }
    }
    pub fn begin(&mut self, lane: Lane) -> (Ticket, Cancel) {
        let i = Self::index(lane);
        self.cancellations[i].cancel();
        self.cancellations[i] = Cancel::default();
        self.generations[i] += 1;
        (
            Ticket {
                session: self.id,
                lane,
                generation: self.generations[i],
            },
            self.cancellations[i].clone(),
        )
    }
    /// Reserve no authority and change no visible state. The experimental pane
    /// commits this ticket only after the destination's typed admission succeeds.
    #[cfg(all(windows, feature = "experimental-compact-index"))]
    pub fn propose_next(&self, lane: Lane) -> Result<Ticket, &'static str> {
        let generation = self.generations[Self::index(lane)].checked_add(1)
            .ok_or("session generation exhausted")?;
        Ok(Ticket { session: self.id, lane, generation })
    }
    /// Reject stale/foreign proposals without cancelling the current projection.
    /// This is a UI generation transition, not filesystem access authorization.
    #[cfg(all(windows, feature = "experimental-compact-index"))]
    pub fn commit_proposed(&mut self, ticket: Ticket) -> Result<Cancel, &'static str> {
        if self.propose_next(ticket.lane)? != ticket {
            return Err("stale or foreign session proposal");
        }
        let i = Self::index(ticket.lane);
        self.cancellations[i].cancel();
        self.cancellations[i] = Cancel::default();
        self.generations[i] = ticket.generation;
        Ok(self.cancellations[i].clone())
    }
    pub fn accepts(&self, t: Ticket) -> bool {
        t.session == self.id
            && self.generations[Self::index(t.lane)] == t.generation
            && !self.cancellations[Self::index(t.lane)].is_cancelled()
    }
    pub fn cancel(&self, lane: Lane) {
        self.cancellations[Self::index(lane)].cancel();
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        for c in &self.cancellations {
            c.cancel();
        }
    }
}

#[derive(Clone, Debug)]
pub struct LocationChange {
    pub source: LocatedFile,
    pub destination: Option<LocatedFile>,
}
pub fn location_changes(report: &FileReport) -> Vec<LocationChange> {
    report
        .items
        .iter()
        .filter(|i| matches!(i.state, ItemState::Complete))
        .filter_map(|i| {
            let source = i.source.clone()?;
            match report.command {
                FileCommand::Rename { .. }
                | FileCommand::BatchRename { .. }
                | FileCommand::Transfer(OperationKind::Move) => Some(LocationChange {
                    source,
                    destination: i.destination.clone(),
                }),
                FileCommand::Recycle | FileCommand::DeleteNetwork { .. } | FileCommand::DeletePermanent => Some(LocationChange {
                    source,
                    destination: None,
                }),
                FileCommand::Undo | FileCommand::Redo => Some(LocationChange {
                    source,
                    destination: if i.source_removed {
                        i.destination.clone()
                    } else {
                        None
                    },
                }),
                _ => None,
            }
        })
        .collect()
}
/// Merge confirmed transaction relocations before recycle-step invalidations.
/// Call with the exact snapshot paired with this terminal report.
pub fn history_location_changes(
    report: &FileReport,
    history: &fm_operations::coordinator::history::HistorySnapshot,
) -> Vec<LocationChange> {
    let mut changes = location_changes(report);
    if history.outcome_unknown
        || report
            .items
            .iter()
            .any(|i| matches!(i.state, ItemState::OutcomeUnknown(_)))
    {
        return changes;
    }
    if let Some(entry) = history
        .recent
        .iter()
        .rev()
        .find(|e| e.report.operation == report.operation)
    {
        for relocation in &entry.relocations {
            changes.retain(|change| change.source.id != relocation.source.id);
            changes.push(LocationChange {
                source: relocation.source.clone(),
                destination: Some(relocation.destination.clone()),
            });
        }
    }
    changes
}

pub fn resolve_root(
    file: LocatedFile,
    changes: &[LocationChange],
) -> Result<LocatedFile, String> {
    resolve_root_observed(file,changes,None)
}
fn resolve_root_observed(
    mut file:LocatedFile,changes:&[LocationChange],trace:Option<&root_binding_diagnostics::Trace>,
)->Result<LocatedFile,String> {
    // A receipt describes simultaneous source locations. Match the original once:
    // applying A->B then B->A sequentially would undo a batch name exchange.
    let exact = changes.iter().find(|c| c.source.id == file.id);
    let ancestor = changes
        .iter()
        .filter_map(|c| {
            let file_parts = file.path.components().collect::<Vec<_>>();
            let source_parts = c.source.path.components().collect::<Vec<_>>();
            (file_parts.len() >= source_parts.len()
                && file_parts.iter().zip(&source_parts).all(|(a, b)| {
                    a.as_os_str().to_string_lossy().to_lowercase()
                        == b.as_os_str().to_string_lossy().to_lowercase()
                }))
            .then(|| {
                (
                    c,
                    source_parts.len(),
                    file_parts[source_parts.len()..].iter().collect::<PathBuf>(),
                )
            })
        })
        .max_by_key(|(_, depth, _)| *depth);
    if let Some((change, relative)) = exact
        .map(|c| (c, None))
        .or_else(|| ancestor.map(|(c, _, p)| (c, Some(p))))
    {
        let destination = change
            .destination
            .as_ref()
            .ok_or("目录已回收或撤销创建；此标签不可用，保留原身份等待恢复")?;
        if let Some(relative) = relative {
            let target=destination.path.join(relative);
            let located = fm_platform_windows::locate(&target)
                .map_err(|e|root_binding_diagnostics::native(trace,"binding.locate_moved",&target,e))?;
            if located.id != file.id {
                return Err("子目录跨卷后身份改变；此标签不可用，请明确重新打开新位置".into());
            }
            file = located;
        } else {
            file = destination.clone();
        }
    }
    fm_platform_windows::verify(&file)
        .map_err(|e|root_binding_diagnostics::native(trace,"binding.verify",&file.path,e))?;
    Ok(file)
}
#[cfg(test)]
mod location_tests {
    use super::*;
    #[test]
    fn opened_roots_follow_rename_descendant_and_undo_but_reject_replacement() {
        let parent = std::env::temp_dir().join(format!(
            "fm-m4-binding-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(parent.join("before/child")).unwrap();
        let source = fm_platform_windows::locate(&parent.join("before")).unwrap();
        let child = fm_platform_windows::locate(&parent.join("before/child")).unwrap();
        std::fs::rename(&source.path, parent.join("after")).unwrap();
        let destination = fm_platform_windows::locate(&parent.join("after")).unwrap();
        let changes = [LocationChange {
            source: source.clone(),
            destination: Some(destination.clone()),
        }];
        assert_eq!(resolve_root(source.clone(), &changes).unwrap(), destination);
        let followed = resolve_root(child.clone(), &changes).unwrap();
        assert_eq!(followed.id, child.id);
        assert!(followed.path.ends_with("after/child"));
        assert!(
            resolve_root(
                followed.clone(),
                &[LocationChange {
                    source: destination.clone(),
                    destination: None
                }]
            )
            .is_err()
        );
        std::fs::rename(&destination.path, &source.path).unwrap();
        assert_eq!(
            resolve_root(
                followed,
                &[LocationChange {
                    source: destination,
                    destination: Some(source.clone())
                }]
            )
            .unwrap(),
            child
        );
        std::fs::rename(&child.path, parent.join("kept-old-child")).unwrap();
        std::fs::create_dir(&child.path).unwrap();
        assert!(resolve_root(child, &[]).is_err());
        let absolute = parent.canonicalize().unwrap();
        assert!(absolute.starts_with(std::env::temp_dir().canonicalize().unwrap()));
        std::fs::remove_dir_all(absolute).unwrap();
    }
}
pub enum Event {
    BatchPreview {
        request: u64,
        generation: u64,
        result: Result<RenamePlan, String>,
    },
    System(SystemReport),
    Media {
        ticket: Ticket,
        status: MediaStatus,
        pixels: Option<PreviewPixels>,
    },
    RootBinding {
        ticket: Ticket,
        result: Result<LocatedFile, String>,
    },
    Preview {
        catalog: Option<PreviewCatalog>,
        animation: Option<fm_preview::Animation>,
        image_source: Option<fm_preview::image_region::Source>,
        pdf_page_size: Option<(f32, f32)>,
        document: Option<std::sync::Arc<preview_model::markdown::Document>>,
        ticket: Ticket,
        text: UiText,
        pixels: Option<PreviewPixels>,
        pages: Option<u32>,
        page: u32,
    },
    DecoderMetrics(DecoderMetrics),
    PdfContent { ticket: Ticket, result: Result<PdfContent,String> },
    Progress(OperationProgress),
    Operation {
        id: u64,
        results: Vec<OperationResult>,
    },
    Conflict(FileConflict),
    ExternalPrepared { id: u64, result: Result<external_operation::Prepared, String> },
    ExternalFinished { id: u64, result: Result<fm_operations::coordinator::history::HistorySnapshot, String> },
    HistoryReviewed {
        generation: u64,
        result: Result<Vec<(PathBuf, fm_operations::coordinator::history::RecoveryReview)>, String>,
    },
    HistoryChecked { epoch: u64, checks: fm_operations::coordinator::history_availability::HistoryChecks },
    HistoryResumed {
        generation: u64,
        result: Result<Arc<std::sync::Mutex<fm_operations::coordinator::Coordinator>>, String>,
        continuing: bool,
    },
    OperationEffects(fm_operations::preferences::Effects),
    FileOperation {
        report: FileReport,
        history: fm_operations::coordinator::history::HistorySnapshot,
    },
}
fn send(tx: &RuntimeEventSender, mut event: Event, cancel: &Cancel) -> bool {
    loop {
        if cancel.is_cancelled() {
            return false;
        }
        match tx.try_send(event) {
            Ok(()) => return true,
            Err(TrySendError::Disconnected(_)) => return false,
            Err(TrySendError::Full(e)) => {
                event = e;
                thread::park_timeout(std::time::Duration::from_millis(5));
            }
        }
    }
}
// Modeless Windows property sheets may remain open for hours. Never let them
// monopolise the bounded command workers required by Open, Reveal or Copy Path.
#[derive(Default)]
struct SystemSlots { commands: Arc<AtomicUsize>, sheets: Arc<AtomicUsize> }
impl SystemSlots {
    fn claim(&self, cmd: SystemCommand) -> Result<Permit, &'static str> {
        let (pool,busy) = if cmd == SystemCommand::Properties {
            (&self.sheets,"已有两张属性窗口正在打开或显示，请先关闭一张")
        } else {
            (&self.commands,"系统命令暂忙（最多两个）")
        };
        pool.fetch_update(Ordering::AcqRel,Ordering::Acquire,|n|(n<2).then_some(n+1))
            .map(|_|Permit(Arc::clone(pool))).map_err(|_|busy)
    }
}
#[cfg(test)] mod native_property_slots_tests {
    use super::*;
    #[test] fn visible_sheets_never_starve_open_or_clipboard() {
        let s=SystemSlots::default();
        let a=s.claim(SystemCommand::Properties).unwrap(); let _b=s.claim(SystemCommand::Properties).unwrap();
        assert!(s.claim(SystemCommand::Properties).is_err());
        let _c=s.claim(SystemCommand::Open).unwrap(); let d=s.claim(SystemCommand::CopyPath).unwrap();
        assert!(s.claim(SystemCommand::Reveal).is_err());
        drop(a); assert!(s.claim(SystemCommand::Properties).is_ok()); assert!(s.claim(SystemCommand::Reveal).is_err());
        drop(d); assert!(s.claim(SystemCommand::Reveal).is_ok());
    }
}
struct Permit(Arc<AtomicUsize>);
impl Drop for Permit {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}
pub type SystemPreflight = Box<dyn FnOnce(&Cancel) -> Result<(), String> + Send>;

pub struct Runtime {
    tx: RuntimeEventSender,
    pub rx: Receiver<Event>,
    operation: Option<Cancel>,
    file_progress: Option<Arc<std::sync::Mutex<operation_progress::Tracker>>>,
    copy_pause: Option<fm_operations::copy_control::CopyControl>,
    external_read_pause: Option<PauseGuard>,
    shutting_down: bool,
    workers: Arc<AtomicUsize>,
    rebind_workers: Arc<AtomicUsize>,
    coordinator: Option<Arc<std::sync::Mutex<fm_operations::coordinator::Coordinator>>>,
    operation_scope: Option<fm_operations::coordinator::ExecutionScope>,
    conflict_reply: Option<SyncSender<operation_policy::ConflictReply>>,
    history_probe: history_check_runtime::State,
}
impl Runtime {
    /// Subscribe once, then await Activity and drain `rx.try_recv()` in the UI.
    /// This listener does not borrow Runtime and can live in an executor task.
    pub fn event_listener(&self) -> RuntimeEventListener {
        self.tx.wake_handle().listener()
    }
    /// Share with native callbacks or explicit cancellation routes to wake the
    /// same consumer. A bare Cancel flag change is not itself an Event; workers
    /// additionally wake when they exit, including without a terminal payload.
    pub fn wake_handle(&self) -> RuntimeWakeHandle {
        self.tx.wake_handle()
    }
    pub fn batch_preview(
        &self,
        request: u64,
        generation: u64,
        sources: Vec<LocatedFile>,
        rule: RenameRule,
        cancel: Cancel,
    ) -> Result<(), String> {
        let permit = self.permit().ok_or("预览后台暂忙，等待现有读取结束")?;
        let tx = self.tx.clone();
        thread::Builder::new()
            .name("fm-batch-preview".into())
            .spawn(move || {
                let _permit = permit;
                let result = fm_operations::batch::preview(&sources, rule, &cancel);
                let _ = send(
                    &tx,
                    Event::BatchPreview {
                        request,
                        generation,
                        result,
                    },
                    &cancel,
                );
            })
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    pub fn new() -> Self {
        let (tx, rx) = runtime_events::channel(RESPONSE_QUEUE);
        Self {
            tx,
            rx,
            operation: None,
            file_progress: None,
            copy_pause: None,
            external_read_pause: None,
            shutting_down: false,
            workers: {
                static SHARED: std::sync::OnceLock<Arc<AtomicUsize>> = std::sync::OnceLock::new();
                SHARED.get_or_init(|| Arc::new(AtomicUsize::new(0))).clone()
            },
            rebind_workers: {
                static SHARED_REBIND: std::sync::OnceLock<Arc<AtomicUsize>> = std::sync::OnceLock::new();
                SHARED_REBIND.get_or_init(|| Arc::new(AtomicUsize::new(0))).clone()
            },
            coordinator: None,
            operation_scope: None,
            conflict_reply: None,
            history_probe: Default::default(),
        }
    }
    fn permit(&self) -> Option<Permit> {
        if self.shutting_down {return None;}
        self.workers
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < 4).then_some(n + 1)
            })
            .ok()
            .map(|_| Permit(self.workers.clone()))
    }
    /// Dedicated bounded permit pool for root identity rebinds so previews,
    /// properties, or system open workers can never starve split-pane directory
    /// rebinds into transient failure.
    fn rebind_permit(&self) -> Option<Permit> {
        if self.shutting_down { return None; }
        for attempt in 0..16 {
            if let Ok(_) = self.rebind_workers.fetch_update(
                Ordering::AcqRel,
                Ordering::Acquire,
                |n| (n < 8).then_some(n + 1),
            ) {
                return Some(Permit(self.rebind_workers.clone()));
            }
            if attempt + 1 < 16 {
                thread::sleep(std::time::Duration::from_millis(15));
            }
        }
        None
    }
    /// Captured read-only system commands share the application hub; query has no execution dependency.
    pub fn system(
        &self,
        request: SystemRequest,
        roots: Vec<PathBuf>,
        owner: isize,
        cancel: Cancel,
    ) -> Result<(), String> {
        self.system_checked(request, roots, owner, cancel, None)
    }

    pub fn system_checked(
        &self,
        request: SystemRequest,
        roots: Vec<PathBuf>,
        owner: isize,
        cancel: Cancel,
        preflight: Option<SystemPreflight>,
    ) -> Result<(), String> {
        if self.shutting_down {return Err("Application shutdown has stopped new commands".into());}
        request.validate()?;
        static SLOTS: std::sync::OnceLock<SystemSlots> = std::sync::OnceLock::new();
        let permit = SLOTS.get_or_init(SystemSlots::default).claim(request.command)?;
        let scope = self.system_scope(roots);
        let tx = self.tx.clone();
        thread::Builder::new()
            .name("fm-system-command".into())
            .spawn(move || {
                let _permit = permit;
                if fm_contracts::directory_timing::enabled() {fm_contracts::directory_timing::emit("system_worker_started",std::path::Path::new(""),serde_json::json!({"request":request.id,"session":request.session}));}
                let timing=fm_contracts::directory_timing::Span::new("system_validate_execute",std::path::Path::new(""));
                let check = preflight.map_or(Ok(()), |check| check(&cancel));
                let outcome = if cancel.is_cancelled() {
                    SystemOutcome::Cancelled
                } else if let Err(error) = check {
                    SystemOutcome::Failed(error)
                } else {
                    match request.command {
                        SystemCommand::Explorer => {
                            fm_platform_windows::shell_commands::features::execute_explorer_scoped(
                                &request, &scope, &cancel,
                            )
                        }
                        SystemCommand::Terminal => {
                            fm_platform_windows::shell_commands::features::execute_terminal_scoped(
                                &request, &scope, &cancel,
                            )
                        }
                        SystemCommand::OpenWith => {
                            fm_platform_windows::shell_commands::features::execute_open_with_scoped(
                                owner, &request, &scope, &cancel,
                            )
                        }
                        _ => fm_platform_windows::shell_commands::execute_scoped(
                            owner, &request, &scope, &cancel,
                        ),
                    }
                };
                // All validation leases have been released before any bounded reply wait.
                drop(timing);
                if fm_contracts::directory_timing::enabled() {fm_contracts::directory_timing::emit("system_worker_finished",std::path::Path::new(""),serde_json::json!({"request":request.id,"session":request.session}));}
                let _ = send(
                    &tx,
                    Event::System(SystemReport { request, outcome }),
                    &Cancel::default(),
                );
            })
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    pub fn rebind(
        &self,
        mut requests: Vec<(Ticket, LocatedFile, Cancel)>,
        changes: Vec<LocationChange>,
    ) -> Result<(), String> {
        let permit = self.rebind_permit().ok_or("目录身份验证后台暂忙")?;
        let tx = self.tx.clone();
        thread::Builder::new()
            .name("fm-root-bindings".into())
            .spawn(move || {
                let _permit = permit;
                requests.sort_by_key(|(_, file, _)| file_reads().paused(&file.path, false));
                for (ticket, file, cancel) in requests {
                    if cancel.is_cancelled() { continue; }
                    let trace=root_binding_diagnostics::Trace::new(ticket,&file);
                    trace.start();
                    let result = loop {
                        let read = match file_reads().enter_after_pause(&file.path, false, &cancel) {
                            Ok(read) => read,
                            Err(message) => {
                                trace.event("binding.read_admission",&file.path,
                                    serde_json::json!({"origin":"product","raw_os_error":null,"message":message}));
                                break Err(message);
                            }
                        };
                        let result = resolve_root_observed(file.clone(), &changes, Some(&trace));
                        if !read.cancel.is_cancelled() || cancel.is_cancelled() { break result; }
                    };
                    if cancel.is_cancelled() { continue; }
                    trace.finish(&result);
                    let delivered = send(
                        &tx,
                        Event::RootBinding { ticket, result },
                        &cancel,
                    );
                    trace.event("binding_reply_sent",&trace.captured_path(),serde_json::json!({"delivered":delivered}));
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    pub fn preview(&self, file: LocatedFile, ticket: Ticket, cancel: Cancel) -> Result<(), String> {
        self.preview_at(file, ticket, cancel, 0)
    }
    pub fn preview_at(
        &self,
        file: LocatedFile,
        ticket: Ticket,
        cancel: Cancel,
        page: u32,
    ) -> Result<(), String> {
        self.preview_at_with_options(file, ticket, cancel, page, PdfPreviewOptions::default())
    }
    pub fn preview_at_with_options(
        &self, file: LocatedFile, ticket: Ticket, cancel: Cancel, page: u32, options: PdfPreviewOptions,
    ) -> Result<(), String> {
        let Some(permit) = self.permit() else {
            return Err("后台任务繁忙，请稍后重新选择".into());
        };
        let read = file_reads().enter(&file.path, false, &cancel)?;
        let cancel = read.cancel.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let _permit = permit;
            let payload = fm_preview::read_at_with_options(&file, &cancel, page, options, &mut |m| {
                observe_decoder(m.clone());
                let _ = tx.try_send(Event::DecoderMetrics(m));
            })
            .unwrap_or_else(|e| fm_preview::Payload { image_source:None,
                catalog: None,
                animation: None,
                pdf_page_size: None,
                document: None,
                text: UiText::with("预览不可用：{e}", &[("e", fm_preview::error_text(&e))]),
                pixels: None,
                pages: None,
                page: 0,
            });
            drop(read); // All source leases and decoder children have terminated.
            send(
                &tx,
                Event::Preview {
                    catalog: payload.catalog,
                    animation: payload.animation,
                    image_source: payload.image_source,
                    pdf_page_size: payload.pdf_page_size,
                    document: payload.document,
                    ticket,
                    text: payload.text,
                    pixels: payload.pixels,
                    pages: payload.pages,
                    page: payload.page,
                },
                &cancel,
            );
        });
        Ok(())
    }
    pub fn pdf_content(&self,file:LocatedFile,revision:u64,ticket:Ticket,cancel:Cancel,operation:PdfContentOperation)->Result<(),String>{
        let permit=self.permit().ok_or("background preview workers busy")?;
        let read=file_reads().enter(&file.path,false,&cancel)?;
        let cancel=read.cancel.clone();let tx=self.tx.clone();
        thread::spawn(move||{
            let _permit=permit;
            let result=fm_preview::pdf_content::read(&file,revision,operation,&cancel,&mut|m|{
                observe_decoder(m.clone());let _=tx.try_send(Event::DecoderMetrics(m));
            }).map_err(|e|e.to_string());
            drop(read);
            send(&tx,Event::PdfContent{ticket,result},&cancel);
        });
        Ok(())
    }
    pub fn media(
        &self,
        file: LocatedFile,
        ticket: Ticket,
        cancel: Cancel,
        volume: f64,
        muted: bool,
        play_on_open: bool,
    ) -> Result<fm_preview::media::Handle, String> {
        let permit = self.permit().ok_or("后台媒体任务繁忙")?;
        let read = file_reads().enter(&file.path, false, &cancel)?;
        let cancel = read.cancel.clone();
        let (handle, commands) = fm_preview::media::channel(cancel.clone());
        let tx = self.tx.clone();
        thread::Builder::new()
            .name("fm-media-broker".into())
            .spawn(move || {
                let _permit = permit;
                let mut metrics = None;
                let mut last_phase = None;
                let mut last_applied = 0;
                let result = fm_preview::media::run(
                    file,
                    volume,
                    muted,
                    play_on_open,
                    commands,
                    &cancel,
                    |update| {
                        let reliable = last_phase != Some(update.status.phase)
                            || update.status.command_sequence > last_applied;
                        last_phase = Some(update.status.phase);
                        last_applied = update.status.command_sequence;
                        let event = Event::Media {
                            ticket,
                            status: update.status,
                            pixels: update.pixels,
                        };
                        if reliable {
                            send(&tx, event, &cancel)
                        } else {
                            match tx.try_send(event) {
                                Ok(()) | Err(TrySendError::Full(_)) => !cancel.is_cancelled(),
                                Err(_) => false,
                            }
                        }
                    },
                    |m| metrics = Some(m),
                );
                drop(read); // Native child and its handles have exited before file operations can proceed.
                if let Some(metrics) = metrics {
                    observe_decoder(metrics.clone());
                    let _ = send(&tx, Event::DecoderMetrics(metrics), &Cancel::default());
                }
                if let Err(e) = result {
                    let status = MediaStatus {
                        phase: MediaPhase::Failed,
                        command_sequence: 0,
                        position_ms: 0,
                        duration_ms: 0,
                        width: 0,
                        height: 0,
                        has_audio: false,
                        encoding: None,
                        can_seek: false,
                        volume,
                        muted,
                        error: Some(e.to_string().chars().take(512).collect()),
                    };
                    let _ = send(
                        &tx,
                        Event::Media {
                            ticket,
                            status,
                            pixels: None,
                        },
                        &cancel,
                    );
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(handle)
    }
    pub fn operate(&mut self, intent: OperationIntent, sample_root: PathBuf) -> Result<(), String> {
        self.operate_in_samples(intent, vec![sample_root])
    }
    pub fn operate_in_samples(
        &mut self,
        intent: OperationIntent,
        sample_roots: Vec<PathBuf>,
    ) -> Result<(), String> {
        self.operate_request(intent.into(), sample_roots)
    }
    pub fn operate_request(
        &mut self,
        request: FileRequest,
        sample_roots: Vec<PathBuf>,
    ) -> Result<(), String> {
        self.operate_request_with_preferences(request, sample_roots, Default::default(), None)
    }
    /// Latest typed file-operation data; no UI layout, I/O or command side effects.
    pub fn file_operation_progress(&self) -> Option<FileOperationProgress> {
        let mut value=self.file_progress.as_ref()?.lock().unwrap_or_else(|e|e.into_inner()).snapshot();
        if let Some(copy)=&self.copy_pause {copy_pause_runtime::apply(&mut value,copy.snapshot());}
        Some(value)
    }
    pub fn operation_finished(&mut self) {
        self.external_read_pause = None;
        self.operation = None;
        self.conflict_reply = None;
    }
    pub fn resolve_conflict(&self, choice: ConflictChoice) -> Result<(), String> {
        self.resolve_conflict_with_scope(choice, false)
    }
    pub fn resolve_conflict_with_scope(
        &self,
        choice: ConflictChoice,
        apply_to_remaining: bool,
    ) -> Result<(), String> {
        self.conflict_reply
            .as_ref()
            .ok_or("no pending operation")?
            .try_send(operation_policy::ConflictReply { choice, apply_to_remaining })
            .map_err(|e| e.to_string())
    }
    pub fn begin_shutdown(&mut self) {self.shutting_down=true;self.cancel_operation();self.tx.wake_handle().notify();}
    pub fn is_shutting_down(&self)->bool {self.shutting_down}
    pub fn resume_after_shutdown_cancel(&mut self) {self.shutting_down=false;}
    pub fn cancel_operation(&self) {
        if let Some(c) = &self.operation {
            if let Some(progress)=&self.file_progress {progress.lock().unwrap_or_else(|e|e.into_inner()).request_cancel();}
            c.cancel();
            if let Some(copy)=&self.copy_pause {copy.wake();}
            self.tx.wake_handle().notify();
        }
    }
    pub fn capture(
        id: u64,
        origin: CommandOrigin,
        kind: OperationKind,
        sources: Vec<LocatedFile>,
        target: &Path,
    ) -> Result<OperationIntent, String> {
        if sources.len() > DIRECTORY_OPERATION_LIMIT {
            return Err(format!(
                "operation limit {DIRECTORY_OPERATION_LIMIT}; no partial execution"
            ));
        }
        if sources
            .iter()
            .map(|s| s.path.as_os_str().len() * 6 + 128)
            .sum::<usize>()
            > MAX_FRAME_BYTES
        {
            return Err("captured sources exceed bounded message; no partial execution".into());
        }
        Ok(OperationIntent {
            id,
            origin,
            kind,
            sources,
            target: fm_platform_windows::locate(target).map_err(|e| e.to_string())?,
        })
    }
}
impl Default for Runtime {
    fn default() -> Self {
        Self::new()
    }
}
impl Drop for Runtime {
    fn drop(&mut self) {
        self.tx.wake_handle().close();
        self.cancel_operation();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shutdown_cancels_existing_operation_and_blocks_new_read_admission() {
        let mut runtime=Runtime::new();let cancel=Cancel::default();
        runtime.operation=Some(cancel.clone());runtime.begin_shutdown();
        assert!(cancel.is_cancelled());assert!(runtime.is_shutting_down());assert!(runtime.permit().is_none());
        runtime.resume_after_shutdown_cancel();assert!(!runtime.is_shutting_down());
    }
    #[test]
    fn shutdown_rejects_system_and_shell_admission_before_validation_or_disk_work() {
        let mut runtime=Runtime::new();runtime.begin_shutdown();
        let request=SystemRequest{schema:0,id:1,origin:CommandOrigin::Accessibility,session:1,command:SystemCommand::Open,files:vec![]};
        assert_eq!(runtime.system(request,vec![],0,Cancel::default()).unwrap_err(),"Application shutdown has stopped new commands");
        assert_eq!(runtime.reserve_external(1,vec![],vec![]).unwrap_err(),"Application shutdown has stopped new Shell operations");
        assert!(runtime.operation.is_none()&&runtime.coordinator.is_none());
    }
    #[test]
    fn worker_budget_releases_on_drop() {
        let r = Runtime::new();
        let permits: Vec<_> = (0..4).map(|_| r.permit().unwrap()).collect();
        assert!(r.permit().is_none());
        assert!(
            Runtime::new().permit().is_none(),
            "worker budget is shared across windows"
        );
        drop(permits);
        assert!(r.permit().is_some());
    }
    #[test]
    fn rebind_budget_is_not_starved_by_general_workers() {
        let r = Runtime::new();
        let general: Vec<_> = (0..4).map(|_| r.permit().unwrap()).collect();
        assert!(r.permit().is_none());
        let rebind_guard = r.rebind_permit();
        assert!(rebind_guard.is_some(), "rebind must never be starved by saturated preview/system workers");
        drop(rebind_guard);
        drop(general);
    }
    #[test]
    fn generations_are_independent_and_sessions_isolated() {
        let mut s = Session::new(1, PathBuf::new());
        let (d, _) = s.begin(Lane::Directory);
        let (q, _) = s.begin(Lane::Query);
        assert!(s.accepts(d));
        s.begin(Lane::Query);
        assert!(!s.accepts(q));
        assert!(s.accepts(d));
        let other = Session::new(2, PathBuf::new());
        assert!(!other.accepts(d));
        s.cancel(Lane::Directory);
        assert!(!s.accepts(d));
    }
}

pub fn media_worker() -> i32 {
    fm_preview::media::worker()
}
pub fn is_media(path: &std::path::Path) -> bool {
    fm_preview::is_media(path)
}

/// After GPUI returns, give the own read-only worker and directory actor a bounded graceful shutdown.
pub fn shutdown_index_background() {
    fm_preview::decoder::shutdown_workers();
    if let Some(Ok(client)) = SHARED_DIRECTORY.get() {
        client.index.shutdown();
        client.directory.shutdown_and_wait(std::time::Duration::from_secs(3));
        let end = std::time::Instant::now() + std::time::Duration::from_secs(7);
        while client.index_pid() != 0 && std::time::Instant::now() < end {
            std::thread::park_timeout(std::time::Duration::from_millis(10));
        }
    }
}


#[cfg(test)]
mod disclosure_route_r2_tests {
    use super::*;
    use std::time::{Duration, Instant};
    fn fixture() -> (DirectoryClient, PathBuf) {
        let base=PathBuf::from(std::env::var_os("FM_CURRENT146_TEST_ROOT").expect("explicit owned fixture root required"));
        assert!(base.is_absolute());
        let nonce=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let base=base.join(format!("disclosure-facade-r2-{}-{nonce}",std::process::id()));
        assert!(!base.exists());
        std::fs::create_dir_all(base.join("root/child")).unwrap();
        std::fs::write(base.join("root/child/leaf.txt"),b"owned R2").unwrap();
        // Broker is lazy; this nonexistent worker must never be launched by a directory request.
        let client=DirectoryClient::start_with_index(base.join("cache"),base.join("index"),base.join("must-not-launch.exe")).unwrap();
        (client,base.join("root"))
    }
    fn view(rx:&Receiver<DirectoryUpdate>,predicate:impl Fn(&ViewSummary)->bool)->ViewSummary {
        let until=Instant::now()+Duration::from_secs(6);
        loop {
            let left=until.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(),"facade View deadline");
            match rx.recv_timeout(left).expect("facade response") {
                DirectoryUpdate::View(v) if predicate(&v)=>return v,
                DirectoryUpdate::Error{message,..}=>panic!("facade actor error: {message}"),_=>{}
            }
        }
    }
    struct Close(DirectoryClient,Vec<u64>);
    impl Drop for Close {fn drop(&mut self){for session in &self.1{let _=self.0.send(DirectoryCommand::Close(*session));}self.0.index.shutdown();}}
    #[test]
    fn real_facade_routes_expand_and_observed_to_correct_directory_session() {
        let(client,root)=fixture();
        let a=Ticket{session:28101,lane:Lane::Directory,generation:1};
        let b=Ticket{session:28102,..a};let _close=Close(client.clone(),vec![a.session,b.session]);
        let mut panels=Vec::new();
        for ticket in [a,b] {
            let(reply,rx)=mpsc::sync_channel(RESPONSE_QUEUE);
            client.send(DirectoryCommand::Open{ticket,path:root.clone(),expected:None,cancel:Cancel::default(),reply}).unwrap();
            let v=view(&rx,|v|v.ticket==ticket&&v.rows==1&&!matches!(v.state,LoadState::Loading|LoadState::Unknown));
            let row=v.cached_rows.iter().find(|(_,r)|r.entry.name=="child").unwrap().1.id;
            panels.push((rx,row));
        }
        let(rx,row)=&panels[0];
        client.send(DirectoryCommand::Expand{ticket:a,row:*row,how:Expansion::One,cancel:Cancel::default()}).unwrap();
        view(rx,|v|v.ticket==a&&v.cached_rows.iter().any(|(_,r)|r.id==*row&&r.expanded));
        let(reply,done)=mpsc::sync_channel(1);
        client.send(DirectoryCommand::ExpandObserved{ticket:a,row:*row,how:Expansion::Collapse,cancel:Cancel::default(),reply}).unwrap();
        let collapsed=view(rx,|v|v.ticket==a&&v.rows==1&&v.cached_rows.iter().any(|(_,r)|r.id==*row&&!r.expanded));
        assert_eq!(done.recv_timeout(Duration::from_secs(2)).unwrap(),collapsed.revision);
        // A second session has an independent feedback receiver and still starts collapsed.
        let(other_rx,other_row)=&panels[1];let(reply,other_done)=mpsc::sync_channel(1);
        client.send(DirectoryCommand::ExpandObserved{ticket:b,row:*other_row,how:Expansion::One,cancel:Cancel::default(),reply}).unwrap();
        let expanded=view(other_rx,|v|v.ticket==b&&v.cached_rows.iter().any(|(_,r)|r.id==*other_row&&r.expanded));
        assert_eq!(other_done.recv_timeout(Duration::from_secs(2)).unwrap(),expanded.revision);
        assert_eq!(client.index_pid(),0,"directory commands must not reach the IPC worker");
    }
    #[test]
    fn real_facade_search_refusal_disconnects_own_reply_without_broker_submission() {
        let(client,_root)=fixture();let t=Ticket{session:28103,lane:Lane::Directory,generation:1};
        let _close=Close(client.clone(),vec![t.session]);
        client.searches.lock().unwrap().insert(t.session);
        let(reply,done)=mpsc::sync_channel(0);let cancel=Cancel::default();
        let result=client.send(DirectoryCommand::ExpandObserved{ticket:t,row:RowId(9),how:Expansion::One,cancel:cancel.clone(),reply});
        assert_eq!(result,Err("Observed expansion requires a live directory panel, not a search session".into()));
        assert_eq!(done.try_recv(),Err(mpsc::TryRecvError::Disconnected));
        assert!(client.searches.lock().unwrap().contains(&t.session));
        assert!(!cancel.is_cancelled());assert_eq!(client.index_pid(),0);
    }
}

#[cfg(all(test, windows))]
mod configured_wrapper_tests {
    use super::*;
    #[test]
    fn private_scope_refusal_and_real_actor_view_follow_owner_mailbox() {
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let base = std::env::temp_dir().join(format!("fm-configured-wrapper-{}-{nonce}",std::process::id()));
        std::fs::create_dir(&base).unwrap();
        let allowed = base.join("allowed"); let denied = base.join("denied");
        std::fs::create_dir(&allowed).unwrap(); std::fs::create_dir(&denied).unwrap();
        std::fs::write(allowed.join("a.txt"),b"a").unwrap();
        std::fs::write(allowed.join("z.txt"),b"z").unwrap();
        let scope = ReadScope::private(vec![allowed.clone()]).unwrap();
        // Explicit construction avoids the process-global OnceLock and real index worker.
        let mut client = DirectoryClient {
            directory: fm_directory::service::Client::start_with_tag_catalog(base.join("directory-cache"),None).unwrap(),
            index: product_index_route::IndexRoute::Legacy(fm_index::ipc::broker::Client::start_with_read_scope(base.join("index-cache"),
                base.join("never-launch-worker.exe"),None,scope.clone()).unwrap()),
            searches: Arc::new(std::sync::Mutex::new(Default::default())),
            mailbox: panel_mailbox::Mailbox::new(), owner: None, read_scope: scope,
        };
        let owner = client.mailbox.owner().unwrap(); client.owner = Some(owner.id);
        let (direct, direct_rx) = mpsc::sync_channel(RESPONSE_QUEUE);
        let receiver = PanelReceiver::new(client.mailbox.clone(),owner.id,direct_rx);
        let (dummy, dummy_rx) = mpsc::sync_channel(RESPONSE_QUEUE);
        let denied_ticket = Ticket {session:77001,lane:Lane::Directory,generation:1};
        assert!(client.open_configured(denied_ticket,denied,None,Cancel::default(),dummy.clone(),41,ViewOptions::default()).is_err());
        assert!(!client.mailbox.owns(denied_ticket.session,owner.id));
        assert!(receiver.try_recv().is_err());
        let captured = fm_platform_windows::locate(&allowed).unwrap();
        let ticket = Ticket {session:77002,lane:Lane::Directory,generation:1};
        let options = ViewOptions {descending:true,..ViewOptions::default()};
        assert_eq!(client.open_configured(ticket,allowed.clone(),Some(captured.id),Cancel::default(),dummy,42,options),Ok(true));
        let deadline = std::time::Instant::now()+std::time::Duration::from_secs(30);
        let mut found = false;
        while std::time::Instant::now()<deadline {
            match receiver.try_recv() {
                Ok(DirectoryUpdate::View(v)) if v.ticket==ticket && v.query_generation==42
                    && matches!(v.state,LoadState::Complete) => {
                    assert_eq!(v.root_file.as_ref(),Some(&captured)); assert_eq!(v.rows,2);
                    assert_eq!(v.cached_rows.first().unwrap().1.entry.file.path,allowed.join("z.txt"));
                    found=true; break;
                }
                Ok(DirectoryUpdate::Error {ticket:t,message}) if t==ticket => panic!("{message}"),
                _ => std::thread::yield_now(),
            }
        }
        let _ = client.send(DirectoryCommand::Close(ticket.session));
        client.index.shutdown();
        assert!(found,"real actor did not publish matching options/query View via owner mailbox");
        assert!(dummy_rx.try_recv().is_err(),"owned Open must replace caller reply");
        assert_eq!(client.index_pid(),0); drop(direct);
        // Own fixture retained. This is not a native join/resource-reclamation proof.
    }
}

#[cfg(all(windows,feature="experimental-compact-index"))]
pub mod compact_runtime;

#[cfg(all(windows,feature="experimental-compact-index"))]
pub mod compact_desktop_owner;
#[cfg(all(windows,feature="experimental-compact-index"))]
pub mod compact_pane;
#[cfg(all(windows,feature="experimental-compact-index"))]
mod compact_wire;

#[cfg(all(test, windows, feature = "experimental-compact-index"))]
mod experimental_session_proposal_tests {
    use super::*;
    #[test]
    fn rejected_or_stale_proposal_preserves_current_session() {
        let mut s = Session::new(91, PathBuf::from("owned-source"));
        let (old, cancel) = s.begin(Lane::Directory);
        let proposed = s.propose_next(Lane::Directory).unwrap();
        assert!(s.accepts(old)); assert!(!cancel.is_cancelled());
        let mut foreign = proposed; foreign.session += 1;
        assert!(s.commit_proposed(foreign).is_err());
        assert!(s.accepts(old)); assert!(!cancel.is_cancelled());
        let new_cancel = s.commit_proposed(proposed).unwrap();
        assert!(cancel.is_cancelled()); assert!(!s.accepts(old));
        assert!(s.accepts(proposed)); assert!(!new_cancel.is_cancelled());
        assert!(s.commit_proposed(proposed).is_err());
        assert!(s.accepts(proposed)); assert!(!new_cancel.is_cancelled());
    }
    #[test]
    fn proposal_overflow_and_other_lane_do_not_cancel_directory() {
        let mut s = Session::new(92, PathBuf::from("owned-source"));
        let (old, cancel) = s.begin(Lane::Directory);
        s.generations[Session::index(Lane::Query)] = u64::MAX;
        assert!(s.propose_next(Lane::Query).is_err());
        let preview = s.propose_next(Lane::Preview).unwrap();
        s.commit_proposed(preview).unwrap();
        assert!(s.accepts(old)); assert!(!cancel.is_cancelled());
    }
}

#[cfg(all(windows,feature="experimental-compact-hot-display"))]
pub use fm_index::compact_runtime_router::initialize_hot_diagnostics;

pub use fm_directory::alphabet_jump;
pub use fm_directory::pinyin::syllable as mandarin_syllable;
pub use fm_directory::catalog::natural as compare_natural_names;
pub use fm_directory::comparison as directory_comparison;
