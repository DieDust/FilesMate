use super::*;
use std::sync::{Barrier, atomic::AtomicU64};

struct Fixture { base: PathBuf, root: LocatedFile, gate: Arc<AtomicBool> }
impl Fixture {
    fn new(label: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let parent = PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("explicit owned fixture required"));
        let base = parent.join(format!("r9-router-{label}-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        assert!(!base.exists()); std::fs::create_dir(&base).unwrap();
        let root = base.join("source"); std::fs::create_dir(&root).unwrap();
        Self { base, root: fm_platform_windows::locate(&root).unwrap(), gate: Arc::new(AtomicBool::new(false)) }
    }
    fn options(&self) -> FreshOptions {
        let mut o = FreshOptions::new(read_scope::ReadBinding::Ordinary, self.root.clone(), self.base.clone(), "cache".into());
        o.native_notifications = false; o
    }
    fn client(&self) -> Client { Client::start(self.options(), Some(self.gate.clone())).unwrap() }
    fn write(&self, name: &str) { std::fs::write(self.root.path.join(name), name.as_bytes()).unwrap(); }
}
fn ticket() -> Ticket { Ticket { session: 93311, lane: Lane::Directory, generation: 1 } }
fn search(client: &Client, root: &LocatedFile, offset: usize, capacity: usize) -> (SyncSender<DirectoryUpdate>, Receiver<DirectoryUpdate>) {
    let (tx, rx) = mpsc::sync_channel(capacity);
    client.send(Command::Search { ticket: ticket(), path: root.path.clone(), expected: Some(root.id), scope: Scope::Subtree,
        options: ViewOptions { query_offset: offset, ..Default::default() }, query_generation: 17,
        cancel: Cancel::default(), reply: tx.clone() }).unwrap(); (tx, rx)
}
// Diagnostics are bounded; the original response deadline stays 20 seconds.
fn test_state_summary(state: &LoadState) -> String {
    match state {
        LoadState::Partial(s) => format!("Partial({})", s.chars().take(120).collect::<String>()),
        LoadState::Failed(s) => format!("Failed({})", s.chars().take(120).collect::<String>()),
        other => format!("{other:?}"),
    }
}
fn test_update_summary(event: &DirectoryUpdate) -> String {
    match event {
        DirectoryUpdate::View(v) => format!("View rev={} qg={} rows={} total={} issues={} state={}",
            v.revision, v.query_generation, v.rows, v.total, v.issues, test_state_summary(&v.state)),
        DirectoryUpdate::Page { revision, query_generation, start, rows, .. } =>
            format!("Page rev={revision} qg={query_generation} start={start} rows={}", rows.len()),
        DirectoryUpdate::OrderingPending { query_generation, .. } => format!("OrderingPending qg={query_generation}"),
        DirectoryUpdate::Error { message, .. } => format!("Error({})", message.chars().take(160).collect::<String>()),
        other => format!("Other({:?})", std::mem::discriminant(other)),
    }
}
#[track_caller]
fn wait_phase(rx: &Receiver<DirectoryUpdate>, phase: &str, predicate: impl Fn(&DirectoryUpdate) -> bool) -> DirectoryUpdate {
    let caller = std::panic::Location::caller();
    let started = Instant::now();
    let deadline = super::diagnostics::deadline_or(started + Duration::from_secs(20));
    let mut recent = VecDeque::with_capacity(4);
    let (mut received, mut timeouts) = (0usize, 0usize);
    println!("RUNTIME_WAIT begin caller={caller} phase={phase} default_limit_ms=20000 actual_remaining_ms={}",deadline.saturating_duration_since(started).as_millis());
    loop {
        assert!(Instant::now() < deadline,
            "actor response timeout caller={caller} phase={phase} elapsed_ms={} received={received} timeouts={timeouts} last={recent:?} trace={}",
            started.elapsed().as_millis(),super::diagnostics::snapshot());
        let event = match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(event) => {
                received += 1;
                if recent.len() == 4 { recent.pop_front(); }
                recent.push_back(test_update_summary(&event));
                event
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                timeouts += 1;
                // Keep the original predicate semantics; do not erase actual events.
                DirectoryUpdate::OrderingPending { ticket: ticket(), query_generation: 0 }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => panic!(
                "actor disconnected caller={caller} phase={phase} elapsed_ms={} received={received} last={recent:?}",
                started.elapsed().as_millis()),
        };
        if matches!(&event, DirectoryUpdate::Error { .. }) {
            panic!("actor error caller={caller} phase={phase} elapsed_ms={} last={recent:?}", started.elapsed().as_millis());
        }
        if predicate(&event) {
            println!("RUNTIME_WAIT done caller={caller} phase={phase} elapsed_ms={} received={received} timeouts={timeouts} last={recent:?}",
                started.elapsed().as_millis());
            return event;
        }
    }
}
#[track_caller]
fn wait(rx: &Receiver<DirectoryUpdate>, predicate: impl Fn(&DirectoryUpdate) -> bool) -> DirectoryUpdate {
    wait_phase(rx, "wait(predicate)", predicate)
}
#[track_caller]
fn view(rx: &Receiver<DirectoryUpdate>, state: impl Fn(&LoadState) -> bool) -> ViewSummary {
    let DirectoryUpdate::View(v) = wait_phase(rx, "view(state predicate)", |e| matches!(e, DirectoryUpdate::View(v) if state(&v.state))) else { unreachable!() }; v
}
#[track_caller]
fn page(client: &Client, rx: &Receiver<DirectoryUpdate>, revision: u64, start: usize) -> Vec<DirectoryRow> {
    client.send(Command::Directory(DirectoryCommand::Page { ticket: ticket(), revision, start })).unwrap();
    let phase = format!("page revision={revision} start={start}");
    let DirectoryUpdate::Page { rows, .. } = wait_phase(rx, &phase, |e| matches!(e, DirectoryUpdate::Page { revision: r, start: s, .. } if *r == revision && *s == start)) else { unreachable!() }; rows
}
fn status(client: &Client) -> management::Status {
    let (tx, rx) = mpsc::sync_channel(1);
    client.send(Command::Manage { request: 991, action: management::Action::Inspect, reply: tx }).unwrap();
    rx.recv_timeout(Duration::from_secs(10)).unwrap().result.unwrap()
}

#[test]
fn actor_real_enumeration_notification_rescan_retains_old_complete_generation() {
    let f = Fixture::new("notify"); f.write("old.txt"); f.write("delete.txt");
    let client = f.client(); let (_tx, rx) = search(&client, &f.root, 0, RESPONSE_QUEUE);
    let first = view(&rx, |s| matches!(s, LoadState::Complete)); assert_eq!((first.total, first.rows), (2, 2));
    assert_eq!(page(&client, &rx, first.revision, 0).len(), 2);
    f.gate.store(true, Ordering::Release);
    std::fs::rename(f.root.path.join("old.txt"), f.root.path.join("renamed.txt")).unwrap();
    std::fs::remove_file(f.root.path.join("delete.txt")).unwrap(); f.write("created.txt");
    let event = notify::Event::new(notify::EventKind::Modify(notify::event::ModifyKind::Name(notify::event::RenameMode::Both)))
        .add_path(f.root.path.join("old.txt")).add_path(f.root.path.join("renamed.txt"));
    client.notification(Ok(event)).unwrap();
    let loading = view(&rx, |s| matches!(s, LoadState::Loading)); assert_eq!(loading.total, 2);
    let old = page(&client, &rx, loading.revision, 0); assert_eq!(old.iter().map(|r| r.entry.name.as_str()).collect::<Vec<_>>(), ["delete.txt", "old.txt"]);
    f.gate.store(false, Ordering::Release);
    let complete = view(&rx, |s| matches!(s, LoadState::Complete));
    assert_eq!(page(&client, &rx, complete.revision, 0).iter().map(|r| r.entry.name.as_str()).collect::<Vec<_>>(), ["created.txt", "renamed.txt"]);
    assert!(!status(&client).roots[0].cursor_committed);
    println!("R9_ACTOR_NOTIFICATION real_scanner=true real_Command=true notification_classifier=true old_snapshot_retained=true native_USN=false");
}

#[test]
fn actor_preserves_query_offset_page_window_total_and_finite_feature_gate() {
    let f = Fixture::new("pages"); for i in 0..260 { f.write(&format!("row-{i:03}.txt")); }
    let client = f.client(); let (_tx, rx) = search(&client, &f.root, 100, RESPONSE_QUEUE);
    let v = view(&rx, |s| matches!(s, LoadState::Complete)); assert_eq!((v.rows, v.total), (160, 260));
    let rows = page(&client, &rx, v.revision, 0); assert_eq!(rows.first().unwrap().entry.name, "row-100.txt"); assert_eq!(rows.len(), 160);
    let tail = page(&client, &rx, v.revision, 150); assert_eq!(tail.len(), 10); assert_eq!(tail[0].entry.name, "row-250.txt");
    assert!(page(&client, &rx, v.revision, MAX_PAGE).is_empty());
    for (scope, options) in [(Scope::Global, ViewOptions::default()),
        (Scope::Subtree, ViewOptions { sort: SortKey::Tags, ..Default::default() })] {
        let (reply, result) = mpsc::sync_channel(2);
        client.send(Command::Search { ticket: Ticket { session: 99334, ..ticket() }, path: f.root.path.clone(), expected: Some(f.root.id), scope, options,
            query_generation: 1, cancel: Cancel::default(), reply }).unwrap();
        assert!(matches!(result.recv_timeout(Duration::from_secs(5)).unwrap(), DirectoryUpdate::Error { .. }));
    }
    // Path mode is now supported. Match a parent component absent from every
    // row name, through the real Search -> View -> Page route.
    let qticket=Ticket{session:99335,..ticket()};let(reply,result)=mpsc::sync_channel(RESPONSE_QUEUE);
    client.send(Command::Search{ticket:qticket,path:f.root.path.clone(),expected:Some(f.root.id),scope:Scope::Subtree,
        options:ViewOptions{query_path:true,query:Some("source".into()),..Default::default()},query_generation:1,cancel:Cancel::default(),reply}).unwrap();
    let qview=view(&result,|s|matches!(s,LoadState::Complete));assert_eq!(qview.total,260);
    client.send(Command::Directory(DirectoryCommand::Page{ticket:qticket,revision:qview.revision,start:0})).unwrap();
    let DirectoryUpdate::Page{rows,..}=wait(&result,|e|matches!(e,DirectoryUpdate::Page{ticket,..} if *ticket==qticket))else{unreachable!()};
    assert_eq!(rows.len(),MAX_PAGE);assert_eq!(rows[0].entry.name,"row-000.txt");
    assert!(client.send(Command::Register(f.root.path.clone())).is_err());
    assert_eq!(status(&client).roots[0].entries, 260);
}

#[test]
fn actor_idle_maintenance_preserves_complete_revision_and_rejects_truly_stale_pages() {
    let f = Fixture::new("maintenance-idle-page"); f.write("a.txt"); f.write("b.txt");
    let mut actor = Actor::open(f.options(), None).unwrap();
    let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
    actor.command(Command::Search { ticket: ticket(), path: f.root.path.clone(), expected: Some(f.root.id),
        scope: Scope::Subtree, options: Default::default(), query_generation: 17,
        cancel: Cancel::default(), reply });
    // Real enumeration/accept, but stop after Complete BEFORE end-of-tick GC.
    // This fixes the tick ordering without sleeps or a manually fabricated End.
    let deadline = Instant::now() + Duration::from_secs(20);
    while !matches!(actor.state, LoadState::Complete) {
        assert!(Instant::now() < deadline, "initial scan did not complete: {}", test_state_summary(&actor.state));
        actor.release_and_resume();
        while let Some(event) = actor.session.try_scan().unwrap() {
            actor.accept(event);
            if matches!(actor.state, LoadState::Complete) { break; }
        }
        if !matches!(actor.state, LoadState::Complete) {
            actor.maintenance_tick();
            thread::sleep(Duration::from_millis(2));
        }
    }
    assert!(actor.dirty && !actor.maintenance_ready);
    let epoch = actor.epoch;
    let cap = actor.session.capability().unwrap();
    let publication = actor.session.with_source(&cap, |s, _| Ok(s.publisher.token())).unwrap().unwrap();
    let query = request(&ViewOptions::default(), Scope::Subtree, &f.root.path).unwrap();
    let snapshot = actor.query(&query).unwrap();
    actor.publish_views();
    let complete = view(&rx, |s| matches!(s, LoadState::Complete));
    assert_eq!((complete.total, complete.rows, complete.issues), (2, 2, 0));
    assert!(!actor.dirty);
    assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)));

    // Actual Idle, then the next tick's publish attempt. No user-visible value
    // changed, so a valid page request for the emitted revision must stay valid.
    actor.maintenance_tick();
    assert!(actor.maintenance_ready);
    assert_eq!(actor.epoch, epoch);
    assert_eq!(actor.state, LoadState::Complete);
    assert_eq!(actor.issues, complete.issues);
    assert_eq!(actor.query(&query).unwrap(), snapshot);
    assert_eq!(actor.session.with_source(&cap, |s, _| Ok(s.publisher.token())).unwrap(), Some(publication));
    actor.publish_views();
    assert_eq!(actor.panels[&ticket().session].revision, complete.revision,
        "Idle must not manufacture a new view revision");
    assert!(!actor.dirty);
    assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)), "Idle must emit no redundant View");
    for (start, expected) in [(0, vec!["a.txt", "b.txt"]), (1, vec!["b.txt"])] {
        actor.command(Command::Directory(DirectoryCommand::Page { ticket: ticket(), revision: complete.revision, start }));
        let DirectoryUpdate::Page { revision, query_generation, start: actual_start, rows, .. } =
            rx.recv_timeout(Duration::from_secs(1)).unwrap() else { panic!("unchanged revision must return Page"); };
        assert_eq!((revision, query_generation, actual_start), (complete.revision, 17, start));
        assert_eq!(rows.iter().map(|r| r.entry.name.as_str()).collect::<Vec<_>>(), expected);
    }

    // A genuine source change and new completed epoch still invalidate old r.
    // Do not weaken page admission or teach the test to chase redundant Views.
    f.write("c.txt");
    actor.command(Command::Changed(vec![f.root.path.clone()]));
    pump(&mut actor, |a| matches!(a.state, LoadState::Complete));
    assert!(actor.epoch > epoch);
    actor.publish_views();
    let changed = view(&rx, |s| matches!(s, LoadState::Complete));
    assert!(changed.revision > complete.revision);
    assert_eq!((changed.total, changed.rows), (3, 3));
    actor.command(Command::Directory(DirectoryCommand::Page { ticket: ticket(), revision: complete.revision, start: 0 }));
    assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)), "truly stale page must still be refused");
    actor.command(Command::Directory(DirectoryCommand::Page { ticket: ticket(), revision: changed.revision, start: 0 }));
    let DirectoryUpdate::Page { revision, rows, .. } = rx.recv_timeout(Duration::from_secs(1)).unwrap()
        else { panic!("new revision must return Page"); };
    assert_eq!(revision, changed.revision);
    assert_eq!(rows.iter().map(|r| r.entry.name.as_str()).collect::<Vec<_>>(), ["a.txt", "b.txt", "c.txt"]);
    println!("IDLE_VIEW_REVISION real_enumeration=true explicit_tick_order=true unchanged_idle_revision_retained=true same_revision_head_and_tail_pages=true new_epoch_stale_rejected=true native_USN=false");
}

