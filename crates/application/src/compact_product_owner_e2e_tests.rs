//! Real product-owner E2E: no mocked actor replies, private fixture only.
use super::*;
use std::collections::BTreeSet;
// Captured from GUI PRODUCTNORMAL01 settings after the actual failing search.
fn gui_options()->ViewOptions {let o:ViewOptions=serde_json::from_str(include_str!("compact_gui_query_fixture.json")).unwrap();assert!(o.search.as_ref().unwrap().ranking.smart_enabled);o}

struct Running(Option<Client>);
impl Running {
 fn client(&self)->&Client { self.0.as_ref().unwrap() }
 fn close(&mut self) { self.0.take().unwrap().shutdown(Duration::from_secs(30)).unwrap(); }
}
impl Drop for Running { fn drop(&mut self) { if let Some(c)=self.0.take(){let _=c.shutdown(Duration::from_secs(30));} } }
fn manage(c:&Client, action:Action)->Status {
 // Existing terminal-state assertions await readiness using reads only.
 let end=Instant::now()+Duration::from_secs(40);
 while c.opening(){let(tx,rx)=mpsc::sync_channel(1);c.manage_index(0,Action::Inspect,tx).unwrap();rx.recv_timeout(Duration::from_secs(10)).unwrap().result.unwrap();assert!(Instant::now()<end,"owner initialization not settled");if c.opening(){thread::sleep(Duration::from_millis(10));}}
 let(tx,rx)=mpsc::sync_channel(1);c.manage_index(1,action,tx).unwrap();rx.recv_timeout(Duration::from_secs(40)).expect("product management response").result.unwrap()
}

