//! Independently verified sources, with no snapshot fallback after live failure.
use super::*;
#[derive(Clone,Debug,PartialEq,Eq,serde::Serialize,serde::Deserialize)]
pub struct LiveBinding{pub pid:u32,pub creation_time:u64,pub source_id:String,pub incarnation:u64,pub nonce:[u8;16],pub query_pipe:String,pub control_pipe:String}
#[derive(Clone)]enum Mode{Snapshot,Live(LiveBinding),Unavailable,
 #[cfg(feature="experimental-native-filename-index")]
 Native(Option<Arc<super::native::Source>>),
}
impl Mode {
 fn mutable(&self)->bool {
  match self {
   Mode::Live(_) => true,
   #[cfg(feature="experimental-native-filename-index")]
   Mode::Native(_) => true,
   _=>false,
  }
 }
}
struct Registry{root:Option<LocatedFile>,mode:Mode,lease:Cancel,epoch:u64,retired:Option<(LiveBinding,bool)>}
impl Registry{fn new()->Self{Self{root:None,mode:Mode::Snapshot,lease:Cancel::default(),epoch:1,retired:None}}fn replace(&mut self,mode:Mode){self.lease.cancel();self.lease=Cancel::default();self.epoch=self.epoch.checked_add(1).expect("source epoch exhausted");self.mode=mode;self.retired=None;}
 // Health failure alone is not a stop authorization. Preserve its exact origin
 // so a later owner deactivation can arm this slot without reviving a peer.
 fn lose(&mut self){let b=match &self.mode{Mode::Live(b)=>Some(b.clone()),_=>None};self.replace(Mode::Unavailable);self.retired=b.map(|v|(v,false));}
 fn deactivate(&mut self,b:&LiveBinding)->bool{
  let exact=match &self.mode{Mode::Live(old)=>old==b,Mode::Unavailable=>self.retired.as_ref().is_some_and(|(old,explicit)|old==b&&!*explicit),_=>false};
  if exact{self.replace(Mode::Unavailable);self.retired=Some((b.clone(),true));}exact
 }
}
struct Source {config:Config, state:Registry}
struct Catalog {
    sources: Vec<Source>,
    epoch: u64,
    remote: Option<(u32,u64)>,
    history: super::fanout::History,
    native_limit: Option<u32>,
    native_complete: bool,
    #[cfg(feature = "experimental-native-filename-index")]
    last_native_revocation: u64,
}
impl Catalog {
    fn new()->Self {
        Self { sources:vec![], epoch:1, remote:None, history:Default::default(), native_limit:None, native_complete:false,
            #[cfg(feature = "experimental-native-filename-index")]
            last_native_revocation: 1,
        }
    }
    fn advance(&mut self) {
        self.epoch = self.epoch.checked_add(1).expect("source epoch exhausted");
        self.history.clear();
    }

    fn changed(&mut self) {
        self.advance();
        #[cfg(feature = "experimental-native-filename-index")]
        { self.last_native_revocation = self.epoch; }
    }
}
static STATE:OnceLock<Mutex<Catalog>>=OnceLock::new();
fn state()->&'static Mutex<Catalog>{STATE.get_or_init(||Mutex::new(Catalog::new()))}
pub(super)fn epoch()->u64{state().lock().map(|s|s.epoch).unwrap_or(0)}
fn same_config(a:&Config,b:&Config)->bool{a.compound_client==b.compound_client&&a.root==b.root&&a.endpoint==b.endpoint&&a.server_pid==b.server_pid}
pub(super) fn serving_endpoints() -> Vec<QueryEndpoint> {
    endpoint_set().endpoints
}

pub(super) fn endpoint_set() -> EndpointSet {
    let catalog = state().lock().unwrap_or_else(|error| error.into_inner());
    EndpointSet { owner: std::process::id(), authority: catalog.epoch, endpoints: endpoints(&catalog),
        native_complete: catalog.native_limit.map(|_| catalog.native_complete) }
}

fn endpoints(catalog: &Catalog) -> Vec<QueryEndpoint> {
    catalog.sources.iter().filter_map(|source| {
        let live = match &source.state.mode {
            Mode::Unavailable => return None,
            Mode::Snapshot => None,
            Mode::Live(binding) => Some(binding.clone()),
            #[cfg(feature = "experimental-native-filename-index")]
            Mode::Native(_) => None,
        };
        Some(QueryEndpoint { config: source.config.clone(), live,
            #[cfg(feature = "experimental-native-filename-index")]
            native: matches!(source.state.mode, Mode::Native(_)),
        })
    }).collect()
}

pub(super) fn replace_borrowed_endpoints(
    source: &EndpointSet, scope: &fm_index::read_scope::ReadScope,
) -> Result<(), String> {
    let endpoints = &source.endpoints;
    if !super::broker::enabled() || endpoints.len() > 26 {
        return Err("Too many borrowed search endpoints".into());
    }
    let mut roots = HashSet::new();
    let mut paths = HashSet::new();
    let mut next = Vec::with_capacity(endpoints.len());
    for endpoint in endpoints {
        let config = &endpoint.config;
        if !roots.insert(config.root.id) || !paths.insert(&config.root.path) {
            return Err("Duplicate borrowed source identity".into());
        }
        let mode = borrowed_mode(source.owner, endpoint, scope)?;
        let mut registry = Registry::new();
        registry.root = Some(config.root.clone());
        registry.replace(mode);
        next.push(Source { config: config.clone(), state: registry });
    }
    let mut current = state().lock().map_err(|_| "Search catalog lock poisoned")?;
    let remote = (source.owner != 0 && source.authority != 0).then_some((source.owner, source.authority));
    let native = cfg!(feature = "experimental-native-filename-index")
        && (source.native_complete.is_some() || endpoints.iter().any(QueryEndpoint::is_native));
    if native && endpoints.iter().any(|endpoint| !endpoint.is_native()) {
        return Err("A native catalog cannot contain other search endpoints".into());
    }
    let native_limit = native.then_some(1000);
    if current.remote == remote && self::endpoints(&current) == *endpoints {
        current.native_limit = native_limit;
        current.native_complete = source.native_complete.unwrap_or_default();
        return Ok(());
    }
    for retired in &mut current.sources {
        retired.state.lease.cancel();
    }
    current.sources = next;
    current.remote = remote;
    current.native_limit = native_limit;
    current.native_complete = source.native_complete.unwrap_or_default();
    current.changed();
    SOURCE_HEALTHY.store(!current.sources.is_empty(), Ordering::Release);
    Ok(())
}

fn borrowed_mode(owner: u32, endpoint: &QueryEndpoint, scope: &fm_index::read_scope::ReadScope) -> Result<Mode, String> {
    let config = &endpoint.config;
    #[cfg(feature = "experimental-native-filename-index")]
    if endpoint.native {
        if owner == 0 || config.server_pid != owner || config.compound_client || !config.endpoint.is_empty()
            || endpoint.live.is_some() || super::native::directory(&config.root.path)? != config.root
        {
            return Err("Borrowed native source identity changed".into());
        }
        return Ok(Mode::Native(None));
    }
    let _ = owner;
    if let Some(live) = &endpoint.live {
        if config.compound_client || config.server_pid != live.pid || config.endpoint != live.query_pipe
            || scope.inspect(&config.root.path).ok().filter(|entry| entry.is_dir).map(|entry| entry.file) != Some(config.root.clone())
        {
            return Err("Borrowed live source identity changed".into());
        }
        Ok(Mode::Live(live.clone()))
    } else {
        super::validate_static_root(config, scope)?;
        Ok(Mode::Snapshot)
    }
}