fn pump(actor: &mut Actor, until: impl Fn(&Actor) -> bool) {
    let started=Instant::now();
    let deadline = super::diagnostics::deadline_or(started + Duration::from_secs(20));
    let(mut batches,mut rows,mut eof,mut events)=(0usize,0usize,0usize,0usize);
    let mut last_event=started;let mut max_accept=Duration::ZERO;let mut max_resume=Duration::ZERO;
    while !until(actor) {
        assert!(Instant::now() < deadline, "actor pump timeout: elapsed_ms={} rows={} batches={} eof={} events={} since_event_ms={} max_accept_ms={} max_resume_ms={} state={:?} epoch={} scan_active={} requested={} maintenance_ready={} stopped={} trace={}",
            started.elapsed().as_millis(),rows,batches,eof,events,last_event.elapsed().as_millis(),max_accept.as_millis(),max_resume.as_millis(),actor.state,actor.epoch,actor.scan_active,actor.requested.is_some(),actor.maintenance_ready,actor.stopped,super::diagnostics::snapshot());
        let phase=Instant::now();actor.release_and_resume();max_resume=max_resume.max(phase.elapsed());
        while let Some(event) = actor.session.try_scan().unwrap() {
            events+=1;last_event=Instant::now();
            match &event { Scan::Batch{entries,..}=>{batches+=1;rows+=entries.len();},Scan::ObservedEnd{..}=>eof+=1,_=>{} }
            let phase=Instant::now();actor.accept(event);max_accept=max_accept.max(phase.elapsed());
        }
        actor.maintenance_tick();
        thread::sleep(Duration::from_millis(2));
    }
    println!("PUMP_PROGRESS elapsed_ms={} rows={} batches={} eof={} events={} max_accept_ms={} max_resume_ms={}",started.elapsed().as_millis(),rows,batches,eof,events,max_accept.as_millis(),max_resume.as_millis());
}
#[test]
fn actor_gap_does_not_revive_failed_and_late_end_cannot_publish() {
    let f = Fixture::new("failed"); f.write("old.txt");
    let mut actor = Actor::open(f.options(), Some(f.gate.clone())).unwrap();
    pump(&mut actor, |a| matches!(a.state, LoadState::Complete));
    let q = request(&ViewOptions::default(), Scope::Subtree, &f.root.path).unwrap(); assert_eq!(actor.query(&q).unwrap().total, 1);
    f.gate.store(true, Ordering::Release); actor.command(Command::NotificationGap);
    pump(&mut actor, |a| matches!(a.state, LoadState::Loading)); let epoch = actor.epoch;
    actor.accept(Scan::End { root: f.root.path.clone(), epoch, state: LoadState::Failed("owned injected scan failure".into()), issues: 1 });
    let failed = actor.state.clone(); actor.command(Command::NotificationGap); actor.command(Command::Changed(vec![f.root.path.clone()]));
    actor.accept(Scan::End { root: f.root.path.clone(), epoch, state: LoadState::Complete, issues: 0 });
    assert_eq!(actor.state, failed); assert!(actor.requested.is_none()); assert_eq!(actor.query(&q).unwrap().entries[0].name, "old.txt");
    f.write("new.txt"); let (reply, _rx) = mpsc::sync_channel(1);
    actor.command(Command::Manage { request: 1, action: management::Action::Rebuild(f.root.clone()), reply });
    f.gate.store(false, Ordering::Release); pump(&mut actor, |a| matches!(a.state, LoadState::Complete));
    assert!(actor.epoch > epoch); assert_eq!(actor.query(&q).unwrap().total, 2);
    actor.accept(Scan::End { root: f.root.path.clone(), epoch, state: LoadState::Failed("late old failure".into()), issues: 1 });
    assert_eq!(actor.state, LoadState::Complete);
}

