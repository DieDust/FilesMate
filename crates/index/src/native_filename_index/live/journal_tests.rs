use super::super::{Batch, Change, DIRECTORY, LiveRoot, Mailbox, REPARSE_POINT, Snapshot};
use super::*;
use std::{
    fs,
    sync::{Condvar, Mutex, atomic::AtomicBool},
    time::{SystemTime, UNIX_EPOCH},
};

fn journal(next: i64) -> Journal {
    Journal {
        id: 7,
        first: 0,
        lowest_valid: 100,
        next,
    }
}

fn volume() -> Volume {
    Volume {
        mount: r"X:\".into(),
        guid: "fixture".into(),
        serial: 42,
        filesystem: "NTFS".into(),
    }
}

fn record(file: u64, parent: u64, usn: i64, reason: u32, attributes: u32) -> IdChange {
    IdChange {
        file,
        parent,
        usn,
        reason,
        attributes,
    }
}

#[test]
fn a_committed_prefix_reuses_buffered_records_after_ntfs_trims_the_start() {
    let volume = volume();
    let initial = journal(200);
    let start = capture(&volume, &journal(100)).unwrap();
    let mut position = ReplayPosition::new(start);
    let window = position.next_changes(&volume, &initial, |next| {
        assert_eq!(next, 100);
        Ok(IdBatch { next: 200, records: vec![
            record(21, 11, 110, CREATE, 0),
            record(22, 12, 150, CREATE, 0),
        ] })
    }, || Ok(())).unwrap();
    let end = window.end.clone();
    let prefix = Cursor { next_usn: 150, ..end.clone() };
    position.record(prefix.clone(), Some(prefix), Instant::now());
    let window = position.next_changes(&volume, &initial,
        |_| panic!("the remaining journal records were already read"), || Ok(())).unwrap();
    assert_eq!(&window.records[window.first..], &[record(22, 12, 150, CREATE, 0)]);

    let rotated = Journal { first: 160, ..initial };
    assert!(!valid(&position.checked, &volume, &rotated));
    let window = position.next_changes(&volume, &rotated,
        |_| panic!("the buffered suffix still bridges the retained journal"), || Ok(())).unwrap();
    assert_eq!(&window.records[window.first..], &[record(22, 12, 150, CREATE, 0)]);
    let end = window.end.clone();
    assert!(position.should_save(&end, &rotated, 0, true, Instant::now()));

    let past_buffer = Journal { first: 210, next: 220, ..rotated };
    assert!(position.next_changes(&volume, &past_buffer, |_| unreachable!(), || Ok(()))
        .is_err_and(|error| journal_gap(error.as_ref())));
    assert!(position.buffered.is_none());
}

#[test]
fn buffered_replay_still_requires_the_same_journal_and_a_proven_start() {
    let volume = volume();
    let start = capture(&volume, &journal(100)).unwrap();
    let end = capture(&volume, &journal(200)).unwrap();
    assert!(!valid_buffered_interval(&start, &end, &volume, &Journal {
        id: 8, ..journal(220)
    }));
    assert!(!valid_buffered_interval(&start, &end, &volume, &Journal {
        lowest_valid: 160, ..journal(220)
    }));
    let zero = Cursor { next_usn: 0, ..start };
    assert!(!valid_buffered_interval(&zero, &end, &volume, &Journal {
        first: 1, lowest_valid: 0, ..journal(220)
    }));
}

#[test]
fn cursor_only_progress_waits_for_age_replay_budget_or_retention_pressure() {
    let volume = volume();
    let saved = capture(&volume, &journal(100)).unwrap();
    let mut position = ReplayPosition::new(saved.clone());
    let head = journal(900);
    let checked = capture(&volume, &head).unwrap();
    let now = Instant::now();
    assert!(!position.should_save(&checked, &head, 0, true, now));
    position.record(checked.clone(), None, now);
    assert_eq!(position.durable, saved);
    assert_eq!(position.checked, checked);
    assert!(!position.should_save(&checked, &head, 0, true, now + Duration::from_secs(120)));
    assert!(position.should_save(&checked, &head, 0, true, now + CURSOR_SAVE_INTERVAL));
    assert!(position.should_save(&checked, &head, 0, false, now));
    assert!(position.should_save(&checked, &head, 1600, true, now));
    let rolled = Journal { first: 600, ..head.clone() };
    assert!(valid(&checked, &volume, &rolled));
    assert!(position.should_save(&checked, &rolled, 0, true, now));
    let advanced = journal(saved.next_usn + MAX_DEFERRED_JOURNAL_BYTES);
    let advanced_cursor = capture(&volume, &advanced).unwrap();
    assert!(position.should_save(&advanced_cursor, &advanced, 0, true, now));
    position.record(checked.clone(), Some(checked), now);
    assert_eq!(position.durable, position.checked);
    assert_eq!(position.deferred_since, None);
}

#[test]
fn retention_pressure_runs_and_saves_before_the_regular_poll_even_on_a_busy_disk() {
    const CAPACITY: u64 = 32 * 1024 * 1024;
    let volume = volume();
    let saved = capture(&volume, &journal(100)).unwrap();
    let now = Instant::now();
    let mut recovery = Recovery { next_check: Some(now + INTERVAL), ..Recovery::default() };
    let head = journal(saved.next_usn + CAPACITY as i64 / 2);
    let checked = capture(&volume, &head).unwrap();
    assert!(!recovery.periodic_due(now, true));
    recovery.capacity_pressure = near_retention_limit(&saved, &volume, &head, CAPACITY);
    assert!(recovery.periodic_due(now, true));
    let mut position = ReplayPosition::new(saved);
    assert!(position.should_save(&checked, &head, CAPACITY, true, now));
    position.record(checked.clone(), Some(checked), now);
    assert_eq!(position.durable, position.checked);
    recovery.schedule_replay(true);
    assert!(!recovery.periodic_due(now, true));
}

