//! Isolated acceptance workload over the production directory actor, without desktop input.
use fm_contracts::*;
use fm_directory::service::{Client, Command};
use std::{
    io::Write,
    path::PathBuf,
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};
fn view(rx: &Receiver<DirectoryUpdate>, predicate: impl Fn(&ViewSummary) -> bool) -> ViewSummary {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        match rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("directory response deadline")
        {
            DirectoryUpdate::View(v) if predicate(&v) => return v,
            DirectoryUpdate::Error { message, .. } => panic!("directory error: {message}"),
            _ => {}
        }
    }
}
fn emit(name: &str, start: Instant, v: &ViewSummary) {
    println!(
        "{}",
        serde_json::json!({"phase":name,"wall_ms":start.elapsed().as_secs_f64()*1000.,"summary":v})
    );
    std::io::stdout().flush().unwrap();
}
fn main() {
    let args: Vec<_> = std::env::args_os().collect();
    let root = PathBuf::from(&args[1]);
    let cache = root.join(format!(
        "cache/directories-v2/process-{}",
        std::process::id()
    ));
    let client = Client::start(cache).unwrap();
    let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
    let mut generation = 0;
    let mut open = |path: PathBuf, name: &str, count: usize| {
        generation += 1;
        let ticket = Ticket {
            session: 1,
            lane: Lane::Directory,
            generation,
        };
        let start = Instant::now();
        client
            .send(Command::Open {
                expected: None,
                ticket,
                path,
                cancel: Cancel::default(),
                reply: reply.clone(),
            })
            .unwrap();
        let v = view(&rx, |v| {
            v.ticket == ticket && v.rows == count && v.state == LoadState::Complete
        });
        emit(name, start, &v);
        v
    };
    let mut v = open(root.join("samples/large"), "flat-cold", 16385);
    for i in 0..10 {
        let start = Instant::now();
        let revision = v.revision;
        let ticket = v.ticket;
        let selection_revision = v.selection_revision;
        client
            .send(Command::Select {
                ticket: v.ticket,
                revision,
                selection: SelectionCommand::Index {
                    index: i + 1,
                    toggle: false,
                },
                primary: None,
            })
            .unwrap();
        v = view(&rx, |v| {
            v.ticket == ticket
                && v.selection_revision > selection_revision
                && v.selected == 1
                && v.primary_index == Some(i + 1)
        });
        emit("flat-select", start, &v);
    }
    // A second live panel shares the already verified catalog snapshot.
    let ticket = Ticket {
        session: 2,
        lane: Lane::Directory,
        generation: 1,
    };
    let start = Instant::now();
    client
        .send(Command::Open {
            expected: None,
            ticket,
            path: root.join("samples/large"),
            cancel: Cancel::default(),
            reply: reply.clone(),
        })
        .unwrap();
    let other = view(&rx, |v| {
        v.ticket == ticket && v.rows == 16385 && v.state == LoadState::Complete
    });
    emit("flat-live-panel-warm", start, &other);
    client.send(Command::Close(2)).unwrap();
    for start_index in [0, 8192, 16000, 512, 15000, 0] {
        let start = Instant::now();
        client
            .send(Command::Page {
                ticket: v.ticket,
                revision: v.revision,
                start: start_index,
            })
            .unwrap();
        loop {
            if let DirectoryUpdate::Page {
                start: offset,
                rows,
                ..
            } = rx.recv_timeout(Duration::from_secs(20)).unwrap()
            {
                if offset == start_index {
                    println!(
                        "{}",
                        serde_json::json!({"phase":"flat-page","wall_ms":start.elapsed().as_secs_f64()*1000.,"start":offset,"rows":rows.len()})
                    );
                    break;
                }
            }
        }
    }
    open(
        root.join("samples/inbox"),
        "switch-small-after-flat",
        std::fs::read_dir(root.join("samples/inbox"))
            .unwrap()
            .count(),
    );
    v = open(root.join("samples/large"), "flat-warm-os-reread", 16385);
    emit("flat-reread-ready", Instant::now(), &v);
    v = open(root.join("samples/performance-tree"), "tree-root", 8);
    let start = Instant::now();
    client
        .send(Command::Expand {
            ticket: v.ticket,
            row: v.root,
            how: Expansion::All,
            cancel: Cancel::default(),
        })
        .unwrap();
    v = view(&rx, |v| {
        v.rows == 16424 && v.unknown == 0 && v.state == LoadState::Complete
    });
    emit("tree-expand-all", start, &v);
    let start = Instant::now();
    let revision = v.revision;
    let ticket = v.ticket;
    let selection_revision = v.selection_revision;
    client
        .send(Command::Select {
            ticket: v.ticket,
            revision,
            selection: SelectionCommand::All,
            primary: None,
        })
        .unwrap();
    v = view(&rx, |v| {
        v.ticket == ticket && v.selection_revision > selection_revision && v.selected == 16424
    });
    emit("tree-select-all", start, &v);
    let start = Instant::now();
    let revision = v.revision;
    let ticket = v.ticket;
    let selection_revision = v.selection_revision;
    client
        .send(Command::Select {
            ticket: v.ticket,
            revision,
            selection: SelectionCommand::Index {
                index: 16423,
                toggle: false,
            },
            primary: None,
        })
        .unwrap();
    v = view(&rx, |v| {
        v.ticket == ticket
            && v.selection_revision > selection_revision
            && v.selected == 1
            && v.primary_index == Some(16423)
    });
    emit("tree-end-selection", start, &v);
    client.send(Command::Close(1)).unwrap();
    drop(client);
    drop(reply);
    drop(rx);
}