#[test]
fn actor_pause_releases_source_and_cache_pins_even_when_ui_backpressured() {
    let f = Fixture::new("pause"); f.write("old.txt"); let client = f.client();
    let (_tx, rx) = search(&client, &f.root, 0, RESPONSE_QUEUE); let v = view(&rx, |s| matches!(s, LoadState::Complete));
    // All 90 requests must be accepted, unlike an ignored try_send failure.
    // 16 reply slots + 64 pending slots + 16 command slots bound the pipeline.
    // No UI draining occurs until after the independent pause/release control.
    for _ in 0..90 { client.tx.send(Input::Command(Command::Directory(DirectoryCommand::Page { ticket: ticket(), revision: v.revision, start: 0 }))).unwrap(); }
    let parent_before = fm_platform_windows::locate(&f.base).unwrap();
    let pause = file_reads().pause(std::slice::from_ref(&f.base), &Cancel::default()).unwrap();
    // Common ancestor is no longer pinned by source scope OR cache owner.
    let moved = f.base.with_extension("temporarily-moved");
    std::fs::rename(&f.base, &moved).unwrap(); std::fs::rename(&moved, &f.base).unwrap();
    assert_eq!(fm_platform_windows::locate(&f.base).unwrap(), parent_before);
    client.send(Command::ReleaseReadPause { guard: pause, paths: vec![f.base.clone()], resume: vec![] }).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while file_reads().paused(&f.root.path, true) { assert!(Instant::now() < deadline); thread::sleep(Duration::from_millis(5)); }
    // Drain old pages; then prove a new complete scan and direct cache pause.
    let _ = view(&rx, |s| matches!(s, LoadState::Complete));
    let cache = f.base.join("cache"); let pause = file_reads().pause(std::slice::from_ref(&cache), &Cancel::default()).unwrap();
    let moved = f.base.join("cache-temporarily-moved"); std::fs::rename(&cache, &moved).unwrap(); std::fs::rename(&moved, &cache).unwrap();
    drop(pause); let _ = view(&rx, |s| matches!(s, LoadState::Complete));
    println!("R9_ACTOR_PAUSE source_ancestor_rename=true cache_rename=true all_pins_released=true control_under_UI_backpressure=true");
}