#[cfg(feature = "experimental-native-filename-index")]
pub(super) fn publish_native(
    paths: &[PathBuf], quick_limit: u32, live: Option<&fm_index::native_filename_index::LiveIndex>,
) -> Result<bool, String> {
    if super::broker::enabled() || paths.len() > 64 || !(1..=1000).contains(&quick_limit) {
        return Err("Invalid native index launcher or source budget".into());
    }
    let (observed, attached) = {
        let catalog = state().lock().map_err(|_| "Search catalog lock poisoned")?;
        if catalog.native_limit.is_none() && !catalog.sources.is_empty() {
            return Err("Native snapshots require their own catalog".into());
        }
        let attached = catalog.sources.iter().filter_map(|source| {
            let Mode::Native(Some(reader)) = &source.state.mode else { return None; };
            Some((source.config.clone(), Arc::clone(reader)))
        }).collect::<Vec<_>>();
        (catalog.epoch, attached)
    };
    let mut paths = paths.to_vec();
    paths.sort_unstable();
    paths.dedup();
    // Keep storage admission through publication so an eject can find and
    // release every cached connection just opened by this refresh.
    let mut reads = Vec::with_capacity(paths.len());
    let mut next = Vec::<(Config, Arc<super::native::Source>)>::with_capacity(paths.len());
    for path in &paths {
        let changes = live.and_then(|index| index.changes_for(path));
        let (config, reader) = if let Some((config, reader)) = attached.iter().find(|(_, reader)| {
            reader.storage() == path && reader.same_changes(changes.as_ref())
        }) {
            (config.clone(), Arc::clone(reader))
        } else {
            reads.push(fm_contracts::volume_reads().enter(path, false, &Cancel::default())?);
            let (config, reader) = super::native::Source::open(path, quick_limit, changes)?;
            (config, Arc::new(reader))
        };
        if next.iter().any(|(other, _)| {
            other.root.id == config.root.id || config.root.path.starts_with(&other.root.path)
                || other.root.path.starts_with(&config.root.path)
        }) {
            return Err("Duplicate or overlapping native index roots".into());
        }
        next.push((config, reader));
    }
    let mut catalog = state().lock().map_err(|_| "Search catalog lock poisoned")?;
    if catalog.epoch != observed { return Err("Search sources changed during publication".into()); }
    if catalog.native_limit == Some(quick_limit) && catalog.sources.len() == next.len()
        && attached.len() == next.len() && attached.iter().zip(&next).all(|((a, old), (b, new))| same_config(a,b) && Arc::ptr_eq(old,new))
    {
        return Ok(false);
    }
    let added_only = catalog.native_limit == Some(quick_limit)
        && attached.len() == catalog.sources.len() && attached.len() < next.len()
        && attached.iter().all(|(old_config, old)| next.iter().any(|(config, new)| {
            same_config(old_config, config) && Arc::ptr_eq(old, new)
        }));
    for source in &catalog.sources { source.state.lease.cancel(); }
    catalog.sources = next.into_iter().map(|(config, reader)| {
        let mut state = Registry::new();
        state.root = Some(config.root.clone());
        state.replace(Mode::Native(Some(reader)));
        Source { config, state }
    }).collect();
    catalog.native_limit = Some(quick_limit);
    if added_only { catalog.advance(); } else { catalog.changed(); }
    SOURCE_HEALTHY.store(!catalog.sources.is_empty(), Ordering::Release);
    Ok(true)
}

#[cfg(feature = "experimental-native-filename-index")]
pub(super) fn native_addition_since(epoch: u64) -> bool {
    state().lock().is_ok_and(|catalog| {
        catalog.native_limit.is_some() && (catalog.last_native_revocation..catalog.epoch).contains(&epoch)
    })
}

pub(super) fn native_limit() -> Option<u32> {
    state().lock().ok()?.native_limit
}

#[cfg(feature = "experimental-native-filename-index")]
pub(super) fn release_native_readers_on(volumes: &[PathBuf]) -> Result<(), String> {
    let catalog = state().lock().map_err(|error| error.to_string())?;
    for source in &catalog.sources {
        if let Mode::Native(Some(reader)) = &source.state.mode {
            reader.release_device_cache(volumes)?;
        }
    }
    Ok(())
}

#[cfg(feature = "experimental-native-filename-index")]
pub(super) fn release_idle_native_readers(now: Instant) -> usize {
    let Ok(catalog) = state().lock() else { return 0; };
    let readers = catalog.sources.iter().filter_map(|source| match &source.state.mode {
        Mode::Native(Some(reader)) => Some(Arc::clone(reader)),
        _ => None,
    }).collect::<Vec<_>>();
    drop(catalog);
    readers.iter().filter(|reader| reader.release_idle_cache(now)).count()
}

#[cfg(feature = "experimental-native-filename-index")]
pub(super) fn release_native_readers_now(drop_connections: bool) -> usize {
    let Ok(catalog) = state().lock() else { return 0; };
    let readers = catalog.sources.iter().filter_map(|source| match &source.state.mode {
        Mode::Native(Some(reader)) => Some(Arc::clone(reader)),
        _ => None,
    }).collect::<Vec<_>>();
    drop(catalog);
    readers.iter().filter(|reader| reader.release_cache_now(drop_connections)).count()
}

pub(super) fn native_pending() -> bool {
    state().lock().is_ok_and(|catalog| catalog.native_limit.is_some()
        && catalog.sources.iter().all(|source| matches!(source.state.mode, Mode::Unavailable)))
}

pub(super) fn native_coverage_complete() -> bool {
    state().lock().is_ok_and(|catalog| catalog.native_complete && !catalog.sources.is_empty()
        && catalog.sources.iter().all(|source| !matches!(source.state.mode, Mode::Unavailable)))
}

#[cfg(feature = "experimental-native-filename-index")]
pub(super) fn set_native_coverage_complete(complete: bool) -> bool {
    let Ok(mut catalog) = state().lock() else { return false; };
    if catalog.native_limit.is_none() || catalog.native_complete == complete { return false; }
    catalog.native_complete = complete;
    true
}

fn brokered(
    build: impl FnOnce(u64, u64) -> Result<super::broker::QueryRequest, String>, cancel: &Cancel,
) -> Result<super::broker::QueryReply, String> {
    let (epoch, (owner, remote)) = {
        let state = state().lock().map_err(|_| "Search catalog lock poisoned")?;
        (state.epoch, state.remote.ok_or("Search launcher is unavailable")?)
    };
    let result = super::broker::invoke(build(epoch, remote)?, owner, remote, cancel)?;
    if self::epoch() != epoch || cancel.is_cancelled() { return Err("Search source changed".into()); }
    Ok(result)
}

pub(super) fn borrow_directory_scope(mut scope: IndexDirectoryScope) -> Result<IndexDirectoryScope, String> {
    let catalog = state().lock().map_err(|_| "Search catalog lock poisoned")?;
    let current = catalog.remote.is_some_and(|(_, epoch)| epoch == scope.authority_epoch);
    if !current || !catalog.sources.iter().any(|source| {
        key(&source.config) == scope.source_key && source.config.root.id.volume == scope.directory.id.volume
            && scope.directory.path.starts_with(&source.config.root.path)
    }) {
        return Err("Indexed directory source changed".into());
    }
    scope.authority_epoch = catalog.epoch;
    Ok(scope)
}
fn key(c:&Config)->String{format!("{:?}|{}",c.root.id,c.root.path.display())}
fn current(e:u64,lease:&Cancel)->Result<(),String>{if lease.is_cancelled()||epoch()!=e{Err("Source set changed; old reply revoked".into())}else{Ok(())}}
fn selected(c:&Config)->Result<(Mode,Cancel,u64),String>{let s=state().lock().map_err(|_|"source lock poisoned")?;let v=s.sources.iter().find(|v|v.config.root==c.root).ok_or("Source not registered")?;if !same_config(&v.config,c){return Err("Source peer changed".into())}Ok((v.state.mode.clone(),v.state.lease.clone(),s.epoch))}
#[cfg(test)]fn admit(c:Config,mode:Mode)->Result<(),String>{let mut s=state().lock().map_err(|_|"source lock poisoned")?;admit_locked(&mut s,c,mode)}
fn admit_locked(s:&mut Catalog,c:Config,mode:Mode)->Result<(),String>{
 if s.native_limit.is_some(){return Err("Native index owns this catalog".into())}
 if let Some(i)=s.sources.iter().position(|v|v.config.root.id==c.root.id||v.config.root.path==c.root.path){
  if s.sources[i].config.root!=c.root{return Err("Root identity/path changed; explicit removal is required".into())}
  if same_config(&s.sources[i].config,&c)&&match (&s.sources[i].state.mode,&mode){(Mode::Snapshot,Mode::Snapshot)=>true,(Mode::Live(a),Mode::Live(b))=>a==b,_=>false}{return Ok(())}
  s.sources[i].state.replace(mode);s.sources[i].config=c;
 }else{if s.sources.len()>=26{return Err("At most 26 explicitly registered sources".into())}let mut r=Registry::new();r.root=Some(c.root.clone());r.replace(mode);s.sources.push(Source{config:c,state:r});}
 s.changed();Ok(())}
