//! Owned actor only; source files and cache retained as evidence, no old index.
use super::*;
fn fixture()->(std::path::PathBuf,Client,Ticket,mpsc::Receiver<DirectoryUpdate>,Cancel){
 let nonce=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
 let base=std::env::temp_dir().join(format!("fm-local-subtree-{}-{nonce}",std::process::id()));assert!(!base.exists());
 let root=base.join("source");std::fs::create_dir_all(root.join("branch/deep/unopened")).unwrap();
 std::fs::write(root.join("needle-root.txt"),b"owned").unwrap();std::fs::write(root.join("branch/deep/unopened/needle-deep.txt"),b"owned").unwrap();std::fs::write(root.join("branch/deep/not-a-match.txt"),b"owned").unwrap();
 let client=Client::start(base.join("cache")).unwrap();let ticket=Ticket{session:97001,lane:Lane::Directory,generation:1};let(tx,rx)=mpsc::sync_channel(128);let cancel=Cancel::default();
 client.send(Command::Open{ticket,path:root.clone(),expected:Some(fm_platform_windows::locate(&root).unwrap().id),cancel:cancel.clone(),reply:tx}).unwrap();
 terminal(&rx,ticket,0);(root,client,ticket,rx,cancel)
}
fn terminal(rx:&mpsc::Receiver<DirectoryUpdate>,ticket:Ticket,q:u64)->ViewSummary{let end=Instant::now()+Duration::from_secs(20);loop{assert!(Instant::now()<end,"owned subtree did not settle");match rx.recv_timeout(Duration::from_millis(50)){Ok(DirectoryUpdate::View(v))if v.ticket==ticket&&v.query_generation==q&&!matches!(v.state,LoadState::Loading|LoadState::Unknown)=>return v,Ok(DirectoryUpdate::Error{message,..})=>panic!("{message}"),_=>{}}}}
fn names(c:&Client,rx:&mpsc::Receiver<DirectoryUpdate>,v:&ViewSummary)->Vec<String>{c.send(Command::Page{ticket:v.ticket,revision:v.revision,start:0}).unwrap();let end=Instant::now()+Duration::from_secs(10);loop{assert!(Instant::now()<end);if let Ok(DirectoryUpdate::Page{ticket,revision,query_generation,rows,..})=rx.recv_timeout(Duration::from_millis(50)){if ticket==v.ticket&&revision==v.revision&&query_generation==v.query_generation{return rows.into_iter().map(|r|r.entry.name).collect()}}}}
fn options(subtree:bool)->ViewOptions{ViewOptions{query:Some("needle".into()),query_subtree:subtree,..Default::default()}}
#[test]fn uncached_subtree_is_scanned_and_only_matching_rows_are_projected(){let(_root,c,t,rx,_cancel)=fixture();c.send(Command::Options{ticket:t,query_generation:1,options:options(true)}).unwrap();let v=terminal(&rx,t,1);assert_eq!(v.state,LoadState::Complete);let mut got=names(&c,&rx,&v);got.sort();assert_eq!(got,vec!["needle-deep.txt","needle-root.txt"]);assert_eq!(v.rows,2);c.send(Command::Close(t.session)).unwrap();}
#[test]fn directory_subtree_directory_remain_separate_scopes(){let(_root,c,t,rx,_cancel)=fixture();for(q,subtree,wanted)in[(1,false,1),(2,true,2),(3,false,1)]{c.send(Command::Options{ticket:t,query_generation:q,options:options(subtree)}).unwrap();let v=terminal(&rx,t,q);assert_eq!(v.state,LoadState::Complete);assert_eq!(names(&c,&rx,&v).len(),wanted);}c.send(Command::Close(t.session)).unwrap();}
#[test]fn cancelled_subtree_cannot_report_complete(){let(_root,c,t,rx,cancel)=fixture();cancel.cancel();c.send(Command::Options{ticket:t,query_generation:1,options:options(true)}).unwrap();let v=terminal(&rx,t,1);assert!(!matches!(v.state,LoadState::Complete|LoadState::Empty));c.send(Command::Close(t.session)).unwrap();}

#[test]
fn no_name_match_is_scoped_and_does_not_hide_the_next_deep_hit() {
    let (_root, client, ticket, rx, _cancel) = fixture();
    let mut opts = options(true);
    opts.query = Some("不存在的文件".into());
    client.send(Command::Options { ticket, query_generation: 1, options: opts.clone() }).unwrap();
    let v = terminal(&rx, ticket, 1);
    assert_eq!((v.total, v.issues, v.unknown), (0, 0, 0));
    assert_eq!(v.state, LoadState::Complete);
    opts.query = Some("NEEDLE-DEEP".into());
    client.send(Command::Options { ticket, query_generation: 2, options: opts }).unwrap();
    let v = terminal(&rx, ticket, 2);
    assert_eq!(names(&client, &rx, &v), vec!["needle-deep.txt"]);
    client.send(Command::Close(ticket.session)).unwrap();
}

#[test]
fn failed_child_does_not_certify_an_empty_query() {
    let (root, client, ticket, rx, _cancel) = fixture();
    let fault = crate::io_pool::fail_test_scan(root.join("branch/deep"));
    let mut opts = options(true);
    opts.query = Some("not-present".into());
    client.send(Command::Options { ticket, query_generation: 1, options: opts }).unwrap();
    let v = terminal(&rx, ticket, 1);
    fault.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(!matches!(v.state, LoadState::Complete | LoadState::Empty));
    client.send(Command::Close(ticket.session)).unwrap();
}

