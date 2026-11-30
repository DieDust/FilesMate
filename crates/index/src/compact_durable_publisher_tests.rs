use std::collections::HashSet;
use super::*;
use crate::capacity_runtime::compact::Limits as DiskLimits;
use std::ffi::OsStr;
use fm_query::{conditions::SearchQuery,ordering::SearchSort};
struct Fixture {root:Entry,scope:ReadScope,store:Store,cache:PathBuf}
impl Fixture {
 fn new(label:&str)->Self {
  let path=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned root required")).join(label);
  assert!(!path.exists());let cache=path.join("cache");std::fs::create_dir_all(&cache).unwrap();
  let scope=ReadScope::private(vec![path.clone()]).unwrap();let root=scope.authorize(&path).unwrap().inspect(&path).unwrap();
  let store=Store::open_with_scope(&cache,scope.clone()).unwrap();assert!(store._storage_lease.is_none()&&store.capacity.is_none());
  Self{root,scope,store,cache}
 }
 fn publisher(&self)->Publisher{
 let parent=self.root.file.path.parent().unwrap();let name=format!("{}-durable",self.root.file.path.file_name().unwrap().to_string_lossy());
 let owned=OwnedStore::create(parent,OsStr::new(&name),DiskLimits{capacity:crate::capacity_runtime::compact::Capacity::Explicit(512*1024*1024),max_batch_bytes:1024*1024}).unwrap();
 Publisher::new(owned,1,self.scope.clone(),self.root.clone(),self.store.exclusions.clone(),Budgets::default()).unwrap()
 }
 fn entry(&self,name:&str,object:u64,dir:bool)->Entry{
  Entry{file:LocatedFile{id:FileId{volume:self.root.file.id.volume,object:self.root.file.id.object^object^0x7f00000000000000},path:self.root.file.path.join(name)},name:Path::new(name).file_name().unwrap().to_string_lossy().into(),is_dir:dir,is_link:false,size:if dir{0}else{17},modified_ms:1700000000000,details:EntryDetails{verification:EntryVerification::DirectorySnapshot,created_ms:Some(0),accessed_ms:None,attributes:Some(if dir{16}else{32})}}
 }
 fn batch(&self,epoch:i64,entries:Vec<Entry>)->Scan{Scan::Batch{root:self.root.file.path.clone(),epoch,entries}}
 fn end(&self,epoch:i64,state:LoadState,issues:usize)->Scan{Scan::End{root:self.root.file.path.clone(),epoch,state,issues}}
 fn request(&self)->QueryRequest{QueryRequest{smart:None,calendar:None,query:SearchQuery::default(),scope:Scope::Subtree,directory:self.root.file.path.clone(),filter:String::new(),sort:SearchSort::default(),grouping:EntryGrouping::FoldersFirst,show_hidden:true,hidden:vec![],include_executables:true,offset:0,limit:200}}
 fn all(&self,p:&mut Publisher,t:&PublishedToken)->Vec<Entry>{
  let mut q=self.request();let mut rows=Vec::new();loop {let page=p.query(t,&q,Limits::default()).unwrap();let total=page.total;rows.extend(page.entries);if rows.len()>=total{break}q.offset+=q.limit;}rows
 }
 fn publish_one(&self,p:&mut Publisher,epoch:i64,name:&str)->PublishedToken{
  p.begin(epoch,Start::ExplicitRebuild,Mode::Normal).unwrap();assert_eq!(p.accept(self.batch(epoch,vec![self.entry(name,epoch as u64,false)])),Outcome::Staged);
  assert_eq!(p.accept(self.end(epoch,LoadState::Complete,0)),Outcome::Published);p.token().unwrap()
 }
}
#[test]
fn publisher_keeps_old_snapshot_until_atomic_terminal_and_rejects_old_page_token(){
 let f=Fixture::new("r7-publish");let mut p=f.publisher();let old=f.publish_one(&mut p,1,"old.txt");
 p.begin(2,Start::Automatic,Mode::Normal).unwrap();assert_eq!(p.accept(f.batch(2,vec![f.entry("new.txt",2,false)])),Outcome::Staged);
 assert_eq!(f.all(&mut p,&old)[0].name,"old.txt");assert_eq!(p.state(),&LoadState::Loading);
 assert_eq!(p.accept(f.end(2,LoadState::Complete,0)),Outcome::Published);let next=p.token().unwrap();assert_ne!(old,next);
 assert!(p.query(&old,&f.request(),Limits::default()).is_err());assert_eq!(f.all(&mut p,&next)[0].name,"new.txt");
 assert_eq!(p.accept(f.end(2,LoadState::Failed("late".into()),1)),Outcome::Ignored);assert_eq!(p.state(),&LoadState::Complete);
}
#[test]
fn publisher_failure_latches_and_old_epochs_cannot_change_active_generation(){
 let f=Fixture::new("r7-latch");let mut p=f.publisher();let old=f.publish_one(&mut p,1,"old.txt");p.begin(2,Start::Automatic,Mode::Normal).unwrap();let cancel=p.cancel().unwrap();
 let mut invalid=f.entry("invalid.txt",7,false);invalid.file.id.volume^=1;
 assert_eq!(p.accept(f.batch(2,vec![invalid])),Outcome::Failed);let failed=p.state().clone();assert!(cancel.is_cancelled());assert!(!p.closed());
 assert!(p.begin(3,Start::Automatic,Mode::Normal).is_err());assert_eq!(p.state(),&failed);
 for event in [f.batch(2,vec![f.entry("late.txt",8,false)]),f.end(2,LoadState::Complete,0),Scan::NormalBaseline{root:f.root.file.path.clone(),epoch:2},Scan::Remove{root:f.root.file.path.clone(),epoch:2,paths:vec![]},Scan::Backend{root:f.root.file.path.clone(),epoch:2,mode:"late".into(),reason:String::new(),volume:String::new(),cursor:None}]{assert_eq!(p.accept(event),Outcome::Ignored)}
 assert_eq!(f.all(&mut p,&old)[0].name,"old.txt");p.begin(3,Start::ExplicitRebuild,Mode::Normal).unwrap();
 assert_eq!(p.accept(f.batch(2,vec![f.entry("stale.txt",9,false)])),Outcome::Ignored);assert_eq!(p.accept(f.end(2,LoadState::Complete,0)),Outcome::Ignored);
 assert_eq!(p.accept(f.end(3,LoadState::Empty,0)),Outcome::Published);let empty=p.token().unwrap();assert!(f.all(&mut p,&empty).is_empty());
}
#[test]
fn publisher_partial_cancelled_and_issues_never_replace_last_good_snapshot(){
 let f=Fixture::new("r7-incomplete");let mut p=f.publisher();let old=f.publish_one(&mut p,1,"old.txt");
 for (epoch,state,issues) in [(2,LoadState::Partial("unreadable".into()),1),(3,LoadState::Cancelled,0),(4,LoadState::Complete,1)]{
  p.begin(epoch,Start::Automatic,Mode::Normal).unwrap();p.accept(f.batch(epoch,vec![f.entry("incomplete.txt",epoch as u64,false)]));assert_eq!(p.accept(f.end(epoch,state,issues)),Outcome::Deferred);assert_eq!(p.token(),Some(old.clone()));assert_eq!(f.all(&mut p,&old)[0].name,"old.txt");
 }
 p.begin(5,Start::Automatic,Mode::Normal).unwrap();assert_eq!(p.accept(f.end(5,LoadState::Failed("first failure".into()),1)),Outcome::Failed);
 assert_eq!(p.accept(f.end(5,LoadState::Failed("later cleanup".into()),1)),Outcome::Ignored);assert_eq!(p.state(),&LoadState::Failed("first failure".into()));
}
fn run_actual_scan(f:&Fixture,p:&mut Publisher,epoch:i64,old:Option<&PublishedToken>)->(Vec<Entry>,usize){
 p.begin(epoch,Start::ExplicitRebuild,Mode::Normal).unwrap();let(tx,rx)=mpsc::sync_channel(4);let root=f.root.file.clone();let cache=f.cache.clone();let cancel=p.cancel().unwrap();let exclusions=f.store.exclusions.clone();let scope=f.scope.clone();
 let worker=thread::spawn(move||scan(root,epoch,None,tx,cache,cancel,exclusions,scope));let mut rows=Vec::new();let mut batches=0;let mut terminal=false;
 while let Ok(event)=rx.recv_timeout(Duration::from_secs(30)){
  if let Scan::Batch{entries,..}=&event {rows.extend(entries.clone());batches+=1;if let Some(t)=old{assert_eq!(p.token(),Some(t.clone()));assert!(!f.all(p,t).is_empty())}}
  terminal=matches!(&event,Scan::End{..});let outcome=p.accept(event);assert!(!matches!(outcome,Outcome::Failed));if terminal{assert_eq!(outcome,Outcome::Published);break}
 }
 assert!(terminal);worker.join().unwrap();(rows,batches)
}
#[test]
fn publisher_actual_private_scanner_writes_batches_then_queries_original_projection(){
 let f=Fixture::new("r7-real-scan");std::fs::create_dir_all(f.root.file.path.join("dir")).unwrap();
 for i in 0..300 {std::fs::write(f.root.file.path.join("dir").join(format!("file-{i}.txt")),format!("row {i}")).unwrap()}
 let mut p=f.publisher();let mut total_batches=0;let mut comparisons=0;
 for epoch in [1,2]{
  let old=p.token();if epoch==2{std::fs::rename(f.root.file.path.join("dir\\file-0.txt"),f.root.file.path.join("dir\\renamed.txt")).unwrap();std::fs::remove_file(f.root.file.path.join("dir\\file-1.txt")).unwrap();std::fs::write(f.root.file.path.join("new.txt"),"new").unwrap();}
  let(entries,batches)=run_actual_scan(&f,&mut p,epoch,old.as_ref());total_batches+=batches;assert!(batches>=2);
  let mut expected_paths=HashSet::from([raw(&f.root.file.path.join("dir"))]);
  for i in 0..300 {if epoch==2&&i<2{continue}expected_paths.insert(raw(&f.root.file.path.join("dir").join(format!("file-{i}.txt"))));}
  if epoch==2 {expected_paths.insert(raw(&f.root.file.path.join("dir").join("renamed.txt")));expected_paths.insert(raw(&f.root.file.path.join("new.txt")));}
  let actual_paths:HashSet<_>=entries.iter().map(|e|raw(&e.file.path)).collect();assert_eq!(entries.len(),301);assert_eq!(actual_paths,expected_paths,"independent expected filesystem path set for epoch {epoch}");

  f.store.db.execute("DELETE FROM entry",[]).unwrap();f.store.db.execute("INSERT OR REPLACE INTO roots(path,entry,epoch,state) VALUES(?,?,?,'Complete')",params![raw(&f.root.file.path),serde_json::to_string(&f.root.file).unwrap(),epoch]).unwrap();
  let tx=f.store.db.unchecked_transaction().unwrap();for e in &entries{entry_ingest::entry(&tx,e,&f.root.file.path,epoch).unwrap()}tx.commit().unwrap();
  let token=p.token().unwrap();let mut request=f.request();
  loop {
   let features=search_features::SearchFeatures{show_hidden:true,include_executables:true,..Default::default()};
   let projection=query_projection::Projection::compile(&request.query,&fm_query::categories::Category::defaults().remove(0),request.sort,"dir DESC,",request.scope,&request.directory,&request.filter,&features).unwrap();
   f.store.db.execute("DELETE FROM results WHERE session=99092",[]).unwrap();f.store.db.execute(&projection.insert_sql(),rusqlite::params_from_iter(projection.bound_values(99092).unwrap())).unwrap();
   let actual=p.query(&token,&request,Limits::default()).unwrap();
   let expected_total:usize=f.store.db.query_row("SELECT count(*) FROM results WHERE session=99092",[],|r|r.get(0)).unwrap();
   let mut q=f.store.db.prepare("SELECT e.json FROM results r JOIN entry e ON r.id=e.id WHERE r.session=99092 ORDER BY r.ordinal LIMIT ? OFFSET ?").unwrap();
   let expected:Vec<Entry>=q.query_map(params![request.limit,request.offset],|r|r.get::<_,String>(0)).unwrap().map(|r|serde_json::from_str(&r.unwrap()).unwrap()).collect();
   assert_eq!(actual.total,expected_total);assert_eq!(actual.entries,expected);comparisons+=1;if request.offset+request.limit>=expected_total{break}request.offset+=request.limit;
  }
 }
 println!("R7_DURABLE_ACTUAL_SCAN generations=2 batches={total_batches} full_page_comparisons={comparisons} scanner=production_private_enumeration compact_writes=real expected_filesystem_paths=true rows_per_generation=301 no_USN=true guarded_disk_store=true incremental=false");
}
#[test]
fn publisher_cancelled_queued_complete_and_post_seal_cancel_preserve_old_snapshot(){
 let f=Fixture::new("r7-cancel-races");let mut p=f.publisher();let old=f.publish_one(&mut p,1,"old.txt");
 p.begin(2,Start::Automatic,Mode::Normal).unwrap();p.accept(f.batch(2,vec![f.entry("queued.txt",2,false)]));p.cancel().unwrap().cancel();
 assert_eq!(p.accept(f.end(2,LoadState::Complete,0)),Outcome::Deferred);assert_eq!(p.state(),&LoadState::Cancelled);assert_eq!(p.token(),Some(old.clone()));assert_eq!(p.accept(f.end(2,LoadState::Complete,0)),Outcome::Ignored);
 p.begin(3,Start::Automatic,Mode::Normal).unwrap();p.accept(f.batch(3,vec![f.entry("sealed.txt",3,false)]));let cancel=p.cancel().unwrap();
 let barrier=Arc::new(std::sync::Barrier::new(2));let other=barrier.clone();let thread=std::thread::spawn(move||{other.wait();cancel.cancel();other.wait();});
 p.before_publish=Some(Box::new(move||{barrier.wait();barrier.wait();}));
 assert_eq!(p.accept(f.end(3,LoadState::Complete,0)),Outcome::Deferred);thread.join().unwrap();assert_eq!(p.state(),&LoadState::Cancelled);assert_eq!(f.all(&mut p,&old)[0].name,"old.txt");
 p.begin(4,Start::Automatic,Mode::Normal).unwrap();assert_eq!(p.cancel_current(),Outcome::Deferred);assert_eq!(p.accept(f.end(4,LoadState::Complete,0)),Outcome::Ignored);assert_eq!(p.token(),Some(old));
}