#[test]
fn actor_session_cancel_after_seal_prevents_publication() {
    let f = Fixture::new("seal-cancel"); f.write("old.txt"); let client = f.client();
    let (_tx, rx) = search(&client, &f.root, 0, RESPONSE_QUEUE); let _ = view(&rx, |s| matches!(s, LoadState::Complete));
    f.gate.store(true, Ordering::Release); f.write("new.txt"); client.send(Command::NotificationGap).unwrap();
    let _ = view(&rx, |s| matches!(s, LoadState::Loading));
    let barrier = Arc::new(Barrier::new(2)); let hook = barrier.clone();
    let (entered_tx, entered_rx) = mpsc::sync_channel(1);
    client.tx.send(Input::BeforePublish(Box::new(move || { entered_tx.send(()).unwrap(); hook.wait(); }))).unwrap();
    // Ordered normal-queue command proves the hook has been installed.
    let (ack, ack_rx) = mpsc::sync_channel(1);
    client.send(Command::Search { ticket: Ticket { session: 99981, ..ticket() }, path: f.root.path.clone(), expected: Some(f.root.id), scope: Scope::Global,
        options: Default::default(), query_generation: 1, cancel: Default::default(), reply: ack }).unwrap();
    assert!(matches!(ack_rx.recv_timeout(Duration::from_secs(5)).unwrap(), DirectoryUpdate::Error { .. }));
    f.gate.store(false, Ordering::Release); entered_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    let root = f.root.path.clone(); let (pause_tx, pause_rx) = mpsc::sync_channel(1);
    let pauser = thread::spawn(move || { pause_tx.send(file_reads().pause(&[root], &Cancel::default())).unwrap(); });
    let deadline = Instant::now() + Duration::from_secs(2);
    while !file_reads().paused(&f.root.path, true) { assert!(Instant::now() < deadline); thread::yield_now(); }
    barrier.wait(); let pause = pause_rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap(); pauser.join().unwrap();
    // While released the actor retains the old known published count, not new=2.
    let during = status(&client); assert_eq!(during.roots[0].entries, 1); assert!(!matches!(during.roots[0].state, LoadState::Complete));
    f.gate.store(true, Ordering::Release); drop(pause);
    let loading = view(&rx, |s| matches!(s, LoadState::Loading)); assert_eq!(loading.total, 1);
    assert_eq!(page(&client, &rx, loading.revision, 0)[0].entry.name, "old.txt");
    f.gate.store(false, Ordering::Release); let v = view(&rx, |s| matches!(s, LoadState::Complete)); assert_eq!(v.total, 2);
}

#[test]
fn actor_cache_pause_after_followup_preserves_retry_and_resumes() {
    let f = Fixture::new("cache-seal-cancel"); f.write("old.txt"); let client = f.client();
    let (_tx, rx) = search(&client, &f.root, 0, RESPONSE_QUEUE); let _ = view(&rx, |s| matches!(s, LoadState::Complete));
    f.gate.store(true, Ordering::Release); f.write("new.txt"); client.send(Command::NotificationGap).unwrap();
    let _ = view(&rx, |s| matches!(s, LoadState::Loading));
    let barrier = Arc::new(Barrier::new(2)); let hook = barrier.clone();
    let (entered_tx, entered_rx) = mpsc::sync_channel(1);
    client.tx.send(Input::BeforePublish(Box::new(move || { entered_tx.send(()).unwrap(); hook.wait(); }))).unwrap();
    // Ordered normal-queue command proves the hook has been installed.
    let (ack, ack_rx) = mpsc::sync_channel(1);
    client.send(Command::Search { ticket: Ticket { session: 99981, ..ticket() }, path: f.root.path.clone(), expected: Some(f.root.id), scope: Scope::Global,
        options: Default::default(), query_generation: 1, cancel: Default::default(), reply: ack }).unwrap();
    assert!(matches!(ack_rx.recv_timeout(Duration::from_secs(5)).unwrap(), DirectoryUpdate::Error { .. }));
    f.gate.store(false, Ordering::Release); entered_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    let root = f.base.join("cache"); let (pause_tx, pause_rx) = mpsc::sync_channel(1);
    let pauser = thread::spawn(move || { pause_tx.send(file_reads().pause(&[root], &Cancel::default())).unwrap(); });
    let deadline = Instant::now() + Duration::from_secs(2);
    while !file_reads().paused(&f.base.join("cache"), true) { assert!(Instant::now() < deadline); thread::yield_now(); }
    barrier.wait(); let pause = pause_rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap(); pauser.join().unwrap();
    // Released Inspect retains last successful sample with explicit provenance;
    // it must not invent a fresh sample or convert pause into source failure.
    // Snapshot retention is still checked by the old.txt page after resuming.
    assert!(file_reads().paused(&f.base.join("cache"), true));
    let (inspect_tx, inspect_rx) = mpsc::sync_channel(1);
    client.send(Command::Manage { request: 992, action: management::Action::Inspect, reply: inspect_tx }).unwrap();
    let inspection = inspect_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(inspection.request, 992);
    let paused=inspection.result.expect("released inspection is state, not a source failure");
    assert_eq!(paused.roots.len(),1);assert!(paused.roots[0].paused);assert_eq!(paused.roots[0].entries,1);
    assert!(!matches!(paused.roots[0].state,LoadState::Failed(_)));assert!(paused.database_bytes>0);
    assert!(paused.startup_recovery.as_deref().unwrap_or("").contains("last successful sample"));
    f.gate.store(true, Ordering::Release); drop(pause);
    let loading = view(&rx, |s| matches!(s, LoadState::Loading)); assert_eq!(loading.total, 1);
    assert_eq!(page(&client, &rx, loading.revision, 0)[0].entry.name, "old.txt");
    f.gate.store(false, Ordering::Release); let v = view(&rx, |s| matches!(s, LoadState::Complete)); assert_eq!(v.total, 2);
    let resumed = status(&client); assert_eq!(resumed.roots[0].entries, 2);
    assert!(matches!(resumed.roots[0].state, LoadState::Complete));
}

#[test]
fn actor_rejects_restricted_authority_and_existing_cache_before_adoption() {
    let f = Fixture::new("authority");
    let mut options = f.options(); options.authority = read_scope::ReadBinding::Private { version: 1, roots: vec![f.root.clone()] };
    assert!(Client::start_fresh(options).is_err()); assert!(!f.base.join("cache").exists());
    let mut options = f.options(); options.authority = read_scope::ReadBinding::InspectStore { version: 1, cache: f.root.clone() };
    assert!(Client::start_fresh(options).is_err()); assert!(!f.base.join("cache").exists());
    std::fs::create_dir(f.base.join("cache")).unwrap(); std::fs::write(f.base.join("cache\\owner.lock"), "foreign marker").unwrap();
    assert!(Client::start_fresh(f.options()).is_err()); assert_eq!(std::fs::read(f.base.join("cache\\owner.lock")).unwrap(), b"foreign marker");
}

#[test]
fn actor_monitor_pending_failure_and_loss_gate_real_enumeration_publication() {
    let f = Fixture::new("monitor-barrier"); f.write("old.txt");
    // Deterministic registration-state seam only. The scanner is production;
    // this test makes no claim to exercise the OS watcher or native USN reader.
    let mut actor = Actor::open(f.options(), None).unwrap(); actor.notify = true; actor.monitor_test = Some(false);
    actor.release_and_resume(); assert_eq!(actor.epoch, 0); assert!(matches!(actor.state, LoadState::Partial(_)));
    actor.monitor_test = Some(true); pump(&mut actor, |a| matches!(a.state, LoadState::Complete));
    let q = request(&ViewOptions::default(), Scope::Subtree, &f.root.path).unwrap(); assert_eq!(actor.query(&q).unwrap().total, 1);
    f.write("new.txt"); actor.monitor_test = Some(false); assert!(actor.monitor_lost()); actor.invalidate(false);
    // Loss invalidates even a queued old successful End; no false new Complete.
    actor.accept(Scan::End { root: f.root.path.clone(), epoch: actor.epoch, state: LoadState::Complete, issues: 0 });
    assert!(!matches!(actor.state, LoadState::Complete));
    // Avoid starting a real native watcher in the state-seam test after release.
    actor.notify = false; pump(&mut actor, |a| matches!(a.state, LoadState::Complete));
    assert_eq!(actor.query(&q).unwrap().total, 2);
}