#[test]
#[ignore = "requires a local NTFS volume with an active USN journal"]
fn periodic_empty_interval_leaves_storage_closed_and_preserves_real_changes() {
    let fixture = Fixture::new();
    let source = fixture.0.join("source");
    fs::create_dir(&source).unwrap();
    let storage = fixture.0.join("missing-index");
    let scope = Scope::new(
        LiveRoot { root: source.clone(), storage: storage.clone(), exclude: vec![] },
        &HashSet::new(),
    ).unwrap();
    let shared = Shared {
        stop: AtomicBool::new(false),
        wake: Condvar::new(),
        state: Mutex::new(vec![Mailbox::new(&scope)]),
    };
    let mut reader = UnprivilegedJournal::open(&source).unwrap();
    let observation = reader.journal().unwrap();
    let saved = capture(&reader.volume, &observation).unwrap();
    let mut position = ReplayPosition::new(saved.clone());
    assert_eq!(
        defer_empty_periodic_replay(&scope, &mut reader, &mut position, &observation, &shared)
            .unwrap(),
        Some(true),
    );
    assert_eq!(position.durable, saved);
    assert!(!storage.exists());

    let added = source.join("keep-created-file.txt");
    fs::write(&added, b"new indexed name").unwrap();
    let observation = reader.journal().unwrap();
    assert_eq!(
        defer_empty_periodic_replay(&scope, &mut reader, &mut position, &observation, &shared)
            .unwrap(),
        None,
    );
    assert_eq!(position.checked, saved);
    assert!(position.buffered.as_ref().unwrap().records.iter().any(|entry| {
        entry.file == id(&added) && entry.reason & CREATE != 0
    }));
    assert!(!storage.exists());
}

#[test]
#[ignore = "requires a local NTFS volume with an active USN journal"]
fn empty_journal_prefixes_skip_wal_and_restart_from_the_durable_cursor() {
    let fixture = Fixture::new();
    let source = fixture.0.join("visible");
    let outside = fixture.0.join("outside");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&outside).unwrap();
    let existing = source.join("before-idle-replay.txt");
    fs::write(&existing, b"unchanged file").unwrap();
    let storage = fixture.0.join("index");
    let scope = Scope::new(LiveRoot { root: source.clone(), storage: storage.clone(), exclude: vec![] },
        &HashSet::new()).unwrap();
    let shared = Arc::new(Shared { stop: AtomicBool::new(false), wake: Condvar::new(),
        state: Mutex::new(vec![Mailbox::new(&scope)]) });
    let mut reader = UnprivilegedJournal::open(&source).unwrap();
    store::update(&scope, Job::Full, 0, shared.clone()).unwrap();
    // Initialize the incremental posting table before measuring warm replay.
    let indexed = source.join("already-indexed.txt");
    fs::write(&indexed, b"indexed by the watcher").unwrap();
    let batch = Batch::Paths(BTreeMap::from([(indexed, Change {
        structural: true, present: Some(true), ..Default::default()
    })]));
    store::update(&scope, Job::Changes(Arc::new(batch)), 0, shared.clone()).unwrap();
    let saved = capture(&reader.volume, &reader.journal().unwrap()).unwrap();
    store::update_with_checkpoint(&scope, Job::Journal(Repair::default()), 0, shared.clone(), Some(saved.clone())).unwrap();
    let wal = storage.join("filenames.sqlite-wal");
    let initial_wal = fs::read(&wal).unwrap();

    // A scoped reader sees records from the volume, including changes outside
    // the directory in this fixture. Force several bounded replay steps.
    for n in 0..900 {
        fs::write(outside.join(format!("{n:04}-{}.txt", "a".repeat(120))), b"").unwrap();
    }
    let target = reader.journal().unwrap();
    assert!(target.next - saved.next_usn > 256 * 1024);
    let mut position = ReplayPosition::new(saved.clone());
    store::take_wal_pages();
    let mut steps = 0;
    loop {
        let replayed = replay_step(&scope, &mut reader, &mut position, &target, &shared, true, None,
            |_, _, _| panic!("Unrelated names should not open a write transaction")).unwrap();
        steps += 1;
        if replayed.caught_up { break; }
    }
    assert!(steps > 1);
    assert!(position.checked.next_usn >= target.next);
    assert_eq!(store::take_wal_pages(), 0);
    assert_eq!(store::load_journal_checkpoint(&scope).unwrap(), Some(saved.clone()));

    let unchanged = Repair {
        files: BTreeMap::from([(existing.clone(), FileHint { object: id(&existing), may_insert: false })]),
        ..Default::default()
    };
    let published = store::publish(&scope, Job::Journal(unchanged), 0, shared.clone(),
        Some(position.checked.clone()), false).unwrap();
    assert_eq!(published.checkpoint, Some(saved.clone()));
    assert_eq!(store::take_wal_pages(), 0);
    assert_eq!(fs::read(wal).unwrap(), initial_wal);
    eprintln!("Checked {} bytes of journal positions in {steps} bounded steps with no index WAL changes",
        target.next - saved.next_usn);

    // Simulate losing the in-memory position before the first optional write.
    let mut position = ReplayPosition::new(store::load_journal_checkpoint(&scope).unwrap().unwrap());
    assert_eq!(position.checked, saved);
    let added = source.join("after-idle-replay.txt");
    fs::rename(&existing, &added).unwrap();
    let target = reader.journal().unwrap();
    loop {
        let replayed = replay_step(&scope, &mut reader, &mut position, &target, &shared, true, None,
            |repair, next, persist| store::publish(&scope, Job::Journal(repair), 0, shared.clone(),
                Some(next.clone()), persist)).unwrap();
        if replayed.caught_up { break; }
    }
    let snapshot = Snapshot::open(&storage).unwrap();
    assert!(snapshot.search("before-idle-replay", 5).unwrap().is_empty());
    assert_eq!(snapshot.search("after-idle-replay", 5).unwrap()[0].path, added);
    assert_eq!(store::load_journal_checkpoint(&scope).unwrap(), Some(position.durable));
    assert!(store::load_journal_checkpoint(&scope).unwrap().unwrap().next_usn > saved.next_usn);
}

#[test]
fn leaves_changes_beyond_the_fixed_fence_for_the_next_pass() {
    let volume = volume();
    let saved = capture(&volume, &journal(100)).unwrap();
    let mut starts = Vec::new();
    let (advanced, records) = read_interval(
        &saved,
        &volume,
        &journal(300),
        |start| {
            starts.push(start);
            match start {
                100 => Ok(IdBatch {
                    next: 220,
                    records: vec![record(5, 1, 126, CREATE, 0)],
                }),
                220 => Ok(IdBatch {
                    next: 500,
                    records: vec![record(6, 3, 240, NEW_NAME, 0), record(7, 3, 300, CREATE, 0)],
                }),
                _ => panic!("Recovery chased changes after the captured fence"),
            }
        },
        || Ok(()),
    )
    .unwrap();
    assert_eq!(starts, [100, 220]);
    assert_eq!(advanced.next_usn, 300);
    assert_eq!(records.iter().map(|record| record.usn).collect::<Vec<_>>(), [126, 240]);
    let (after, records) = read_interval(&advanced, &volume, &journal(500), |start| {
        assert_eq!(start, 300);
        Ok(IdBatch { next: 500, records: vec![record(7, 3, 300, CREATE, 0)] })
    }, || Ok(())).unwrap();
    assert_eq!(after.next_usn, 500);
    assert_eq!(records, [record(7, 3, 300, CREATE, 0)]);
}