#[test]
fn durable_restored_building_has_no_write_cap_and_requires_explicit_new_epoch(){
 let f=Fixture::new("r7-restored");let mut p=f.publisher();let old=f.publish_one(&mut p,1,"old.txt");
 p.begin(2,Start::Automatic,Mode::Normal).unwrap();p.accept(f.batch(2,vec![f.entry("unpublished.txt",2,false)]));
 // Same-owner reconstruction exercises state restoration only, NOT crash recovery.
 let store=p.into_store();let mut restored=Publisher::new(store,1,f.scope.clone(),f.root.clone(),f.store.exclusions.clone(),Budgets::default()).unwrap();
 assert!(restored.cancel().is_none());assert_eq!(restored.state(),&LoadState::Loading);
 assert_eq!(restored.accept(f.end(2,LoadState::Complete,0)),Outcome::Ignored);
 assert!(restored.begin(3,Start::Automatic,Mode::Normal).is_err());
 assert_eq!(f.all(&mut restored,&old)[0].name,"old.txt");
 restored.begin(3,Start::ExplicitRebuild,Mode::Normal).unwrap();assert_eq!(restored.accept(f.end(3,LoadState::Empty,0)),Outcome::Published);
}
#[test]
fn durable_rejects_incremental_and_provisional_inputs_without_replacing_publication(){
 let f=Fixture::new("r7-unsupported");let mut p=f.publisher();let old=f.publish_one(&mut p,1,"old.txt");
 assert!(p.begin(2,Start::Automatic,Mode::ProvisionalUntilNormalBaseline).is_err());
 p.begin(2,Start::Automatic,Mode::Normal).unwrap();
 assert_eq!(p.accept(Scan::Remove{root:f.root.file.path.clone(),epoch:2,paths:vec![]}),Outcome::Failed);
 assert_eq!(p.token(),Some(old.clone()));assert_eq!(f.all(&mut p,&old)[0].name,"old.txt");
 p.begin(3,Start::ExplicitRebuild,Mode::Normal).unwrap();
 assert_eq!(p.accept(Scan::Backend{root:f.root.file.path.clone(),epoch:3,mode:"MFT".into(),reason:String::new(),volume:String::new(),cursor:None}),Outcome::Failed);
 assert_eq!(p.token(),Some(old));
}