#[test]
fn actor_rejects_case_alias_cache_inside_source_before_creation() {
    let f = Fixture::new("case-alias");
    let mut options = f.options();
    options.cache_parent = PathBuf::from(f.root.path.to_string_lossy().to_uppercase());
    assert!(Client::start_fresh(options).is_err()); assert!(!f.root.path.join("cache").exists());
}

#[test]
fn actor_more_than_sixteen_generations_reclaim_history_without_database_reset() {
    let f = Fixture::new("generation-budget"); f.write("retained.txt");
    let mut actor = Actor::open(f.options(), None).unwrap();
    pump(&mut actor, |a| matches!(a.state, LoadState::Complete));
    let cache_id = fm_platform_windows::locate(&f.base.join("cache")).unwrap();
    let q = request(&ViewOptions::default(), Scope::Subtree, &f.root.path).unwrap();
    for n in 1..24 {
        f.write(&format!("new-{n:02}.txt"));
        actor.invalidate(true); pump(&mut actor, |a| matches!(a.state, LoadState::Complete));
        assert_eq!(actor.query(&q).unwrap().total,n+1);
        assert!(!actor.stopped); assert_eq!(fm_platform_windows::locate(&f.base.join("cache")).unwrap(),cache_id);
        pump(&mut actor, |a| a.maintenance_ready);
        let cap=actor.session.capability().unwrap();
        assert!(actor.session.with_source(&cap,|s,_|Ok(s.publisher.maintenance_test_candidate().is_none())).unwrap());
    }
    assert!(actor.maintenance_steps.iter().all(|p|p.removed<=128));
    assert!(actor.maintenance_steps.iter().filter(|p|p.done).count()>=23);
    println!("R13_REAL_ENUMERATION rebuilds=24 latest_rows=24 cache_identity_unchanged=true max_removed_per_step={} committed_steps={} native_USN=false no_file_shrink_claim=true",
        actor.maintenance_steps.iter().map(|p|p.removed).max().unwrap(),actor.maintenance_steps.len());
}

#[path = "compact_runtime_maintenance_tests.rs"]
mod maintenance;

#[test]
fn actor_accepted_terminal_issues_reach_view_while_late_end_and_failed_latch_stay_unchanged() {
    let f = Fixture::new("terminal-issues"); f.write("retained.txt");
    let mut actor = Actor::open(f.options(), Some(f.gate.clone())).unwrap();
    pump(&mut actor, |a| matches!(a.state, LoadState::Complete));
    let old_epoch = actor.epoch;
    let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
    actor.command(Command::Search { ticket: ticket(), path: f.root.path.clone(), expected: Some(f.root.id),
        scope: Scope::Subtree, options: Default::default(), query_generation: 17, cancel: Cancel::default(), reply });
    f.gate.store(true, Ordering::Release); actor.invalidate(true);
    pump(&mut actor, |a| matches!(a.state, LoadState::Loading)); let epoch = actor.epoch;
    actor.accept(Scan::End { root: f.root.path.clone(), epoch,
        state: LoadState::Partial("three unreadable observations".into()), issues: 3 });
    actor.publish_views();
    let partial = view(&rx, |s| matches!(s, LoadState::Partial(_)));
    assert_eq!((partial.issues, partial.total), (3, 1));
    let partial_state = actor.state.clone();
    for (late_epoch, state, issues) in [(epoch, LoadState::Complete, 0),
        (epoch, LoadState::Failed("late terminal".into()), 99),
        (old_epoch, LoadState::Partial("old epoch".into()), 42)] {
        actor.accept(Scan::End { root: f.root.path.clone(), epoch: late_epoch, state, issues });
        assert_eq!(actor.state, partial_state); assert_eq!(actor.issues, 3);
    }
    actor.invalidate(true); pump(&mut actor, |a| matches!(a.state, LoadState::Loading)); let failed_epoch = actor.epoch;
    actor.accept(Scan::End { root: f.root.path.clone(), epoch: failed_epoch,
        state: LoadState::Failed("first accepted failure".into()), issues: 7 });
    actor.publish_views(); let failed = view(&rx, |s| matches!(s, LoadState::Failed(_)));
    assert_eq!((failed.issues, failed.total), (7, 1));
    actor.command(Command::NotificationGap);
    actor.accept(Scan::End { root: f.root.path.clone(), epoch: failed_epoch, state: LoadState::Complete, issues: 0 });
    assert_eq!(actor.state, failed.state); assert_eq!(actor.issues, 7); assert!(actor.requested.is_none());
    actor.invalidate(true); f.gate.store(false, Ordering::Release);
    pump(&mut actor, |a| matches!(a.state, LoadState::Complete)); actor.publish_views();
    assert_eq!(view(&rx, |s| matches!(s, LoadState::Complete)).issues, 0);
}

#[test]
fn actor_paused_page_is_deferred_and_real_query_failure_is_not_hidden() {
    let f = Fixture::new("typed-page-pause"); f.write("retained.txt");
    let mut actor = Actor::open(f.options(), None).unwrap(); pump(&mut actor, |a| matches!(a.state, LoadState::Complete));
    let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
    actor.command(Command::Search { ticket: ticket(), path: f.root.path.clone(), expected: Some(f.root.id),
        scope: Scope::Subtree, options: Default::default(), query_generation: 17, cancel: Cancel::default(), reply });
    actor.publish_views(); let v = view(&rx, |s| matches!(s, LoadState::Complete));
    let mut unsupported = actor.panels[&ticket().session].request.clone(); unsupported.scope = Scope::Global;
    assert!(matches!(actor.query(&unsupported), Err(QueryFailure::Failure(_))));
    actor.panels.get_mut(&ticket().session).unwrap().request = unsupported;
    actor.page(ticket(), v.revision, 0);
    assert!(matches!(rx.recv_timeout(Duration::from_secs(1)).unwrap(), DirectoryUpdate::Error { .. }), "genuine query failure remains Error");
    actor.panels.get_mut(&ticket().session).unwrap().request.scope = Scope::Subtree;
    // Race a real pause AFTER the candidate read but BEFORE result publication.
    let barrier = Arc::new(Barrier::new(2)); let hook = barrier.clone(); let root = f.root.path.clone();
    actor.before_query_return = Some(Box::new(move || {
        hook.wait(); let deadline = Instant::now() + Duration::from_secs(2);
        while !file_reads().paused(&root, true) { assert!(Instant::now() < deadline); thread::yield_now(); }
    }));
    let root = f.root.path.clone(); let (pause_tx, pause_rx) = mpsc::sync_channel(1);
    let pauser = thread::spawn(move || { barrier.wait(); pause_tx.send(file_reads().pause(&[root], &Cancel::default())).unwrap(); });
    actor.page(ticket(), v.revision, 0);
    assert!(matches!(rx.recv_timeout(Duration::from_secs(1)).unwrap(), DirectoryUpdate::PageDeferred { ticket: t, revision, start: 0 } if t == ticket() && revision == v.revision));
    assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)), "pause is neither an Error nor a successful empty Page");
    let deadline = Instant::now() + Duration::from_secs(3);
    let pause = loop {
        actor.release_and_resume();
        if let Ok(result) = pause_rx.try_recv() { break result.unwrap(); }
        assert!(Instant::now() < deadline); thread::sleep(Duration::from_millis(2));
    };
    pauser.join().unwrap(); assert!(actor.session.is_released());
    drop(pause); pump(&mut actor, |a| matches!(a.state, LoadState::Complete));
}

