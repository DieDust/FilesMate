//! Default-off, single-window application seam. No worker IPC or desktop default routing.
//! Construct off the UI thread: native directory initialization can wait for its actor.
//! Source polling never waits for settings; compact actor startup runs on a separate thread.
//! Commands retain the original reply destination. Cross-window mailbox transfer is not exposed.
use crate::DirectoryCommand;
use fm_contracts::*;
use fm_index::{Command,Scope,read_scope::{ReadBinding,ReadScope},exclusions};
use fm_index::compact_runtime_router::{self as router,Client,FreshOptions};
use fm_index::compact_settings_handoff::{self as handoff,source::{Source,State}};
pub use fm_index::compact_registry_bridge::{Capacity,Limits,Decision,RebuildPolicy};
pub use router::QuerySupportError;
pub use handoff::{DrainReport,PreferenceReceipt};
use fm_settings::{Store,Snapshot,compact_registry::Binding};
use std::{collections::{HashMap,VecDeque},path::PathBuf,sync::{Arc,mpsc::{self,Receiver,SyncSender,TryRecvError,TrySendError}},thread,time::{Duration,Instant}};

#[derive(Debug,Clone,PartialEq,Eq)]
pub enum Error { Unsupported(QuerySupportError), State(&'static str), Backend(String) }
impl std::fmt::Display for Error{
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{write!(f,"{self:?}")}
}
impl std::error::Error for Error{}
type Result<T>=std::result::Result<T,Error>;
fn backend(e:impl ToString)->Error{Error::Backend(e.to_string())}

/// Explicit caller authority, not inferred from a marker or database path.
/// The settings Store is consumed separately, once. Source stamps are generated
/// by Source from actual root identity and the complete normalized exclusions.
pub struct Config{
    pub binding:Binding,pub root:LocatedFile,pub authority:ReadBinding,
    pub directory_cache:PathBuf,pub new_child:String,pub decision:Decision,
    pub limits:Limits,pub rebuild:RebuildPolicy,pub exclusions:exclusions::Snapshot,
    pub native_notifications:bool,
}
pub struct Search{
    pub ticket:Ticket,pub path:PathBuf,pub expected:Option<FileId>,pub scope:Scope,
    pub options:ViewOptions,pub query_generation:u64,pub cancel:Cancel,
    pub reply:SyncSender<DirectoryUpdate>,
}
/// Unforgeable application routing generation. No native handles; no serialization.
/// Old leases cannot address a later panel even if its full Ticket is reused.
/// Replies already delivered carry no lease ID: callers must retain a distinct
/// receiver per successful admission and never merge reused-Ticket mailboxes.
pub struct PanelLease{identity:Arc<PanelIdentity>}
struct PanelIdentity{ticket:Ticket}
impl PanelLease{pub fn ticket(&self)->Ticket{self.identity.ticket}}
enum PanelCapability{
    Directory(fm_directory::service::SessionCap),
    Search(router::SessionCap,Scope),
}
struct Route{ticket:Ticket,wire:Ticket,identity:Arc<PanelIdentity>,cancel:Cancel,cap:PanelCapability,output:RouteOutput}
/// A private pending navigation identity, not a panel or read capability.
pub struct NavigationId{nonce:u64,owner:Arc<()>}
struct Navigation{route:Route,nonce:u64,path:PathBuf,expected:Option<FileId>,deadline:Instant,ready:ReadyReply,commit:Option<CommitReply>,prepared:Option<LocatedFile>}
enum ReadyReply{Directory(Receiver<std::result::Result<fm_directory::service::PreparedReady,String>>),Search(Receiver<std::result::Result<router::PreparedReady,String>>)}
enum CommitReply{Directory(Receiver<std::result::Result<fm_directory::service::PreparedCommitAck,String>>),Search(Receiver<std::result::Result<router::PreparedCommitAck,String>>)}
struct RouteOutput{mapping:crate::compact_wire::Mapping,rx:Receiver<DirectoryUpdate>,destination:SyncSender<DirectoryUpdate>,pending:Option<DirectoryUpdate>,restores:VecDeque<u64>,released:bool,disconnected:bool}
const OUTPUT_STEPS:usize=8;
const REPLY_CREDITS:usize=128;
#[derive(Clone,Copy)]enum DirectKind{Captured(u64),Memory(u64,u64),Visible,Expanded}
enum DirectValue{Update(DirectoryUpdate),Visible(std::result::Result<Option<(u64,RowId)>,String>),Expanded(Option<u64>)}
enum DirectPipe{Update(SyncSender<DirectoryUpdate>,Receiver<DirectoryUpdate>),Visible(SyncSender<std::result::Result<Option<(u64,RowId)>,String>>,Receiver<std::result::Result<Option<(u64,RowId)>,String>>),Expanded(Option<SyncSender<u64>>,Receiver<u64>)}
struct DirectReply{wire:u64,ticket:Ticket,kind:DirectKind,pipe:DirectPipe,mapping:crate::compact_wire::Mapping,cancel:Cancel,value:Option<DirectValue>}
impl DirectReply{
 fn reserve(command:&mut DirectoryCommand,route:&Route)->Option<Self>{
  let(kind,pipe)=match command{
   DirectoryCommand::Capture{request,reply,..}|DirectoryCommand::CaptureSelection{request,reply,..}|DirectoryCommand::CaptureOpenDirectory{request,reply,..}=>{let(tx,rx)=mpsc::sync_channel(1);(DirectKind::Captured(*request),DirectPipe::Update(std::mem::replace(reply,tx),rx))},
   DirectoryCommand::CaptureMemory{request,revision,reply,..}=>{let(tx,rx)=mpsc::sync_channel(1);(DirectKind::Memory(*request,revision.unwrap_or(0)),DirectPipe::Update(std::mem::replace(reply,tx),rx))},
   DirectoryCommand::SelectVisibleRow{reply,..}=>{let(tx,rx)=mpsc::sync_channel(1);(DirectKind::Visible,DirectPipe::Visible(std::mem::replace(reply,tx),rx))},
   DirectoryCommand::ExpandObserved{reply,..}=>{let(tx,rx)=mpsc::sync_channel(1);(DirectKind::Expanded,DirectPipe::Expanded(Some(std::mem::replace(reply,tx)),rx))},_=>return None,
  };Some(Self{wire:route.wire.session,ticket:route.ticket,kind,pipe,mapping:route.output.mapping.trial(),cancel:route.cancel.clone(),value:None})
 }
 fn error(&self,message:&str)->DirectValue{match self.kind{
  DirectKind::Captured(request)=>DirectValue::Update(DirectoryUpdate::Captured{ticket:self.ticket,request,result:Err(message.into())}),
  DirectKind::Memory(request,revision)=>DirectValue::Update(DirectoryUpdate::MemoryCaptured{ticket:self.ticket,revision,request,result:Err(message.into())}),
  DirectKind::Visible=>DirectValue::Visible(Err(message.into())),DirectKind::Expanded=>DirectValue::Expanded(None),
 }}
 fn poll(&mut self)->bool{
  if self.value.is_none(){let received=match &self.pipe{DirectPipe::Update(_,rx)=>rx.try_recv().map(DirectValue::Update),DirectPipe::Visible(_,rx)=>rx.try_recv().map(DirectValue::Visible),DirectPipe::Expanded(_,rx)=>rx.try_recv().map(|n|DirectValue::Expanded(Some(n)))};
   match received{Ok(mut value)=>{
    let valid=match (&self.kind,&mut value){
     (DirectKind::Captured(expected),DirectValue::Update(e @ DirectoryUpdate::Captured{..}))|(DirectKind::Memory(expected,_),DirectValue::Update(e @ DirectoryUpdate::MemoryCaptured{..}))=>{
      let actual=match &*e{DirectoryUpdate::Captured{request,..}|DirectoryUpdate::MemoryCaptured{request,..}=>*request,_=>unreachable!()};actual==*expected&&self.mapping.update(e).is_ok()
     },(DirectKind::Visible,DirectValue::Visible(_))|(DirectKind::Expanded,DirectValue::Expanded(_))=>true,_=>false};
    self.value=Some(if valid{value}else{self.error("invalid backend completion identity; outcome unknown")});
   },Err(TryRecvError::Empty)=>{},Err(TryRecvError::Disconnected)=>self.value=Some(self.error("backend completion disconnected; outcome unknown, do not retry blindly"))}
  }
  // Preserve the first actual error; cancelled successes are not operation proof.
  if self.cancel.is_cancelled(){let success=match &self.value{Some(DirectValue::Update(DirectoryUpdate::Captured{result,..}))=>result.is_ok(),Some(DirectValue::Update(DirectoryUpdate::MemoryCaptured{result,..}))=>result.is_ok(),Some(DirectValue::Visible(result))=>result.is_ok(),Some(DirectValue::Expanded(Some(_)))=>true,_=>false};if success{self.value=Some(self.error("route retired before completion delivery"));}}
  let Some(value)=self.value.take()else{return false};
  let remaining=match(&mut self.pipe,value){
   (DirectPipe::Update(tx,_),DirectValue::Update(e))=>match tx.try_send(e){Err(TrySendError::Full(e))=>Some(DirectValue::Update(e)),_=>None},
   (DirectPipe::Visible(tx,_),DirectValue::Visible(e))=>match tx.try_send(e){Err(TrySendError::Full(e))=>Some(DirectValue::Visible(e)),_=>None},
   (DirectPipe::Expanded(tx,_),DirectValue::Expanded(None))=>{tx.take();None},
   (DirectPipe::Expanded(tx,_),DirectValue::Expanded(Some(n)))=>match tx.as_ref().unwrap().try_send(n){Err(TrySendError::Full(n))=>Some(DirectValue::Expanded(Some(n))),_=>None},
   _=>unreachable!("private reply type invariant"),
  };self.value=remaining;self.value.is_none()
 }
}
impl RouteOutput{
 fn poll(&mut self,logical:Ticket,retired:bool)->bool{
  if !self.released&&!retired{return false}
  let mut delivered=false;
  for _ in 0..OUTPUT_STEPS{
   if self.pending.is_none(){match self.rx.try_recv(){
    Ok(mut event)=>{if self.mapping.update(&mut event).is_err(){continue}
     if retired&&!matches!(event,DirectoryUpdate::MemoryRestored{..}){continue}
     if let DirectoryUpdate::MemoryRestored{request,result,..}=&mut event{
      if !self.restores.contains(request){continue}
      if retired&&result.is_ok(){*result=Err("route retired before restore completion delivery".into());}
     }self.pending=Some(event);
    },Err(TryRecvError::Empty)=>break,Err(TryRecvError::Disconnected)=>{self.disconnected=true;
     if let Some(request)=self.restores.front(){self.pending=Some(DirectoryUpdate::MemoryRestored{ticket:logical,request:*request,result:Err("backend restore disconnected; outcome unknown, do not retry blindly".into())});}else{break}
    }
   }}
   let Some(mut event)=self.pending.take()else{break};
   // Retirement may occur while a real success is retained behind Full.
   if retired{if let DirectoryUpdate::MemoryRestored{result,..}=&mut event{if result.is_ok(){*result=Err("route retired before restore completion delivery".into());}}}
   if retired&&!matches!(event,DirectoryUpdate::MemoryRestored{..}){continue}
   let restored=match &event{DirectoryUpdate::MemoryRestored{request,..}=>Some(*request),_=>None};
   match self.destination.try_send(event){
    Ok(())=>{delivered=true; if let Some(request)=restored{if let Some(i)=self.restores.iter().position(|r|*r==request){self.restores.remove(i);}}},
    Err(TrySendError::Full(event))=>{self.pending=Some(event);break},
    Err(TrySendError::Disconnected(_))=>{self.restores.clear();self.disconnected=true;break},
   }
  }
  delivered
 }
}
enum RetirementReply{
    Directory(Receiver<std::result::Result<fm_directory::service::RetireAck,String>>),
    Search(Receiver<std::result::Result<router::RetireAck,String>>),
}
struct Retirement{route:Route,nonce:u64,deadline:Instant,reply:Option<RetirementReply>,acked:bool}
const CLEANUP_LIMIT:usize=32;
const CLEANUP_STEPS:usize=4;
const CLEANUP_DEADLINE:Duration=Duration::from_secs(10);
pub struct Runtime{
    // Explicit Drop below closes source/actors before stopping the sole settings owner.
    actor:Option<Client>,starting:Option<thread::JoinHandle<std::result::Result<Client,String>>>,
    admission:Option<Source>,directory:Option<fm_directory::service::Client>,
    owner:Option<handoff::Owner>,config:Config,parent:Cancel,
    routes:HashMap<u64,Route>,navigations:HashMap<u64,Navigation>,cancelled_navigations:HashMap<u64,u64>,navigation_owner:Arc<()>,next_wire:u64,relays:VecDeque<DirectReply>,retiring:HashMap<u64,Retirement>,next_retire:u64,cleanup_order:VecDeque<u64>,read_scope:ReadScope,
    close:Option<Receiver<std::result::Result<(),String>>>,clean:bool,
    closing:bool,draining:bool,drained:Option<DrainReport>,failure:Option<String>,
}
impl Runtime{
    /// Caller owns this runtime on one application supervisor thread. No clone
    /// can accidentally keep a source, native pin, or settings Store alive.
    pub fn new(store:Store,config:Config)->Result<Self>{
        Self::new_inner(store, config, None)
    }
    pub(crate) fn new_with_wake(store:Store,config:Config,wake:Arc<dyn Fn()+Send+Sync>)->Result<Self>{
        Self::new_inner(store, config, Some(wake))
    }
    fn new_inner(store:Store,config:Config,wake:Option<Arc<dyn Fn()+Send+Sync>>)->Result<Self>{
        if !matches!(&config.authority,ReadBinding::Ordinary){
            return Err(Error::State("restricted source authority cannot be upgraded"))
        }
        if !config.directory_cache.is_absolute(){return Err(Error::State("directory cache must be absolute"))}
        if config.limits.max_batch_bytes!=1024*1024{return Err(Error::State("actor requires its exact per-batch budget"))}
        if crate::INDEX_READ_SCOPE.get().is_some_and(|scope|!scope.volume_allowed()){
            return Err(Error::State("application configured restricted authority cannot be upgraded"))
        }
        // Match normal application authority; Source will narrow its own native reads.
        // Do not retain a Private scope that could make operation pause wait forever.
        let read_scope=ReadScope::from_binding(config.authority.clone()).map_err(backend)?;
        let directory=match wake {
            Some(wake)=>fm_directory::service::Client::start_scoped_with_wake(config.directory_cache.clone(),None,move || wake()).map_err(backend)?,
            None=>fm_directory::service::Client::start_scoped(config.directory_cache.clone()).map_err(backend)?,
        };
        let owner=handoff::start(store,file_reads().clone()).map_err(backend)?;
        let parent=Cancel::default();
        let admission=Source::start(&owner.registry,config.binding.clone(),file_reads(),&parent,
            config.decision,config.limits,config.new_child.clone(),config.rebuild,
            config.authority.clone(),config.root.clone(),config.exclusions.clone()).map_err(backend)?;
        Ok(Self{actor:None,starting:None,admission:Some(admission),directory:Some(directory),
            owner:Some(owner),config,parent,routes:HashMap::new(),navigations:HashMap::new(),cancelled_navigations:HashMap::new(),navigation_owner:Arc::new(()),next_wire:1,relays:VecDeque::new(),retiring:HashMap::new(),next_retire:1,cleanup_order:VecDeque::new(),read_scope,
            close:None,clean:false,closing:false,draining:false,drained:None,failure:None})
    }
    fn live(&self)->Result<()>{
        if let Some(e)=&self.failure{return Err(Error::Backend(e.clone()))}
        if self.closing||self.draining{return Err(Error::State("runtime is closing"))}
        if self.parent.is_cancelled(){return Err(Error::State("runtime cancelled"))}
        Ok(())
    }
    fn fail<T>(&mut self,e:impl ToString)->Result<T>{
        let message=e.to_string();self.failure=Some(message.clone());self.parent.cancel();
        for route in self.routes.values(){route.cancel.cancel();}
        for pending in self.retiring.values(){pending.route.cancel.cancel();}
        self.cancel_navigations();
        Err(Error::Backend(message))
    }
    /// Ready means confirmed ownership, never scan Complete or continuity.
    pub fn poll_start(&mut self)->Result<bool>{
        self.live()?;
        if self.actor.is_some(){return Ok(true)}
        if let Some(worker)=&self.starting{
            if !worker.is_finished(){return Ok(false)}
            let result=self.starting.take().unwrap().join().map_err(|_|"compact startup thread panicked".to_owned());
            return match result{
                Ok(Ok(client))=>{self.actor=Some(client);Ok(true)},
                Ok(Err(e))|Err(e)=>self.fail(e),
            }
        }
        let state=match self.admission.as_mut().ok_or(Error::State("missing admission"))?.poll(){
            Ok(state)=>state,Err(e)=>return self.fail(e),
        };
        if matches!(state,State::Cancelled|State::Failed|State::Closed){return self.fail("source admission terminated")}
        if state!=State::Ready{return Ok(false)}
        let mut source=self.admission.take().unwrap();
        let cache=source.ready_cache_path().map_err(backend)?;
        let mut options=FreshOptions::new(self.config.authority.clone(),self.config.root.clone(),
            cache.parent().ok_or(Error::State("registered child has no parent"))?.to_path_buf(),
            cache.file_name().ok_or(Error::State("registered child has no name"))?.to_owned());
        options.capacity=self.config.limits.capacity;
        options.exclusions=self.config.exclusions.clone();
        options.native_notifications=self.config.native_notifications;
        // Actor's fixed per-batch budget is part of its contract; do not silently
        // change confirmed store policy during handoff.
        if self.config.limits.max_batch_bytes!=1024*1024{return self.fail("actor requires its exact per-batch budget")}
        self.starting=Some(thread::Builder::new().name("fm-application-compact-start".into())
            .spawn(move||Client::start_registered_scoped(options,&mut source)).map_err(backend)?);
        Ok(false)
    }
    fn actor(&self)->Result<&Client>{self.actor.as_ref().ok_or(Error::State("compact actor not ready"))}
    fn reserve_navigation(&mut self,ticket:Ticket)->Result<(u64,Ticket)>{
        self.live()?;
        if self.routes.len()+self.navigations.len()+self.retiring.len()+self.cancelled_navigations.values().filter(|wire|!self.retiring.contains_key(wire)).count()>=CLEANUP_LIMIT{return Err(Error::State("bounded active/provisional/retiring capacity exhausted"))}
        if self.navigations.values().any(|n|n.route.ticket.session==ticket.session){return Err(Error::State("one provisional destination per pane"))}
        if self.retiring.values().any(|n|n.route.ticket.session==ticket.session){return Err(Error::State("previous backend retirement is pending; poll_cleanup"))}
        if let Some(old)=self.routes.get(&ticket.session){if ticket.lane!=old.ticket.lane||ticket.generation<=old.ticket.generation{return Err(Error::State("replacement requires a strictly newer complete Ticket"))}}
        let nonce=self.next_retire;self.next_retire=self.next_retire.checked_add(1).ok_or(Error::State("navigation identity exhausted"))?;
        let mut wire=self.next_wire;self.next_wire=self.next_wire.checked_add(1).ok_or(Error::State("wire session exhausted"))?;
        if wire==ticket.session{wire=self.next_wire;self.next_wire=self.next_wire.checked_add(1).ok_or(Error::State("wire session exhausted"))?;}
        Ok((nonce,Ticket{session:wire,lane:Lane::Directory,generation:ticket.generation}))
    }
    fn output(logical:Ticket,wire:Ticket,destination:SyncSender<DirectoryUpdate>,rx:Receiver<DirectoryUpdate>)->Result<RouteOutput>{
        Ok(RouteOutput{mapping:crate::compact_wire::Mapping::new(logical,wire).map_err(|e|backend(format!("wire binding: {e:?}")))?,rx,destination,pending:None,restores:VecDeque::new(),released:false,disconnected:false})
    }
    /// Returns preparation identity only. No old route changes until promotion ACK.
    pub fn search(&mut self,s:Search)->Result<NavigationId>{
        self.live()?;router::check_query_support(&self.config.root,&s.path,s.expected,s.scope,&s.options).map_err(Error::Unsupported)?;self.actor()?;
        if s.cancel.is_cancelled(){return Err(Error::State("search cancelled"))}
        let(nonce,wire)=self.reserve_navigation(s.ticket)?;let cap=self.actor()?.new_session(wire).map_err(backend)?;
        let(tx,rx)=mpsc::sync_channel(64);let output=Self::output(s.ticket,wire,s.reply,rx)?;
        let ready=self.actor()?.prepare_search_for(&cap,nonce,s.path.clone(),s.expected,s.scope,s.cancel.clone(),tx,s.query_generation,s.options).map_err(|e|backend(format!("compact preparation: {e:?}")))?;
        let route=Route{ticket:s.ticket,wire,identity:Arc::new(PanelIdentity{ticket:s.ticket}),cancel:s.cancel,cap:PanelCapability::Search(cap,s.scope),output};
        self.navigations.insert(nonce,Navigation{route,nonce,path:s.path,expected:s.expected,deadline:Instant::now()+Duration::from_secs(30),ready:ReadyReply::Search(ready),commit:None,prepared:None});
        Ok(NavigationId{nonce,owner:self.navigation_owner.clone()})
    }
    pub fn open_directory(&mut self,ticket:Ticket,path:PathBuf,expected:Option<FileId>,cancel:Cancel,reply:SyncSender<DirectoryUpdate>,query_generation:u64,options:ViewOptions)->Result<Option<NavigationId>>{
        self.live()?;fm_directory::service::check_scoped_options(&options).map_err(|e|Error::Unsupported(QuerySupportError::UnsupportedOptions(e)))?;
        let _lease=self.read_scope.authorize(&path).map_err(backend)?;
        if cancel.is_cancelled(){return Err(Error::State("directory open cancelled"))}
        let(nonce,wire)=self.reserve_navigation(ticket)?;let directory=self.directory.as_ref().unwrap();let cap=directory.new_session(wire).map_err(backend)?;
        let(tx,rx)=mpsc::sync_channel(64);let output=Self::output(ticket,wire,reply,rx)?;
        let ready=match directory.prepare_open_for(&cap,nonce,path.clone(),expected,cancel.clone(),tx,query_generation,options){Ok(rx)=>rx,Err(fm_directory::service::RetireError::Full)=>return Ok(None),Err(e)=>return Err(backend(format!("directory preparation: {e:?}")))};
        let route=Route{ticket,wire,identity:Arc::new(PanelIdentity{ticket}),cancel,cap:PanelCapability::Directory(cap),output};
        self.navigations.insert(nonce,Navigation{route,nonce,path,expected,deadline:Instant::now()+Duration::from_secs(30),ready:ReadyReply::Directory(ready),commit:None,prepared:None});
        Ok(Some(NavigationId{nonce,owner:self.navigation_owner.clone()}))
    }
    fn retire_route(&mut self,route:Route,nonce:u64){
        route.cancel.cancel();let id=route.wire.session;
        self.retiring.insert(id,Retirement{route,nonce,deadline:Instant::now()+CLEANUP_DEADLINE,reply:None,acked:false});self.cleanup_order.push_back(id);
    }
    pub(crate) fn cancel_navigations(&mut self){for n in self.navigations.values(){n.route.cancel.cancel();}}
    pub fn poll_navigation(&mut self,id:&NavigationId)->Result<Option<PanelLease>>{
        if !Arc::ptr_eq(&id.owner,&self.navigation_owner){return Err(Error::State("foreign navigation identity"))}
        if let Some(error)=&self.failure{return Err(Error::Backend(error.clone()))}
        if let Some(wire)=self.cancelled_navigations.get(&id.nonce).copied(){
            if self.retiring.contains_key(&wire){return Ok(None)}
            self.cancelled_navigations.remove(&id.nonce);
            return Err(Error::State("destination cancelled after commit admission; independent wire retirement acknowledged, promotion may have occurred"))
        }
        let mut n=self.navigations.remove(&id.nonce).ok_or(Error::State("navigation completed or missing"))?;
        if n.route.cancel.is_cancelled()||self.parent.is_cancelled()||self.closing||Instant::now()>=n.deadline{
            let committed_admission=n.commit.is_some();let wire=n.route.wire.session;
            self.retire_route(n.route,n.nonce);
            if committed_admission{self.cancelled_navigations.insert(id.nonce,wire);return Ok(None)}
            return Err(Error::State("destination preparation cancelled or expired before commit admission"))
        }
        let epoch=match &n.route.cap{PanelCapability::Directory(c)=>c.epoch(),PanelCapability::Search(c,_)=>c.epoch()};
        if n.prepared.is_none(){
            let receipt=match &n.ready{
                ReadyReply::Directory(rx)=>rx.try_recv().map(|r|r.map(|a|(a.ticket,a.epoch,a.nonce,a.root))),
                ReadyReply::Search(rx)=>rx.try_recv().map(|r|r.map(|a|(a.ticket,a.epoch,a.nonce,a.root))),
            };
            match receipt{
                Err(TryRecvError::Empty)=>{self.navigations.insert(id.nonce,n);return Ok(None)},
                Ok(Ok((ticket,e,nonce,root)))if ticket==n.route.wire&&e==epoch&&nonce==n.nonce&&root.path==n.path&&n.expected.is_none_or(|expected|expected==root.id)=>n.prepared=Some(root),
                other=>{self.retire_route(n.route,n.nonce);return Err(backend(format!("destination Ready refused/invalid/disconnected: {other:?}")))}
            }
        }
        if n.commit.is_none(){
            let request=match &n.route.cap{
                PanelCapability::Directory(cap)=>match self.directory.as_ref().unwrap().try_commit_prepared(cap,n.nonce){Ok(rx)=>Ok(Some(CommitReply::Directory(rx))),Err(fm_directory::service::RetireError::Full)=>Ok(None),Err(e)=>Err(format!("directory commit admission: {e:?}"))},
                PanelCapability::Search(cap,_)=>match self.actor()?.try_commit_prepared(cap,n.nonce){Ok(rx)=>Ok(Some(CommitReply::Search(rx))),Err(router::RetireError::Full)=>Ok(None),Err(e)=>Err(format!("compact commit admission: {e:?}"))},
            };
            match request{Ok(rx)=>n.commit=rx,Err(e)=>{self.retire_route(n.route,n.nonce);return Err(backend(e))}}
        }
        let result=match &n.commit{
            None=>{self.navigations.insert(id.nonce,n);return Ok(None)},
            Some(CommitReply::Directory(rx))=>rx.try_recv().map(|r|r.map(|a|(a.ticket,a.epoch,a.nonce,a.root))),
            Some(CommitReply::Search(rx))=>rx.try_recv().map(|r|r.map(|a|(a.ticket,a.epoch,a.nonce,a.root))),
        };
        match result{
            Err(TryRecvError::Empty)=>{self.navigations.insert(id.nonce,n);Ok(None)},
            Ok(Ok((ticket,e,nonce,root)))if ticket==n.route.wire&&e==epoch&&nonce==n.nonce&&n.prepared.as_ref()==Some(&root)=>{
                // Final cancellation check is before logical promotion; backend has
                // only promoted its independent wire instance, never the old route.
                if n.route.cancel.is_cancelled()||self.parent.is_cancelled(){let wire=n.route.wire.session;self.retire_route(n.route,n.nonce);self.cancelled_navigations.insert(id.nonce,wire);return Ok(None)}
                let lease=PanelLease{identity:n.route.identity.clone()};
                if let Some(old)=self.routes.insert(n.route.ticket.session,n.route){self.retire_route(old,n.nonce);}
                Ok(Some(lease))
            },
            Ok(Err(e))=>{self.retire_route(n.route,n.nonce);Err(backend(e))},
            other=>{self.retire_route(n.route,n.nonce);self.fail(format!("destination promotion outcome unknown; no retry: {other:?}"))},
        }
    }
    /// Supervisor calls only after the one-shot navigation reply was delivered.
    pub(crate) fn release_projection(&mut self,lease:&PanelLease)->Result<()>{
        let r=self.routes.get_mut(&lease.ticket().session).ok_or(Error::State("missing promoted route"))?;
        if !Arc::ptr_eq(&r.identity,&lease.identity){return Err(Error::State("foreign projection lease"))}r.output.released=true;Ok(())
    }
    fn credit_count(&self)->usize{self.relays.len()+self.routes.values().map(|r|r.output.restores.len()).sum::<usize>()+self.retiring.values().map(|r|r.route.output.restores.len()).sum::<usize>()}
    pub fn send(&mut self,lease:&PanelLease,mut command:DirectoryCommand)->Result<()>{
        self.live()?;let _lease=self.read_scope.directory_command(&command).map_err(backend)?;
        let ticket=command_ticket(&command).ok_or(Error::State("command lacks an exact panel ticket"))?;
        let route=self.routes.get(&ticket.session).ok_or(Error::State("unknown application panel session"))?;
        if route.ticket!=ticket||!Arc::ptr_eq(&route.identity,&lease.identity){return Err(Error::State("stale application panel lease"))}
        if let PanelCapability::Search(_,scope)=&route.cap{
            if matches!(&command,DirectoryCommand::RestoreSelectionMemory{..}){return Err(Error::Unsupported(QuerySupportError::UnsupportedOptions("Navigation selection belongs to a live directory, not search".into())))}
            if let DirectoryCommand::Options{options,..}=&command{router::check_query_support(&self.config.root,&self.config.root.path,Some(self.config.root.id),*scope,options).map_err(Error::Unsupported)?;}
            if !matches!(&command,DirectoryCommand::Page{..}|DirectoryCommand::Options{..}|DirectoryCommand::Refresh{..}|DirectoryCommand::Select{..}|DirectoryCommand::Anchor{..}|DirectoryCommand::Capture{..}|DirectoryCommand::CaptureSelection{..}|DirectoryCommand::Details{..}|DirectoryCommand::CaptureMemory{..}|DirectoryCommand::RestoreMemory{..}){return Err(Error::Unsupported(QuerySupportError::UnsupportedOptions("command not integrated for compact search".into())))}
        }
        if matches!(&route.cap,PanelCapability::Directory(_)){fm_directory::service::check_scoped_command(&command).map_err(|e|Error::Unsupported(QuerySupportError::UnsupportedOptions(e)))?;}
        let restore=match &command{DirectoryCommand::RestoreMemory{request,..}|DirectoryCommand::RestoreSelectionMemory{request,..}=>Some(*request),_=>None};
        let needs_credit=restore.is_some()||matches!(&command,DirectoryCommand::Capture{..}|DirectoryCommand::CaptureSelection{..}|DirectoryCommand::CaptureOpenDirectory{..}|DirectoryCommand::CaptureMemory{..}|DirectoryCommand::SelectVisibleRow{..}|DirectoryCommand::ExpandObserved{..});
        if needs_credit&&self.credit_count()>=REPLY_CREDITS{return Err(Error::State("bounded reply credit exhausted"))}
        let relay=DirectReply::reserve(&mut command,route);let mut mapping=route.output.mapping.trial();mapping.command(&mut command).map_err(|e|backend(format!("wire command: {e:?}")))?;
        match &route.cap{PanelCapability::Directory(cap)=>self.directory.as_ref().unwrap().send_for(cap,command).map_err(backend)?,PanelCapability::Search(cap,_)=>self.actor()?.send_for(cap,Command::Directory(command)).map_err(backend)?}
        let route=self.routes.get_mut(&ticket.session).unwrap();route.output.mapping=mapping;if let Some(request)=restore{route.output.restores.push_back(request);}if let Some(relay)=relay{self.relays.push_back(relay);}Ok(())
    }
    pub fn close_panel(&mut self,lease:&PanelLease)->Result<()>{
        self.live()?;let ticket=lease.ticket();let route=self.routes.get(&ticket.session).ok_or(Error::State("unknown application panel session"))?;
        if route.ticket!=ticket||!Arc::ptr_eq(&route.identity,&lease.identity){return Err(Error::State("stale application close lease"))}
        let nonce=self.next_retire;self.next_retire=self.next_retire.checked_add(1).ok_or(Error::State("retirement identity exhausted"))?;
        let route=self.routes.remove(&ticket.session).unwrap();self.retire_route(route,nonce);Ok(())
    }
    /// Fair nonblocking output and retirement progress. Full UI never stops native
    /// retire/cancel admission; retained terminal credits remain charged.
    pub fn poll_cleanup(&mut self)->Result<bool>{
        self.poll_cleanup_with_activity().map(|(settled, _)| settled)
    }
    pub(crate) fn poll_cleanup_with_activity(&mut self)->Result<(bool,bool)>{
        if let Some(e)=&self.failure{return Err(Error::Backend(e.clone()))}
        let mut delivered=false;
        let count=self.relays.len();for _ in 0..count{let mut r=self.relays.pop_front().unwrap();if r.poll(){delivered=true;}else{self.relays.push_back(r);}}
        for route in self.routes.values_mut(){delivered|=route.output.poll(route.ticket,false);}
        let count=self.cleanup_order.len().min(CLEANUP_STEPS);
        for _ in 0..count{
            let id=self.cleanup_order.pop_front().unwrap();let mut pending=self.retiring.remove(&id).unwrap();
            // Native ACK timeout is separate from UI terminal delivery. Full UI
            // cannot turn a completed retirement into a false native failure.
            if !pending.acked&&Instant::now()>=pending.deadline{self.retiring.insert(id,pending);return self.fail("backend retirement deadline exceeded; runtime stopped dirty")}
            if !pending.acked&&pending.reply.is_none(){
                let admitted=match &pending.route.cap{
                    PanelCapability::Directory(cap)=>match self.directory.as_ref().unwrap().try_retire(cap,pending.nonce){Ok(rx)=>Ok(Some(RetirementReply::Directory(rx))),Err(fm_directory::service::RetireError::Full)=>Ok(None),Err(e)=>Err(format!("directory retirement refused: {e:?}"))},
                    PanelCapability::Search(cap,_)=>match self.actor()?.try_retire(cap,pending.nonce){Ok(rx)=>Ok(Some(RetirementReply::Search(rx))),Err(router::RetireError::Full)=>Ok(None),Err(e)=>Err(format!("compact retirement refused: {e:?}"))},
                };
                match admitted{Ok(rx)=>pending.reply=rx,Err(e)=>{self.retiring.insert(id,pending);return self.fail(e)}}
            }
            if !pending.acked{
                let result=match &pending.reply{None=>Ok(None),Some(RetirementReply::Directory(rx))=>match rx.try_recv(){Ok(Ok(a))=>Ok(Some((a.ticket,a.nonce,a.epoch))),Ok(Err(e))=>Err(e),Err(TryRecvError::Empty)=>Ok(None),Err(e)=>Err(e.to_string())},Some(RetirementReply::Search(rx))=>match rx.try_recv(){Ok(Ok(a))=>Ok(Some((a.ticket,a.nonce,a.epoch))),Ok(Err(e))=>Err(e),Err(TryRecvError::Empty)=>Ok(None),Err(e)=>Err(e.to_string())}};
                let epoch=match &pending.route.cap{PanelCapability::Directory(c)=>c.epoch(),PanelCapability::Search(c,_)=>c.epoch()};
                match result{Ok(Some((ticket,nonce,e)))if ticket==pending.route.wire&&nonce==pending.nonce&&e==epoch=>pending.acked=true,Ok(None)=>{},other=>{self.retiring.insert(id,pending);return self.fail(format!("invalid/failed retirement ACK: {other:?}"))}}
            }
            delivered|=pending.route.output.poll(pending.route.ticket,true);
            if !pending.acked||!pending.route.output.restores.is_empty()||self.relays.iter().any(|r|r.wire==id){self.retiring.insert(id,pending);self.cleanup_order.push_back(id);}
        }
        Ok((self.retiring.values().all(|r|r.acked)&&self.navigations.is_empty(),delivered))
    }
    pub(crate) fn outputs_settled(&self)->bool{self.relays.is_empty()&&self.routes.values().all(|r|r.output.restores.is_empty())&&self.retiring.values().all(|r|r.route.output.restores.is_empty())}
    /// Preference producers are clones of the ONE settings owner's bounded queue.
    /// Callers must drop every clone before normal drain can finish.
    pub fn preferences(&self)->Result<SyncSender<Snapshot>>{
        if self.draining{return Err(Error::State("settings admission closed"))}
        Ok(self.owner.as_ref().ok_or(Error::State("settings owner missing"))?.preferences.clone())
    }
    /// Test-only observation of the real Store-success hook, never a save attempt.
    #[cfg(feature="experimental-compact-test-hooks")]
    pub fn test_successful_save_revision(&self)->Result<u64>{
        Ok(self.owner.as_ref().ok_or(Error::State("settings owner missing"))?.test_successful_save_revision())
    }
    pub fn try_receipt(&self)->Result<Option<PreferenceReceipt>>{
        match self.owner.as_ref().ok_or(Error::State("settings owner missing"))?.receipts.try_recv(){
            Ok(r)=>Ok(Some(r)),Err(TryRecvError::Empty)=>Ok(None),
            Err(TryRecvError::Disconnected) if self.draining=>Ok(None), // poll_drain still verifies actual delivery and errors.
            Err(e)=>Err(backend(e)),
        }
    }
    /// Panel Close is separate. This requests real native close followed by
    /// registry Clean. Pause/emergency paths never call this method implicitly.
    pub fn begin_close(&mut self)->Result<()>{
        self.live()?;self.actor()?;
        if self.retiring.values().any(|r|!r.acked)||!self.navigations.is_empty(){return Err(Error::State("poll_cleanup must finish earlier switches before normal close"))}
        let end=self.next_retire.checked_add(self.routes.len() as u64).ok_or(Error::State("retirement identity exhausted"))?;
        self.closing=true;
        let routes=std::mem::take(&mut self.routes);
        for (_,route) in routes{let nonce=self.next_retire;self.next_retire+=1;self.retire_route(route,nonce);}
        debug_assert_eq!(self.next_retire,end);
        Ok(())
    }
    pub fn poll_close(&mut self)->Result<bool>{
        if let Some(e)=&self.failure{return Err(Error::Backend(e.clone()))}
        if self.clean{return Ok(true)}
        if !self.closing{return Err(Error::State("normal close not requested"))}
        if !self.poll_cleanup()?{return Ok(false)}
        if self.close.is_none(){self.close=Some(self.actor()?.close_normal().map_err(backend)?);}
        match self.close.as_ref().unwrap().try_recv(){
            Err(TryRecvError::Empty)=>Ok(false),
            Err(e)=>self.fail(e),
            Ok(Err(e))=>self.fail(e),
            Ok(Ok(()))=>{self.close.take();self.clean=true;Ok(true)},
        }
    }
    /// Stop business producers and submit final preference Snapshot first.
    /// A successful Clean reply must precede the registry request cutoff.
    pub fn begin_drain(&mut self)->Result<()>{
        if !self.clean{return Err(Error::State("native close and Clean not confirmed"))}
        if !self.draining{self.owner.as_mut().unwrap().begin_drain().map_err(backend)?;self.draining=true;}
        Ok(())
    }
    /// Does not consume preference ACKs on behalf of the application. Caller
    /// calls try_receipt, handles each save result, and drops all sender clones.
    pub fn poll_drain(&mut self)->Result<Option<DrainReport>>{
        if let Some(report)=&self.drained{return Ok(Some(report.clone()))}
        if !self.draining{return Err(Error::State("normal drain not requested"))}
        let owner=self.owner.as_mut().unwrap();
        let Some(report)=owner.poll_drain().map_err(backend)? else{return Ok(None)};
        let joined=owner.join_drained().map_err(backend)?;
        if joined!=report{return self.fail("settings drain receipt changed")}
        self.drained=Some(report.clone());Ok(Some(report))
    }
}
impl Drop for Runtime{
    fn drop(&mut self){
        // Never call close_normal here: destruction is emergency cancellation.
        self.parent.cancel();
        if let Some(mut source)=self.admission.take(){source.cancel();drop(source);}
        if let Some(worker)=self.starting.take(){if let Ok(result)=worker.join(){drop(result);}}
        drop(self.actor.take());drop(self.directory.take());
        if let Some(owner)=self.owner.take(){drop(owner);}
    }
}
fn command_ticket(c:&DirectoryCommand)->Option<Ticket>{
    match c{
        DirectoryCommand::Close(_)|DirectoryCommand::FileOperationChanged { .. }=>None,
        DirectoryCommand::FolderSizeValidatePending{binding,..}|DirectoryCommand::FolderSizeCandidates{binding,..}=>Some(binding.ticket),
        DirectoryCommand::FolderSizeOrder{publication,..}=>Some(publication.binding.ticket),
        DirectoryCommand::Open{ticket,..}|DirectoryCommand::Rebind{ticket,..}
        |DirectoryCommand::Refresh{ticket,..}|DirectoryCommand::Options{ticket,..}
        |DirectoryCommand::Expand{ticket,..}|DirectoryCommand::ExpandObserved{ticket,..}
        |DirectoryCommand::Page{ticket,..}|DirectoryCommand::Anchor{ticket,..}
        |DirectoryCommand::Select{ticket,..}|DirectoryCommand::FocusFile{ticket,..}|DirectoryCommand::AlphabetJump{ticket,..}|DirectoryCommand::Diagnostics{ticket,..}
        |DirectoryCommand::Compare{ticket,..}
        |DirectoryCommand::Details{ticket,..}|DirectoryCommand::Capture{ticket,..}
        |DirectoryCommand::CaptureSelection{ticket,..}|DirectoryCommand::SelectVisibleRow{ticket,..}
        |DirectoryCommand::ToggleVisibleRow{ticket,..}|DirectoryCommand::CaptureOpenDirectory{ticket,..}
        |DirectoryCommand::CaptureMemory{ticket,..}|DirectoryCommand::RestoreSelectionMemory{ticket,..}|DirectoryCommand::RestoreMemory{ticket,..}=>Some(*ticket),
    }
}
#[cfg(test)]
#[path="compact_runtime_tests.rs"]
mod tests;