#[test]
fn durable_budget_hardlink_conflict_and_false_empty_latch_without_publication(){
 let f=Fixture::new("r7-admission");let mut p=f.publisher();let old=f.publish_one(&mut p,1,"old.txt");
 p.budgets.batch_rows=1;p.begin(2,Start::Automatic,Mode::Normal).unwrap();
 assert_eq!(p.accept(f.batch(2,vec![f.entry("a",2,false),f.entry("b",3,false)])),Outcome::Failed);
 assert_eq!(p.token(),Some(old.clone()));assert!(p.begin(3,Start::Automatic,Mode::Normal).is_err());
 p.budgets=Budgets::default();p.begin(3,Start::ExplicitRebuild,Mode::Normal).unwrap();
 let mut a=f.entry("a",77,false);a.details.verification=EntryVerification::HandleVerified;
 let mut b=f.entry("b",77,false);b.size+=1;
 assert_eq!(p.accept(f.batch(3,vec![a,b])),Outcome::Failed);assert_eq!(p.token(),Some(old.clone()));
 p.begin(4,Start::ExplicitRebuild,Mode::Normal).unwrap();p.accept(f.batch(4,vec![f.entry("not-empty",4,false)]));
 assert_eq!(p.accept(f.end(4,LoadState::Empty,0)),Outcome::Failed);assert_eq!(p.token(),Some(old.clone()));
 assert_eq!(f.all(&mut p,&old)[0].name,"old.txt");
 let store=p.into_store();let mut restored=Publisher::new(store,1,f.scope.clone(),f.root.clone(),f.store.exclusions.clone(),Budgets::default()).unwrap();
 assert!(matches!(restored.state(),LoadState::Failed(_)));assert!(restored.begin(5,Start::Automatic,Mode::Normal).is_err());
 assert_eq!(f.all(&mut restored,&old)[0].name,"old.txt");
}

