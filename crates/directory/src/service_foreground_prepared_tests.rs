//! Deterministic production actor-function seams with real native preparation.
//! No global environment mutation; not a full actor-loop or GUI timing test.
use super::*;
fn panel() -> Panel {
    let (reply, _) = mpsc::sync_channel(1);
    Panel {
        published_branch_stamp: None,
        branch_projection: None,
        browse_ready: None,
        first_content_notified: false,
        disclosure:None,
        cache_epoch: 1,
        metadata: Default::default(),
        empty_check:None,scan_epoch: 1,
        sort_waiting: false,
        ticket: Ticket {
            session: 1,
            lane: Lane::Directory,
            generation: 1,
        },
        root: RowId(1),
        path: PathBuf::new(),
        reply,
        cancel: Cancel::default(),
        options: ViewOptions::default(),
        revision: 2,
        selection_revision:0,memory_revision:0,refresh_revision:0,recent_pages:Default::default(),
        query_generation: 3,
        anchor: None,
        index: 0,
        dirty: false,
        page_preempt_spent:Arc::new(AtomicBool::new(false)),projection_dirty: false,
        projected_total: 0,
        unknown: 0,
        running: false,
        state: LoadState::Complete,
        issues: 0,
        preview_changed: false,
        last_publish: Instant::now(),
        publish_urgent: false,
        pending: None,
        primary: None,
        file_focus: None,
        dead: false,
        exhaustive: false,
        restore: None,
        task_error: None,
        inflight: HashMap::new(),reuse_expansion:false,first_structure:false,watch_recursive:false,presentation_visible:true,foreground_view_sent:false,has_cached_content:false,coalescing:false,publication_budget:Default::default(),last_scan_progress:Instant::now(),coverage:Default::default(),lease_coverage:Default::default(),provisional:None,provisional_active:false,provisional_publish_pending:false,provisional_watch_generation:None,
    }
}

