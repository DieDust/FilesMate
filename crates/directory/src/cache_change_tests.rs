use super::*;
use std::collections::{BTreeSet,HashMap};
#[cfg(windows)] use std::os::windows::process::CommandExt;
type Gate=Arc<(std::sync::Mutex<bool>,std::sync::Condvar)>;
static WATCH_GATES:std::sync::OnceLock<std::sync::Mutex<HashMap<PathBuf,(mpsc::SyncSender<()>,Gate)>>> = std::sync::OnceLock::new();
static SILENT_ROOTS: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

struct SilentWatch(PathBuf);
impl SilentWatch {
    fn new(root: PathBuf) -> Self {
        SILENT_ROOTS.lock().unwrap().push(root.clone());
        Self(root)
    }
}
impl Drop for SilentWatch {
    fn drop(&mut self) {
        SILENT_ROOTS.lock().unwrap().retain(|root| root != &self.0);
    }
}
pub(super) fn suppress(paths: &[PathBuf]) -> bool {
    SILENT_ROOTS.lock().unwrap().iter().any(|root| paths.iter().any(|path| path.starts_with(root)))
}
struct Release(Gate);
impl Drop for Release{fn drop(&mut self){*self.0.0.lock().unwrap()=true;self.0.1.notify_all();}}
fn block_watch(root:PathBuf)->(mpsc::Receiver<()>,Release){
    let(tx,rx)=mpsc::sync_channel(1);let gate=Arc::new((std::sync::Mutex::new(false),std::sync::Condvar::new()));
    WATCH_GATES.get_or_init(Default::default).lock().unwrap().insert(root,(tx,gate.clone()));(rx,Release(gate))
}
pub(super) fn observe(paths:&[PathBuf]){
    let gate={let mut all=WATCH_GATES.get_or_init(Default::default).lock().unwrap();
        let key=all.keys().find(|p|paths.iter().any(|path|path.starts_with(p))).cloned();key.and_then(|p|all.remove(&p))};
    if let Some((tx,gate))=gate {let _=tx.send(());let(lock,ready)=&*gate;let mut released=lock.lock().unwrap();while !*released{released=ready.wait(released).unwrap();}}
}
fn view(rx:&Receiver<DirectoryUpdate>,accept:impl Fn(&ViewSummary)->bool)->ViewSummary{
    let until=Instant::now()+Duration::from_secs(6);let mut last=None;loop{
        match rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Err(error)=>panic!("cache audit deadline: {error:?}; last View (rows,state,pending,failed,unknown,memory_revision,revision)={last:?}"),
            Ok(DirectoryUpdate::View(v))=>{last=Some((v.rows,v.state.clone(),v.metadata.pending,v.metadata.failed,v.unknown,v.memory_revision,v.revision));if accept(&v){return v;}},
            Ok(DirectoryUpdate::Error{message,..})=>panic!("{message}"),_=>{}
        }
    }
}
fn terminal(v:&ViewSummary)->bool{!matches!(v.state,LoadState::Loading|LoadState::Unknown)}
struct Fixture{base:PathBuf,client:Client,rx:Receiver<DirectoryUpdate>,ticket:Ticket,root:RowId}
impl Fixture{
    fn new()->Self{
        static NEXT:std::sync::atomic::AtomicU64=std::sync::atomic::AtomicU64::new(0);
        let base=std::env::temp_dir().join(format!("fm-cache-watch-audit-{}-{}",std::process::id(),NEXT.fetch_add(1,Ordering::Relaxed)));
        assert!(!base.exists());std::fs::create_dir_all(base.join("root/nested")).unwrap();
        for name in ["old.txt","obsolete.txt"]{std::fs::write(base.join("root/nested").join(name),b"owned cache fixture").unwrap();}
        let client=Client::start(base.join("cache")).unwrap();let(reply,rx)=mpsc::sync_channel(RESPONSE_QUEUE);
        let ticket=Ticket{session:1,lane:Lane::Directory,generation:1};
        client.send(Command::Open{ticket,path:base.join("root"),expected:None,cancel:Cancel::default(),reply}).unwrap();
        let opened=view(&rx,|v|v.rows==1&&v.state==LoadState::Complete);
        let s=Self{base,client,rx,ticket,root:opened.root};s.expand(Expansion::All);view(&s.rx,|v|v.rows==3&&v.state==LoadState::Complete);s
    }
    fn expand(&self,how:Expansion){self.client.send(Command::Expand{ticket:self.ticket,row:self.root,how,cancel:Cancel::default()}).unwrap();}
    fn collapse(&self)->ViewSummary{self.expand(Expansion::Collapse);view(&self.rx,|v|v.rows==1&&v.state==LoadState::Complete)}
    fn current_names(&self)->BTreeSet<String>{
        let v=view(&self.rx,terminal);assert_eq!(v.state,LoadState::Complete);
        v.cached_rows.into_iter().map(|(_,r)|r.entry.name).collect()
    }
}
impl Drop for Fixture{fn drop(&mut self){let _=self.client.send(Command::Close(1));}}

