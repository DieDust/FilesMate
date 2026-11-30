//! Actual actor/native scan completion barriers; absent from production builds.
use fm_contracts::*;
use crate::{service::{Client,Command},commit_test_gate::{self,Point}};
use std::{path::{Path,PathBuf},sync::mpsc,time::{Duration,Instant,SystemTime,UNIX_EPOCH}};
fn fixture(label:&str)->(PathBuf,PathBuf){
 let base=PathBuf::from(std::env::var_os("FM_NAV176_TEST_ROOT").unwrap());assert!(base.is_absolute());let root=base.join(format!("{label}-{}-{}",std::process::id(),SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));std::fs::create_dir_all(&root).unwrap();let data=root.join("data");std::fs::create_dir(&data).unwrap();std::fs::write(data.join("old.txt"),b"owned176-old").unwrap();(root,data)
}
fn view(rx:&mpsc::Receiver<DirectoryUpdate>,ticket:Ticket,terminal:bool)->ViewSummary{
 let until=Instant::now()+Duration::from_secs(8);
 loop {assert!(Instant::now()<until,"view deadline {ticket:?}");match rx.recv_timeout(Duration::from_millis(100)){
  Ok(DirectoryUpdate::View(v))if v.ticket==ticket&&(!terminal||!matches!(v.state,LoadState::Unknown|LoadState::Loading))=>return v,
  Ok(DirectoryUpdate::Error{ticket:t,message})if t==ticket=>panic!("actor error {message}"),_=>{}}}
}
fn database(root:&Path)->PathBuf{
 let mut dirs=vec![(root.to_path_buf(),0)];let mut found=Vec::new();while let Some((path,depth))=dirs.pop(){assert!(depth<=5);for item in std::fs::read_dir(path).unwrap(){let item=item.unwrap();let kind=item.file_type().unwrap();assert!(!kind.is_symlink());if kind.is_dir(){dirs.push((item.path(),depth+1));}else if item.file_name()=="catalog-v2.sqlite"{found.push(item.path());}}}assert_eq!(found.len(),1);found.pop().unwrap()
}
fn cached_open(label:&str)->(PathBuf,PathBuf,Client,mpsc::Receiver<DirectoryUpdate>,mpsc::SyncSender<DirectoryUpdate>,Ticket){
 let(root,data)=fixture(label);let client=Client::start(root.join("cache")).unwrap();let(tx,rx)=mpsc::sync_channel(RESPONSE_QUEUE);let ticket=Ticket{session:17601,lane:Lane::Directory,generation:1};client.send(Command::Open{ticket,path:data.clone(),expected:None,cancel:Cancel::default(),reply:tx.clone()}).unwrap();let v=view(&rx,ticket,true);assert_eq!(v.state,LoadState::Complete);assert_eq!(v.rows,1);client.send(Command::Close(ticket.session)).unwrap();
 let file=database(&root.join("cache"));let until=Instant::now()+Duration::from_secs(4);
 loop{let db=rusqlite::Connection::open_with_flags(&file,rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();db.busy_timeout(Duration::from_millis(100)).unwrap();let count:usize=db.query_row("SELECT count(*) FROM panel",[],|r|r.get(0)).unwrap();if count==0{assert_eq!(db.query_row("SELECT count(*) FROM node",[],|r|r.get::<_,usize>(0)).unwrap(),2);break;}assert!(Instant::now()<until);std::thread::yield_now();}
 std::fs::write(data.join("new.txt"),b"owned176-new").unwrap();(root,data,client,rx,tx,Ticket{generation:2,..ticket})
}
#[test]fn nav176_actor_publishes_unverified_cached_view_before_fresh_commit(){
 let(_root,data,client,rx,tx,ticket)=cached_open("swr");let(entered,mut release)=commit_test_gate::install(&data,Point::BeforeApply);client.send(Command::Open{ticket,path:data,expected:None,cancel:Cancel::default(),reply:tx}).unwrap();entered.recv_timeout(Duration::from_secs(5)).unwrap();let cached=view(&rx,ticket,false);assert_eq!(cached.state,LoadState::Loading);assert_eq!(cached.rows,1);assert!(!cached.cached_rows.is_empty());assert!(cached.cached_rows.iter().all(|(_,row)|!row.entry.details.verification.verified()));release.release();let fresh=view(&rx,ticket,true);assert_eq!(fresh.state,LoadState::Complete);assert_eq!(fresh.rows,2);client.send(Command::Close(ticket.session)).unwrap();
}
#[test]fn nav176_actor_cached_refresh_cancel_does_not_claim_complete(){
 let(_root,data,client,rx,tx,ticket)=cached_open("cancel");let(entered,mut release)=commit_test_gate::install(&data,Point::BeforeApply);let cancel=Cancel::default();client.send(Command::Open{ticket,path:data,expected:None,cancel:cancel.clone(),reply:tx}).unwrap();entered.recv_timeout(Duration::from_secs(5)).unwrap();assert_eq!(view(&rx,ticket,false).rows,1);cancel.cancel();release.release();let stopped=view(&rx,ticket,true);assert_eq!(stopped.state,LoadState::Cancelled);assert_eq!(stopped.rows,1);assert!(stopped.cached_rows.iter().all(|(_,row)|!row.entry.details.verification.verified()));client.send(Command::Close(ticket.session)).unwrap();
}
#[test]fn nav176_actor_failed_refresh_removes_stale_rows_and_reports_real_error(){
 let(_root,data,client,rx,tx,ticket)=cached_open("failure");let(entered,mut release)=commit_test_gate::install(&data,Point::BeforeApply);client.send(Command::Open{ticket,path:data,expected:None,cancel:Cancel::default(),reply:tx}).unwrap();let hit=entered.recv_timeout(Duration::from_secs(5)).unwrap();assert_eq!(view(&rx,ticket,false).rows,1);{let db=rusqlite::Connection::open(&hit.stage).unwrap();db.execute_batch("DROP TABLE stage").unwrap();}release.release();let failed=view(&rx,ticket,true);assert!(matches!(failed.state,LoadState::Failed(ref s)if s.contains("incoming.stage")));assert_eq!(failed.rows,0);client.send(Command::Close(ticket.session)).unwrap();
}
