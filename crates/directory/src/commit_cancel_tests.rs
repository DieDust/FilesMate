//! Actual Client/native/cached transaction tests; barriers exist only in --test build.
use fm_contracts::*;
use crate::{service::{Client,Command},commit_test_gate::{self,Point}};
use std::{path::{Path,PathBuf},sync::mpsc,time::{Duration,Instant,SystemTime,UNIX_EPOCH}};
fn fixture(name:&str)->(PathBuf,PathBuf,PathBuf){
 let base=PathBuf::from(std::env::var_os("FM_CURRENT146_TEST_ROOT").unwrap());assert!(base.is_absolute());std::fs::create_dir_all(&base).unwrap();
 let root=base.join(format!("{}-{}-{}",name,std::process::id(),SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));assert!(!root.exists());std::fs::create_dir(&root).unwrap();
 let data=root.join("data");std::fs::create_dir(&data).unwrap();let child=data.join("child");std::fs::create_dir(&child).unwrap();for i in 0..2{std::fs::write(child.join(format!("owned-{i}.txt")),b"owned146").unwrap();}(root,data,child)
}
fn next_view(rx:&mpsc::Receiver<DirectoryUpdate>,ticket:Ticket,terminal:bool)->ViewSummary{
 let deadline=Instant::now()+Duration::from_secs(8);
 loop{assert!(Instant::now()<deadline,"view deadline for {ticket:?}");match rx.recv_timeout(Duration::from_millis(200)){
  Ok(DirectoryUpdate::View(v))if v.ticket==ticket&&(!terminal||!matches!(v.state,LoadState::Loading|LoadState::Unknown))=>return v,
  Ok(DirectoryUpdate::Error{ticket:t,message})if t==ticket=>panic!("explicit actor error: {message}"),
  Err(mpsc::RecvTimeoutError::Disconnected)=>panic!("actor disconnected"),_=>{}}}
}
fn opened(root:&Path,data:&Path)->(Client,mpsc::Receiver<DirectoryUpdate>,Ticket,ViewSummary,mpsc::SyncSender<DirectoryUpdate>){
 let client=Client::start(root.join("cache")).unwrap();let(tx,rx)=mpsc::sync_channel(RESPONSE_QUEUE);let ticket=Ticket{session:14601,lane:Lane::Directory,generation:1};
 client.send(Command::Open{ticket,path:data.into(),expected:None,cancel:Cancel::default(),reply:tx.clone()}).unwrap();let v=next_view(&rx,ticket,true);assert_eq!(v.state,LoadState::Complete);assert_eq!(v.rows,1);(client,rx,ticket,v,tx)
}
fn database(root:&Path)->PathBuf{
 let mut queue=vec![(root.to_path_buf(),0)];let mut found=Vec::new();
 while let Some((p,depth))=queue.pop(){assert!(depth<=5);for item in std::fs::read_dir(&p).unwrap(){let item=item.unwrap();let kind=item.file_type().unwrap();assert!(!kind.is_symlink());if kind.is_dir(){queue.push((item.path(),depth+1));}else if item.file_name()=="catalog-v2.sqlite"{found.push(item.path());}}}
 assert_eq!(found.len(),1);found.pop().unwrap()
}
fn child_count(root:&Path,child:&Path)->usize{
 use std::os::windows::ffi::OsStrExt;
 let bytes:Vec<u8>=child.as_os_str().encode_wide().flat_map(u16::to_le_bytes).collect();
 let db=rusqlite::Connection::open_with_flags(database(&root.join("cache")),rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();db.busy_timeout(Duration::from_millis(100)).unwrap();
 db.query_row("SELECT count(*) FROM node WHERE parent=(SELECT id FROM node WHERE path=? LIMIT 1)",[bytes],|r|r.get(0)).unwrap()
}
fn cancel_at(point:Point,multiple:bool)->(LoadState,usize,usize){
 let(root,data,child)=fixture(&format!("cancel-{point:?}"));let(client,rx,ticket,initial,_tx)=opened(&root,&data);let cancel=Cancel::default();
 let(entered,mut release)=commit_test_gate::install(&child,point);
 client.send(Command::Expand{ticket,row:initial.root,how:Expansion::All,cancel:cancel.clone()}).unwrap();
 let hit=entered.recv_timeout(Duration::from_secs(5)).expect("actual transaction barrier not reached");assert_eq!(hit.point,point);assert_eq!(hit.in_transaction,point==Point::BeforeCommit);
 cancel.cancel();if multiple{cancel.cancel();cancel.cancel();}release.release();
 let v=next_view(&rx,ticket,true);let count=child_count(&root,&child);
 println!("CURRENT146_RECORD {}",serde_json::json!({"point":format!("{point:?}"),"in_transaction_at_barrier":hit.in_transaction,"state":v.state,"visible_rows":v.rows,"committed_children":count,"multiple_cancel":multiple}));
 client.send(Command::Close(ticket.session)).unwrap();(v.state,v.rows,count)
}
#[test]fn deterministic_mid_transaction_cancel_is_cancelled_not_failed(){
 let(state,_rows,count)=cancel_at(Point::BeforeCommit,false);assert_eq!(state,LoadState::Cancelled);assert_eq!(count,0,"cancelled transaction leaked native children");
}
#[test]fn repeated_mid_transaction_cancel_is_idempotent(){let(state,_,count)=cancel_at(Point::BeforeCommit,true);assert_eq!(state,LoadState::Cancelled);assert_eq!(count,0);}
#[test]fn cancellation_after_commit_keeps_applied_data_and_cancels_remaining_work(){let(state,rows,count)=cancel_at(Point::AfterCommit,false);assert_eq!(state,LoadState::Cancelled);assert_eq!(count,2);assert_eq!(rows,3);}
#[test]fn cancellation_before_expansion_starts_is_terminal_without_failure(){
 let(root,data,_)=fixture("before-start");let(client,rx,ticket,initial,_)=opened(&root,&data);let cancel=Cancel::default();cancel.cancel();client.send(Command::Expand{ticket,row:initial.root,how:Expansion::All,cancel}).unwrap();let v=next_view(&rx,ticket,true);assert_eq!(v.state,LoadState::Cancelled);assert_eq!(v.rows,1);client.send(Command::Close(ticket.session)).unwrap();
}
#[test]fn genuine_sql_failure_is_still_reported_and_later_cancel_does_not_erase_it(){
 let(root,data,child)=fixture("sql-failure");let(client,rx,ticket,initial,_)=opened(&root,&data);let cancel=Cancel::default();let(entered,mut release)=commit_test_gate::install(&child,Point::BeforeApply);
 client.send(Command::Expand{ticket,row:initial.root,how:Expansion::All,cancel:cancel.clone()}).unwrap();let hit=entered.recv_timeout(Duration::from_secs(5)).unwrap();assert!(!hit.in_transaction);assert!(hit.stage.starts_with(&root));
 {let db=rusqlite::Connection::open(&hit.stage).unwrap();db.execute_batch("DROP TABLE stage").unwrap();}
 release.release();let v=next_view(&rx,ticket,true);assert!(matches!(&v.state,LoadState::Failed(message)if message.contains("incoming.stage")),"{:?}",v.state);
 cancel.cancel();client.send(Command::Page{ticket,revision:v.revision,start:0}).unwrap();
 let deadline=Instant::now()+Duration::from_millis(250);while Instant::now()<deadline{if let Ok(DirectoryUpdate::View(next))=rx.recv_timeout(Duration::from_millis(25)){assert!(!matches!(next.state,LoadState::Cancelled));}}
 client.send(Command::Close(ticket.session)).unwrap();
}
#[test]fn true_io_not_found_is_not_empty_or_cancelled(){
 let(root,_data,_)=fixture("io-failure");let client=Client::start(root.join("cache")).unwrap();let(tx,rx)=mpsc::sync_channel(RESPONSE_QUEUE);let ticket=Ticket{session:14604,lane:Lane::Directory,generation:1};
 client.send(Command::Open{ticket,path:root.join("not-created"),expected:None,cancel:Cancel::default(),reply:tx}).unwrap();
 let deadline=Instant::now()+Duration::from_secs(6);let mut error=false;while Instant::now()<deadline{match rx.recv_timeout(Duration::from_millis(100)){
  Ok(DirectoryUpdate::Error{ticket:t,message})if t==ticket=>{assert!(!message.is_empty());error=true;break},
  Ok(DirectoryUpdate::View(v))if v.ticket==ticket=>{if matches!(v.state,LoadState::Failed(_)){error=true;break}assert!(!matches!(v.state,LoadState::Complete|LoadState::Empty|LoadState::Cancelled));},_=>{}}}assert!(error);client.send(Command::Close(ticket.session)).unwrap();
}
#[test]fn quick_path_change_during_transaction_cannot_publish_old_generation_over_new(){
 let(root,data,child)=fixture("generation");let(client,rx,old,initial,tx)=opened(&root,&data);let cancel=Cancel::default();let(entered,mut release)=commit_test_gate::install(&child,Point::BeforeCommit);
 client.send(Command::Expand{ticket:old,row:initial.root,how:Expansion::All,cancel:cancel.clone()}).unwrap();let hit=entered.recv_timeout(Duration::from_secs(5)).unwrap();assert!(hit.in_transaction);
 let peer=root.join("peer");std::fs::create_dir(&peer).unwrap();for i in 0..5{std::fs::write(peer.join(format!("peer-{i}")),b"owned").unwrap();}
 cancel.cancel();let new=Ticket{generation:2,..old};client.send(Command::Open{ticket:new,path:peer.clone(),expected:None,cancel:Cancel::default(),reply:tx}).unwrap();release.release();
 let v=next_view(&rx,new,true);assert_eq!(v.state,LoadState::Complete);assert_eq!(v.rows,5);assert_eq!(v.root_file.unwrap().path,peer);
 let deadline=Instant::now()+Duration::from_millis(300);while Instant::now()<deadline{if let Ok(DirectoryUpdate::View(v))=rx.recv_timeout(Duration::from_millis(25)){assert_ne!(v.ticket,old);}}
 client.send(Command::Close(new.session)).unwrap();
}