pub(super)fn ensure_configured(c:&Config,cancel:&Cancel)->Result<(),String>{
 {let s=state().lock().map_err(|_|"source lock poisoned")?;
 if s.native_limit.is_some(){return Err("Native index owns this catalog".into())}
 if let Some(v)=s.sources.iter().find(|v|v.config.root.id==c.root.id||v.config.root.path==c.root.path){
  // A live-first client is initialized with its already authenticated config.
  // Ordinary startup cannot replace an existing/tombstoned slot.
  if same_config(&v.config,c)&&!matches!(v.state.mode,Mode::Unavailable){return Ok(())}
  return Err("Existing source requires an exact authority transition".into())
 }}
 super::transport::status(c,cancel)?;
 let mut s=state().lock().map_err(|_|"source lock poisoned")?;
 if cancel.is_cancelled()||s.sources.iter().any(|v|v.config.root.id==c.root.id||v.config.root.path==c.root.path){return Err("Source changed during initial admission".into())}
 admit_locked(&mut s,c.clone(),Mode::Snapshot)
}
pub fn source_ready_for(root:&LocatedFile)->bool{state().lock().is_ok_and(|s|s.sources.iter().any(|v|v.config.root==*root&&!matches!(v.state.mode,Mode::Unavailable)))}
pub fn source_configured_for(root:&LocatedFile)->bool{state().lock().is_ok_and(|s|s.sources.iter().any(|v|v.config.root==*root))}
pub(super)fn shutdown(){if let Ok(mut s)=state().lock(){for v in &mut s.sources{v.state.replace(Mode::Unavailable)}s.changed();}}
pub(super)fn path_admitted(path:&std::path::Path)->bool{state().lock().is_ok_and(|s|s.sources.iter().any(|v|!matches!(v.state.mode,Mode::Unavailable)&&path.starts_with(&v.config.root.path)))}
pub(super)fn identity_admitted(file:&LocatedFile)->bool{state().lock().is_ok_and(|s|s.sources.iter().any(|v|!matches!(v.state.mode,Mode::Unavailable)&&file.path.starts_with(&v.config.root.path)&&file.id.volume==v.config.root.id.volume))}
pub(super) fn cached_network_result(file: &LocatedFile) -> bool {
    #[cfg(feature = "experimental-native-filename-index")]
    {
        return state().lock().is_ok_and(|catalog| catalog.sources.iter().any(|source| {
            let Mode::Native(Some(reader)) = &source.state.mode else { return false; };
            let root = &source.config.root;
            reader.is_network() && file.path != root.path && file.path.starts_with(&root.path)
                && file.id == super::native::cached_network_id(&file.path, root.id.volume)
        }));
    }
    #[cfg(not(feature = "experimental-native-filename-index"))]
    {
        let _ = file;
        false
    }
}
pub(super)fn coverage_label()->String{let Ok(s)=state().lock()else{return "Source status unavailable".into()};let ready=s.sources.iter().filter(|v|!matches!(v.state.mode,Mode::Unavailable)).count();format!("可用索引磁盘 {} / {}；仅搜索当前可用的磁盘",ready,s.sources.len())}
/// Caller still owns each helper. Query admission never starts or elevates one.
pub fn activate_live_source(root:&LocatedFile,b:LiveBinding)->Result<(),String>{
 if configured()&&!super::multiple_sources_allowed(){return Err("Isolated QA query cannot add another source".into())}
 let scope=fm_index::read_scope::ReadScope::ordinary();let inspected=scope.inspect(&root.path).map_err(|_|"Source not visible to ordinary user")?;if !inspected.is_dir||inspected.file!=*root{return Err("Source identity changed".into())}
 // Compare the slot across the blocking status exchange. A late live reply
 // must not resurrect an authority that was retired/replaced in the interim.
 let observed=state().lock().map_err(|_|"source lock poisoned")?.sources.iter().find(|v|v.config.root==*root).map(|v|v.state.epoch);
 live_status(&b,&super::live_transport::Cancel::default())?;
 let c=Config{compound_client:false,endpoint:b.query_pipe.clone(),server_pid:b.pid,root:root.clone()};
 {let mut s=state().lock().map_err(|_|"source lock poisoned")?;
  if s.sources.iter().find(|v|v.config.root==*root).map(|v|v.state.epoch)!=observed || CLIENT.get().is_some_and(|c|c.stop.is_cancelled()){return Err("Live activation was superseded".into())}
  if s.sources.iter().any(|v|v.config.root!=*root&&matches!(&v.state.mode,Mode::Live(old)if old.source_id==b.source_id)){return Err("Live source ID is already bound to another root".into())}
  admit_locked(&mut s,c.clone(),Mode::Live(b.clone()))?;
 }
 if !configured(){if let Err(e)=super::configure_scoped(c,scope,None,true){let _=deactivate_live_source(&b);return Err(e)}}SOURCE_HEALTHY.store(true,Ordering::Release);Ok(())
}
/// Exact stale exit notices cannot revoke a newer helper or another drive.
pub fn deactivate_live_source(b:&LiveBinding)->Result<(),String>{let mut s=state().lock().map_err(|_|"source lock poisoned")?;let mut changed=false;for v in &mut s.sources{if v.state.deactivate(b){changed=true}}if changed{s.changed()}SOURCE_HEALTHY.store(s.sources.iter().any(|v|!matches!(v.state.mode,Mode::Unavailable)),Ordering::Release);Ok(())}
// Only the owner that retained the stopped process handle may request
// handoff, after verifying exit and the new read-only Host hello/commit.
fn handoff_ticket(s:&Catalog,c:&Config,b:&LiveBinding)->Result<u64,String>{
 let v=s.sources.iter().find(|v|v.config.root==c.root).ok_or("Stopped source is absent")?;
 if !matches!(v.state.mode,Mode::Unavailable)||v.config.server_pid!=b.pid||v.config.endpoint!=b.query_pipe||
    !v.state.retired.as_ref().is_some_and(|(old,explicit)|*explicit&&old==b)||
    c.server_pid==0||c.server_pid==b.pid||c.endpoint==b.query_pipe||c.endpoint==b.control_pipe{
  return Err("No matching explicitly retired live source at this root".into())
 } Ok(v.state.epoch)
}
#[cfg(test)]fn finish_handoff(s:&mut Catalog,c:Config,b:&LiveBinding,ticket:u64,stop:&Cancel)->Result<(),String>{
 finish_handoff_with_commit(s,c,b,ticket,stop,||Ok(()))
}
fn finish_handoff_with_commit(s:&mut Catalog,c:Config,b:&LiveBinding,ticket:u64,stop:&Cancel,commit:impl FnOnce()->Result<(),String>)->Result<(),String>{
 if stop.is_cancelled()||handoff_ticket(s,&c,b)?!=ticket{return Err("Snapshot handoff superseded".into())}
 // Resolve the exact occupied slot, reserve its new lease, and check both
 // epochs BEFORE the pointer write. No mutation on stale tickets/rename errors.
 let next_catalog=s.epoch.checked_add(1).ok_or("Catalog epoch exhausted")?;
 let src=s.sources.iter_mut().find(|v|v.config.root==c.root).ok_or("Stopped source is absent")?;
 let next_source=src.state.epoch.checked_add(1).ok_or("Source epoch exhausted")?;
 let lease=Cancel::default();
 commit()?;
 // Nothing below can return an error: only infallible ownership swaps/atomics.
 src.state.lease.cancel();src.state.lease=lease;src.state.epoch=next_source;
 src.state.retired=None;src.state.mode=Mode::Snapshot;src.config=c;
 s.epoch=next_catalog;s.history.clear();Ok(())
}
pub(super)fn configure_stopped(c:Config,b:&LiveBinding,stop:&Cancel,commit:impl FnOnce()->Result<(),String>)->Result<(),String>{
 let ticket={let s=state().lock().map_err(|_|"source lock poisoned")?;handoff_ticket(&s,&c,b)?};
 // Authenticates the actual named-pipe server PID before any protocol byte.
 super::transport::status(&c,stop)?;
 super::validate_static_root(&c,&fm_index::read_scope::ReadScope::ordinary())?;
 let mut s=state().lock().map_err(|_|"source lock poisoned")?;finish_handoff_with_commit(&mut s,c,b,ticket,stop,commit)?;
 SOURCE_HEALTHY.store(true,Ordering::Release);Ok(())
}
fn static_match(s:&Catalog,root:&LocatedFile,pid:u32)->bool{pid!=0&&s.sources.iter().any(|v|v.config.root==*root&&v.config.server_pid==pid&&matches!(v.state.mode,Mode::Snapshot)&&!v.state.lease.is_cancelled())}
pub fn static_serving_for(root:&LocatedFile,pid:u32)->bool{CLIENT.get().is_some_and(|client|client.allow_multiple&&!client.stop.is_cancelled())&&state().lock().is_ok_and(|s|static_match(&s,root,pid))}
#[derive(Clone)]struct Selected{c:Config,mode:Mode,lease:Cancel,epoch:u64}
fn active()->Result<Vec<Selected>,String>{let s=state().lock().map_err(|_|"source lock poisoned")?;let v=s.sources.iter().filter(|v|!matches!(v.state.mode,Mode::Unavailable)).map(|v|Selected{c:v.config.clone(),mode:v.state.mode.clone(),lease:v.state.lease.clone(),epoch:s.epoch}).collect::<Vec<_>>();if v.is_empty(){Err("没有可用索引磁盘；已停止的来源不会自动退回旧快照".into())}else{Ok(v)}}
fn unavailable(v:&Selected){if let Ok(mut s)=state().lock(){if s.epoch!=v.epoch{return}if let Some(src)=s.sources.iter_mut().find(|s|same_config(&s.config,&v.c)&&!s.state.lease.is_cancelled()&&s.state.epoch!=0){if !v.lease.is_cancelled(){src.state.lose();s.changed();}}}}
// Four concurrent lanes and a ten-second cancellation budget (native IO may outlast it). Cancellation is propagated
// to the existing bounded authenticated pipe transports; results keep source order.
fn parallel<T:Send>(v:&[Selected],cancel:&Cancel,f:impl Fn(&Selected,&Cancel)->Result<T,String>+Sync)->Vec<Result<T,String>>{
    parallel_reduce(v, cancel, f, std::convert::identity)
}

