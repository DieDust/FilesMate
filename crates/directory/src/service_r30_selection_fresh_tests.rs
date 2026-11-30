//! Actual native actor frames plus the shipping desktop freshness consumer.
//! Short watched root and long legal names; actual frame omission is required, never synthesized.
use super::*;
use std::{collections::{BTreeMap,HashSet},fs,path::PathBuf};
#[path="../../desktop/src/directory_selection_feedback.rs"]
mod actual_host_feedback;
use actual_host_feedback::{Pending,commit_fresh_rows,drag_ready,fresh_window};

type Epoch=(Ticket,u64,u64,u64,u64);
fn epoch(v:&ViewSummary)->Epoch{(v.ticket,v.revision,v.query_generation,v.selection_revision,v.cache_epoch)}
struct Frames {
    ticket:Ticket,latest:Option<ViewSummary>,cache:BTreeMap<usize,DirectoryRow>,fresh:HashSet<usize>,
}
impl Frames {
    fn view(&mut self,v:ViewSummary){
        assert_eq!(v.ticket,self.ticket);assert_eq!(v.query_generation,0);assert_eq!(v.rows,384);
        assert_eq!(v.state,LoadState::Complete,"owned readable root must remain Complete");
        let changed=self.latest.as_ref().is_none_or(|old|epoch(old)!=epoch(&v));
        // Exact shipping cache merge and exact shipping freshness update.
        v.update_cached_rows(self.latest.as_ref(),&mut self.cache);
        commit_fresh_rows(&mut self.fresh,changed,fresh_window(0,DIRECTORY_PAGE,DIRECTORY_UI_PAGES),
            v.cached_rows.iter().map(|(i,_)|*i),|i|self.cache.contains_key(&i));
        self.latest=Some(v);
    }
    fn event(&mut self,event:DirectoryUpdate)->Option<(usize,usize)>{
        match event {
            DirectoryUpdate::View(v) if v.ticket==self.ticket=>{
                if self.latest.is_none()&&(v.rows!=384||v.state!=LoadState::Complete){return None;}
                self.view(v);None
            }
            DirectoryUpdate::Page{ticket,revision,query_generation,start,rows}=>{
                if self.latest.as_ref().is_none_or(|v|(v.ticket,v.revision,v.query_generation)!=(ticket,revision,query_generation)){return None;}
                let count=rows.len();assert!(count>0,"requested actual in-range native Page is empty");
                for (offset,row) in rows.into_iter().enumerate(){self.cache.insert(start+offset,row);}
                // Same accepted-page branch order as host: merge, prune cache,
                // then fresh ONLY real response indices within the keep window.
                self.cache.retain(|i,_|*i<DIRECTORY_PAGE*DIRECTORY_UI_PAGES);
                commit_fresh_rows(&mut self.fresh,false,fresh_window(0,DIRECTORY_PAGE,DIRECTORY_UI_PAGES),
                    start..start+count,|i|self.cache.contains_key(&i));
                Some((start,count))
            }
            DirectoryUpdate::Error{ticket,message} if ticket==self.ticket=>panic!("native root failed: {message}"),
            DirectoryUpdate::Rejected{ticket,message,..} if ticket==self.ticket=>panic!("unexpected selection rejection: {message}"),
            // Metadata does not patch selected and must not manufacture freshness.
            _=>None,
        }
    }
}
fn recv(rx:&Receiver<DirectoryUpdate>,until:Instant)->DirectoryUpdate{
    rx.recv_timeout(until.saturating_duration_since(Instant::now())).expect("real bounded-frame selection probe deadline")
}
fn page(client:&Client,rx:&Receiver<DirectoryUpdate>,f:&mut Frames,start:usize)->usize{
    let v=f.latest.as_ref().unwrap();let revision=v.revision;
    client.send(Command::Page{ticket:f.ticket,revision,start}).unwrap();
    let until=Instant::now()+Duration::from_secs(6);
    loop{
        let event=recv(rx,until);
        if matches!(&event,DirectoryUpdate::PageDeferred{ticket,revision:r,start:s} if *ticket==f.ticket&&*r==revision&&*s==start){
            client.send(Command::Page{ticket:f.ticket,revision,start}).unwrap();continue;
        }
        if let Some((actual,count))=f.event(event){if actual==start{return count;}}
    }
}

