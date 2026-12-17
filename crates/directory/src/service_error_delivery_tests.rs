use super::*;
// These fixtures have legacy PendingOpen values, no prepared capability.
fn promote_legacy_fixture_waiting_roots(reads:&mut Reads){
    #[cfg(all(windows,feature="experimental-compact-index"))]
    {let queue=Arc::new(std::sync::Mutex::new(QueuedOpens::default()));promote_waiting_roots(reads,&queue);}
    #[cfg(not(all(windows,feature="experimental-compact-index")))]
    promote_waiting_roots(reads);
}


#[test]
fn root_error_delivery_retries_full_mailbox_without_losing_native_message_or_ticket() {
    let (reply,rx)=mpsc::sync_channel(1);
    let ticket=Ticket{session:431,lane:Lane::Directory,generation:7};
    reply.try_send(DirectoryUpdate::Error{ticket,message:"occupied mailbox fixture".into()}).unwrap();
    let original="root.inspect: C:/owned/root: controlled native failure [raw_os_error=Some(5)]".to_owned();
    let mut open=PendingOpen{predecessor:None,id:0,ticket,path:"C:/owned/root".into(),expected:None,
        cancel:Cancel::default(),reply,deferred:vec![],pending_error:Some((19,original.clone()))};
    assert!(!retry_root_error(&mut open,true));
    assert_eq!(open.pending_error.as_ref(),Some(&(19,original.clone())));
    assert!(matches!(rx.try_recv().unwrap(),DirectoryUpdate::Error{message,..} if message=="occupied mailbox fixture"));
    assert!(!retry_root_error(&mut open,false));
    assert!(open.pending_error.is_none());
    match rx.try_recv().unwrap() {
        DirectoryUpdate::Error{ticket:actual,message}=>{assert_eq!(actual,ticket);assert_eq!(message,original);},
        _=>panic!("expected the original pending failure"),
    }
    assert!(!retry_root_error(&mut open,false));
    assert!(matches!(rx.try_recv(),Err(mpsc::TryRecvError::Empty)));
}

#[test]
fn root_error_delivery_releases_disconnected_pending_response_without_blocking() {
    let (reply,rx)=mpsc::sync_channel(1);
    let ticket=Ticket{session:432,lane:Lane::Directory,generation:2};
    reply.try_send(DirectoryUpdate::Error{ticket,message:"occupied mailbox fixture".into()}).unwrap();
    let mut open=PendingOpen{predecessor:None,id:0,ticket,path:"C:/owned/root".into(),expected:None,
        cancel:Cancel::default(),reply,deferred:vec![],pending_error:Some((20,"native failure fixture".into()))};
    assert!(!retry_root_error(&mut open,true));
    drop(rx);
    assert!(retry_root_error(&mut open,false),"actor must release this dormant logical-root slot");
    assert!(open.pending_error.is_none());
}

const INSTALL_FAILURE: &str = "owned cache installation refused";

fn install_fixture() -> (PathBuf, Reads, Catalog, Entry) {
    let nonce=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let base=std::env::temp_dir().join(format!("fm-r34-install-error-{}-{nonce}",std::process::id()));
    assert!(!base.exists());
    let root=base.join("root");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("keep.txt"),b"owned install failure fixture").unwrap();
    let entry=fm_platform_windows::inspect(&root).unwrap();
    let lease=Arc::new(CacheLease::open(&base.join("cache")).unwrap());
    let catalog=Catalog::open(&lease.cache.join("catalog-v2.sqlite")).unwrap();
    let control=rusqlite::Connection::open(lease.cache.join("catalog-v2.sqlite")).unwrap();
    control.pragma_update(None,"journal_mode","PERSIST").unwrap();
    control.execute_batch("CREATE TRIGGER owned_install_failure BEFORE INSERT ON panel BEGIN SELECT RAISE(ABORT,'owned cache installation refused'); END;").unwrap();
    drop(control);
    let reads=Reads {browse_ready:None,alphabet:Default::default(),resolution:Default::default(),pool:IoPool::new(),opens:HashMap::new(),provisional_opens:HashMap::new(),
        waiting:Default::default(),cache:lease.cache.clone(),lease,next_stage:0};
    // Local bindings in callers drop Catalog before Reads releases its owned cache.
    // The source fixture is retained, never recursively removed by this test.
    (base,reads,catalog,entry)
}

fn installing(ticket:Ticket, entry:&Entry, reply:SyncSender<DirectoryUpdate>) -> PendingOpen {
    PendingOpen {predecessor:None,id:71,ticket,path:entry.file.path.clone(),expected:Some(entry.file.id),
        cancel:Cancel::default(),reply,pending_error:None,
        deferred:vec![Command::Options {ticket,query_generation:19,
            options:ViewOptions {filter:"keep.txt".into(),..Default::default()}}.into()]}
}

