//! Real actor + production Client probes. Owned native TEMP roots only.
//! No UI, injected DirectoryUpdate, fake catalog, user profile or file operation.
use super::*;
use std::{collections::BTreeMap, fs, path::PathBuf};

struct Probe {
    base: PathBuf,
    client: Client,
    reply: SyncSender<DirectoryUpdate>,
    rx: Receiver<DirectoryUpdate>,
    ticket: Ticket,
    latest: Option<ViewSummary>,
    cache: BTreeMap<usize,DirectoryRow>,
}
impl Probe {
    fn open(name:&str, response_capacity:usize)->Self {
        let nonce=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let base=std::env::temp_dir().join(format!("fm-r30-selection-{name}-{}-{nonce}",std::process::id()));
        assert!(!base.exists());fs::create_dir_all(base.join("root")).unwrap();fs::create_dir(base.join("owned-tags")).unwrap();
        for name in ["a-owned.txt","b-owned.txt","c-owned.txt","d-owned.txt"] {
            fs::write(base.join("root").join(name),b"FilesMate r30 owned selection probe.\n").unwrap();
        }
        let root=fm_platform_windows::locate(&base.join("root")).unwrap();
        let client=Client::start_with_tag_catalog(base.join("cache"),Some(base.join("owned-tags"))).unwrap();
        let(reply,rx)=mpsc::sync_channel(response_capacity);
        let ticket=Ticket{session:3030,lane:Lane::Directory,generation:1};
        client.send(Command::Open{ticket,path:root.path.clone(),expected:Some(root.id),cancel:Cancel::default(),reply:reply.clone()}).unwrap();
        let mut p=Self{base,client,reply,rx,ticket,latest:None,cache:BTreeMap::new()};
        p.wait_view(0);
        assert_eq!(p.view().root_file.as_ref(),Some(&root));
        println!("owned_fixture={} ticket={:?}",p.base.display(),ticket);
        p
    }
    fn view(&self)->&ViewSummary {self.latest.as_ref().unwrap()}
    fn observe(&mut self,event:&DirectoryUpdate) {
        match event {
            DirectoryUpdate::View(v) if v.ticket==self.ticket=>{
                // Initial native opening may publish Loading/zero rows before
                // the first actual complete projection. Do not call that ready.
                if self.latest.is_none()&&(v.rows!=4||v.state!=LoadState::Complete){return;}
                assert_eq!(v.query_generation,0);assert_eq!(v.rows,4);assert_eq!(v.total,4);
                assert_eq!(v.state,LoadState::Complete,"selection must not fail a readable root");
                if let Some(old)=self.latest.as_ref(){assert_eq!(v.revision,old.revision,"selection changed data projection");}
                // Use the shipping desktop cache-update contract, not a replica.
                v.update_cached_rows(self.latest.as_ref(),&mut self.cache);
                self.latest=Some(v.clone());
            }
            DirectoryUpdate::Error{ticket,message} if *ticket==self.ticket=>panic!("unexpected root Error: {message}"),
            _=>{},
        }
    }
    fn wait_view(&mut self,selection_revision:u64) {
        let until=Instant::now()+Duration::from_secs(6);
        loop {
            let event=self.rx.recv_timeout(until.saturating_duration_since(Instant::now())).expect("selection View deadline");
            self.observe(&event);
            if self.latest.as_ref().is_some_and(|v|v.selection_revision==selection_revision){return;}
        }
    }
    fn page(&mut self)->Vec<DirectoryRow> {
        let revision=self.view().revision;
        self.client.send(Command::Page{ticket:self.ticket,revision,start:0}).unwrap();
        let until=Instant::now()+Duration::from_secs(6);
        loop {
            let event=self.rx.recv_timeout(until.saturating_duration_since(Instant::now())).expect("actual native Page deadline");
            self.observe(&event);
            match event {
                DirectoryUpdate::Page{ticket,revision:r,query_generation:0,start:0,rows} if ticket==self.ticket&&r==revision=>{
                    assert_eq!(rows.len(),4);
                    for row in &rows {assert_eq!(row.entry.file,fm_platform_windows::locate(&row.entry.file.path).unwrap());}
                    return rows;
                }
                DirectoryUpdate::PageDeferred{ticket,revision:r,start:0} if ticket==self.ticket&&r==revision=>{
                    self.client.send(Command::Page{ticket,revision,start:0}).unwrap();
                }
                _=>{},
            }
        }
    }
    fn select(&self,row:RowId,toggle:bool)->Command {
        Command::Select{ticket:self.ticket,revision:self.view().revision,selection:SelectionCommand::One{row,toggle},primary:Some(row)}
    }
    fn rejected(&mut self,expected:&str) {
        let until=Instant::now()+Duration::from_secs(6);
        loop {
            let event=self.rx.recv_timeout(until.saturating_duration_since(Instant::now())).expect("nonfatal rejection deadline");
            self.observe(&event);
            if let DirectoryUpdate::Rejected{ticket,revision,query_generation,message}=event {
                assert_eq!(ticket,self.ticket);assert_eq!(revision,self.view().revision);assert_eq!(query_generation,0);assert_eq!(message,expected);return;
            }
        }
    }
    fn capture_after_draining(&mut self,request:u64)->Vec<LocatedFile> {
        let(reply,rx)=mpsc::sync_channel(1);let until=Instant::now()+Duration::from_secs(6);
        loop {
            for event in self.rx.try_iter().collect::<Vec<_>>() {self.observe(&event);}
            let command=Command::Capture{ticket:self.ticket,revision:self.view().revision,request,one:None,reply:reply.clone()};
            match self.client.send(command) {
                Ok(())=>break,
                Err(error)=>{assert!(error.contains("full"),"unexpected admission error: {error}");assert!(Instant::now()<until,"read-only capture barrier admission deadline");thread::yield_now();}
            }
        }
        loop {
            for event in self.rx.try_iter().collect::<Vec<_>>() {self.observe(&event);}
            match rx.try_recv() {
                Ok(DirectoryUpdate::Captured{ticket,request:actual,result})=>{assert_eq!(ticket,self.ticket);assert_eq!(actual,request);return result.unwrap();}
                Ok(_)=>panic!("unexpected capture response"),
                Err(mpsc::TryRecvError::Disconnected)=>panic!("capture disconnected"),
                Err(mpsc::TryRecvError::Empty)=>{},
            }
            assert!(Instant::now()<until,"actual captured selection deadline");thread::yield_now();
        }
    }
    fn check_selected(&mut self,expected_indices:&[usize],selection_revision:u64) {
        let page=self.page();let v=self.view();
        assert_eq!(v.selection_revision,selection_revision);assert_eq!(v.selected,expected_indices.len());
        assert_eq!(page.iter().enumerate().filter(|(_,r)|r.selected).map(|(i,_)|i).collect::<Vec<_>>(),expected_indices);
        assert_eq!(v.cached_rows.len(),4,"small owned root must be an atomic inline snapshot");
        for (i,row) in page.iter().enumerate() {
            let cached=self.cache.get(&i).expect("shipping update_cached_rows retained all four rows");
            assert_eq!(cached.id,row.id);assert_eq!(cached.entry.file.id,row.entry.file.id);assert_eq!(cached.selected,row.selected);
        }
        let mut captured=self.capture_after_draining(3030+selection_revision);
        captured.sort_by(|a,b|a.path.cmp(&b.path));
        let mut expected=expected_indices.iter().map(|i|page[*i].entry.file.clone()).collect::<Vec<_>>();expected.sort_by(|a,b|a.path.cmp(&b.path));
        assert_eq!(captured,expected,"capture must use actual actor selection, never UI feedback");
    }
}
impl Drop for Probe {
    fn drop(&mut self){let _=self.client.send(Command::Close(self.ticket.session));let _=&self.reply;}
    // Keep this bounded owned fixture. No recursive removal in a test Drop.
}

