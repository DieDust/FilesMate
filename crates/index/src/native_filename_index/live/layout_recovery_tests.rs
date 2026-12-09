use super::*;
use fm_platform_windows::ntfs::LayoutName;
use std::{
    os::windows::fs::MetadataExt,
    sync::{Condvar, Mutex, atomic::AtomicBool},
};

#[test]
fn matches_exact_names_even_when_their_catalog_hashes_collide() {
    let original = b"costarring.txt";
    let collision = b"liquid.txt";
    let mut catalog = Catalog {
        rows: vec![
            StoredName {
                parent: 1,
                id: 2,
                offset: 0,
                length: original.len() as u32,
                hash: name_hash(original),
                attributes: 0,
            },
            StoredName {
                parent: 1,
                id: 3,
                offset: original.len() as u32,
                length: collision.len() as u32,
                hash: name_hash(collision),
                attributes: DIRECTORY,
            },
        ],
        names: original.iter().chain(collision).copied().collect(),
    };
    assert_eq!(catalog.rows[0].hash, catalog.rows[1].hash);
    assert_eq!(catalog.observe(1, collision).unwrap().unwrap().id, 3);
    assert_eq!(catalog.observe(1, original).unwrap().unwrap().id, 2);
    assert!(catalog.observe(1, collision).is_err());
}