#[test]
fn completed_rename_updates_the_same_row_with_no_watch_notification_or_scan() {
    let f = Fixture::new();
    let parent = f.base.join("root/nested");
    let _silent = SilentWatch::new(f.base.join("root"));
    f.expand(Expansion::All);
    let initial = view(&f.rx, |v| v.rows == 3 && v.state == LoadState::Complete);
    let old = initial.cached_rows.iter().find(|(_, row)| row.entry.name == "old.txt").unwrap().1.clone();
    let new_path = parent.join("改名后.md");
    let (started, gate) = crate::io_pool::block_test_scan(parent.clone());
    let _release = Release(gate);
    std::fs::rename(&old.entry.file.path, &new_path).unwrap();
    let new = fm_platform_windows::locate(&new_path).unwrap();
    f.client.send(Command::FileOperationChanged {
        paths: vec![parent, old.entry.file.path.clone(), new_path.clone()],
        rename: Some((old.entry.file.clone(), new)),
    }).unwrap();
    let updated = view(&f.rx, |v| v.cached_rows.iter().any(|(_, row)| row.entry.file.path == new_path));
    assert_eq!(updated.rows, initial.rows);
    assert!(!updated.cached_rows.iter().any(|(_, row)| row.entry.file == old.entry.file));
    assert!(updated.cached_rows.iter().any(|(_, row)| row.id == old.id && row.entry.name == "改名后.md"));
    assert!(started.try_recv().is_err(), "rename should publish before a directory scan");
}

#[test]
fn completed_folder_rename_relocates_expanded_rows_without_rescanning_parent() {
    let f = Fixture::new();
    let parent = f.base.join("root");
    let _silent = SilentWatch::new(parent.clone());
    f.expand(Expansion::All);
    let initial = view(&f.rx, |v| v.rows == 3 && v.state == LoadState::Complete);
    let old = &initial.cached_rows.iter().find(|(_, row)| row.entry.is_dir).unwrap().1;
    let new_path = parent.join("移动后的目录");
    let (started, gate) = crate::io_pool::block_test_scan(parent.clone());
    let _release = Release(gate);
    std::fs::rename(&old.entry.file.path, &new_path).unwrap();
    let new = fm_platform_windows::locate(&new_path).unwrap();
    f.client.send(Command::FileOperationChanged {
        paths: vec![parent, old.entry.file.path.clone(), new_path.clone()],
        rename: Some((old.entry.file.clone(), new)),
    }).unwrap();
    let updated = view(&f.rx, |v| {
        v.cached_rows.len() == 3
            && v.cached_rows.iter().all(|(_, row)| row.entry.file.path.starts_with(&new_path))
    });
    assert_eq!(updated.rows, initial.rows);
    let row_ids = |view: &ViewSummary| {
        view.cached_rows.iter().map(|(_, row)| row.id.0).collect::<BTreeSet<_>>()
    };
    assert_eq!(row_ids(&updated), row_ids(&initial));
    assert!(started.try_recv().is_err(), "renamed folder must appear before its parent is scanned");
}

#[test]
fn completed_creates_copies_moves_and_removals_refresh_without_watcher_events() {
    let f = Fixture::new();
    let root = f.base.join("root");
    let child = root.join("nested");
    let _silent = SilentWatch::new(root.clone());
    let created = child.join("new.txt");
    let copied = root.join("copy.txt");
    let moved = child.join("move.txt");
    let submit = |paths| f.client.send(Command::FileOperationChanged { paths, rename: None }).unwrap();
    let names = |present: &str, absent: &str| {
        view(&f.rx, |v| {
            let found = |name| v.cached_rows.iter().any(|(_, row)| row.entry.name == name);
            v.state == LoadState::Complete && found(present) && !found(absent)
        })
    };

    std::fs::write(&created, b"fixture").unwrap();
    submit(vec![child.clone(), created.clone()]);
    names("new.txt", "copy.txt");
    std::fs::copy(&created, &copied).unwrap();
    submit(vec![root.clone(), created.clone(), copied.clone()]);
    names("copy.txt", "move.txt");
    std::fs::rename(&copied, &moved).unwrap();
    submit(vec![child.clone(), copied, moved.clone()]);
    names("move.txt", "copy.txt");
    std::fs::remove_file(&moved).unwrap();
    submit(vec![child, moved]);
    names("new.txt", "move.txt");
}

#[test]
fn received_files_refresh_open_views_without_watcher_events() {
    let f = Fixture::new();
    let root = f.base.join("root");
    let child = root.join("nested");
    let _silent = SilentWatch::new(root.clone());
    let open = |session, path| {
        let ticket = Ticket { session, ..f.ticket };
        let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
        f.client.send(Command::Open {
            ticket, path, expected: None, cancel: Cancel::default(), reply,
        }).unwrap();
        view(&rx, terminal);
        rx
    };
    let left = open(2, child.clone());
    let right = open(3, child.clone());
    let sibling = f.base.join("elsewhere");
    std::fs::create_dir(&sibling).unwrap();
    let _quiet = SilentWatch::new(sibling.clone());
    let _other = open(4, sibling.clone());
    let (scanned, gate) = crate::io_pool::block_test_scan(sibling);
    let _release = Release(gate);

    for i in 0..24 {
        let staging = child.join(".filesmate-rx.part");
        let file = child.join(format!("接收 ({i}).txt"));
        std::fs::write(&staging, i.to_string()).unwrap();
        std::fs::rename(&staging, &file).unwrap();
        f.client.received_file(&root, &file);
    }
    for rx in [&left, &right, &f.rx] {
        let v = view(rx, |v| v.state == LoadState::Complete && v.cached_rows.iter()
            .filter(|(_, row)| row.entry.name.starts_with("接收 (")).count() == 24);
        assert!(v.cached_rows.iter().all(|(_, row)| !row.entry.name.ends_with(".part")));
    }
    assert!(scanned.try_recv().is_err(), "an unrelated folder must not reload");
    for session in 2..=4 {
        f.client.send(Command::Close(session)).unwrap();
    }
}

