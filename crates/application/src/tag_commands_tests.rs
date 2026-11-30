use super::*;
use fm_contracts::Lane;
use std::{
    fs,
    sync::mpsc::RecvTimeoutError,
    time::{Duration, Instant},
};
fn context() -> Context {
    Context {
        owner: 7,
        ticket: Ticket {
            session: 11,
            lane: Lane::Directory,
            generation: 3,
        },
        view_revision: 4,
        selection_epoch: 5,
    }
}
fn fixture(label: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!(
        "fm-tag-command-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&p).unwrap();
    p
}
fn wait(service: &mut Service, pending: &mut Pending, current: Context) -> Delivery {
    let until = Instant::now() + Duration::from_secs(8);
    loop {
        if let Some(reply) = service.poll(pending, Some(current)).unwrap() {
            return reply;
        }
        assert!(Instant::now() < until, "tag command timeout");
        thread::sleep(Duration::from_millis(2));
    }
}
fn run(service: &mut Service, current: Context, revision: u64, command: Command) -> Reply {
    let mut pending = service.submit(current, revision, command).unwrap();
    let reply = wait(service, &mut pending, current);
    assert_eq!(reply.context, current);
    reply.result.unwrap()
}
#[test]
fn fixture_application_commands_use_explicit_root_and_real_rename_identity() {
    let root = fixture("roundtrip");
    let profile = root.join("private-profile");
    let path = root.join("document.txt");
    fs::write(&path, b"owned command fixture").unwrap();
    let file = fm_platform_windows::inspect(&path).unwrap().file;
    let mut service = Service::start(profile.clone()).unwrap();
    assert!(!profile.exists());
    let ctx = context();
    service.bind(Some(ctx)).unwrap();
    let Reply::Snapshot(snapshot) = run(&mut service, ctx, 0, Command::Snapshot) else {
        panic!()
    };
    assert_eq!(snapshot.revision, 0);
    let Reply::Created(created) = run(
        &mut service,
        ctx,
        0,
        Command::Create {
            name: "Important".into(),
            color: 0x1080a0,
        },
    ) else {
        panic!()
    };
    let id = created.value.id;
    let Reply::Changed(assigned) = run(
        &mut service,
        ctx,
        created.revision,
        Command::Assign {
            files: vec![file.clone()],
            ids: vec![id],
            mode: Assignment::Add,
        },
    ) else {
        panic!()
    };
    let renamed = root.join("renamed.txt");
    fs::rename(&path, &renamed).unwrap();
    let moved = fm_platform_windows::inspect(&renamed).unwrap().file;
    assert_eq!(moved.id, file.id);
    let Reply::Changed(observed) = run(
        &mut service,
        ctx,
        assigned.revision,
        Command::Observe {
            files: vec![moved.clone()],
        },
    ) else {
        panic!()
    };
    let Reply::Tags { revision, items } = run(
        &mut service,
        ctx,
        0,
        Command::TagsFor {
            identities: vec![moved.id],
        },
    ) else {
        panic!()
    };
    assert_eq!(revision, observed.revision);
    assert_eq!(items[0].1[0].id, id);
    let Reply::Page(page) = run(
        &mut service,
        ctx,
        0,
        Command::Find {
            id,
            after: None,
            limit: 8,
        },
    ) else {
        panic!()
    };
    assert_eq!(page.files, [moved.clone()]);
    fs::write(&path, b"owned replacement").unwrap();
    let replacement = fm_platform_windows::inspect(&path).unwrap().file;
    assert_ne!(file.id, replacement.id);
    let mut pending = service
        .submit(
            ctx,
            observed.revision,
            Command::Assign {
                files: vec![file],
                ids: vec![id],
                mode: Assignment::Add,
            },
        )
        .unwrap();
    assert!(wait(&mut service, &mut pending, ctx).result.is_err());
    let Reply::Changed(deleted) = run(&mut service, ctx, observed.revision, Command::Delete { id })
    else {
        panic!()
    };
    drop(service);
    let mut reopened = Service::start(profile).unwrap();
    reopened.bind(Some(ctx)).unwrap();
    let Reply::Snapshot(snapshot) = run(&mut reopened, ctx, 0, Command::Snapshot) else {
        panic!()
    };
    assert_eq!(snapshot.revision, deleted.revision);
    assert!(snapshot.tags.is_empty());
    assert_eq!(fs::read(renamed).unwrap(), b"owned command fixture");
}

struct Blocking {
    entered: SyncSender<()>,
    release: Receiver<()>,
    first: bool,
    executed: Arc<AtomicUsize>,
}
impl Backend for Blocking {
    fn execute(&mut self, _: Command, _: u64, cancel: &Cancel) -> Result<Reply, String> {
        if self.first {
            self.first = false;
            self.entered.send(()).unwrap();
            self.release.recv_timeout(Duration::from_secs(8)).unwrap();
        }
        if cancel.is_cancelled() {
            return Err("cancelled before work".into());
        }
        self.executed.fetch_add(1, Ordering::SeqCst);
        Ok(Reply::Revision(9))
    }
}
fn blocked(
    limit: usize,
) -> (
    Service,
    Receiver<()>,
    SyncSender<()>,
    Arc<AtomicUsize>,
    Arc<Gate>,
) {
    let (entered_tx, entered) = mpsc::sync_channel(1);
    let (release, release_rx) = mpsc::sync_channel(1);
    let executed = Arc::new(AtomicUsize::new(0));
    let gate = Arc::new(Gate {
        active: AtomicUsize::new(0),
        limit,
    });
    let service = Service::start_backend(
        Box::new(Blocking {
            entered: entered_tx,
            release: release_rx,
            first: true,
            executed: executed.clone(),
        }),
        gate.clone(),
    )
    .unwrap();
    (service, entered, release, executed, gate)
}
struct Immediate;
impl Backend for Immediate {
    fn execute(&mut self, _: Command, _: u64, _: &Cancel) -> Result<Reply, String> {
        Ok(Reply::Revision(0))
    }
}

#[test]
fn fixture_context_generation_change_cancels_running_and_queued_work() {
    let (mut service, entered, release, executed, _) = blocked(1);
    let ctx = context();
    service.bind(Some(ctx)).unwrap();
    let mut first = service.submit(ctx, 0, Command::Revision).unwrap();
    entered.recv_timeout(Duration::from_secs(2)).unwrap();
    let mut queued = service
        .submit(
            ctx,
            0,
            Command::Create {
                name: "must not commit".into(),
                color: 0,
            },
        )
        .unwrap();
    let mut next = ctx;
    next.ticket.generation += 1;
    service.bind(Some(next)).unwrap();
    assert!(service.submit(ctx, 0, Command::Snapshot).is_err());
    release.send(()).unwrap();
    assert!(
        service
            .poll(&mut first, Some(next))
            .unwrap_err()
            .contains("Stale")
    );
    assert!(service.poll(&mut queued, Some(next)).is_err());
    assert!(matches!(
        run(&mut service, next, 0, Command::Revision),
        Reply::Revision(9)
    ));
    assert_eq!(executed.load(Ordering::SeqCst), 1);
}

#[test]
fn fixture_context_binds_panel_session_lane_revision_and_selection() {
    let gate = Arc::new(Gate {
        active: AtomicUsize::new(0),
        limit: 1,
    });
    let mut service = Service::start_backend(Box::new(Immediate), gate).unwrap();
    let ctx = context();
    for field in 0..6 {
        service.bind(Some(ctx)).unwrap();
        let mut pending = service.submit(ctx, 0, Command::Snapshot).unwrap();
        let mut changed = ctx;
        match field {
            0 => changed.owner += 1,
            1 => changed.ticket.session += 1,
            2 => changed.ticket.generation += 1,
            3 => changed.ticket.lane = Lane::Query,
            4 => changed.view_revision += 1,
            _ => changed.selection_epoch += 1,
        };
        assert!(service.poll(&mut pending, Some(changed)).is_err());
    }
    service.bind(None).unwrap();
    assert!(service.submit(ctx, 0, Command::Snapshot).is_err());
}

#[test]
fn fixture_bounded_queue_and_cancelled_pending_do_not_execute() {
    let (mut service, entered, release, executed, _) = blocked(1);
    let ctx = context();
    service.bind(Some(ctx)).unwrap();
    let mut first = service.submit(ctx, 0, Command::Revision).unwrap();
    entered.recv_timeout(Duration::from_secs(2)).unwrap();
    let mut queued = Vec::new();
    for _ in 0..QUEUE_LIMIT {
        queued.push(service.submit(ctx, 0, Command::Revision).unwrap());
    }
    assert!(
        service
            .submit(ctx, 0, Command::Revision)
            .err()
            .unwrap()
            .contains("queue full")
    );
    for p in &queued {
        p.cancel();
    }
    release.send(()).unwrap();
    assert!(wait(&mut service, &mut first, ctx).result.is_ok());
    for p in &mut queued {
        assert!(service.poll(p, Some(ctx)).is_err());
    }
    assert_eq!(executed.load(Ordering::SeqCst), 1);
}

#[test]
fn fixture_drop_retains_worker_permit_until_actual_backend_return() {
    let (mut service, entered, release, _, gate) = blocked(1);
    let ctx = context();
    service.bind(Some(ctx)).unwrap();
    let _pending = service.submit(ctx, 0, Command::Revision).unwrap();
    entered.recv_timeout(Duration::from_secs(2)).unwrap();
    let start = Instant::now();
    drop(service);
    assert!(start.elapsed() < Duration::from_millis(500));
    assert_eq!(gate.active.load(Ordering::SeqCst), 1);
    assert!(Service::start_backend(Box::new(Immediate), gate.clone()).is_err());
    release.send(()).unwrap();
    let end = Instant::now() + Duration::from_secs(2);
    while gate.active.load(Ordering::SeqCst) != 0 {
        assert!(Instant::now() < end);
        thread::sleep(Duration::from_millis(2));
    }
    assert!(Service::start_backend(Box::new(Immediate), gate).is_ok());
}

#[test]
fn fixture_profiles_cannot_accept_each_others_replies_and_revision_conflicts_surface() {
    let root = fixture("profiles");
    let mut a = Service::start(root.join("a")).unwrap();
    let mut b = Service::start(root.join("b")).unwrap();
    let ctx = context();
    a.bind(Some(ctx)).unwrap();
    b.bind(Some(ctx)).unwrap();
    let mut pending = a.submit(ctx, 0, Command::Snapshot).unwrap();
    assert!(
        b.poll(&mut pending, Some(ctx))
            .unwrap_err()
            .contains("different service/profile")
    );
    assert!(wait(&mut a, &mut pending, ctx).result.is_ok());
    assert!(!root.join("b").exists());
    let mut first = a
        .submit(
            ctx,
            0,
            Command::Create {
                name: "one".into(),
                color: 0,
            },
        )
        .unwrap();
    let mut second = a
        .submit(
            ctx,
            0,
            Command::Create {
                name: "two".into(),
                color: 0,
            },
        )
        .unwrap();
    assert!(wait(&mut a, &mut first, ctx).result.is_ok());
    assert!(
        wait(&mut a, &mut second, ctx)
            .result
            .unwrap_err()
            .contains("Stale")
    );
    assert!(
        a.submit(
            ctx,
            0,
            Command::TagsFor {
                identities: vec![
                    FileId {
                        volume: 0,
                        object: 0
                    };
                    metadata::FILE_BATCH_LIMIT + 1
                ]
            }
        )
        .is_err()
    );
    assert!(
        a.submit(
            ctx,
            0,
            Command::Create {
                name: "x".repeat(257),
                color: 0
            }
        )
        .is_err()
    );
    assert!(matches!(
        pending.incoming.recv_timeout(Duration::from_millis(1)),
        Err(RecvTimeoutError::Disconnected)
    ));
}