#[test]
fn durable_query_rejects_foreign_logical_tokens_before_projection(){
 let a=Fixture::new("r7-token-scope-a");let b=Fixture::new("r7-token-scope-b");
 assert_eq!(a.root.file.id.volume,b.root.file.id.volume);
 let mut pa=a.publisher();let ta=a.publish_one(&mut pa,1,"a.txt");
 let store=pa.into_store();
 let mut pb=Publisher::new(store,2,b.scope.clone(),b.root.clone(),b.store.exclusions.clone(),Budgets::default()).unwrap();
 let tb=b.publish_one(&mut pb,1,"b.txt");assert_ne!(ta.logical_id,tb.logical_id);
 let mut foreign=b.request();foreign.directory=a.root.file.path.clone();
 let err=pb.query(&ta,&foreign,Limits::default()).err().expect("foreign token must fail");
 assert_eq!(err,"Foreign logical root token");assert_eq!(b.all(&mut pb,&tb)[0].name,"b.txt");
 let store=pb.into_store();
 let mut pa=Publisher::new(store,1,a.scope.clone(),a.root.clone(),a.store.exclusions.clone(),Budgets::default()).unwrap();
 let mut foreign=a.request();foreign.directory=b.root.file.path.clone();
 let err=pa.query(&tb,&foreign,Limits::default()).err().expect("reverse foreign token must fail");
 assert_eq!(err,"Foreign logical root token");assert_eq!(a.all(&mut pa,&ta)[0].name,"a.txt");
 // A caller cannot relabel the foreign token to evade exact current-pointer binding.
 let mut forged=tb;forged.logical_id=1;
 assert_eq!(pa.query(&forged,&foreign,Limits::default()).err().unwrap(),"Publication token is not current for this logical root");
}

