//! Map only equivalent current-folder semantics to the existing directory actor.
use fm_contracts::*;
pub(super) fn prepare(mut o:ViewOptions)->Result<ViewOptions,String>{
 if o.query.as_ref().is_none_or(|q|q.is_empty()) {return Err("请输入当前文件夹搜索词".into());}
 if o.query_case||o.query_path||o.query_regex||o.query_extended||!o.filter.is_empty(){return Err("本地搜索暂不支持这些匹配选项；条件未被忽略".into());}
 if let Some(s)=o.search.take(){
  if !s.conditions.folder.is_empty()||!s.conditions.extensions.is_empty()||!s.conditions.size.is_empty()||!s.conditions.modified.is_empty()||s.category.builtin.as_deref()!=Some("All")||!s.category.extensions.is_empty()||!s.hidden.is_empty()||!s.include_executables||s.ranking!=SearchRanking::default()||!s.usage.is_empty(){return Err("本地搜索暂不支持这些筛选或排名条件；条件未被忽略".into());}
  o.sort=SortKey::from_id(&s.sort).ok_or("不支持的本地排序")?;o.descending=s.descending;
 }
 fm_directory::service::check_scoped_options(&o)?;
 Ok(o)
}
#[cfg(test)] mod tests{
 use super::*;
 #[test] fn literal_options_preserve_paging_visibility_and_sort(){let o=ViewOptions{query:Some("needle".into()),sort:SortKey::Name,descending:true,query_offset:MAX_PAGE,show_hidden:true,..Default::default()};assert_eq!(prepare(o.clone()).unwrap(),o);}
 #[test] fn unsupported_flags_never_silently_degrade(){for n in 0..5{let mut o=ViewOptions{query:Some("needle".into()),..Default::default()};match n{0=>o.query_case=true,1=>o.query_path=true,2=>o.query_regex=true,3=>o.query_extended=true,_=>o.filter="x".into()};assert!(prepare(o).is_err());}}
}

#[cfg(test)] mod actor_tests{
 use super::*;use crate::*;use std::{sync::{Arc,Mutex,mpsc},time::{Duration,Instant}};
 #[test] fn owned_current_folder_search_never_reads_nested_matches_or_old_index(){
  let base=std::env::temp_dir().join(format!("fm-lertaro-local-query-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
  std::fs::create_dir(&base).unwrap();let root=base.join("root");std::fs::create_dir(&root).unwrap();std::fs::create_dir(root.join("nested")).unwrap();
  std::fs::write(root.join("needle_current.txt"),b"owned").unwrap();std::fs::write(root.join("other.txt"),b"owned").unwrap();std::fs::write(root.join("nested/needle_nested.txt"),b"owned").unwrap();
  let owner=compact_product_owner::Client::start_external_search_only().unwrap();
  let client=DirectoryClient{directory:fm_directory::service::Client::start(base.join("cache")).unwrap(),index:product_index_route::IndexRoute::Product(owner.clone()),searches:Arc::new(Mutex::new(Default::default())),mailbox:panel_mailbox::Mailbox::new(),owner:None,read_scope:ReadScope::private(vec![root.clone()]).unwrap()};
  let file=fm_platform_windows::locate(&root).unwrap();let ticket=Ticket{session:91371,lane:Lane::Directory,generation:1};let(tx,rx)=mpsc::sync_channel(128);
  let options=ViewOptions{query:Some("needle".into()),..Default::default()};
  client.search_captured(ticket,root.clone(),Some(file.id),SearchScope::Directory,options.clone(),9,Cancel::default(),tx.clone()).unwrap();
  let deadline=Instant::now()+Duration::from_secs(15);let mut view=None;
  while Instant::now()<deadline{match rx.recv_timeout(Duration::from_millis(100)){Ok(DirectoryUpdate::View(v))if v.query_generation==9&&v.state==LoadState::Complete=>{view=Some(v);break},Ok(DirectoryUpdate::Error{message,..})=>panic!("local actor failed {message}"),_=>{}}}
  let v=view.expect("local query terminal");assert_eq!(v.total,1);assert_eq!(v.rows,1);assert!(!client.searches.lock().unwrap().contains(&ticket.session));
  let ticket2=Ticket{generation:2,..ticket};
  client.search_captured(ticket2,root.clone(),Some(file.id),SearchScope::Subtree,options.clone(),10,Cancel::default(),tx.clone()).unwrap();
  let deadline=Instant::now()+Duration::from_secs(15);let mut found=false;
  while Instant::now()<deadline{match rx.recv_timeout(Duration::from_millis(100)){Ok(DirectoryUpdate::View(v))if v.query_generation==10&&v.state==LoadState::Complete=>{assert_eq!(v.total,2);found=true;break},Ok(DirectoryUpdate::Error{message,..})=>panic!("subtree application route failed {message}"),_=>{}}}assert!(found,"subtree terminal");
  let ticket3=Ticket{generation:3,..ticket};let mut switched=options;switched.query_subtree=true;
  client.search_captured(ticket3,root,Some(file.id),SearchScope::Directory,switched,11,Cancel::default(),tx).unwrap();
  let deadline=Instant::now()+Duration::from_secs(15);let mut found=false;
  while Instant::now()<deadline{match rx.recv_timeout(Duration::from_millis(100)){Ok(DirectoryUpdate::View(v))if v.query_generation==11&&v.state==LoadState::Complete=>{assert_eq!(v.total,1);found=true;break},Ok(DirectoryUpdate::Error{message,..})=>panic!("directory restore failed {message}"),_=>{}}}assert!(found,"directory must clear caller subtree flag");
  client.send(DirectoryCommand::Close(ticket.session)).unwrap();drop(client);owner.shutdown(Duration::from_secs(10)).unwrap();assert!(!base.join("compact-product-v1").exists());
 }
}