#[cfg(windows)]
#[test]
fn received_file_matches_differently_spelled_open_empty_folder() {
    let f = Fixture::new();
    let root = f.base.join("Empty");
    let _silent = SilentWatch::new(f.base.clone());
    std::fs::create_dir(&root).unwrap();
    let ticket = Ticket { session: 2, ..f.ticket };
    let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
    f.client.send(Command::Open {
        ticket, path: root.clone(), expected: None, cancel: Cancel::default(), reply,
    }).unwrap();
    view(&rx, |v| v.rows == 0 && terminal(v));
    let received = root.canonicalize().unwrap().with_file_name("EMPTY");
    let file = received.join("new.txt");
    std::fs::write(&file, b"data").unwrap();
    f.client.received_file(&received, &file);
    view(&rx, |v| v.rows == 1 && v.cached_rows.iter().any(|(_, row)| row.entry.name == "new.txt"));
    f.client.send(Command::Close(2)).unwrap();
}

#[test]
fn folded_unwatched_mutations_require_real_scan_before_complete(){
    let f=Fixture::new();f.collapse();let(started,gate)=crate::io_pool::block_test_scan(f.base.join("root/nested"));let release=Release(gate);
    std::fs::write(f.base.join("root/nested/new.txt"),b"owned added file").unwrap();
    std::fs::rename(f.base.join("root/nested/old.txt"),f.base.join("root/nested/renamed.txt")).unwrap();
    std::fs::remove_file(f.base.join("root/nested/obsolete.txt")).unwrap();
    f.expand(Expansion::All);started.recv_timeout(Duration::from_secs(3)).expect("unwatched folded subtree was reused without a real read");drop(release);
    assert_eq!(f.current_names(),BTreeSet::from(["nested".into(),"new.txt".into(),"renamed.txt".into()]));
}

#[test]
fn folded_directory_rename_refreshes_descendant_locations(){
    let f=Fixture::new();f.collapse();let(started,release)=block_watch(f.base.join("root"));
    std::fs::rename(f.base.join("root/nested"),f.base.join("root/relocated")).unwrap();
    started.recv_timeout(Duration::from_secs(3)).expect("directory rename notification did not arrive");
    f.expand(Expansion::All);drop(release);
    let v=view(&f.rx,terminal);assert_eq!(v.state,LoadState::Complete);
    assert!(v.cached_rows.iter().all(|(_,r)|r.entry.file.path.starts_with(f.base.join("root/relocated"))));
    assert_eq!(v.rows,3);
}

#[test]
fn explicit_refresh_after_folded_mutations_performs_real_reads(){
    let f=Fixture::new();f.collapse();let(started,gate)=crate::io_pool::block_test_scan(f.base.join("root/nested"));let release=Release(gate);
    std::fs::write(f.base.join("root/nested/new.txt"),b"owned explicit refresh").unwrap();
    f.client.send(Command::Refresh{ticket:f.ticket,cancel:Cancel::default()}).unwrap();
    f.expand(Expansion::All);started.recv_timeout(Duration::from_secs(3)).expect("explicit refresh did not read the folded subtree");drop(release);
    assert_eq!(f.current_names(),BTreeSet::from(["nested".into(),"old.txt".into(),"obsolete.txt".into(),"new.txt".into()]));
}

#[test]
fn repeated_expand_while_reopening_cannot_reuse_unwatched_hidden_snapshot(){
    eprintln!("repeated_expand stage=fixture-start");let f=Fixture::new();
    eprintln!("repeated_expand stage=fixture-ready");let collapsed=f.collapse();eprintln!("repeated_expand stage=collapsed");
    let nested=collapsed.cached_rows.iter().find(|(_,row)|row.entry.is_dir).expect("collapsed native folder row").1.id;
    std::fs::write(f.base.join("root/nested/new.txt"),b"owned hidden change").unwrap();
    let(started,gate)=crate::io_pool::block_test_scan(f.base.join("root/nested"));let release=Release(gate);
    f.expand(Expansion::All);started.recv_timeout(Duration::from_secs(3)).expect("first reopen did not scan hidden membership");
    eprintln!("repeated_expand stage=first-scan-blocked");
    let drained=crate::io_pool::observe_test_scan_drained(f.ticket,nested);
    f.expand(Expansion::All);
    let acknowledged=view(&f.rx,|v|v.memory_revision==collapsed.memory_revision+2);
    assert_eq!(acknowledged.state,LoadState::Loading,"second Expand completed while the preceding native scan still owned its IO slot");
    eprintln!("repeated_expand stage=second-expand-acknowledged");
    drop(release);drained.recv_timeout(Duration::from_secs(3)).expect("cancelled first scan did not drain after its gate was released");
    eprintln!("repeated_expand stage=cancelled-first-scan-drained");
    assert_eq!(f.current_names(),BTreeSet::from(["nested".into(),"old.txt".into(),"obsolete.txt".into(),"new.txt".into()]));
    eprintln!("repeated_expand stage=fresh-complete");
}

#[cfg(windows)]
struct DenyDirectoryRead{path:PathBuf,sid:String,active:bool}
#[cfg(windows)]
impl DenyDirectoryRead{
    fn new(path:PathBuf)->Self{
        assert!(path.starts_with(std::env::temp_dir()));
        assert!(path.components().any(|c|c.as_os_str().to_string_lossy().starts_with("fm-cache-watch-audit-")));
        let output=std::process::Command::new("whoami.exe").args(["/user","/fo","csv","/nh"]).creation_flags(0x08000000).output().unwrap();
        assert!(output.status.success());
        let text=String::from_utf8_lossy(&output.stdout);
        let sid=text.split(',').map(|s|s.trim().trim_matches('"')).find(|s|s.starts_with("S-1-")).expect("current token SID").to_string();
        let mut guard=Self{path,sid,active:false};
        guard.active=true; // Restore even if the command returns an uncertain partial failure.
        let result=std::process::Command::new("icacls.exe").arg(&guard.path).arg("/deny").arg(format!("*{}:(RD)",guard.sid)).creation_flags(0x08000000).output().unwrap();
        assert!(result.status.success(),"owned fixture read deny failed: {:?}",result);
        guard
    }
    fn restore(&mut self)->Result<(),String>{
        if !self.active{return Ok(());}
        let result=std::process::Command::new("icacls.exe").arg(&self.path).arg("/remove:d").arg(format!("*{}",self.sid)).creation_flags(0x08000000).output().map_err(|e|e.to_string())?;
        if !result.status.success(){return Err(format!("owned fixture ACL restore failed: {:?}: {:?}",self.path,result));}
        self.active=false;Ok(())
    }
}
#[cfg(windows)]
impl Drop for DenyDirectoryRead{fn drop(&mut self){if let Err(error)=self.restore(){eprintln!("{error}");}}}