#[test]
fn resumed_check_finishes_at_its_original_end_and_validates_the_current_floor() {
    let required = RequiredReplay { journal_id: 7, start: 100, end: 300, skipped: 0, checkpoint_reader: None };
    let current = journal(600);
    assert_eq!(required.observation(&current, 150).next, 300);
    let current = Journal { first: 180, ..current };
    let bounded = required.observation(&current, 150);
    let cursor = capture(&volume(), &journal(150)).unwrap();
    assert_eq!(bounded.first, 180);
    assert!(!valid(&cursor, &volume(), &bounded));
    let replacement = Journal { id: 8, ..current };
    assert_eq!(required.observation(&replacement, 150), replacement);
    let advanced = capture(&volume(), &journal(400)).unwrap();
    let advanced_bound = required.observation(&current, advanced.next_usn);
    assert_eq!(advanced_bound.next, 400);
    assert!(valid(&advanced, &volume(), &advanced_bound));
}

#[test]
#[ignore = "requires a local NTFS volume with an active USN journal"]
fn ordinary_ntfs_replays_a_saved_cursor_before_the_watcher_starts() {
    let fixture = Fixture::new();
    let source = fixture.0.join("visible");
    fs::create_dir(&source).unwrap();
    let original = source.join("before-real-journal.txt");
    fs::write(&original, b"before").unwrap();
    let retired = source.join("retired-real-journal");
    fs::create_dir(&retired).unwrap();
    fs::write(retired.join("retired-real-journal.txt"), b"indexed before replay").unwrap();
    let unrelated = fixture.0.join("excluded");
    fs::create_dir(&unrelated).unwrap();
    let volume = fm_platform_windows::ntfs::volume(&source).unwrap();
    let mount = volume.mount.clone();

    // Admit only the temporary fixture within the mounted drive.
    let mut excluded = Vec::new();
    let mut child = source.as_path();
    while child != mount {
        let parent = child.parent().expect("temporary directory is on the journal volume");
        excluded.extend(fs::read_dir(parent).unwrap().map(|entry| entry.unwrap().path())
            .filter(|path| key(path) != key(child)));
        child = parent;
    }
    let storage = fixture.0.join("storage");
    let scope = Scope::new(LiveRoot { root: mount, storage: storage.clone(), exclude: excluded },
        &HashSet::new()).unwrap();
    let shared = Arc::new(Shared { stop: AtomicBool::new(false), wake: Condvar::new(),
        state: Mutex::new(vec![Mailbox::new(&scope)]) });
    let reader = open(&scope).unwrap();
    let start = capture(&volume, &reader.journal().unwrap()).unwrap();
    store::update(&scope, Job::Full, 0, shared.clone()).unwrap();
    let repair = Repair::default();
    store::update_with_checkpoint(&scope, Job::Journal(repair), 0, shared.clone(), Some(start.clone())).unwrap();
    let offline = retired.join("created-in-earlier-prefix.txt");
    fs::write(&offline, b"created before the parent was deleted").unwrap();
    // Force the creation and its parent's deletion into different replay batches.
    for number in 0..=MAX_HINTS {
        fs::create_dir(unrelated.join(number.to_string())).unwrap();
    }
    fs::remove_file(offline).unwrap();
    fs::remove_file(retired.join("retired-real-journal.txt")).unwrap();
    fs::remove_dir(&retired).unwrap();
    fs::rename(&original, source.join("after-real-journal.txt")).unwrap();
    let catch_up_to = reader.journal().unwrap().next;
    assert!(catch_up_to > start.next_usn);

    let mut recovery = Recovery::default();
    let mut processed_prefix = false;
    loop {
        match recovery.run(&scope, 0, &shared, Reconcile::Required, false, true) {
            Outcome::Pending => processed_prefix = true,
            Outcome::Complete(result) => { result.unwrap(); break; }
            _ => panic!("saved NTFS cursor should work before watcher initialization"),
        }
    }
    assert!(processed_prefix, "the deletion must fall after the first replay prefix");
    assert_eq!(shared.state.lock().unwrap()[0].status.check, Some(LiveCheck::Incremental));
    assert!(store::load_journal_checkpoint(&scope).unwrap().unwrap().next_usn >= catch_up_to);
    let snapshot = Snapshot::open(&storage).unwrap();
    assert!(snapshot.search("before-real-journal", 5).unwrap().is_empty());
    assert!(snapshot.search("retired-real-journal", 5).unwrap().is_empty());
    assert_eq!(snapshot.search("after-real-journal", 5).unwrap().len(), 1);

    let live = source.join("batched-real-journal.txt");
    fs::write(&live, b"one committed change").unwrap();
    let head = reader.journal().unwrap().next;
    let batch = Arc::new(Batch::Paths(std::collections::BTreeMap::from([(
        live.clone(),
        super::super::Change { structural: true, present: Some(true), ..Default::default() },
    )])));
    recovery.update(&scope, 0, &shared, batch).unwrap();
    assert!(store::load_journal_checkpoint(&scope).unwrap().unwrap().next_usn >= head);
    assert_eq!(snapshot.search("batched-real-journal", 5).unwrap()[0].path, live);

    let durable = store::load_journal_checkpoint(&scope).unwrap().unwrap();
    fs::write(unrelated.join("ignored-after-checkpoint.txt"), b"outside index scope").unwrap();
    let mut replay_reader = open(&scope).unwrap();
    let observation = replay_reader.journal().unwrap();
    let position = recovery.position.as_mut().unwrap();
    loop {
        let replayed = replay_step(&scope, &mut replay_reader, position, &observation, &shared, true, None,
            |repair, cursor, persist| store::publish(&scope, Job::Journal(repair), 0, shared.clone(),
                Some(cursor.clone()), persist)).unwrap();
        if replayed.caught_up { break; }
    }
    let checked = position.checked.clone();
    assert!(checked.next_usn > durable.next_usn);
    assert_eq!(store::load_journal_checkpoint(&scope).unwrap(), Some(durable));
    recovery.save_position(&scope).unwrap();
    assert_eq!(store::load_journal_checkpoint(&scope).unwrap(), Some(checked));

    let journal = reader.journal().unwrap();
    let expired = Cursor { next_usn: journal.first.max(journal.lowest_valid).saturating_sub(1),
        ..capture(&volume, &journal).unwrap() };
    assert!(!valid(&expired, &volume, &journal));
    store::update_with_checkpoint(
        &scope, Job::Journal(Repair::default()), 0, shared.clone(), Some(Cursor {
            journal_id: expired.journal_id ^ (1u64 << 63),
            ..expired.clone()
        }),
    ).unwrap();
    assert!(matches!(recovery.run(&scope, 0, &shared, Reconcile::Required, true, true),
        Outcome::DeferredFull));
    assert!(recovery.waiting_for_full());
    assert_eq!(snapshot.search("batched-real-journal", 5).unwrap()[0].path, live);
    let Outcome::Complete(result) = recovery.run(&scope, 0, &shared, Reconcile::Required, true, false)
        else { panic!("the queued recovery should run when there is no incremental peer"); };
    result.unwrap();
    assert_eq!(shared.state.lock().unwrap()[0].status.check, Some(LiveCheck::JournalGap));
    let saved = store::load_journal_checkpoint(&scope).unwrap().unwrap();
    assert!(valid(&saved, &volume, &reader.journal().unwrap()));
    let mut restarted = Recovery::default();
    loop {
        match restarted.run(&scope, 0, &shared, Reconcile::Required, false, true) {
            Outcome::Pending => {}
            Outcome::Complete(result) => { result.unwrap(); break; }
            _ => panic!("the recovered store should continue incrementally after restart"),
        }
    }
    assert_eq!(shared.state.lock().unwrap()[0].status.check, Some(LiveCheck::Incremental));
}