#[test]
fn actor_continuous_controls_keep_status_bounded_without_dropping_fifo_responses() {
    let f = Fixture::new("bounded-output"); f.write("retained.txt");
    let mut actor = Actor::open(f.options(), None).unwrap(); pump(&mut actor, |a| matches!(a.state, LoadState::Complete));
    let (reply, _blocked_receiver) = mpsc::sync_channel(1);
    actor.command(Command::Search { ticket: ticket(), path: f.root.path.clone(), expected: Some(f.root.id),
        scope: Scope::Subtree, options: Default::default(), query_generation: 17, cancel: Cancel::default(), reply });
    actor.publish_views(); let revision = actor.panels[&ticket().session].revision;
    for _ in 0..NORMAL_PENDING_HIGH_WATER { actor.page(ticket(), revision, 0); }
    assert_eq!(actor.pending.len(), NORMAL_PENDING_HIGH_WATER);
    assert!(actor.pending.iter().all(|(_, event)| matches!(event, DirectoryUpdate::Page { .. })));
    for _ in 0..1000 {
        actor.command(Command::ResumeIfRootMatches { ticket: ticket(), cancel: Cancel::default() });
        actor.publish_views();
        assert_eq!(actor.pending.len(), NORMAL_PENDING_HIGH_WATER, "controls must not append unbounded FIFO output");
        let panel = &actor.panels[&ticket().session];
        assert!(panel.pending_view.is_some()); assert!(panel.pending_error.is_none());
    }
    // Existing per-command responses were not coalesced, silently discarded, or
    // converted into a generic status. Only explicit Close retires this panel.
    assert!(actor.pending.iter().all(|(_, event)| matches!(event, DirectoryUpdate::Page { .. })));
    actor.command(Command::Directory(DirectoryCommand::Close(ticket().session)));
    assert!(actor.pending.len() == 0 && actor.panels.is_empty());
}

fn flush_file(path: &Path, bytes: &[u8]) {
    use std::io::Write;
    let mut file = std::fs::File::create(path).unwrap(); file.write_all(bytes).unwrap(); file.sync_all().unwrap(); drop(file);
}
fn watcher_snapshot(client: &Client, rx: &Receiver<DirectoryUpdate>, after: u64, expected: &[(&str, u64)]) -> ViewSummary {
    let deadline = Instant::now() + Duration::from_secs(25); let mut current = None::<ViewSummary>;
    loop {
        assert!(Instant::now() < deadline, "real watcher did not publish expected snapshot after revision {after}");
        let event = match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(event) => event, Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(e) => panic!("real watcher actor disconnected: {e}"),
        };
        match event {
            DirectoryUpdate::Error { message, .. } => panic!("real watcher query failed: {message}"),
            DirectoryUpdate::View(v) if matches!(v.state, LoadState::Failed(_)) => panic!("real watcher root failed: {:?}", v.state),
            DirectoryUpdate::View(v) if v.revision > after && matches!(v.state, LoadState::Complete) && v.total == expected.len() => {
                client.send(Command::Directory(DirectoryCommand::Page { ticket: ticket(), revision: v.revision, start: 0 })).unwrap(); current = Some(v);
            },
            DirectoryUpdate::Page { revision, rows, .. } if current.as_ref().is_some_and(|v| v.revision == revision) => {
                let actual = rows.iter().map(|r| (r.entry.name.as_str(), r.entry.size)).collect::<Vec<_>>();
                if actual == expected { return current.unwrap(); }
            },
            DirectoryUpdate::PageDeferred { .. } => { current = None; },
            _ => {},
        }
    }
}

#[test]
fn actor_real_ordinary_watch_manager_updates_and_releases_before_pause_ack() {
    let f = Fixture::new("real-ordinary-watch"); flush_file(&f.root.path.join("old.txt"), b"old");
    let mut options = f.options(); options.native_notifications = true;
    let client = Client::start_fresh(options).unwrap(); let (_reply, rx) = search(&client, &f.root, 0, RESPONSE_QUEUE);
    // Complete is possible only after WatchManager's actual registration ACK.
    // No monitor_test override, injected notification, Changed, or manual refresh.
    let baseline = watcher_snapshot(&client, &rx, 0, &[("old.txt", 3)]);
    flush_file(&f.root.path.join("old.txt"), &[b'a'; 1024]); flush_file(&f.root.path.join("created.txt"), b"created");
    let changed = watcher_snapshot(&client, &rx, baseline.revision, &[("created.txt", 7), ("old.txt", 1024)]);
    let pause_started = Instant::now();
    let pause = file_reads().pause(std::slice::from_ref(&f.base), &Cancel::default()).unwrap();
    let pause_ms = pause_started.elapsed().as_millis();
    // This rename can succeed only after source pins, native monitor handle,
    // scanner handles and the sibling cache's common ancestor pins all close.
    let moved = f.base.with_extension("watch-paused"); std::fs::rename(&f.base, &moved).unwrap(); std::fs::rename(&moved, &f.base).unwrap();
    flush_file(&f.root.path.join("during-pause.txt"), b"paused");
    client.send(Command::ReleaseReadPause { guard: pause, paths: vec![f.base.clone()], resume: vec![] }).unwrap();
    let resumed = watcher_snapshot(&client, &rx, changed.revision, &[("created.txt", 7), ("during-pause.txt", 6), ("old.txt", 1024)]);
    // Prove a fresh native monitor, not just the forced post-pause baseline.
    flush_file(&f.root.path.join("old.txt"), &[b'b'; 2048]);
    let final_view = watcher_snapshot(&client, &rx, resumed.revision, &[("created.txt", 7), ("during-pause.txt", 6), ("old.txt", 2048)]);
    assert_eq!(final_view.issues, 0); assert!(!status(&client).roots[0].cursor_committed);
    println!("R9_REAL_WATCHER actual_WatchManager=true registration_ACK_before_baseline=true modify_and_create=true flush_all=true pause_release_rename=true resume_native_notify=true pause_ms={pause_ms} native_USN=false");
}

