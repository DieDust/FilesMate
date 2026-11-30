//! Real producer helper definitions; not executed in this source-only phase.
use super::*;
fn feedback(expanded:bool)->(Option<ExpansionFeedback>,mpsc::Receiver<u64>){
    let(tx,rx)=mpsc::sync_channel(1);
    (Some(ExpansionFeedback{row:RowId(9),expanded,reply:tx}),rx)
}
#[test]
fn loading_with_unachieved_target_does_not_publish_a_completion() {
    let(mut f,rx)=feedback(true);
    ExpansionFeedback::published(&mut f,Ok(false),21,true,false);
    assert!(f.is_some());assert_eq!(rx.try_recv(),Err(mpsc::TryRecvError::Empty));
    ExpansionFeedback::published(&mut f,Ok(true),22,true,false);
    assert!(f.is_none());assert_eq!(rx.try_recv(),Ok(22));
}
#[test]
fn collapse_completes_only_after_real_catalog_target_and_projection() {
    let(mut f,rx)=feedback(false);
    ExpansionFeedback::published(&mut f,Ok(false),22,false,false);
    assert_eq!(rx.try_recv(),Ok(22));assert!(f.is_none());
}
#[test]
fn failed_cancelled_missing_target_or_superseded_producer_disconnects() {
    for (actual,running,cancelled) in [(Ok(false),false,false),(Ok(true),true,true),(Err("gone".into()),true,false)] {
        let(mut f,rx)=feedback(true);
        ExpansionFeedback::published(&mut f,actual,22,running,cancelled);
        assert!(f.is_none());assert_eq!(rx.try_recv(),Err(mpsc::TryRecvError::Disconnected));
    }
    let(mut f,rx)=feedback(true);f.take();
    assert_eq!(rx.try_recv(),Err(mpsc::TryRecvError::Disconnected));
}

fn view(rx:&mpsc::Receiver<DirectoryUpdate>,predicate:impl Fn(&ViewSummary)->bool)->ViewSummary {
    let until=Instant::now()+Duration::from_secs(6);
    loop {
        let left=until.saturating_duration_since(Instant::now());assert!(!left.is_zero(),"View deadline");
        match rx.recv_timeout(left).expect("actor reply") {
            DirectoryUpdate::View(v) if predicate(&v)=>return v,
            DirectoryUpdate::Error{message,..}=>panic!("actor error: {message}"),_=>{}
        }
    }
}
fn held_actor(reverse:bool) {
    use std::sync::{Condvar,Mutex};
    struct Release(Arc<(Mutex<bool>,Condvar)>);
    impl Release {fn release(&self){*self.0.0.lock().unwrap()=true;self.0.1.notify_all();}}
    impl Drop for Release {fn drop(&mut self){self.release();}}
    struct Close<'a>(&'a Client,u64);
    impl Drop for Close<'_>{fn drop(&mut self){let _=self.0.send(Command::Close(self.1));}}
    // Future native test requires the controller's explicitly owned fixture root.
    let base=PathBuf::from(std::env::var_os("FM_CURRENT146_TEST_ROOT").expect("owned fixture root required"));
    assert!(base.is_absolute());
    let nonce=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let base=base.join(format!("disclosure-r1-{}-{nonce}",std::process::id()));assert!(!base.exists());
    let root=base.join("root");std::fs::create_dir_all(root.join("child")).unwrap();
    std::fs::write(root.join("child/leaf.txt"),b"owned R1").unwrap();
    let client=Client::start(base.join("cache")).unwrap();
    let t=Ticket{session:27601,lane:Lane::Directory,generation:1};let _close=Close(&client,t.session);
    let(tx,rx)=mpsc::sync_channel(RESPONSE_QUEUE);
    client.send(Command::Open{ticket:t,path:root,expected:None,cancel:Cancel::default(),reply:tx}).unwrap();
    let initial=view(&rx,|v|v.ticket==t&&v.rows==1&&!matches!(v.state,LoadState::Loading|LoadState::Unknown));
    let row=initial.cached_rows.iter().find(|(_,r)|r.entry.name=="child").unwrap().1.id;
    let(entered,gate)=crate::io_pool::block_test_scan_result(t,row);let release=Release(gate);
    let cancel=Cancel::default();let(reply,done)=mpsc::sync_channel(1);
    client.send(Command::ExpandObserved{ticket:t,row,how:Expansion::One,cancel:cancel.clone(),reply}).unwrap();
    entered.recv_timeout(Duration::from_secs(5)).expect("real result withheld");
    let loading=view(&rx,|v|v.ticket==t&&v.memory_revision==initial.memory_revision+1&&v.state==LoadState::Loading);
    assert!(!loading.cached_rows.iter().find(|(_,r)|r.id==row).unwrap().1.expanded);
    assert_eq!(done.try_recv(),Err(mpsc::TryRecvError::Empty),"accepted version is not completion");
    if reverse {
        // Exact UI route: original token cancelled, Collapse producer selected.
        cancel.cancel();let(reply,collapsed)=mpsc::sync_channel(1);
        client.send(Command::ExpandObserved{ticket:t,row,how:Expansion::Collapse,cancel:Cancel::default(),reply}).unwrap();
        release.release();
        let v=view(&rx,|v|v.ticket==t&&v.memory_revision==loading.memory_revision+1);
        assert!(!v.cached_rows.iter().find(|(_,r)|r.id==row).unwrap().1.expanded);
        assert_eq!(collapsed.recv_timeout(Duration::from_secs(2)).unwrap(),v.revision);
        assert_eq!(done.try_recv(),Err(mpsc::TryRecvError::Disconnected));
        assert_eq!(v.rows,1,"cancelled old result cannot reopen hidden membership");
    } else {
        release.release();
        let v=view(&rx,|v|v.ticket==t&&v.cached_rows.iter().any(|(_,r)|r.id==row&&r.expanded));
        assert_eq!(v.memory_revision,loading.memory_revision,"completion uses SAME accepted memory revision");
        assert_eq!(done.recv_timeout(Duration::from_secs(2)).unwrap(),v.revision);
    }
}
#[test]
fn actual_actor_loading_reversal_reaches_collapse_and_cancels_old_result(){held_actor(true);}
#[test]
fn actual_actor_legal_completion_uses_same_memory_revision(){held_actor(false);}

