//! Deterministic owned-file tests: hold a successfully staged native scan before Ready delivery.
//! The cfg(test) seam controls delivery, not catalog membership or acceptance predicates.
use super::*;
use std::{fs, path::{Path, PathBuf}};

struct Release(Option<Arc<(std::sync::Mutex<bool>,std::sync::Condvar)>>);
impl Release {
    fn release(&mut self) {
        if let Some(gate)=self.0.take() {
            *gate.0.lock().unwrap_or_else(|poisoned|poisoned.into_inner())=true;
            gate.1.notify_all();
        }
    }
}
impl Drop for Release {fn drop(&mut self){self.release();}}
struct Fixture {base:PathBuf}
impl Fixture {
    fn new()->Self {
        let nonce=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let base=std::env::temp_dir().join(format!("fm-r4-staged-result-{}-{nonce}",std::process::id()));
        assert!(!base.exists());fs::create_dir_all(base.join("a/nested")).unwrap();fs::create_dir(base.join("b")).unwrap();
        for n in 0..200 {
            let name=format!("leaf-{n:03}.txt");
            fs::write(base.join("a/nested").join(&name),b"owned A").unwrap();
            fs::write(base.join("b").join(&name),b"owned B").unwrap();
        }
        Self {base}
    }
    // Retain the owned fixture/cache evidence; never recursively delete in a test Drop.
}
fn wait_view(rx:&Receiver<DirectoryUpdate>,wanted:impl Fn(&ViewSummary)->bool)->ViewSummary {
    let end=Instant::now()+Duration::from_secs(6);
    loop {
        match rx.recv_timeout(end.saturating_duration_since(Instant::now())).expect("r4 view deadline") {
            DirectoryUpdate::View(v) if wanted(&v)=>return v,
            DirectoryUpdate::Error {message,..}=>panic!("{message}"),_=>{},
        }
    }
}
fn open(client:&Client,rx:&Receiver<DirectoryUpdate>,reply:&SyncSender<DirectoryUpdate>,
    ticket:Ticket,path:PathBuf,count:usize)->ViewSummary {
    let root=fm_platform_windows::locate(&path).unwrap();
    client.send(Command::Open {ticket,path,expected:Some(root.id),cancel:Cancel::default(),reply:reply.clone()}).unwrap();
    let v=wait_view(rx,|v|v.ticket==ticket&&v.rows==count&&v.state==LoadState::Complete);
    assert_eq!(v.root_file.as_ref(),Some(&root));assert_eq!(v.query_generation,0);v
}
fn checked_page(client:&Client,rx:&Receiver<DirectoryUpdate>,view:&ViewSummary,root:&Path,start:usize,count:usize)->Vec<DirectoryRow> {
    client.send(Command::Page {ticket:view.ticket,revision:view.revision,start}).unwrap();
    let end=Instant::now()+Duration::from_secs(6);
    loop {
        match rx.recv_timeout(end.saturating_duration_since(Instant::now())).expect("r4 page deadline") {
            DirectoryUpdate::Page {ticket,revision,query_generation,start:actual,rows}
                if ticket==view.ticket && revision==view.revision && query_generation==view.query_generation && actual==start=>{
                assert_eq!(rows.len(),count);
                for row in &rows {
                    assert_eq!(row.entry.file.path.parent(),Some(root),"wrong root under current Page ticket/revision");
                    let expected=fm_platform_windows::inspect(&row.entry.file.path).unwrap();
                    assert_eq!(row.entry.file,expected.file);assert_eq!(row.entry.is_dir,expected.is_dir);assert!(row.available);
                }
                return rows;
            }
            DirectoryUpdate::PageDeferred {ticket,revision,start:actual}
                if ticket==view.ticket && revision==view.revision && actual==start=>{
                client.send(Command::Page {ticket,revision,start}).unwrap();
            }
            DirectoryUpdate::View(v) if v.ticket==view.ticket=>{
                assert_eq!(v.root_file,view.root_file);assert_eq!(v.revision,view.revision);
                assert_eq!(v.query_generation,view.query_generation);assert_eq!(v.rows,view.rows);
                for (_,row) in &v.cached_rows {assert_eq!(row.entry.file.path.parent(),Some(root));}
            }
            DirectoryUpdate::Metadata {ticket,revision,query_generation,rows,..}
                if ticket==view.ticket && revision==view.revision && query_generation==view.query_generation=>{
                for patch in rows {
                    // Metadata for collapsed descendants may finish legitimately, but
                    // it must remain within this physical root and retain its FileId.
                    assert!(patch.entry.file.path.starts_with(root));
                    let expected=fm_platform_windows::inspect(&patch.entry.file.path).unwrap();
                    assert_eq!(patch.expected,expected.file);assert_eq!(patch.entry.file,expected.file);
                }
            }
            DirectoryUpdate::Error {ticket,message} if ticket==view.ticket=>panic!("{message}"),
            _=>{}, // Pre-switch messages can remain in the channel; consumers reject their old Ticket.
        }
    }
}
#[derive(Clone,Copy,Debug)] enum Action {Collapse,CancelThenSwitch,Switch,CloseThenOtherSession}
fn exercise(action:Action) {
    let fixture=Fixture::new();let client=Client::start(fixture.base.join("cache")).unwrap();
    let(reply,rx)=mpsc::sync_channel(RESPONSE_QUEUE);
    let old_ticket=Ticket {session:401,lane:Lane::Directory,generation:1};
    let opened=open(&client,&rx,&reply,old_ticket,fixture.base.join("a"),1);
    let nested=checked_page(&client,&rx,&opened,&fixture.base.join("a"),0,1).remove(0);
    let(started,gate)=crate::io_pool::block_test_scan_result(old_ticket,nested.id);
    // Own the guard before issuing work. Any later panic releases the completed stage.
    let mut release=Release(Some(gate));
    let drained=crate::io_pool::observe_test_scan_drained(old_ticket,nested.id);
    let cancel=Cancel::default();
    client.send(Command::Expand {ticket:old_ticket,row:opened.root,how:Expansion::All,cancel:cancel.clone()}).unwrap();
    started.recv_timeout(Duration::from_secs(3)).expect("native stage was not successfully prepared");
    let (current,root,start,count)=match action {
        Action::Collapse=>{
            client.send(Command::Expand {ticket:old_ticket,row:opened.root,how:Expansion::Collapse,cancel:Cancel::default()}).unwrap();
            let v=wait_view(&rx,|v|v.ticket==old_ticket&&v.memory_revision==opened.memory_revision+2&&v.rows==1);
            assert!(matches!(v.state,LoadState::Complete|LoadState::Loading));
            (v,fixture.base.join("a"),0,1)
        }
        Action::CancelThenSwitch=>{
            cancel.cancel();
            let cancelled=wait_view(&rx,|v|v.ticket==old_ticket&&v.state==LoadState::Cancelled);
            assert_eq!(cancelled.rows,1);assert_eq!(cancelled.unknown,1);
            let ticket=Ticket {generation:2,..old_ticket};
            let v=open(&client,&rx,&reply,ticket,fixture.base.join("b"),200);
            (v,fixture.base.join("b"),128,72)
        }
        Action::Switch=>{
            let ticket=Ticket {generation:2,..old_ticket};
            let v=open(&client,&rx,&reply,ticket,fixture.base.join("b"),200);
            (v,fixture.base.join("b"),128,72)
        }
        Action::CloseThenOtherSession=>{
            client.send(Command::Close(old_ticket.session)).unwrap();
            let ticket=Ticket {session:402,..old_ticket};
            let v=open(&client,&rx,&reply,ticket,fixture.base.join("b"),200);
            (v,fixture.base.join("b"),128,72)
        }
    };
    release.release();
    drained.recv_timeout(Duration::from_secs(3)).expect("released old scan was not drained");
    // IoPool signals just before handing Ready to the actor. The Page command is
    // handled only after this Ready batch's stale/cancelled acceptance checks.
    if !matches!(action,Action::Collapse) {
        client.send(Command::Page {ticket:old_ticket,revision:opened.revision,start:0}).unwrap();
        client.send(Command::Options {ticket:old_ticket,query_generation:991,options:ViewOptions::default()}).unwrap();
    }
    let page=checked_page(&client,&rx,&current,&root,start,count);
    if matches!(action,Action::Collapse) {assert!(!page[0].expanded);assert!(page[0].entry.is_dir);}
    else {assert!(page.iter().all(|row|!row.entry.is_dir));}
    eprintln!("r4_staged_result action={action:?} fixture={} current={:?} revision={} start={start} rows={count} old_ready_drained=true",
        fixture.base.display(),current.ticket,current.revision);
    client.send(Command::Close(current.ticket.session)).unwrap();
}
#[test] fn r4_staged_scan_collapse_keeps_descendants_out_after_ready_drain(){exercise(Action::Collapse);}
#[test] fn r4_staged_scan_cancel_then_switch_keeps_new_page_identity(){exercise(Action::CancelThenSwitch);}
#[test] fn r4_staged_scan_same_session_switch_cannot_relabel_old_result(){exercise(Action::Switch);}
#[test] fn r4_staged_scan_close_and_other_session_keep_pages_isolated(){exercise(Action::CloseThenOtherSession);}