fn expect_search(c:&Client, path:&Path, scope:Scope, expected:&[&str]) {
 static NEXT:AtomicU64=AtomicU64::new(701);
 let end=Instant::now()+Duration::from_secs(45);
 let want=expected.iter().map(|s|s.to_string()).collect::<BTreeSet<_>>();
 let mut last=String::new();
 while Instant::now()<end {
  let session=NEXT.fetch_add(1,Ordering::Relaxed); let ticket=Ticket{session,lane:Lane::Directory,generation:1};
  let(tx,rx)=mpsc::sync_channel(32);
  c.send(Command::Search{ticket,path:path.to_owned(),expected:None,scope,options:gui_options(),query_generation:1,cancel:Cancel::default(),reply:tx}).unwrap();
  let attempt=(Instant::now()+Duration::from_secs(3)).min(end);let mut matched=false;
  let mut complete=false; let mut total=0;
  while Instant::now()<attempt {
   match rx.recv_timeout(Duration::from_millis(50)) {
    Ok(DirectoryUpdate::View(v))=>{
     complete=matches!(v.state,LoadState::Complete|LoadState::Empty|LoadState::Partial(_));total=v.total;
     last=format!("view total={} state={:?}",total,v.state);
     let names=v.cached_rows.iter().map(|(_,r)|r.entry.name.clone()).collect::<BTreeSet<_>>();
     if complete&&total==want.len()&&names==want {matched=true;break}
     c.send(Command::Directory(DirectoryCommand::Page{ticket,revision:v.revision,start:0})).unwrap();
    },
    Ok(DirectoryUpdate::Page{rows,..})=>{
     let names=rows.iter().map(|r|r.entry.name.clone()).collect::<BTreeSet<_>>();last=format!("page {names:?} total={total} complete={complete}");
     if complete&&total==want.len()&&names==want {matched=true;break}
    },
    Ok(DirectoryUpdate::Error{message,..})=>{last=message;break},
    Ok(_)=>{},Err(mpsc::RecvTimeoutError::Timeout)=>{},Err(e)=>{last=e.to_string();break},
   }
  }
  c.send(Command::Directory(DirectoryCommand::Close(session))).unwrap();
  if matched{return} thread::sleep(Duration::from_millis(100));
 }
 panic!("real product search did not converge to {want:?}: {last}");
}
fn global_live(c:&Client,path:&Path)->Receiver<DirectoryUpdate>{
 let(tx,rx)=mpsc::sync_channel(64);c.send(Command::Search{ticket:Ticket{session:600,lane:Lane::Query,generation:1},path:path.to_owned(),expected:None,scope:Scope::Global,options:gui_options(),query_generation:1,cancel:Cancel::default(),reply:tx}).unwrap();rx
}
fn expect_live(rx:&Receiver<DirectoryUpdate>,expected:&[&str])->Vec<String>{
 let want=expected.iter().map(|s|s.to_string()).collect::<BTreeSet<_>>();let end=Instant::now()+Duration::from_secs(45);let mut last=String::new();
 while Instant::now()<end {match rx.recv_timeout(Duration::from_millis(100)){
  Ok(DirectoryUpdate::View(v))=>{let names=v.cached_rows.iter().map(|(_,r)|r.entry.name.clone()).collect::<BTreeSet<_>>();last=format!("{names:?} state={:?} total={}",v.state,v.total);if names==want&&v.total==want.len()&&matches!(v.state,LoadState::Complete|LoadState::Empty|LoadState::Partial(_)){return v.cached_rows.iter().map(|(_,r)|r.entry.name.clone()).collect()}},
  Ok(DirectoryUpdate::Error{message,..})=>panic!("Live global query failed instead of updating: {message}"),Ok(_)=>{},Err(mpsc::RecvTimeoutError::Timeout)=>{},Err(e)=>panic!("Live query disconnected: {e}"),
 }}panic!("Live global query did not update to {want:?}: {last}");
}
#[test]
fn two_real_sources_search_native_changes_and_clean_reopen() {
 let parent=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("explicit private fixture root required"));
 let base=parent.join(format!("product-e2e-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
 assert!(!base.exists());ensure_dir(&base).unwrap();
 let a=base.join("source-a");let b=base.join("source-b");let child=a.join("child");let data=base.join("data");let profile=base.join("main-profile");
 for p in [&a,&b,&child,&data,&profile]{ensure_dir(p).unwrap();}
 let settings=b"preserve main settings bytes";fs::write(profile.join("settings.json"),settings).unwrap();
 fs::write(a.join("needle.txt"),b"a").unwrap();fs::write(b.join("needle-b.txt"),b"b").unwrap();fs::write(child.join("needle-child.txt"),b"child").unwrap();
 let config=Config{data_directory:data.clone(),protected_directories:vec![profile.clone()]};
 let mut run=Running(Some(Client::start(config.clone()).unwrap()));
 assert_eq!(manage(run.client(),Action::Inspect).roots.len(),0);
 manage(run.client(),Action::Register(locate(&a).unwrap()));
 let registered=manage(run.client(),Action::Register(locate(&b).unwrap()));assert_eq!(registered.roots.len(),2); for root in &registered.roots { println!("REGISTERED state={:?} reason={}",root.state,root.reason); }
 let live=global_live(run.client(),&a);let initial=expect_live(&live,&["needle.txt","needle-b.txt","needle-child.txt"]);assert_eq!(initial[0],"needle.txt","exact stem outranks prefix before global paging");
 expect_search(run.client(),&child,Scope::Subtree,&["needle-child.txt"]);
 // No Command::Changed or rebuild: exercise real native notification convergence.
 fs::rename(a.join("needle.txt"),a.join("needle-renamed.txt")).unwrap();
 fs::remove_file(b.join("needle-b.txt")).unwrap();fs::write(b.join("needle-new.txt"),b"new").unwrap();
 expect_live(&live,&["needle-renamed.txt","needle-new.txt","needle-child.txt"]);
 run.client().send(Command::Directory(DirectoryCommand::Close(600))).unwrap();
 // A successful-open usage snapshot must remain searchable, and change same-tier order.
 let mut options=gui_options();options.search.as_mut().unwrap().usage=vec![fm_contracts::SearchUsageScore{file:ReadScope::ordinary().inspect(&child.join("needle-child.txt")).unwrap().file.id,opens:10}];
 let(tx,rx)=mpsc::sync_channel(64);
 run.client().send(Command::Search{ticket:Ticket{session:601,lane:Lane::Query,generation:1},path:a.clone(),expected:None,scope:Scope::Global,options,query_generation:1,cancel:Cancel::default(),reply:tx}).unwrap();
 let ranked=expect_live(&rx,&["needle-renamed.txt","needle-new.txt","needle-child.txt"]);assert_eq!(ranked[0],"needle-child.txt");
 run.client().send(Command::Directory(DirectoryCommand::Close(601))).unwrap();

 run.close(); assert_eq!(fs::read(profile.join("settings.json")).unwrap(),settings);
 let mut recovered=Running(Some(Client::start(config).unwrap()));assert_eq!(manage(recovered.client(),Action::Inspect).roots.len(),2);
 expect_search(recovered.client(),&a,Scope::Global,&["needle-renamed.txt","needle-new.txt","needle-child.txt"]);
 recovered.close();assert_eq!(fs::read(profile.join("settings.json")).unwrap(),settings);
}

#[test]
fn two_sources_gap_and_storage_release_are_recoverable_not_failed(){
 let parent=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("private root"));
 let base=parent.join(format!("product-gap-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));ensure_dir(&base).unwrap();
 let a=base.join("source-a");let b=base.join("source-b");for p in [&a,&b]{ensure_dir(p).unwrap();fs::write(p.join("needle.txt"),b"fixture").unwrap();}
 let mut run=Running(Some(Client::start(Config{data_directory:base.join("data"),protected_directories:vec![]}).unwrap()));
 manage(run.client(),Action::Register(locate(&a).unwrap()));manage(run.client(),Action::Register(locate(&b).unwrap()));
 expect_search(run.client(),&a,Scope::Subtree,&["needle.txt"]);expect_search(run.client(),&b,Scope::Subtree,&["needle.txt"]);
 let before=manage(run.client(),Action::Inspect);assert_eq!(before.roots.len(),2);assert!(before.database_bytes>0);
 run.client().send(Command::NotificationGap).unwrap();
 for n in 0..20 {
  if n==2 {run.client().send(Command::NotificationGap).unwrap();} // burst across close/reopen ticks
  let status=manage(run.client(),Action::Inspect);assert_eq!(status.roots.len(),2);
  for root in &status.roots {assert!(!matches!(root.state,LoadState::Failed(_)),"gap must restart conservatively, not fail: {root:?}");assert!(!root.reason.contains("usage unavailable while released"));}
  assert!(status.database_bytes>0,"a transient released source must not erase last measured capacity");
  thread::sleep(Duration::from_millis(30));
 }
 expect_search(run.client(),&a,Scope::Subtree,&["needle.txt"]);expect_search(run.client(),&b,Scope::Subtree,&["needle.txt"]);
 let pause=file_reads().pause(std::slice::from_ref(&a),&Cancel::default()).unwrap();
 let paused=manage(run.client(),Action::Inspect);assert_eq!(paused.roots.len(),2);assert!(paused.database_bytes>0);
 let ar=paused.roots.iter().find(|r|r.root.path==a).unwrap();assert!(ar.paused);assert!(ar.entries>0);assert!(!matches!(ar.state,LoadState::Failed(_)));
 let br=paused.roots.iter().find(|r|r.root.path==b).unwrap();assert!(!matches!(br.state,LoadState::Failed(_)));assert!(br.entries>0);
 drop(pause);expect_search(run.client(),&a,Scope::Subtree,&["needle.txt"]);run.close();
}

#[test]
fn source_containing_own_product_data_does_not_self_index_or_stop(){
 // Models a volume root containing AppData, without opening any real drive tree.
 let parent=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("private root"));
 let base=parent.join(format!("product-selfdata-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));ensure_dir(&base).unwrap();
 let a=base.join("virtual-volume-a");let b=base.join("virtual-volume-b");let data=a.join("app-data");let profile=a.join("settings");
 for p in [&a,&b,&data,&profile]{ensure_dir(p).unwrap();}
 fs::write(a.join("needle-a.txt"),b"a").unwrap();fs::write(b.join("needle-b.txt"),b"b").unwrap();fs::write(profile.join("needle-settings.txt"),b"preserve").unwrap();
 let config=Config{data_directory:data.clone(),protected_directories:vec![profile.clone()]};let mut run=Running(Some(Client::start(config.clone()).unwrap()));
 manage(run.client(),Action::Register(locate(&a).unwrap()));manage(run.client(),Action::Register(locate(&b).unwrap()));
 expect_search(run.client(),&a,Scope::Global,&["needle-a.txt","needle-b.txt"]);
 // A benign test-owned output under the product namespace provokes the native
 // watcher path that a real database/catalog write also uses. It is never a source.
 fs::write(data.join(DIRECTORY).join("needle-internal-test-output.txt"),b"owned test output").unwrap();
 let deadline=Instant::now()+Duration::from_secs(12);let mut quiet_polls=0usize;
 while Instant::now()<deadline {
  let status=manage(run.client(),Action::Inspect);assert_eq!(status.roots.len(),2);assert!(status.database_bytes>0);
  for root in &status.roots{assert!(!matches!(root.state,LoadState::Failed(_)),"own output stopped source: {root:?}");}
  if status.roots.iter().all(|r|!r.work_pending&&!r.paused){quiet_polls+=1;}else{quiet_polls=0;}
  thread::sleep(Duration::from_millis(100));
 }
 assert!(quiet_polls>=3,"self-written cache/catalog notifications must converge, not rescan forever");
 expect_search(run.client(),&a,Scope::Global,&["needle-a.txt","needle-b.txt"]);run.close();
 assert_eq!(fs::read(profile.join("needle-settings.txt")).unwrap(),b"preserve");
 let mut reopened=Running(Some(Client::start(config).unwrap()));expect_search(reopened.client(),&a,Scope::Global,&["needle-a.txt","needle-b.txt"]);reopened.close();
}

// Upgrade recovery tests use the actual product Worker, registered actor,
// registry and on-disk publisher. No edited registry JSON or mocked replies.
fn dirty_fixture(label:&str)->(Config,LocatedFile){
 let parent=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("private fixture root"));
 let base=parent.join(format!("product-{label}-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
 assert!(!base.exists());let root=base.join("source");ensure_dir(&root).unwrap();fs::write(root.join("needle.txt"),b"original source").unwrap();
 (Config{data_directory:base.join("data"),protected_directories:vec![]},locate(&root).unwrap())
}
fn worker_complete(w:&Worker,entries:usize){
 let end=Instant::now()+Duration::from_secs(45);
 loop{let s=w.status().unwrap();let r=&s.roots[0];assert!(!matches!(r.state,LoadState::Failed(_)),"real source failed: {r:?}");
  if matches!(r.state,LoadState::Complete)&&r.entries==entries&&!r.work_pending{return}
  assert!(Instant::now()<end,"real source did not complete: {r:?}");thread::sleep(Duration::from_millis(20));
 }
}
fn generation_path(w:&Worker)->PathBuf{
 let r=&w.catalog.sources[0];w.base.join(format!("source-{}",r.id)).join(format!("generation-{:020}",r.generation))
}
fn generation_bytes(root:&Path)->BTreeMap<PathBuf,(u64,String)>{
 fn visit(root:&Path,p:&Path,out:&mut BTreeMap<PathBuf,(u64,String)>){
  for e in fs::read_dir(p).unwrap(){let e=e.unwrap();let m=fs::symlink_metadata(e.path()).unwrap();assert!(!m.file_type().is_symlink());
   if m.is_dir(){visit(root,&e.path(),out)}else{let bytes=fs::read(e.path()).unwrap();out.insert(e.path().strip_prefix(root).unwrap().to_path_buf(),(bytes.len()as u64,format!("{:x}",Sha256::digest(bytes))));}
  }
 }
 let mut out=BTreeMap::new();visit(root,root,&mut out);assert!(!out.is_empty());out
}
fn assert_registry_dirty(generation:&Path){
 let v:serde_json::Value=serde_json::from_slice(&fs::read(generation.join("profile/compact-startup-v1.json")).unwrap()).unwrap();
 assert_eq!(v["active"]["state"]["state"],"Dirty","must be a genuinely unclean registered generation, not a manufactured error");
}
#[test]
fn persisted_dirty_upgrade_retains_registration_and_one_rebuild_preserves_old_generation(){
 let(config,root)=dirty_fixture("dirty-upgrade");let mut w=Worker::new(config.clone());w.manage(Action::Register(root.clone())).unwrap();worker_complete(&w,1);
 let id=w.catalog.sources[0].id.clone();let old_generation=generation_path(&w);assert_eq!(w.catalog.sources[0].generation,1);
 // Raw client Drop joins the actual actor with cancelled lifetime, deliberately
 // without the normal-close receipt. It reproduces the persisted Dirty class.
 let Live{actor,owner}=w.slots.get_mut(&id).unwrap().live.take().unwrap();drop(actor);owner.join().unwrap();drop(w);
 assert_registry_dirty(&old_generation);let original=generation_bytes(&old_generation);
 let mut reopened=Worker::new(config.clone());assert!(reopened.startup_error.is_none());assert_eq!(reopened.catalog.sources.len(),1);
 assert!(reopened.slots[&id].live.is_none());let inspected=reopened.manage(Action::Inspect).unwrap();assert_eq!(inspected.roots.len(),1);
 assert!(matches!(inspected.roots[0].state,LoadState::Failed(_)));assert!(inspected.roots[0].reason.contains("重建"),"actionable guidance required: {}",inspected.roots[0].reason);
 reopened.manage(Action::Register(root.clone())).unwrap();assert_eq!(reopened.catalog.sources[0].generation,1);assert!(reopened.slots[&id].live.is_none(),"re-register must not fake repair or silently rebuild");
 assert_eq!(generation_bytes(&old_generation),original);
 reopened.manage(Action::Rebuild(root.clone())).unwrap();assert_eq!(reopened.catalog.sources[0].generation,2);worker_complete(&reopened,1);
 assert_eq!(generation_bytes(&old_generation),original,"explicit rebuild must preserve all old-generation bytes");reopened.close_all().unwrap();drop(reopened);
 let mut client=Running(Some(Client::start(config).unwrap()));expect_search(client.client(),&root.path,Scope::Subtree,&["needle.txt"]);client.close();
 assert_eq!(generation_bytes(&old_generation),original);assert_eq!(fs::read(root.path.join("needle.txt")).unwrap(),b"original source");
}
#[test]
fn same_process_cancelled_dirty_rebuild_succeeds_on_first_attempt(){
 let(config,root)=dirty_fixture("dirty-live");let mut w=Worker::new(config);w.manage(Action::Register(root.clone())).unwrap();worker_complete(&w,1);
 let old=generation_path(&w);w.manage(Action::CancelBuild(root.clone())).unwrap();
 let end=Instant::now()+Duration::from_secs(10);loop{let s=w.status().unwrap();let r=&s.roots[0];if r.reason.contains("Storage is released")&&!r.work_pending{break}assert!(Instant::now()<end,"cancel never released: {r:?}");thread::sleep(Duration::from_millis(10));}
 assert_registry_dirty(&old);
 w.manage(Action::Rebuild(root.clone())).expect("first explicit rebuild of a successfully retired Dirty owner must work");
 assert_eq!(w.catalog.sources[0].generation,2);worker_complete(&w,1);assert!(old.exists());assert_registry_dirty(&old);w.close_all().unwrap();
}
#[test]
fn genuine_checkpoint_failure_blocks_repeated_rebuild_without_generation_advance(){
 let(config,root)=dirty_fixture("dirty-close-failure");let mut w=Worker::new(config);w.manage(Action::Register(root.clone())).unwrap();worker_complete(&w,1);
 let old=generation_path(&w);let db=old.join("namespace/store-00000000000000000000000000000001/compact-r6.sqlite");assert!(db.exists(),"owned database fixture path changed");
 let reader=rusqlite::Connection::open_with_flags_and_vfs(std::fs::canonicalize(&db).unwrap(),rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,"win32-longpath").unwrap();reader.execute_batch("BEGIN").unwrap();
 let _:i64=reader.query_row("SELECT count(*) FROM sqlite_master",[],|r|r.get(0)).unwrap();
 // Keep the read snapshot while the real native notification updates the WAL.
 let wal=db.with_file_name("compact-r6.sqlite-wal");let previous_wal=fs::read(&wal).unwrap();
 fs::write(root.path.join("needle-new.txt"),b"new generation input").unwrap();
 let end=Instant::now()+Duration::from_secs(20);loop{
  if fs::read(&wal).is_ok_and(|bytes|bytes!=previous_wal){break}
  assert!(Instant::now()<end,"native notification never produced newer WAL frames");thread::sleep(Duration::from_millis(10));
 }
 let revision=w.catalog.revision;
 let first=w.manage(Action::Rebuild(root.clone())).expect_err("real checkpoint failure must not be accepted as successful retired Dirty");assert!(!first.is_empty());assert_eq!(w.catalog.revision,revision);assert_eq!(w.catalog.sources[0].generation,1);
 reader.execute_batch("ROLLBACK").unwrap();drop(reader);
 let second=w.manage(Action::Rebuild(root.clone())).expect_err("taking live on a failed close must not permit a second-click bypass");assert_eq!(second,first);
 assert_eq!(w.catalog.revision,revision);assert_eq!(w.catalog.sources[0].generation,1);assert!(old.exists());assert_registry_dirty(&old);
 w.close_all().unwrap();
}

#[test]
fn three_persisted_dirty_sources_remain_visible_via_normal_client_inspect(){
 let(config,first)=dirty_fixture("three-dirty");let mut roots=vec![first.clone()];
 for name in ["source-b","source-c"]{let path=first.path.parent().unwrap().join(name);ensure_dir(&path).unwrap();fs::write(path.join("needle.txt"),b"original source").unwrap();roots.push(locate(&path).unwrap());}
 let mut w=Worker::new(config.clone());for root in &roots{w.manage(Action::Register(root.clone())).unwrap();}
 let end=Instant::now()+Duration::from_secs(45);loop{let s=w.status().unwrap();if s.roots.len()==3&&s.roots.iter().all(|r|matches!(r.state,LoadState::Complete)&&r.entries==1&&!r.work_pending){break}assert!(Instant::now()<end,"three sources not ready: {:?}",s.roots);thread::sleep(Duration::from_millis(20));}
 let registrations=w.catalog.sources.clone();let mut old=vec![];
 for r in &registrations{let generation=w.base.join(format!("source-{}",r.id)).join(format!("generation-{:020}",r.generation));let Live{actor,owner}=w.slots.get_mut(&r.id).unwrap().live.take().unwrap();drop(actor);owner.join().unwrap();assert_registry_dirty(&generation);old.push(generation);}
 drop(w);let snapshots=old.iter().map(|p|generation_bytes(p)).collect::<Vec<_>>();
 let started=Instant::now();let mut running=Running(Some(Client::start(config).unwrap()));
 let status=manage(running.client(),Action::Inspect);println!("THREE_DIRTY_INSPECT elapsed_ms={} roots={}",started.elapsed().as_millis(),status.roots.len());
 assert_eq!(running.client().startup_state(),StartupState::Ready);assert_eq!(status.roots.len(),3);
 for r in &status.roots{assert!(matches!(&r.state,LoadState::Failed(_)));assert!(!r.reason.is_empty());assert!(!r.work_pending);}
 // Failed roots are actionable registrations, not an aggregate owner startup failure.
 for (p,before) in old.iter().zip(&snapshots){assert_eq!(&generation_bytes(p),before);assert_registry_dirty(p);}
 let again=manage(running.client(),Action::Inspect);assert_eq!(again.roots.len(),3);running.close();
 for (p,before) in old.iter().zip(&snapshots){assert_eq!(&generation_bytes(p),before);}
}

// Actual NTFS hard-link policy refusal creates a sealed Observed generation.
// No edited JSON, mocked scan event, ACL change, or user data is involved.
fn real_coverage_fixture(observed:bool){
 let(config,a)=dirty_fixture(if observed{"observed-dirty-global"}else{"clean-dirty-global"});
 if observed{let first=a.path.join("policy-hardlink.bin");fs::write(&first,b"owned hardlink fixture").unwrap();fs::hard_link(&first,a.path.join("policy-hardlink-alias.bin")).unwrap();}
 let bp=a.path.parent().unwrap().join("source-b");ensure_dir(&bp).unwrap();fs::write(bp.join("needle-b.txt"),b"dirty source").unwrap();let b=locate(&bp).unwrap();
 let mut w=Worker::new(config.clone());w.manage(Action::Register(a.clone())).unwrap();w.manage(Action::Register(b.clone())).unwrap();
 let end=Instant::now()+Duration::from_secs(45);loop{let status=w.status().unwrap();let ar=status.roots.iter().find(|r|r.root==a).unwrap();let br=status.roots.iter().find(|r|r.root==b).unwrap();
  let a_ready=if observed{matches!(&ar.state,LoadState::Partial(reason)if reason.contains("read_issues=2"))}else{matches!(ar.state,LoadState::Complete)};
  if a_ready&&!ar.work_pending&&matches!(br.state,LoadState::Complete)&&!br.work_pending{break}
  assert!(Instant::now()<end,"real sources not settled: {:?}",status.roots);thread::sleep(Duration::from_millis(20));
 }
 let aid=w.exact(&a).unwrap();let bid=w.exact(&b).unwrap();
 let ag=w.base.join(format!("source-{aid}")).join("generation-00000000000000000001");let bg=w.base.join(format!("source-{bid}")).join("generation-00000000000000000001");
 if observed{
  let db=ag.join("namespace/store-00000000000000000000000000000001/compact-r6.sqlite");
  let reader=rusqlite::Connection::open_with_flags_and_vfs(fs::canonicalize(db).unwrap(),rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,"win32-longpath").unwrap();
  let(published,sealed):(Option<i64>,Option<i64>)=reader.query_row("SELECT published_root,observed_root FROM logical_roots",[],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();assert!(published.is_none());assert!(sealed.is_some(),"real SQLite observation required");drop(reader);
 }
 let Live{actor,owner}=w.slots.get_mut(&bid).unwrap().live.take().unwrap();drop(actor);owner.join().unwrap();assert_registry_dirty(&bg);w.close_all().unwrap();drop(w);
 let dirty_bytes=generation_bytes(&bg);let mut running=Running(Some(Client::start(config.clone()).unwrap()));let status=manage(running.client(),Action::Inspect);assert_eq!(status.roots.len(),2);assert!(matches!(status.roots.iter().find(|r|r.root==b).unwrap().state,LoadState::Failed(_)));
 let ticket=Ticket{session:760,lane:Lane::Query,generation:1};let(tx,rx)=mpsc::sync_channel(64);running.client().send(Command::Search{ticket,path:a.path.clone(),expected:None,scope:Scope::Global,options:gui_options(),query_generation:1,cancel:Cancel::default(),reply:tx}).unwrap();
 let end=Instant::now()+Duration::from_secs(45);let view=loop{assert!(Instant::now()<end,"real mixed global query never published");match rx.recv_timeout(Duration::from_millis(100)){
  Ok(DirectoryUpdate::View(v))if !v.cached_rows.is_empty()=>break v,
  Ok(DirectoryUpdate::Error{message,..})=>panic!("healthy source must survive Dirty peer: {message}"),_=>{}
 }};
 assert_eq!(view.total,1);assert_eq!(view.cached_rows.len(),1);assert_eq!(view.cached_rows[0].1.entry.file.path,a.path.join("needle.txt"));
 assert!(matches!(&view.state,LoadState::Partial(reason)if reason.contains(&b.path.display().to_string())&&reason.contains("not complete")),"coverage must name missing source: {:?}",view.state);assert!(view.issues>=1);if observed{assert!(view.issues>=3);assert!(matches!(&view.state,LoadState::Partial(reason)if reason.contains("read_issues=2")));}
 let(tx,crx)=mpsc::sync_channel(1);running.client().send(Command::Directory(DirectoryCommand::Capture{ticket,revision:view.revision,request:761,one:Some(view.cached_rows[0].1.id),reply:tx})).unwrap();
 let captured=crx.recv_timeout(Duration::from_secs(15)).unwrap();match captured{DirectoryUpdate::Captured{ticket:t,request,result}=>{assert_eq!(t,ticket);assert_eq!(request,761);let files=result.expect("real healthy/observed capture must map to displayed actor");assert_eq!(files,vec![ReadScope::ordinary().inspect(&a.path.join("needle.txt")).unwrap().file]);},_=>panic!("unexpected capture reply")}
 running.client().send(Command::Directory(DirectoryCommand::Close(ticket.session))).unwrap();running.close();assert_eq!(generation_bytes(&bg),dirty_bytes);
 // Now make the remaining healthy source genuinely Dirty too; all-failed cannot
 // be represented as an empty successful global search.
 let mut w=Worker::new(config.clone());let Live{actor,owner}=w.slots.get_mut(&aid).unwrap().live.take().expect("cleanly closed source must recover");drop(actor);owner.join().unwrap();assert_registry_dirty(&ag);drop(w);
 let mut all_failed=Running(Some(Client::start(config).unwrap()));let status=manage(all_failed.client(),Action::Inspect);assert!(status.roots.iter().all(|r|matches!(r.state,LoadState::Failed(_))));
 let(tx,rx)=mpsc::sync_channel(32);all_failed.client().send(Command::Search{ticket,path:a.path.clone(),expected:None,scope:Scope::Global,options:gui_options(),query_generation:2,cancel:Cancel::default(),reply:tx}).unwrap();
 let end=Instant::now()+Duration::from_secs(15);loop{assert!(Instant::now()<end,"all-failed query must report failure");match rx.recv_timeout(Duration::from_millis(100)){Ok(DirectoryUpdate::Error{message,..})=>{assert!(message.contains("No registered source"));assert!(message.contains(&a.path.display().to_string())&&message.contains(&b.path.display().to_string()));break},Ok(DirectoryUpdate::View(v))=>panic!("all-failed published fake result {:?}",v.state),_=>{}}}all_failed.close();assert_eq!(generation_bytes(&bg),dirty_bytes);
}
#[test]fn real_sqlite_observed_plus_dirty_global_search_preserves_coverage_and_capture(){real_coverage_fixture(true)}
#[test]fn real_clean_plus_dirty_global_search_preserves_coverage_and_capture(){real_coverage_fixture(false)}

// Append to compact_product_owner_e2e_tests.rs. Windows-only containing module.
fn real_product_route_fault_fixture(lock_database:bool){
 let observed=true;
 let(config,a)=dirty_fixture(if lock_database{"observed-dirty-denied"}else{"observed-dirty-offline"});
 if observed{let first=a.path.join("policy-hardlink.bin");fs::write(&first,b"owned hardlink fixture").unwrap();fs::hard_link(&first,a.path.join("policy-hardlink-alias.bin")).unwrap();}
 let bp=a.path.parent().unwrap().join("source-b");ensure_dir(&bp).unwrap();fs::write(bp.join("needle-b.txt"),b"dirty source").unwrap();let b=locate(&bp).unwrap();
 let cp=a.path.parent().unwrap().join("source-c");ensure_dir(&cp).unwrap();fs::write(cp.join("needle-c.txt"),b"dirty peer").unwrap();let c=locate(&cp).unwrap();
 let mut w=Worker::new(config.clone());w.manage(Action::Register(a.clone())).unwrap();w.manage(Action::Register(b.clone())).unwrap();w.manage(Action::Register(c.clone())).unwrap();
 let end=Instant::now()+Duration::from_secs(45);loop{let status=w.status().unwrap();let ar=status.roots.iter().find(|r|r.root==a).unwrap();let br=status.roots.iter().find(|r|r.root==b).unwrap();
  let a_ready=if observed{matches!(&ar.state,LoadState::Partial(reason)if reason.contains("read_issues=2"))}else{matches!(ar.state,LoadState::Complete)};
  if a_ready&&!ar.work_pending&&matches!(br.state,LoadState::Complete)&&!br.work_pending&&status.roots.iter().any(|r|r.root==c&&matches!(r.state,LoadState::Complete)&&!r.work_pending){break}
  assert!(Instant::now()<end,"real sources not settled: {:?}",status.roots);thread::sleep(Duration::from_millis(20));
 }
 let aid=w.exact(&a).unwrap();let bid=w.exact(&b).unwrap();let cid=w.exact(&c).unwrap();
 let ag=w.base.join(format!("source-{aid}")).join("generation-00000000000000000001");let bg=w.base.join(format!("source-{bid}")).join("generation-00000000000000000001");
 if observed{
  let db=ag.join("namespace/store-00000000000000000000000000000001/compact-r6.sqlite");
  let reader=rusqlite::Connection::open_with_flags_and_vfs(fs::canonicalize(db).unwrap(),rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,"win32-longpath").unwrap();
  let(published,sealed):(Option<i64>,Option<i64>)=reader.query_row("SELECT published_root,observed_root FROM logical_roots",[],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();assert!(published.is_none());assert!(sealed.is_some(),"real SQLite observation required");drop(reader);
 }
 let cg=w.base.join(format!("source-{cid}")).join("generation-00000000000000000001");
 let Live{actor,owner}=w.slots.get_mut(&cid).unwrap().live.take().unwrap();drop(actor);owner.join().unwrap();assert_registry_dirty(&cg);w.close_all().unwrap();drop(w);
 let dirty_bytes=generation_bytes(&cg);
 // A real missing root or an actual Win32 sharing refusal, not edited catalog or fake actor replies.
 let moved=bp.with_file_name("source-b-offline");
 let denied=if lock_database {
  use std::os::windows::fs::OpenOptionsExt;
  let db=bg.join("namespace/store-00000000000000000000000000000001/compact-r6.sqlite");
  Some(fs::OpenOptions::new().read(true).share_mode(0).open(fs::canonicalize(db).unwrap()).unwrap())
 }else{fs::rename(&bp,&moved).unwrap();None};
 let started=Instant::now();let mut running=Running(Some(Client::start(config.clone()).unwrap()));
 let route=crate::product_index_route::IndexRoute::Product(running.client().clone());assert!(route.is_product());route.attach_remote_reads().unwrap();
 let(tx,irx)=mpsc::sync_channel(1);route.inspect_before(880,tx,Instant::now()+Duration::from_secs(10)).unwrap();
 let first=irx.recv_timeout(Duration::from_secs(10));let exceeded_ui_deadline=matches!(first,Err(mpsc::RecvTimeoutError::Timeout));
 let reply=match first {Ok(r)=>r,Err(mpsc::RecvTimeoutError::Timeout)=>irx.recv_timeout(Duration::from_secs(65)).expect("real startup did not eventually answer"),Err(e)=>panic!("inspect disconnected: {e}")};
 println!("PRODUCT_ROUTE_REAL_FAULT lock_database={lock_database} inspect_ms={} exceeded_ui_deadline={exceeded_ui_deadline}",started.elapsed().as_millis());
 assert_eq!(reply.request,880);let mut status=reply.result.expect("a source failure must not make whole owner unavailable");assert_eq!(status.roots.len(),3);
 assert!(!exceeded_ui_deadline,"deferred startup must keep Inspect responsive");
 // Initial Loading is a truthful response, not the terminal failed/observed state.
 // Wait using new Inspect requests only; never replay mutations or infer empty counts.
 let settle=Instant::now()+Duration::from_secs(65);let mut request=900u64;
 while route.opening(){assert!(Instant::now()<settle,"sources never settled");thread::sleep(Duration::from_millis(10));request+=1;let(tx,irx)=mpsc::sync_channel(1);route.inspect_before(request,tx,Instant::now()+Duration::from_secs(10)).unwrap();let r=irx.recv_timeout(Duration::from_secs(10)).expect("Inspect blocked during source validation");assert_eq!(r.request,request);status=r.result.unwrap();assert_eq!(status.roots.len(),3);}
 // Startup can settle just after an initializing snapshot; request final actual states.
 let(tx,irx)=mpsc::sync_channel(1);route.inspect_before(889,tx,Instant::now()+Duration::from_secs(10)).unwrap();status=irx.recv_timeout(Duration::from_secs(10)).unwrap().result.unwrap();
 println!("PRODUCT_ROUTE_REAL_FAULT settled_ms={} roots={}",started.elapsed().as_millis(),status.roots.len());
 let br=status.roots.iter().find(|r|r.root==b).unwrap();assert!(matches!(br.state,LoadState::Failed(_)),"actual source fault must be visible: {br:?}");assert!(!br.reason.is_empty());
 assert!(matches!(status.roots.iter().find(|r|r.root==c).unwrap().state,LoadState::Failed(_)));
 // Fresh read through the exact normal settings route after initialization, not a legacy client.
 let(tx,irx)=mpsc::sync_channel(1);route.inspect_before(881,tx,Instant::now()+Duration::from_secs(10)).unwrap();assert_eq!(irx.recv_timeout(Duration::from_secs(10)).unwrap().result.unwrap().roots.len(),3);
 let ticket=Ticket{session:760,lane:Lane::Query,generation:1};let(tx,rx)=mpsc::sync_channel(64);route.send(Command::Search{ticket,path:a.path.clone(),expected:None,scope:Scope::Global,options:gui_options(),query_generation:1,cancel:Cancel::default(),reply:tx}).unwrap();
 let end=Instant::now()+Duration::from_secs(45);let view=loop{assert!(Instant::now()<end,"real mixed global query never published");match rx.recv_timeout(Duration::from_millis(100)){
  Ok(DirectoryUpdate::View(v))if !v.cached_rows.is_empty()=>break v,
  Ok(DirectoryUpdate::Error{message,..})=>panic!("healthy source must survive Dirty peer: {message}"),_=>{}
 }};
 assert_eq!(view.total,1);assert_eq!(view.cached_rows.len(),1);assert_eq!(view.cached_rows[0].1.entry.file.path,a.path.join("needle.txt"));
 assert!(matches!(&view.state,LoadState::Partial(reason)if reason.contains(&b.path.display().to_string())&&reason.contains(&c.path.display().to_string())&&reason.contains("not complete")),"coverage must name missing source: {:?}",view.state);assert!(view.issues>=1);if observed{assert!(view.issues>=4);assert!(matches!(&view.state,LoadState::Partial(reason)if reason.contains("read_issues=2")));}
 let(tx,crx)=mpsc::sync_channel(1);route.send(Command::Directory(DirectoryCommand::Capture{ticket,revision:view.revision,request:761,one:Some(view.cached_rows[0].1.id),reply:tx})).unwrap();
 let captured=crx.recv_timeout(Duration::from_secs(15)).unwrap();match captured{DirectoryUpdate::Captured{ticket:t,request,result}=>{assert_eq!(t,ticket);assert_eq!(request,761);let files=result.expect("real healthy/observed capture must map to displayed actor");assert_eq!(files,vec![ReadScope::ordinary().inspect(&a.path.join("needle.txt")).unwrap().file]);},_=>panic!("unexpected capture reply")}
 route.send(Command::Directory(DirectoryCommand::Close(ticket.session))).unwrap();running.close();drop(denied);if !lock_database{fs::rename(&moved,&bp).unwrap();}
 assert_eq!(generation_bytes(&cg),dirty_bytes);assert_eq!(fs::read(a.path.join("needle.txt")).unwrap(),b"original source");assert_eq!(fs::read(bp.join("needle-b.txt")).unwrap(),b"dirty source");
}

#[test]fn real_product_route_observed_dirty_and_missing_source_preserve_healthy_capture(){real_product_route_fault_fixture(false)}
#[test]fn real_product_route_observed_dirty_and_share_denied_database_preserve_healthy_capture(){real_product_route_fault_fixture(true)}

// Requires the independent index test-only parked-lifecycle control. No normal
// product path creates or adopts this fixture state.
#[cfg(feature="experimental-compact-test-hooks")]
#[test]
fn product_parked_rebuild_advances_catalog_preserves_old_namespace_and_settings(){
 let parent=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture root"));
 let base=parent.join(format!("product-parked-rebuild-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
 assert!(!base.exists());let src=base.join("source");let settings=base.join("settings");ensure_dir(&src).unwrap();ensure_dir(&settings).unwrap();
 fs::write(src.join("needle.txt"),b"preserve source bytes").unwrap();fs::write(settings.join("settings.json"),b"preserve settings bytes").unwrap();
 let root=locate(&src).unwrap();let id=source_id(&root).unwrap();let mut w=Worker::new(Config{data_directory:base.join("data"),protected_directories:vec![settings.clone()]});
 assert!(w.startup_error.is_none());w.manage(Action::Register(root.clone())).unwrap();
 let end=Instant::now()+Duration::from_secs(40);loop{let s=w.status().unwrap();if s.roots.iter().any(|r|r.root==root&&matches!(r.state,LoadState::Complete)&&r.entries==1){break}assert!(Instant::now()<end,"initial real source not Complete");thread::sleep(Duration::from_millis(20));}
 let previous=w.catalog.sources.iter().find(|r|r.id==id).unwrap().generation;
 let old=w.base.join(format!("source-{id}")).join(format!("generation-{previous:020}"));
 w.slots[&id].live.as_ref().unwrap().actor.test_park_after_exhausted_followup().unwrap().recv_timeout(Duration::from_secs(25)).unwrap().unwrap();
 fn databases(path:&Path,out:&mut BTreeMap<PathBuf,Vec<u8>>){for e in fs::read_dir(path).unwrap(){let e=e.unwrap();let t=e.file_type().unwrap();assert!(!t.is_symlink());if t.is_dir(){databases(&e.path(),out)}else if e.file_name()=="compact-r6.sqlite"{out.insert(e.path(),fs::read(e.path()).unwrap());}}}
 let mut before=BTreeMap::new();databases(&old,&mut before);assert!(!before.is_empty(),"must verify actual old databases, not empty equality");assert!(before.values().all(|b|!b.is_empty()));
 let suspended=w.status().unwrap();let r=suspended.roots.iter().find(|r|r.root==root).unwrap();assert!(r.paused);assert!(!r.work_pending);
 w.manage(Action::Rebuild(root.clone())).unwrap();
 assert_eq!(w.catalog.sources.iter().find(|r|r.id==id).unwrap().generation,previous+1);
 assert_eq!(load_catalog(&w.base).unwrap().sources.iter().find(|r|r.id==id).unwrap().generation,previous+1);
 assert!(w.slots[&id].retirement_error.is_none());assert!(w.slots[&id].live.is_some());
 let end=Instant::now()+Duration::from_secs(40);loop{let s=w.status().unwrap();if s.roots.iter().any(|r|r.root==root&&matches!(r.state,LoadState::Complete)&&r.entries==1){break}assert!(Instant::now()<end,"new product generation not Complete");thread::sleep(Duration::from_millis(20));}
 w.close_all().unwrap();let mut after=BTreeMap::new();databases(&old,&mut after);assert_eq!(before,after,"old closed namespace must not be adopted, overwritten or removed");
 assert_eq!(fs::read(src.join("needle.txt")).unwrap(),b"preserve source bytes");assert_eq!(fs::read(settings.join("settings.json")).unwrap(),b"preserve settings bytes");
}