fn parallel_reduce<T: Send, U>(
    sources: &[Selected], cancel: &Cancel,
    visit: impl Fn(&Selected, &Cancel) -> Result<T, String> + Sync,
    mut reduce: impl FnMut(Result<T, String>) -> Result<U, String>,
) -> Vec<Result<U, String>> {
    if cancel.is_cancelled() {
        return (0..sources.len()).map(|_| Err("Query cancelled".into())).collect();
    }
    #[cfg(feature = "experimental-native-filename-index")]
    if let [source] = sources && matches!(&source.mode, Mode::Native(Some(_))) {
        return vec![reduce(visit(source, cancel))];
    }
    let stop = Cancel::default();
    let index = std::sync::atomic::AtomicUsize::new(0);
    let (tx, rx) = mpsc::sync_channel(0);
    let mut results = (0..sources.len()).map(|_| None).collect::<Vec<_>>();
    std::thread::scope(|scope| {
        for _ in 0..sources.len().min(4) {
            let (tx, stop, index, visit) = (tx.clone(), &stop, &index, &visit);
            scope.spawn(move || {
                while !stop.is_cancelled() {
                    let i = index.fetch_add(1, Ordering::Relaxed);
                    let Some(source) = sources.get(i) else { break; };
                    if tx.send((i, visit(source, stop))).is_err() { break; }
                }
            });
        }
        drop(tx);
        let end = Instant::now() + Duration::from_secs(10);
        let mut received = 0;
        while received < sources.len() && !cancel.is_cancelled() && Instant::now() < end {
            match rx.recv_timeout(Duration::from_millis(10)) {
                Ok((i, result)) => {
                    results[i] = Some(reduce(result));
                    received += 1;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
        stop.cancel();
        drop(rx); // Release lanes already sending when the query was cancelled.
    });
    results.into_iter().map(|result| result.unwrap_or_else(|| Err("Source batch cancelled or timed out".into()))).collect()
}
fn status_one(v: &Selected, cancel: &Cancel) -> Result<u64, String> {
    current(v.epoch, &v.lease)?;
    let needs_live_root = match &v.mode {
        #[cfg(feature = "experimental-native-filename-index")]
        Mode::Native(Some(source)) => !source.is_network(),
        _ => true,
    };
    // The NAS catalog is keyed by its configured UNC path and snapshot version.
    // A metadata probe would both wake the share and compare two different identities.
    if needs_live_root && fm_platform_windows::locate(&v.c.root.path).ok().as_ref() != Some(&v.c.root) {
        return Err("Source root identity changed or volume is offline".into());
    }
    let revision = match &v.mode {
        Mode::Snapshot => super::transport::status(&v.c, cancel),
        Mode::Live(binding) => live_status(binding, &super::live_transport::Cancel::linked(cancel.clone(), v.lease.clone())),
        Mode::Unavailable => Err("Source unavailable".into()),
        #[cfg(feature = "experimental-native-filename-index")]
        Mode::Native(source) => source.as_ref().ok_or("Native source is broker-owned")?.revision(),
    }?;
    current(v.epoch, &v.lease)?;
    Ok(revision)
}
fn statuses(cancel:&Cancel)->Result<(Vec<Selected>,Vec<super::fanout::Stamp>),String>{
 // An unhealthy source is explicitly removed from coverage once; surviving sources
 // remain queryable after the authority change, never an empty-success substitution.
 for _ in 0..2{let sources=active()?;let results=parallel(&sources,cancel,status_one);let mut stamps=vec![];let mut failed=false;for (v,r) in sources.iter().zip(results){match r{Ok(revision)=>stamps.push(super::fanout::Stamp{source:key(&v.c),revision,live:v.mode.mutable()}),Err(e)=>{if cancel.is_cancelled(){return Err("Query cancelled".into())}if e!="Source batch cancelled or timed out"{unavailable(v);}failed=true}}}if !failed{for v in &sources{current(v.epoch,&v.lease)?}return Ok((sources,stamps))}}
 Err("Source coverage changed; repeat the query".into())
}
#[cfg(feature = "experimental-native-filename-index")]
pub(super) fn document_stamp(scope: Option<&IndexDirectoryScope>, cancel: &Cancel)
    -> Result<NativeDocumentStamp, String>
{
    if super::broker::enabled() {
        return match brokered(|local, remote| {
            let mut directory = scope.cloned();
            if let Some(scope) = &mut directory {
                if scope.authority_epoch != local {
                    return Err("Indexed directory source changed".into());
                }
                scope.authority_epoch = remote;
            }
            Ok(super::broker::QueryRequest::DocumentStamp { directory })
        }, cancel)? {
            super::broker::QueryReply::DocumentStamp(value) => Ok(value),
            _ => Err("Invalid native document scope reply".into()),
        };
    }
    let expected = epoch();
    let directory = if let Some(scope) = scope {
        if scope.authority_epoch != expected || super::native::directory(&scope.directory.path)? != scope.directory {
            return Err("Indexed directory source changed".into());
        }
        Some(scope.directory.clone())
    } else { None };
    let (sources, revisions) = statuses(cancel)?;
    let catalog = state().lock().map_err(|_| "Search catalog lock poisoned")?;
    if catalog.native_limit.is_none() || catalog.epoch != expected || cancel.is_cancelled()
        || sources.iter().any(|source| source.epoch != expected || source.lease.is_cancelled()
            || !matches!(source.mode, Mode::Native(Some(_))))
    {
        return Err("Native document scope changed".into());
    }
    let mut admitted = Vec::with_capacity(sources.len());
    for (source, revision) in sources.iter().zip(revisions) {
        let root = &source.c.root;
        if scope.is_some_and(|scope| scope.source_key != revision.source
            || scope.source_revision > revision.revision || scope.directory.id.volume != root.id.volume
            || !scope.directory.path.starts_with(&root.path))
        {
            continue;
        }
        admitted.push((root.clone(), revision.revision));
    }
    if admitted.is_empty() {
        return Err("No native document source matches the current scope".into());
    }
    Ok(NativeDocumentStamp {
        owner: std::process::id(),
        created: super::live_transport::current_process_creation_time().map_err(|error| error.to_string())?,
        authority: expected,
        complete: catalog.native_complete,
        sources: admitted,
        directory,
    })
}

pub(super)fn status(_c:&Config,cancel:&Cancel)->Result<u64,String>{
 if super::broker::enabled() {
    return match brokered(|_, _| Ok(super::broker::QueryRequest::Status), cancel)? {
        super::broker::QueryReply::Status(revision) => Ok(revision), _ => Err("Invalid search status reply".into())
    };
 }
 let(sources,v)=statuses(cancel)?;let mut s=state().lock().map_err(|_|"source lock poisoned")?;if sources.iter().any(|v|v.epoch!=s.epoch||v.lease.is_cancelled()){return Err("Source authority changed".into())}s.history.observe(v)
}
pub(super)fn verify_display_batch(_c:&Config,batch:u64,cancel:&Cancel)->Result<(),String>{
 if super::broker::enabled() {
    return match brokered(|_, _| Ok(super::broker::QueryRequest::Verify { revision: batch }), cancel)? {
        super::broker::QueryReply::Verified => Ok(()), _ => Err("Invalid search verification reply".into())
    };
 }
 let(_,v)=statuses(cancel)?;state().lock().map_err(|_|"source lock poisoned")?.history.verify(batch,&v)
}
#[derive(Clone,Copy)]pub(super) enum QueryIntent{Initial,Refresh}
pub(super)fn bind_directory(epoch:u64,batch:u64,directory:LocatedFile,cancel:&Cancel)->Result<IndexDirectoryScope,String>{
 if super::broker::enabled() {
    return match brokered(|local, _| {
        if local != epoch { return Err("Search source changed".into()); }
        Ok(super::broker::QueryRequest::Directory { revision: batch, directory })
    }, cancel)? {
        super::broker::QueryReply::Directory(mut scoped) => {
            scoped.authority_epoch = epoch;
            Ok(scoped)
        }
        _ => Err("Invalid indexed directory reply".into()),
    };
 }
 let(sources,now)=statuses(cancel)?;let mut choices=sources.iter().filter(|s|s.epoch==epoch&&s.c.root.id.volume==directory.id.volume&&directory.path.starts_with(&s.c.root.path));let v=choices.next().ok_or("目录没有匹配的索引来源")?;
 if choices.next().is_some(){return Err("目录的索引来源有歧义".into())}let key=key(&v.c);
 let s=state().lock().map_err(|_|"来源不可用")?;if s.epoch!=epoch||cancel.is_cancelled(){return Err("索引来源已改变".into())}
 let revision=s.history.for_source(batch,&key).ok_or("查询世代已过期")?;
 if !now.iter().any(|n|n.source==key && (n.revision==revision || s.native_limit.is_some() && n.revision>=revision)) {
     return Err("索引已更新，请重新选择文件".into());
 }
 Ok(IndexDirectoryScope{directory,authority_epoch:epoch,source_key:key,source_revision:revision})
}
// Native rows already carry verified paths and metadata. Retain that single
// representation until the aggregate result crosses the existing wire boundary.
enum SourceRows {
    Wire(Vec<wire::Hit>),
    #[cfg(feature = "experimental-native-filename-index")]
    Native(Vec<fm_contracts::Entry>),
}

impl SourceRows {
    fn within_root(&self, root: &std::path::Path) -> bool {
        let accepts = |path: &std::path::Path| path.is_absolute() && path.starts_with(root)
            && !path.components().any(|part| matches!(part, std::path::Component::ParentDir));
        match self {
            Self::Wire(hits) => hits.iter().all(|hit| accepts(std::path::Path::new(&hit.path))),
            #[cfg(feature = "experimental-native-filename-index")]
            Self::Native(entries) => entries.iter().all(|entry| accepts(&entry.file.path)),
        }
    }
}

pub(super)fn query(_c:&Config,q:&wire::Query,_revision:u64,cancel:&Cancel,intent:QueryIntent)->Result<(u64,Vec<wire::Hit>,Option<usize>),String>{
 if super::broker::enabled() {
    return match brokered(|local, remote| {
        let mut request = q.clone();
        if let Some(directory) = &mut request.directory {
            if directory.authority_epoch != local { return Err("Indexed directory source changed".into()); }
            directory.authority_epoch = remote;
        }
        Ok(super::broker::QueryRequest::Search { query: request, revision: _revision, refresh: matches!(intent, QueryIntent::Refresh) })
    }, cancel)? {
        super::broker::QueryReply::Search { revision, hits, matched } => Ok((revision, hits, matched)),
        _ => Err("Invalid index query reply".into()),
    };
 }
 let(sources,before)=statuses(cancel)?;
 let native = native_limit().is_some();
 if q.directory.as_ref().is_some_and(|d| epoch()!=d.authority_epoch || !sources.iter().any(|v|
    key(&v.c)==d.source_key && v.c.root.id.volume==d.directory.id.volume && d.directory.path.starts_with(&v.c.root.path)))
 {
     return Err("目录索引来源已更改".into());
 }
 // A drive may supply the entire best page. Dividing the cap among drives
 // discards higher ranked rows and underfills results from uneven sources.
 let each = if native || q.directory.is_some() { q.limit } else { (q.limit as usize).div_ceil(sources.len()).max(1) as u32 };
 let per=wire::Query{limit:each,..q.clone()};
 #[cfg(feature = "experimental-native-filename-index")]
 let mut top_hits = native.then(|| super::native::TopHits::new(q, cancel)).transpose()?;
 #[cfg(feature = "experimental-native-filename-index")]
 let order = top_hits.as_ref().map(|top| top.order.clone());
 let results = parallel_reduce(&sources, cancel, |v, stop| {
     let source = key(&v.c);
     let rev = before.iter().find(|stamp| stamp.source == source).ok_or("Source stamp absent")?.revision;
     if let Some(directory) = &q.directory {
         if source != directory.source_key { return Ok(Some((rev, SourceRows::Wire(Vec::new()), Some(0)))); }
         if rev != directory.source_revision && (!native || rev < directory.source_revision) {
             return Err("索引已更新，请重新从结果选择范围".into());
         }
     }
     let Some((revision, hits, matched)) = query_one(&v.c, &per, rev, stop, intent,
         #[cfg(feature = "experimental-native-filename-index")] order.as_deref())? else { return Ok(None); };
     if q.directory.is_some() && revision != rev && !native {
         return Err("目录查询世代已变更，请重新选择范围".into());
     }
     if revision < rev { return Err("Source query revision regressed".into()); }
     if !hits.within_root(&v.c.root.path) {
         return Err("Source returned a result outside its own verified root".into());
     }
     Ok(Some((revision, hits, matched)))
 }, |result| {
     let Some((revision, hits, matched)) = result? else { return Ok(None); };
     match hits {
         SourceRows::Wire(hits) => {
             #[cfg(feature = "experimental-native-filename-index")]
             if top_hits.is_some() && !hits.is_empty() {
                 return Err("Native result is missing file metadata".into());
             }
             Ok(Some((revision, hits, matched)))
         }
         #[cfg(feature = "experimental-native-filename-index")]
         SourceRows::Native(entries) => {
             let top = top_hits.as_mut().ok_or("Native query source changed")?;
             top.add(entries);
             Ok(Some((revision, Vec::new(), matched)))
         }
     }
 });
 let mut groups=vec![];let mut stamps=vec![];let mut busy=Vec::new();let mut matched=Some(0usize);
 for(v,r)in sources.iter().zip(results){match r{Ok(Some((revision,hits,count)))=>{
     matched = matched.zip(count).and_then(|(total,count)| total.checked_add(count));
     groups.push(hits);stamps.push(super::fanout::Stamp{source:key(&v.c),revision,live:v.mode.mutable()})
 },Ok(None)=>busy.push(v.c.root.path.display().to_string()),Err(e)=>{return Err(format!("{} 查询未完成：{e}",v.c.root.path.display()))}}}
 // Do not publish a subset under a full-coverage token. Successful lanes are retained
 // while each busy lane waits. A persistently busy drive is NOT dead or an epoch change.
 if !busy.is_empty(){return Err(busy_query_message(&busy))}
 let(_,now)=statuses(cancel)?;
 let token = {
     let mut s=state().lock().map_err(|_|"source lock poisoned")?;
     if let Some(d)=&q.directory && !now.iter().any(|v|v.source==d.source_key &&
         (v.revision==d.source_revision || native && v.revision>=d.source_revision)) {
         return Err("索引目录查询结果已变化，未接受旧结果".into());
     }
     if sources.iter().any(|v|v.epoch!=s.epoch||v.lease.is_cancelled()){return Err("Source authority changed".into())}
     let token=s.history.record(stamps)?;s.history.verify(token,&now)?;token
 };
 #[cfg(feature="experimental-native-filename-index")]
 if let Some(top) = top_hits { return Ok((token, top.into_hits(), matched)); }
 Ok((token,super::fanout::merge_bounded(groups,q.limit as usize),None))
}
fn live_status(b:&LiveBinding,c:&super::live_transport::Cancel)->Result<u64,String>{let r=super::live_transport::exchange(b,true,1,0,0,&[],c).map_err(|e|e.to_string())?;if r.status!=0{return Err("实时后台状态不可用".into())}let v:serde_json::Value=serde_json::from_slice(&r.body).map_err(|_|"实时状态格式无效")?;if v["source_id"].as_str()!=Some(b.source_id.as_str())||v["incarnation"].as_u64()!=Some(b.incarnation)||v["connected"]!=true||v["phase"]!="observing"||v["ready"]!=true||v["continuous_observer"]!=true{return Err("实时来源尚未就绪或已断开，未退回旧索引".into())}if let Some(hint)=v.get("current_live_revision"){return hint.as_u64().ok_or_else(||"实时来源当前版本不可用，未沿用旧读样".into())}match v["live_revision_last_sample"].as_i64(){Some(-1)=>Ok(0),Some(n)if n>=0=>Ok(n as u64),_=>Err("实时版本格式无效".into())}}
static QUERY:AtomicU64=AtomicU64::new(1);
#[cfg(feature = "experimental-native-filename-index")]
pub(super) fn collect_full_query(
    query: &wire::Query, cancel: &Cancel,
) -> super::full_search::Batch {
    let order = super::native::entry_order(query, cancel)?;
    let mut sorter = super::search_rows::Sorter::new(&order);
    let authority = epoch();
    let (sources, before) = statuses(cancel)?;
    if query.directory.as_ref().is_some_and(|directory| {
        directory.authority_epoch != authority
            || !sources.iter().any(|source| key(&source.c) == directory.source_key)
    }) {
        return Err("目录索引来源已更改".into());
    }
    let mut stamps = Vec::with_capacity(sources.len());
    let mut complete = true;
    for (source, stamp) in sources.iter().zip(before) {
        let Mode::Native(Some(reader)) = &source.mode else {
            return Err("Native index source is unavailable".into());
        };
        let revision = if query.directory.as_ref().is_some_and(|dir| dir.source_key != stamp.source) {
            stamp.revision
        } else {
            let stop = cancel.child();
            let mut cache_failure = None;
            let scanned = reader.scan(query, &stop, &source.lease, None, |entry| {
                if cache_failure.is_none() && let Err(error) = sorter.push(entry) {
                    cache_failure = Some(error);
                    stop.cancel();
                }
            });
            if let Some(error) = cache_failure {
                return Err(format!("Search result cache could not be saved: {error}"));
            }
            let (revision, scanned_complete) = scanned?;
            if revision < stamp.revision {
                return Err("Source query revision regressed".into());
            }
            complete &= scanned_complete;
            revision
        };
        stamps.push(super::fanout::Stamp { revision, ..stamp });
    }
    let rows = sorter.finish(cancel).map_err(|error| error.to_string())?;
    let (_, now) = statuses(cancel)?;
    let mut catalog = state().lock().map_err(|_| "Search catalog lock poisoned")?;
    if catalog.epoch != authority || sources.iter().any(|source| source.epoch != authority || source.lease.is_cancelled()) {
        return Err("Search sources changed".into());
    }
    let batch = catalog.history.record(stamps)?;
    catalog.history.verify(batch, &now)?;
    let matched = complete.then(|| rows.len());
    Ok((batch, rows, matched, order))
}

fn query_one(c:&Config,q:&wire::Query,revision:u64,cancel:&Cancel,intent:QueryIntent,
    #[cfg(feature="experimental-native-filename-index")] order:Option<&fm_index::NativeEntryOrder>)->Result<Option<(u64,SourceRows,Option<usize>)>,String>{let(mode,lease,e)=selected(c)?;let answer=match mode{
 Mode::Snapshot=>(revision,SourceRows::Wire(super::transport::query(c,q,revision,cancel)?),None),
 #[cfg(feature="experimental-native-filename-index")]
 Mode::Native(source)=>{
    let (revision, entries, matched) = source.as_ref().ok_or("Native source is broker-owned")?.query_ordered(q,cancel,&lease,order.ok_or("Native query source changed")?)?;
    (revision, SourceRows::Native(entries), matched)
 },
 Mode::Unavailable=>return Err("实时来源不可用，未退回旧索引".into()),
 Mode::Live(b)=>{let generation=i64::try_from(QUERY.fetch_add(1,Ordering::Relaxed)).map_err(|_|"query generation exhausted")?;let body=q.encode().map_err(|e|e.to_string())?;let linked=super::live_transport::Cancel::linked(cancel.clone(),lease.clone());
 let Some(r)=bounded_query_with_backoff(intent.backoffs(),||{
 let started=Instant::now();let r=super::live_transport::exchange(&b,false,5,generation,if q.directory.is_some(){i64::try_from(revision).map_err(|_|"目录查询世代溢出")?}else{0},&body,&linked).map_err(|error|{eprintln!("LERTARO_QUERY stage=transport command=5 elapsed_ms={} error_kind={:?} os_code={:?}",started.elapsed().as_millis(),error.kind(),error.raw_os_error());"Live query transport failed; see fixed diagnostic classification".to_string()})?;
 eprintln!("LERTARO_QUERY stage=response command=5 elapsed_ms={} status={} revision={}",started.elapsed().as_millis(),r.status,r.revision);current(e,&lease)?;Ok(r)
 },||lease.is_cancelled()||cancel.is_cancelled()||backend_epoch_changed(e),|millis|{let until=Instant::now()+std::time::Duration::from_millis(millis);while Instant::now()<until{if lease.is_cancelled()||cancel.is_cancelled()||backend_epoch_changed(e){return false}std::thread::sleep(std::time::Duration::from_millis(5));}true})? else{current(e,&lease)?;return Ok(None)};
 let (revision, hits) = decode_current_snapshot(r.status,r.revision,&r.body,q.limit,||lease.is_cancelled()||cancel.is_cancelled())?;
 (revision, SourceRows::Wire(hits), None)

 }
 };current(e,&lease)?;Ok(Some(answer))}
#[cfg(test)]mod tests{use super::*;
 fn b(n:u64)->LiveBinding{LiveBinding{pid:3,creation_time:n,source_id:"owned".into(),incarnation:n,nonce:[1;16],query_pipe:"q".into(),control_pipe:"c".into()}}
 #[test]fn switch_cancels_old_lease_even_when_backend_revision_is_equal(){let mut r=Registry::new();let old=r.lease.clone();let e=r.epoch;r.replace(Mode::Live(b(1)));assert!(old.is_cancelled());assert_ne!(r.epoch,e);}
 #[test]fn unavailable_never_means_snapshot_fallback(){let mut r=Registry::new();r.replace(Mode::Live(b(1)));let old=r.lease.clone();r.replace(Mode::Unavailable);assert!(old.is_cancelled());assert!(matches!(r.mode,Mode::Unavailable));}
 #[test]fn stale_helper_identity_does_not_match_new_incarnation(){assert_ne!(b(1),b(2));let mut r=Registry::new();r.replace(Mode::Live(b(2)));let epoch=r.epoch;if matches!(&r.mode,Mode::Live(old)if old==&b(1)){r.replace(Mode::Unavailable)}assert_eq!(r.epoch,epoch);}
}

#[cfg(test)]mod first_retry_tests{use super::*;
 #[test]fn failed_first_init_lease_is_revoked_and_same_root_may_explicitly_retry(){let root=fm_platform_windows::locate(&std::env::temp_dir()).unwrap();let mut r=Registry::new();r.root=Some(root.clone());let b=LiveBinding{pid:9,creation_time:1,source_id:"owned".into(),incarnation:1,nonce:[1;16],query_pipe:"q".into(),control_pipe:"c".into()};r.replace(Mode::Live(b.clone()));let failed_lease=r.lease.clone();r.replace(Mode::Unavailable);assert!(failed_lease.is_cancelled());assert!(r.root.as_ref()==Some(&root)&&matches!(r.mode,Mode::Snapshot|Mode::Unavailable));r.replace(Mode::Live(LiveBinding{incarnation:2,..b}));assert!(!r.lease.is_cancelled());assert!(failed_lease.is_cancelled());}
}

// The batch is consistent at its returned revision, not necessarily the latest at send time.
fn snapshot_reply_revision(status:i32,revision:i64)->Result<u64,String>{if status==5{return Err("目录不存在于当前索引或身份已变化".into())}if status==1{return Err("索引目录查询世代已变化，请重试".into())}if status==2{return Err("Live helper does not support consistent snapshot queries; update the matched runtime".into())}if status!=0||revision<0{return Err("Live snapshot query unavailable".into())}Ok(revision as u64)}
fn accepts_display_revision(live:bool,batch:u64,observed:u64)->bool{if live{observed>=batch}else{observed==batch}}
#[cfg(test)]mod consistent_snapshot_tests{use super::*;
 #[test]fn current_snapshot_uses_actual_server_revision_without_chasing_hint(){assert_eq!(snapshot_reply_revision(0,200).unwrap(),200);assert!(accepts_display_revision(true,200,201));assert!(accepts_display_revision(true,200,900));}
 #[test]fn unsupported_stale_failure_and_negative_revision_never_become_empty_success(){for(s,r)in[(1,99),(2,99),(3,99),(0,-1)]{assert!(snapshot_reply_revision(s,r).is_err())}}
 #[test]fn old_snapshot_mode_remains_exact_and_live_cannot_go_backwards(){assert!(!accepts_display_revision(false,200,201));assert!(!accepts_display_revision(true,200,199));assert!(accepts_display_revision(false,200,200));}
}