#[cfg(windows)]
#[test]
fn folded_permission_revocation_reports_failure_and_explicit_retry_recovers(){
    let f=Fixture::new();f.collapse();let(started,release)=block_watch(f.base.join("root"));
    let mut denied=DenyDirectoryRead::new(f.base.join("root/nested"));
    started.recv_timeout(Duration::from_secs(3)).expect("security change notification did not arrive");
    f.expand(Expansion::All);drop(release);
    let failed=view(&f.rx,terminal);
    assert!(matches!(failed.state,LoadState::Failed(_)|LoadState::Partial(_)),"revoked directory was served as complete: {:?}",failed.state);
    assert!(failed.issues>0);assert!(failed.rows>0,"failed enumeration must retain known membership rather than pretend it is empty");
    denied.restore().unwrap();
    f.client.send(Command::Refresh{ticket:f.ticket,cancel:Cancel::default()}).unwrap();
    let restored=view(&f.rx,|v|v.state==LoadState::Complete&&v.rows==3&&v.issues==0);
    assert_eq!(restored.unknown,0);
}

// R35 additions: real actor/native-watch coverage, never a physical-input claim.
fn r35_names(v:&ViewSummary)->BTreeSet<String> {
    v.cached_rows.iter().map(|(_,row)|row.entry.name.clone()).collect()
}
fn r35_assert_collapsed_memory(client:&Client,ticket:Ticket,mut revision:u64,root:&std::path::Path) {
    let deadline=Instant::now()+Duration::from_secs(6);
    let(reply,rx)=mpsc::sync_channel(1);
    let mut request=0x3500u64;
    loop {
        assert!(Instant::now()<deadline,"current-revision capture barrier timed out");
        request+=1;
        client.send(Command::CaptureMemory {ticket,revision:Some(revision),request,
            fractional_ratio:0.,reply:reply.clone()}).unwrap();
        match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())).expect("capture barrier returned no receipt") {
            DirectoryUpdate::MemoryCaptured {ticket:actual,revision:current,request:got,result}=>{
                assert_eq!(actual,ticket);assert_eq!(got,request);
                match result {
                    Ok(memory)=>{
                        assert_eq!(current,revision);assert_eq!(memory.root.path,root);
                        assert_eq!(memory.expanded.len(),1,"background notification changed collapsed intent");
                        assert_eq!(memory.expanded[0].path,root);
                        return;
                    }
                    Err(error)=>{
                        assert_ne!(current,revision,"capture rejected without a concurrent revision change: {error}");
                        revision=current; // Read-only re-snapshot of the actor's actual returned revision.
                    }
                }
            }
            _=>panic!("unexpected response on private capture receipt channel"),
        }
    }
}
struct R35CloseSession {client:Client,session:u64}
impl Drop for R35CloseSession {fn drop(&mut self){let _=self.client.send(Command::Close(self.session));}}

#[test]
fn sticky_coverage_unchanged_collapse_all_completes_without_nested_scan() {
    let f=Fixture::new();let collapsed=f.collapse();
    let(started,gate)=crate::io_pool::block_test_scan(f.base.join("root/nested"));
    let release=Release(gate);
    f.expand(Expansion::All);
    let complete=view(&f.rx,|v|v.ticket==f.ticket && v.memory_revision==collapsed.memory_revision+1
        && v.rows==3 && v.state==LoadState::Complete);
    assert_eq!(r35_names(&complete),BTreeSet::from(["nested".into(),"old.txt".into(),"obsolete.txt".into()]));
    assert!(matches!(started.try_recv(),Err(mpsc::TryRecvError::Empty)),
        "an unchanged re-expansion started a nested scan instead of reusing healthy watched membership");
    drop(release); // Always releases on panic too; no native worker can remain deliberately blocked.
    // Retire the unused path gate with a separately identified, intentional Refresh.
    // Its reads are after, and are not included in, the no-scan assertion above.
    eprintln!("sticky_nochange stage=post-assertion-gate-retirement-refresh");
    f.client.send(Command::Refresh{ticket:f.ticket,cancel:Cancel::default()}).unwrap();
    started.recv_timeout(Duration::from_secs(3)).expect("explicit cleanup Refresh did not retire nested gate");
    view(&f.rx,|v|v.ticket==f.ticket && v.memory_revision==complete.memory_revision
        && v.rows==3 && v.state==LoadState::Complete);
}