#[test]
fn q1_guarded_publisher_benchmark_selective_and_all(){
 let f=Fixture::new("q1-guarded-perf");let mut p=f.publisher();p.begin(1,Start::ExplicitRebuild,Mode::Normal).unwrap();
 for batch in 0..32u64{let entries=(0..128u64).map(|i|{let n=batch*128+i;let mut e=f.entry(&format!("file-{n}-{}.txt",if n==3072{"中文唯一"}else{"ordinary"}),n+1,false);e.size=n*13;e}).collect();assert_eq!(p.accept(f.batch(1,entries)),Outcome::Staged);}
 assert_eq!(p.accept(f.end(1,LoadState::Complete,0)),Outcome::Published);let t=p.token().unwrap();
 for text in ["absent-unique-123","中文唯一",""]{
  let mut q=f.request();q.query.text=text.into();q.limit=50;
  let start=std::time::Instant::now();let old=p.query(&t,&q,Limits::default()).unwrap();let baseline=start.elapsed();
  let start=std::time::Instant::now();let actual=p.query_pushed(&t,&q).unwrap();let pushed=start.elapsed();assert_eq!(actual,old);
  println!("Q1_BENCH query={text:?} rows=4096 total={} returned={} old_ms={:.3} pushed_ms={:.3} order=baseline_then_candidate cache=warm_no_cold_claim",actual.total,actual.entries.len(),baseline.as_secs_f64()*1000.,pushed.as_secs_f64()*1000.);
 }
 let mut foreign=t.clone();foreign.logical_id+=1;assert!(p.query_pushed(&foreign,&f.request()).unwrap_err().contains("Foreign"));
}

