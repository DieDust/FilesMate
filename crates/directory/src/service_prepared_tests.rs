//! Authored real native/prepared actor tests. No ACL changes or privilege requests.
use super::*;
fn fixture(label:&str)->(PathBuf,Client,SessionCap){
 static NEXT:AtomicU64=AtomicU64::new(0);let base=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned test root required")).join(format!("s9-prepared-{label}-{}-{}",std::process::id(),NEXT.fetch_add(1,Ordering::Relaxed)));
 assert!(!base.exists());std::fs::create_dir(&base).unwrap();let root=base.join("source");std::fs::create_dir(&root).unwrap();std::fs::write(root.join("kept.txt"),b"owned").unwrap();
 let client=Client::start_scoped(base.join("cache")).unwrap();let cap=client.new_session(Ticket{session:912,lane:Lane::Directory,generation:1}).unwrap();(root,client,cap)
}
#[test]
fn prepared_native_directory_identity_cancel_and_pin_release_are_real(){
 use fm_platform_windows::prepared_directory::prepare_directory;
 let parent=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned test root required")).join(format!("s9-native-only-{}",std::process::id()));assert!(!parent.exists());std::fs::create_dir(&parent).unwrap();let root=parent.join("source");std::fs::create_dir(&root).unwrap();std::fs::write(root.join("kept.txt"),b"owned").unwrap();let expected=fm_platform_windows::locate(&root).unwrap();let cancel=Cancel::default();let held=prepare_directory(&root,Some(expected.id),&cancel).unwrap();assert_eq!(held.entry().file,expected);held.verify().unwrap();
 let moved=root.with_file_name("moved");assert!(std::fs::rename(&root,&moved).is_err(),"temporary no-delete pin");
 let parent=root.parent().unwrap();assert!(std::fs::rename(parent,parent.with_extension("moved")).is_err(),"ancestor pin");
 cancel.cancel();assert!(held.verify().is_err());drop(held);std::fs::rename(&root,&moved).unwrap();std::fs::rename(&moved,&root).unwrap();
 let mut wrong=expected.id;wrong.object^=1;assert!(prepare_directory(&root,Some(wrong),&Cancel::default()).is_err());assert!(prepare_directory(&root.join("kept.txt"),None,&Cancel::default()).is_err());
}
#[test]
fn prepared_directory_ready_then_same_panel_commit_preserves_nonce_and_identity(){
 let(root,c,cap)=fixture("commit");let expected=fm_platform_windows::locate(&root).unwrap();let(tx,_rx)=mpsc::sync_channel(1);
 let ready=c.prepare_open_for(&cap,71,root.clone(),Some(expected.id),Cancel::default(),tx,9,ViewOptions::default()).unwrap().recv_timeout(Duration::from_secs(20)).unwrap().unwrap();
 assert_eq!((ready.ticket,ready.epoch,ready.nonce),(cap.ticket(),cap.epoch(),71));assert_eq!(ready.root,expected);
 assert!(c.send_for(&cap,Command::Page{ticket:cap.ticket(),revision:0,start:0}).is_err());assert!(c.try_commit_prepared(&cap,72).is_err());
 let commit=c.try_commit_prepared(&cap,71).unwrap().recv_timeout(Duration::from_secs(20)).unwrap().unwrap();assert_eq!((commit.ticket,commit.epoch,commit.nonce),(ready.ticket,ready.epoch,ready.nonce));assert_eq!(commit.root,expected);
 assert!(c.try_commit_prepared(&cap,71).is_err());assert!(c.send_for(&cap,Command::Anchor{ticket:cap.ticket(),row:None,index:0}).is_ok());assert!(c.try_retire(&cap,73).unwrap().recv_timeout(Duration::from_secs(20)).unwrap().is_ok());
}
#[test]
fn prepared_ready_cancel_releases_native_even_when_projection_mailbox_is_full(){
 let(root,c,cap)=fixture("cancel");let cancel=Cancel::default();let(tx,_rx)=mpsc::sync_channel(1);tx.try_send(DirectoryUpdate::OrderingPending{ticket:cap.ticket(),query_generation:1}).unwrap();
 let _ready=c.prepare_open_for(&cap,81,root.clone(),None,cancel.clone(),tx,1,ViewOptions::default()).unwrap().recv_timeout(Duration::from_secs(20)).unwrap().unwrap();
 cancel.cancel();assert!(c.try_commit_prepared(&cap,81).is_err());
 assert!(c.try_retire(&cap,82).unwrap().recv_timeout(Duration::from_secs(20)).unwrap().is_ok());
 let moved=root.with_file_name("released");let deadline=Instant::now()+Duration::from_secs(20);loop{match std::fs::rename(&root,&moved){Ok(())=>break,Err(e)=>{assert!(Instant::now()<deadline,"native prepared handles not released: {e}");std::thread::sleep(Duration::from_millis(5));}}}
 std::fs::rename(&moved,&root).unwrap();
}
#[test]
fn prepared_expected_identity_failure_cannot_mint_ready_or_commit(){
 let(root,c,cap)=fixture("wrong-id");let mut wrong=fm_platform_windows::locate(&root).unwrap().id;wrong.object^=1;let(tx,_rx)=mpsc::sync_channel(1);
 let result=c.prepare_open_for(&cap,91,root,Some(wrong),Cancel::default(),tx,1,ViewOptions::default()).unwrap().recv_timeout(Duration::from_secs(20)).unwrap();assert!(result.unwrap_err().contains("identity mismatch"));assert!(c.try_commit_prepared(&cap,91).is_err());assert!(c.send_for(&cap,Command::Page{ticket:cap.ticket(),revision:0,start:0}).is_err());assert!(c.try_retire(&cap,92).unwrap().recv_timeout(Duration::from_secs(20)).unwrap().is_ok());
}