#[test]
fn install_panel_full_mailbox_retains_actual_cache_failure_and_refresh_reinstalls() {
    let (base,mut reads,mut catalog,entry)=install_fixture();
    let (reply,rx)=mpsc::sync_channel(1);
    let ticket=Ticket {session:441,lane:Lane::Directory,generation:2};
    reply.try_send(DirectoryUpdate::Error {ticket,message:"occupied install mailbox".into()}).unwrap();
    let mut panels=HashMap::new();let mut watcher=None;let mut watched=HashMap::new();let mut watch_health=false;
    assert!(install_panel(installing(ticket,&entry,reply),entry.clone(),&mut catalog,&mut panels,
        &mut watcher,&mut watched,&mut watch_health,&mut reads).is_empty());
    assert!(panels.is_empty());assert!(reads.opens.is_empty());assert_eq!(reads.waiting.len(),1);
    let failed=&reads.waiting[&ticket.session];
    assert_eq!(failed.ticket,ticket);assert_eq!(failed.id,0);assert!(failed.cancel.is_cancelled());
    assert_eq!(failed.pending_error,Some((71,INSTALL_FAILURE.into())));
    assert_eq!(failed.deferred.len(),1,"failed installation must retain logical view options");
    assert!(matches!(rx.try_recv().unwrap(),DirectoryUpdate::Error {message,..} if message=="occupied install mailbox"));
    promote_legacy_fixture_waiting_roots(&mut reads);
    assert!(matches!(rx.try_recv().unwrap(),DirectoryUpdate::Error {ticket:actual,message} if actual==ticket&&message==INSTALL_FAILURE));
    assert!(reads.waiting[&ticket.session].pending_error.is_none());
    let next=Ticket {generation:3,..ticket};
    handle(Command::Refresh {ticket:next,cancel:Cancel::default()},&mut catalog,&mut panels,
        &mut watcher,&mut watched,&mut watch_health,&mut reads);
    let restarted=&reads.waiting[&ticket.session];
    assert_eq!(restarted.ticket,next);assert!(!restarted.cancel.is_cancelled());
    let control=rusqlite::Connection::open(reads.cache.join("catalog-v2.sqlite")).unwrap();
    control.pragma_update(None,"journal_mode","PERSIST").unwrap();
    control.execute_batch("DROP TRIGGER owned_install_failure;").unwrap();drop(control);
    let open=reads.waiting.remove(&ticket.session).unwrap();
    let deferred=install_panel(open,entry,&mut catalog,&mut panels,&mut watcher,&mut watched,&mut watch_health,&mut reads);
    for command in deferred {handle(command,&mut catalog,&mut panels,&mut watcher,&mut watched,&mut watch_health,&mut reads);}
    assert_eq!(panels[&ticket.session].ticket,next);
    assert_eq!(panels[&ticket.session].query_generation,19);
    assert!(reads.waiting.is_empty());
    handle(Command::Close(ticket.session),&mut catalog,&mut panels,&mut watcher,&mut watched,&mut watch_health,&mut reads);
    assert!(panels.is_empty());assert!(watched.is_empty());
    assert_eq!(std::fs::read(base.join("root/keep.txt")).unwrap(),b"owned install failure fixture");
}

#[test]
fn install_panel_failure_rebind_and_close_supersede_the_full_mailbox_error() {
    let (base,mut reads,mut catalog,entry)=install_fixture();
    let (reply,rx)=mpsc::sync_channel(1);
    let ticket=Ticket {session:442,lane:Lane::Directory,generation:5};
    reply.try_send(DirectoryUpdate::Error {ticket,message:"occupied install mailbox".into()}).unwrap();
    let mut panels=HashMap::new();let mut watcher=None;let mut watched=HashMap::new();let mut watch_health=false;
    install_panel(installing(ticket,&entry,reply),entry.clone(),&mut catalog,&mut panels,
        &mut watcher,&mut watched,&mut watch_health,&mut reads);
    assert!(reads.waiting[&ticket.session].pending_error.is_some());
    let target=base.join("rebound");std::fs::create_dir(&target).unwrap();
    let bound=fm_platform_windows::locate(&target).unwrap();
    let next=Ticket {generation:6,..ticket};
    handle(Command::Rebind {ticket:next,previous:entry.file.clone(),bound:bound.clone(),cancel:Cancel::default()},
        &mut catalog,&mut panels,&mut watcher,&mut watched,&mut watch_health,&mut reads);
    let current=&reads.waiting[&ticket.session];
    assert_eq!(current.ticket,next);assert_eq!(current.path,bound.path);assert_eq!(current.expected,Some(bound.id));
    assert!(current.pending_error.is_none());assert!(!current.cancel.is_cancelled());
    handle(Command::Close(ticket.session),&mut catalog,&mut panels,&mut watcher,&mut watched,&mut watch_health,&mut reads);
    assert!(reads.waiting.is_empty());assert!(reads.opens.is_empty());assert!(panels.is_empty());
    assert!(matches!(rx.try_recv().unwrap(),DirectoryUpdate::Error {message,..} if message=="occupied install mailbox"));
    promote_legacy_fixture_waiting_roots(&mut reads);
    // Close drops the PendingOpen that owns the last reply sender. Once the
    // occupied message is drained, require Disconnected to also detect leaked
    // senders. Any delivery, including the superseded Error, still fails.
    let released=rx.try_recv();
    assert!(matches!(&released,Err(mpsc::TryRecvError::Disconnected)),
        "Close must release the last sender without an old response: {released:?}");
}

#[test]
fn install_panel_actual_failure_releases_disconnected_admission_slots() {
    for disconnect_before in [true,false] {
        let (_base,mut reads,mut catalog,entry)=install_fixture();
        let (reply,rx)=mpsc::sync_channel(1);let mut receiver=Some(rx);
        let ticket=Ticket {session:443,lane:Lane::Directory,generation:7};
        reply.try_send(DirectoryUpdate::Error {ticket,message:"occupied install mailbox".into()}).unwrap();
        if disconnect_before {drop(receiver.take());}
        let mut panels=HashMap::new();let mut watcher=None;let mut watched=HashMap::new();let mut watch_health=false;
        install_panel(installing(ticket,&entry,reply),entry,&mut catalog,&mut panels,
            &mut watcher,&mut watched,&mut watch_health,&mut reads);
        assert_eq!(reads.waiting.len(),if disconnect_before {0}else{1});
        drop(receiver.take());promote_legacy_fixture_waiting_roots(&mut reads);
        assert!(reads.waiting.is_empty());assert!(reads.opens.is_empty());assert!(panels.is_empty());
    }
}