#[test]
fn rejects_replaced_or_wrapped_journal_and_bad_pages_without_advancing() {
    let volume = volume();
    let saved = capture(&volume, &journal(100)).unwrap();
    for gap in [
        Journal {
            id: 8,
            ..journal(300)
        },
        Journal {
            first: 110,
            ..journal(300)
        },
        Journal {
            lowest_valid: 110,
            ..journal(300)
        },
        Journal {
            lowest_valid: 10,
            ..journal(99)
        },
    ] {
        assert!(
            read_interval(
                &saved,
                &volume,
                &gap,
                |_| panic!("read after a discontinuity"),
                || Ok(())
            )
            .is_err()
        );
    }
    let remounted = Volume {
        guid: "another-volume".into(),
        ..volume.clone()
    };
    assert!(!valid(&saved, &remounted, &journal(300)));
    for (next, at) in [(100, 101), (200, 92), (200, 200)] {
        assert!(
            read_interval(
                &saved,
                &volume,
                &journal(300),
                |_| {
                    Ok(IdBatch {
                        next,
                        records: vec![record(5, 1, at, DELETE, 0)],
                    })
                },
                || Ok(())
            )
            .is_err()
        );
    }
}

#[test]
fn contiguous_backlog_resumes_after_both_batch_limits() {
    let volume = volume();
    let saved = capture(&volume, &journal(100)).unwrap();
    let (after_pages, _) = read_interval(
        &saved, &volume, &journal(100_000),
        |start| Ok(IdBatch { next: start + 1, records: Vec::new() }), || Ok(()),
    ).unwrap();
    assert_eq!(after_pages.next_usn, saved.next_usn + MAX_PAGES as i64);

    let per_page = (MAX_RECORDS * 3 / 4) as i64;
    let end = saved.next_usn + 3 * per_page + 100;
    let mut current = saved;
    let mut visited = Vec::new();
    let mut starts = Vec::new();
    let mut batches = 0;
    while current.next_usn < end {
        let (next, records) = read_interval(
            &current, &volume, &journal(end),
            |start| {
                starts.push(start);
                let next = (start + per_page).min(end);
                Ok(IdBatch { next, records: (start..next)
                    .map(|usn| record(5, 1, usn, CREATE, 0)).collect() })
            }, || Ok(()),
        ).unwrap();
        assert!(next.next_usn > current.next_usn && records.len() < MAX_RECORDS + per_page as usize);
        visited.extend(records.into_iter().map(|r| r.usn));
        current = next;
        batches += 1;
    }
    assert_eq!(batches, 2);
    assert_eq!(starts, [100, 100 + per_page, 100 + 2 * per_page, 100 + 3 * per_page]);
    assert_eq!(visited, (100..end).collect::<Vec<_>>());
}

#[test]
fn directory_budget_commits_prefixes_until_all_changed_folders_are_covered() {
    let volume = volume();
    let scope = Scope::new(LiveRoot {
        root: volume.mount.clone(), storage: r"Y:\index".into(), exclude: Vec::new(),
    }, &HashSet::new()).unwrap();
    let end = 100 + 3 * MAX_HINTS as i64;
    let mut saved = capture(&volume, &journal(100)).unwrap();
    let mut visited = BTreeSet::new();
    let records: Vec<_> = (saved.next_usn..end)
        .map(|usn| record(1_000_000, usn as u64, usn, CREATE, 0)).collect();
    let mut remaining = records.as_slice();
    while saved.next_usn < end {
        let replay = bound_repair(&scope, &volume.mount, 1, capture(&volume, &journal(end)).unwrap(),
            remaining, &HashMap::new(), |id, _| Ok(volume.mount.join(format!("changed-{id}"))),
            || Ok(())).unwrap();
        assert!(replay.checkpoint.next_usn > saved.next_usn && replay.repair.parents.len() <= MAX_HINTS);
        remaining = &remaining[replay.consumed..];
        visited.extend(replay.repair.parents);
        saved = replay.checkpoint;
    }
    assert!(remaining.is_empty());
    assert_eq!(visited.len(), 3 * MAX_HINTS);
    assert!(visited.contains(&volume.mount.join("changed-100")));
    assert!(visited.contains(&volume.mount.join(format!("changed-{}", end - 1))));
}

#[test]
fn a_parent_listing_coalesces_file_hints_before_applying_the_lookup_budget() {
    let volume = volume();
    let scope = Scope::new(LiveRoot {
        root: volume.mount.clone(), storage: r"Y:\index".into(), exclude: Vec::new(),
    }, &HashSet::new()).unwrap();
    let mut records: Vec<_> = (0..MAX_RECORDS - 1)
        .map(|n| record(1000 + n as u64, 2, 100 + n as i64, CREATE, 0))
        .collect();
    let end = 100 + MAX_RECORDS as i64;
    records.push(record(1000, 2, end - 1, DELETE, 0));
    let mut resolved = Vec::new();
    let parent = volume.mount.join("busy");
    let replay = bound_repair(&scope, &volume.mount, 1, capture(&volume, &journal(end)).unwrap(),
        &records, &HashMap::new(), |id, single_file| {
            resolved.push((id, single_file));
            Ok(parent.clone())
        }, || Ok(())).unwrap();
    assert_eq!(replay.checkpoint.next_usn, end);
    assert_eq!(replay.consumed, records.len());
    assert_eq!(resolved, [(2, false)]);
    assert_eq!(replay.repair.parents, BTreeSet::from([parent.clone()]));
    assert_eq!(replay.repair.parent_ids, BTreeMap::from([(parent, 2)]));
    assert!(replay.repair.files.is_empty());
}