#[test]
fn prepared_unsupported_query_flags_reject_before_ready_without_consuming_cap(){
 let(root,c,cap)=fixture("unsupported-query-flags");
 // Both a valid regex and an invalid regex must be refused as unsupported,
 // not misreported as a regular-expression parser failure in literal Catalog.
 for query in ["kept","("]{for flag in 0..4{
  let mut options=ViewOptions::default();options.query=Some(query.into());let label=match flag{0=>{options.query_case=true;"case"},1=>{options.query_path=true;"path"},2=>{options.query_regex=true;"regex"},_=>{options.query_extended=true;"extended"}};
  let(tx,rx)=mpsc::sync_channel(1);let result=c.prepare_open_for(&cap,101,root.clone(),None,Cancel::default(),tx,1,options.clone());
  assert!(matches!(result,Err(RetireError::Rejected(ref message))if message==&format!("Unsupported scoped directory query semantics: {label}")));
  let(tx,rx_open)=mpsc::sync_channel(1);assert_eq!(c.open_configured_for(&cap,root.clone(),None,Cancel::default(),tx,1,options).unwrap_err(),format!("Unsupported scoped directory query semantics: {label}"));assert!(rx_open.try_recv().is_err());
  assert!(!cap.inner.submitted.load(Ordering::Acquire));assert!(c.try_commit_prepared(&cap,101).is_err());assert!(rx.try_recv().is_err());
 }}
 let combined=ViewOptions{query:Some("kept".into()),filter:"txt".into(),..Default::default()};let(tx,rx)=mpsc::sync_channel(1);
 assert!(matches!(c.prepare_open_for(&cap,107,root.clone(),None,Cancel::default(),tx,1,combined.clone()),Err(RetireError::Rejected(ref e))if e=="Unsupported scoped directory query with filter"));assert!(rx.try_recv().is_err());
 let(tx,rx)=mpsc::sync_channel(1);assert_eq!(c.open_configured_for(&cap,root.clone(),None,Cancel::default(),tx,1,combined).unwrap_err(),"Unsupported scoped directory query with filter");assert!(rx.try_recv().is_err());assert!(!cap.inner.submitted.load(Ordering::Acquire));
 assert!(check_scoped_options(&ViewOptions{filter:"txt".into(),..Default::default()}).is_ok());
 let search=ViewOptions{search:Some(Default::default()),..Default::default()};let(tx,rx)=mpsc::sync_channel(1);
 assert!(matches!(c.prepare_open_for(&cap,106,root.clone(),None,Cancel::default(),tx,1,search.clone()),Err(RetireError::Rejected(ref e))if e=="Unsupported scoped directory search snapshot"));assert!(rx.try_recv().is_err());
 let(tx,rx)=mpsc::sync_channel(1);assert_eq!(c.open_configured_for(&cap,root.clone(),None,Cancel::default(),tx,1,search).unwrap_err(),"Unsupported scoped directory search snapshot");assert!(rx.try_recv().is_err());assert!(!cap.inner.submitted.load(Ordering::Acquire));assert!(c.try_commit_prepared(&cap,106).is_err());
 let(tx,_rx)=mpsc::sync_channel(64);let options=ViewOptions{query:Some("(".into()),..Default::default()};
 let ready=c.prepare_open_for(&cap,102,root.clone(),None,Cancel::default(),tx,1,options).unwrap().recv_timeout(Duration::from_secs(20)).unwrap().unwrap();assert_eq!(ready.nonce,102);
 let ack=c.try_commit_prepared(&cap,102).unwrap().recv_timeout(Duration::from_secs(20)).unwrap().unwrap();assert_eq!(ack.nonce,102);assert!(c.try_retire(&cap,103).unwrap().recv_timeout(Duration::from_secs(20)).unwrap().is_ok());
 let dormant=c.new_session(Ticket{session:914,..cap.ticket()}).unwrap();let(tx,_rx)=mpsc::sync_channel(64);let flags=ViewOptions{query_case:true,query_path:true,query_regex:true,query_extended:true,..Default::default()};
 c.prepare_open_for(&dormant,104,root,None,Cancel::default(),tx,1,flags).unwrap().recv_timeout(Duration::from_secs(20)).unwrap().unwrap();c.try_commit_prepared(&dormant,104).unwrap().recv_timeout(Duration::from_secs(20)).unwrap().unwrap();assert!(c.try_retire(&dormant,105).unwrap().recv_timeout(Duration::from_secs(20)).unwrap().is_ok());
}
fn prepared_view(rx:&Receiver<DirectoryUpdate>,predicate:impl Fn(&ViewSummary)->bool)->ViewSummary{
 let end=Instant::now()+Duration::from_secs(20);loop{assert!(Instant::now()<end,"real prepared projection deadline");match rx.recv_timeout(Duration::from_millis(10)){
  Ok(DirectoryUpdate::View(v))if predicate(&v)=>return v,Ok(DirectoryUpdate::Error{message,..})=>panic!("{message}"),Ok(_)=>{},Err(mpsc::RecvTimeoutError::Timeout)=>{},Err(e)=>panic!("{e}"),
 }}
}
fn prepared_page(c:&Client,cap:&SessionCap,rx:&Receiver<DirectoryUpdate>,v:&ViewSummary)->Vec<DirectoryRow>{
 c.send_for(cap,Command::Page{ticket:cap.ticket(),revision:v.revision,start:0}).unwrap();let end=Instant::now()+Duration::from_secs(20);loop{assert!(Instant::now()<end,"real prepared Page deadline");match rx.recv_timeout(Duration::from_millis(10)){
  Ok(DirectoryUpdate::Page{ticket,revision,rows,..})if ticket==cap.ticket()&&revision==v.revision=>return rows,Ok(DirectoryUpdate::Error{message,..})=>panic!("{message}"),Ok(_)=>{},Err(mpsc::RecvTimeoutError::Timeout)=>{},Err(e)=>panic!("{e}"),
 }}
}
#[test]
fn prepared_initial_catalog_projection_sql_error_cannot_ready_or_damage_old_selection(){
 let(root,c,old)=fixture("actual-project-sql-error");let(tx,rx)=mpsc::sync_channel(64);let identity=fm_platform_windows::locate(&root).unwrap();
 c.prepare_open_for(&old,201,root.clone(),Some(identity.id),Cancel::default(),tx,1,ViewOptions::default()).unwrap().recv_timeout(Duration::from_secs(20)).unwrap().unwrap();c.try_commit_prepared(&old,201).unwrap().recv_timeout(Duration::from_secs(20)).unwrap().unwrap();
 let v=prepared_view(&rx,|v|matches!(v.state,LoadState::Complete)&&v.total==1);let rows=prepared_page(&c,&old,&rx,&v);assert_eq!(rows.len(),1);assert_eq!(rows[0].entry.file.path,root.join("kept.txt"));
 c.send_for(&old,Command::Select{ticket:old.ticket(),revision:v.revision,selection:SelectionCommand::All,primary:None}).unwrap();let selected=prepared_view(&rx,|next|next.selected==1&&next.selection_revision>v.selection_revision);
 let before=prepared_page(&c,&old,&rx,&selected);assert!(before[0].selected);
 // This is the actor's actual owned Catalog, not a mock return value. The old
 // live root has a proven cached child, so the new literal projection must INSERT.
 let target=c.new_session(Ticket{session:913,..old.ticket()}).unwrap();let cache=root.parent().unwrap().join("cache").join("catalog-v2.sqlite");
 // Same physical-path/VFS and rollback-journal mode as the live Catalog. This
 // second connection injects an owned SQL error; it must not attempt DELETE-mode
 // journal cleanup against the actor's retained PERSIST journal.
 let control=crate::sqlite_paths::open(&cache,rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();control.busy_timeout(Duration::from_secs(5)).unwrap();
 control.pragma_update(None,"journal_mode","PERSIST").unwrap();
 let mode:String=control.pragma_query_value(None,"journal_mode",|row|row.get(0)).unwrap();assert_eq!(mode.to_ascii_lowercase(),"persist");
 let cached:i64=control.query_row("SELECT count(*) FROM node WHERE parent=(SELECT root FROM panel WHERE id=?1)",[old.ticket().session as i64],|r|r.get(0)).unwrap();assert_eq!(cached,1);
 control.execute_batch("CREATE TRIGGER owned_initial_projection_failure BEFORE INSERT ON visible WHEN NEW.panel=913 BEGIN SELECT RAISE(ABORT,'owned initial projection refused'); END;").unwrap();
 let(tx,target_output)=mpsc::sync_channel(1);let options=ViewOptions{query:Some("kept".into()),..Default::default()};let result=c.prepare_open_for(&target,202,root.clone(),Some(identity.id),Cancel::default(),tx,2,options).unwrap().recv_timeout(Duration::from_secs(20)).unwrap();
 assert_eq!(result.unwrap_err(),"owned initial projection refused");assert!(c.try_commit_prepared(&target,202).is_err());// A provisional Catalog error may also reach its isolated output lane.
 while let Ok(update)=target_output.try_recv(){match update{DirectoryUpdate::Error{ticket,message}=>{assert_eq!(ticket,target.ticket());assert_eq!(message,format!("catalog.project: {}: owned initial projection refused",root.display()));},other=>panic!("unexpected provisional output: {other:?}")}}
 // The trigger matches only the provisional wire; old Page/selection stay real.
 let after=prepared_page(&c,&old,&rx,&selected);assert_eq!(after.iter().map(|r|(&r.entry.file,r.selected)).collect::<Vec<_>>(),before.iter().map(|r|(&r.entry.file,r.selected)).collect::<Vec<_>>());
 let(reply,captured)=mpsc::sync_channel(1);c.send_for(&old,Command::CaptureSelection{ticket:old.ticket(),revision:selected.revision,expected_selection_revision:selected.selection_revision,request:203,one:None,reply}).unwrap();assert!(matches!(captured.recv_timeout(Duration::from_secs(20)).unwrap(),DirectoryUpdate::Captured{result:Ok(files),..}if files==vec![before[0].entry.file.clone()]));
 control.execute_batch("DROP TRIGGER owned_initial_projection_failure;").unwrap();drop(control);assert!(c.try_retire(&target,204).unwrap().recv_timeout(Duration::from_secs(20)).unwrap().is_ok());assert!(c.try_retire(&old,205).unwrap().recv_timeout(Duration::from_secs(20)).unwrap().is_ok());
}
#[test]
fn scoped_options_and_full_restore_reject_flags_but_selection_only_keeps_current_options(){
 let(root,c,cap)=fixture("options-restore-support");let(tx,rx)=mpsc::sync_channel(64);let initial=ViewOptions::default();c.prepare_open_for(&cap,301,root.clone(),None,Cancel::default(),tx,1,initial.clone()).unwrap().recv_timeout(Duration::from_secs(20)).unwrap().unwrap();c.try_commit_prepared(&cap,301).unwrap().recv_timeout(Duration::from_secs(20)).unwrap().unwrap();let v=prepared_view(&rx,|v|matches!(v.state,LoadState::Complete)&&v.total==1);
 let mut bad=initial.clone();bad.query=Some("kept".into());bad.query_regex=true;
 assert_eq!(c.send_for(&cap,Command::Options{ticket:cap.ticket(),query_generation:2,options:bad.clone()}).unwrap_err(),"Unsupported scoped directory query semantics: regex");assert_eq!(prepared_page(&c,&cap,&rx,&v).len(),1);
 let memory=ViewMemory{schema:VIEW_MEMORY_SCHEMA,root:fm_platform_windows::locate(&root).unwrap(),options:bad,query_scope:None,selected:vec![],expanded:vec![],parents:vec![],primary:None,anchor:None,anchor_index:0,fractional_ratio:0.,state:LoadState::Complete};
 assert_eq!(c.send_for(&cap,Command::RestoreMemory{ticket:cap.ticket(),request:302,memory:memory.clone()}).unwrap_err(),"Unsupported scoped directory query semantics: regex");
 let validation_error=memory.validate().unwrap_err();c.send_for(&cap,Command::RestoreSelectionMemory{ticket:cap.ticket(),request:303,memory:memory.clone()}).unwrap();let end=Instant::now()+Duration::from_secs(20);loop{assert!(Instant::now()<end,"actual selection-only restore deadline");match rx.recv_timeout(Duration::from_millis(10)){Ok(DirectoryUpdate::MemoryRestored{ticket,request:303,result})=>{assert_eq!(ticket,cap.ticket());assert_eq!(result.unwrap_err(),validation_error);break},Ok(DirectoryUpdate::MemoryRestored{request:302,..})=>panic!("synchronously rejected restore entered backend"),Ok(_)=>{},Err(mpsc::RecvTimeoutError::Timeout)=>{},Err(e)=>panic!("{e}")}}
 // Inactive legacy flags with no query remain admissible, not silently erased.
 let flags=ViewOptions{query_case:true,query_path:true,query_regex:true,query_extended:true,..Default::default()};c.send_for(&cap,Command::Options{ticket:cap.ticket(),query_generation:2,options:flags.clone()}).unwrap();let next=prepared_view(&rx,|v|v.query_generation==2&&matches!(v.state,LoadState::Complete));assert_eq!(next.total,1);
 let mut matching=memory;matching.options=flags;matching.query_scope=None;matching.validate().unwrap();
 c.send_for(&cap,Command::RestoreSelectionMemory{ticket:cap.ticket(),request:305,memory:matching}).unwrap();let end=Instant::now()+Duration::from_secs(20);loop{assert!(Instant::now()<end,"matching dormant selection-only restore deadline");match rx.recv_timeout(Duration::from_millis(10)){Ok(DirectoryUpdate::MemoryRestored{ticket,request:305,result})=>{assert_eq!(ticket,cap.ticket());result.unwrap();break},Ok(DirectoryUpdate::MemoryRestored{request:302,..})=>panic!("synchronously rejected restore entered backend"),Ok(_)=>{},Err(mpsc::RecvTimeoutError::Timeout)=>{},Err(e)=>panic!("{e}")}}
 assert!(c.try_retire(&cap,304).unwrap().recv_timeout(Duration::from_secs(20)).unwrap().is_ok());
}
