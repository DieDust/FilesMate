//! Real actor commands; no sleep-based scheduling or fabricated acceptance.
use super::*;
use std::fs;
fn receive(rx:&Receiver<DirectoryUpdate>,mut predicate:impl FnMut(&DirectoryUpdate)->bool)->DirectoryUpdate{
 let end=Instant::now()+Duration::from_secs(15);loop{let e=rx.recv_timeout(end.saturating_duration_since(Instant::now())).expect("actor deadline");if predicate(&e){return e;}}
}

#[test]
fn file_focus_is_in_the_first_open_view_and_tracks_a_create_outside_the_previous_page() {
    let base = std::env::temp_dir().join(format!("fm-file-focus-{}-{}", std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    let path = base.join("root");
    fs::create_dir_all(&path).unwrap();
    let count = DIRECTORY_PAGE * 3;
    for index in 0..count {
        fs::create_dir(path.join(format!("folder-{index:04}"))).unwrap();
    }
    let root = fm_platform_windows::locate(&path).unwrap();
    let child = fm_platform_windows::locate(&path.join(format!("folder-{:04}", count - 2))).unwrap();
    let client = Client::start(base.join("cache")).unwrap();
    let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
    let first = Ticket { session: 41, lane: Lane::Directory, generation: 1 };
    assert!(client.open_configured(first, path.clone(), Some(root.id), Cancel::default(),
        reply.clone(), 0, ViewOptions::default()).unwrap());
    receive(&rx, |event| matches!(event, DirectoryUpdate::View(view)
        if view.ticket == first && view.state == LoadState::Complete && view.rows == count));

    let next = Ticket { generation: 2, ..first };
    let focus = FileFocus::new(child.clone(), Cancel::default(), Some(FocusViewport {
        root: root.clone(), anchor: Some(child.clone()), top: count - 2,
    }));
    assert!(client.open_focused(next, path.clone(), Some(root.id), Cancel::default(), reply,
        0, ViewOptions::default(), Some(focus)).unwrap());
    let DirectoryUpdate::View(view) = receive(&rx, |event| matches!(event, DirectoryUpdate::View(view)
        if view.ticket == next && !view.cached_rows.is_empty())) else { unreachable!() };
    assert_eq!(view.selected, 1);
    assert_eq!(view.primary.as_ref().map(|(_, entry)| &entry.file), Some(&child));
    assert_eq!(view.primary_index, Some(view.anchor_index));

    let newly_created = path.join("aaa-new-folder");
    fs::create_dir(&newly_created).unwrap();
    let created = fm_platform_windows::locate(&newly_created).unwrap();
    client.send(Command::FocusFile {
        ticket: next,
        focus: FileFocus::new(created.clone(), Cancel::default(), None),
    }).unwrap();
    let DirectoryUpdate::View(view) = receive(&rx, |event| matches!(event, DirectoryUpdate::View(view)
        if view.primary.as_ref().is_some_and(|(_, entry)| entry.file == created))) else { unreachable!() };
    assert_eq!(view.selected, 1);
    let index = view.primary_index.unwrap();
    assert!(view.cached_rows.iter().any(|(source, row)|
        *source == index && row.selected && row.entry.file == created));
    // Sorting and hidden-file preferences advance the query generation without
    // entering search. A late command from the previous view must not win.
    let options = ViewOptions { descending: true, show_hidden: true, ..ViewOptions::default() };
    client.send(Command::Options { ticket: next, query_generation: 7, options }).unwrap();
    receive(&rx, |event| matches!(event, DirectoryUpdate::View(view)
        if view.ticket == next && view.query_generation == 7 && view.state == LoadState::Complete));
    let new_file = path.join("000.txt");
    fs::write(&new_file, b"new").unwrap();
    let file = fm_platform_windows::locate(&new_file).unwrap();
    let focus = FileFocus::new(file.clone(), Cancel::default(), None).for_projection(7);
    assert!(focus.accepts_projection(7));
    assert!(!focus.accepts_projection(0));
    assert!(!focus.accepts_projection(8));
    client.send(Command::FocusFile { ticket: next, focus }).unwrap();
    let DirectoryUpdate::View(view) = receive(&rx, |event| matches!(event, DirectoryUpdate::View(view)
        if view.query_generation == 7 && view.primary.as_ref().is_some_and(|(_, entry)| entry.file == file)))
        else { unreachable!() };
    assert_eq!(view.selected, 1);
    assert!(view.cached_rows.iter().any(|(index, row)|
        Some(*index) == view.primary_index && row.selected && row.entry.file == file));
    // A multi-file reveal replaces the previous selection atomically and
    // keeps its first item as the primary, even in a re-sorted directory.
    let focus = FileFocus::new(created.clone(), Cancel::default(), None).for_projection(7);
    assert!(focus.clone().with_siblings(vec![created.clone()]).is_none());
    assert!(focus.clone().with_siblings(vec![root.clone()]).is_none());
    let focus = focus.with_siblings(vec![file.clone()]).unwrap();
    client.send(Command::FocusFile { ticket: next, focus }).unwrap();
    let DirectoryUpdate::View(view) = receive(&rx, |event| matches!(event, DirectoryUpdate::View(view)
        if view.query_generation == 7 && view.selected == 2
            && view.primary.as_ref().is_some_and(|(_, entry)| entry.file == created)))
        else { unreachable!() };
    assert!(view.cached_rows.iter().any(|(index, row)|
        Some(*index) == view.primary_index && row.selected && row.entry.file == created));
    client.send(Command::Close(next.session)).unwrap();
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