struct ScanRelease(Option<std::sync::Arc<(std::sync::Mutex<bool>,std::sync::Condvar)>>);
impl Drop for ScanRelease{fn drop(&mut self){if let Some(g)=self.0.take(){*g.0.lock().unwrap_or_else(|p|p.into_inner())=true;g.1.notify_all();}}}
fn mode(root:&std::path::Path,recursive:bool){let end=Instant::now()+Duration::from_secs(10);loop{if crate::watch::test_requested_mode(root)==Some((recursive,true)){return}assert!(Instant::now()<end,"native watch mode did not settle");thread::sleep(Duration::from_millis(20));}}
#[test]fn leaving_subtree_releases_its_recursive_native_interest(){let(root,c,t,rx,_cancel)=fixture();c.send(Command::Options{ticket:t,query_generation:1,options:options(true)}).unwrap();let v=terminal(&rx,t,1);assert_eq!(v.state,LoadState::Complete);mode(&root,true);c.send(Command::Options{ticket:t,query_generation:2,options:options(false)}).unwrap();let v=terminal(&rx,t,2);assert_eq!(v.state,LoadState::Complete);mode(&root,false);assert_eq!(names(&c,&rx,&v),vec!["needle-root.txt"]);c.send(Command::Close(t.session)).unwrap();}
#[test]fn cancelling_started_subtree_never_commits_late_io_as_complete(){let(root,c,t,rx,cancel)=fixture();let(entered,g)=crate::io_pool::block_test_scan(root.join("branch/deep"));let release=ScanRelease(Some(g));c.send(Command::Options{ticket:t,query_generation:1,options:options(true)}).unwrap();entered.recv_timeout(Duration::from_secs(10)).expect("subtree native job actually entered");cancel.cancel();drop(release);let v=terminal(&rx,t,1);assert!(!matches!(v.state,LoadState::Complete|LoadState::Empty));c.send(Command::Close(t.session)).unwrap();}
#[test]fn injected_read_refusal_is_not_a_complete_subtree(){let(root,c,t,rx,_cancel)=fixture();let fault=crate::io_pool::fail_test_scan(root.join("branch/deep"));c.send(Command::Options{ticket:t,query_generation:1,options:options(true)}).unwrap();fault.recv_timeout(Duration::from_secs(10)).expect("owned synthetic refusal reached actual IO queue");let v=terminal(&rx,t,1);assert!(!matches!(v.state,LoadState::Complete|LoadState::Empty));assert!(!names(&c,&rx,&v).iter().any(|n|n=="needle-deep.txt"));c.send(Command::Close(t.session)).unwrap();}
#[test]fn owned_junction_is_not_followed_outside_requested_root(){use std::os::windows::process::CommandExt;let(root,c,t,rx,_cancel)=fixture();let outside=root.parent().unwrap().join("outside");std::fs::create_dir(&outside).unwrap();std::fs::write(outside.join("needle-outside.txt"),b"owned outside requested source").unwrap();let link=root.join("escape-junction");let made=std::process::Command::new("cmd.exe").args(["/D","/C","mklink","/J"]).arg(&link).arg(&outside).creation_flags(0x08000000).output().unwrap();assert!(made.status.success(),"owned normal-token junction setup failed; no privilege retry");c.send(Command::Options{ticket:t,query_generation:1,options:options(true)}).unwrap();let v=terminal(&rx,t,1);assert!(!matches!(v.state,LoadState::Complete|LoadState::Empty));assert!(!names(&c,&rx,&v).iter().any(|n|n=="needle-outside.txt"));c.send(Command::Close(t.session)).unwrap();}

#[test]
fn folder_filter_reorders_and_clears_without_cancelling_the_live_ticket() {
    let (_root, client, ticket, rx, _cancel) = fixture();
    let mut opts = options(true);
    let mut detail = SearchSnapshot::default();
    detail.conditions.extensions = "txt".into();
    for (generation, sort) in [SortKey::Name, SortKey::Size, SortKey::Modified, SortKey::Type, SortKey::Name]
        .into_iter().enumerate() {
        let generation = generation as u64 + 1;
        opts.sort = sort;
        opts.descending = generation == 5;
        detail.sort = sort.id().into();
        detail.descending = opts.descending;
        opts.search = Some(detail.clone());
        client.send(Command::Options {ticket, query_generation:generation, options:opts.clone()}).unwrap();
        let v = terminal(&rx,ticket,generation);
        assert_eq!(v.state, LoadState::Complete);
        assert_eq!(v.total, 2);
        let rows = names(&client,&rx,&v);
        assert_eq!(rows.len(),2);
        if generation == 5 {assert_eq!(rows[0],"needle-root.txt");}
    }
    detail.conditions.extensions = "pdf".into();
    opts.search = Some(detail);
    client.send(Command::Options{ticket,query_generation:6,options:opts}).unwrap();
    let v = terminal(&rx,ticket,6);
    assert_eq!(v.total,0);
    assert!(matches!(v.state,LoadState::Empty|LoadState::Complete));
    client.send(Command::Options{ticket,query_generation:7,options:options(true)}).unwrap();
    let v=terminal(&rx,ticket,7);
    assert_eq!(names(&client,&rx,&v).len(),2);
    client.send(Command::Close(ticket.session)).unwrap();
}