fn decode_current_snapshot(status:i32,revision:i64,body:&[u8],limit:u32,cancelled:impl FnMut()->bool)->Result<(u64,Vec<wire::Hit>),String>{let actual=snapshot_reply_revision(status,revision)?;let a=wire::read_answer(&mut &body[..],limit,cancelled).map_err(|e|{eprintln!("LERTARO_QUERY stage=decode error_kind={:?}",e.kind());"Live query response decode failed".to_string()})?;if a.not_indexed{return Err("Live source is not ready; this is not an empty result".into())}Ok((actual,a.hits))}
#[cfg(test)]mod current_wire_success_tests{use super::*;
 fn frame(k:u8,p:&[u8])->Vec<u8>{let mut o=0x53524c53u32.to_le_bytes().to_vec();o.push(k);o.extend_from_slice(&(p.len()as u32).to_le_bytes());o.extend(p);o}
 fn body()->Vec<u8>{fn text(p:&mut Vec<u8>,s:&str){assert!(s.len()<128);p.push(s.len()as u8);p.extend(s.as_bytes());}let mut p=vec![];text(&mut p,"owned.txt");text(&mut p,r"C:\qa\owned.txt");p.push(0);text(&mut p,"C");p.extend(1u64.to_le_bytes());p.extend(17i64.to_le_bytes());for _ in 0..4{p.extend(0u32.to_le_bytes());}let mut b=frame(255,&6u32.to_le_bytes());b.extend(frame(1,&p));b.extend(frame(0,&[]));b}
 #[test]fn valid_wire_snapshot_makes_progress_at_each_advancing_revision(){for revision in 100..110{let(actual,hits)=decode_current_snapshot(0,revision,&body(),100,||false).unwrap();assert_eq!(actual,revision as u64);assert_eq!(hits.len(),1);assert_eq!(hits[0].name,"owned.txt");assert_eq!(hits[0].size,17);assert!(accepts_display_revision(true,actual,actual+1));}}
 #[test]fn cancellation_and_bad_wire_do_not_produce_success(){assert!(decode_current_snapshot(0,100,&body(),100,||true).is_err());assert!(decode_current_snapshot(0,100,&[],100,||false).is_err());}
}