#[test]
fn sticky_coverage_collapsed_native_mutations_invalidate_and_require_real_read() {
    let f=Fixture::new();let collapsed=f.collapse();
    let(watch_seen,watch_release)=block_watch(f.base.join("root/nested"));
    std::fs::write(f.base.join("root/nested/new.txt"),b"owned sticky create").unwrap();
    watch_seen.recv_timeout(Duration::from_secs(3)).expect("retained recursive watch did not deliver the deep create");
    // Actor is held at its real notification observer while the remaining owned edits finish.
    std::fs::rename(f.base.join("root/nested/old.txt"),f.base.join("root/nested/renamed.txt")).unwrap();
    std::fs::remove_file(f.base.join("root/nested/obsolete.txt")).unwrap();
    drop(watch_release);
    let invalidated=view(&f.rx,|v|v.ticket==f.ticket && v.memory_revision==collapsed.memory_revision
        && v.revision>collapsed.revision && v.rows==1 && v.unknown>0);
    assert_eq!(r35_names(&invalidated),BTreeSet::from(["nested".into()]));
    r35_assert_collapsed_memory(&f.client,f.ticket,invalidated.revision,&f.base.join("root"));
    let(started,gate)=crate::io_pool::block_test_scan(f.base.join("root/nested"));
    let release=Release(gate);
    f.expand(Expansion::All);
    started.recv_timeout(Duration::from_secs(3)).expect("acknowledged deep changes were reused without a real nested scan");
    drop(release);
    let fresh=view(&f.rx,|v|v.ticket==f.ticket && v.memory_revision==collapsed.memory_revision+1
        && v.rows==3 && v.state==LoadState::Complete
        && r35_names(v)==BTreeSet::from(["nested".into(),"new.txt".into(),"renamed.txt".into()]));
    assert_eq!(fresh.unknown,0);
    assert!(fresh.cached_rows.iter().all(|(_,row)|row.entry.file.path.starts_with(f.base.join("root"))));
}

#[test]
fn sticky_coverage_explicit_refresh_of_unchanged_collapsed_root_still_reads() {
    let f=Fixture::new();let collapsed=f.collapse();
    let(started,gate)=crate::io_pool::block_test_scan(f.base.join("root"));
    let release=Release(gate);
    f.client.send(Command::Refresh{ticket:f.ticket,cancel:Cancel::default()}).unwrap();
    started.recv_timeout(Duration::from_secs(3)).expect("explicit Refresh of an unchanged watched root skipped the real scan");
    let loading=view(&f.rx,|v|v.ticket==f.ticket && v.memory_revision==collapsed.memory_revision
        && v.rows==1 && v.state==LoadState::Loading);
    assert_eq!(r35_names(&loading),BTreeSet::from(["nested".into()]));
    drop(release);
    let complete=view(&f.rx,|v|v.ticket==f.ticket && v.memory_revision==collapsed.memory_revision
        && v.rows==1 && v.state==LoadState::Complete);
    r35_assert_collapsed_memory(&f.client,f.ticket,complete.revision,&f.base.join("root"));
}

#[test]
fn sticky_coverage_shared_root_close_keeps_surviving_panel_deep_watch() {
    let f=Fixture::new();let(reply,rx)=mpsc::sync_channel(RESPONSE_QUEUE);
    let ticket=Ticket{session:2,lane:Lane::Directory,generation:1};
    let _close=R35CloseSession{client:f.client.clone(),session:ticket.session};
    f.client.send(Command::Open{ticket,path:f.base.join("root"),expected:None,cancel:Cancel::default(),reply}).unwrap();
    let opened=view(&rx,|v|v.ticket==ticket && v.rows==1 && v.state==LoadState::Complete);
    f.client.send(Command::Expand{ticket,row:opened.root,how:Expansion::All,cancel:Cancel::default()}).unwrap();
    let expanded=view(&rx,|v|v.ticket==ticket && v.memory_revision==opened.memory_revision+1
        && v.rows==3 && v.state==LoadState::Complete);
    f.client.send(Command::Expand{ticket,row:opened.root,how:Expansion::Collapse,cancel:Cancel::default()}).unwrap();
    let collapsed=view(&rx,|v|v.ticket==ticket && v.memory_revision==expanded.memory_revision+1
        && v.rows==1 && v.state==LoadState::Complete);
    f.client.send(Command::Close(f.ticket.session)).unwrap();
    // Same Client FIFO: this accepted capture proves Close(1) has been handled.
    r35_assert_collapsed_memory(&f.client,ticket,collapsed.revision,&f.base.join("root"));
    let(watch_seen,watch_release)=block_watch(f.base.join("root/nested"));
    std::fs::write(f.base.join("root/nested/survivor.txt"),b"owned surviving panel deep change").unwrap();
    watch_seen.recv_timeout(Duration::from_secs(3)).expect("closing shared sibling removed the surviving recursive watch");
    drop(watch_release);
    let invalidated=view(&rx,|v|v.ticket==ticket && v.memory_revision==collapsed.memory_revision
        && v.revision>collapsed.revision && v.rows==1 && v.unknown>0);
    r35_assert_collapsed_memory(&f.client,ticket,invalidated.revision,&f.base.join("root"));
    let(started,gate)=crate::io_pool::block_test_scan(f.base.join("root/nested"));
    let release=Release(gate);
    f.client.send(Command::Expand{ticket,row:opened.root,how:Expansion::All,cancel:Cancel::default()}).unwrap();
    started.recv_timeout(Duration::from_secs(3)).expect("surviving panel skipped a real scan after its deep event");
    drop(release);
    view(&rx,|v|v.ticket==ticket && v.memory_revision==collapsed.memory_revision+1
        && v.rows==4 && v.state==LoadState::Complete
        && r35_names(v)==BTreeSet::from(["nested".into(),"old.txt".into(),"obsolete.txt".into(),"survivor.txt".into()]));
}

// R36 prepare-only actor regressions. Append to service::cache_change_tests.
// All native gates are existing io_pool/watch gates; no product hook is added.
fn r36_row<'a>(v:&'a ViewSummary,name:&str)->&'a DirectoryRow {
    v.cached_rows.iter().find(|(_,row)|row.entry.name==name)
        .map(|(_,row)|row).expect("owned fixture row missing from current snapshot")
}

