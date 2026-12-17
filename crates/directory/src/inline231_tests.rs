//! Actual native buffer/file fallback and exact Catalog transaction comparisons.
use super::*;use crate::{stage_pool::Pool,io_pool::JobMeta};
pub(super)fn fixture()->(tests::Sample,Catalog,RowId,Pool){let s=tests::Sample::new();let root=s.root();let mut c=s.catalog();let id=c.open_panel(231,&root).unwrap();let pool=Pool::new(s.0.clone(),());(s,c,id,pool)}
pub(super)fn stage(s:&tests::Sample,c:&Catalog,id:RowId,pool:&Pool,job:u64)->ScanStage{let entry=c.entry(id).unwrap();let mut loan=pool.take().unwrap();loan.bind(JobMeta{id:job,ticket:Ticket{session:231,lane:Lane::Directory,generation:1},work:Some((id,-1))},&entry);prepare_scan_pooled(entry,s.0.join(format!("unused-{job}.sqlite")),&Cancel::default(),true,Some(loan)).unwrap()}
fn rows(c:&Catalog,sql:&str)->Vec<Vec<rusqlite::types::Value>>{let mut q=c.db.prepare(sql).unwrap();let n=q.column_count();q.query_map([],|r|(0..n).map(|i|r.get(i)).collect()).unwrap().map(|r|r.unwrap()).collect()}
fn detached(c:&Catalog){assert!(c.db.is_autocommit());assert!(!rows(c,"PRAGMA database_list").iter().any(|r|r.get(1)==Some(&rusqlite::types::Value::Text("incoming".into()))));assert!(rows(c,"SELECT * FROM stage").is_empty());}
#[test]
fn inline_pristine_first_import_and_frontier_match_reconciliation() {
 let _mode=inline_scan231::test_mode(true);
 for count in [0,1,64,2700] {
  let(s,mut a,ar,pool)=fixture();
  let root=s.0.join("root");
  for i in 0..count {fs::write(root.join(format!("file{i}.txt")),b"owned").unwrap();}
  let mut b=Catalog::open(&s.0.join("reference-pristine.sqlite")).unwrap();
  let br=b.open_panel(231,&root).unwrap();
  for (c,id) in [(&mut a,ar),(&mut b,br)] {c.enqueue_expansion(231,id,Expansion::All).unwrap();}
  let x=stage(&s,&a,ar,&pool,1);let y=stage(&s,&b,br,&pool,2);
  assert!(x.inline.is_some()&&y.inline.is_some());
  let hits=pristine229::hits();
  let (actual,af)=a.apply_scan_and_frontier(ar,x,&Cancel::default(),true,231,-1);
  assert_eq!(pristine229::hits(),hits+1);
  let (expected,bf)={let _reference=pristine229::reference();b.apply_scan_and_frontier(br,y,&Cancel::default(),true,231,-1)};
  assert_eq!(actual.unwrap(),expected.unwrap());assert_eq!(af,bf);
  for sql in ["SELECT * FROM node ORDER BY id","SELECT * FROM issue ORDER BY parent,name","SELECT * FROM work ORDER BY panel,node","SELECT * FROM expanded ORDER BY panel,node","SELECT * FROM navigation_refresh ORDER BY node","SELECT * FROM navigation_cached_fields ORDER BY node"] {assert_eq!(rows(&a,sql),rows(&b,sql),"{sql}");}
  assert_eq!(a.project(231,&ViewOptions::default(),None,0).unwrap(),b.project(231,&ViewOptions::default(),None,0).unwrap());
  detached(&a);detached(&b);
 }
}
#[test]fn bounded_native_fields_and_refresh_match_original_file_pipeline(){
 let _mode=inline_scan231::test_mode(true);let s=tests::Sample::new();let root=s.root();for name in ["a2.txt","a10.txt","中文.json","long.extension231"]{fs::write(root.join(name),name.as_bytes()).unwrap();}fs::create_dir(root.join("folder")).unwrap();let mut a=s.catalog();let ar=a.open_panel(231,&root).unwrap();let pool=Pool::new(s.0.clone(),());let mut b=Catalog::open(&s.0.join("reference.sqlite")).unwrap();let br=b.open_panel(231,&root).unwrap();
 for generation in 1..=2{let inline=stage(&s,&a,ar,&pool,generation);assert!(inline.inline.is_some());let reference=prepare_scan_for_view(b.entry(br).unwrap(),s.0.join(format!("file-{generation}.sqlite")),&Cancel::default(),true).unwrap();assert!(reference.inline.is_none());assert_eq!(a.apply_scan_publication(ar,inline,&Cancel::default(),true).unwrap(),b.apply_scan_publication(br,reference,&Cancel::default(),true).unwrap());for sql in ["SELECT * FROM node ORDER BY id","SELECT * FROM issue ORDER BY parent,name","SELECT * FROM stale_access ORDER BY node","SELECT * FROM selection ORDER BY panel,node"]{assert_eq!(rows(&a,sql),rows(&b,sql),"{sql}");}assert_eq!(a.project(231,&ViewOptions::default(),None,0).unwrap(),b.project(231,&ViewOptions::default(),None,0).unwrap());assert_eq!(rows(&a,"SELECT * FROM visible ORDER BY seq"),rows(&b,"SELECT * FROM visible ORDER BY seq"));detached(&a);detached(&b);if generation==1{let selected=a.db.query_row("SELECT id FROM node WHERE name='a2.txt'",[],|r|r.get::<_,i64>(0)).unwrap();for c in [&a,&b]{c.db.execute("INSERT INTO selection VALUES(231,?)",[selected]).unwrap();}fs::rename(root.join("a2.txt"),root.join("renamed.txt")).unwrap();fs::write(root.join("added.txt"),b"added").unwrap();}}
}
#[test]
fn medium_snapshot_stays_inline_and_oversize_scan_spills_without_loss() {
    let _mode = inline_scan231::test_mode(true);
    for (count, inline) in [(65, true), (2700, true), (inline_scan231::ROW_LIMIT + 1, false)] {
        let s = tests::Sample::new();
        let directory = s.root().join("archive-".repeat(10));
        fs::create_dir(&directory).unwrap();
        let mut catalog = s.catalog();
        let root = catalog.open_panel(231, &directory).unwrap();
        let pool = Pool::new(s.0.clone(), ());
        for index in 0..count {
            fs::write(directory.join(format!("记录{index}.txt")), b"owned").unwrap();
        }
        let scanned = stage(&s, &catalog, root, &pool, 1);
        assert_eq!(scanned.inline.is_some(), inline);
        #[cfg(windows)]
        {
            let stream = scanned.file.with_extension("native");
            assert_eq!(scanned.packed.is_some(), !inline);
            assert_eq!(stream.exists(), !inline);
            if let Some(payload) = &scanned.packed {
                assert_eq!(payload.rows.count, count);
            }
        }
        #[cfg(not(windows))]
        assert_eq!(scanned.file.exists(), !inline);
        if let Some(payload) = &scanned.inline {
            assert_eq!(payload.rows.len(), count);
        }
        catalog.apply_scan_publication(root, scanned, &Cancel::default(), true).unwrap();
        assert_eq!(rows(&catalog, "SELECT id FROM node WHERE parent IS NOT NULL").len(), count);
        detached(&catalog);
        assert_eq!(pool.counts(), (1, 1, 0));
    }
}
#[test]
fn byte_limit_errors_and_non_native_entries_spill_or_fail_explicitly() {
    let _mode = inline_scan231::test_mode(true);
    let (_sample, catalog, id, _) = fixture();
    let mut oversized = catalog.entry(id).unwrap();
    oversized.details.verification = EntryVerification::DirectorySnapshot;
    oversized.file.path = PathBuf::from("x".repeat(inline_scan231::BYTE_LIMIT + 1));
    let mut rows = Some(oversized);
    assert!(matches!(
        inline_scan231::collect(|| Ok(rows.take()), &Cancel::default(), 0).unwrap(),
        inline_scan231::Collected::Spill(_)
    ));

    let mut exact = Some(catalog.entry(id).unwrap());
    let mut next = || exact.take().map(Some).ok_or_else(|| "controlled native iterator failure".into());
    assert!(matches!(
        inline_scan231::collect(&mut next, &Cancel::default(), 0).unwrap(),
        inline_scan231::Collected::Spill(_)
    ));

    let mut native = catalog.entry(id).unwrap();
    native.details.verification = EntryVerification::DirectorySnapshot;
    let mut rows = Some(native);
    let result = inline_scan231::collect(
        || rows.take().map(Some).ok_or_else(|| "controlled native iterator failure".into()),
        &Cancel::default(),
        0,
    );
    assert_eq!(result.err().as_deref(), Some("controlled native iterator failure"));
}
#[test]fn ready_capacity_remains_four_and_mismatched_proofs_quarantine(){let _mode=inline_scan231::test_mode(true);let(s,c,id,pool)=fixture();fs::write(s.0.join("root").join("file"),b"owned").unwrap();let mut list=(1..=4).map(|job|stage(&s,&c,id,&pool,job)).collect::<Vec<_>>();assert_eq!(pool.counts(),(4,0,0));assert!(!pool.available());assert!(pool.take().is_err());let mut a=list.pop().unwrap();let mut b=list.pop().unwrap();std::mem::swap(&mut a.inline,&mut b.inline);for mut st in [a,b]{let p=st.inline.as_ref().unwrap();assert!(st._pool.as_mut().unwrap().begin_inline_read(&st.entry,&p.proof).is_err());}assert_eq!(pool.counts(),(4,0,2));drop(list);assert_eq!(pool.counts(),(4,2,2));}
#[test]fn native_memory_does_not_accept_file_admission_or_fake_detach(){let _mode=inline_scan231::test_mode(true);let(s,c,id,pool)=fixture();let mut st=stage(&s,&c,id,&pool,1);assert!(st._pool.as_mut().unwrap().begin_read(&st.entry).is_err());drop(st);assert_eq!(pool.counts(),(1,0,1));let mut st=stage(&s,&c,id,&pool,2);let payload=st.inline.as_ref().unwrap();st._pool.as_mut().unwrap().begin_inline_read(&st.entry,&payload.proof).unwrap();st._pool.as_mut().unwrap().finish_read(true,true);drop(st);assert_eq!(pool.counts(),(2,0,2));}
#[test]fn producer_cancel_before_ready_preserves_pool_capacity(){use crate::commit_test_gate::{self,Point};use std::time::Duration;let _mode=inline_scan231::test_mode(true);let(s,c,id,pool)=fixture();let entry=c.entry(id).unwrap();let mut loan=pool.take().unwrap();loan.bind(JobMeta{id:1,ticket:Ticket{session:231,lane:Lane::Directory,generation:1},work:Some((id,-1))},&entry);let token=Cancel::default();let cancel=token.clone();let(rx,mut release)=commit_test_gate::install(&entry.file.path,Point::ProducerBeforeCommit);let file=s.0.join("unused.sqlite");let task=std::thread::spawn(move||prepare_scan_pooled(entry,file,&cancel,true,Some(loan)));let hit=rx.recv_timeout(Duration::from_secs(5)).unwrap();assert!(!hit.in_transaction);token.cancel();release.release();assert!(task.join().unwrap().is_err());assert_eq!(pool.counts(),(1,1,0));}
#[test]fn consumer_cancel_boundaries_are_atomic_and_no_inline_file_is_attached(){use crate::commit_test_gate::{self,Point};use std::time::Duration;let _mode=inline_scan231::test_mode(true);for point in [Point::BeforeApply,Point::BeforeCommit,Point::AfterCommit]{let(s,mut c,id,pool)=fixture();fs::create_dir(s.0.join("root").join("branch")).unwrap();fs::write(s.0.join("root").join("file"),b"owned").unwrap();c.enqueue_expansion(231,id,Expansion::All).unwrap();let st=stage(&s,&c,id,&pool,1);let token=Cancel::default();let cancel=token.clone();let(rx,mut release)=commit_test_gate::install(&st.entry.file.path,point);let task=std::thread::spawn(move||{let(r,f)=c.apply_scan_and_frontier(id,st,&cancel,true,231,-1);(c,r,f)});let hit=rx.recv_timeout(Duration::from_secs(5)).unwrap();assert_eq!(hit.in_transaction,point==Point::BeforeCommit);token.cancel();release.release();let(c,r,f)=task.join().unwrap();if point==Point::AfterCommit{assert!(matches!(r.unwrap(),ScanPublication::Applied(true)));assert_eq!(f,FrontierPublication::Committed);assert_eq!(rows(&c,"SELECT id FROM node WHERE parent IS NOT NULL").len(),2);}else{assert_eq!(r.unwrap(),ScanPublication::Cancelled);assert_ne!(f,FrontierPublication::Committed);assert!(rows(&c,"SELECT id FROM node WHERE parent IS NOT NULL").is_empty());}detached(&c);assert_eq!(pool.counts(),(1,1,0));}}
#[test]fn real_commit_failure_retains_intent_and_future_inline_read_recovers(){let _mode=inline_scan231::test_mode(true);let(s,mut c,id,pool)=fixture();fs::write(s.0.join("root").join("file"),b"owned").unwrap();c.enqueue_expansion(231,id,Expansion::All).unwrap();c.db.execute_batch("PRAGMA foreign_keys=ON;CREATE TABLE deferred231(value INTEGER REFERENCES node(id)DEFERRABLE INITIALLY DEFERRED);CREATE TEMP TRIGGER fail231 AFTER DELETE ON work BEGIN INSERT INTO deferred231 VALUES(-98765);END;").unwrap();let st=stage(&s,&c,id,&pool,1);let(r,f)=c.apply_scan_and_frontier(id,st,&Cancel::default(),true,231,-1);assert!(r.err().unwrap().contains("FOREIGN KEY"));assert_eq!(f,FrontierPublication::AtomicPending);assert!(rows(&c,"SELECT id FROM node WHERE parent IS NOT NULL").is_empty());assert_eq!(rows(&c,"SELECT node FROM work").len(),1);assert_eq!(pool.counts(),(1,1,0));c.db.execute_batch("DROP TRIGGER fail231;").unwrap();let st=stage(&s,&c,id,&pool,2);assert!(st.inline.is_some());assert!(c.apply_scan_and_frontier(id,st,&Cancel::default(),true,231,-1).0.is_ok());detached(&c);}
#[test]fn stale_identity_or_queue_intent_never_publishes_memory_rows(){let _mode=inline_scan231::test_mode(true);for identity in [false,true]{let(s,mut c,id,pool)=fixture();fs::write(s.0.join("root").join("file"),b"owned").unwrap();c.enqueue_expansion(231,id,Expansion::All).unwrap();let st=stage(&s,&c,id,&pool,1);if identity{c.db.execute("UPDATE node SET object=object+1 WHERE id=?",[id.0]).unwrap();}else{c.db.execute("UPDATE work SET depth=1",[]).unwrap();}let(r,_)=c.apply_scan_and_frontier(id,st,&Cancel::default(),true,231,-1);assert_eq!(r.unwrap(),ScanPublication::Superseded);assert!(rows(&c,"SELECT id FROM node WHERE parent IS NOT NULL").is_empty());assert_eq!(pool.counts(),(1,1,0));detached(&c);}}
#[test]fn actual_service_native_change_cancel_and_cached_reopen_use_memory_carrier(){
 use crate::{service::{Client,Command},commit_test_gate::{self,Point}};use std::{sync::mpsc,time::{Duration,Instant}};
 fn wait(rx:&mpsc::Receiver<DirectoryUpdate>,mut predicate:impl FnMut(&ViewSummary)->bool)->ViewSummary{let end=Instant::now()+Duration::from_secs(8);loop{assert!(Instant::now()<end,"bounded real inline service result");match rx.recv_timeout(Duration::from_millis(25)){Ok(DirectoryUpdate::View(v))if predicate(&v)=>return v,Ok(DirectoryUpdate::Error{message,..})=>panic!("{message}"),_=>{}}}}
 let _mode=inline_scan231::test_mode(true);let s=tests::Sample::new();let root=s.root();let deep=root.join("branch/deep");fs::create_dir_all(&deep).unwrap();fs::write(root.join("old.txt"),b"original").unwrap();fs::write(deep.join("leaf.txt"),b"leaf").unwrap();let cache=s.0.join("service-cache");let client=Client::start(cache.clone()).unwrap();let(tx,rx)=mpsc::sync_channel(RESPONSE_QUEUE);let ticket=Ticket{session:23101,lane:Lane::Directory,generation:1};client.send(Command::Open{ticket,path:root.clone(),expected:None,cancel:Cancel::default(),reply:tx.clone()}).unwrap();let first=wait(&rx,|v|v.ticket==ticket&&v.state==LoadState::Complete&&v.rows==2);let token=Cancel::default();client.send(Command::Expand{ticket,row:first.root,how:Expansion::All,cancel:token.clone()}).unwrap();let all=wait(&rx,|v|v.ticket==ticket&&v.state==LoadState::Complete&&v.rows==4);let old_id=all.cached_rows.iter().find(|(_,r)|r.entry.name=="old.txt").unwrap().1.entry.file.id;
 let(entered,mut release)=commit_test_gate::install(&deep,Point::ProducerBeforeCommit);fs::rename(root.join("old.txt"),root.join("renamed.txt")).unwrap();fs::write(deep.join("added.txt"),b"new deep file").unwrap();let hit=entered.recv_timeout(Duration::from_secs(5)).unwrap();assert!(!hit.in_transaction,"new native small stage must be the memory branch");token.cancel();release.release();wait(&rx,|v|v.ticket==ticket&&v.state==LoadState::Cancelled);
 let next=Ticket{generation:2,..ticket};client.send(Command::Open{ticket:next,path:root.clone(),expected:None,cancel:Cancel::default(),reply:tx}).unwrap();let fresh=wait(&rx,|v|v.ticket==next&&v.state==LoadState::Complete);client.send(Command::Expand{ticket:next,row:fresh.root,how:Expansion::All,cancel:Cancel::default()}).unwrap();let current=wait(&rx,|v|v.ticket==next&&v.state==LoadState::Complete&&v.rows==5);assert!(current.cached_rows.iter().any(|(_,r)|r.entry.name=="renamed.txt"&&r.entry.file.id==old_id));assert!(current.cached_rows.iter().any(|(_,r)|r.entry.file.path==deep.join("added.txt")));client.send(Command::Close(next.session)).unwrap();drop(client);drop(rx);let end=Instant::now()+Duration::from_secs(5);while cache.exists(){assert!(Instant::now()<end,"owned inline service/pool must close");std::thread::sleep(Duration::from_millis(10));}
}