#[test]
fn q1_guarded_deep_hidden_paths_match_vector_reference(){
 let f=Fixture::new("q1-deep-hidden");let mut p=f.publisher();p.begin(1,Start::ExplicitRebuild,Mode::Normal).unwrap();
 let mut entries=Vec::new();let mut path=String::new();let mut object=1;
 for depth in 0..12{if !path.is_empty(){path.push('\\')}path.push_str(&format!("level-{depth}-long-name"));let mut e=f.entry(&path,object,true);object+=1;if depth==5{e.details.attributes=Some(18)}entries.push(e);}
 let deepest=f.root.file.path.join(&path);
 for n in 0..256{entries.push(f.entry(&format!("{path}\\file-{n}-中文.txt"),object,false));object+=1;}
 for n in 0..64{let name=format!("hidden-{n}");let mut e=f.entry(&name,object,true);object+=1;e.details.attributes=Some(18);entries.push(e);entries.push(f.entry(&format!("{name}\\child.txt"),object,false));object+=1;}
 for chunk in entries.chunks(128){assert_eq!(p.accept(f.batch(1,chunk.to_vec())),Outcome::Staged)}
 assert_eq!(p.accept(f.end(1,LoadState::Complete,0)),Outcome::Published);let t=p.token().unwrap();
 for (scope,dir,show_hidden) in [(Scope::Subtree,f.root.file.path.clone(),true),(Scope::Subtree,f.root.file.path.clone(),false),(Scope::Subtree,deepest.clone(),false),(Scope::Directory,deepest,false)]{
  let mut q=f.request();q.scope=scope;q.directory=dir;q.show_hidden=show_hidden;q.limit=50;
  let start=std::time::Instant::now();let old=p.query(&t,&q,Limits::default()).unwrap();let baseline=start.elapsed();
  let start=std::time::Instant::now();let actual=p.query_pushed(&t,&q).unwrap();let pushed=start.elapsed();assert_eq!(actual,old);
  println!("Q1_DEEP rows={} depth=13 hidden_nodes=65 scope={scope:?} show_hidden={show_hidden} total={} old_ms={:.3} pushed_ms={:.3}",entries.len(),actual.total,baseline.as_secs_f64()*1000.,pushed.as_secs_f64()*1000.);
 }
}


#[test]
fn q2_publisher_real_parent_cancel_is_typed_and_uncancelled_query_still_works(){
 let f=Fixture::new("q2-publisher-cancel");let mut p=f.publisher();let t=f.publish_one(&mut p,1,"old.txt");
 let parent=Cancel::default();let child=parent.child();parent.cancel();
 let error=p.query_pushed_cancellable(&t,&f.request(),Arc::new(move||child.is_cancelled())).unwrap_err();assert!(matches!(error,PushedQueryFailure::Cancelled));assert!(!p.closed());
 assert_eq!(p.query_pushed(&t,&f.request()).unwrap().entries[0].name,"old.txt");
 let mut foreign=t.clone();foreign.logical_id+=1;
 assert!(matches!(p.query_pushed_cancellable(&foreign,&f.request(),Arc::new(||true)).unwrap_err(),PushedQueryFailure::Failure(_)),"foreign token must not be disguised as paused");
}