struct Fixture {
    base: PathBuf, path: PathBuf, catalog: Catalog, debt: RowId,
    queue: Arc<std::sync::Mutex<QueuedOpens>>, foreground: Arc<AtomicU64>,
    cap: Arc<SessionAdmission>, panels: HashMap<u64,Panel>, reads: Reads,
    ready: Receiver<Result<PreparedReady,String>>, cancel: Cancel,
}
impl Fixture {
    fn new(label:&str)->Self {
        static NEXT:AtomicU64=AtomicU64::new(0);
        let base=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned test root required"))
            .join(format!("r3-retire-prepared-{label}-{}-{}",std::process::id(),NEXT.fetch_add(1,Ordering::Relaxed)));
        std::fs::create_dir(&base).unwrap();let path=base.join("source");std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("kept.txt"),b"owned").unwrap();
        let (catalog,debt)=crate::catalog::foreground_retirement_seam_fixture();
        let queue=Arc::new(std::sync::Mutex::new(QueuedOpens{scoped:true,opens:Vec::new(),retire:RetireState::default()}));
        let ticket=Ticket{session:77,lane:Lane::Directory,generation:2};
        let cap=Arc::new(SessionAdmission{owner:Arc::downgrade(&queue),ticket,epoch:2,revoked:AtomicBool::new(false),submitted:AtomicBool::new(true),superseded:AtomicBool::new(false),preparing:AtomicBool::new(true),reply:std::sync::Mutex::new(None)});
        let cancel=Cancel::default();let native=fm_platform_windows::prepared_directory::prepare_directory(&path,None,&cancel).unwrap();
        let root=catalog.open_panel_entry(ticket.session,native.entry()).unwrap();
        let mut panel=panel();panel.ticket=ticket;panel.root=root;panel.path=path.clone();panel.cancel=cancel.clone();panel.query_generation=1;panel.foreground_view_sent=true;
        let options=panel.options.clone();let mut panels=HashMap::new();panels.insert(ticket.session,panel);
        let (tx,ready)=mpsc::sync_channel(1);
        {let mut q=queue.lock().unwrap();q.retire.installed.insert(ticket.session,cap.clone());q.retire.active.insert(cap.epoch,Arc::downgrade(&cap));
        q.retire.preparations.insert(cap.epoch,Preparation{cap:cap.clone(),nonce:71,cancel:cancel.clone(),options,qg:1,native:Some(native),ready:Some(tx),failed:false,signed:false,committing:false});}
        let cache=base.join("cache");let lease=Arc::new(CacheLease::open(&cache).unwrap());
        let reads=Reads{browse_ready:None,alphabet:Default::default(),resolution:Default::default(),pool:IoPool::new(),opens:HashMap::new(),provisional_opens:HashMap::new(),waiting:Default::default(),lease,cache,next_stage:0};
        Self{base,path,catalog,debt,queue,foreground:Arc::new(AtomicU64::new(0)),cap,panels,reads,ready,cancel}
    }
    fn advance(&mut self){advance_preparations(&self.queue,&self.foreground,&mut self.catalog,&mut self.panels,None);}
    fn ready(&mut self){
        assert!(foreground_retirement_preparations_pending(&self.queue));
        self.advance();let ready=self.ready.recv_timeout(Duration::from_secs(2)).unwrap().unwrap();
        assert_eq!((ready.ticket,ready.epoch,ready.nonce),(self.cap.ticket,self.cap.epoch,71));
        assert_eq!(ready.root,fm_platform_windows::locate(&self.path).unwrap());
        assert!(foreground_retirement_preparations_pending(&self.queue));
        assert!(self.catalog.entry(self.debt).is_ok());
    }
    fn commit(&mut self)->Result<PreparedCommitAck,String>{
        let(tx,rx)=mpsc::sync_channel(1);
        self.queue.lock().unwrap().retire.commits.push_back(CommitPreparation{cap:self.cap.clone(),nonce:71,reply:tx});
        assert!(foreground_retirement_preparations_pending(&self.queue));self.advance();rx.recv_timeout(Duration::from_secs(2)).unwrap()
    }
    fn retire(&mut self,cap:Arc<SessionAdmission>){
        cap.revoked.store(true,Ordering::Release);let(tx,rx)=mpsc::sync_channel(1);
        {let mut q=self.queue.lock().unwrap();q.retire.retire_slots+=1;q.retire.pending.push_back(RetireRequest{cap:cap.clone(),nonce:72,reply:tx});}
        drain_retire(&self.queue,&self.foreground,&mut None,&mut self.catalog,&mut self.panels,&mut None,&mut HashMap::new(),&mut self.reads);
        let ack=rx.recv_timeout(Duration::from_secs(2)).unwrap().unwrap();assert_eq!((ack.ticket,ack.epoch),(cap.ticket,cap.epoch));
    }
    fn drain_debt(&self){
        assert!(!foreground_retirement_preparations_pending(&self.queue));
        for _ in 0..100{if !self.catalog.foreground_retirement_pending(){break}self.catalog.pump_foreground_retirement().unwrap();}
        assert!(!self.catalog.foreground_retirement_pending());assert!(self.catalog.entry(self.debt).is_err());
    }
}
#[test]
fn foreground_prepared_ready_commit_and_old_cap_retirement_preserve_new_root(){
    let mut f=Fixture::new("commit");f.ready();
    // The production predicate prevents the actor's cleanup branch before commit.
    for _ in 0..3{assert!(foreground_retirement_preparations_pending(&f.queue));assert!(f.catalog.foreground_retirement_pending());assert!(f.catalog.entry(f.debt).is_ok());}
    let ack=f.commit().unwrap();assert_eq!(ack.root,fm_platform_windows::locate(&f.path).unwrap());assert!(!f.cap.preparing.load(Ordering::Acquire));
    let root=f.catalog.root(77).unwrap();
    let old=Arc::new(SessionAdmission{owner:Arc::downgrade(&f.queue),ticket:Ticket{generation:1,..f.cap.ticket},epoch:1,revoked:AtomicBool::new(false),submitted:AtomicBool::new(true),superseded:AtomicBool::new(false),preparing:AtomicBool::new(false),reply:std::sync::Mutex::new(None)});
    f.retire(old);assert_eq!(f.catalog.root(77).unwrap(),root);assert_eq!(f.panels[&77].ticket,f.cap.ticket);
    f.drain_debt();assert_eq!(f.catalog.root(77).unwrap(),root);assert_eq!(f.catalog.entry(root).unwrap().file,ack.root);
}
#[test]
fn foreground_prepared_cancel_retires_failed_preparation_then_resumes_cleanup(){
    let mut f=Fixture::new("cancel");f.ready();f.cancel.cancel();
    assert!(f.commit().is_err());assert!(foreground_retirement_preparations_pending(&f.queue));assert!(f.catalog.entry(f.debt).is_ok());
    f.retire(f.cap.clone());assert!(f.catalog.root(77).is_err());f.drain_debt();
    let moved=f.base.join("released");std::fs::rename(&f.path,&moved).unwrap();std::fs::rename(&moved,&f.path).unwrap();
}
#[test]
fn foreground_prepared_commit_failure_blocks_cleanup_until_exact_retirement(){
    let mut f=Fixture::new("failed-commit");f.ready();f.panels.get_mut(&77).unwrap().query_generation+=1;
    assert_eq!(f.commit().unwrap_err(),"prepared query changed before commit");
    assert!(foreground_retirement_preparations_pending(&f.queue));assert!(f.catalog.entry(f.debt).is_ok());
    f.retire(f.cap.clone());f.drain_debt();
}