fn backend_epoch_changed(expected:u64)->bool{epoch()!=expected}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]enum QueryReplyKind{Busy,Response}
fn reply_kind(r:&super::live_envelope::Reply)->Result<QueryReplyKind,String>{if r.status!=4{return Ok(QueryReplyKind::Response)}if r.revision!=-1||!r.body.is_empty(){return Err("Invalid busy response".into())}Ok(QueryReplyKind::Busy)}
// A checkpoint or observer batch can hold the gate longer than the original ~600 ms.
// Bounded by seven cancel-aware backoffs (3.6s), eight gate attempts, and the enclosing
// 10s fanout cancellation. Only a validated explicit Busy is retried.
const BUSY_BACKOFF_MS:[u64;7]=[100,200,350,500,650,800,1000];
fn busy_query_message(roots:&[String])->String{format!("{} 实时索引暂忙，未返回完整结果。请稍后重试。",roots.join("、"))}
impl QueryIntent{fn backoffs(self)->&'static [u64]{match self{Self::Initial=>&BUSY_BACKOFF_MS,Self::Refresh=>&[]}}}
#[cfg(test)]fn bounded_current_query(request:impl FnMut()->Result<super::live_envelope::Reply,String>,cancelled:impl FnMut()->bool,wait:impl FnMut(u64)->bool)->Result<Option<super::live_envelope::Reply>,String>{bounded_query_with_backoff(QueryIntent::Initial.backoffs(),request,cancelled,wait)}
fn bounded_query_with_backoff(backoff:&[u64],mut request:impl FnMut()->Result<super::live_envelope::Reply,String>,mut cancelled:impl FnMut()->bool,mut wait:impl FnMut(u64)->bool)->Result<Option<super::live_envelope::Reply>,String>{
 for attempt in 0..=backoff.len(){
  if cancelled(){return Err("查询已取消或来源已切换".into())}
  let r=request()?;if cancelled(){return Err("查询已取消或来源已切换".into())}
  match reply_kind(&r)?{
   QueryReplyKind::Response=>return Ok(Some(r)),
   QueryReplyKind::Busy=>{let Some(ms)=backoff.get(attempt)else{return Ok(None)};
    if !wait(*ms){return Err("查询已取消或来源已切换".into())}
   }}
 }unreachable!("bounded loop always returns")
}
#[cfg(test)]mod busy_query_tests{use super::*;fn busy()->super::super::live_envelope::Reply{super::super::live_envelope::Reply{status:4,revision:-1,body:vec![]}}
 #[test]fn initial_query_recovers_after_typed_busy_without_empty_success(){let mut n=0;let mut waits=vec![];let r=bounded_current_query(||{n+=1;if n<3{Ok(busy())}else{Ok(super::super::live_envelope::Reply{status:0,revision:99,body:vec![7]})}},||false,|ms|{waits.push(ms);true}).unwrap().unwrap();assert_eq!(n,3);assert_eq!(waits,vec![100,200]);assert_eq!(r.revision,99);assert_eq!(r.body,vec![7]);}
 #[test]fn persistent_busy_is_typed_bounded_not_source_change_or_empty_hits(){let mut n=0;let mut waited=0;let e=bounded_current_query(||{n+=1;Ok(busy())},||false,|ms|{waited+=ms;true});assert!(e.unwrap().is_none());assert_eq!(n,8);assert_eq!(waited,3600);let m=busy_query_message(&["E:".into()]);assert!(m.contains("E:")&&m.contains("未返回完整结果")&&!m.contains("保存")&&!m.contains("coverage"));}
 #[test]fn extended_gate_contention_succeeds_without_losing_other_lanes(){let mut n=0;let r=bounded_current_query(||{n+=1;if n<7{Ok(busy())}else{Ok(super::super::live_envelope::Reply{status:0,revision:88,body:vec![3]})}},||false,|_|true).unwrap().unwrap();assert_eq!(r.revision,88);assert_eq!(r.body,vec![3]);}
 #[test]fn refresh_yields_on_first_busy_to_its_own_existing_scheduler(){let mut attempts=0;let out=bounded_query_with_backoff(QueryIntent::Refresh.backoffs(),||{attempts+=1;Ok(busy())},||false,|_|panic!("background must not wait in interactive queue"));assert!(out.unwrap().is_none());assert_eq!(attempts,1);}
 #[test]fn malformed_busy_never_enters_backoff(){let mut n=0;let r=bounded_current_query(||{n+=1;Ok(super::super::live_envelope::Reply{status:4,revision:1,body:vec![]})},||false,|_|panic!("malformed busy"));assert!(r.is_err());assert_eq!(n,1);}
 #[test]fn timeout_is_not_retried_or_reported_as_empty(){let mut n=0;assert!(bounded_current_query(||{n+=1;Err("fixed_transport_timeout".into())},||false,|_|panic!("must not wait")).is_err());assert_eq!(n,1);}
 #[test]fn cancelled_or_new_query_stops_during_wait(){let mut n=0;assert!(bounded_current_query(||{n+=1;Ok(busy())},||false,|_|false).is_err());assert_eq!(n,1);let n=std::cell::Cell::new(0);assert!(bounded_current_query(||{n.set(n.get()+1);Ok(busy())},||true,|_|true).is_err());assert_eq!(n.get(),0);}
 #[test]fn malformed_busy_is_not_health_or_success(){let r=super::super::live_envelope::Reply{status:4,revision:1,body:vec![]};assert!(reply_kind(&r).is_err());}
}