#[test]
#[ignore = "needs an active local NTFS journal"]
fn retains_the_old_snapshot_until_the_new_layout_and_real_journal_are_confirmed() {
    let fixture = super::super::super::tests::Fixture::new();
    let source = fixture.root("layout-recovery").root;
    let kept = source.join("kept-recovery-file.txt");
    let removed = source.join("gone-recovery-directory");
    let before = source.join("recovery-before-rename.txt");
    let after = source.join("recovery-after-rename.txt");
    let alias = source.join("recovery-hardlink-alias.txt");
    let concurrent = source.join("recovery-created-during-layout.txt");
    fs::write(&kept, "fixture").unwrap();
    fs::write(&before, "fixture").unwrap();
    fs::create_dir(&removed).unwrap();
    fs::write(removed.join("gone-recovery-child.txt"), "fixture").unwrap();

    let volume = fm_platform_windows::ntfs::volume(&source).unwrap();
    let branch = isolated_branch(&source, &volume);
    let scope = fixture_scope(&branch, &volume, source.join("fixture-index"));
    let root = scope.inspect_root().unwrap();
    let shared = Arc::new(Shared {
        stop: AtomicBool::new(false),
        state: Mutex::new(vec![Mailbox::new(&scope)]),
        wake: Condvar::new(),
    });
    let healthy = journal::initial_cursor(&scope).unwrap();
    let stale = Cursor {
        journal_id: healthy.journal_id ^ 1,
        ..healthy
    };
    store::update(&scope, Job::Full, 0, shared.clone()).unwrap();
    store::publish(
        &scope,
        Job::Journal(journal::Repair::default()),
        0,
        shared.clone(),
        Some(stale.clone()),
        true,
    )
    .unwrap();
    assert!(journal::verify_cursor(&scope, &stale).is_err());
    assert_eq!(
        store::load_journal_checkpoint(&scope).unwrap(),
        Some(stale.clone())
    );
    let mut old_reader = open_file(
        &scope.root.storage.join(DATABASE),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let pinned = old_reader.transaction().unwrap();
    let retained_id = node(&pinned, &kept).unwrap();
    let old_entries: u64 = packed::count_live_entries(&pinned).unwrap();
    assert!(node(&pinned, &before).is_some());
    assert!(node(&pinned, &after).is_none());
    let before_state = state(&pinned).unwrap();

    fs::rename(&before, &after).unwrap();
    fs::hard_link(&kept, &alias).unwrap();
    fs::remove_file(removed.join("gone-recovery-child.txt")).unwrap();
    fs::remove_dir(&removed).unwrap();
    let directories = branch
        .iter()
        .map(|path| layout_name(path))
        .collect::<Vec<_>>();
    let files = [&kept, &after, &alias].map(|path| layout_name(path));
    assert_eq!(files[0].file, files[2].file);
    let mut admitted = Vec::new();
    let skipped = layout_baseline::write_names(
        &scope,
        root,
        &shared,
        8 * 1024 * 1024,
        |_, name, _, _| {
            admitted.push(name.to_owned());
            Ok(admitted.len() as u64 + ROOT_ID)
        },
        |_| {},
        |dirs, visit| {
            for name in if dirs { &directories[..] } else { &files[..] } {
                visit(name.clone())?;
            }
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(
        admitted.len(),
        directories.len() + files.len(),
        "Fixture read skipped {skipped} directories. Admitted {admitted:?} from {directories:?}"
    );
    let mut db = writer_connection(&scope, root, &shared).unwrap().0;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    prepare_reconciliation(&tx).unwrap();

    let rejected = recover(
        &tx,
        &scope,
        root,
        &shared,
        &volume,
        None,
        Some(&mut |dirs, visit| {
            if dirs {
                for entry in &directories {
                    visit(entry.clone())?;
                }
            } else {
                visit(files[1].clone())?;
                return Err("fixture simulates an interrupted NTFS layout".into());
            }
            Ok(())
        }),
    )
    .unwrap();
    assert!(rejected.is_none());
    assert!(node(&tx, &after).is_none());
    assert!(node(&tx, &before).is_some());
    assert_eq!(saved_cursor(&state(&tx).unwrap()), Some(stale));

    let build = recover(
        &tx,
        &scope,
        root,
        &shared,
        &volume,
        None,
        Some(&mut |dirs, visit| {
            if dirs {
                for entry in &directories {
                    visit(entry.clone())?;
                }
            } else {
                for entry in &files {
                    visit(entry.clone())?;
                }
                assert!(node(&pinned, &before).is_some());
                assert!(node(&pinned, &after).is_none());
                // This name never appeared in the layout. The real USN replay
                // must include it before the confirmed new cursor is published.
                fs::write(&concurrent, "changed during scan")?;
            }
            Ok(())
        }),
    )
    .unwrap()
    .unwrap();
    assert!(build.changed);
    assert_eq!(node(&tx, &kept), Some(retained_id));
    assert!(node(&tx, &before).is_none());
    assert!(node(&tx, &removed).is_none());
    for path in [&after, &alias, &concurrent] {
        assert!(node(&tx, path).is_some(), "Missing {path:?}");
    }
    assert_eq!(build.entries, 0);
    let mut updated = before_state;
    updated.checkpoint = Some(Checkpoint {
        journal_id: build.cursor.journal_id,
        next_usn: build.cursor.next_usn,
    });
    updated.revision += 1;
    updated.indexed_entries = Some(old_entries);
    write_state(&tx, &updated).unwrap();
    journal::verify_cursor(&scope, &build.cursor).unwrap();
    tx.commit().unwrap();
    assert!(node(&pinned, &before).is_some());
    assert!(node(&pinned, &after).is_none());
    pinned.commit().unwrap();
    assert!(node(&old_reader, &before).is_none());
    assert!(node(&old_reader, &after).is_some());
    assert_eq!(
        store::load_journal_checkpoint(&scope).unwrap(),
        Some(build.cursor)
    );
    // A subsequent ordinary catch-up uses the recovered cursor; it must
    // pick up one new name without switching the source to full recovery.
    let next = source.join("recovery-next-increment.txt");
    fs::write(&next, "next").unwrap();
    let mut recovery = journal::Recovery::default();
    let at = Instant::now();
    loop {
        match recovery.run(
            &scope,
            0,
            &shared,
            journal::Reconcile::Required,
            true,
            false,
        ) {
            journal::Outcome::Complete(result) => {
                result.unwrap();
                break;
            }
            journal::Outcome::Pending if at.elapsed() < Duration::from_secs(20) => {}
            _ => panic!("The recovered journal did not continue"),
        }
    }
    assert_eq!(
        shared.state.lock().unwrap()[0].status.check,
        Some(LiveCheck::Incremental)
    );
    assert!(node(&old_reader, &next).is_some());
}

#[test]
#[ignore = "measures isolated ordinary-account recovery on NTFS"]
fn measured_warm_gap_recovery_uses_bounded_reads_and_preserves_existing_ids() {
    let fixture = super::super::super::tests::Fixture::new();
    let source = fixture.root("layout-comparison").root;
    let volume = fm_platform_windows::ntfs::volume(&source).unwrap();
    let branch = isolated_branch(&source, &volume);
    for directory in 0..64 {
        let dir = source.join(format!("unchanged-directory-{directory:02}"));
        fs::create_dir(&dir).unwrap();
        for file in 0..512 {
            fs::write(
                dir.join(format!(
                    "existing-filename-{directory:02}-{file:03}-reference.txt"
                )),
                [],
            )
            .unwrap();
        }
    }
    let last = source.join("unchanged-directory-63/existing-filename-63-511-reference.txt");
    let former = source.join("before-offline-change.txt");
    let renamed = source.join("after-offline-change.txt");
    fs::write(&former, b"test").unwrap();
    let cases = [
        ("previous-directory-check", Job::Full, "prior-index"),
        (
            "warm-gap-recovery",
            Job::RecoverJournalGap,
            "candidate-index",
        ),
    ]
    .map(|(label, job, directory)| {
        let scope = fixture_scope(&branch, &volume, source.join(directory));
        let shared = Arc::new(Shared {
            stop: AtomicBool::new(false),
            state: Mutex::new(vec![Mailbox::new(&scope)]),
            wake: Condvar::new(),
        });
        // Exclude both fixture databases so the same file tree is measured.
        assert!(scope.excluded(&source.join(directory)));
        store::update(&scope, Job::Full, 0, shared.clone()).unwrap();
        let current = journal::initial_cursor(&scope).unwrap();
        let stale = Cursor {
            journal_id: current.journal_id ^ 1,
            ..current
        };
        store::publish(
            &scope,
            Job::Journal(journal::Repair::default()),
            0,
            shared.clone(),
            Some(stale.clone()),
            true,
        )
        .unwrap();
        let db = open_file(
            &scope.root.storage.join(DATABASE),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        let retained = node(&db, &last).unwrap();
        (label, job, scope, shared, retained)
    });
    fs::rename(&former, &renamed).unwrap();
    for (label, job, scope, shared, retained) in cases {
        let candidate = matches!(job, Job::RecoverJournalGap);
        let _limits = io_budget::enter(shared.clone());
        let before = io_counters();
        let began = Instant::now();
        let start = journal::initial_cursor(&scope).unwrap();
        let result = store::publish(&scope, job, 0, shared.clone(), Some(start), true).unwrap();
        let elapsed = began.elapsed();
        let after = io_counters();
        let db = open_file(
            &scope.root.storage.join(DATABASE),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        assert_eq!(node(&db, &last), Some(retained));
        assert!(node(&db, &former).is_none());
        assert!(node(&db, &renamed).is_some());
        if candidate {
            assert_eq!(
                shared.state.lock().unwrap()[0].status.check,
                Some(LiveCheck::JournalGap)
            );
        }
        journal::verify_cursor(&scope, result.checkpoint.as_ref().unwrap()).unwrap();
        eprintln!(
            "{label}: {:.3}s logical_read_bytes={} logical_write_bytes={}",
            elapsed.as_secs_f64(),
            after[0] - before[0],
            after[1] - before[1]
        );
    }
}

fn isolated_branch<'a>(source: &'a Path, volume: &Volume) -> Vec<&'a Path> {
    let mut branch = source
        .ancestors()
        .take_while(|path| *path != volume.mount)
        .collect::<Vec<_>>();
    branch.reverse();
    branch
}

fn fixture_scope(branch: &[&Path], volume: &Volume, storage: PathBuf) -> Scope {
    let mut excluded: Vec<_> = branch
        .iter()
        .zip(std::iter::once(volume.mount.as_path()).chain(branch.iter().copied()))
        .flat_map(|(next, parent)| {
            fs::read_dir(parent)
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .filter(move |path| path != *next)
        })
        .collect();
    excluded
        .extend(["prior-index", "candidate-index"].map(|name| branch.last().unwrap().join(name)));
    let stores = HashSet::from([key(&storage)]);
    Scope::new(
        LiveRoot::local(volume.mount.clone(), storage, excluded),
        &stores,
    )
    .unwrap()
}

fn io_counters() -> [u64; 2] {
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut std::ffi::c_void;
        fn GetProcessIoCounters(process: *mut std::ffi::c_void, counters: *mut u64) -> i32;
    }
    let mut counts = [0u64; 6];
    assert_ne!(
        unsafe { GetProcessIoCounters(GetCurrentProcess(), counts.as_mut_ptr()) },
        0
    );
    [counts[3], counts[4]]
}

fn layout_name(path: &Path) -> LayoutName {
    LayoutName {
        file: fm_platform_windows::locate(path).unwrap().id.object,
        parent: fm_platform_windows::locate(path.parent().unwrap())
            .unwrap()
            .id
            .object,
        attributes: fs::symlink_metadata(path).unwrap().file_attributes(),
        name: path.file_name().unwrap().to_owned(),
    }
}

fn node(db: &Connection, path: &Path) -> Option<u64> {
    let wanted = filename_key(path.file_name().unwrap());
    let mut found = None;
    packed::for_each_live_node(db, || Ok(()), |id, _parent, raw, _attrs| {
        if found.is_none() && raw == wanted.as_ref() {
            found = Some(id);
        }
        Ok(())
    })
    .unwrap();
    found
}
