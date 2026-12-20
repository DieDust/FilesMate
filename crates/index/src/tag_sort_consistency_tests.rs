//! Owned-fixture full-index ordering, stable paging and live tag-update regressions.
use super::*;
use crate::tag_projection::tests::{catalog, fixture};
fn wait_view(
    rx: &Receiver<DirectoryUpdate>,
    ticket: Ticket,
    total: usize,
    after: u64,
    generation: u64,
) -> ViewSummary {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        assert!(
            Instant::now() < deadline,
            "view timeout total={total} after={after}"
        );
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(DirectoryUpdate::View(v))
                if v.ticket == ticket
                    && v.query_generation == generation
                    && v.total == total
                    && v.revision > after
                    && matches!(v.state, LoadState::Complete | LoadState::Empty) =>
            {
                return v;
            }
            Ok(DirectoryUpdate::Error { message, .. }) => panic!("{message}"),
            _ => {}
        }
    }
}
fn page(
    client: &Client,
    rx: &Receiver<DirectoryUpdate>,
    view: &mut ViewSummary,
    options: &mut ViewOptions,
) -> Vec<DirectoryRow> {
    let mut rows = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(30);
    while rows.len() < view.total {
        assert!(Instant::now() < deadline, "unstable page revision {}", view.revision);
        let start = rows.len() - options.query_offset;
        if start == view.rows {
            options.query_offset = rows.len();
            client
                .send(Command::Directory(DirectoryCommand::Options {
                    ticket: view.ticket,
                    query_generation: view.query_generation + 1,
                    options: options.clone(),
                }))
                .unwrap();
            *view = wait_view(
                rx,
                view.ticket,
                view.total,
                view.revision,
                view.query_generation + 1,
            );
            continue;
        }
        client
            .send(Command::Directory(DirectoryCommand::Page {
                ticket: view.ticket,
                revision: view.revision,
                start,
            }))
            .unwrap();
        loop {
            match rx.recv_timeout(Duration::from_secs(10)).unwrap_or_else(|error|
                panic!("{error:?} session={} revision={} start={start}", view.ticket.session, view.revision)) {
                // Registration can publish another completed view after the
                // first page becomes available. The actor rejects stale pages.
                DirectoryUpdate::View(next) if next.ticket == view.ticket
                    && next.query_generation == view.query_generation && next.revision > view.revision
                    && next.total == view.total && matches!(next.state, LoadState::Complete) =>
                {
                    rows.truncate(options.query_offset);
                    *view = next;
                    break;
                }
                DirectoryUpdate::Page {
                    ticket,
                    revision,
                    start: got,
                    rows: batch,
                    ..
                } if ticket == view.ticket && revision == view.revision && got == start => {
                    assert!(!batch.is_empty());
                    rows.extend(batch);
                    break;
                }
                DirectoryUpdate::Error { message, .. } => panic!("{message}"),
                _ => {}
            }
        }
    }
    // Restore the first window so a later live metadata refresh can be read in full.
    options.query_offset = 0;
    client
        .send(Command::Directory(DirectoryCommand::Options {
            ticket: view.ticket,
            query_generation: view.query_generation + 1,
            options: options.clone(),
        }))
        .unwrap();
    *view = wait_view(
        rx,
        view.ticket,
        view.total,
        view.revision,
        view.query_generation + 1,
    );
    rows
}
fn options(descending: bool) -> ViewOptions {
    ViewOptions {
        query: Some("match".into()),
        search: Some(SearchSnapshot {
            sort: "tags".into(),
            descending,
            ..Default::default()
        }),
        ..Default::default()
    }
}
#[test]
fn tags_full_index_scopes_paging_and_live_changes_do_not_rescan_roots() {
    let base = fixture("actor");
    let a = base.join("A");
    let nested = a.join("nested");
    let b = base.join("B");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::create_dir(&b).unwrap();
    let writer = catalog(&base.join("profile"));
    let tx = writer.unchecked_transaction().unwrap();
    let mut files = Vec::new();
    for (root, count) in [(&a, 300), (&nested, 40), (&b, 300)] {
        for i in 0..count {
            let path = root.join(format!("match-{i:04}.txt"));
            std::fs::write(&path, b"owned index fixture").unwrap();
            let file = fm_platform_windows::locate(&path).unwrap();
            let key = format!("{:016x}:{:016x}", file.id.volume, file.id.object);
            if i % 4 != 0 {
                tx.execute(
                    "INSERT INTO assignment VALUES(?1,?2)",
                    params![key, (i % 4) as i64],
                )
                .unwrap();
            }
            files.push((i, file));
        }
    }
    tx.commit().unwrap();
    let client =
        Client::start_with_tag_catalog(base.join("cache"), Some(base.join("profile"))).unwrap();
    client
        .send(Command::RegisterMany(vec![a.clone(), b.clone()]))
        .unwrap();
    let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
    let mut last_view = None;
    for (n, scope, total, descending, secondary) in [
        (1, Scope::Directory, 300, false, false),
        (2, Scope::Directory, 300, true, false),
        (3, Scope::Subtree, 340, false, false),
        (4, Scope::Subtree, 340, true, false),
        (5, Scope::Global, 640, false, false),
        (6, Scope::Global, 640, true, false),
        (7, Scope::Global, 640, true, true),
    ] {
        let ticket = Ticket {
            session: 68000 + n,
            lane: Lane::Directory,
            generation: 1,
        };
        let mut search_options = options(descending);
        if secondary {
            let snapshot = search_options.search.as_mut().unwrap();
            snapshot.sort = "size".into(); // fixture sizes are equal
            snapshot.ranking.secondary_sort = Some("tags".into());
            snapshot.ranking.secondary_descending = descending;
        }
        client
            .send(Command::Search {
                ticket,
                path: a.clone(),
                expected: None,
                scope,
                options: search_options.clone(),
                query_generation: 1,
                cancel: Cancel::default(),
                reply: reply.clone(),
            })
            .unwrap();
        let mut view = wait_view(&rx, ticket, total, 0, 1);
        let rows = page(&client, &rx, &mut view, &mut search_options);
        let mut expected = Vec::new();
        let groups = if descending {
            vec![1, 2, 3, 0]
        } else {
            vec![0, 3, 2, 1]
        };
        for group in groups {
            for i in 0..300 {
                if i % 4 != group {
                    continue;
                }
                for (index, file) in &files {
                    if *index == i
                        && ((scope == Scope::Global)
                            || (scope == Scope::Subtree && file.path.starts_with(&a))
                            || (scope == Scope::Directory
                                && file.path.parent() == Some(a.as_path())))
                    {
                        expected.push(file.id);
                    }
                }
            }
        }
        assert_eq!(
            rows.iter().map(|r| r.entry.file.id).collect::<Vec<_>>(),
            expected
        );
        assert_eq!(
            rows.iter()
                .map(|r| r.id)
                .collect::<std::collections::HashSet<_>>()
                .len(),
            total
        );
        // Completed old sessions must not consume this session's later update events.
        if n < 7 {
            client
                .send(Command::Directory(DirectoryCommand::Close(ticket.session)))
                .unwrap();
        } else {
            last_view = Some((view, search_options));
        }
    }
    let (old, mut search_options) = last_view.unwrap();
    let inspect = crate::capacity_runtime::callers::open_for_cache(
        &base.join("cache"),
        &base.join("cache/index-v4.sqlite"),
        crate::capacity_runtime::Role::ReadOnlyCatalog,
    )
    .unwrap();
    let epochs = || {
        inspect
            .prepare("SELECT hex(path),epoch FROM roots ORDER BY path")
            .unwrap()
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
    };
    let before = epochs();
    let entry_count: i64 = inspect
        .query_row("SELECT count(*) FROM entry", [], |r| r.get(0))
        .unwrap();
    writer.execute_batch("BEGIN;UPDATE tag SET name='Aardvark' WHERE id=1;UPDATE state SET revision=revision+1;COMMIT").unwrap();
    let mut updated = wait_view(&rx, old.ticket, 640, old.revision, old.query_generation);
    let rows = page(&client, &rx, &mut updated, &mut search_options);
    // Descending now orders Group 2 before Alpha before Aardvark before untagged.
    let expected_groups = [2, 3, 1, 0];
    let mut expected = Vec::new();
    for group in expected_groups {
        for i in 0..300 {
            if i % 4 == group {
                for (index, file) in &files {
                    if *index == i {
                        expected.push(file.id);
                    }
                }
            }
        }
    }
    assert_eq!(
        rows.iter().map(|r| r.entry.file.id).collect::<Vec<_>>(),
        expected
    );
    assert_eq!(epochs(), before);
    assert_eq!(
        inspect
            .query_row("SELECT count(*) FROM entry", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        entry_count
    );
    client
        .send(Command::Directory(DirectoryCommand::Page {
            ticket: old.ticket,
            revision: old.revision,
            start: 0,
        }))
        .unwrap();
    client
        .send(Command::Directory(DirectoryCommand::Page {
            ticket: updated.ticket,
            revision: updated.revision,
            start: 0,
        }))
        .unwrap();
    loop {
        match rx.recv_timeout(Duration::from_secs(10)).unwrap() {
            DirectoryUpdate::Page {
                ticket, revision, ..
            } if ticket == updated.ticket => {
                assert_eq!(revision, updated.revision);
                break;
            }
            _ => {}
        }
    }
    client
        .send(Command::Directory(DirectoryCommand::Close(
            updated.ticket.session,
        )))
        .unwrap();
    drop(client);
    println!(
        "EVIDENCE tags directory=300 subtree=340 global=640 ascending_descending=true multi_page=true live_rename=true root_epochs_unchanged=true stale_page_rejected=true"
    );
}
