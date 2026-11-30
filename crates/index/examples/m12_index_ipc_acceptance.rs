//! Native owned-sample block; never interacts with the desktop or clipboard.
use fm_contracts::*;
use fm_directory::service::Command as D;
use fm_index::{
    Command, Scope,
    ipc::broker::Client,
    management::{Action, Reply},
};
use std::{
    path::{Path, PathBuf},
    sync::mpsc,
    time::{Duration, Instant},
};
fn wait(
    rx: &mpsc::Receiver<DirectoryUpdate>,
    test: impl Fn(&DirectoryUpdate) -> bool,
) -> DirectoryUpdate {
    let until = Instant::now() + Duration::from_secs(15);
    while Instant::now() < until {
        if let Ok(e) = rx.recv_timeout(Duration::from_millis(50)) {
            if test(&e) {
                return e;
            }
            if let DirectoryUpdate::Error { message, .. } = &e {
                panic!("unexpected query error: {message}")
            }
        }
    }
    panic!("query acceptance timeout")
}
fn view(rx: &mpsc::Receiver<DirectoryUpdate>, ticket: Ticket, total: usize) -> ViewSummary {
    let DirectoryUpdate::View(v) = wait(
        rx,
        |e| matches!(e,DirectoryUpdate::View(v) if v.ticket==ticket&&v.total==total&&matches!(v.state,LoadState::Complete)),
    ) else {
        unreachable!()
    };
    v
}
fn search(
    client: &Client,
    reply: &mpsc::SyncSender<DirectoryUpdate>,
    ticket: Ticket,
    root: &LocatedFile,
) {
    client
        .send(Command::Search {
            ticket,
            path: root.path.clone(),
            expected: Some(root.id),
            scope: Scope::Global,
            options: ViewOptions {
                query: Some("probe".into()),
                ..Default::default()
            },
            query_generation: ticket.generation,
            cancel: Cancel::default(),
            reply: reply.clone(),
        })
        .unwrap()
}
fn manage(client: &Client, action: Action, id: u64) -> Reply {
    let (reply, rx) = mpsc::sync_channel(1);
    client
        .send(Command::Manage {
            request: id,
            action,
            reply,
        })
        .unwrap();
    let r = rx.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(r.request, id);
    r
}
fn request(
    id: u64,
    command: FileCommand,
    sources: Vec<LocatedFile>,
    target: LocatedFile,
) -> FileRequest {
    FileRequest {
        schema: OPERATION_SCHEMA,
        captured: OperationIntent {
            id,
            origin: CommandOrigin::Toolbar,
            kind: OperationKind::Move,
            sources,
            target,
        },
        command,
    }
}
fn rebind(client: &Client, ticket: Ticket, previous: LocatedFile, bound: LocatedFile) {
    client
        .send(Command::Relocate {
            previous: previous.clone(),
            bound: bound.clone(),
        })
        .unwrap();
    client
        .send(Command::Directory(D::Rebind {
            ticket,
            previous,
            bound,
            cancel: Cancel::default(),
        }))
        .unwrap()
}
fn check(name: &str) {
    println!("CHECK {name} PASS")
}
fn main() {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    assert_eq!(
        args.len(),
        2,
        "worker-exe and private samples directory required"
    );
    let worker = PathBuf::from(&args[0]).canonicalize().unwrap();
    let samples = PathBuf::from(&args[1]).canonicalize().unwrap();
    assert!(
        samples
            == Path::new(r"C:\FilesMate-QA\filesmate-rust-rewrite-20261011\samples")
                .canonicalize()
                .unwrap()
    );
    assert!(
        worker.starts_with(samples.parent().unwrap())
            && worker.file_name().unwrap() == "filesmate-index-worker.exe"
    );
    let fixture = samples.join(format!(
        "m12-ipc-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&fixture).unwrap();
    for p in ["browse", "browse/deep", "target", "index"] {
        std::fs::create_dir(fixture.join(p)).unwrap()
    }
    for i in 0..64 {
        std::fs::write(
            fixture.join(format!("browse/probe-{i:03}.txt")),
            format!("owned probe {i} 中文"),
        )
        .unwrap()
    }
    std::fs::write(fixture.join("browse/deep/probe-inner.txt"), b"owned inner").unwrap();
    std::fs::write(
        fixture.join("index/index-v3.sqlite"),
        b"unchanged old private schema3",
    )
    .unwrap();
    let missing = Client::start(
        fixture.join("missing-index"),
        fixture.join("missing-worker.exe"),
    )
    .unwrap();
    assert!(manage(&missing, Action::Inspect, 900).result.is_err());
    missing.shutdown();
    check("management-startup-failure-replies-with-error");
    println!("FIXTURE {}", fixture.display());
    let client = Client::start(fixture.join("index"), worker.clone()).unwrap();
    client
        .send(Command::Register(fixture.join("browse")))
        .unwrap();
    assert_eq!(client.metrics().pid, 0);
    check("lazy-no-resident-index");
    let mut root = fm_platform_windows::locate(&fixture.join("browse")).unwrap();
    let parent = fm_platform_windows::locate(&fixture).unwrap();
    let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
    let mut ticket = Ticket {
        session: 801,
        lane: Lane::Directory,
        generation: 1,
    };
    let pause = RemoteReadPause::pause(&client, &[root.path.clone()], &Cancel::default()).unwrap();
    search(&client, &reply, ticket, &root);
    let e = wait(&rx, |e| matches!(e, DirectoryUpdate::Error { .. }));
    assert!(matches!(e, DirectoryUpdate::Error { .. }));
    assert_eq!(client.metrics().pid, 0);
    drop(pause);
    check("cold-pause-prevents-worker-start");
    let previous = root.clone();
    std::fs::rename(&root.path, fixture.join("browse-cold")).unwrap();
    root = fm_platform_windows::locate(&fixture.join("browse-cold")).unwrap();
    assert_eq!(previous.id, root.id);
    client
        .send(Command::RootChanges(vec![(
            previous.clone(),
            Some(root.clone()),
        )]))
        .unwrap();
    client
        .send(Command::Relocate {
            previous,
            bound: root.clone(),
        })
        .unwrap();
    ticket.generation += 1;
    search(&client, &reply, ticket, &root);
    let v = view(&rx, ticket, 65);
    let first_pid = client.metrics().pid;
    assert!(first_pid > 0 && first_pid != std::process::id());
    check("real-worker-version-handshake-and-complete-query");
    check("cold-relocation-global-scope-uses-captured-current-location");
    client
        .send(Command::Directory(D::Page {
            ticket,
            revision: v.revision,
            start: 0,
        }))
        .unwrap();
    let DirectoryUpdate::Page { rows, .. } =
        wait(&rx, |e| matches!(e, DirectoryUpdate::Page { .. }))
    else {
        unreachable!()
    };
    let selected = rows
        .iter()
        .find(|r| r.entry.name == "probe-005.txt")
        .unwrap()
        .clone();
    assert_eq!(
        selected.entry.file,
        fm_platform_windows::locate(&root.path.join("probe-005.txt")).unwrap()
    );
    client
        .send(Command::Directory(D::Select {
            ticket,
            revision: v.revision,
            selection: SelectionCommand::One {
                row: selected.id,
                toggle: false,
            },
            primary: Some(selected.id),
        }))
        .unwrap();
    let _ = wait(
        &rx,
        |e| matches!(e,DirectoryUpdate::View(v) if v.selected==1&&v.primary.as_ref().is_some_and(|(id,_)|*id==selected.id)),
    );
    check("paged-native-identity-and-selection");
    ticket.generation += 1;
    let cancelled = Cancel::default();
    cancelled.cancel();
    client
        .send(Command::Directory(D::Rebind {
            ticket,
            previous: root.clone(),
            bound: root.clone(),
            cancel: cancelled,
        }))
        .unwrap();
    let _ = wait(
        &rx,
        |e| matches!(e,DirectoryUpdate::View(v) if v.ticket==ticket&&v.selected==1&&matches!(v.state,LoadState::Cancelled)),
    );
    client
        .send(Command::Directory(D::CaptureMemory {
            ticket,
            revision: None,
            request: 77,
            fractional_ratio: 0.0,
            reply: reply.clone(),
        }))
        .unwrap();
    let DirectoryUpdate::MemoryCaptured { result, .. } = wait(&rx, |e| {
        matches!(e, DirectoryUpdate::MemoryCaptured { request: 77, .. })
    }) else {
        unreachable!()
    };
    assert_eq!(result.unwrap().selected.len(), 1);
    ticket.generation += 1;
    client
        .send(Command::Resume {
            ticket,
            cancel: Cancel::default(),
        })
        .unwrap();
    let _ = view(&rx, ticket, 65);
    check("initial-cancelled-rebind-and-suspended-capture-preserve-selection");
    file_reads()
        .attach(std::sync::Arc::new(client.clone()))
        .unwrap();
    let mut ops = fm_operations::coordinator::Coordinator::new(
        vec![fixture.clone()],
        &fixture.join("operations.jsonl"),
    )
    .unwrap();
    let report = ops.run(
        &request(
            1,
            FileCommand::Rename {
                name: "browse-renamed".into(),
            },
            vec![root.clone()],
            parent.clone(),
        ),
        &Cancel::default(),
        |_| {},
        |_| ConflictChoice::Cancel,
    );
    assert!(
        report
            .items
            .iter()
            .all(|r| matches!(r.state, ItemState::Complete)),
        "{report:?}"
    );
    assert!(!root.path.exists());
    let moved = fm_platform_windows::locate(&fixture.join("browse-renamed")).unwrap();
    assert_eq!(moved.id, root.id);
    let _ = wait(
        &rx,
        |e| matches!(e,DirectoryUpdate::View(v) if v.ticket==ticket&&matches!(v.state,LoadState::Cancelled|LoadState::Partial(_))&&v.selected==1),
    );
    ticket.generation += 1;
    rebind(&client, ticket, root.clone(), moved.clone());
    let v = view(&rx, ticket, 65);
    assert_eq!(v.selected, 1);
    assert_eq!(v.primary.as_ref().unwrap().0, selected.id);
    assert_eq!(
        v.primary.as_ref().unwrap().1.file.path,
        moved.path.join("probe-005.txt")
    );
    check("captured-root-rename-pause-ack-preserves-selection");
    let report = ops.run(
        &request(2, FileCommand::Undo, Vec::new(), parent.clone()),
        &Cancel::default(),
        |_| {},
        |_| ConflictChoice::Cancel,
    );
    assert!(
        report
            .items
            .iter()
            .all(|r| matches!(r.state, ItemState::Complete)),
        "{report:?}"
    );
    let back = fm_platform_windows::locate(&root.path).unwrap();
    ticket.generation += 1;
    rebind(&client, ticket, moved, back.clone());
    let v = view(&rx, ticket, 65);
    assert_eq!(v.primary.as_ref().unwrap().0, selected.id);
    check("real-root-rename-undo-rebind");
    let source = fm_platform_windows::locate(&back.path.join("probe-005.txt")).unwrap();
    let target = fm_platform_windows::locate(&fixture.join("target")).unwrap();
    let report = ops.run(
        &request(
            3,
            FileCommand::Transfer(OperationKind::Copy),
            vec![source.clone()],
            target.clone(),
        ),
        &Cancel::default(),
        |_| {},
        |_| ConflictChoice::Cancel,
    );
    assert!(
        report
            .items
            .iter()
            .all(|r| matches!(r.state, ItemState::Complete)),
        "{report:?}"
    );
    assert_eq!(
        std::fs::read(&source.path).unwrap(),
        std::fs::read(target.path.join("probe-005.txt")).unwrap()
    );
    check("real-coordinator-copy-with-remote-read-pause");
    let report = ops.run(
        &request(4, FileCommand::Undo, Vec::new(), parent),
        &Cancel::default(),
        |_| {},
        |_| ConflictChoice::Cancel,
    );
    assert!(
        report
            .items
            .iter()
            .all(|r| matches!(r.state, ItemState::Complete)),
        "{report:?}"
    );
    assert!(!target.path.join("probe-005.txt").exists());
    check("copy-undo-only-owned-published-file");
    let mut status = manage(&client, Action::Inspect, 100).result.unwrap();
    let until = Instant::now() + Duration::from_secs(12);
    let mut id = 200;
    while status
        .roots
        .first()
        .is_some_and(|r| r.entries != 66 || !matches!(r.state, LoadState::Complete))
        && Instant::now() < until
    {
        let _ = rx.recv_timeout(Duration::from_millis(50));
        id += 1;
        status = manage(&client, Action::Inspect, id).result.unwrap();
    }
    assert_eq!(status.roots.len(), 1);
    assert_eq!(status.roots[0].entries, 66);
    check("bounded-private-index-management-status");
    let mut stale = back.clone();
    stale.id.object += 1;
    assert!(manage(&client, Action::Remove(stale), 101).result.is_err());
    assert!(back.path.exists());
    check("stale-management-target-rejected");
    let paused = manage(&client, Action::CancelBuild(back.clone()), 102)
        .result
        .unwrap();
    assert!(paused.roots[0].paused);
    assert!(matches!(paused.roots[0].state, LoadState::Cancelled));
    check("index-build-cancel-is-distinct-from-empty");
    manage(&client, Action::Rebuild(back.clone()), 103)
        .result
        .unwrap();
    let _ = view(&rx, ticket, 65);
    check("captured-index-rebuild");
    client.abort_background().unwrap();
    let _ = wait(
        &rx,
        |e| matches!(e,DirectoryUpdate::Error{message,..} if message.contains("重置")),
    );
    assert_eq!(client.metrics().pid, 0);
    ticket.generation += 1;
    search(&client, &reply, ticket, &back);
    let _ = view(&rx, ticket, 65);
    assert_ne!(client.metrics().pid, first_pid);
    check("readonly-worker-abort-and-explicit-new-generation-recovery");
    let cleared = manage(&client, Action::Remove(back.clone()), 104)
        .result
        .unwrap();
    assert!(cleared.roots.is_empty());
    assert_eq!(
        std::fs::read(back.path.join("probe-005.txt")).unwrap(),
        b"owned probe 5 \xe4\xb8\xad\xe6\x96\x87"
    );
    assert_eq!(
        std::fs::read(fixture.join("index/index-v3.sqlite")).unwrap(),
        b"unchanged old private schema3"
    );
    check("remove-only-private-index-metadata-source-and-v3-preserved");
    client.shutdown();
    let until = Instant::now() + Duration::from_secs(5);
    while client.metrics().pid != 0 && Instant::now() < until {
        std::thread::park_timeout(Duration::from_millis(10))
    }
    assert_eq!(client.metrics().pid, 0);
    check("worker-shutdown-no-resident-process");
    println!(
        "RESULT 18 native checks passed; private fixture retained; no desktop/clipboard/elevation"
    );
}