#[test]
fn committed_listings_cover_only_older_file_changes_for_the_same_parent() {
    let volume = volume();
    let scope = Scope::new(LiveRoot {
        root: volume.mount.clone(), storage: r"Y:\index".into(), exclude: Vec::new(),
    }, &HashSet::new()).unwrap();
    let before = capture(&volume, &journal(100)).unwrap();
    let mut position = ReplayPosition::new(before);
    position.remember_listings(vec![2], 200);
    let events = [
        record(10, 2, 102, CREATE, 0),
        record(11, 2, 190, DELETE, 0),
        record(12, 3, 191, OLD_NAME, 0),
        record(13, 2, 199, NEW_NAME, DIRECTORY),
        record(14, 2, 200, BASIC_INFO, 0),
        record(15, 2, 201, HARD_LINK, 0),
    ];
    let mut resolved = BTreeSet::new();
    let replay = bound_repair(&scope, &volume.mount, 1, capture(&volume, &journal(300)).unwrap(),
        &events, &position.observed_parents, |id, single_file| {
            resolved.insert((id, single_file));
            Ok(if id == 13 { volume.mount.join("2").join("13") } else { volume.mount.join(id.to_string()) })
        }, || Ok(())).unwrap();
    assert_eq!(resolved, BTreeSet::from([(2, false), (3, false), (13, false)]));
    assert_eq!(replay.repair.moved, BTreeSet::from([key(&volume.mount.join(r"2\13"))]));
    let checkpoint = replay.checkpoint;
    // Once the checked cursor reaches the observation, later batches cannot
    // reuse it and opening from disk also starts without remembered listings.
    position.record(checkpoint.clone(), Some(checkpoint), Instant::now());
    assert!(position.observed_parents.is_empty());
    let attempt = bound_repair(&scope, &volume.mount, 1, capture(&volume, &journal(300)).unwrap(),
        &events[..2], &HashMap::from([(2, 190)]), |id, single_file| {
            assert_eq!((id, single_file), (2, false));
            Ok(volume.mount.join("2"))
        }, || Ok(())).unwrap();
    assert_eq!(attempt.repair.parents, BTreeSet::from([volume.mount.join("2")]));
}