fn r36_selected_collapsed()->(Fixture,ViewSummary,RowId,RowId,FileId) {
    let f=Fixture::new();let collapsed=f.collapse();
    f.expand(Expansion::All);
    let initial=view(&f.rx,|v|v.ticket==f.ticket && v.memory_revision==collapsed.memory_revision+1
        && v.rows==3 && v.state==LoadState::Complete);
    let old=r36_row(&initial,"old.txt").id;
    let obsolete=r36_row(&initial,"obsolete.txt").id;
    let old_file=r36_row(&initial,"old.txt").entry.file.id;
    f.client.send(Command::Select{ticket:f.ticket,revision:initial.revision,
        selection:SelectionCommand::One{row:old,toggle:false},primary:Some(old)}).unwrap();
    let one=view(&f.rx,|v|v.ticket==f.ticket && v.selection_revision==initial.selection_revision+1
        && v.selected==1);
    f.client.send(Command::Select{ticket:f.ticket,revision:one.revision,
        selection:SelectionCommand::One{row:obsolete,toggle:true},primary:Some(old)}).unwrap();
    let two=view(&f.rx,|v|v.ticket==f.ticket && v.selection_revision==one.selection_revision+1
        && v.selected==2);
    f.expand(Expansion::Collapse);
    let collapsed=view(&f.rx,|v|v.ticket==f.ticket && v.memory_revision==two.memory_revision+1
        && v.rows==1 && v.state==LoadState::Complete);
    assert_eq!(collapsed.selected,2,"folding must not silently clear the selected descendants");
    (f,collapsed,old,obsolete,old_file)
}

fn r36_unknown_after_native_write(f:&Fixture,collapsed:&ViewSummary)->ViewSummary {
    let(seen,release)=block_watch(f.base.join("root/nested"));
    // Change content only: the prepared old membership must still contain both old names.
    std::fs::write(f.base.join("root/nested/old.txt"),b"owned R36 stage prerequisite changed").unwrap();
    seen.recv_timeout(Duration::from_secs(3)).expect("real recursive native modification was not received");
    drop(release);
    view(&f.rx,|v|v.ticket==f.ticket && v.memory_revision==collapsed.memory_revision
        && v.revision>collapsed.revision && v.rows==1 && v.unknown>0)
}

fn r36_mutate_after_stopping(f:&Fixture,stopped:&ViewSummary)->ViewSummary {
    let(seen,release)=block_watch(f.base.join("root/nested"));
    std::fs::write(f.base.join("root/nested/new.txt"),b"owned R36 created before delete").unwrap();
    seen.recv_timeout(Duration::from_secs(3)).expect("deep create did not reach the real native observer");
    // The actor is held at real event receipt, not at a fabricated notification.
    std::fs::rename(f.base.join("root/nested/old.txt"),f.base.join("root/nested/renamed.txt")).unwrap();
    std::fs::remove_file(f.base.join("root/nested/obsolete.txt")).unwrap();
    drop(release);
    let invalidated=view(&f.rx,|v|v.ticket==f.ticket && v.memory_revision==stopped.memory_revision
        && v.revision>stopped.revision && v.rows==1 && v.unknown>0);
    assert_eq!(r35_names(&invalidated),BTreeSet::from(["nested".into()]));
    invalidated
}

fn r36_capture(f:&Fixture,mut revision:u64)->(u64,ViewMemory) {
    static REQUEST:std::sync::atomic::AtomicU64=std::sync::atomic::AtomicU64::new(0x3600);
    let deadline=Instant::now()+Duration::from_secs(6);
    let(tx,rx)=mpsc::sync_channel(1);
    loop {
        assert!(Instant::now()<deadline,"R36 current-revision capture exceeded its fixed deadline");
        let request=REQUEST.fetch_add(1,Ordering::Relaxed);
        f.client.send(Command::CaptureMemory{ticket:f.ticket,revision:Some(revision),request,
            fractional_ratio:0.,reply:tx.clone()}).unwrap();
        match rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("R36 private capture returned no response") {
            DirectoryUpdate::MemoryCaptured{ticket,revision:actual,request:got,result}=>{
                assert_eq!(ticket,f.ticket);assert_eq!(request,got);
                match result {
                    Ok(memory)=>{assert_eq!(actual,revision);return(actual,memory);}
                    Err(error)=>{
                        assert_ne!(actual,revision,"capture failed without a real revision change: {error}");
                        revision=actual; // Read-only retry only after an actual newer projection revision.
                    }
                }
            }
            _=>panic!("unexpected event on the private R36 capture channel"),
        }
    }
}

fn r36_stopped_after_drain(f:&Fixture,stopped:&ViewSummary,cancelled:bool) {
    // observe_test_scan_drained fires before actor Ready acceptance. A subsequent
    // current-revision CaptureMemory is the actor FIFO/readback barrier, not the signal alone.
    let(_,memory)=r36_capture(f,stopped.revision);
    assert_eq!(memory.root.path,f.base.join("root"));
    assert_eq!(memory.expanded.len(),1,"a late ScanStage reopened the folded subtree");
    assert_eq!(memory.expanded[0].path,f.base.join("root"));
    if cancelled {assert_eq!(memory.state,LoadState::Cancelled);}
    while let Ok(update)=f.rx.try_recv() {
        match update {
            DirectoryUpdate::View(v) if v.ticket==f.ticket=>{
                assert_eq!(v.memory_revision,stopped.memory_revision);
                assert_eq!(v.rows,1,"a late native result republished hidden descendants");
                assert_eq!(r35_names(&v),BTreeSet::from(["nested".into()]));
                assert!(v.cached_rows.iter().all(|(_,row)|!row.expanded));
            }
            DirectoryUpdate::Error{message,..}=>panic!("{message}"),
            _=>{}
        }
    }
}

