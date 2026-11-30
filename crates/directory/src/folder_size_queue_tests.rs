//! Deterministic barriers are test-only, scoped to unique owned fixture paths.
use super::*;
use std::sync::OnceLock;
use std::collections::HashMap;
struct Hold{entered:SyncSender<()>,release:Receiver<()>}
fn holds()->&'static Mutex<HashMap<(u64,PathBuf),Hold>>{static H:OnceLock<Mutex<HashMap<(u64,PathBuf),Hold>>>=OnceLock::new();H.get_or_init(Default::default)}
pub(super) fn before_directory(id:u64,path:&std::path::Path){
    let hold=holds().lock().unwrap().remove(&(id,path.to_path_buf()));
    if let Some(hold)=hold {let _=hold.entered.try_send(());let _=hold.release.recv_timeout(Duration::from_secs(5));}
}
fn fixture(label:&str)->(LocatedFile,Vec<LocatedFile>){
    let root=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").unwrap()).join(label);
    std::fs::create_dir(&root).unwrap();let mut files=Vec::new();
    for n in 0..4{let p=root.join(format!("folder-{n}"));std::fs::create_dir(&p).unwrap();std::fs::write(p.join("owned.txt"),b"abc").unwrap();files.push(fm_platform_windows::locate(&p).unwrap());}
    (fm_platform_windows::locate(&root).unwrap(),files)
}
fn request(id:u64,files:Vec<LocatedFile>,cancel:fm_contracts::Cancel)->Request {
    Request{id,binding:Binding{ticket:fm_contracts::Ticket{session:id,lane:fm_contracts::Lane::Directory,generation:1},revision:1},mode:if files.len()==1{Mode::Single}else{Mode::Batch},directories:files,limits:Limits::default(),cancel}
}
#[test]
fn pre_cancelled_queue_job_has_owned_cancelled_reply_without_native_proofs(){
    let(_root,files)=fixture("size-pre-cancelled");let client=Client::shared().unwrap();let cancel=fm_contracts::Cancel::default();cancel.cancel();
    let(rx,proofs)=client.submit_cached(request(4501,files[..3].to_vec(),cancel),vec![]).unwrap();
    let response=rx.recv_timeout(Duration::from_secs(5)).unwrap();assert_eq!(response.id,4501);assert_eq!(response.binding.ticket.session,4501);
    assert_eq!(response.measurements.len(),3);assert!(response.measurements.iter().all(|m|m.status==Status::Cancelled));
    assert!(files[..3].iter().all(|f|proofs.get(f).is_none()),"already cancelled job acquired unnecessary native proofs");
}
#[test]
fn cancellation_between_batch_directories_skips_proofs_and_new_manual_progresses(){
    let(_root,files)=fixture("size-between-directories");let client=Client::shared().unwrap();let cancel=fm_contracts::Cancel::default();
    let(entered_tx,entered_rx)=mpsc::sync_channel(1);let(release_tx,release_rx)=mpsc::sync_channel(1);
    holds().lock().unwrap().insert((4502,files[1].path.clone()),Hold{entered:entered_tx,release:release_rx});
    let(rx,proofs)=client.submit_cached(request(4502,files[..3].to_vec(),cancel.clone()),vec![]).unwrap();
    entered_rx.recv_timeout(Duration::from_secs(5)).unwrap(); // Actual first directory has finished; second has not acquired proof.
    assert!(proofs.get(&files[0]).is_some());cancel.cancel();
    let(next,next_proofs)=client.submit_cached(request(4503,vec![files[3].clone()],fm_contracts::Cancel::default()),vec![]).unwrap();
    let start=Instant::now();release_tx.send(()).unwrap();
    let old=rx.recv_timeout(Duration::from_secs(5)).unwrap();assert_eq!(old.id,4502);
    assert_eq!(old.measurements[0].status,Status::Complete);assert_eq!(old.measurements[0].bytes,3);
    assert!(old.measurements[1..].iter().all(|m|m.status==Status::Cancelled));
    assert!(proofs.get(&files[1]).is_none()&&proofs.get(&files[2]).is_none(),"cancelled remainder must not acquire native proofs");
    let new=next.recv_timeout(Duration::from_secs(5)).unwrap();assert_eq!(new.id,4503);assert_eq!(new.binding.ticket.session,4503);
    assert_eq!(new.measurements.len(),1);assert_eq!(new.measurements[0].directory,files[3]);assert_eq!(new.measurements[0].status,Status::Complete);assert_eq!(new.measurements[0].bytes,3);
    assert!(next_proofs.get(&files[3]).is_some());
    println!("SIZE_CANCEL_HANDOFF old_completed=1 old_cancelled=2 old_new_proofs=0 new_manual_complete=1 elapsed_ms={}",start.elapsed().as_millis());
}
