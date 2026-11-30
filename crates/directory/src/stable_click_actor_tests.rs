//! Real actor commands; no sleep-based scheduling or fabricated acceptance.
use super::*;
use std::fs;
fn receive(rx:&Receiver<DirectoryUpdate>,mut predicate:impl FnMut(&DirectoryUpdate)->bool)->DirectoryUpdate{
 let end=Instant::now()+Duration::from_secs(15);loop{let e=rx.recv_timeout(end.saturating_duration_since(Instant::now())).expect("actor deadline");if predicate(&e){return e;}}
}
#[test]
fn identity_click_survives_tree_growth_but_old_index_selection_remains_rejected(){
 let base=std::env::temp_dir().join(format!("fm-stable-click-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
 assert!(!base.exists());fs::create_dir_all(base.join("root/branch")).unwrap();fs::create_dir(base.join("tags")).unwrap();
 fs::write(base.join("root/picture.png"),b"synthetic identity fixture").unwrap();
 for i in 0..24 {fs::write(base.join(format!("root/branch/{i:04}.png")),b"synthetic").unwrap();}
 let root=fm_platform_windows::locate(&base.join("root")).unwrap();
 let client=Client::start_with_tag_catalog(base.join("cache"),Some(base.join("tags"))).unwrap();
 let(reply,rx)=mpsc::sync_channel(RESPONSE_QUEUE);let ticket=Ticket{session:1,lane:Lane::Directory,generation:1};
 client.send(Command::Open{ticket,path:root.path,expected:Some(root.id),cancel:Cancel::default(),reply}).unwrap();
 let first=match receive(&rx,|e|matches!(e,DirectoryUpdate::View(v) if v.state==LoadState::Complete&&v.rows==2)){DirectoryUpdate::View(v)=>v,_=>unreachable!()};
 client.send(Command::Page{ticket,revision:first.revision,start:0}).unwrap();
 let rows=match receive(&rx,|e|matches!(e,DirectoryUpdate::Page{..})){DirectoryUpdate::Page{rows,..}=>rows,_=>unreachable!()};
 let image=rows.iter().find(|r|!r.entry.is_dir).unwrap().clone();let folder=rows.iter().find(|r|r.entry.is_dir).unwrap().id;
 client.send(Command::Expand{ticket,row:folder,how:Expansion::Depth(1),cancel:Cancel::default()}).unwrap();
 let grown=match receive(&rx,|e|matches!(e,DirectoryUpdate::View(v) if v.rows==26&&v.state==LoadState::Complete)){DirectoryUpdate::View(v)=>v,_=>unreachable!()};
 assert!(grown.revision>first.revision);
 client.send(Command::Select{ticket,revision:first.revision,selection:SelectionCommand::Index{index:1,toggle:false},primary:None}).unwrap();
 assert!(matches!(receive(&rx,|e|matches!(e,DirectoryUpdate::Rejected{..})),DirectoryUpdate::Rejected{..}));
 let(tx,ack)=mpsc::sync_channel(1);
 client.send(Command::SelectVisibleRow{provisional_epoch:None,ticket,query_generation:0,row:image.id,expected:image.entry.file.clone(),reply:tx}).unwrap();
 let (revision,row)=ack.recv_timeout(Duration::from_secs(10)).unwrap().unwrap().unwrap();assert_eq!(row,image.id);
 let selected=match receive(&rx,|e|matches!(e,DirectoryUpdate::View(v) if v.selection_revision==revision)){DirectoryUpdate::View(v)=>v,_=>unreachable!()};
 assert_eq!(selected.primary.as_ref().map(|(id,e)|(*id,&e.file)),Some((image.id,&image.entry.file)));assert_eq!(selected.selected,1);
 for (bad_ticket,bad_query,bad_file) in [(Ticket{generation:2,..ticket},0,image.entry.file.clone()),(ticket,1,image.entry.file.clone()),(ticket,0,LocatedFile{id:FileId{object:image.entry.file.id.object+1,..image.entry.file.id},path:image.entry.file.path.clone()})] {
  let(tx,ack)=mpsc::sync_channel(1);client.send(Command::SelectVisibleRow{provisional_epoch:None,ticket:bad_ticket,query_generation:bad_query,row:image.id,expected:bad_file,reply:tx}).unwrap();assert!(ack.recv_timeout(Duration::from_secs(10)).unwrap().is_err());
 }
 client.send(Command::Close(ticket.session)).unwrap();
 // Retain the isolated fixture for audit; never delete unrelated temp data.
}

#[test]
fn provisional_click_has_explicit_epoch_and_maps_once_after_native_commit(){
 let base=std::env::temp_dir().join(format!("fm-provisional-click-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
 assert!(!base.exists());fs::create_dir_all(base.join("root")).unwrap();fs::create_dir(base.join("tags")).unwrap();
 for n in 0..80 {fs::write(base.join(format!("root/image-{n:03}.png")),b"owned synthetic").unwrap();}
 let root=fm_platform_windows::locate(&base.join("root")).unwrap();
 let(entered,mut release)=crate::commit_test_gate::install(&root.path,crate::commit_test_gate::Point::ProducerBeforeCommit);
 let client=Client::start_with_tag_catalog(base.join("cache"),Some(base.join("tags"))).unwrap();
 let(reply,rx)=mpsc::sync_channel(RESPONSE_QUEUE);let ticket=Ticket{session:2,lane:Lane::Directory,generation:1};
 client.send(Command::Open{ticket,path:root.path,expected:Some(root.id),cancel:Cancel::default(),reply}).unwrap();
 let (epoch,row)=match receive(&rx,|e|matches!(e,DirectoryUpdate::ProvisionalRows{..})){
  DirectoryUpdate::ProvisionalRows{provisional_epoch,rows,..}=>(provisional_epoch,rows.into_iter().find(|r|r.available).unwrap()),_=>unreachable!()
 };
 entered.recv_timeout(Duration::from_secs(2)).unwrap();assert!(row.id.0<0&&epoch>0);
 for bad in [None,Some(0),Some(epoch+1)] {
  let(tx,ack)=mpsc::sync_channel(1);client.send(Command::SelectVisibleRow{ticket,query_generation:0,row:row.id,expected:row.entry.file.clone(),provisional_epoch:bad,reply:tx}).unwrap();
  assert!(ack.recv_timeout(Duration::from_secs(1)).unwrap().is_err());
 }
 let(tx,ack)=mpsc::sync_channel(1);client.send(Command::SelectVisibleRow{ticket,query_generation:0,row:row.id,expected:row.entry.file.clone(),provisional_epoch:Some(epoch),reply:tx}).unwrap();
 assert_eq!(ack.recv_timeout(Duration::from_secs(1)).unwrap().unwrap(),None);
 let revoked=match receive(&rx,|e|matches!(e,DirectoryUpdate::View(v) if v.selection_revision>0)){DirectoryUpdate::View(v)=>v,_=>unreachable!()};
 assert_eq!(revoked.selection_revision,1,"invalid epoch requests must not revoke selection");
 assert_eq!(revoked.selected,0);assert!(revoked.primary.is_none());
 let(capture,captured)=mpsc::sync_channel(1);
 client.send(Command::CaptureSelection{ticket,revision:revoked.revision,expected_selection_revision:0,one:None,request:91,reply:capture}).unwrap();
 assert!(matches!(captured.recv_timeout(Duration::from_secs(1)).unwrap(),DirectoryUpdate::Captured{result:Err(_),..}));
 release.release();
 receive(&rx,|e|matches!(e,DirectoryUpdate::View(v) if v.state==LoadState::Complete&&v.rows==80));
 let(tx,ack)=mpsc::sync_channel(1);client.send(Command::SelectVisibleRow{ticket,query_generation:0,row:row.id,expected:row.entry.file.clone(),provisional_epoch:Some(epoch),reply:tx}).unwrap();
 let(revision,mapped)=ack.recv_timeout(Duration::from_secs(5)).unwrap().unwrap().unwrap();assert!(mapped.0>0);
 let selected=match receive(&rx,|e|matches!(e,DirectoryUpdate::View(v) if v.selection_revision==revision)){DirectoryUpdate::View(v)=>v,_=>unreachable!()};
 assert_eq!(selected.primary.as_ref().map(|(_,e)|&e.file),Some(&row.entry.file));assert_eq!(selected.selected,1);
 client.send(Command::Close(ticket.session)).unwrap();
}
