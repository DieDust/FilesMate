//! Default-disabled compact durable storage, owned by a fresh-directory creator
//! or a trusted supervisor's exact recovery receipt. No arbitrary path adoption.
use crate::{capacity_runtime::{Factory,compact::{CompactPolicy,Limits,OpenMode,Opened,Work}},
    read_scope::{ReadBinding,ReadLease,ReadScope}};
use filesmate_compact_index_slice::{self as core,Store,Root,Token,SnapshotEntry,Entry,Page,Scope};
use filesmate_compact_index_slice::durable::{Namespace,Start,Terminal,GenerationToken,PublishedToken,DurableState};
use filesmate_compact_index_slice::durable_journal::{JournalSeed,JournalAdvance,MetadataRefresh,
    PublishedJournalToken,JournalWriteToken,JournalLocation};
use std::{ffi::OsStr,fs::{self,File,OpenOptions},os::windows::fs::OpenOptionsExt,
    path::{Path,PathBuf},sync::Arc};
#[path="fresh_generation_native.rs"]
mod native;
#[path="compact_recovery_owner.rs"]
mod recovery;
pub use recovery::{RecoveryReceipt,ReceiptCapture};
const MAIN:&str="compact-r6.sqlite";
#[derive(Debug)]
pub enum Failure { Admission(String), Native(rusqlite::Error), Core(core::Error) }
impl From<core::Error> for Failure {fn from(e:core::Error)->Self{Self::Core(e)}}
impl std::fmt::Display for Failure {fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{write!(f,"{self:?}")}}
impl std::error::Error for Failure {}
type Result<T>=std::result::Result<T,Failure>;
fn admit(e:impl std::fmt::Display)->Failure{Failure::Admission(e.to_string())}
fn inspect_scope(path:&Path)->std::result::Result<ReadScope,String>{
    let ReadBinding::Private{roots,..}=ReadScope::private(vec![path.to_path_buf()])?.binding() else{unreachable!()};
    ReadScope::from_binding(ReadBinding::InspectStore{version:1,cache:roots[0].clone()})
}
/// Connection is always closed before ownership/identity guards are released.
/// The private source scan capability is deliberately NOT a field of this type.
pub struct OwnedStore {
    store:Option<Store>,
    policy:Option<Arc<CompactPolicy>>,
    path:PathBuf,
    limits:Limits,
    factory:Factory,
    scope:ReadScope,
    main_lease:Arc<ReadLease>,
    main_id:fm_contracts::FileId,
    _temp_scope:ReadScope,
    _temp_lease:Arc<ReadLease>,
    _owner:Arc<ReadLease>,
    _storage:Arc<ReadLease>,
    _created:Option<File>,
    _parent_scope:ReadScope,
    _parent_lease:Arc<ReadLease>,
    failed:bool,
    identity:Option<[u8;16]>,
}
impl OwnedStore {
    pub(crate) fn limits(&self)->Limits{self.limits}
    pub(crate) fn footprint(&self)->Result<u64>{self.validate_identity()?;self.policy.as_ref().ok_or_else(||admit("closed compact owner"))?.footprint().map_err(admit)}
    /// Creates no parent directories, follows no directory aliases, and never
    /// reuses an existing child. Failed attempts preserve all created files.
    pub fn create(parent:&Path,name:&OsStr,limits:Limits)->Result<Self>{
        let mut owned=Self::reserve(parent,name,limits)?;
        owned.connect(OpenMode::ReservedEmpty)?;
        // Publish the format-6 main header before any caller can obtain a crash
        // receipt or start WAL work. Later receipt capture never checkpoints.
        owned.checkpoint()?;
        Ok(owned)
    }
    fn reserve(parent:&Path,name:&OsStr,limits:Limits)->Result<Self>{
        let parent_scope=ReadScope::private(vec![parent.to_path_buf()]).map_err(admit)?;
        let parent_lease=parent_scope.compact_parent_lease(parent).map_err(admit)?;
        let parent_id=parent_lease.inspect(parent).map_err(admit)?.file.id;
        let path=parent.join(name);
        crate::read_scope::path_shape(&path).map_err(admit)?;
        let created=native::create_directory(parent,parent_id,name).map_err(admit)?;
        let scope=inspect_scope(&path).map_err(admit)?;
        let storage=scope.store_lease(&path).map_err(admit)?.ok_or_else(||admit("persistent storage lease missing"))?;
        if storage.inspect(&path).map_err(admit)?.file.id!=fm_platform_windows::identity(&created).map_err(admit)? {
            return Err(admit("new compact directory identity changed"));
        }
        if fs::read_dir(&path).map_err(admit)?.next().is_some(){return Err(admit("new compact directory occupied"));}
        let owner=OpenOptions::new().read(true).write(true).create_new(true).share_mode(0)
            .custom_flags(0x00200000).open(path.join("owner.lock")).map_err(admit)?;
        let owner_id=fm_platform_windows::identity(&owner).map_err(admit)?;
        drop(owner);
        // An intervening lock owner causes refusal. Never create/open-if-exists
        // through the recovery helper, and never accept a replaced lock inode.
        let owner=scope.compact_owner_lease().map_err(admit)?;
        if owner.inspect(&path.join("owner.lock")).map_err(admit)?.file.id!=owner_id {
            return Err(admit("new compact owner lock identity changed"));
        }
        let temp=path.join("temp");
        let _created_temp=native::create_directory(&path,storage.inspect(&path).map_err(admit)?.file.id,OsStr::new("temp")).map_err(admit)?;
        let temp_scope=inspect_scope(&temp).map_err(admit)?;
        let temp_lease=temp_scope.store_lease(&temp).map_err(admit)?.ok_or_else(||admit("TEMP lease missing"))?;
        let reserved=OpenOptions::new().write(true).create_new(true).share_mode(3)
            .custom_flags(0x00200000).open(path.join(MAIN)).map_err(admit)?;
        let main_id=fm_platform_windows::identity(&reserved).map_err(admit)?;
        let main_lease=scope.compact_file_lease(MAIN).map_err(admit)?;
        if main_lease.inspect(&path.join(MAIN)).map_err(admit)?.file.id!=main_id{return Err(admit("compact reservation identity changed"));}
        drop(reserved);
        let factory=Factory::windows(&temp).map_err(admit)?;
        Ok(Self{store:None,policy:None,path,limits,factory,scope,main_lease:Arc::new(main_lease),main_id,
            _owner:Arc::new(owner),_storage:Arc::new(storage),_temp_scope:temp_scope,_temp_lease:Arc::new(temp_lease),
            _created:Some(created),_parent_scope:parent_scope,_parent_lease:Arc::new(parent_lease),failed:false,identity:None})
    }
    fn validate_identity(&self)->Result<()>{
        if self.failed{return Err(admit("compact owner stopped after uncertain storage outcome"));}
        let e=self.main_lease.inspect(&self.path.join(MAIN)).map_err(admit)?;
        if e.file.id!=self.main_id||e.is_dir||e.is_link{return Err(admit("compact file identity changed"));}
        self._storage.inspect(&self.path).map_err(admit)?;
        self._temp_lease.inspect(&self.path.join("temp")).map_err(admit)?;
        self._owner.inspect(&self.path.join("owner.lock")).map_err(admit)?;
        Ok(())
    }
    fn sidecars_absent(&self)->Result<()>{
        for suffix in ["-wal","-shm","-journal"] {
            match fs::symlink_metadata(self.path.join(format!("{MAIN}{suffix}"))){
                Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},
                Err(e)=>return Err(admit(e)),
                Ok(_)=>return Err(admit("normal compact open refuses leftover sidecars; retained for explicit recovery")),
            }
        }
        Ok(())
    }
    fn connect(&mut self,mode:OpenMode)->Result<()>{
        self.validate_identity()?;
        self.sidecars_absent()?;
        // Existing is only this same owner's cleanly closed file. Reject foreign
        // header BEFORE opening SQLite, which itself might otherwise recover WAL.
        if mode==OpenMode::Existing {self.validate_header()?;}
        let opened=match self.factory.open_compact(&self.path.join(MAIN),mode,self.limits){Ok(value)=>value,Err(e)=>{self.failed=true;return Err(Failure::Native(e));}};
        self.install_connection(opened,mode)
    }
    fn validate_header(&self)->Result<()>{
        let head=self.main_lease.compact_read_header().map_err(admit)?;
        if &head[..16]!=b"SQLite format 3\0"||u32::from_be_bytes(head[60..64].try_into().unwrap())!=6
            ||u32::from_be_bytes(head[68..72].try_into().unwrap())!=1179472723 {
            return Err(admit("foreign/incomplete compact format-6 header retained unchanged"));
        }
        Ok(())
    }
    fn install_connection(&mut self,opened:Opened,mode:OpenMode)->Result<()>{
        let Opened{db,policy}=opened;
        if !db.automatic_growth_ready(){self.failed=true;return Err(admit("native capacity admission unavailable"));}
        let _work=policy.scope_work(if mode==OpenMode::ReservedEmpty{Work::Initialize}else{Work::Reopen}).map_err(admit)?;
        let result=if mode==OpenMode::ReservedEmpty{Store::create_admitted(db)}else{Store::open_admitted_with_identity(db,self.identity.ok_or_else(||admit("retained identity missing"))?)};
        let store=match result {Ok(store)=>store,Err(e)=>{self.failed=true;return Err(e.into());}};
        let identity=match store.identity(){Ok(id)=>id,Err(e)=>{self.failed=true;drop(store);return Err(e.into());}};
        if self.identity.is_some_and(|old|old!=identity){
            self.failed=true;drop(store);
            return Err(admit("compact store identity changed; retained and stopped"));
        }
        self.identity=Some(identity);
        self.store=Some(store);self.policy=Some(policy.clone());Ok(())
    }
    fn operation<T>(&mut self,work:Work,f:impl FnOnce(&mut Store)->core::Result<T>)->Result<T>{
        if let Err(e)=self.validate_identity(){self.failed=true;return Err(e);}
        let policy=self.policy.as_ref().ok_or_else(||admit("compact connection closed"))?.clone();
        let _work=policy.scope_work(work).map_err(admit)?;
        let store=self.store.as_mut().ok_or_else(||admit("compact connection closed"))?;
        let result=f(store);
        if store.must_close()||result.as_ref().is_err_and(|e|e.must_close()){self.failed=true;}
        result.map_err(Failure::Core)
    }
    pub fn create_root(&mut self,root:Root)->Result<Token>{
        let bytes=(root.anchor.len() as u64).checked_mul(2).and_then(|n|n.checked_add(256+verification_bytes(&root.verification)))
            .ok_or_else(||admit("root input overflow"))?;
        self.operation(Work::CreateRoot{encoded_bytes:bytes},|store|store.create_root(root))
    }
    pub fn append(&mut self,token:&Token,entries:&[SnapshotEntry])->Result<Token>{
        let bytes=entry_bytes(entries)?;
        self.operation(Work::Append{rows:entries.len() as u64,encoded_bytes:bytes},|store|store.append_snapshot(token,entries))
    }
    pub fn token(&mut self,root:i64)->Result<Token>{self.operation(Work::Read,|store|store.token(root))}
    pub fn counts(&mut self,root:i64)->Result<(i64,i64)>{self.operation(Work::Read,|store|store.counts(root))}
    pub fn check(&mut self)->Result<()>{self.operation(Work::Read,|store|store.check())}
    pub fn get(&mut self,token:&Token,id:i64)->Result<Entry>{self.operation(Work::Read,|store|store.get(token,id))}
    pub fn page(&mut self,token:&Token,after:i64,limit:usize)->Result<Page>{
        self.operation(Work::Read,|store|store.page(token,Scope::All,after,limit,8192,true,|_,_|true))
    }
    pub fn checkpoint(&mut self)->Result<()>{self.operation(Work::Checkpoint,|store|store.checkpoint())}
    #[cfg(test)]
    pub(crate) fn test_reclaim_delete_after(&self,n:usize)->Result<crate::capacity_runtime::compact::TestReclaimDeleteFault>{
        self.validate_identity()?;self.policy.as_ref().ok_or_else(||admit("closed test owner"))?.test_reclaim_delete_after(n).map_err(admit)
    }
    #[cfg(test)]
    pub(crate) fn test_available_cap(&self,n:u64)->Result<crate::capacity_runtime::compact::TestAvailableCap>{
        self.validate_identity()?;self.policy.as_ref().ok_or_else(||admit("closed test owner"))?.test_available_cap(n).map_err(admit)
    }
    #[cfg(test)]
    pub(crate) fn test_reclaim_header_after_journal(&self)->Result<crate::capacity_runtime::compact::TestReclaimDeleteFault>{
        self.validate_identity()?;self.policy.as_ref().ok_or_else(||admit("closed test owner"))?.test_reclaim_header_after_journal().map_err(admit)
    }
    #[cfg(test)]
    pub(crate) fn test_reclaim_journal_rows(&mut self,root:i64)->Result<i64>{self.operation(Work::Read,|s|s.reclaim_journal_rows_for_test(root))}
    pub fn reclaim_candidate(&mut self,id:i64)->Result<Option<core::durable::reclaim::Candidate>>{
        self.operation(Work::Read,|store|store.reclaim_candidate(id))
    }
    pub fn reclaim_step(&mut self,candidate:&core::durable::reclaim::Candidate,limit:usize)->Result<core::durable::reclaim::Progress>{
        self.operation(Work::ReclaimGeneration{rows:limit as u64},|store|store.reclaim_step(candidate,limit))
    }
    pub fn register_namespace(&mut self,id:i64,namespace:Namespace)->Result<DurableState>{
        let bytes=(namespace.anchor.len() as u64).checked_mul(2).and_then(|n|n.checked_add(256))
            .ok_or_else(||admit("namespace input overflow"))?;
        self.operation(Work::RegisterLogical{encoded_bytes:bytes},|store|store.register_namespace(id,namespace))
    }
    pub fn durable_state(&mut self,id:i64)->Result<DurableState>{
        self.operation(Work::Read,|store|store.durable_state(id))
    }
    pub fn begin_generation(&mut self,id:i64,epoch:i64,metadata:core::Metadata,verification:core::Verification,start:Start)->Result<GenerationToken>{
        // The root anchor is read internally by core, not supplied by the caller.
        // Reserve the schema's bounded maximum UTF-16 anchor plus fixed metadata.
        let bytes=65534u64.checked_add(1024).and_then(|n|n.checked_add(verification_bytes(&verification)))
            .ok_or_else(||admit("generation input overflow"))?;
        self.operation(Work::BeginGeneration{encoded_bytes:bytes},|store|store.begin_generation(id,epoch,metadata,verification,start))
    }
    pub fn append_generation(&mut self,token:&GenerationToken,entries:&[SnapshotEntry])->Result<GenerationToken>{
        #[cfg(test)] let _timing=crate::compact_runtime_router::diagnostics::scan_timing::span(4);
        let bytes=entry_bytes(entries)?;
        self.operation(Work::AppendGeneration{rows:entries.len() as u64,encoded_bytes:bytes},|store|store.append_generation(token,entries))
    }
    pub fn finish_generation(&mut self,token:&GenerationToken,terminal:Terminal,issues:usize)->Result<DurableState>{
        let publish=matches!(&terminal,Terminal::Complete|Terminal::Empty)&&issues==0;
        let failure_bytes=terminal_failure_bytes(&terminal,issues);
        self.operation(Work::FinishGeneration{publish,failure_bytes},|store|store.finish_generation(token,terminal,issues))
    }
    pub fn estimate_selection_rebase(&mut self,logical_id:i64,target:&core::Token,plans:Vec<core::selection::RebasePlan>)->Result<core::selection::SelectionBudget>{
        self.operation(Work::Read,|store|store.estimate_selection_rebase(logical_id,target,plans))
    }
    pub fn finish_generation_with_selections(&mut self,token:&GenerationToken,terminal:Terminal,issues:usize,plans:Vec<core::selection::RebasePlan>,budget:core::selection::SelectionBudget)->Result<(DurableState,Vec<core::selection::SelectionCap>)>{
        let publish=matches!(&terminal,Terminal::Complete|Terminal::Empty)&&issues==0;
        let failure_bytes=terminal_failure_bytes(&terminal,issues);
        self.operation(Work::FinishGenerationSelection{publish,failure_bytes,budget},|store|store.finish_generation_with_selections(token,terminal,issues,plans,budget))
    }
    pub fn finish_observed_partial_with_selections(&mut self,token:&GenerationToken,reason:String,issues:usize,plans:Vec<core::selection::RebasePlan>,budget:core::selection::SelectionBudget)->Result<(DurableState,Vec<core::selection::SelectionCap>)>{
        let failure_bytes=reason.len() as u64;
        self.operation(Work::FinishObservedSelection{failure_bytes,budget},|store|store.finish_observed_partial_with_selections(token,reason,issues,plans,budget))
    }
    /// Caller must hold typed ordinary normal-exhaustion evidence; core does not infer it.
    pub fn finish_observed_partial(&mut self,token:&GenerationToken,reason:String,issues:usize)->Result<DurableState>{
        let failure_bytes=reason.len() as u64;
        self.operation(Work::FinishObserved{failure_bytes},|s|s.finish_observed_partial(token,reason,issues))
    }
    pub fn observed_token(&mut self,id:i64)->Result<Option<core::durable::observed::ObservedToken>>{self.operation(Work::Read,|s|s.observed_token(id))}
    pub fn observed_get(&mut self,t:&core::durable::observed::ObservedToken,id:i64)->Result<core::Entry>{self.operation(Work::Read,|s|s.observed_get(t,id))}
    pub fn observed_page(&mut self,t:&core::durable::observed::ObservedToken,after:i64,limit:usize)->Result<core::Page>{self.operation(Work::Read,|s|s.observed_page(t,core::Scope::All,after,limit,8192,true,|_,_|true))}
    pub fn observed_sorted(&mut self,t:&core::durable::observed::ObservedToken,plan:core::sorted_query::Plan)->Result<core::sorted_query::SortedPage>{self.operation(Work::Read,|s|s.observed_sorted(t,plan))}
    /// Seeds the real pre-enumeration cursor and its exact source binding in the
    /// same transaction as the staged generation. This is not source authority.
    pub(crate) fn begin_journal_generation(&mut self,id:i64,epoch:i64,metadata:core::Metadata,
        verification:core::Verification,start:Start,seed:JournalSeed)->Result<GenerationToken>{
        let seed_bytes=journal_seed_bytes(&seed)?;
        let bytes=65534u64.checked_add(1024).and_then(|n|n.checked_add(verification_bytes(&verification)))
            .and_then(|n|n.checked_add(seed_bytes)).ok_or_else(||admit("journal generation input overflow"))?;
        self.operation(Work::BeginJournalGeneration{encoded_bytes:bytes},
            |store|store.begin_journal_generation(id,epoch,metadata,verification,start,seed))
    }
    /// The caller retains its native reader and source identity leases through
    /// this call. Refreshes, cursor, seal and first publication are one commit.
    pub(crate) fn finish_journal_generation(&mut self,token:&GenerationToken,advance:&JournalAdvance,
        refreshes:&[MetadataRefresh],terminal:Terminal,issues:usize)->Result<(DurableState,Option<JournalWriteToken>)>{
        let publish=matches!(&terminal,Terminal::Complete|Terminal::Empty)&&issues==0;
        let failure_bytes=terminal_failure_bytes(&terminal,issues);
        let encoded_bytes=refresh_bytes(refreshes)?.checked_add(failure_bytes.checked_mul(2)
            .ok_or_else(||admit("journal failure input overflow"))?).ok_or_else(||admit("journal finish input overflow"))?;
        self.operation(Work::FinishJournalGeneration{rows:refreshes.len() as u64,encoded_bytes,publish,failure_bytes},
            |store|store.finish_journal_generation(token,advance,refreshes,terminal,issues))
    }
    pub(crate) fn apply_published_journal(&mut self,token:&JournalWriteToken,advance:&JournalAdvance,
        refreshes:&[MetadataRefresh])->Result<JournalWriteToken>{
        let encoded_bytes=refresh_bytes(refreshes)?;
        self.operation(Work::ApplyPublishedJournal{rows:refreshes.len() as u64,encoded_bytes},
            |store|store.apply_published_journal(token,advance,refreshes))
    }
    pub(crate) fn finish_journal_generation_with_selections(&mut self,token:&GenerationToken,advance:&JournalAdvance,refreshes:&[MetadataRefresh],terminal:Terminal,issues:usize,plans:Vec<core::selection::RebasePlan>,budget:core::selection::SelectionBudget)->Result<(DurableState,Option<JournalWriteToken>,Vec<core::selection::SelectionCap>)>{
        let publish=matches!(&terminal,Terminal::Complete|Terminal::Empty)&&issues==0;
        let failure_bytes=terminal_failure_bytes(&terminal,issues);
        let encoded_bytes=refresh_bytes(refreshes)?.checked_add(failure_bytes.checked_mul(2).ok_or_else(||admit("journal failure input overflow"))?).ok_or_else(||admit("journal finish input overflow"))?;
        self.operation(Work::FinishJournalGenerationSelection{rows:refreshes.len() as u64,encoded_bytes,publish,failure_bytes,budget},|store|store.finish_journal_generation_with_selections(token,advance,refreshes,terminal,issues,plans,budget))
    }
    pub(crate) fn apply_published_journal_with_selections(&mut self,token:&JournalWriteToken,advance:&JournalAdvance,refreshes:&[MetadataRefresh],plans:Vec<core::selection::RebasePlan>,budget:core::selection::SelectionBudget)->Result<(JournalWriteToken,Vec<core::selection::SelectionCap>)>{
        let encoded_bytes=refresh_bytes(refreshes)?;
        self.operation(Work::ApplyPublishedJournalSelection{rows:refreshes.len() as u64,encoded_bytes,budget},|store|store.apply_published_journal_with_selections(token,advance,refreshes,plans,budget))
    }
    pub(crate) fn defer_published_journal(&mut self,token:&JournalWriteToken,terminal:Terminal,issues:usize)->Result<DurableState>{
        let failure_bytes=terminal_failure_bytes(&terminal,issues);
        self.operation(Work::DeferPublishedJournal{failure_bytes},|store|store.defer_published_journal(token,terminal,issues))
    }
    /// Storage-only issuance. Integration must first freshly verify the retained
    /// root, canonical source policy, real volume and live native journal reader.
    /// A recovered receipt or this capability does not grant Ordinary authority.
    pub(crate) fn resume_journal_writer(&mut self,token:&PublishedJournalToken)->Result<JournalWriteToken>{
        self.operation(Work::Read,|store|store.resume_journal_writer(token))
    }
    pub(crate) fn published_journal_token(&mut self,id:i64)->Result<Option<PublishedJournalToken>>{
        self.operation(Work::Read,|store|store.published_journal_token(id))
    }
    pub(crate) fn journal_generation_locations(&mut self,token:&GenerationToken,file_id:[u8;16])->Result<Vec<JournalLocation>>{
        self.operation(Work::Read,|store|store.journal_generation_locations(token,file_id))
    }
    pub(crate) fn published_journal_locations(&mut self,token:&JournalWriteToken,file_id:[u8;16])->Result<Vec<JournalLocation>>{
        self.operation(Work::Read,|store|store.published_journal_locations(token,file_id))
    }
    pub fn published_get(&mut self,token:&PublishedToken,id:i64)->Result<Entry>{
        self.operation(Work::Read,|store|store.published_get(token,id))
    }
    pub fn published_page(&mut self,token:&PublishedToken,after:i64,limit:usize)->Result<Page>{
        self.operation(Work::Read,|store|store.published_page(token,Scope::All,after,limit,8192,true,|_,_|true))
    }
    pub fn published_sorted(&mut self,token:&PublishedToken,plan:core::sorted_query::Plan)->Result<core::sorted_query::SortedPage>{
        self.operation(Work::Read,|store|store.published_sorted(token,plan))
    }
    pub fn published_resolve(&mut self,token:&PublishedToken,plan:core::sorted_query::Plan,selector:core::sorted_query::Selector,budget:core::sorted_query::ResolveBudget)->Result<core::sorted_query::Resolved>{
        self.operation(Work::Read,|store|store.published_resolve(token,plan,selector,budget))
    }
    pub fn observed_resolve(&mut self,token:&core::durable::observed::ObservedToken,plan:core::sorted_query::Plan,selector:core::sorted_query::Selector,budget:core::sorted_query::ResolveBudget)->Result<core::sorted_query::Resolved>{
        self.operation(Work::Read,|store|store.observed_resolve(token,plan,selector,budget))
    }
    pub fn published_selection(&mut self,token:&PublishedToken,plan:core::sorted_query::Plan,selection:core::sorted_query::SymbolicSelection,budget:Option<core::sorted_query::ResolveBudget>)->Result<core::sorted_query::ResolvedSelection>{
        self.operation(Work::Read,|store|store.published_selection(token,plan,selection,budget))
    }
    pub fn observed_selection(&mut self,token:&core::durable::observed::ObservedToken,plan:core::sorted_query::Plan,selection:core::sorted_query::SymbolicSelection,budget:Option<core::sorted_query::ResolveBudget>)->Result<core::sorted_query::ResolvedSelection>{
        self.operation(Work::Read,|store|store.observed_selection(token,plan,selection,budget))
    }
    pub fn new_selection_owner(&mut self)->Result<core::selection::Owner>{
        self.operation(Work::Selection{budget:core::selection::SelectionBudget::none()},|store|store.new_selection_owner())
    }
    pub fn selection_footprint(&mut self,owner:&core::selection::Owner)->Result<core::selection::Footprint>{
        self.operation(Work::Read,|store|store.selection_footprint(owner))
    }
    pub fn selection_orphan(&mut self,owner:&core::selection::Owner)->Result<Option<core::selection::Orphan>>{
        self.operation(Work::Read,|store|store.selection_orphan(owner))
    }
    /// Inert bounded memory snapshot only. Never current-query or operation authority.
    pub fn selection_memory(&mut self,cap:&core::selection::SelectionCap,plan:core::sorted_query::Plan,budget:core::sorted_query::ResolveBudget)->Result<core::sorted_query::ResolvedSelection>{
        self.operation(Work::Read,|store|store.selection_capture(cap,plan,budget))
    }
    pub fn estimate_mutation_published_selection(&mut self,owner:&core::selection::Owner,panel:[u8;16],old:Option<&core::selection::SelectionCap>,token:&PublishedToken,plan:core::sorted_query::Plan,selector:core::sorted_query::SymbolicSelection,action:core::selection::SelectionAction)->Result<core::selection::SelectionBudget>{
        self.operation(Work::Read,|store|store.estimate_mutation_published_selection(owner,panel,old,token,plan,selector,action))
    }
    pub fn capture_current_published_selection(&mut self,cap:&core::selection::SelectionCap,token:&PublishedToken,plan:core::sorted_query::Plan,budget:core::sorted_query::ResolveBudget)->Result<core::sorted_query::ResolvedSelection>{
        self.operation(Work::Read,|store|store.capture_current_published_selection(cap,token,plan,budget))
    }
    pub fn estimate_mutation_observed_selection(&mut self,owner:&core::selection::Owner,panel:[u8;16],old:Option<&core::selection::SelectionCap>,token:&core::durable::observed::ObservedToken,plan:core::sorted_query::Plan,selector:core::sorted_query::SymbolicSelection,action:core::selection::SelectionAction)->Result<core::selection::SelectionBudget>{
        self.operation(Work::Read,|store|store.estimate_mutation_observed_selection(owner,panel,old,token,plan,selector,action))
    }
    pub fn capture_current_observed_selection(&mut self,cap:&core::selection::SelectionCap,token:&core::durable::observed::ObservedToken,plan:core::sorted_query::Plan,budget:core::sorted_query::ResolveBudget)->Result<core::sorted_query::ResolvedSelection>{
        self.operation(Work::Read,|store|store.capture_current_observed_selection(cap,token,plan,budget))
    }
    pub fn mutate_published_selection(&mut self,owner:&core::selection::Owner,panel:[u8;16],old:Option<&core::selection::SelectionCap>,token:&PublishedToken,plan:core::sorted_query::Plan,selector:core::sorted_query::SymbolicSelection,action:core::selection::SelectionAction,budget:core::selection::SelectionBudget)->Result<core::selection::SelectionCap>{
        self.operation(Work::Selection{budget},|store|store.mutate_published_selection(owner,panel,old,token,plan,selector,action,budget))
    }
    pub fn selection_membership_published(&mut self,cap:&core::selection::SelectionCap,token:&PublishedToken,plan:core::sorted_query::Plan,ids:Vec<i64>)->Result<Vec<i64>>{
        self.operation(Work::Read,|store|store.selection_membership_published(cap,token,plan,ids))
    }
    pub fn mutate_observed_selection(&mut self,owner:&core::selection::Owner,panel:[u8;16],old:Option<&core::selection::SelectionCap>,token:&core::durable::observed::ObservedToken,plan:core::sorted_query::Plan,selector:core::sorted_query::SymbolicSelection,action:core::selection::SelectionAction,budget:core::selection::SelectionBudget)->Result<core::selection::SelectionCap>{
        self.operation(Work::Selection{budget},|store|store.mutate_observed_selection(owner,panel,old,token,plan,selector,action,budget))
    }
    pub fn selection_membership_observed(&mut self,cap:&core::selection::SelectionCap,token:&core::durable::observed::ObservedToken,plan:core::sorted_query::Plan,ids:Vec<i64>)->Result<Vec<i64>>{
        self.operation(Work::Read,|store|store.selection_membership_observed(cap,token,plan,ids))
    }
    pub fn drop_selection(&mut self,cap:&core::selection::SelectionCap,budget:core::selection::SelectionBudget)->Result<()>{
        self.operation(Work::Selection{budget},|store|store.drop_selection(cap,budget))
    }
    pub fn selection_summary(&mut self,cap:&core::selection::SelectionCap,cancel:Option<core::sorted_query::Cancellation>)->Result<core::selection::Summary>{
        self.operation(Work::Read,|store|store.selection_summary(cap,cancel))
    }
    pub fn consume_selection_transfer(&mut self,transfer:core::selection::SelectionTransfer,owner:&core::selection::Owner,cancel:Option<core::sorted_query::Cancellation>)->Result<Vec<core::selection::SelectionCap>>{
        let sets=transfer.set_count() as u64;
        self.operation(Work::TransferSelection{sets},|store|store.consume_selection_transfer_cancellable(transfer,owner,cancel))
    }
    pub fn reclaim_selection_orphan(&mut self,owner:&core::selection::Owner,orphan:&core::selection::Orphan)->Result<core::selection::OrphanProgress>{
        let budget=core::selection::SelectionBudget{max_new_members:0,max_old_members:128,max_sets:1,max_aux_bytes:0};
        self.operation(Work::Selection{budget},|store|store.reclaim_selection_orphan(owner,orphan,128))
    }
    #[cfg(test)]
    pub(crate) fn test_selection_tuple(&mut self)->Result<Vec<Vec<String>>>{
        self.operation(Work::Read,|store|store.selection_tuple_for_test())
    }
    #[cfg(test)]
    pub(crate) fn test_selection_before_activate(&self)->Result<crate::capacity_runtime::compact::TestReclaimDeleteFault>{
        self.validate_identity()?;self.policy.as_ref().ok_or_else(||admit("closed test owner"))?.test_selection_before_activate().map_err(admit)
    }
    /// Terminal-state propagation seam only, not native I/O/Unknown injection.
    /// Test-only, one-way, instance-local; issues no SQL and never resets Gate.
    #[cfg(test)]
    pub(crate) fn stop_for_read_test(&mut self){self.failed=true;}
    pub fn identity(&self)->Result<[u8;16]>{
        self.validate_identity()?;
        self.identity.ok_or_else(||admit("compact store identity unavailable"))
    }
    /// Normal checkpoint/close/reopen. Recovery uses only a trusted receipt.
    pub fn reopen(&mut self)->Result<()>{
        self.checkpoint()?;
        self.close_connection()?;
        self.connect(OpenMode::Existing)
    }
    fn close_connection(&mut self)->Result<()>{
        if let Some(store)=self.store.take(){
            if store.must_close(){self.failed=true;}
            if let Err(e)=store.close(){self.failed=true;return Err(e.into());}
        }
        self.policy=None;
        Ok(())
    }
    pub fn path(&self)->&Path{&self.path}
    pub fn stopped(&self)->bool{self.failed}
}
fn entry_bytes(entries:&[SnapshotEntry])->Result<u64>{
    entries.iter().try_fold(0u64,|n,e|{
        let components=e.components.iter().try_fold(0u64,|n,s|n.checked_add((s.len() as u64).checked_mul(2)?))?;
        n.checked_add(components)?.checked_add(e.display_name.len() as u64)?.checked_add(256)?.checked_add(verification_bytes(&e.verification))
    }).ok_or_else(||admit("append input overflow"))
}
fn verification_bytes(v:&core::Verification)->u64{
    if let core::Verification::Failed(s)=v{s.len() as u64}else{0}
}
fn terminal_failure_bytes(terminal:&Terminal,issues:usize)->u64{
    match terminal {
        Terminal::Failed(s)|Terminal::Partial(s)=>s.len() as u64,
        Terminal::Complete|Terminal::Empty if issues!=0=>"Terminal had unresolved issues; previous snapshot retained".len() as u64,
        _=>0,
    }
}
fn journal_seed_bytes(seed:&JournalSeed)->Result<u64>{
    if seed.source_policy.len()>65536||seed.volume.guid.len()>1024||seed.volume.filesystem.len()>16 {
        return Err(admit("journal source binding exceeds its schema budget"));
    }
    (seed.source_policy.len() as u64).checked_add(seed.volume.guid.len() as u64)
        .and_then(|n|n.checked_add(seed.volume.filesystem.len() as u64))
        .and_then(|n|n.checked_add(128)).ok_or_else(||admit("journal source input overflow"))
}
fn refresh_bytes(refreshes:&[MetadataRefresh])->Result<u64>{
    if refreshes.len()>crate::capacity_runtime::compact::MAX_ROWS as usize {
        return Err(admit("journal refresh row budget exceeded"));
    }
    // Cursor-only work still has a measured, nonzero transaction envelope. This
    // does not relax the separate nonempty snapshot append admission contract.
    refreshes.iter().try_fold(512u64,|n,r|{
        n.checked_add((r.name.len() as u64).checked_mul(2)?)?
            .checked_add(256)?.checked_add(verification_bytes(&r.verification))
    }).ok_or_else(||admit("journal refresh input overflow"))
}
impl Drop for OwnedStore {
    fn drop(&mut self){
        // Even failure teardown occurs while owner and all identity pins survive.
        let _=self.close_connection();
        // No fixture deletion, retry, adoption or automatic quarantine reset.
    }
}
#[cfg(test)]
#[path="compact_persistent_store_tests.rs"]
mod tests;