#[test]
fn comparison_selects_only_current_directory_rows_without_changing_projection() {
    use crate::comparison::Action;
    let mut p = Probe::open("comparison", RESPONSE_QUEUE);
    let view = p.view().clone();
    let (reply, rx) = mpsc::sync_channel(1);
    p.client.send(Command::Compare { ticket: p.ticket, revision: view.revision,
        query_generation: 0, action: Action::Read { cancel: Cancel::default(), reply } }).unwrap();
    let members = rx.recv_timeout(Duration::from_secs(6)).unwrap().unwrap();
    assert_eq!(members.iter().map(|member| member.name.as_str()).collect::<Vec<_>>(),
        ["a-owned.txt", "b-owned.txt", "c-owned.txt", "d-owned.txt"]);
    let request = |expected_selection_revision| Command::Compare { ticket: view.ticket,
        revision: view.revision, query_generation: 0, action: Action::Select {
            expected_selection_revision, rows: vec![members[0].row, members[3].row],
        } };
    p.client.send(request(view.selection_revision)).unwrap();
    p.wait_view(view.selection_revision + 1);
    p.check_selected(&[0, 3], view.selection_revision + 1);
    p.client.send(request(view.selection_revision)).unwrap();
    p.rejected("comparison selection changed");
    p.check_selected(&[0, 3], view.selection_revision + 1);
}

