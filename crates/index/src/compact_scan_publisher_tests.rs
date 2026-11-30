use std::collections::HashSet;
use super::*;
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
 fn publisher(&self)->Publisher{Publisher::new(self.scope.clone(),self.root.clone(),self.store.exclusions.clone(),Budgets::default()).unwrap()}
 fn entry(&self,name:&str,object:u64,dir:bool)->Entry{
  Entry{file:LocatedFile{id:FileId{volume:self.root.file.id.volume,object:self.root.file.id.object^object^0x7f00000000000000},path:self.root.file.path.join(name)},name:Path::new(name).file_name().unwrap().to_string_lossy().into(),is_dir:dir,is_link:false,size:if dir{0}else{17},modified_ms:1700000000000,details:EntryDetails{verification:EntryVerification::DirectorySnapshot,created_ms:Some(0),accessed_ms:None,attributes:Some(if dir{16}else{32})}}
 }
 fn batch(&self,epoch:i64,entries:Vec<Entry>)->Scan{Scan::Batch{root:self.root.file.path.clone(),epoch,entries}}
 fn end(&self,epoch:i64,state:LoadState,issues:usize)->Scan{Scan::End{root:self.root.file.path.clone(),epoch,state,issues}}
 fn request(&self)->QueryRequest{QueryRequest{smart:None,calendar:None,query:SearchQuery::default(),scope:Scope::Subtree,directory:self.root.file.path.clone(),filter:String::new(),sort:SearchSort::default(),grouping:EntryGrouping::FoldersFirst,show_hidden:true,hidden:vec![],include_executables:true,offset:0,limit:200}}
 fn all(&self,p:&mut Publisher,t:&Token)->Vec<Entry>{
  let mut q=self.request();let mut rows=Vec::new();loop {let page=p.query(t,&q,Limits::default()).unwrap();let total=page.total;rows.extend(page.entries);if rows.len()>=total{break}q.offset+=q.limit;}rows
 }
 fn publish_one(&self,p:&mut Publisher,epoch:i64,name:&str)->Token{
  p.begin(epoch,Start::ExplicitRebuild,Mode::Normal).unwrap();assert_eq!(p.accept(self.batch(epoch,vec![self.entry(name,epoch as u64,false)])),Outcome::Staged);
  assert_eq!(p.accept(self.end(epoch,LoadState::Complete,0)),Outcome::Published);p.token().unwrap()
 }
}
#[test]
fn publisher_keeps_old_snapshot_until_atomic_terminal_and_rejects_old_page_token(){
 let f=Fixture::new("r5-publish");let mut p=f.publisher();let old=f.publish_one(&mut p,1,"old.txt");
 p.begin(2,Start::Automatic,Mode::Normal).unwrap();assert_eq!(p.accept(f.batch(2,vec![f.entry("new.txt",2,false)])),Outcome::Staged);
 assert_eq!(f.all(&mut p,&old)[0].name,"old.txt");assert_eq!(p.state(),&LoadState::Loading);
 assert_eq!(p.accept(f.end(2,LoadState::Complete,0)),Outcome::Published);let next=p.token().unwrap();assert_ne!(old,next);
 assert!(p.query(&old,&f.request(),Limits::default()).is_err());assert_eq!(f.all(&mut p,&next)[0].name,"new.txt");
 assert_eq!(p.accept(f.end(2,LoadState::Failed("late".into()),1)),Outcome::Ignored);assert_eq!(p.state(),&LoadState::Complete);
}
#[test]
fn publisher_failure_latches_and_old_epochs_cannot_change_active_generation(){
 let f=Fixture::new("r5-latch");let mut p=f.publisher();let old=f.publish_one(&mut p,1,"old.txt");p.begin(2,Start::Automatic,Mode::Normal).unwrap();let cancel=p.cancel().unwrap();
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
 let f=Fixture::new("r5-incomplete");let mut p=f.publisher();let old=f.publish_one(&mut p,1,"old.txt");
 for (epoch,state,issues) in [(2,LoadState::Partial("unreadable".into()),1),(3,LoadState::Cancelled,0),(4,LoadState::Complete,1)]{
  p.begin(epoch,Start::Automatic,Mode::Normal).unwrap();p.accept(f.batch(epoch,vec![f.entry("incomplete.txt",epoch as u64,false)]));assert_eq!(p.accept(f.end(epoch,state,issues)),Outcome::Deferred);assert_eq!(p.token(),Some(old.clone()));assert_eq!(f.all(&mut p,&old)[0].name,"old.txt");
 }
 p.begin(5,Start::Automatic,Mode::Normal).unwrap();assert_eq!(p.accept(f.end(5,LoadState::Failed("first failure".into()),1)),Outcome::Failed);
 assert_eq!(p.accept(f.end(5,LoadState::Failed("later cleanup".into()),1)),Outcome::Ignored);assert_eq!(p.state(),&LoadState::Failed("first failure".into()));
}
#[test]
fn publisher_normal_baseline_discards_provisional_data_once(){
 let f=Fixture::new("r5-baseline");let mut p=f.publisher();p.begin(1,Start::ExplicitRebuild,Mode::ProvisionalUntilNormalBaseline).unwrap();
 p.accept(f.batch(1,vec![f.entry("provisional.txt",1,false)]));assert_eq!(p.accept(f.end(1,LoadState::Complete,0)),Outcome::Failed);assert!(p.token().is_none());
 p.begin(2,Start::ExplicitRebuild,Mode::ProvisionalUntilNormalBaseline).unwrap();p.accept(f.batch(2,vec![f.entry("provisional.txt",1,false)]));
 assert_eq!(p.accept(Scan::NormalBaseline{root:f.root.file.path.clone(),epoch:2}),Outcome::Staged);p.accept(f.batch(2,vec![f.entry("normal.txt",2,false)]));
 assert_eq!(p.accept(Scan::NormalBaseline{root:f.root.file.path.clone(),epoch:2}),Outcome::Ignored);assert_eq!(p.accept(f.end(2,LoadState::Complete,0)),Outcome::Published);let t=p.token().unwrap();assert_eq!(f.all(&mut p,&t).iter().map(|e|e.name.as_str()).collect::<Vec<_>>(),vec!["normal.txt"]);
 p.begin(3,Start::Automatic,Mode::Normal).unwrap();p.accept(f.batch(3,vec![f.entry("kept-normal.txt",3,false)]));assert_eq!(p.accept(Scan::NormalBaseline{root:f.root.file.path.clone(),epoch:3}),Outcome::Ignored);assert_eq!(p.token(),Some(t.clone()));assert_eq!(p.accept(f.end(3,LoadState::Complete,0)),Outcome::Published);let t=p.token().unwrap();assert_eq!(f.all(&mut p,&t)[0].name,"kept-normal.txt");
}
#[test]
fn publisher_staging_remove_hardlinks_and_rejected_batch_preserve_provenance(){
 let f=Fixture::new("r5-links");let mut p=f.publisher();p.begin(1,Start::ExplicitRebuild,Mode::Normal).unwrap();let mut a=f.entry("a.txt",77,false);a.details.verification=EntryVerification::HandleVerified;let mut b=f.entry("b.txt",77,false);b.details.verification=EntryVerification::Failed("location B".into());
 assert_eq!(p.accept(f.batch(1,vec![f.entry("dir\\child.txt",3,false),f.entry("dir",2,true),a.clone(),b.clone()])),Outcome::Staged);
 assert_eq!(p.accept(f.batch(1,vec![a.clone(),b.clone()])),Outcome::Staged);
 assert_eq!(p.accept(Scan::Remove{root:f.root.file.path.clone(),epoch:1,paths:vec![f.root.file.path.join("dir")]}),Outcome::Staged);assert_eq!(p.accept(f.end(1,LoadState::Complete,0)),Outcome::Published);
 let old=p.token().unwrap();let rows=f.all(&mut p,&old);assert_eq!(rows,vec![a.clone(),b.clone()]);
 p.begin(2,Start::Automatic,Mode::Normal).unwrap();p.accept(f.batch(2,vec![a]));b.size+=1;assert_eq!(p.accept(f.batch(2,vec![b])),Outcome::Failed);assert_eq!(f.all(&mut p,&old),rows);
}
#[test]
fn publisher_budgets_and_unknown_write_stop_without_false_publication(){
 let f=Fixture::new("r5-budget");let mut p=f.publisher();let old=f.publish_one(&mut p,1,"old.txt");p.budgets.batch_rows=1;p.begin(2,Start::Automatic,Mode::Normal).unwrap();
 assert_eq!(p.accept(f.batch(2,vec![f.entry("a",2,false),f.entry("b",3,false)])),Outcome::Failed);assert_eq!(p.token(),Some(old.clone()));p.begin(3,Start::ExplicitRebuild,Mode::Normal).unwrap();p.budgets.generation_rows=Some(1);
 assert_eq!(p.accept(f.batch(3,vec![f.entry("a",2,false)])),Outcome::Staged);assert_eq!(p.accept(f.batch(3,vec![f.entry("b",3,false)])),Outcome::Failed);
 p.begin(4,Start::ExplicitRebuild,Mode::Normal).unwrap();assert_eq!(p.inject_unknown_write_for_test(),Outcome::Failed);assert!(p.closed());assert!(p.begin(5,Start::ExplicitRebuild,Mode::Normal).is_err());assert_eq!(p.accept(f.end(4,LoadState::Complete,0)),Outcome::Ignored);assert_eq!(f.all(&mut p,&old)[0].name,"old.txt");
}
#[test]
fn publisher_rejects_wrong_root_raw_path_missing_parent_and_false_empty(){
 let f=Fixture::new("r5-boundaries");let mut p=f.publisher();p.begin(1,Start::ExplicitRebuild,Mode::Normal).unwrap();let wrong=Scan::Batch{root:f.root.file.path.join("elsewhere"),epoch:1,entries:vec![]};assert_eq!(p.accept(wrong),Outcome::Ignored);
 assert_eq!(p.accept(f.batch(1,vec![f.entry("missing\\child",3,false)])),Outcome::Failed);p.begin(2,Start::ExplicitRebuild,Mode::Normal).unwrap();assert_eq!(p.accept(f.batch(2,vec![f.entry("sub/alias",4,false)])),Outcome::Failed);
 p.begin(3,Start::ExplicitRebuild,Mode::Normal).unwrap();p.accept(f.batch(3,vec![f.entry("not-empty",5,false)]));assert_eq!(p.accept(f.end(3,LoadState::Empty,0)),Outcome::Failed);assert!(p.token().is_none());
}
fn run_actual_scan(f:&Fixture,p:&mut Publisher,epoch:i64,old:Option<&Token>)->(Vec<Entry>,usize){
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
 let f=Fixture::new("r5-real-scan");std::fs::create_dir_all(f.root.file.path.join("dir")).unwrap();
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
 println!("R5_ACTUAL_SCAN generations=2 batches={total_batches} full_page_comparisons={comparisons} scanner=production_private_enumeration compact_writes=real expected_filesystem_paths=true rows_per_generation=301 no_USN=true no_disk_cache=true incremental=false");
}
#[test]
fn publisher_cancelled_queued_complete_and_post_seal_cancel_preserve_old_snapshot(){
 let f=Fixture::new("r5-cancel-races");let mut p=f.publisher();let old=f.publish_one(&mut p,1,"old.txt");
 p.begin(2,Start::Automatic,Mode::Normal).unwrap();p.accept(f.batch(2,vec![f.entry("queued.txt",2,false)]));p.cancel().unwrap().cancel();
 assert_eq!(p.accept(f.end(2,LoadState::Complete,0)),Outcome::Deferred);assert_eq!(p.state(),&LoadState::Cancelled);assert_eq!(p.token(),Some(old.clone()));assert_eq!(p.accept(f.end(2,LoadState::Complete,0)),Outcome::Ignored);
 p.begin(3,Start::Automatic,Mode::Normal).unwrap();p.accept(f.batch(3,vec![f.entry("sealed.txt",3,false)]));let cancel=p.cancel().unwrap();
 let barrier=Arc::new(std::sync::Barrier::new(2));let other=barrier.clone();let thread=std::thread::spawn(move||{other.wait();cancel.cancel();other.wait();});
 p.before_publish=Some(Box::new(move||{barrier.wait();barrier.wait();}));
 assert_eq!(p.accept(f.end(3,LoadState::Complete,0)),Outcome::Deferred);thread.join().unwrap();assert_eq!(p.state(),&LoadState::Cancelled);assert_eq!(f.all(&mut p,&old)[0].name,"old.txt");
 p.begin(4,Start::Automatic,Mode::Normal).unwrap();assert_eq!(p.cancel_current(),Outcome::Deferred);assert_eq!(p.accept(f.end(4,LoadState::Complete,0)),Outcome::Ignored);assert_eq!(p.token(),Some(old));
}

#[test]
fn memory_prototype_default_is_bounded_without_changing_explicit_generation_limits(){
 let f=Fixture::new("s3-memory-bounds");let mut p=f.publisher();assert_eq!(p.budgets.generation_rows,Some(100_000));assert_eq!(p.budgets.generation_bytes,Some(64*1024*1024));
 p.begin(1,Start::ExplicitRebuild,Mode::Normal).unwrap();p.stage.as_mut().unwrap().rows=100_000;
 assert_eq!(p.accept(f.batch(1,vec![f.entry("over",1,false)])),Outcome::Failed);assert!(p.token().is_none());
 let budgets=Budgets{generation_rows:Some(2),generation_bytes:Some(4096),..Budgets::default()};
 let p=Publisher::new(f.scope.clone(),f.root.clone(),f.store.exclusions.clone(),budgets).unwrap();assert_eq!(p.budgets.generation_rows,Some(2));assert_eq!(p.budgets.generation_bytes,Some(4096));assert_eq!(p.budgets.batch_rows,budgets.batch_rows);assert_eq!(p.budgets.batch_bytes,budgets.batch_bytes);
 assert_eq!(Budgets::default().generation_rows,None);assert_eq!(Budgets::default().generation_bytes,None);
}
