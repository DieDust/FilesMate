use fm_contracts::*;
use fm_directory::service::{Client, Command};
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

fn wait(
    rx: &mpsc::Receiver<DirectoryUpdate>,
    accept: impl Fn(&DirectoryUpdate) -> bool,
) -> DirectoryUpdate {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let event = rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("directory deadline");
        if accept(&event) {
            return event;
        }
    }
}

#[test]
fn explicit_clicked_row_is_captured_before_selection_can_advance_revision() {
    let base = std::env::temp_dir().join(format!("fm-opening-capture-{}", std::process::id()));
    std::fs::create_dir(&base).unwrap();
    let root = base.join("files");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("click-target.txt"), b"fixture only").unwrap();
    let client = Client::start(base.join("cache")).unwrap();
    let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
    let ticket = Ticket {
        session: 1,
        lane: Lane::Directory,
        generation: 1,
    };
    client
        .send(Command::Open {
            ticket,
            path: root.clone(),
            expected: None,
            cancel: Cancel::default(),
            reply: reply.clone(),
        })
        .unwrap();
    let view = match wait(
        &rx,
        |e| matches!(e, DirectoryUpdate::View(v) if v.state == LoadState::Complete),
    ) {
        DirectoryUpdate::View(v) => v,
        _ => unreachable!(),
    };
    client
        .send(Command::Page {
            ticket,
            revision: view.revision,
            start: 0,
        })
        .unwrap();
    let row = match wait(
        &rx,
        |e| matches!(e, DirectoryUpdate::Page {revision, ..} if *revision == view.revision),
    ) {
        DirectoryUpdate::Page { mut rows, .. } => rows.remove(0),
        _ => unreachable!(),
    };
    assert!(!row.selected);
    // Same ordering as the host adapter: explicit capture then existing selection.
    client
        .send(Command::Capture {
            ticket,
            revision: view.revision,
            request: 10,
            one: Some(row.id),
            reply: reply.clone(),
        })
        .unwrap();
    client
        .send(Command::Select {
            ticket,
            revision: view.revision,
            selection: SelectionCommand::One {
                row: row.id,
                toggle: false,
            },
            primary: Some(row.id),
        })
        .unwrap();
    match wait(&rx, |e| {
        matches!(e, DirectoryUpdate::Captured { request: 10, .. })
    }) {
        DirectoryUpdate::Captured { result, .. } => {
            assert_eq!(result.unwrap(), vec![row.entry.file])
        }
        _ => unreachable!(),
    }
    let selected = match wait(
        &rx,
        |e| matches!(e, DirectoryUpdate::View(v) if v.selected == 1 && v.revision > view.revision),
    ) {
        DirectoryUpdate::View(v) => v,
        _ => unreachable!(),
    };
    assert!(selected.revision > view.revision);
    // Demonstrate the failure prevented by that ordering without executing Shell Open.
    client
        .send(Command::Capture {
            ticket,
            revision: view.revision,
            request: 11,
            one: Some(row.id),
            reply: reply.clone(),
        })
        .unwrap();
    match wait(&rx, |e| {
        matches!(e, DirectoryUpdate::Captured { request: 11, .. })
    }) {
        DirectoryUpdate::Captured { result, .. } => assert!(result.is_err()),
        _ => unreachable!(),
    }
    assert_eq!(
        std::fs::read(root.join("click-target.txt")).unwrap(),
        b"fixture only"
    );
    client.send(Command::Close(ticket.session)).unwrap();
}