#[test]
fn back_to_back_ctrl_uses_current_actor_selection_and_keeps_inline_projection_cache_current() {
    let mut p=Probe::open("ctrl",RESPONSE_QUEUE);let rows=p.page();let revision=p.view().revision;
    let base=p.view().selection_revision;assert_eq!(base,0);
    // Eight distinct intents, no View/Page/Capture await between sends.
    for (index,toggle) in [(0,false),(1,true),(2,true),(1,true),(3,true),(3,true),(2,true),(2,true)] {
        p.client.send(p.select(rows[index].id,toggle)).unwrap();
    }
    p.wait_view(base+8);assert_eq!(p.view().revision,revision);
    assert_eq!(p.view().primary.as_ref().map(|(id,_)|*id),Some(rows[2].id));
    p.check_selected(&[0,2],base+8);
    // A stale rectangle is rejected atomically and must not destroy readable rows.
    p.client.send(Command::Select{ticket:p.ticket,revision,selection:SelectionCommand::Indices{indices:vec![1],mode:SelectionMode::Replace,expected_selection_revision:base},primary:Some(rows[1].id)}).unwrap();
    p.rejected("rectangle selection changed before release");p.check_selected(&[0,2],base+8);
    // A stale projection is independently nonfatal; the existing r26 coverage is retained.
    p.client.send(Command::Select{ticket:p.ticket,revision:revision.wrapping_sub(1),selection:SelectionCommand::One{row:rows[1].id,toggle:false},primary:Some(rows[1].id)}).unwrap();
    p.rejected("selection projection changed; retry with current rows");p.check_selected(&[0,2],base+8);
}

#[test]
fn actual_reply_backpressure_rejects_one_ctrl_intent_without_applying_it_or_advancing_its_version() {
    let mut p=Probe::open("full",1);let rows=p.page();
    p.client.send(p.select(rows[0].id,false)).unwrap();p.wait_view(1);
    // Stop draining the REAL actor reply. Each accepted distinct Ctrl intent
    // causes an urgent snapshot; the bounded reply and command queues reach Full.
    // Count admitted intents; do not assume scheduling or retry a rejected intent.
    let mut admitted=0u64;let mut full=None;
    for _ in 0..DIRECTORY_COMMAND_QUEUE*4 {
        match p.client.send(p.select(rows[1].id,true)) {
            Ok(())=>admitted+=1,
            Err(error)=>{full=Some(error);break;}
        }
    }
    let error=full.expect("real output backpressure did not fill bounded command queue");
    assert!(error.contains("full"),"must observe Full, not disconnected/reject: {error}");
    println!("actual_Client_full admitted_distinct_ctrl={admitted} rejected_intents=1 error={error}");
    let expected=if admitted%2==0 {vec![0]}else{vec![0,1]};
    let captured=p.capture_after_draining(3099);
    assert_eq!(captured.len(),expected.len());
    // All queued commands precede the captured barrier; latest urgent View must
    // acknowledge exactly admitted intents. The Full command has no ack/version.
    if p.view().selection_revision!=1+admitted {p.wait_view(1+admitted);}
    p.check_selected(&expected,1+admitted);
}
