use super::*;
struct Release(Arc<(std::sync::Mutex<bool>,std::sync::Condvar)>);
impl Drop for Release {fn drop(&mut self){*self.0.0.lock().unwrap()=true;self.0.1.notify_all();}}
fn view(rx:&Receiver<DirectoryUpdate>,accept:impl Fn(&ViewSummary)->bool)->ViewSummary {
    let deadline=Instant::now()+Duration::from_secs(6);let mut last=None;
    loop {match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Err(error)=>panic!("expansion test deadline: {error:?}; last View (rows,state,pending,failed,unknown,memory_revision,revision,query_generation)={last:?}"),
        Ok(DirectoryUpdate::View(v))=>{last=Some((v.rows,v.state.clone(),v.metadata.pending,v.metadata.failed,v.unknown,v.memory_revision,v.revision,v.query_generation));if accept(&v){return v;}},
        Ok(DirectoryUpdate::Error{message,..})=>panic!("{message}"),_=>{}
    }}
}
#[test]
fn changing_sort_during_speculation_admits_the_new_first_branch() {
    let base=std::env::temp_dir().join(format!("fm-frontier-sort-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    for name in ["a","b","c","d","e"] {
        std::fs::create_dir_all(base.join("root").join(name)).unwrap();
        std::fs::write(base.join("root").join(name).join("leaf.txt"),b"owned sort fixture").unwrap();
    }
    let client=Client::start(base.join("cache")).unwrap();let(reply,rx)=mpsc::sync_channel(RESPONSE_QUEUE);
    let ticket=Ticket{session:78,lane:Lane::Directory,generation:1};
    client.send(Command::Open{ticket,path:base.join("root"),expected:None,cancel:Cancel::default(),reply}).unwrap();
    let opened=view(&rx,|v|v.rows==5&&v.state==LoadState::Complete);
    let(started,gate)=crate::io_pool::block_test_scan(base.join("root/a"));let release=Release(gate);
    client.send(Command::Expand{ticket,row:opened.root,how:Expansion::All,cancel:Cancel::default()}).unwrap();
    started.recv_timeout(Duration::from_secs(3)).unwrap();
    client.send(Command::Options{ticket,query_generation:1,options:ViewOptions{descending:true,..Default::default()}}).unwrap();
    let first=view(&rx,|v|v.query_generation==1&&v.cached_rows.iter().any(|(_,r)|r.entry.file.path==base.join("root/e/leaf.txt")));
    assert!(first.cached_rows.iter().all(|(_,r)|r.entry.file.path!=base.join("root/a/leaf.txt")));
    drop(release);view(&rx,|v|v.rows==10&&v.state==LoadState::Complete);
    client.send(Command::Close(78)).unwrap();
}
#[test]
fn later_completed_sibling_does_not_publish_before_visible_frontier() {
    let base=std::env::temp_dir().join(format!("fm-visible-frontier-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    std::fs::create_dir_all(base.join("root/a/deep")).unwrap();std::fs::create_dir_all(base.join("root/b")).unwrap();
    std::fs::write(base.join("root/a/deep/leaf.txt"),b"owned a").unwrap();
    std::fs::write(base.join("root/b/leaf.txt"),b"owned b").unwrap();
    let client=Client::start(base.join("cache")).unwrap();let(reply,rx)=mpsc::sync_channel(RESPONSE_QUEUE);
    let ticket=Ticket{session:77,lane:Lane::Directory,generation:1};
    client.send(Command::Open{ticket,path:base.join("root"),expected:None,cancel:Cancel::default(),reply}).unwrap();
    let opened=view(&rx,|v|v.rows==2&&v.state==LoadState::Complete);
    let b=opened.cached_rows.iter().find(|(_,r)|r.entry.file.path==base.join("root/b")).unwrap().1.id;
    let(a_started,a_gate)=crate::io_pool::block_test_scan(base.join("root/a"));let a=Release(a_gate);
    let(b_ready,b_gate)=crate::io_pool::block_test_scan_result(ticket,b);let b_release=Release(b_gate);
    client.send(Command::Expand{ticket,row:opened.root,how:Expansion::All,cancel:Cancel::default()}).unwrap();
    a_started.recv_timeout(Duration::from_secs(3)).expect("first branch did not start");
    b_ready.recv_timeout(Duration::from_secs(3)).expect("background sibling did not finish concurrently");
    drop(b_release);
    let until=Instant::now()+Duration::from_millis(200);
    while Instant::now()<until {
        if let Ok(DirectoryUpdate::View(v))=rx.recv_timeout(Duration::from_millis(10)) {
            assert_eq!(v.rows,2,"lower sibling became visible before the blocked first branch");
            assert!(v.cached_rows.iter().all(|(_,r)|r.depth==0));
        }
    }
    drop(a);
    let complete=view(&rx,|v|v.rows==5&&v.state==LoadState::Complete);
    assert_eq!(complete.unknown,0);client.send(Command::Close(77)).unwrap();
}
#[test]
fn blocked_siblings_run_concurrently_and_late_results_cannot_undo_collapse() {
    let base=std::env::temp_dir().join(format!("fm-expand-concurrent-{}",std::process::id()));
    assert!(!base.exists());
    for name in ["a","b","c","d"] {
        std::fs::create_dir_all(base.join("root").join(name)).unwrap();
        std::fs::write(base.join("root").join(name).join("leaf.txt"),b"owned fixture").unwrap();
    }
    let client=Client::start(base.join("cache")).unwrap();let(reply,rx)=mpsc::sync_channel(RESPONSE_QUEUE);
    let ticket=Ticket{session:1,lane:Lane::Directory,generation:1};
    client.send(Command::Open{ticket,path:base.join("root"),expected:None,cancel:Cancel::default(),reply}).unwrap();
    let opened=view(&rx,|v|v.rows==4&&v.state==LoadState::Complete);
    let (a_started,a_gate)=crate::io_pool::block_test_scan(base.join("root/a"));
    let (b_started,b_gate)=crate::io_pool::block_test_scan(base.join("root/b"));
    let a=Release(a_gate);let b=Release(b_gate);
    client.send(Command::Expand{ticket,row:opened.root,how:Expansion::All,cancel:Cancel::default()}).unwrap();
    a_started.recv_timeout(Duration::from_secs(3)).expect("first sibling not admitted");
    b_started.recv_timeout(Duration::from_secs(3)).expect("a blocked sibling serialized the entire panel");
    client.send(Command::Expand{ticket,row:opened.root,how:Expansion::Collapse,cancel:Cancel::default()}).unwrap();
    // Native watch delivery may truthfully keep Loading until these deliberately
    // blocked reads return. Require this collapse command to be acknowledged,
    // then release I/O before waiting for a complete generation.
    let collapsed=view(&rx,|v|v.rows==4&&v.memory_revision==opened.memory_revision+2);
    assert!(matches!(collapsed.state,LoadState::Complete|LoadState::Loading));
    assert!(collapsed.cached_rows.iter().all(|(_,row)|!row.expanded));
    drop(a);drop(b);
    let until=Instant::now()+Duration::from_millis(150);
    while Instant::now()<until {
        if let Ok(DirectoryUpdate::View(v))=rx.recv_timeout(Duration::from_millis(10)) {
            assert_eq!(v.rows,4,"a cancelled generation published descendants after collapse");
            assert!(!matches!(v.state,LoadState::Failed(_)));
        }
    }
    client.send(Command::Expand{ticket,row:opened.root,how:Expansion::All,cancel:Cancel::default()}).unwrap();
    let expanded=view(&rx,|v|v.rows==8&&v.state==LoadState::Complete);assert_eq!(expanded.unknown,0);
    client.send(Command::Close(1)).unwrap();
    // Retain this tiny owned fixture; no user data or foreground input is involved.
}

#[test]
fn cached_reexpansion_and_exact_sort_preserve_complete_membership() {
    eprintln!("cached_reexpansion stage=fixture-start");let base=std::env::temp_dir().join(format!("fm-expand-sort-recovery-{}",std::process::id()));
    assert!(!base.exists());std::fs::create_dir_all(base.join("root/nested")).unwrap();
    // More than one visible page leaves genuine offscreen snapshot metadata pending.
    for n in 0..160 {std::fs::write(base.join(format!("root/nested/file-{n:03}.txt")),b"owned metadata fixture").unwrap();}
    let client=Client::start(base.join("cache")).unwrap();let(reply,rx)=mpsc::sync_channel(RESPONSE_QUEUE);
    let ticket=Ticket{session:1,lane:Lane::Directory,generation:1};
    client.send(Command::Open{ticket,path:base.join("root"),expected:None,cancel:Cancel::default(),reply}).unwrap();
    let opened=view(&rx,|v|v.rows==1&&v.state==LoadState::Complete);eprintln!("cached_reexpansion stage=opened");
    let expand=|how|client.send(Command::Expand{ticket,row:opened.root,how,cancel:Cancel::default()}).unwrap();
    expand(Expansion::All);view(&rx,|v|v.rows==161&&v.state==LoadState::Complete);eprintln!("cached_reexpansion stage=first-complete");
    expand(Expansion::Collapse);view(&rx,|v|v.rows==1&&v.state==LoadState::Complete);eprintln!("cached_reexpansion stage=collapsed");
    expand(Expansion::All);let cached=view(&rx,|v|v.rows==161&&v.state==LoadState::Complete);eprintln!("cached_reexpansion stage=reopened-complete");
    // Native enumeration can already provide all metadata on this machine.
    // Do not require an unresolved state that is not part of the contract.
    // exact_sort_recovery_does_not_reopen_a_user_collapsed_directory below
    // separately gates and proves an actual recovery read.
    assert_eq!(cached.rows,161);assert_eq!(cached.metadata.failed,0);
    let options=ViewOptions{sort:SortKey::Size,..Default::default()};
    client.send(Command::Options{ticket,query_generation:1,options}).unwrap();eprintln!("cached_reexpansion stage=exact-requested");
    let exact=view(&rx,|v|v.query_generation==1&&v.rows==161&&v.metadata.pending==0&&v.state==LoadState::Complete);
    assert_eq!(exact.metadata.failed,0);client.send(Command::Close(1)).unwrap();
}


#[test]
fn exact_sort_recovery_does_not_reopen_a_user_collapsed_directory() {
    let base=std::env::temp_dir().join(format!("fm-collapsed-sort-intent-{}",std::process::id()));
    assert!(!base.exists());std::fs::create_dir_all(base.join("root/nested")).unwrap();
    for n in 0..160 {std::fs::write(base.join(format!("root/nested/file-{n:03}.txt")),b"owned collapsed sort").unwrap();}
    let client=Client::start(base.join("cache")).unwrap();let(reply,rx)=mpsc::sync_channel(RESPONSE_QUEUE);
    let ticket=Ticket{session:1,lane:Lane::Directory,generation:1};
    client.send(Command::Open{ticket,path:base.join("root"),expected:None,cancel:Cancel::default(),reply}).unwrap();
    let opened=view(&rx,|v|v.rows==1&&v.state==LoadState::Complete);
    let expand=|how|client.send(Command::Expand{ticket,row:opened.root,how,cancel:Cancel::default()}).unwrap();
    expand(Expansion::All);view(&rx,|v|v.rows==161&&v.state==LoadState::Complete);
    expand(Expansion::Collapse);view(&rx,|v|v.rows==1&&v.state==LoadState::Complete);
    // Exact ordering still needs the uncached descendants' real handle metadata.
    // Block that read to prove the recovery runs without gaining expand intent.
    let(started,gate)=crate::io_pool::block_test_scan(base.join("root/nested"));let release=Release(gate);
    client.send(Command::Options{ticket,query_generation:1,options:ViewOptions{sort:SortKey::Size,..Default::default()}}).unwrap();
    started.recv_timeout(Duration::from_secs(3)).expect("exact-sort recovery did not read cached descendants");
    drop(release);
    let recovered=view(&rx,|v|v.query_generation==1&&v.state==LoadState::Complete);
    assert_eq!(recovered.rows,1,"metadata recovery reopened a user-collapsed directory");
    assert!(recovered.cached_rows.iter().all(|(_,row)|row.depth==0&&!row.expanded));
    let until=Instant::now()+Duration::from_millis(150);
    while Instant::now()<until {
        if let Ok(DirectoryUpdate::View(v))=rx.recv_timeout(Duration::from_millis(10)) {
            if v.query_generation==1 {assert_eq!(v.rows,1);}
        }
    }
    client.send(Command::Close(1)).unwrap();
}


#[test]
fn ordinary_root_ignores_deep_activity_and_reopening_recursion_scans_hidden_changes() {
    eprintln!("ordinary_root stage=fixture-start");let base=std::env::temp_dir().join(format!("fm-root-watch-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    std::fs::create_dir_all(base.join("root/nested")).unwrap();let deep=base.join("root/nested/file.txt");std::fs::write(&deep,b"one").unwrap();
    let client=Client::start(base.join("cache")).unwrap();let(reply,rx)=mpsc::sync_channel(RESPONSE_QUEUE);let ticket=Ticket{session:1,lane:Lane::Directory,generation:1};
    client.send(Command::Open{ticket,path:base.join("root"),expected:None,cancel:Cancel::default(),reply}).unwrap();
    let opened=view(&rx,|v|v.rows==1&&v.metadata.pending==0&&v.state==LoadState::Complete);eprintln!("ordinary_root stage=opened");
    let deep_reads=crate::nav182_actor_tests::install_count(base.join("root/nested"));
    std::fs::write(&deep,b"two - changed while ordinary").unwrap();
    let until=Instant::now()+Duration::from_millis(1300);
    while Instant::now()<until {if let Ok(DirectoryUpdate::View(v))=rx.recv_timeout(Duration::from_millis(20)) {assert_eq!(v.rows,1);assert_eq!(v.metadata.pending,0);assert!(!matches!(v.state,LoadState::Failed(_)),"ordinary view failed after native notification");}}
    // Windows can legitimately report the direct child directory's modified
    // metadata. Refreshing that visible row is valid; traversing its contents
    // in ordinary mode is not. Keep membership stable while it refreshes.
    assert_eq!(deep_reads.load(Ordering::SeqCst),0,"ordinary mode enumerated hidden descendants");
    let expand=|how|client.send(Command::Expand{ticket,row:opened.root,how,cancel:Cancel::default()}).unwrap();
    eprintln!("ordinary_root stage=noise-window-passed");
    expand(Expansion::All);view(&rx,|v|v.rows==2&&v.state==LoadState::Complete&&v.cached_rows.iter().any(|(_,r)|r.entry.file.path==deep&&r.entry.size==28));eprintln!("ordinary_root stage=first-complete");
    expand(Expansion::Collapse);view(&rx,|v|v.rows==1&&v.state==LoadState::Complete);eprintln!("ordinary_root stage=collapsed");
    std::fs::write(&deep,b"hidden-change").unwrap();eprintln!("ordinary_root stage=hidden-changed");
    expand(Expansion::All);let fresh=view(&rx,|v|v.rows==2&&v.state==LoadState::Complete&&v.cached_rows.iter().any(|(_,r)|r.entry.file.path==deep&&r.entry.size==13));
    assert!(fresh.cached_rows.iter().all(|(_,r)|r.available));client.send(Command::Close(1)).unwrap();
}