// This 2000-file baseline is setup, not the pause/ACK latency contract.
// Only this setup gets 120 seconds. Generic pump stays 20 seconds.
// Checks around synchronous steps cannot preempt a filesystem/SQL call;
// the outer owned Job remains the process deadline.
#[track_caller]
fn setup_cache_pause_baseline(actor: &mut Actor, expected_rows: usize) {
    let caller = std::panic::Location::caller();
    let started = Instant::now();
    let deadline = started + Duration::from_secs(120);
    let mut report_at = started + Duration::from_secs(5);
    let (mut events, mut batches, mut received_scan_rows) = (0usize, 0usize, 0usize);
    let mut last = String::from("no scan event");
    println!("CACHE_PAUSE_SETUP begin caller={caller} expected_rows={expected_rows} limit_ms=120000");
    while !matches!(actor.state, LoadState::Complete) {
        assert!(Instant::now() < deadline,
            "cache pause baseline setup timeout caller={caller} elapsed_ms={} state={} epoch={} events={events} batches={batches} received_scan_rows={received_scan_rows}/{expected_rows} last={last}",
            started.elapsed().as_millis(), test_state_summary(&actor.state), actor.epoch);
        assert!(!matches!(actor.state, LoadState::Failed(_) | LoadState::Cancelled | LoadState::Partial(_)),
            "cache pause baseline setup terminated caller={caller} elapsed_ms={} state={} epoch={} received_scan_rows={received_scan_rows}/{expected_rows} last={last}",
            started.elapsed().as_millis(), test_state_summary(&actor.state), actor.epoch);
        actor.release_and_resume();
        while let Some(event) = actor.session.try_scan().unwrap() {
            events += 1;
            last = match &event {
                Scan::Batch { epoch, entries, .. } => {
                    batches += 1; received_scan_rows += entries.len();
                    format!("Batch epoch={epoch} rows={}", entries.len())
                }
                Scan::End { epoch, state, issues, .. } =>
                    format!("End epoch={epoch} issues={issues} state={}", test_state_summary(state)),
                Scan::ObservedEnd { epoch, issues, .. } => format!("ObservedEnd epoch={epoch} issues={issues}"),
                Scan::Backend { epoch, .. } => format!("Backend epoch={epoch}"),
                Scan::NormalBaseline { epoch, .. } => format!("NormalBaseline epoch={epoch}"),
                Scan::Remove { epoch, paths, .. } => format!("Remove epoch={epoch} paths={}", paths.len()),
            };
            actor.accept(event);
            assert!(Instant::now() < deadline,
                "cache pause baseline setup timeout after accept caller={caller} elapsed_ms={} state={} epoch={} events={events} batches={batches} received_scan_rows={received_scan_rows}/{expected_rows} last={last}",
                started.elapsed().as_millis(), test_state_summary(&actor.state), actor.epoch);
            if Instant::now() >= report_at {
                println!("CACHE_PAUSE_SETUP progress caller={caller} elapsed_ms={} state={} epoch={} events={events} batches={batches} received_scan_rows={received_scan_rows}/{expected_rows} last={last}",
                    started.elapsed().as_millis(), test_state_summary(&actor.state), actor.epoch);
                report_at = Instant::now() + Duration::from_secs(5);
            }
        }
        actor.maintenance_tick();
        if Instant::now() >= report_at {
            println!("CACHE_PAUSE_SETUP progress caller={caller} elapsed_ms={} state={} epoch={} events={events} batches={batches} received_scan_rows={received_scan_rows}/{expected_rows} last={last}",
                started.elapsed().as_millis(), test_state_summary(&actor.state), actor.epoch);
            report_at = Instant::now() + Duration::from_secs(5);
        }
        thread::sleep(Duration::from_millis(2));
    }
    assert!(Instant::now() < deadline, "cache pause baseline setup exceeded 120 seconds: elapsed_ms={}", started.elapsed().as_millis());
    assert_eq!(received_scan_rows, expected_rows, "baseline must consume all fixture rows before cancellation probe");
    println!("CACHE_PAUSE_SETUP complete caller={caller} elapsed_ms={} epoch={} events={events} batches={batches} received_scan_rows={received_scan_rows}/{expected_rows} last={last}",
        started.elapsed().as_millis(), actor.epoch);
}

#[test]
fn actor_direct_cache_pause_cancels_inflight_query_without_source_cancel() {
    let f = Fixture::new("cache-sql-progress-pause");
    let fixture_started = Instant::now();
    for i in 0..2000 { f.write(&format!("visible-{i:04}.txt")); }
    println!("CACHE_PAUSE_SETUP fixture_created rows=2000 elapsed_ms={}", fixture_started.elapsed().as_millis());
    let open_started = Instant::now();
    let mut actor = Actor::open(f.options(), None).unwrap();
    println!("CACHE_PAUSE_SETUP actor_opened elapsed_ms={}", open_started.elapsed().as_millis());
    setup_cache_pause_baseline(&mut actor, 2000);
    let all = request(&ViewOptions::default(), Scope::Subtree, &f.root.path).unwrap();
    assert_eq!(actor.query(&all).unwrap().total, 2000);
    let source_cap = actor.session.capability().unwrap();
    let cache_cancel = actor.session.with_source(&source_cap, |s, _| Ok(s.cache_guard.cancel.clone())).unwrap();
    let cache = f.base.join("cache");
    let (signal_tx, signal_rx) = mpsc::sync_channel(1);
    let (pause_tx, pause_rx) = mpsc::sync_channel(1);
    let pause_path = cache.clone();
    let pauser = thread::spawn(move || {
        if signal_rx.recv_timeout(Duration::from_secs(10)).is_err() {
            let _ = pause_tx.send(Err("Query cancellation probe did not reach callback 16".to_string()));
            return;
        }
        let _ = pause_tx.send(file_reads().pause(&[pause_path], &Cancel::default()));
    });
    let calls = Arc::new(AtomicU64::new(0)); let observed = calls.clone(); let probe_path = cache.clone();
    actor.query_cancel_probe = Some(Arc::new(move || {
        if observed.fetch_add(1, Ordering::AcqRel) + 1 == 16 {
            signal_tx.send(()).unwrap();
            let deadline = Instant::now() + Duration::from_secs(2);
            while !file_reads().paused(&probe_path, true) {
                assert!(Instant::now() < deadline, "cache pause did not enter admission");
                thread::yield_now();
            }
        }
    }));
    // Keep the 2000-row, show_hidden=true, zero-match fixture and callback 16.
    // This probe synchronizes a real external cache pause; it NEVER supplies
    // cancel truth values. Rust checkpoints and SQLite progress callbacks can
    // interleave, so this test proves in-flight query cancellation, NOT the
    // exact native SQL interruption point. Core Q2 tests cover that separately.
    let absent = request(&ViewOptions { query: Some("definitely-absent-r9-cache-pause".into()),
        show_hidden: true, ..Default::default() }, Scope::Subtree, &f.root.path).unwrap();
    let result = actor.query(&absent);
    let callbacks = calls.load(Ordering::Acquire);
    actor.query_cancel_probe = None;
    assert!(callbacks >= 16, "fixture must reach cancellation callback 16, got {callbacks}");
    assert!(cache_cancel.is_cancelled());
    assert!(!source_cap.is_cancelled(), "direct sibling-cache pause must not already be a source pause");
    assert!(!file_reads().paused(&f.root.path, true));
    assert!(matches!(pause_rx.try_recv(), Err(mpsc::TryRecvError::Empty)), "no ACK while the cache owner still holds handles");
    // Release/join/close before asserting query success/failure. A regression
    // still performs bounded teardown instead of stranding the pause thread.
    let deadline = Instant::now() + Duration::from_secs(3);
    let pause = loop {
        actor.release_and_resume();
        if let Ok(result) = pause_rx.try_recv() { break result.unwrap(); }
        assert!(Instant::now() < deadline, "cache owner did not release before ACK");
        thread::sleep(Duration::from_millis(2));
    };
    pauser.join().unwrap(); assert!(actor.session.is_released());
    assert!(source_cap.is_cancelled(), "actor forwards cache cancellation only during release polling");
    let moved = f.base.join("cache-paused-moved");
    std::fs::rename(&cache, &moved).unwrap(); std::fs::rename(&moved, &cache).unwrap();
    drop(pause);
    pump(&mut actor, |a| matches!(a.state, LoadState::Complete));
    assert_eq!(actor.query(&all).unwrap().total, 2000);
    assert_eq!(actor.query(&absent).unwrap().total, 0);
    assert!(matches!(result, Err(QueryFailure::Paused)), "cache-only in-flight query cancellation must retain typed Paused, got {result:?}");
    // The actual Failure branch and core I/O/Unknown priority are unchanged.
    // Genuine query failures still remain Failure after fresh admission.
    let mut unsupported = all; unsupported.scope = Scope::Global;
    assert!(matches!(actor.query(&unsupported), Err(QueryFailure::Failure(_))));
    println!("R9_CACHE_QUERY_PAUSE cancellation_probe_callbacks={callbacks} trigger=16 zero_match=true source_cancel_before_poll=false cache_cancel=true typed_paused=true ACK_after_close=true cache_rename=true resumed_rows=2000 sql_interrupt_location_proven=false");
}