#[test]
fn two_busy_journals_finish_their_saved_intervals_while_new_records_arrive() {
    let volumes = [
        volume(),
        Volume { mount: r"Y:\".into(), guid: "other-fixture".into(), serial: 43, ..volume() },
    ];
    let scopes = volumes.each_ref().map(|volume| Scope::new(LiveRoot {
        root: volume.mount.clone(), storage: r"Z:\index".into(), exclude: Vec::new(),
    }, &HashSet::new()).unwrap());
    let mut positions = volumes.each_ref().map(|volume| {
        ReplayPosition::new(capture(volume, &journal(100)).unwrap())
    });
    let ends = [100 + 212_000 * 80, 100 + 263_000 * 80];
    let targets = ends.map(|end| RequiredReplay { journal_id: 7, start: 100, end, skipped: 0, checkpoint_reader: None });
    let mut listings = [0, 0];
    let mut listings_seen = [Vec::new(), Vec::new()];
    let mut completed = [false, false];
    for turn in 1..100 {
        for i in 0..volumes.len() {
            if completed[i] { continue; }
            let active = journal(ends[i] + turn * 800);
            let position = &mut positions[i];
            let bounded = targets[i].observation(&active, position.checked.next_usn);
            position.next_changes(&volumes[i], &bounded, |start| {
                let next = (start + 819 * 80).min(active.next);
                let records = (start..next).step_by(80).map(|usn| {
                    let slot = ((usn - 100) / 80) as u64;
                    record(1000 + slot % 187, 2 + slot % (i as u64 + 2), usn,
                        if slot % 3 == 0 { CREATE } else { OLD_NAME }, 0)
                }).collect();
                Ok(IdBatch { next, records })
            }, || Ok(())).unwrap();
            let window = position.buffered.as_ref().unwrap();
            let replay = bound_repair(&scopes[i], &volumes[i].mount, 1, window.end.clone(),
                &window.records[window.first..], &position.observed_parents,
                |id, _| Ok(volumes[i].mount.join(format!("folder-{id}"))), || Ok(())).unwrap();
            listings[i] += replay.repair.parents.len();
            let confirmed = replay.repair.parent_ids.into_values().collect::<Vec<_>>();
            listings_seen[i].extend(confirmed.iter().copied());
            let checkpoint = replay.checkpoint;
            position.record(checkpoint.clone(), Some(checkpoint), Instant::now());
            position.remember_listings(confirmed, active.next);
            completed[i] = position.checked.next_usn == ends[i];
        }
        if completed == [true, true] { break; }
    }
    assert_eq!(completed, [true, true]);
    assert_eq!(listings, [2, 3]);
    assert_eq!(listings_seen, [vec![2, 3], vec![2, 3, 4]]);
    for (i, position) in positions.iter().enumerate() {
        // The watcher or later journal check must still process new edits
        // once the earlier observation no longer covers their USN.
        let later = ends[i] + 200_000;
        let replay = bound_repair(&scopes[i], &volumes[i].mount, 1,
            capture(&volumes[i], &journal(later + 80)).unwrap(),
            &[record(1000, 2, later, DELETE, 0)], &position.observed_parents,
            |_, _| Ok(volumes[i].mount.join("folder-2")), || Ok(())).unwrap();
        assert_eq!(replay.repair.parents, BTreeSet::from([volumes[i].mount.join("folder-2")]));
    }
}

#[test]
fn missing_parent_record_can_be_followed_by_its_deletion_in_the_next_batch() {
    let volume = volume();
    let scope = Scope::new(LiveRoot {
        root: volume.mount.clone(), storage: r"Y:\index".into(), exclude: Vec::new(),
    }, &HashSet::new()).unwrap();
    let before_delete = repair(&scope, &volume.mount, 1, &[record(28, 20, 102, CREATE, 0)],
        |_, _| Err(io::Error::from(io::ErrorKind::NotFound)), || Ok(())).unwrap();
    assert!(before_delete.parents.is_empty());
    let deletion = repair(&scope, &volume.mount, 1, &[record(20, 4, 103, DELETE, DIRECTORY)],
        |id, _| { assert_eq!(id, 4); Ok(volume.mount.join("survivor")) }, || Ok(())).unwrap();
    assert_eq!(deletion.parents, BTreeSet::from([volume.mount.join("survivor")]));
}

#[test]
fn metadata_repairs_check_only_a_verified_single_link_in_its_recorded_parent() {
    let volume = volume();
    let parent = volume.mount.join("parent");
    let file = parent.join("note.txt");
    let scope = Scope::new(LiveRoot {
        root: volume.mount.clone(), storage: r"Y:\index".into(), exclude: Vec::new(),
    }, &HashSet::new()).unwrap();
    let records = [record(10, 2, 103, BASIC_INFO, 0), record(10, 2, 104, BASIC_INFO, 0)];
    let mut file_lookups = 0;
    let direct = repair(&scope, &volume.mount, 1, &records, |id, single_file| {
        match (id, single_file) {
            (2, false) => Ok(parent.clone()),
            (10, true) => { file_lookups += 1; Ok(file.clone()) }
            _ => panic!("unexpected lookup"),
        }
    }, || Ok(())).unwrap();
    assert_eq!(file_lookups, 1);
    assert!(direct.parents.is_empty());
    assert_eq!(direct.files, BTreeMap::from([(file, FileHint { object: 10, may_insert: false })]));

    let fallback = repair(&scope, &volume.mount, 1, &records, |id, single_file| {
        match (id, single_file) {
            (2, false) => Ok(parent.clone()),
            (10, true) => Ok(volume.mount.join("moved").join("note.txt")),
            _ => panic!("unexpected lookup"),
        }
    }, || Ok(())).unwrap();
    assert_eq!(fallback.parents, BTreeSet::from([parent]));
    assert!(fallback.files.is_empty());
}

#[test]
fn replay_inserts_known_files_without_listing_the_destination_directory() {
    let fixture = Fixture::new();
    let source = fixture.0.join("source");
    let left = source.join("left");
    let right = source.join("right");
    fs::create_dir_all(&left).unwrap();
    fs::create_dir_all(&right).unwrap();
    let old = left.join("before-moving.txt");
    fs::write(&old, []).unwrap();
    fs::write(left.join("one-sibling.txt"), []).unwrap();
    for item in 0..256 {
        fs::write(right.join(format!("unchanged-{item:03}.txt")), []).unwrap();
    }
    let scope = Scope::new(LiveRoot {
        root: source.clone(), storage: fixture.0.join("index"), exclude: Vec::new(),
    }, &HashSet::new()).unwrap();
    let shared = Arc::new(Shared {
        stop: AtomicBool::new(false),
        wake: Condvar::new(),
        state: Mutex::new(vec![Mailbox::new(&scope)]),
    });
    let volume = fm_platform_windows::ntfs::volume(&source).unwrap();
    let root_id = id(&source);
    let left_id = id(&left);
    let right_id = id(&right);
    let before = capture(&volume, &journal(100)).unwrap();
    store::update_with_checkpoint(&scope, Job::Full, 0, shared.clone(), Some(before)).unwrap();

    let created = right.join("new-in-index.txt");
    fs::write(&created, []).unwrap();
    let created_id = id(&created);
    let mut creation = repair(&scope, &volume.mount, root_id,
        &[record(created_id, right_id, 110, CREATE, 0)],
        |id, single| match (id, single) {
            (id, false) if id == right_id => Ok(right.clone()),
            (id, true) if id == created_id => Ok(created.clone()),
            _ => panic!("unexpected creation hint"),
        }, || Ok(())).unwrap();
    assert!(creation.parents.is_empty());
    mark_check(&shared, 0, LiveCheck::Incremental);
    let target = RequiredReplay { journal_id: 7, start: 100, end: 200, skipped: 0, checkpoint_reader: None };
    target.report(&shared, 0, 120);
    creation.report_progress = true;
    let next = capture(&volume, &journal(120)).unwrap();
    let published = store::publish(&scope, Job::Journal(creation), 0, shared.clone(), Some(next.clone()), true).unwrap();
    assert_eq!(published.checkpoint, Some(next));
    assert!(published.observed_parents.is_empty());
    {
        let mail = shared.state.lock().unwrap();
        assert_eq!(mail[0].status.entries, 0);
        let progress = mail[0].status.journal_progress.unwrap();
        assert_eq!(progress.percent(), Some(20));
        assert_eq!(progress.stage, LiveJournalStage::SavingIndex);
    }
    let db = Snapshot::open(&scope.root.storage).unwrap();
    assert_eq!(db.search("new-in-index", 2).unwrap()[0].path, created);
    drop(db);

    let moved = right.join("after-moving.txt");
    fs::rename(&old, &moved).unwrap();
    let moved_id = id(&moved);
    let mut rename = repair(&scope, &volume.mount, root_id,
        &[record(moved_id, left_id, 121, OLD_NAME, 0), record(moved_id, right_id, 122, NEW_NAME, 0)],
        |id, single| match (id, single) {
            (id, false) if id == left_id => Ok(left.clone()),
            (id, false) if id == right_id => Ok(right.clone()),
            (id, true) if id == moved_id => Ok(moved.clone()),
            _ => panic!("unexpected rename hint"),
        }, || Ok(())).unwrap();
    assert_eq!(rename.parents, BTreeSet::from([left]));
    rename.report_progress = true;
    let next = capture(&volume, &journal(130)).unwrap();
    let published = store::publish(&scope, Job::Journal(rename), 0, shared.clone(), Some(next.clone()), true).unwrap();
    assert_eq!(published.checkpoint, Some(next));
    assert_eq!(published.observed_parents, [left_id]);
    assert_eq!(shared.state.lock().unwrap()[0].status.entries, 1);
    let db = Snapshot::open(&scope.root.storage).unwrap();
    assert!(db.search("before-moving", 2).unwrap().is_empty());
    assert_eq!(db.search("after-moving", 2).unwrap()[0].path, moved);
    assert_eq!(db.search("unchanged-", 300).unwrap().len(), 256);
}

#[test]
fn reparse_changes_never_follow_targets_and_unresolved_access_errors_remain_retryable() {
    let mount = PathBuf::from(r"X:\");
    let root = LiveRoot {
        root: mount.clone(),
        storage: r"Y:\index".into(),
        exclude: vec![r"X:\private".into()],
    };
    let scope = Scope::new(root, &HashSet::new()).unwrap();
    let repair = repair(
        &scope,
        &mount,
        1,
        &[
            record(20, 4, 101, NEW_NAME, DIRECTORY | REPARSE_POINT),
            record(25, 4, 102, CREATE, 0),
            record(28, 21, 103, CREATE, 0),
            record(24, 5, 104, DELETE, 0),
            record(5, 4, 105, DELETE, DIRECTORY),
            record(23, 4, 106, SECURITY, DIRECTORY),
        ],
        |id, _| match id {
            4 => Ok(r"X:\visible".into()),
            21 => Ok(r"X:\private\child".into()),
            23 => Ok(r"X:\visible\permission-restored".into()),
            _ => panic!("Unexpected native path attempt for a reparse or deleted directory"),
        },
        || Ok(()),
    )
    .unwrap();
    assert_eq!(
        repair.parents,
        BTreeSet::from([PathBuf::from(r"X:\visible")])
    );
    assert_eq!(
        repair.moved,
        BTreeSet::from([key(Path::new(r"X:\visible\permission-restored"))])
    );
    let denied = super::repair(
        &scope,
        &mount,
        1,
        &[record(20, 4, 101, NEW_NAME, 0), record(21, 1, 102, CREATE, 0)],
        |_, _| Err(io::Error::from(io::ErrorKind::PermissionDenied)),
        || Ok(()),
    ).unwrap();
    assert_eq!(denied.inaccessible, 1);
    assert_eq!(denied.parents, BTreeSet::from([scope.root.root.clone()]));

    let acl = super::repair(
        &scope, &mount, 1, &[record(20, 1, 101, SECURITY, DIRECTORY)],
        |_, _| Err(io::Error::from(io::ErrorKind::PermissionDenied)), || Ok(()),
    ).unwrap();
    assert_eq!(acl.recheck_subtrees, BTreeSet::from([scope.root_key.clone()]));

    let transient = super::repair(
        &scope, &mount, 1, &[record(20, 4, 101, NEW_NAME, 0)],
        |_, _| Err(io::Error::from_raw_os_error(32)), || Ok(()),
    ).err().expect("a sharing failure must be retried");
    assert!(!journal_gap(transient.as_ref()));
}

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let folder = std::env::temp_dir().join(format!(
            "fm-filename-journal-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        fs::create_dir(&folder).unwrap();
        Self(folder)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn id(path: &Path) -> u64 {
    fm_platform_windows::locate(path).unwrap().id.object
}

#[test]
fn ordinary_ntfs_adapter_reports_our_fixture_ids_and_resolves_its_own_parent() {
    let fixture = Fixture::new();
    let mut reader = match UnprivilegedJournal::open(&fixture.0) {
        Ok(reader) => reader,
        Err(error) if error.kind() == io::ErrorKind::Unsupported => return,
        Err(error) => panic!("Could not open the fixture's ordinary NTFS handle: {error}"),
    };
    let before = match reader.journal() {
        Ok(before) => before,
        Err(error) if matches!(error.raw_os_error(), Some(1 | 50 | 1179)) => return,
        Err(error) => panic!("Could not query the fixture's NTFS journal: {error}"),
    };
    let created = fixture.0.join("journal-name-样本.txt");
    fs::write(&created, "fixture").unwrap();
    let file = id(&created);
    let batch = match reader.changes(before.next, before.id, CREATE) {
        Ok(batch) => batch,
        Err(error) if matches!(error.raw_os_error(), Some(1 | 50)) => return,
        Err(error) => panic!("Could not read the fixture's NTFS changes: {error}"),
    };
    assert!(batch.next > before.next);
    assert!(batch.records.iter().any(|change| change.file == file
        && change.parent == reader.directory.object
        && change.reason & CREATE != 0));
    assert_eq!(
        key(&reader.path_hint(reader.directory.object).unwrap()),
        key(&fixture.0)
    );
}

#[test]
#[ignore = "requires a local NTFS volume"]
fn retired_ntfs_parent_in_an_earlier_batch_does_not_block_other_changes() {
    let fixture = Fixture::new();
    let source = fixture.0.join("source");
    let removed = source.join("removed");
    let live = source.join("live");
    fs::create_dir_all(&removed).unwrap();
    fs::create_dir(&live).unwrap();
    let old_file = removed.join("older-change.txt");
    fs::write(&old_file, "older change").unwrap();
    let old_file_id = id(&old_file);
    let removed_id = id(&removed);
    let volume = fm_platform_windows::ntfs::volume(&source).unwrap();
    let reader = UnprivilegedJournal::open(&volume.mount).unwrap();
    assert_eq!(key(&reader.path_hint(removed_id).unwrap()), key(&removed));

    let renamed = source.join("renamed");
    fs::rename(&removed, &renamed).unwrap();
    assert_eq!(key(&reader.path_hint(removed_id).unwrap()), key(&renamed));
    fs::remove_file(renamed.join("older-change.txt")).unwrap();
    fs::remove_dir(renamed).unwrap();
    assert_eq!(
        reader.path_hint(removed_id).unwrap_err().kind(),
        io::ErrorKind::NotFound,
    );

    let scope = Scope::new(
        LiveRoot {
            root: source.clone(),
            storage: fixture.0.join("index"),
            exclude: Vec::new(),
        },
        &HashSet::new(),
    )
    .unwrap();
    let shared = Arc::new(Shared {
        stop: AtomicBool::new(false),
        wake: Condvar::new(),
        state: Mutex::new(vec![Mailbox::new(&scope)]),
    });
    let start = capture(&volume, &journal(100)).unwrap();
    store::update_with_checkpoint(&scope, Job::Full, 0, shared.clone(), Some(start)).unwrap();
    let new_file = live.join("newer-change.txt");
    fs::write(&new_file, "newer change").unwrap();
    let new_id = id(&new_file);
    // The parent has disappeared by lookup time, although its deletion record
    // is beyond the prefix currently being replayed.
    let repair = repair(
        &scope,
        &volume.mount,
        id(&source),
        &[
            record(old_file_id, removed_id, 102, CREATE, 0),
            record(new_id, id(&live), 103, CREATE, 0),
        ],
        |which, _| reader.path_hint(which),
        || Ok(()),
    )
    .unwrap();
    assert!(repair.parents.is_empty());
    assert_eq!(repair.files, BTreeMap::from([(new_file.clone(), FileHint { object: new_id, may_insert: true })]));
    assert_eq!(repair.inaccessible, 0);
    let end = capture(&volume, &journal(104)).unwrap();
    store::update_with_checkpoint(&scope, Job::Journal(repair), 0, shared, Some(end)).unwrap();
    let db = Snapshot::open(&scope.root.storage).unwrap();
    assert_eq!(db.search("newer-change", 10).unwrap()[0].path, new_file);
    assert_eq!(store::load_journal_checkpoint(&scope).unwrap().unwrap().next_usn, 104);
}

#[test]
fn offline_repair_commits_names_and_cursor_with_work_proportional_to_touched_parents() {
    let fixture = Fixture::new();
    let source = fixture.0.join("source");
    fs::create_dir(&source).unwrap();
    let left = source.join("left");
    let right = source.join("right");
    let old_move = left.join("old-location");
    fs::create_dir_all(old_move.join("nested")).unwrap();
    fs::create_dir(&right).unwrap();
    fs::write(old_move.join("nested").join("shared-deep.txt"), "moved").unwrap();
    let removed = left.join("offline-delete.txt");
    fs::write(&removed, "removed").unwrap();
    let old_name = left.join("offline-before.txt");
    fs::write(&old_name, "renamed").unwrap();
    let origin = left.join("original-link.txt");
    fs::write(&origin, "fixture").unwrap();
    for d in 0..48 {
        let folder = source.join(format!("untouched-{d:02}"));
        fs::create_dir(&folder).unwrap();
        for n in 0..64 {
            fs::write(folder.join(format!("same-input-{n:02}.txt")), "").unwrap();
        }
    }
    let storage = fixture.0.join("index");
    let scope = Scope::new(
        LiveRoot {
            root: source.clone(),
            storage: storage.clone(),
            exclude: vec![],
        },
        &HashSet::new(),
    )
    .unwrap();
    assert!(
        open(&scope).is_err(),
        "Production does not use a volume journal for a limited folder scope"
    );
    let shared = Arc::new(Shared {
        stop: AtomicBool::new(false),
        wake: Condvar::new(),
        state: Mutex::new(vec![Mailbox::new(&scope)]),
    });
    let volume = fm_platform_windows::ntfs::volume(&source).unwrap();
    let before = capture(&volume, &journal(100)).unwrap();
    store::update_with_checkpoint(&scope, Job::Full, 0, shared.clone(), Some(before.clone()))
        .unwrap();
    let original_count = {
        let db = Snapshot::open(&storage).unwrap();
        db.info().unwrap().entries
    };
    // Simulate a v6 snapshot created before the count was stored in its metadata.
    {
        let db = rusqlite::Connection::open(storage.join(super::super::DATABASE)).unwrap();
        let mut state = super::super::state(&db).unwrap();
        state.indexed_entries = None;
        super::super::write_state(&db, &state).unwrap();
    }
    let old_state = store::load_journal_checkpoint(&scope).unwrap().unwrap();
    assert_eq!(old_state.next_usn, 100);
    let ids = (
        id(&source),
        id(&left),
        id(&right),
        id(&old_move),
        id(&removed),
        id(&old_name),
        id(&origin),
    );
    fs::remove_file(removed).unwrap();
    let new_name = left.join("offline-after.txt");
    fs::rename(old_name, &new_name).unwrap();
    let moved = right.join("new-location");
    fs::rename(old_move, &moved).unwrap();
    let created = right.join("offline-create.txt");
    fs::write(&created, "created").unwrap();
    let alias = right.join("new-alias.txt");
    fs::hard_link(origin, &alias).unwrap();

    let started = Instant::now();
    let denied_parent = u64::MAX - 1;
    let mut repair = repair(
        &scope,
        &volume.mount,
        ids.0,
        &[
            record(denied_parent - 1, denied_parent, 110, NEW_NAME, 0),
            record(ids.4, ids.1, 111, DELETE, 0),
            record(ids.5, ids.1, 112, OLD_NAME, 0),
            record(ids.5, ids.1, 113, NEW_NAME, 0),
            record(ids.3, ids.1, 114, OLD_NAME, DIRECTORY),
            record(ids.3, ids.2, 115, NEW_NAME, DIRECTORY),
            record(id(&created), ids.2, 116, CREATE, 0),
            record(ids.6, ids.2, 117, HARD_LINK, 0),
        ],
        |which, _| {
            if which == denied_parent {
                Err(io::Error::from_raw_os_error(5))
            } else if which == ids.1 {
                Ok(left.clone())
            } else if which == ids.2 {
                Ok(right.clone())
            } else if which == ids.3 {
                Ok(moved.clone())
            } else {
                panic!("unexpected parent ID")
            }
        },
        || Ok(()),
    )
    .unwrap();
    assert_eq!(repair.inaccessible, 1);
    repair.report_progress = true;
    let after = capture(&volume, &journal(120)).unwrap();
    assert_eq!(repair.parents, BTreeSet::from([left, right.clone()]));
    let publication = store::publish(
        &scope,
        Job::Journal(repair),
        0,
        shared.clone(),
        Some(after.clone()),
        true,
    )
    .unwrap();
    assert_eq!(publication.observed_parents, [ids.1, ids.2]);
    let replay_elapsed = started.elapsed();
    let repaired_entries = shared.state.lock().unwrap()[0].status.entries;
    assert_eq!(shared.state.lock().unwrap()[0].status.skipped, 1);
    let restored = store::load_journal_checkpoint(&scope).unwrap().unwrap();
    assert_eq!(restored.next_usn, 120);
    assert_eq!(restored.journal_id, after.journal_id);
    assert_eq!(restored.volume, after.volume);
    let db = Snapshot::open(&storage).unwrap();
    assert_eq!(db.info().unwrap().entries, original_count + 1);
    assert_eq!(store::reusable(&scope).unwrap().unwrap().indexed_entries, Some(original_count + 1));
    let paths = |text| {
        db.search(text, 10)
            .unwrap()
            .into_iter()
            .map(|item| item.path)
            .collect::<Vec<_>>()
    };
    assert!(paths("offline-delete").is_empty());
    assert!(paths("offline-before").is_empty());
    assert_eq!(paths("offline-after"), [new_name]);
    assert_eq!(paths("offline-create"), [created]);
    assert_eq!(paths("new-alias"), [alias.clone()]);
    assert_eq!(
        paths("shared-deep"),
        [moved.join("nested").join("shared-deep.txt")]
    );
    drop(db);

    fs::remove_file(&alias).unwrap();
    let repair = Repair {
        parents: BTreeSet::from([right.clone()]),
        parent_ids: BTreeMap::from([(right, ids.1)]),
        ..Default::default()
    };
    let publication = store::publish(
        &scope, Job::Journal(repair), 0, shared.clone(), Some(after.clone()), true,
    ).unwrap();
    assert!(publication.observed_parents.is_empty(), "A different directory's listing cannot cover the journal identity");
    let db = Snapshot::open(&storage).unwrap();
    assert_eq!(db.info().unwrap().entries, original_count);
    assert!(db.search("new-alias", 10).unwrap().is_empty());
    drop(db);

    let started = Instant::now();
    store::update_with_checkpoint(&scope, Job::Full, 0, shared.clone(), Some(after)).unwrap();
    let full_elapsed = started.elapsed();
    let scanned_entries = shared.state.lock().unwrap()[0].status.entries;
    assert!(repaired_entries > 0 && repaired_entries < 25 && scanned_entries >= 3000);
    println!(
        "touched-parent replay: {repaired_entries} entries in {replay_elapsed:?}; full reconciliation: {scanned_entries} entries in {full_elapsed:?}"
    );
}
