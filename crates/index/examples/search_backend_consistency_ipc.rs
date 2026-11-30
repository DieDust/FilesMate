//! Real broker/worker regression checks; every writable path is a fresh private fixture.
use fm_contracts::*;
use fm_directory::service::Command as D;
use fm_index::{Command, Scope, ipc::broker::Client};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::mpsc,
    time::{Duration, Instant},
};

struct Worker(Client);
impl Drop for Worker {
    fn drop(&mut self) {
        self.0.shutdown();
        let end = Instant::now() + Duration::from_secs(3);
        while self.0.metrics().pid != 0 && Instant::now() < end {
            std::thread::park_timeout(Duration::from_millis(10));
        }
    }
}
fn wait(
    rx: &mpsc::Receiver<DirectoryUpdate>,
    accepts: impl Fn(&DirectoryUpdate) -> bool,
) -> DirectoryUpdate {
    let end = Instant::now() + Duration::from_secs(15);
    while Instant::now() < end {
        if let Ok(event) = rx.recv_timeout(Duration::from_millis(50)) {
            if accepts(&event) {
                return event;
            }
            if let DirectoryUpdate::Error { message, ticket } = event {
                panic!("unexpected live error {ticket:?}: {message}");
            }
        }
    }
    panic!("bounded IPC response timeout");
}
fn view(
    rx: &mpsc::Receiver<DirectoryUpdate>,
    ticket: Ticket,
    generation: u64,
    total: usize,
) -> ViewSummary {
    let DirectoryUpdate::View(v) = wait(rx, |e| {
        matches!(e, DirectoryUpdate::View(v)
        if v.ticket==ticket && v.query_generation==generation && v.total==total
        && matches!(v.state,LoadState::Complete|LoadState::Empty))
    }) else {
        unreachable!()
    };
    v
}
fn page(
    client: &Client,
    rx: &mpsc::Receiver<DirectoryUpdate>,
    ticket: Ticket,
    revision: u64,
    generation: u64,
    start: usize,
) -> Vec<DirectoryRow> {
    client
        .send(Command::Directory(D::Page {
            ticket,
            revision,
            start,
        }))
        .unwrap();
    let DirectoryUpdate::Page {
        ticket: got,
        revision: rev,
        query_generation,
        start: offset,
        rows,
    } = wait(rx, |e| matches!(e, DirectoryUpdate::Page { .. }))
    else {
        unreachable!()
    };
    assert_eq!(got, ticket);
    assert_eq!(rev, revision);
    assert_eq!(query_generation, generation);
    assert_eq!(offset, start);
    rows
}
fn search(
    client: &Client,
    reply: &mpsc::SyncSender<DirectoryUpdate>,
    ticket: Ticket,
    root: &LocatedFile,
    generation: u64,
    options: ViewOptions,
    cancel: Cancel,
) {
    client
        .send(Command::Search {
            ticket,
            path: root.path.clone(),
            expected: Some(root.id),
            scope: Scope::Directory,
            options,
            query_generation: generation,
            cancel,
            reply: reply.clone(),
        })
        .unwrap();
}
fn record(out: &Path, checks: &mut Vec<Value>, label: &str, details: Value) {
    checks.push(json!({"check":label,"passed":true,"details":details}));
    std::fs::write(
        out.join("WORKER-IPC-RESULTS.json"),
        serde_json::to_vec_pretty(&json!({"complete":false,"checks":checks})).unwrap(),
    )
    .unwrap();
    println!("PASS {label} {details}");
}
fn pages(
    client: &Client,
    rx: &mpsc::Receiver<DirectoryUpdate>,
    ticket: Ticket,
    mut generation: u64,
    options: ViewOptions,
    total: usize,
    truth: &[Entry],
) -> (Vec<Entry>, Value) {
    client
        .send(Command::Directory(D::Options {
            ticket,
            query_generation: generation,
            options: options.clone(),
        }))
        .unwrap();
    let mut current = view(rx, ticket, generation, total);
    let mut entries = vec![];
    let mut chunks = vec![];
    for offset in (0..total).step_by(MAX_PAGE) {
        if offset > 0 {
            generation += 1;
            let mut next = options.clone();
            next.query_offset = offset;
            client
                .send(Command::Directory(D::Options {
                    ticket,
                    query_generation: generation,
                    options: next,
                }))
                .unwrap();
            current = view(rx, ticket, generation, total);
        }
        assert_eq!(current.rows, MAX_PAGE.min(total - offset));
        for start in (0..MAX_PAGE.min(total - offset)).step_by(DIRECTORY_PAGE) {
            let rows = page(client, rx, ticket, current.revision, generation, start);
            assert_eq!(
                rows.len(),
                DIRECTORY_PAGE.min(MAX_PAGE.min(total - offset) - start)
            );
            chunks.push(json!({"query_offset":offset,"start":start,"rows":rows.len(),"revision":current.revision,"query_generation":generation,"total":current.total}));
            entries.extend(rows.into_iter().map(|row| row.entry));
        }
    }
    assert_eq!(entries.len(), total);
    assert_eq!(
        entries
            .iter()
            .map(|e| &e.file.path)
            .collect::<HashSet<_>>()
            .len(),
        total
    );
    for actual in &entries {
        let expected = truth
            .iter()
            .find(|e| e.file.path == actual.file.path)
            .unwrap();
        assert_eq!(actual.file.id, expected.file.id);
        assert_eq!(actual.size, expected.size);
        assert_eq!(actual.modified_ms, expected.modified_ms);
    }
    (
        entries,
        json!({"total":total,"chunks":chunks,"native_truth_verified":true,"unique_rows":total}),
    )
}
fn main() {
    let args: Vec<_> = std::env::args_os().collect();
    assert_eq!(args.len(), 3, "worker-path output-dir");
    let worker = PathBuf::from(&args[1]);
    let out = PathBuf::from(&args[2]);
    let temp = std::env::temp_dir().canonicalize().unwrap();
    let fixture = temp.join(format!(
        "fm-worker-consistency-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    assert!(!fixture.exists());
    assert!(fixture.starts_with(&temp));
    std::fs::create_dir_all(fixture.join("root")).unwrap();
    let root_path = fixture.join("root");
    let cache = fixture.join("private-index");
    for i in 0..221 {
        std::fs::write(
            root_path.join(format!("ipc-report{i}.txt")),
            vec![b'x'; i + 1],
        )
        .unwrap();
    }
    std::fs::write(root_path.join("hit.txt"), b"hit").unwrap();
    std::fs::write(root_path.join("fault.txt"), b"fault").unwrap();
    let mut paths: Vec<_> = std::fs::read_dir(&root_path)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    paths.sort();
    let truth: Vec<_> = paths
        .iter()
        .map(|p| fm_platform_windows::inspect(p).unwrap())
        .collect();
    assert_eq!(truth.len(), 223);
    std::fs::write(
        out.join("WORKER-IPC-TRUTH.json"),
        serde_json::to_vec_pretty(&json!({"fixture":fixture,"truth":truth})).unwrap(),
    )
    .unwrap();
    let root = fm_platform_windows::locate(&root_path).unwrap();
    let hit = truth.iter().find(|e| e.name == "hit.txt").unwrap();
    let Worker(ref client) = Worker(Client::start(cache.clone(), worker).unwrap());
    let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
    let mut checks = vec![];
    let mut ticket = Ticket {
        session: 99001,
        lane: Lane::Directory,
        generation: 1,
    };
    let initial_cancel = Cancel::default();
    let hit_options = ViewOptions {
        query: Some("hit".into()),
        ..Default::default()
    };
    search(
        client,
        &reply,
        ticket,
        &root,
        3,
        hit_options.clone(),
        initial_cancel.clone(),
    );
    let initial = view(&rx, ticket, 3, 1);
    let pid = client.metrics().pid;
    assert_ne!(pid, 0);
    let row = page(client, &rx, ticket, initial.revision, 3, 0)[0].id;
    client
        .send(Command::Directory(D::Select {
            ticket,
            revision: initial.revision,
            selection: SelectionCommand::One { row, toggle: false },
            primary: Some(row),
        }))
        .unwrap();
    let DirectoryUpdate::View(current) = wait(
        &rx,
        |e| matches!(e,DirectoryUpdate::View(v)if v.selected==1&&v.primary.as_ref().is_some_and(|(_,e)|e.file.id==hit.file.id)),
    ) else {
        unreachable!()
    };
    record(
        &out,
        &mut checks,
        "real-worker-private-index-and-selection",
        json!({"pid":pid,"total":current.total,"selected":current.selected,"revision":current.revision,"fixture":fixture}),
    );

    let invalid = ViewOptions {
        query: Some("[".into()),
        query_regex: true,
        ..Default::default()
    };
    client
        .send(Command::Directory(D::Options {
            ticket,
            query_generation: 2,
            options: invalid.clone(),
        }))
        .unwrap();
    let rows = page(client, &rx, ticket, current.revision, 3, 0);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].entry.file.id, hit.file.id);
    assert!(rows[0].selected);
    record(
        &out,
        &mut checks,
        "stale-invalid-options-no-live-error-fifo-page",
        json!({"stale_generation":2,"current_generation":3,"revision":current.revision,"rows":1,"selected":true,"identity_unchanged":true}),
    );
    client
        .send(Command::Directory(D::Options {
            ticket,
            query_generation: 4,
            options: invalid,
        }))
        .unwrap();
    let DirectoryUpdate::Error {
        ticket: got,
        message,
    } = wait(&rx, |e| matches!(e, DirectoryUpdate::Error { .. }))
    else {
        unreachable!()
    };
    assert_eq!(got, ticket);
    assert!(!message.is_empty());
    let rows = page(client, &rx, ticket, current.revision, 3, 0);
    assert_eq!(rows.len(), 1);
    assert!(rows[0].selected);
    record(
        &out,
        &mut checks,
        "current-invalid-options-explicit-error-with-old-state",
        json!({"error":message,"accepted_generation":3,"revision":current.revision,"rows":1,"selected":true}),
    );

    let db = Connection::open(cache.join("index-v4.sqlite")).unwrap();
    db.busy_timeout(Duration::from_secs(1)).unwrap();
    let (bad_id, saved_json): (i64, String) = db
        .query_row(
            "SELECT id,json FROM entry WHERE namekey='fault.txt'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    db.execute("UPDATE entry SET json=? WHERE id=?", params!["{", bad_id])
        .unwrap();
    client
        .send(Command::Directory(D::Options {
            ticket,
            query_generation: 5,
            options: ViewOptions {
                query: Some("hit|fault".into()),
                query_regex: true,
                ..Default::default()
            },
        }))
        .unwrap();
    let DirectoryUpdate::Error {
        ticket: got,
        message,
    } = wait(&rx, |e| matches!(e, DirectoryUpdate::Error { .. }))
    else {
        unreachable!()
    };
    assert_eq!(got, ticket);
    assert!(
        message.to_lowercase().contains("malformed json"),
        "{message}"
    );
    let rows = page(client, &rx, ticket, current.revision, 5, 0);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].entry.file.id, hit.file.id);
    initial_cancel.cancel();
    let DirectoryUpdate::View(cancelled) = wait(
        &rx,
        |e| matches!(e,DirectoryUpdate::View(v)if v.ticket==ticket&&matches!(v.state,LoadState::Cancelled)),
    ) else {
        unreachable!()
    };
    assert_eq!(cancelled.total, rows.len());
    assert_eq!(cancelled.revision, current.revision);
    assert_eq!(cancelled.query_generation, 5);
    assert_eq!(client.metrics().pid, pid);
    record(
        &out,
        &mut checks,
        "runtime-sql-rebuild-failure-keeps-count-and-old-row",
        json!({"error":message,"total":cancelled.total,"stored_rows":rows.len(),"revision":cancelled.revision,"query_generation":5,"old_hit_identity_unchanged":true,"pid":pid,"state":"explicit Error then Cancelled"}),
    );
    db.execute(
        "UPDATE entry SET json=? WHERE id=?",
        params![saved_json, bad_id],
    )
    .unwrap();
    drop(db);
    client
        .send(Command::Directory(D::Options {
            ticket,
            query_generation: 6,
            options: hit_options.clone(),
        }))
        .unwrap();
    ticket.generation += 1; // Resume requires a newer outer ticket.
    let resume_cancel = Cancel::default();
    client
        .send(Command::Resume {
            ticket,
            cancel: resume_cancel.clone(),
        })
        .unwrap();
    let recovered = view(&rx, ticket, 6, 1);
    assert!(recovered.revision > current.revision);
    assert_eq!(client.metrics().pid, pid);
    assert_eq!(
        page(client, &rx, ticket, recovered.revision, 6, 0)[0]
            .entry
            .file
            .id,
        hit.file.id
    );
    record(
        &out,
        &mut checks,
        "repair-private-metadata-and-resume-same-worker",
        json!({"total":1,"revision":recovered.revision,"pid":pid}),
    );

    let (entries, evidence) = pages(
        client,
        &rx,
        ticket,
        10,
        ViewOptions {
            query: Some("ipc-report".into()),
            ..Default::default()
        },
        221,
        &truth,
    );
    for (i, e) in entries.iter().enumerate() {
        assert_eq!(e.name, format!("ipc-report{i}.txt"));
    }
    record(
        &out,
        &mut checks,
        "natural-name-sort-before-two-query-windows",
        evidence,
    );
    let (entries, evidence) = pages(
        client,
        &rx,
        ticket,
        15,
        ViewOptions {
            query: Some("ipc-report".into()),
            search: Some(SearchSnapshot {
                sort: "size".into(),
                descending: true,
                conditions: SearchConditionsSnapshot {
                    size: ">20B".into(),
                    ..Default::default()
                },
                ..Default::default()
            }),
            ..Default::default()
        },
        201,
        &truth,
    );
    for (i, entry) in entries.iter().enumerate() {
        assert_eq!(entry.name, format!("ipc-report{}.txt", 220 - i));
        assert_eq!(entry.size, (221 - i) as u64);
    }
    record(
        &out,
        &mut checks,
        "structured-search-snapshot-sort-and-condition-survive-ipc",
        evidence,
    );

    let (entries, evidence) = pages(
        client,
        &rx,
        ticket,
        20,
        ViewOptions {
            query: Some("ipc-report size:>20B".into()),
            sort: SortKey::Size,
            descending: true,
            ..Default::default()
        },
        201,
        &truth,
    );
    for (i, e) in entries.iter().enumerate() {
        assert_eq!(e.name, format!("ipc-report{}.txt", 220 - i));
        assert_eq!(e.size, (221 - i) as u64);
    }
    record(
        &out,
        &mut checks,
        "filtered-size-sort-before-pagination-counts-match",
        evidence,
    );
    resume_cancel.cancel();
    let DirectoryUpdate::View(cancelled) = wait(
        &rx,
        |e| matches!(e,DirectoryUpdate::View(v)if v.ticket==ticket&&matches!(v.state,LoadState::Cancelled)),
    ) else {
        unreachable!()
    };
    assert_eq!(cancelled.total, 201);
    assert_eq!(cancelled.query_generation, 21);
    record(
        &out,
        &mut checks,
        "cancel-through-broker-preserves-total-not-empty",
        json!({"total":cancelled.total,"state":"Cancelled","query_generation":21}),
    );
    ticket.generation += 1; // Preserve query options under the resumed ticket.
    client
        .send(Command::Resume {
            ticket,
            cancel: Cancel::default(),
        })
        .unwrap();
    let resumed = view(&rx, ticket, 21, 201);
    let rows = page(client, &rx, ticket, resumed.revision, 21, 0);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].entry.name, "ipc-report20.txt");
    record(
        &out,
        &mut checks,
        "resume-preserves-paged-query-options",
        json!({"total":201,"query_offset":200,"page_rows":1,"last_name":rows[0].entry.name}),
    );
    ticket.generation += 1;
    let precancel = Cancel::default();
    precancel.cancel();
    search(
        client,
        &reply,
        ticket,
        &root,
        30,
        hit_options.clone(),
        precancel,
    );
    let DirectoryUpdate::View(cancelled) = wait(
        &rx,
        |e| matches!(e,DirectoryUpdate::View(v)if v.ticket==ticket&&v.query_generation==30&&matches!(v.state,LoadState::Cancelled)),
    ) else {
        unreachable!()
    };
    assert_eq!(cancelled.total, 0);
    record(
        &out,
        &mut checks,
        "pre-cancelled-search-is-cancelled-not-empty",
        json!({"total":0,"state":"Cancelled"}),
    );
    ticket.generation += 1;
    search(
        client,
        &reply,
        ticket,
        &root,
        31,
        hit_options.clone(),
        Cancel::default(),
    );
    let _ = view(&rx, ticket, 31, 1);
    client.abort_background().unwrap();
    let _ = wait(&rx, |e| matches!(e, DirectoryUpdate::Error { .. }));
    assert_eq!(client.metrics().pid, 0);
    let old_ticket = ticket;
    ticket.generation += 1;
    search(
        client,
        &reply,
        ticket,
        &root,
        32,
        hit_options.clone(),
        Cancel::default(),
    );
    let active = view(&rx, ticket, 32, 1);
    let restarted_pid = client.metrics().pid;
    assert_ne!(restarted_pid, 0);
    assert_ne!(restarted_pid, pid);
    record(
        &out,
        &mut checks,
        "owned-worker-abort-explicit-new-ticket-recovery",
        json!({"old_pid":pid,"new_pid":restarted_pid,"total":1,"ticket_generation":ticket.generation}),
    );
    client
        .send(Command::Directory(D::Options {
            ticket: old_ticket,
            query_generation: 99,
            options: ViewOptions {
                query: Some("[".into()),
                query_regex: true,
                ..Default::default()
            },
        }))
        .unwrap();
    let rows = page(client, &rx, ticket, active.revision, 32, 0);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].entry.file.id, hit.file.id);
    record(
        &out,
        &mut checks,
        "stale-ticket-options-do-not-poison-live-route",
        json!({"old_ticket_generation":old_ticket.generation,"current_ticket_generation":ticket.generation,"rows":1}),
    );
    let old_cancel = Cancel::default();
    old_cancel.cancel();
    client
        .send(Command::Resume {
            ticket: old_ticket,
            cancel: old_cancel.clone(),
        })
        .unwrap();
    client
        .send(Command::ResumeIfRootMatches {
            ticket: old_ticket,
            cancel: old_cancel.clone(),
        })
        .unwrap();
    let rows = page(client, &rx, ticket, active.revision, 32, 0);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].entry.file.id, hit.file.id);
    record(
        &out,
        &mut checks,
        "stale-resume-requests-do-not-cancel-live-route",
        json!({"current_generation":ticket.generation,"revision":active.revision,"query_generation":32,"rows":1}),
    );
    client
        .send(Command::Directory(D::Refresh {
            ticket: old_ticket,
            cancel: old_cancel.clone(),
        }))
        .unwrap();
    client
        .send(Command::Directory(D::Rebind {
            ticket: old_ticket,
            previous: root.clone(),
            bound: root.clone(),
            cancel: old_cancel,
        }))
        .unwrap();
    let rows = page(client, &rx, ticket, active.revision, 32, 0);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].entry.file.id, hit.file.id);
    record(
        &out,
        &mut checks,
        "stale-refresh-rebind-do-not-replace-live-route",
        json!({"current_generation":ticket.generation,"revision":active.revision,"query_generation":32,"rows":1}),
    );

    search(
        client,
        &reply,
        old_ticket,
        &root,
        99,
        ViewOptions {
            query: Some("[".into()),
            query_regex: true,
            ..Default::default()
        },
        Cancel::default(),
    );
    let rows = page(client, &rx, ticket, active.revision, 32, 0);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].entry.file.id, hit.file.id);
    record(
        &out,
        &mut checks,
        "stale-search-ticket-does-not-fail-current-query",
        json!({"current_ticket_generation":ticket.generation,"query_generation":32,"rows":1,"revision":active.revision}),
    );
    client.shutdown();
    let end = Instant::now() + Duration::from_secs(5);
    while client.metrics().pid != 0 && Instant::now() < end {
        std::thread::park_timeout(Duration::from_millis(10));
    }
    assert_eq!(client.metrics().pid, 0);
    record(
        &out,
        &mut checks,
        "worker-shutdown-no-resident-process",
        json!({"pid":0}),
    );
    assert_eq!(std::fs::read(root_path.join("hit.txt")).unwrap(), b"hit");
    assert_eq!(
        std::fs::read(root_path.join("fault.txt")).unwrap(),
        b"fault"
    );
    std::fs::write(out.join("WORKER-IPC-RESULTS.json"),serde_json::to_vec_pretty(&json!({"complete":true,"checks":checks,"fixture":fixture,"sample_files":223,"source_files_unchanged":true})).unwrap()).unwrap();
    println!(
        "RESULT {} real worker IPC checks passed; 223 private files retained",
        checks.len()
    );
}
