//! Isolated native producer -> directory actor -> committed receipt -> every page.
//! No fabricated Value/proof, no real profile, no product timing/algorithm changes.
use super::*;
use crate::folder_size::{Binding,Limits,Mode,Request};
use crate::folder_size_order::{Publication,Receipt,Value};
use std::fs;
fn next(rx:&Receiver<DirectoryUpdate>, mut predicate:impl FnMut(&DirectoryUpdate)->bool)->DirectoryUpdate {
    let end=Instant::now()+Duration::from_secs(20);
    loop {let event=rx.recv_timeout(end.saturating_duration_since(Instant::now())).expect("owned actor deadline");
        if let DirectoryUpdate::Error{message,..}=&event {panic!("actor error: {message}");}
        if predicate(&event){return event;}
    }
}
fn view(rx:&Receiver<DirectoryUpdate>,ticket:Ticket,query:u64,after:u64)->ViewSummary {
    match next(rx,|e|matches!(e,DirectoryUpdate::View(v) if v.ticket==ticket && v.query_generation==query && v.revision>after && v.rows==263 && v.state==LoadState::Complete)) {
        DirectoryUpdate::View(v)=>v,_=>unreachable!()
    }
}
fn pages(client:&Client,rx:&Receiver<DirectoryUpdate>,v:&ViewSummary)->Vec<DirectoryRow>{
    let mut all=Vec::new();let mut requests=0;
    while all.len()<v.rows {
        let start=all.len();client.send(Command::Page{ticket:v.ticket,revision:v.revision,start}).unwrap();
        let rows=match next(rx,|e|matches!(e,DirectoryUpdate::Page{ticket,revision,start:s,..} if *ticket==v.ticket && *revision==v.revision && *s==start)) {
            DirectoryUpdate::Page{rows,..}=>rows,_=>unreachable!()
        };
        assert!(!rows.is_empty());all.extend(rows);requests+=1;
    }
    assert_eq!(all.len(),263);assert!(requests>1,"must test beyond initial page");all
}
fn publish(client:&Client,p:Publication)->Receiver<Result<Receipt,String>>{
    let(tx,rx)=mpsc::sync_channel(1);client.send(Command::FolderSizeOrder{publication:p,reply:tx}).unwrap();rx
}
// Real production SQL + Guard transaction boundary, not a fabricated receipt and
// not claimed to exercise actor scheduler races. Interruption retains old TEMP rows.
fn interrupted_prepare_rolls_back(value:Value){
    let mut db=rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch(crate::folder_size_order::SCHEMA).unwrap();
    db.execute_batch("CREATE TABLE node(id INTEGER PRIMARY KEY,parent INTEGER,volume INTEGER,object INTEGER,path BLOB,dir INTEGER,link INTEGER,available INTEGER); WITH RECURSIVE n(x) AS(VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<12000) INSERT INTO node SELECT x,CASE WHEN x=1 THEN NULL ELSE 1 END,0,0,X'00',1,0,1 FROM n; INSERT INTO fm_folder_size_order VALUES(99999,77);").unwrap();
    let tx=db.transaction().unwrap();let yielded=Arc::new(AtomicBool::new(false));
    let control=crate::catalog::projection_control::Control{epoch:Arc::new(AtomicU64::new(2)),expected:1,cancel:None,page:None};
    let guard=crate::catalog::projection_control::Guard::install(&tx,Some(control),yielded.clone()).unwrap();
    let error=crate::folder_size_order::prepare(&tx,RowId(1),&[value],false).unwrap_err();
    assert!(matches!(error,rusqlite::Error::SqliteFailure(e,_) if e.code==rusqlite::ErrorCode::OperationInterrupted));
    assert!(yielded.load(Ordering::Acquire));drop(guard);
    // SQLITE_INTERRUPT may have already rolled back the whole write transaction.
    // Roll back only if still active; in both cases verify the exact old rows below.
    if tx.is_autocommit(){drop(tx);}else{tx.rollback().unwrap();}
    let rows:Vec<(i64,i64)>=db.prepare("SELECT row_id,bytes FROM fm_folder_size_order").unwrap().query_map([],|r|Ok((r.get(0)?,r.get(1)?))).unwrap().map(Result::unwrap).collect();
    assert_eq!(rows,vec![(99999,77)]);
}
#[test]
fn folder_size_order_actor_commits_exact_receipt_before_view_and_preserves_selection(){
    let parent=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("new owned fixture root required"));
    let base=parent.join("folder-size-actor01");assert!(!base.exists());
    let root_path=base.join("root");fs::create_dir_all(&root_path).unwrap();fs::create_dir(base.join("tags")).unwrap();
    for n in 1..=260 {fs::write(root_path.join(format!("file-{:03}.bin",261-n)),vec![7u8;n]).unwrap();}
    for name in ["empty","large","unknown"]{fs::create_dir(root_path.join(name)).unwrap();}
    fs::write(root_path.join("large/owned.bin"),vec![9u8;501]).unwrap();
    let root=fm_platform_windows::locate(&root_path).unwrap();
    let dirs:Vec<_>=["empty","large"].into_iter().map(|n|fm_platform_windows::locate(&root_path.join(n)).unwrap()).collect();
    let cache=base.join("cache");let client=Client::start_with_tag_catalog(cache.clone(),Some(base.join("tags"))).unwrap();
    let ticket=Ticket{session:75051,lane:Lane::Directory,generation:1};let(reply,rx)=mpsc::sync_channel(RESPONSE_QUEUE);
    client.send(Command::Open{ticket,path:root_path.clone(),expected:Some(root.id),cancel:Cancel::default(),reply}).unwrap();
    let initial=view(&rx,ticket,0,0);let initial_rows=pages(&client,&rx,&initial);
    let selected=initial_rows.iter().find(|r|r.entry.name=="file-130.bin").unwrap().clone();
    let(tx,ack)=mpsc::sync_channel(1);client.send(Command::SelectVisibleRow{ticket,query_generation:0,row:selected.id,expected:selected.entry.file.clone(),provisional_epoch:None,reply:tx}).unwrap();
    let(selection_revision,_)=ack.recv_timeout(Duration::from_secs(10)).unwrap().unwrap().unwrap();
    next(&rx,|e|matches!(e,DirectoryUpdate::View(v) if v.selection_revision==selection_revision));
    let binding=Binding{ticket,revision:client.folder_size_epoch(initial.root).expect("semantic epoch, not View revision")};
    let (measured,proofs)=crate::folder_size::Client::shared().unwrap().submit_cached_with_coverage(Request{id:75051,binding,mode:Mode::Batch,directories:dirs.clone(),limits:Limits::default(),cancel:Cancel::default()},Vec::new(),Some(root.clone())).unwrap();
    let response=measured.recv_timeout(Duration::from_secs(10)).unwrap();assert_eq!(response.measurements.len(),2);
    let deadline=Instant::now()+Duration::from_secs(120);
    let values:Vec<_>=response.measurements.iter().map(|m|Value::from_measurement(m,proofs.get(&m.directory).unwrap(),deadline).expect("real Complete proof")).collect();
    interrupted_prepare_rolls_back(values[0].clone());
    let mut last=initial.revision;
    for (q,descending) in [(1,false),(2,true)]{
        let options=Command::Options{ticket,query_generation:q,options:ViewOptions{sort:SortKey::Size,descending,grouping:EntryGrouping::Mixed,..Default::default()}};
        let p=Publication{binding,query_generation:q,root:root.clone(),sequence:q,values:values.clone()};
        let(reply,receipt)=mpsc::sync_channel(1);
        client.send_options_with_size_order(options,Command::FolderSizeOrder{publication:p.clone(),reply}).unwrap();
        // The FIRST complete View must already use the sizes, not the later correction.
        let committed=view(&rx,ticket,q,last);
        let receipt=receipt.recv_timeout(Duration::from_secs(10)).unwrap().unwrap();
        assert!(receipt.revision>last);
        assert_eq!((receipt.ticket,receipt.query_generation,receipt.sequence,receipt.revision),(ticket,q,q,committed.revision));
        assert_eq!(committed.primary.as_ref().map(|(id,e)|(*id,&e.file)),Some((selected.id,&selected.entry.file)));assert_eq!(committed.selected,1);
        let rows=pages(&client,&rx,&committed);let names:Vec<_>=rows.iter().map(|r|r.entry.name.as_str()).collect();
        let mut expected=vec!["empty".to_string()];for n in 1..=260{expected.push(format!("file-{:03}.bin",261-n));}expected.push("large".into());if descending{expected.reverse();}expected.push("unknown".into());
        assert_eq!(names,expected.iter().map(String::as_str).collect::<Vec<_>>());
        // All rejects are real commands against this live actor, not Store tests.
        for kind in 0..4 {let mut bad=p.clone();bad.sequence=100+kind;
            match kind {0=>bad.binding.ticket.generation+=1,1=>bad.query_generation+=1,2=>bad.binding.revision+=1,_=>bad.sequence=q}
            assert!(publish(&client,bad).recv_timeout(Duration::from_secs(5)).unwrap().is_err());
        }
        last=committed.revision;
    }
    // Native continuity must invalidate old evidence; no renewing deadlines.
    let proof=proofs.get(&dirs[1]).expect("original proof must still be valid before mutation");
    let now=Instant::now();
    assert!(proof.valid_at(now));
    assert!(deadline.saturating_duration_since(now)>Duration::from_secs(6),"original measurement deadline must cover invalidation observation; never renew it");
    assert!(proof.deadline().saturating_duration_since(now)>Duration::from_secs(6),"original proof deadline must cover invalidation observation; never renew it");
    fs::write(root_path.join("large/changed.bin"),b"owned change").unwrap();
    let end=Instant::now()+Duration::from_secs(5);
    while proof.valid_at(Instant::now()){assert!(Instant::now()<end,"native watcher did not invalidate");thread::park_timeout(Duration::from_millis(5));}
    assert!(Value::from_measurement(response.measurements.iter().find(|m|m.directory==dirs[1]).unwrap(),proof,deadline).is_none());
    client.send(Command::Close(ticket.session)).unwrap();drop(client);drop(rx);
    let end=Instant::now()+Duration::from_secs(5);while cache.exists()&&Instant::now()<end{thread::park_timeout(Duration::from_millis(10));}
    assert!(!cache.exists(),"actor must release owned disposable cache");
    // Keep only the bounded own fixture for audit; no recursive cleanup.
}
