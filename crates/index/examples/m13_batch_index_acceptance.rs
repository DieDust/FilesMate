use fm_contracts::*;
use fm_directory::service::Command as D;
use fm_index::{Command, Scope, ipc::broker::Client};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
fn wait(
    rx: &mpsc::Receiver<DirectoryUpdate>,
    test: impl Fn(&DirectoryUpdate) -> bool,
) -> DirectoryUpdate {
    let until = Instant::now() + Duration::from_secs(15);
    while Instant::now() < until {
        if let Ok(e) = rx.recv_timeout(Duration::from_millis(30)) {
            if test(&e) {
                return e;
            }
            if let DirectoryUpdate::Error { message, .. } = e {
                panic!("query error {message}")
            }
        }
    }
    panic!("query timeout")
}
fn complete(rx: &mpsc::Receiver<DirectoryUpdate>, ticket: Ticket) -> ViewSummary {
    let DirectoryUpdate::View(v) = wait(
        rx,
        |e| matches!(e,DirectoryUpdate::View(v)if v.ticket==ticket&&v.total==4&&v.selected==4&&matches!(v.state,LoadState::Complete)),
    ) else {
        unreachable!()
    };
    v
}
fn check(s: &str) {
    println!("CHECK {s} PASS")
}
fn main() {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    assert_eq!(args.len(), 2);
    let worker = PathBuf::from(&args[0]).canonicalize().unwrap();
    let samples = PathBuf::from(&args[1]).canonicalize().unwrap();
    assert!(
        samples
            == Path::new(r"C:\FilesMate-QA\filesmate-rust-rewrite-20261011\samples")
                .canonicalize()
                .unwrap()
    );
    assert!(worker.starts_with(samples.parent().unwrap()));
    let root = samples.join(format!(
        "m13-batch-index-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir(root.join("inbox")).unwrap();
    std::fs::create_dir(root.join("inbox/nested")).unwrap();
    let paths = [
        "inbox/batch-a.txt",
        "inbox/batch-b.txt",
        "inbox/nested/batch-c.txt",
        "inbox/nested/batch-d.txt",
    ];
    for (i, p) in paths.iter().enumerate() {
        std::fs::write(root.join(p), format!("owned M13 content {i}")).unwrap()
    }
    println!("FIXTURE {}", root.display());
    let client = Client::start(root.join("index"), worker).unwrap();
    file_reads().attach(Arc::new(client.clone())).unwrap();
    let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
    let mut ticket = Ticket {
        session: 1301,
        lane: Lane::Directory,
        generation: 1,
    };
    let bound = fm_platform_windows::locate(&root.join("inbox")).unwrap();
    client
        .send(Command::Search {
            ticket,
            path: bound.path.clone(),
            expected: Some(bound.id),
            scope: Scope::Subtree,
            options: ViewOptions {
                query: Some("batch".into()),
                ..Default::default()
            },
            query_generation: 1,
            cancel: Cancel::default(),
            reply: reply.clone(),
        })
        .unwrap();
    let DirectoryUpdate::View(v) = wait(
        &rx,
        |e| matches!(e,DirectoryUpdate::View(v)if v.total==4&&matches!(v.state,LoadState::Complete)),
    ) else {
        unreachable!()
    };
    client
        .send(Command::Directory(D::Select {
            ticket,
            revision: v.revision,
            selection: SelectionCommand::All,
            primary: None,
        }))
        .unwrap();
    let v = complete(&rx, ticket);
    client
        .send(Command::Directory(D::Capture {
            ticket,
            revision: v.revision,
            request: 13,
            one: None,
            reply: reply.clone(),
        }))
        .unwrap();
    let DirectoryUpdate::Captured { result, .. } = wait(&rx, |e| {
        matches!(e, DirectoryUpdate::Captured { request: 13, .. })
    }) else {
        unreachable!()
    };
    let sources = result.unwrap();
    assert_eq!(sources.len(), 4);
    let identities = sources
        .iter()
        .map(|f| f.id)
        .collect::<std::collections::HashSet<_>>();
    check("subtree-bounded-capture-keeps-real-mixed-parent-identities");
    let rule = RenameRule {
        prefix: "ren-".into(),
        ..Default::default()
    };
    let plan = fm_operations::batch::preview(&sources, rule.clone(), &Cancel::default()).unwrap();
    assert!(plan.valid());
    let request = FileRequest {
        schema: OPERATION_SCHEMA,
        command: FileCommand::BatchRename {
            rule,
            targets: plan.targets,
        },
        captured: OperationIntent {
            id: 13,
            origin: CommandOrigin::Search,
            kind: OperationKind::Move,
            sources,
            target: bound.clone(),
        },
    };
    let mut coordinator = fm_operations::coordinator::Coordinator::new(
        vec![root.clone()],
        &root.join("operations.jsonl"),
    )
    .unwrap();
    for undo in [false, true] {
        let r = if undo {
            FileRequest {
                schema: OPERATION_SCHEMA,
                command: FileCommand::Undo,
                captured: OperationIntent {
                    id: 14,
                    origin: CommandOrigin::Toolbar,
                    kind: OperationKind::Move,
                    sources: Vec::new(),
                    target: bound.clone(),
                },
            }
        } else {
            request.clone()
        };
        let report = coordinator.run(&r, &Cancel::default(), |_| {}, |_| ConflictChoice::Cancel);
        assert!(
            report
                .items
                .iter()
                .all(|r| matches!(r.state, ItemState::Complete)),
            "{report:?}"
        );
        client
            .send(Command::Changed(
                report.changed.iter().map(|f| f.path.clone()).collect(),
            ))
            .unwrap();
        client
            .send(Command::RootChanges(
                report
                    .items
                    .iter()
                    .map(|i| (i.source.clone().unwrap(), i.destination.clone()))
                    .collect(),
            ))
            .unwrap();
        ticket.generation += 1;
        client
            .send(Command::Directory(D::Rebind {
                ticket,
                previous: bound.clone(),
                bound: bound.clone(),
                cancel: Cancel::default(),
            }))
            .unwrap();
        let v = complete(&rx, ticket);
        client
            .send(Command::Directory(D::Page {
                ticket,
                revision: v.revision,
                start: 0,
            }))
            .unwrap();
        let DirectoryUpdate::Page { rows, .. } = wait(
            &rx,
            |e| matches!(e,DirectoryUpdate::Page{ticket:t,..}if *t==ticket),
        ) else {
            unreachable!()
        };
        assert_eq!(rows.len(), 4);
        assert_eq!(
            rows.iter()
                .map(|r| r.entry.file.id)
                .collect::<std::collections::HashSet<_>>(),
            identities
        );
        assert!(
            rows.iter().all(|r| r.selected
                && r.entry
                    .name
                    .starts_with(if undo { "batch" } else { "ren-batch" }))
        );
        check(if undo {
            "real-group-undo-restores-search-selection-and-locations"
        } else {
            "real-group-rename-with-readonly-worker-updates-selected-identities"
        });
    }
    for (i, path) in paths.iter().enumerate() {
        assert_eq!(
            std::fs::read(root.join(path)).unwrap(),
            format!("owned M13 content {i}").as_bytes()
        )
    }
    check("all-original-bytes-preserved-after-group-undo");
    client.shutdown();
    let end = Instant::now() + Duration::from_secs(5);
    while client.metrics().pid != 0 && Instant::now() < end {
        std::thread::park_timeout(Duration::from_millis(10))
    }
    assert_eq!(client.metrics().pid, 0);
    check("ordinary-index-child-shuts-down-without-service");
    println!(
        "RESULT 5 batch/index integration checks passed; ordinary token, owned samples, no desktop/clipboard/elevation"
    );
}