#[test]
fn actor_terminal_query_failure_stops_retries_and_releases_real_pins_without_receipt() {
    let f = Fixture::new("terminal-read-release"); f.write("retained.txt");
    let mut actor = Actor::open(f.options(), Some(f.gate.clone())).unwrap();
    pump(&mut actor, |a| matches!(a.state, LoadState::Complete));
    let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
    actor.command(Command::Search { ticket: ticket(), path: f.root.path.clone(), expected: Some(f.root.id),
        scope: Scope::Subtree, options: Default::default(), query_generation: 17, cancel: Cancel::default(), reply });
    actor.publish_views(); let original = view(&rx, |s| matches!(s, LoadState::Complete));
    f.gate.store(true, Ordering::Release); actor.invalidate(true);
    pump(&mut actor, |a| matches!(a.state, LoadState::Loading));
    let cap = actor.session.capability().unwrap();
    let stage_cancel = actor.session.with_source(&cap, |s, _| {
        let stage = s.publisher.cancel().unwrap();
        // Terminal-state propagation only, not native I/O/Unknown injection.
        s.publisher.stop_store_for_read_test(); Ok(stage)
    }).unwrap();
    actor.page(ticket(), original.revision, 0);
    let DirectoryUpdate::Error { message: first, .. } = rx.recv_timeout(Duration::from_secs(1)).unwrap() else { panic!("terminal query must report original failure") };
    assert!(actor.stopped); assert_eq!(actor.state, LoadState::Failed(first.clone()));
    assert!(stage_cancel.is_cancelled()); assert!(actor.requested.is_none());
    assert!(actor.session.release_requested()); assert!(actor.receipt.is_none());
    actor.publish_views(); let failed = view(&rx, |s| matches!(s, LoadState::Failed(_)));
    assert_eq!(failed.state, LoadState::Failed(first.clone())); assert_eq!(failed.total, 1);
    let query = request(&ViewOptions::default(), Scope::Subtree, &f.root.path).unwrap();
    assert!(matches!(actor.query(&query), Err(QueryFailure::Failure(ref message)) if message==&first));
    actor.command(Command::Changed(vec![f.root.path.clone()])); actor.command(Command::NotificationGap);
    let (reply, manage_rx) = mpsc::sync_channel(1);
    actor.command(Command::Manage { request: 771, action: management::Action::Rebuild(f.root.clone()), reply });
    assert!(manage_rx.recv_timeout(Duration::from_secs(1)).unwrap().result.is_err());
    assert!(actor.requested.is_none());
    let deadline = Instant::now() + Duration::from_secs(3);
    while !actor.session.is_released() {
        actor.release_and_resume(); assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(2));
    }
    assert!(actor.receipt.is_none(), "terminal close cannot mint clean recovery authority");
    assert_eq!(actor.state, LoadState::Failed(first.clone()), "cleanup must not replace the first query failure");
    let pause = file_reads().pause(std::slice::from_ref(&f.base), &Cancel::default()).unwrap();
    let moved = f.base.with_extension("terminal-handles-released");
    std::fs::rename(&f.base, &moved).unwrap(); std::fs::rename(&moved, &f.base).unwrap(); drop(pause);
    actor.release_and_resume(); actor.command(Command::NotificationGap); actor.release_and_resume();
    assert!(actor.stopped && actor.session.is_released()); assert!(actor.requested.is_none() && actor.receipt.is_none());
    assert!(matches!(actor.query(&query), Err(QueryFailure::Failure(ref message)) if message==&first));
    assert_eq!(actor.state, LoadState::Failed(first));
    println!("R9_TERMINAL_QUERY_RELEASE seam=instance_terminal_latch native_IO=false root_failed=true original_error_retained=true stage_cancelled=true no_receipt=true no_auto_reopen=true ancestor_rename=true");
}

#[path="compact_runtime_observed_tests.rs"]
mod observed;

#[path="compact_registered_runtime_tests.rs"] mod registered;

#[path="compact_search_session_tests.rs"] mod search_session;

#[test]
fn actor_automatic_status_reports_actual_footprint_and_no_fixture_total_ceiling(){
 let f=Fixture::new("s3-status");let options=f.options();assert_eq!(options.capacity,crate::capacity_runtime::compact::Capacity::Automatic);assert_eq!(options.generation_rows,None);assert_eq!(options.generation_bytes,None);
 let mut actor=Actor::open(options,None).unwrap();let status=actor.status().unwrap();assert_eq!(status.schema,6);assert!(status.automatic_capacity);assert_eq!(status.configured_budget_bytes,None);assert_eq!(status.budget_bytes,0);assert!(status.database_bytes>0);
 let cap=actor.session.capability().unwrap();let actual=actor.session.with_source(&cap,|s,_|s.publisher.disk_footprint()).unwrap();assert_eq!(status.database_bytes,actual);
}

#[test]
fn actor_cancel_status_keeps_pre_cancel_sample_without_reopening_storage(){
 let f=Fixture::new("s3-cancel-status");let mut actor=Actor::open(f.options(),None).unwrap();let before=actor.status().unwrap().database_bytes;
 let(tx,rx)=mpsc::sync_channel(1);actor.command(Command::Manage{request:701,action:management::Action::CancelBuild(f.root.clone()),reply:tx});
 let reply=rx.try_recv().unwrap();assert_eq!(reply.request,701);let status=reply.result.unwrap();assert_eq!(status.database_bytes,before);assert!(status.roots[0].paused);assert!(status.startup_recovery.unwrap().contains("before cancellation"));assert!(actor.session.capability().is_none());assert_eq!(actor.status().unwrap().database_bytes,before);
}

#[test]
fn failed_actor_explicit_rebuild_is_pending_before_real_begin(){
 let f=Fixture::new("status-failed-rebuild");f.write("owned.txt");let mut a=Actor::open(f.options(),None).unwrap();pump(&mut a,|a|matches!(a.state,LoadState::Complete));
 // Controlled runtime failure; real Store and management/rebuild paths remain intact.
 a.fail("controlled runtime failure".into());assert!(!a.status().unwrap().roots[0].work_pending);
 let(tx,rx)=mpsc::sync_channel(1);a.command(Command::Manage{request:881,action:management::Action::Rebuild(f.root.clone()),reply:tx});let status=rx.try_recv().unwrap().result.unwrap();assert!(status.roots[0].work_pending);assert!(matches!(a.state,LoadState::Failed(_)));assert!(status.roots[0].reason.contains("[filesmate-phase:v1:requested]"));
 pump(&mut a,|a|matches!(a.state,LoadState::Complete));assert_eq!(a.status().unwrap().roots[0].entries,1);
}
#[test]
fn queued_resume_stage_wins_over_stale_scan_active(){
 let f=Fixture::new("status-queued-not-scan");let mut a=Actor::open(f.options(),None).unwrap();a.scan_active=true;a.requested=Some(Start::Automatic);assert!(a.lifecycle_status_reason().contains("[filesmate-phase:v1:requested]"));assert!(!a.lifecycle_status_reason().contains("[filesmate-phase:v1:scan]"));
}