#[cfg(test)]mod multi_catalog_tests{
 use super::*;
 fn config(n:u64)->Config{Config{compound_client:false,endpoint:format!("test-{n}"),server_pid:n as u32+1,root:LocatedFile{id:FileId{volume:n,object:1},path:PathBuf::from(format!("C:/owned/volume-{n}"))}}}
 fn binding(n:u64)->LiveBinding{LiveBinding{pid:n as u32+1,creation_time:n+1,source_id:format!("source-{n}"),incarnation:1,nonce:[1;16],query_pipe:format!("q{n}"),control_pipe:format!("c{n}")}}
 // Run this filter in its own process: it deliberately exercises the real registry.
 #[test]fn independent_source_lifecycle_exact_incarnation_and_root_identity(){
  let a=config(11);let b=config(12);let old=binding(11);let other=binding(12);
  admit(a.clone(),Mode::Live(old.clone())).unwrap();admit(b.clone(),Mode::Live(other.clone())).unwrap();
  let child=LocatedFile{id:FileId{volume:11,object:7},path:a.root.path.join("child")};assert!(identity_admitted(&child));let mut wrong=child.clone();wrong.id.volume=12;assert!(!identity_admitted(&wrong));
  let lease=selected(&a).unwrap().1;let mut newer=old.clone();newer.incarnation+=1;
  admit(a.clone(),Mode::Live(newer.clone())).unwrap();assert!(lease.is_cancelled());
  deactivate_live_source(&old).unwrap();assert!(source_ready_for(&a.root));assert!(source_ready_for(&b.root));
  let in_flight_b=active().unwrap().into_iter().find(|v|v.c.root==b.root).unwrap();
  deactivate_live_source(&newer).unwrap();assert!(current(in_flight_b.epoch,&in_flight_b.lease).is_err());
  unavailable(&in_flight_b);assert!(source_ready_for(&b.root));assert!(!in_flight_b.lease.is_cancelled());
  assert!(!source_ready_for(&a.root));assert!(source_ready_for(&b.root));assert!(source_configured_for(&a.root));
  let mut replacement=b.clone();replacement.root.id.object+=1;assert!(admit(replacement,Mode::Snapshot).is_err());
  let mut alias=b.clone();alias.root.path=PathBuf::from("D:/other-alias");assert!(admit(alias,Mode::Snapshot).is_err());
  let lease=selected(&b).unwrap().1;shutdown();assert!(lease.is_cancelled());assert!(!source_ready_for(&b.root));
 }
 #[test]fn bounded_parallel_is_source_ordered_and_precancelled_calls_nothing(){
  let sources=(1..10).map(|n|Selected{c:config(n),mode:Mode::Snapshot,lease:Cancel::default(),epoch:1}).collect::<Vec<_>>();
  let concurrent=std::sync::atomic::AtomicUsize::new(0);let high=std::sync::atomic::AtomicUsize::new(0);
  let result=parallel(&sources,&Cancel::default(),|v,_|{let n=concurrent.fetch_add(1,Ordering::SeqCst)+1;high.fetch_max(n,Ordering::SeqCst);std::thread::sleep(Duration::from_millis(2));concurrent.fetch_sub(1,Ordering::SeqCst);Ok(v.c.root.id.volume)});
  assert_eq!(result.into_iter().collect::<Result<Vec<_>,_>>().unwrap(),(1..10).collect::<Vec<_>>());assert!(high.load(Ordering::SeqCst)<=4);
  let stop=Cancel::default();stop.cancel();let r:Vec<Result<(),String>>=parallel(&sources,&stop,|_,_|panic!("cancelled work cannot start"));assert!(r.iter().all(Result::is_err));
 }
}
#[cfg(test)]mod verified_stop_handoff_tests{
 use super::*;
 fn root(n:u64)->LocatedFile{LocatedFile{id:FileId{volume:n,object:5},path:PathBuf::from(format!("C:/owned/{n}"))}}
 fn live(n:u64)->LiveBinding{LiveBinding{pid:31,creation_time:n,source_id:"owned".into(),incarnation:n,nonce:[n as u8;16],query_pipe:format!("live-{n}"),control_pipe:format!("control-{n}")}}
 fn lc(root:&LocatedFile,b:&LiveBinding)->Config{Config{compound_client:false,endpoint:b.query_pipe.clone(),server_pid:b.pid,root:root.clone()}}
 fn snapshot(root:&LocatedFile)->Config{Config{compound_client:true,endpoint:"FilesMate-Lertaro-0123456789abcdef0123456789abcdef".into(),server_pid:47,root:root.clone()}}
 fn retire(s:&mut Catalog,b:&LiveBinding){assert!(s.sources[0].state.deactivate(b));s.changed();}
 #[test]fn only_explicit_exact_retirement_can_switch_one_root_and_revoke_leases(){
  let mut s=Catalog::new();let r=root(1);let b=live(1);let next=snapshot(&r);
  let other=snapshot(&root(2));admit_locked(&mut s,lc(&r,&b),Mode::Live(b.clone())).unwrap();admit_locked(&mut s,other.clone(),Mode::Snapshot).unwrap();
  let prior=s.sources[0].state.lease.clone();let unrelated=s.sources[1].state.lease.clone();
  assert!(!static_match(&s,&r,b.pid));assert!(handoff_ticket(&s,&next,&b).is_err());
  s.sources[0].state.lose();s.changed();assert!(prior.is_cancelled()&&handoff_ticket(&s,&next,&b).is_err());
  let mut wrong=b.clone();wrong.nonce[0]^=1;assert!(!s.sources[0].state.deactivate(&wrong));retire(&mut s,&b);
  let ready=s.sources[0].state.lease.clone();let old_epoch=s.epoch;let ticket=handoff_ticket(&s,&next,&b).unwrap();
  for incorrect in [&wrong,&live(2)]{assert!(handoff_ticket(&s,&next,incorrect).is_err());}
  let mut wrong_root=next.clone();wrong_root.root.id.volume+=1;assert!(handoff_ticket(&s,&wrong_root,&b).is_err());assert!(handoff_ticket(&s,&other,&b).is_err());
  let stop=Cancel::default();stop.cancel();assert!(finish_handoff(&mut s,next.clone(),&b,ticket,&stop).is_err());assert_eq!(s.epoch,old_epoch);
  finish_handoff(&mut s,next.clone(),&b,ticket,&Cancel::default()).unwrap();assert!(ready.is_cancelled()&&!unrelated.is_cancelled()&&s.epoch>old_epoch);
  assert!(static_match(&s,&r,next.server_pid)&&static_match(&s,&other.root,other.server_pid));assert!(!static_match(&s,&r,b.pid)&&!static_match(&s,&wrong_root.root,next.server_pid));
  assert!(finish_handoff(&mut s,next,&b,ticket,&Cancel::default()).is_err());
 }
 #[test]fn aba_or_shutdown_during_status_cannot_publish_stale_snapshot(){
  for change in 0..4{let mut s=Catalog::new();let r=root(1);let b=live(9);let c=snapshot(&r);
   admit_locked(&mut s,lc(&r,&b),Mode::Live(b.clone())).unwrap();retire(&mut s,&b);let captured=handoff_ticket(&s,&c,&b).unwrap();
   match change{0=>{admit_locked(&mut s,lc(&r,&b),Mode::Live(b.clone())).unwrap();retire(&mut s,&b);},1=>{let n=live(10);admit_locked(&mut s,lc(&r,&n),Mode::Live(n)).unwrap();},2=>{admit_locked(&mut s,c.clone(),Mode::Snapshot).unwrap();},_=>{s.sources[0].state.replace(Mode::Unavailable);s.changed();}}
   let epoch=s.epoch;assert!(finish_handoff(&mut s,c,&b,captured,&Cancel::default()).is_err());assert_eq!(s.epoch,epoch);
  }
 }
 #[test]fn prepared_pointer_commit_is_invoked_once_or_not_at_all_and_failures_do_not_mutate(){
  let mut s=Catalog::new();let r=root(1);let b=live(7);let c=snapshot(&r);let stop=Cancel::default();
  admit_locked(&mut s,lc(&r,&b),Mode::Live(b.clone())).unwrap();retire(&mut s,&b);
  let t=handoff_ticket(&s,&c,&b).unwrap();let before=s.epoch;let lease=s.sources[0].state.lease.clone();let calls=std::cell::Cell::new(0);
  let unused=||->Result<(),String>{panic!("callback on obsolete or inadmissible slot")};
  assert!(finish_handoff_with_commit(&mut s,c.clone(),&b,t-1,&stop,unused).is_err());
  let off=Cancel::default();off.cancel();assert!(finish_handoff_with_commit(&mut s,c.clone(),&b,t,&off,unused).is_err());
  s.epoch=u64::MAX;assert!(finish_handoff_with_commit(&mut s,c.clone(),&b,t,&stop,unused).is_err());s.epoch=before;
  s.sources[0].state.epoch=u64::MAX;assert!(finish_handoff_with_commit(&mut s,c.clone(),&b,u64::MAX,&stop,unused).is_err());s.sources[0].state.epoch=t;
  let failure=finish_handoff_with_commit(&mut s,c.clone(),&b,t,&stop,||{calls.set(calls.get()+1);Err("rename failed".into())});
  assert_eq!(failure,Err("rename failed".into()));assert_eq!(calls.get(),1);assert_eq!(handoff_ticket(&s,&c,&b).unwrap(),t);assert_eq!(s.epoch,before);assert!(!lease.is_cancelled()&&!static_match(&s,&r,c.server_pid));
  finish_handoff_with_commit(&mut s,c.clone(),&b,t,&stop,||{calls.set(calls.get()+1);Ok(())}).unwrap();
  assert_eq!(calls.get(),2);assert_eq!(s.epoch,before+1);assert!(lease.is_cancelled()&&static_match(&s,&r,c.server_pid));
  assert!(finish_handoff_with_commit(&mut s,c,&b,t,&stop,unused).is_err());
 }
 // Separate-process QA. Caller supplies the immutable ordinary binary and a
 // locally generated base + delta receipt, not any user index or credentials.
 #[test]#[ignore="requires separate process, ordinary QA host and owned delta fixture"]
 fn authentic_ordinary_host_after_stopped_slot_finds_only_visible_delta_rows(){
  use std::{io::{BufRead,BufReader,Write},process::{Child,Command,Stdio},os::windows::process::CommandExt};
  struct Host(Child);impl Drop for Host{fn drop(&mut self){if let Some(mut w)=self.0.stdin.take(){let _=w.write_all(b"stop\n");}let _=self.0.wait();}}
  let host=std::env::var("FM_HANDOFF_TEST_HOST").unwrap();let fixture:serde_json::Value=serde_json::from_slice(&std::fs::read(std::env::var("FM_HANDOFF_TEST_FIXTURE").unwrap()).unwrap()).unwrap();
  let root=fm_platform_windows::locate(std::path::Path::new(r"C:\")).unwrap();let endpoint=format!("FilesMate-Lertaro-{:032x}",std::process::id());
  let mut h=Host(Command::new(host).args(["--source-compound-host",fixture["seed"].as_str().unwrap(),fixture["head"].as_str().unwrap(),&endpoint,&std::process::id().to_string(),"counts:none"]).stdin(Stdio::piped()).stdout(Stdio::piped()).creation_flags(0x08000000).spawn().unwrap());
  let mut hello=String::new();BufReader::new(h.0.stdout.take().unwrap()).read_line(&mut hello).unwrap();let hello:serde_json::Value=serde_json::from_str(&hello).unwrap();
  assert_eq!(hello["ready"],true);assert_eq!(hello["pid"],h.0.id());assert_eq!(hello["snapshot_only"],true);assert_eq!(hello["continuous_observer"],false);assert_eq!(hello["endpoint"],endpoint);assert!(hello["indexed_files"].is_null());
  let c=Config{compound_client:true,endpoint,server_pid:h.0.id(),root:root.clone()};let mut b=live(619);b.source_id=fixture["source_id"].as_str().unwrap().to_string();
  assert!(super::super::configure_after_verified_stop(c.clone(),&b).is_err());
  // Start a genuine ordinary client. Inject only the pre-existing live slot;
  // the candidate status and query exchanges below use the actual binary.
  super::super::configure_explicit_source(c.clone(),fm_index::read_scope::ReadScope::ordinary()).unwrap();
  admit(lc(&root,&b),Mode::Live(b.clone())).unwrap();let lease=selected(&lc(&root,&b)).unwrap().1;
  assert!(!static_serving_for(&root,c.server_pid));
  assert!(super::super::configure_after_verified_stop(c.clone(),&b).is_err());
  deactivate_live_source(&b).unwrap();assert!(lease.is_cancelled());
  let old=epoch();let mut wrong=c.clone();wrong.server_pid=c.server_pid.wrapping_add(42);
  assert!(super::super::configure_after_verified_stop(wrong,&b).is_err());assert_eq!(epoch(),old);assert!(!source_ready_for(&root));
  assert!(super::super::configure_explicit_source(c.clone(),fm_index::read_scope::ReadScope::ordinary()).is_err());
  super::super::configure_after_verified_stop(c.clone(),&b).unwrap();assert!(static_serving_for(&root,c.server_pid));assert!(epoch()>old);
  let q=wire::Query::filename(fixture["query"].as_str().unwrap().to_string(),16,None);let cancel=Cancel::default();
  let (batch,hits,_)=query(&c,&q,status(&c,&cancel).unwrap(),&cancel,QueryIntent::Initial).unwrap();verify_display_batch(&c,batch,&cancel).unwrap();
  let mut actual=hits.iter().map(|h|std::path::PathBuf::from(&h.path)).collect::<Vec<_>>();actual.sort();
  let mut visible=fixture["paths"].as_array().unwrap().iter().map(|p|std::path::PathBuf::from(p.as_str().unwrap())).collect::<Vec<_>>();visible.sort();assert_eq!(actual,visible);assert_eq!(actual.len(),2);
  let post=epoch();assert!(super::super::configure_after_verified_stop(c.clone(),&b).is_err());assert_eq!(epoch(),post);assert!(static_serving_for(&root,c.server_pid));
  super::super::shutdown().unwrap();assert!(!static_serving_for(&root,c.server_pid));
 }
}