fn r36_reexpand_and_assert(f:&Fixture,stopped:&ViewSummary,old:RowId,obsolete:RowId,old_file:FileId) {
    let(started,gate)=crate::io_pool::block_test_scan(f.base.join("root/nested"));
    let release=Release(gate);
    f.expand(Expansion::All);
    started.recv_timeout(Duration::from_secs(3)).expect("current invalidated membership was reused without a real read");
    drop(release);
    let fresh=view(&f.rx,|v|v.ticket==f.ticket && v.memory_revision==stopped.memory_revision+1
        && v.rows==3 && v.state==LoadState::Complete
        && r35_names(v)==BTreeSet::from(["nested".into(),"new.txt".into(),"renamed.txt".into()]));
    r36_assert_fresh(f,&fresh,old,obsolete,old_file);
}

fn r36_assert_fresh(f:&Fixture,fresh:&ViewSummary,old:RowId,obsolete:RowId,old_file:FileId) {
    assert_eq!(fresh.cached_rows.len(),3);assert_eq!(fresh.unknown,0);assert_eq!(fresh.issues,0);
    let renamed=r36_row(&fresh,"renamed.txt");let new=r36_row(&fresh,"new.txt");
    assert_eq!(renamed.id,old,"a unique same-parent rename lost the stable RowId");
    assert_eq!(renamed.entry.file.id,old_file);
    assert_eq!(renamed.entry.file.id,fm_platform_windows::locate(&f.base.join("root/nested/renamed.txt")).unwrap().id);
    assert_eq!(new.entry.file.id,fm_platform_windows::locate(&f.base.join("root/nested/new.txt")).unwrap().id);
    assert!(fresh.cached_rows.iter().all(|(_,row)|row.id!=obsolete && row.available));
    assert!(renamed.selected);assert!(!new.selected);assert_eq!(fresh.selected,1);
    assert_eq!(fresh.primary.as_ref().map(|(id,_)|*id),Some(old));
    let(_,memory)=r36_capture(f,fresh.revision);
    assert_eq!(memory.selected,vec![renamed.entry.file.clone()]);
    assert_eq!(memory.primary,Some(renamed.entry.file.clone()));
}

#[test]
fn r36_collapse_discards_prepared_old_stage_before_watched_reexpand() {
    let(f,collapsed,old,obsolete,old_file)=r36_selected_collapsed();
    let invalidated=r36_unknown_after_native_write(&f,&collapsed);
    let nested=r36_row(&invalidated,"nested").id;
    let(prepared,gate)=crate::io_pool::block_test_scan_result(f.ticket,nested);
    let release=Release(gate);
    f.expand(Expansion::All);
    prepared.recv_timeout(Duration::from_secs(3)).expect("actual old ScanStage was not prepared before collapse");
    let drained=crate::io_pool::observe_test_scan_drained(f.ticket,nested);
    f.expand(Expansion::Collapse);
    let stopped=view(&f.rx,|v|v.ticket==f.ticket && v.memory_revision==invalidated.memory_revision+2
        && v.rows==1 && v.state==LoadState::Complete);
    let changed=r36_mutate_after_stopping(&f,&stopped);
    drop(release);
    drained.recv_timeout(Duration::from_secs(3)).expect("superseded prepared scan did not drain after release");
    r36_stopped_after_drain(&f,&changed,false);
    r36_reexpand_and_assert(&f,&changed,old,obsolete,old_file);
}

#[test]
fn r36_cancelled_expand_retries_current_membership_without_selection_theft() {
    let(f,collapsed,old,obsolete,old_file)=r36_selected_collapsed();
    let invalidated=r36_unknown_after_native_write(&f,&collapsed);
    let nested=r36_row(&invalidated,"nested").id;
    let(prepared,gate)=crate::io_pool::block_test_scan_result(f.ticket,nested);
    let release=Release(gate);let cancel=Cancel::default();
    f.client.send(Command::Expand{ticket:f.ticket,row:f.root,how:Expansion::All,cancel:cancel.clone()}).unwrap();
    prepared.recv_timeout(Duration::from_secs(3)).expect("actual old ScanStage was not prepared before cancellation");
    let drained=crate::io_pool::observe_test_scan_drained(f.ticket,nested);
    cancel.cancel();
    let stopped=view(&f.rx,|v|v.ticket==f.ticket && v.memory_revision==invalidated.memory_revision+1
        && v.rows==1 && v.state==LoadState::Cancelled);
    let changed=r36_mutate_after_stopping(&f,&stopped);
    drop(release);
    drained.recv_timeout(Duration::from_secs(3)).expect("cancelled prepared scan did not drain after release");
    r36_stopped_after_drain(&f,&changed,true);
    r36_reexpand_and_assert(&f,&changed,old,obsolete,old_file);
}