#[test]
fn r9_terminal_store_read_latches_publisher_and_revokes_stage_without_finishing_sql(){
 let f=Fixture::new("r9-terminal-read-publisher");let mut p=f.publisher();let old=f.publish_one(&mut p,1,"retained.txt");
 p.begin(2,Start::Automatic,Mode::Normal).unwrap();let stage_cancel=p.cancel().unwrap();
 // Instance-local terminal-state propagation seam. This is NOT a native I/O,
 // transaction Unknown, or process Gate fault; real VFS tests cover those.
 p.stop_store_for_read_test();assert!(p.store.stopped());assert!(!p.closed());
 let calls=Arc::new(std::sync::atomic::AtomicU64::new(0));let seen=calls.clone();
 let error=p.query_pushed_cancellable(&old,&f.request(),Arc::new(move||{seen.fetch_add(1,Ordering::Relaxed);false})).unwrap_err();
 let PushedQueryFailure::Failure(first)=error else{panic!("terminal store must not become Cancelled")};
 assert!(p.closed());assert_eq!(p.state(),&LoadState::Failed(first.clone()));
 assert!(stage_cancel.is_cancelled());assert!(p.cancel().is_none());assert_eq!(p.token(),Some(old.clone()));
 let before=calls.load(Ordering::Relaxed);let seen=calls.clone();
 let again=p.query_pushed_cancellable(&old,&f.request(),Arc::new(move||{seen.fetch_add(1,Ordering::Relaxed);false})).unwrap_err();
 assert!(matches!(again,PushedQueryFailure::Failure(ref text) if text==&first));
 assert_eq!(calls.load(Ordering::Relaxed),before,"closed publisher refuses before query callbacks/SQL");
 assert_eq!(p.cancel_current(),Outcome::Ignored);
 assert_eq!(p.accept(f.end(2,LoadState::Complete,0)),Outcome::Ignored);
 assert!(p.begin(3,Start::ExplicitRebuild,Mode::Normal).is_err());
 assert_eq!(p.state(),&LoadState::Failed(first));
 drop(p);
 let other=Fixture::new("r9-terminal-read-independent");let mut live=other.publisher();
 let token=other.publish_one(&mut live,1,"independent.txt");
 assert_eq!(live.query_pushed(&token,&other.request()).unwrap().total,1,"local seam must not reset or quarantine global Gate");
 println!("R9_TERMINAL_READ_PUBLISHER seam=instance_terminal_latch native_IO=false stage_revoked=true further_query_refused=true no_finish_after_stop=true");
}