#[test]
fn real_frame_budget_omission_keeps_entries_and_fresh_pages_retire_feedback_before_drag_is_allowed(){
    let nonce=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let base=std::env::temp_dir().join(format!("fm-r30-selection-fresh-{}-{nonce}",std::process::id()));
    assert!(!base.exists());fs::create_dir_all(&base).unwrap();fs::create_dir(base.join("owned-tags")).unwrap();
    // A short owned root permits the real native watcher to remain available.
    // Long legal leaf names still exercise genuine serialized row budgets.
    let root=base.join("root");
    assert!(root.to_string_lossy().encode_utf16().count()<260,"owned watcher root must remain below MAX_PATH");
    fs::create_dir_all(&root).unwrap();
    for i in 0..384{let name=format!("owned-{i:04}-{}.txt","\u{754c}".repeat(170));fs::write(root.join(name),b"owned-frame-fixture\n").unwrap();}
    let located=fm_platform_windows::locate(&root).unwrap();
    let client=Client::start_with_tag_catalog(base.join("cache"),Some(base.join("owned-tags"))).unwrap();
    let(reply,rx)=mpsc::sync_channel(RESPONSE_QUEUE);let ticket=Ticket{session:3031,lane:Lane::Directory,generation:1};
    client.send(Command::Open{ticket,path:located.path.clone(),expected:Some(located.id),cancel:Cancel::default(),reply}).unwrap();
    let mut f=Frames{ticket,latest:None,cache:BTreeMap::new(),fresh:HashSet::new()};
    let until=Instant::now()+Duration::from_secs(6);
    while f.latest.is_none(){f.event(recv(&rx,until));}
    assert_eq!(f.latest.as_ref().unwrap().root_file.as_ref(),Some(&located));
    // Sequential actual requests never exceed the normal 4 pending-page budget.
    // Catalog::page may truncate even a 128-row page by byte size; always ask
    // from the first missing index, exactly as normal host demand does.
    while let Some(start)=(0..384).find(|i|!f.cache.contains_key(i)){page(&client,&rx,&mut f,start);}
    let before=f.cache.iter().map(|(i,r)|(*i,(r.id,r.entry.file.clone(),r.entry.name.clone(),r.entry.size))).collect::<BTreeMap<_,_>>();
    let before_entries=f.cache.iter().map(|(i,r)|(*i,serde_json::to_value(&r.entry).unwrap())).collect::<BTreeMap<_,_>>();
    assert_eq!(before.len(),384);assert!(f.cache.values().all(|r|!r.selected));
    let original=f.latest.as_ref().unwrap().clone();let scope=(ticket,original.revision,original.query_generation);
    let predicted=f.cache.iter().map(|(i,r)|(*i,((r.id,r.entry.file.id),true))).collect();
    let mut pending=Some(Pending::new(scope,original.selection_revision,predicted));
    client.send(Command::Select{ticket,revision:original.revision,
        selection:SelectionCommand::Indices{indices:(0..384).collect(),mode:SelectionMode::Replace,expected_selection_revision:original.selection_revision},
        primary:before.get(&383).map(|(id,_,_,_)|*id)}).unwrap();
    f.fresh.clear(); // Same successful local admission rule as desktop.
    let until=Instant::now()+Duration::from_secs(6);
    while f.latest.as_ref().unwrap().selection_revision!=original.selection_revision.wrapping_add(1){f.event(recv(&rx,until));}
    let ack=f.latest.as_ref().unwrap().clone();assert_eq!(ack.selected,384);assert_eq!(ack.revision,original.revision);
    let inline=ack.cached_rows.len();assert!(inline<384,"fixture must exercise ACTUAL frame omission, not a synthetic trimmed ack");
    let omitted=(0..384).filter(|i|!f.fresh.contains(i)).collect::<Vec<_>>();assert!(!omitted.is_empty());
    assert_eq!(f.cache.len(),384,"a bounded selection-only ack must retain cached Entry content");
    for (i,(id,file,name,size)) in &before{let row=&f.cache[i];assert_eq!((row.id,&row.entry.file,&row.entry.name,row.entry.size),(*id,file,name,*size));}
    assert!(omitted.iter().any(|i|!f.cache[i].selected),"omission must leave a real stale old selected flag for this regression");
    for index in &omitted{assert_eq!(serde_json::to_value(&f.cache[index].entry).unwrap(),before_entries[index],"omitted Entry metadata/content must remain cached, not cleared for freshness");}
    let matches=|i:usize,key:&(RowId,FileId),cache:&BTreeMap<usize,DirectoryRow>,fresh:&HashSet<usize>|fresh.contains(&i)&&cache.get(&i).is_some_and(|r|(r.id,r.entry.file.id)==*key);
    assert!(pending.as_ref().unwrap().retain(&scope,ack.selection_revision,|i,k|matches(i,k,&f.cache,&f.fresh)));
    assert!(!drag_ready(f.fresh.contains(&omitted[0]),pending.is_some()));
    let mut requests=0usize;
    while let Some(start)=(0..384).find(|i|!f.fresh.contains(i)){
        assert!(requests<384,"each real nonempty Page must make bounded index progress");
        page(&client,&rx,&mut f,start);requests+=1;
        if pending.as_ref().is_some_and(|p|!p.retain(&scope,f.latest.as_ref().unwrap().selection_revision,|i,k|matches(i,k,&f.cache,&f.fresh))){pending=None;}
    }
    if pending.as_ref().is_some_and(|p|!p.retain(&scope,f.latest.as_ref().unwrap().selection_revision,|i,k|matches(i,k,&f.cache,&f.fresh))){pending=None;}
    assert!(requests>0);assert!(pending.is_none());assert_eq!(f.cache.len(),384);assert_eq!(f.fresh.len(),384);
    assert!(f.cache.iter().all(|(i,r)|r.selected&&drag_ready(f.fresh.contains(i),pending.is_some())));
    // Fresh is sufficient for the exact SHIPPING arm predicate. This does not
    // execute a mouse gesture, native OLE, capture or file operation.
    for row in f.cache.values(){assert_eq!(row.entry.file,fm_platform_windows::locate(&row.entry.file.path).unwrap());}
    println!("owned={} native_rows=384 inline_rows={inline} omitted_rows={} fresh_page_requests={requests} final_fresh={} pending=false arm_predicate=true",base.display(),omitted.len(),f.fresh.len());
    client.send(Command::Close(ticket.session)).unwrap();
    // Retain bounded owned fixture; no recursive deletion or live profile access.
}