// Apply after the frozen first-two append; reuses its selection/identity assertions.
#[test]
fn r36_native_watch_lease_gap_mutations_cannot_reuse_pre_gap_membership() {
    let(f,collapsed,old,obsolete,old_file)=r36_selected_collapsed();
    assert_eq!(collapsed.unknown,0,"gap test must start with a complete, reusable cached tree");
    let root=f.base.join("root");
    // This is the real production interlock, not a synthetic notify event.
    // It returns only after related ReadGuards (including the actual native
    // recursive watch lease) have been cancelled and dropped. WatchManager
    // drops that lease only after native unwatch + Configure acknowledgement.
    let pause=fm_contracts::file_reads().pause(std::slice::from_ref(&root),&Cancel::default())
        .expect("real owned recursive monitor did not release within the existing 3-second pause deadline");
    assert!(fm_contracts::file_reads().paused(&root,true));
    std::fs::write(f.base.join("root/nested/new.txt"),b"owned R36 registration-gap create").unwrap();
    std::fs::rename(f.base.join("root/nested/old.txt"),f.base.join("root/nested/renamed.txt")).unwrap();
    std::fs::remove_file(f.base.join("root/nested/obsolete.txt")).unwrap();
    let(started,gate)=crate::io_pool::block_test_scan(f.base.join("root/nested"));
    let release=Release(gate);
    f.expand(Expansion::All);
    let waiting=view(&f.rx,|v|v.ticket==f.ticket && v.memory_revision==collapsed.memory_revision+1
        && v.rows==1 && v.state==LoadState::Loading);
    assert!(matches!(started.try_recv(),Err(mpsc::TryRecvError::Empty)),
        "a related native scan entered while the real read interlock was paused");
    let(_,memory)=r36_capture(&f,waiting.revision);
    assert_eq!(memory.expanded.len(),1,"paused expansion reused unverified pre-gap descendants");
    assert_eq!(memory.expanded[0].path,root);
    drop(pause);
    started.recv_timeout(Duration::from_secs(3))
        .expect("post-gap expansion skipped the real native membership read");
    drop(release);
    let fresh=view(&f.rx,|v|v.ticket==f.ticket && v.memory_revision==waiting.memory_revision
        && v.rows==3 && v.state==LoadState::Complete
        && r35_names(v)==BTreeSet::from(["nested".into(),"new.txt".into(),"renamed.txt".into()]));
    r36_assert_fresh(&f,&fresh,old,obsolete,old_file);
}

// Apply after first-two; this case is independent of the additional gap case.
#[test]
fn r36_new_root_and_generation_reject_late_old_expansion_stage() {
    let(f,collapsed,old,obsolete,_old_file)=r36_selected_collapsed();
    let invalidated=r36_unknown_after_native_write(&f,&collapsed);
    let nested=r36_row(&invalidated,"nested").id;
    let(prepared,gate)=crate::io_pool::block_test_scan_result(f.ticket,nested);
    let release=Release(gate);
    f.expand(Expansion::All);
    prepared.recv_timeout(Duration::from_secs(3))
        .expect("old-root native ScanStage was not actually prepared before navigation");
    let drained=crate::io_pool::observe_test_scan_drained(f.ticket,nested);
    let path=f.base.join("other-root");
    std::fs::create_dir_all(path.join("branch")).unwrap();
    std::fs::write(path.join("branch/current.txt"),b"owned R36 new-root member").unwrap();
    let located=fm_platform_windows::locate(&path).unwrap();
    let ticket=Ticket{session:f.ticket.session,lane:Lane::Directory,generation:f.ticket.generation+1};
    let(reply,rx)=mpsc::sync_channel(RESPONSE_QUEUE);
    f.client.send(Command::Open{ticket,path:path.clone(),expected:Some(located.id),
        cancel:Cancel::default(),reply}).unwrap();
    let opened=view(&rx,|v|v.ticket==ticket && v.rows==1 && v.state==LoadState::Complete);
    assert_eq!(opened.root_file.as_ref(),Some(&located));
    assert_eq!(r35_names(&opened),BTreeSet::from(["branch".into()]));
    assert_eq!(opened.selected,0);assert!(opened.primary.is_none());
    let current=Fixture{base:f.base.clone(),client:f.client.clone(),rx,ticket,root:opened.root};
    let(started,new_gate)=crate::io_pool::block_test_scan(path.join("branch"));
    let new_release=Release(new_gate);
    current.expand(Expansion::All);
    started.recv_timeout(Duration::from_secs(3))
        .expect("new-root expansion did not perform its actual native branch scan");
    drop(new_release);
    let fresh=view(&current.rx,|v|v.ticket==ticket && v.memory_revision==opened.memory_revision+1
        && v.rows==2 && v.state==LoadState::Complete
        && r35_names(v)==BTreeSet::from(["branch".into(),"current.txt".into()]));
    assert_eq!(fresh.root_file.as_ref(),Some(&located));
    assert!(fresh.cached_rows.iter().all(|(_,row)|row.entry.file.path.starts_with(&path)
        && row.id!=old && row.id!=obsolete && row.id!=nested && !row.selected));
    assert_eq!(fresh.selected,0);assert!(fresh.primary.is_none());
    drop(release);
    drained.recv_timeout(Duration::from_secs(3))
        .expect("old-root superseded native job did not drain after release");
    let(_,memory)=r36_capture(&current,fresh.revision);
    assert_eq!(memory.root,located);assert!(memory.selected.is_empty());assert!(memory.primary.is_none());
    assert_eq!(memory.expanded.len(),2);
    assert!(memory.expanded.iter().all(|file|file.path.starts_with(&path)));
    while let Ok(update)=current.rx.try_recv() {
        match update {
            DirectoryUpdate::View(v)=>{
                assert_eq!(v.ticket,ticket,"old ticket leaked onto the new-root reply channel");
                assert_eq!(v.root_file.as_ref(),Some(&located));
                assert_eq!(v.memory_revision,fresh.memory_revision);assert_eq!(v.rows,2);
                assert_eq!(r35_names(&v),BTreeSet::from(["branch".into(),"current.txt".into()]));
                assert!(v.cached_rows.iter().all(|(_,row)|row.entry.file.path.starts_with(&path)));
                assert_eq!(v.selected,0);assert!(v.primary.is_none());
            }
            DirectoryUpdate::Error{message,..}=>panic!("{message}"),
            _=>{}
        }
    }
}