// Real guarded persistent writes; synthetic scanner entries, not 100001 physical files.
#[test]
#[ignore = "large guarded disk replay; requires FM_S3_LARGE_GENERATION=1 and owned test root"]
fn default_generation_budget_publishes_more_than_100k_rows_and_64mib_observations(){
 assert_eq!(std::env::var("FM_S3_LARGE_GENERATION").as_deref(),Ok("1"));
 let deadline=std::time::Instant::now()+Duration::from_secs(600);
 let f=Fixture::new("s3-unbounded-generation");
 let parent=f.root.file.path.parent().unwrap();
 use crate::capacity_space::Sampler;
 let mut sampler=crate::capacity_space::windows::WindowsSampler;
 let binding=sampler.bind(parent).unwrap();
 assert!(sampler.available(&binding.volume).unwrap()>=1024*1024*1024,"large replay requires at least 1 GiB available before admission; VFS floor remains active");
 let disk_limits=DiskLimits{capacity:crate::capacity_runtime::compact::Capacity::Automatic,max_batch_bytes:1024*1024};
 assert_eq!(disk_limits.capacity,crate::capacity_runtime::compact::Capacity::Automatic);
 let owned=OwnedStore::create(parent,OsStr::new("s3-unbounded-generation-durable"),disk_limits).unwrap();
 let mut p=Publisher::new(owned,1,f.scope.clone(),f.root.clone(),f.store.exclusions.clone(),Budgets::default()).unwrap();
 assert_eq!(p.budgets.generation_rows,None);assert_eq!(p.budgets.generation_bytes,None);
 p.begin(1,Start::ExplicitRebuild,Mode::Normal).unwrap();
 const COUNT:usize=100_001;
 let suffix="x".repeat(220);
 let name=|i:usize|format!("file-{i:06}-{suffix}.txt");
 let mut observation_bytes=0usize;
 for first in (0..COUNT).step_by(128){
  assert!(std::time::Instant::now()<deadline,"large replay cooperative deadline exceeded");
  let entries:Vec<_>=(first..(first+128).min(COUNT)).map(|i|f.entry(&name(i),i as u64+1,false)).collect();
  for e in &entries{observation_bytes=observation_bytes.checked_add(raw(&e.file.path).len()).unwrap().checked_add(e.name.len()).unwrap().checked_add(std::mem::size_of::<Entry>()).unwrap();}
  let outcome=p.accept(f.batch(1,entries));assert_eq!(outcome,Outcome::Staged,"batch_first={first} state={:?}",p.state());
 }
 assert!(observation_bytes>64*1024*1024);
 assert_eq!(p.stage.as_ref().unwrap().rows,COUNT);assert_eq!(p.stage.as_ref().unwrap().bytes,observation_bytes);
 assert_eq!(p.accept(f.end(1,LoadState::Complete,0)),Outcome::Published);
 assert_eq!(p.state(),&LoadState::Complete);
 assert!(std::time::Instant::now()<deadline);
 assert!(p.disk_footprint().unwrap()<=512*1024*1024);
 let token=p.token().unwrap();let mut request=f.request();request.offset=COUNT-1;request.limit=1;
 let last=p.query_pushed(&token,&request).unwrap();assert_eq!(last.total,COUNT);assert_eq!(last.entries,vec![f.entry(&name(COUNT-1),COUNT as u64,false)]);
 assert!(std::time::Instant::now()<deadline);
 request.offset=COUNT;assert!(p.query_pushed(&token,&request).unwrap().entries.is_empty());
 assert!(std::time::Instant::now()<deadline);
 println!("S3_GENERATION rows={COUNT} logical_observation_bytes={observation_bytes} guarded_persistent=true synthetic_entries=true native_files=false");
}
#[test]
fn explicit_generation_limits_and_counter_overflow_preserve_old_complete(){
 let f=Fixture::new("s3-explicit-generation");let mut p=f.publisher();let old=f.publish_one(&mut p,1,"old.txt");
 for epoch in 2..=5 {
  p.budgets.generation_rows=None;p.budgets.generation_bytes=None;
  p.begin(epoch,Start::ExplicitRebuild,Mode::Normal).unwrap();
  match epoch {
   2=>p.budgets.generation_rows=Some(1),
   3=>p.budgets.generation_bytes=Some(1),
   4=>p.stage.as_mut().unwrap().rows=usize::MAX,
   5=>p.stage.as_mut().unwrap().bytes=usize::MAX,
   _=>unreachable!(),
  }
  assert_eq!(p.accept(f.batch(epoch,vec![f.entry("new-a",10,false),f.entry("new-b",11,false)])),Outcome::Failed);
  assert!(!p.closed());assert_eq!(p.token(),Some(old.clone()));assert_eq!(f.all(&mut p,&old)[0].name,"old.txt");
  assert!(p.begin(epoch+1,Start::Automatic,Mode::Normal).is_err());
 }
}
#[test]
fn explicit_zero_generation_limits_are_rejected_at_construction(){
 for which in 0..2 {
  let f=Fixture::new(&format!("s3-zero-generation-{which}"));let mut budgets=Budgets::default();
  if which==0{budgets.generation_rows=Some(0)}else{budgets.generation_bytes=Some(0)}
  let owned=OwnedStore::create(f.root.file.path.parent().unwrap(),OsStr::new(&format!("s3-zero-generation-{which}-durable")),DiskLimits{capacity:crate::capacity_runtime::compact::Capacity::Automatic,max_batch_bytes:1024*1024}).unwrap();
  assert!(Publisher::new(owned,1,f.scope.clone(),f.root.clone(),f.store.exclusions.clone(),budgets).is_err());
 }
}

#[test]
fn disk_publisher_default_keeps_no_configured_generation_total_ceiling(){
 let f=Fixture::new("s3-disk-default-budget");let p=f.publisher();assert_eq!(p.budgets.generation_rows,None);assert_eq!(p.budgets.generation_bytes,None);assert_eq!(p.budgets.batch_rows,Budgets::default().batch_rows);assert_eq!(p.budgets.batch_bytes,Budgets::default().batch_bytes);
}

#[cfg(feature="experimental-compact-shadow")]
#[path="compact_generation_shadow_tests.rs"] mod generation_shadow_tests;

#[cfg(feature="experimental-compact-hot-display")]
#[path="compact_generation_grant_tests.rs"] mod generation_grant_tests;

#[cfg(feature="experimental-compact-hot-display")]
#[path="compact_generation_grant_b_tests.rs"] mod grant_b;