#[cfg(test)]
mod catalog_parent_lifetime_tests {
 use super::*;
 #[test]
 fn real_store_create_and_recover_allow_sibling_catalog_publish() {
  let parent=std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
  let base=parent.join(format!("fm-real-store-catalog-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
  assert!(!base.exists());let namespace=base.join("source-a").join("namespace");fs::create_dir_all(&namespace).unwrap();
  let limits=Limits{capacity:crate::capacity_runtime::compact::Capacity::Automatic,max_batch_bytes:1024*1024};
  let store=OwnedStore::create(&namespace,OsStr::new("store-00000000000000000000000000000001"),limits).unwrap();
  let publish=|revision:u32| {
   let pending=base.join(format!("catalog-{revision}.pending"));let target=base.join(format!("catalog-{revision}.json"));
   fs::write(&pending,b"catalog").unwrap();fs::rename(&pending,&target).unwrap();assert_eq!(fs::read(target).unwrap(),b"catalog");
   assert_eq!(fs::rename(&base,base.with_extension("moved")).unwrap_err().raw_os_error(),Some(32));
  };
  publish(1);
  let receipt=store.close_with_receipt().unwrap();
  let recovered=OwnedStore::recover(receipt,limits).unwrap();publish(2);
  recovered.close_with_receipt().unwrap();
 }
}
