//! Native actor tests use only per-test owned files and explicit tag profiles.
use super::*;
use crate::catalog::sort_metadata_tests::{Fixture, tag_writer};

fn wait_view(
    rx: &Receiver<DirectoryUpdate>,
    ticket: Ticket,
    generation: u64,
    total: usize,
    after: u64,
    reject_scan: bool,
    require_exact: bool,
) -> ViewSummary {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        assert!(Instant::now() < deadline, "owned directory view timed out");
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(DirectoryUpdate::View(v))
                if v.ticket == ticket
                    && v.query_generation == generation
                    && v.total == total
                    && v.revision > after
                    && (!require_exact || v.metadata.pending == 0)
                    && matches!(
                        v.state,
                        LoadState::Complete | LoadState::Partial(_) | LoadState::Empty
                    ) =>
            {
                return v;
            }
            Ok(DirectoryUpdate::OrderingPending {
                ticket: t,
                query_generation,
            }) if reject_scan && t == ticket && query_generation == generation => {
                panic!("cached re-sort requested an exact metadata rescan")
            }
            Ok(DirectoryUpdate::Error { message, .. }) => panic!("{message}"),
            Err(mpsc::RecvTimeoutError::Disconnected) => panic!("directory actor stopped"),
            _ => {}
        }
    }
}
fn open(client: &Client, root: PathBuf, ticket: Ticket, reply: SyncSender<DirectoryUpdate>) {
    client
        .send(Command::Open {
            ticket,
            path: root,
            expected: None,
            cancel: Cancel::default(),
            reply,
        })
        .unwrap();
}
fn first_page(
    client: &Client,
    rx: &Receiver<DirectoryUpdate>,
    v: &ViewSummary,
) -> Vec<DirectoryRow> {
    client
        .send(Command::Page {
            ticket: v.ticket,
            revision: v.revision,
            start: 0,
        })
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        assert!(Instant::now() < deadline);
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(DirectoryUpdate::Page {
                ticket,
                revision,
                start: 0,
                rows,
                ..
            }) if ticket == v.ticket && revision == v.revision => return rows,
            Ok(DirectoryUpdate::Error { message, .. }) => panic!("{message}"),
            _ => {}
        }
    }
}
fn close(client: Client, ticket: Ticket, rx: Receiver<DirectoryUpdate>, cache: &PathBuf) {
    client.send(Command::Close(ticket.session)).unwrap();
    drop(client);
    drop(rx);
    let deadline = Instant::now() + Duration::from_secs(3);
    while cache.exists() && Instant::now() < deadline {
        thread::park_timeout(Duration::from_millis(20));
    }
    assert!(
        !cache.exists(),
        "owned actor did not release its disposable cache"
    );
}

#[test]
fn directory_sort_actor_cached_metadata_sort_changes_do_not_repeat_scans() {
    let f = Fixture::new("actor-metadata");
    let root = f.0.join("files");
    std::fs::create_dir(&root).unwrap();
    for n in 0..260 {
        std::fs::write(root.join(format!("item-{n}.txt")), [n as u8; 3]).unwrap();
    }
    let cache = f.0.join("cache");
    let client = Client::start(cache.clone()).unwrap();
    let ticket = Ticket {
        session: 71,
        lane: Lane::Directory,
        generation: 1,
    };
    let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
    open(&client, root, ticket, reply);
    // First exact-value request may finish pending metadata through the established budget.
    client
        .send(Command::Options {
            ticket,
            query_generation: 1,
            options: ViewOptions {
                sort: SortKey::Created,
                ..Default::default()
            },
        })
        .unwrap();
    let mut v = wait_view(&rx, ticket, 1, 260, 0, false, true);
    let first = first_page(&client, &rx, &v);
    assert!(
        first.iter().all(
            |r| r.entry.details.verification.verified() && r.entry.details.created_ms.is_some()
        )
    );
    let epoch = v.cache_epoch;
    let root_file = v.root_file.clone();
    for (i, key) in [
        SortKey::Accessed,
        SortKey::Attributes,
        SortKey::Modified,
        SortKey::Size,
        SortKey::Created,
        SortKey::Name,
        SortKey::Extension,
        SortKey::Location,
        SortKey::FullPath,
    ]
    .into_iter()
    .enumerate()
    {
        let generation = i as u64 + 2;
        client
            .send(Command::Options {
                ticket,
                query_generation: generation,
                options: ViewOptions {
                    sort: key,
                    descending: i % 2 == 0,
                    ..Default::default()
                },
            })
            .unwrap();
        v = wait_view(&rx, ticket, generation, 260, v.revision, true, true);
        assert_eq!(v.cache_epoch, epoch);
        assert_eq!(v.root_file, root_file);
    }
    close(client, ticket, rx, &cache);
}

#[test]
fn directory_sort_actor_live_tags_resort_without_rescanning_membership() {
    let f = Fixture::new("actor-tags");
    let root = f.0.join("files");
    std::fs::create_dir(&root).unwrap();
    let profile = f.0.join("profile");
    let writer = tag_writer(&profile);
    let tx = writer.unchecked_transaction().unwrap();
    for n in 0..260 {
        let path = root.join(format!("item-{n}.txt"));
        std::fs::write(&path, b"owned sorting fixture").unwrap();
        let id = fm_platform_windows::locate(&path).unwrap().id;
        tx.execute(
            "INSERT INTO assignment VALUES(?1,?2)",
            rusqlite::params![
                format!("{:016x}:{:016x}", id.volume, id.object),
                if n % 2 == 0 { 1 } else { 2 }
            ],
        )
        .unwrap();
    }
    tx.commit().unwrap();
    let cache = f.0.join("cache");
    let client = Client::start_with_tag_catalog(cache.clone(), Some(profile)).unwrap();
    let ticket = Ticket {
        session: 72,
        lane: Lane::Directory,
        generation: 1,
    };
    let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
    open(&client, root, ticket, reply);
    let options = ViewOptions {
        sort: SortKey::Tags,
        grouping: EntryGrouping::Mixed,
        ..Default::default()
    };
    client
        .send(Command::Options {
            ticket,
            query_generation: 1,
            options: options.clone(),
        })
        .unwrap();
    // Page metadata is independent of Tags; wait for stable membership first.
    let mut v = wait_view(&rx, ticket, 1, 260, 0, true, false);
    assert_eq!(first_page(&client, &rx, &v)[0].entry.name, "item-1.txt");
    let epoch = v.cache_epoch;
    let root_file = v.root_file.clone();
    let previous = v.revision;
    writer.execute_batch("BEGIN;UPDATE tag SET name='Aardvark' WHERE id=1;UPDATE state SET revision=revision+1;COMMIT").unwrap();
    v = wait_view(&rx, ticket, 1, 260, previous, true, false);
    assert_eq!(v.cache_epoch, epoch);
    assert_eq!(v.root_file, root_file);
    assert_eq!(first_page(&client, &rx, &v)[0].entry.name, "item-0.txt");
    close(client, ticket, rx, &cache);
}
