use super::*;
use std::{
    os::windows::process::CommandExt,
    process::{Command, Output},
    time::{SystemTime, UNIX_EPOCH},
};

pub(super) struct Fixture {
    path: PathBuf,
}

impl Fixture {
    pub(super) fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "fm-native-index-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&path).unwrap();
        Self { path }
    }

    pub(super) fn root(&self, name: &str) -> LiveRoot {
        let root = self.path.join(name);
        fs::create_dir(&root).unwrap();
        let storage = root.join("private-database");
        LiveRoot::local(root, storage, Vec::new())
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

pub(super) struct DeniedFixtureAccess(PathBuf);

impl DeniedFixtureAccess {
    pub(super) fn add(fixture: &Fixture, path: &Path, rights: &str) -> Self {
        assert!(path.starts_with(&fixture.path) && path != fixture.path);
        let access = format!("*S-1-1-0:({rights})");
        let result = Self::acl(path, &["/deny", &access]).unwrap();
        assert!(result.status.success(), "{result:?}");
        Self(path.to_owned())
    }

    fn acl(path: &Path, args: &[&str]) -> io::Result<Output> {
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        Command::new(system.join("System32").join("icacls.exe"))
            .arg(path)
            .args(args)
            .creation_flags(0x0800_0000)
            .output()
    }
}

impl Drop for DeniedFixtureAccess {
    fn drop(&mut self) {
        let _ = Self::acl(&self.0, &["/remove:d", "*S-1-1-0"]);
    }
}

fn wait_for(predicate: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(42);
    while Instant::now() < deadline {
        if predicate() {
            return;
        }
        thread::sleep(Duration::from_millis(25));
    }
    panic!("Timed out waiting for the native index to settle");
}

fn ready(index: &LiveIndex) -> bool {
    index
        .status()
        .iter()
        .all(|source| source.ready && !source.scanning && source.detail.is_none())
}

fn results(snapshot: &Snapshot, query: &str) -> Vec<PathBuf> {
    snapshot
        .search(query, 50)
        .unwrap()
        .into_iter()
        .map(|item| item.path)
        .collect()
}

#[test]
fn eject_pause_releases_the_native_index_watch_and_repairs_the_gap_on_resume() {
    use std::os::windows::fs::OpenOptionsExt;
    let fixture = Fixture::new();
    let source = fixture.root("eject-source");
    let peer = fixture.root("unrelated");
    fs::write(source.root.join("old-name.txt"), b"data").unwrap();
    let exclusive = |path: &Path| {
        fs::OpenOptions::new().access_mode(1).share_mode(0)
            .custom_flags(0x0200_0000).open(path)
    };
    let index = LiveIndex::start(vec![source.clone(), peer.clone()]).unwrap();
    wait_for(|| ready(&index) && index.status().iter().all(|status| status.watching));
    assert_eq!(exclusive(&source.root).unwrap_err().raw_os_error(), Some(32));

    // Ordinary file commands must not invalidate a live index watch.
    let pause = fm_contracts::file_reads().pause(std::slice::from_ref(&source.root), &fm_contracts::Cancel::default()).unwrap();
    assert_eq!(exclusive(&source.root).unwrap_err().raw_os_error(), Some(32));
    drop(pause);

    let pause = fm_contracts::volume_reads().pause(std::slice::from_ref(&source.root), &fm_contracts::Cancel::default()).unwrap();
    drop(exclusive(&source.root).expect("safe-eject admission must wait for the native handle to close"));
    fs::rename(source.root.join("old-name.txt"), source.root.join("after-pause.txt")).unwrap();
    thread::sleep(WATCH_INTERVAL * 3);
    assert!(!index.status().iter().find(|status| status.root == source.root).unwrap().watching);
    assert_eq!(exclusive(&peer.root).unwrap_err().raw_os_error(), Some(32));
    drop(pause);

    wait_for(|| index.status().iter().find(|status| status.root == source.root).unwrap().watching);
    wait_for(|| Snapshot::open(&source.storage).is_ok_and(|snapshot| {
        results(&snapshot, "after-pause") == [source.root.join("after-pause.txt")]
            && results(&snapshot, "old-name").is_empty()
    }));
}

#[test]
fn filename_watch_ignores_content_and_times_and_reports_names_and_attributes() {
    use std::io::Write;

    let fixture = Fixture::new();
    let root = fixture.root("filename-watch");
    let content = root.root.join("content.txt");
    let attributes = root.root.join("attributes.txt");
    fs::write(&content, b"existing file").unwrap();
    fs::write(&attributes, b"existing file").unwrap();
    let mut watcher = watch::Watch::open(&root.root).unwrap();

    let mut file = fs::OpenOptions::new().append(true).open(&content).unwrap();
    file.write_all(b" appended").unwrap();
    file.set_times(fs::FileTimes::new().set_modified(SystemTime::now() - Duration::from_secs(3600)))
        .unwrap();
    drop(file);
    let original = fs::metadata(&attributes).unwrap().permissions();
    let mut readonly = original.clone();
    readonly.set_readonly(true);
    fs::set_permissions(&attributes, readonly).unwrap();
    fs::write(root.root.join("new-name.txt"), b"new file").unwrap();

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut saw_name = false;
    let mut saw_attribute = false;
    let mut saw_content = false;
    while !(saw_name && saw_attribute) && Instant::now() < deadline {
        match watcher.poll().unwrap() {
            watch::Poll::Changes(changes) => {
                for change in changes {
                    saw_name |= change.path == Path::new("new-name.txt") && change.present == Some(true);
                    saw_attribute |= change.path == Path::new("attributes.txt") && change.metadata;
                    saw_content |= change.path == Path::new("content.txt");
                }
            }
            watch::Poll::Pending => {
                watch::wait_for_change(std::iter::once(&watcher), Duration::from_millis(50));
            }
            watch::Poll::Rescan => panic!("A few changes should not overflow the directory watch"),
        }
    }
    fs::set_permissions(&attributes, original).unwrap();
    assert!(saw_name && saw_attribute);
    assert!(!saw_content);
}

pub(super) fn legacy_cache(root: &LiveRoot, directory: FileId, version: i32) {
    let mut db = create(&root.storage).unwrap();
    db.execute_batch("CREATE TABLE live_format (id INTEGER PRIMARY KEY);")
        .unwrap();
    let tx = db.transaction().unwrap();
    NodeWriter::new(&tx)
        .unwrap()
        .insert(&Node {
            id: 2,
            parent: 1,
            name: "outdated-旧缓存.txt".into(),
            attributes: 0,
        })
        .unwrap();
    finish_postings(&tx).unwrap();
    if version != FORMAT_VERSION {
        tx.execute_batch(
            "
            CREATE TABLE gram_blocks (
                gram INTEGER NOT NULL, bucket INTEGER NOT NULL, ids BLOB NOT NULL,
                PRIMARY KEY (gram, bucket)
            ) WITHOUT ROWID, STRICT;
            INSERT INTO gram_blocks SELECT gram, 0, x'03' FROM postings WHERE node = 2;
            DROP TABLE postings;
        ",
        )
        .unwrap();
        tx.pragma_update(None, "user_version", version).unwrap();
    }
    if matches!(
        version,
        TRIGRAM_LIVE_FORMAT_VERSION
            | PREVIOUS_LIVE_FORMAT_VERSION
            | COMPACT_V6_LIVE_FORMAT_VERSION
    ) {
        tx.execute_batch("DELETE FROM gram_blocks; DELETE FROM gram_counts;")
            .unwrap();
        let name = "outdated-旧缓存.txt";
        tx.execute(
            "UPDATE nodes SET name=?1, folded=?2 WHERE id=2",
            params![name.as_bytes(), fold(name)],
        )
        .unwrap();
        let width = if version == TRIGRAM_LIVE_FORMAT_VERSION {
            3
        } else {
            LIVE_GRAM_BYTES
        };
        for gram in packed_windows(name, 2, width) {
            tx.execute("INSERT INTO gram_blocks VALUES (?1, 0, x'03')", [gram])
                .unwrap();
            tx.execute("INSERT INTO gram_counts VALUES (?1, 1)", [gram])
                .unwrap();
        }
        tx.execute_batch("CREATE UNIQUE INDEX live_children ON nodes (parent,name);")
            .unwrap();
    }
    write_state(
        &tx,
        &State {
            root: root.root.clone(),
            root_id: 1,
            source: Source::Live {
                directory,
                excluded: Vec::new(),
                journal_volume: None,
                network: root.refresh_policy.is_network(),
                last_synced_unix_ms: None,
                pending_rescan_dirs: Vec::new(),
            },
            checkpoint: None,
            revision: 8,
            indexed_entries: None,
        },
    )
    .unwrap();
    tx.commit().unwrap();
}

#[test]
fn obsolete_live_cache_is_replaced_from_disk_in_the_same_storage() {
    for version in [
        FORMAT_VERSION,
        BLOCK_LIVE_FORMAT_VERSION,
        TRIGRAM_LIVE_FORMAT_VERSION,
        PREVIOUS_LIVE_FORMAT_VERSION,
        COMPACT_V6_LIVE_FORMAT_VERSION,
    ] {
        let fixture = Fixture::new();
        let root = fixture.root("upgrade-source");
        let current = root.root.join("AB-项目报告📁.txt");
        fs::write(&current, "fixture file").unwrap();
        legacy_cache(
            &root,
            fm_platform_windows::inspect(&root.root).unwrap().file.id,
            version,
        );
        let previous = Snapshot::open(&root.storage).unwrap();
        assert_eq!(previous.revision().unwrap(), 8);
        assert_eq!(results(&previous, "旧缓存").len(), 1);
        drop(previous);

        let index = LiveIndex::start(vec![root.clone()]).unwrap();
        wait_for(|| ready(&index));
        let compact = Snapshot::open(&root.storage).unwrap();
        assert!(compact.1 == PostingLayout::Packed);
        assert_eq!(
            compact
                .0
                .pragma_query_value(None, "user_version", |row| row.get::<_, i32>(0))
                .unwrap(),
            LIVE_FORMAT_VERSION,
        );
        assert_eq!(compact.revision().unwrap(), 1);
        assert!(results(&compact, "旧缓存").is_empty());
        for query in ["ab", "项目", "报", "📁"] {
            assert_eq!(results(&compact, query), [current.clone()]);
        }
        assert_eq!(fs::read_to_string(current).unwrap(), "fixture file");
    }
}

#[test]
fn old_packed_cache_is_rebuilt_from_disk_and_releases_unused_pages() {
    for network in [false, true] {
        let fixture = Fixture::new();
        let mut root = fixture.root("source");
        if network {
            root.refresh_policy = RefreshPolicy::NetworkManual;
            root.storage = fixture.path.join("network-cache");
        }
        fs::create_dir(&root.storage).unwrap();
        let path = root.storage.join(DATABASE);
        let directory = if network {
            deterministic_network_root_id(&root.root)
        } else {
            fm_platform_windows::inspect(&root.root).unwrap().file.id
        };

        let mut db = open_file(&path, OpenFlags::default()).unwrap();
        db.pragma_update(None, "application_id", APPLICATION_ID).unwrap();
        db.pragma_update(None, "user_version", PACKED_V7_LIVE_FORMAT_VERSION).unwrap();
        db.execute_batch(include_str!("schema_v7.sql")).unwrap();
        let tx = db.transaction().unwrap();
        let mut packed = packed::PackedBuilder::new(&tx);
        packed.add(1, b"old-only.txt", 0).unwrap();
        let entries = packed.finish(|| Ok(())).unwrap();
        write_state(&tx, &State {
            root: root.root.clone(),
            root_id: 1,
            source: Source::Live {
                directory,
                excluded: Vec::new(),
                journal_volume: None,
                network,
                last_synced_unix_ms: Some(now_unix_ms()),
                pending_rescan_dirs: Vec::new(),
            },
            checkpoint: None,
            revision: 8,
            indexed_entries: Some(entries),
        }).unwrap();
        tx.execute_batch("CREATE TABLE former_pages (data BLOB);
            INSERT INTO former_pages VALUES (zeroblob(4194304)); DROP TABLE former_pages;")
            .unwrap();
        tx.commit().unwrap();
        drop(db);

        let old_id = fm_platform_windows::inspect(&path).unwrap().file.id;
        let old_bytes = path.metadata().unwrap().len();
        assert!(old_bytes >= 4 * 1024 * 1024);
        assert_eq!(results(&Snapshot::open(&root.storage).unwrap(), "old-only").len(), 1);
        let new_file = root.root.join("new-only.py");
        fs::write(&new_file, "fixture content").unwrap();

        let offline_path = fixture.path.join("offline-source");
        if network {
            fs::rename(&root.root, &offline_path).unwrap();
        }
        let mut index = LiveIndex::start(vec![root.clone()]).unwrap();
        if network {
            wait_for(|| index.status()[0].offline);
            assert_eq!(path.metadata().unwrap().len(), old_bytes);
            fs::rename(&offline_path, &root.root).unwrap();
            index.retry(&root.root).unwrap();
        }
        wait_for(|| ready(&index));
        index.shutdown().unwrap();

        let compact = Snapshot::open(&root.storage).unwrap();
        let version: i32 = compact.0.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        let integrity: String = compact.0.query_row("PRAGMA quick_check", [], |r| r.get(0)).unwrap();
        assert_eq!(version, LIVE_FORMAT_VERSION);
        assert_eq!(integrity, "ok");
        assert_ne!(fm_platform_windows::inspect(&path).unwrap().file.id, old_id);
        assert!(path.metadata().unwrap().len() < old_bytes / 8);
        assert!(results(&compact, "old-only").is_empty());
        assert_eq!(results(&compact, ".py"), [new_file.clone()]);
        assert_eq!(fs::read_to_string(new_file).unwrap(), "fixture content");
    }
}

#[test]
fn obsolete_cache_retirement_respects_read_locks_and_the_recorded_directory() {
    let fixture = Fixture::new();
    let owner = fixture.root("legacy-owner");
    let other = fixture.root("other-source");
    let directory = fm_platform_windows::inspect(&owner.root).unwrap().file.id;
    legacy_cache(&owner, directory, PREVIOUS_LIVE_FORMAT_VERSION);

    let aliased_scope = Scope::new(
        LiveRoot::local(other.root, owner.storage.clone(), Vec::new()),
        &HashSet::new(),
    )
    .unwrap();
    assert!(
        legacy::retire_if_needed(&aliased_scope, aliased_scope.inspect_root().unwrap()).is_err()
    );

    let scope = Scope::new(owner.clone(), &HashSet::new()).unwrap();
    let reader = Snapshot::open(&owner.storage).unwrap();
    let view = reader.0.unchecked_transaction().unwrap();
    assert_eq!(state(&view).unwrap().revision, 8);
    assert!(legacy::retire_if_needed(&scope, directory).is_err());
    assert_eq!(state(&view).unwrap().revision, 8);
    view.commit().unwrap();
    drop(reader);
    legacy::retire_if_needed(&scope, directory).unwrap();
    assert!(!owner.storage.join(DATABASE).exists());
}

#[test]
fn compact_names_keep_original_spelling_and_update_unicode_search() {
    let fixture = Fixture::new();
    let root = fixture.root("unicode-source");
    let folder = root.root.join("Ärger-資料");
    fs::create_dir(&folder).unwrap();
    let before = folder.join("DOC-ÉCOLE.txt");
    let after = folder.join("Résumé-会議.txt");
    fs::write(&before, "").unwrap();
    let index = LiveIndex::start(vec![root.clone()]).unwrap();
    wait_for(|| ready(&index));
    let compact = Snapshot::open(&root.storage).unwrap();
    assert_eq!(results(&compact, "ärger"), [folder]);
    assert_eq!(results(&compact, "doc-école"), [before.clone()]);

    fs::rename(&before, &after).unwrap();
    wait_for(|| {
        results(&compact, "doc-école").is_empty() && results(&compact, "résumé") == [after.clone()]
    });
    assert_eq!(results(&compact, "会"), [after]);
}

#[test]
fn colliding_filenames_and_hard_links_keep_independent_paths() {
    let fixture = Fixture::new();
    let root = fixture.root("colliding-names");
    // These distinct names have the same 32-bit FNV-1a projection.
    let first = root.root.join("costarring.txt");
    let other = root.root.join("liquid.txt");
    fs::write(&first, "fixture").unwrap();
    fs::hard_link(&first, &other).unwrap();
    let index = LiveIndex::start(vec![root.clone()]).unwrap();
    wait_for(|| ready(&index));
    let snapshot = Snapshot::open(&root.storage).unwrap();
    assert_eq!(results(&snapshot, "costarring"), [first.clone()]);
    assert_eq!(results(&snapshot, "liquid"), [other.clone()]);
    assert_eq!(
        packed::name_hash(b"costarring.txt"),
        packed::name_hash(b"liquid.txt")
    );
    fs::remove_file(first).unwrap();
    wait_for(|| results(&snapshot, "costarring").is_empty());
    assert_eq!(results(&snapshot, "liquid"), [other.clone()]);
    assert_eq!(fs::read_to_string(other).unwrap(), "fixture");
}

#[test]
fn compact_names_preserve_a_non_utf8_windows_name_across_rename() {
    let fixture = Fixture::new();
    let root = fixture.root("raw-name");
    let name = |surrogate| {
        let mut units: Vec<_> = "raw-".encode_utf16().collect();
        units.push(surrogate);
        units.extend(".txt".encode_utf16());
        assert!(String::from_utf16(&units).is_err());
        root.root.join(OsString::from_wide(&units))
    };
    let first = name(0xd800);
    let next = name(0xd801);
    fs::write(&first, "surrogate fixture").unwrap();
    let index = LiveIndex::start(vec![root.clone()]).unwrap();
    wait_for(|| ready(&index));
    let snapshot = Snapshot::open(&root.storage).unwrap();
    assert_eq!(results(&snapshot, "raw-\u{fffd}"), [first.clone()]);
    fs::rename(&first, &next).unwrap();
    wait_for(|| results(&snapshot, "raw-\u{fffd}") == [next.clone()]);
    assert_eq!(fs::read_to_string(next).unwrap(), "surrogate fixture");
}

#[test]
fn small_live_deltas_are_searchable_after_reopen_without_an_inline_checkpoint() {
    let fixture = Fixture::new();
    let root = fixture.root("lazy-checkpoint");
    let original = root.root.join("original.txt");
    fs::write(&original, "").unwrap();
    let scope = Scope::new(root.clone(), &HashSet::from([key(&root.storage)])).unwrap();
    let shared = Arc::new(Shared {
        stop: AtomicBool::new(false),
        wake: Condvar::new(),
        state: Mutex::new(vec![Mailbox::new(&scope)]),
    });
    store::update(&scope, Job::Full, 0, shared.clone()).unwrap();
    let base = fs::read(root.storage.join(DATABASE)).unwrap();
    let recent = root.root.join("recent-delta.txt");
    fs::write(&recent, "").unwrap();
    let repair = journal::Repair {
        parents: BTreeSet::from([root.root.clone()]),
        ..Default::default()
    };
    store::update(&scope, Job::Journal(repair), 0, shared.clone()).unwrap();
    let pages = store::take_wal_pages();
    assert!(pages > 0);
    assert_eq!(base, fs::read(root.storage.join(DATABASE)).unwrap());

    let now = Instant::now();
    {
        let mut state = shared.state.lock().unwrap();
        let mail = &mut state[0];
        mail.status.ready = true;
        mail.rescan = false;
        mail.wal.record(pages, now);
        assert!(!mail.merge_due(now + Duration::from_secs(3600)));
        assert!(!mail.wal.due(now));
    }
    for _ in 0..2 {
        let reopened = Snapshot::open(&root.storage).unwrap();
        assert_eq!(results(&reopened, "recent-delta"), [recent.clone()]);
        drop(reopened);
        assert_eq!(base, fs::read(root.storage.join(DATABASE)).unwrap());
    }
    assert!(store::checkpoint_wal(&scope, &shared).unwrap());
    assert!(base != fs::read(root.storage.join(DATABASE)).unwrap());
    let reopened = Snapshot::open(&root.storage).unwrap();
    assert_eq!(results(&reopened, "recent-delta"), [recent]);
}

#[test]
fn journal_cursor_commits_with_repair_and_cursor_only_advances_keep_revision() {
    use crate::ntfs_backend::Cursor;
    let fixture = Fixture::new();
    let root = fixture.root("journal-snapshot");
    let file = root.root.join("before-checkpoint.txt");
    fs::write(&file, "").unwrap();
    let scope = Scope::new(root.clone(), &HashSet::from([key(&root.storage)])).unwrap();
    let shared = Arc::new(Shared {
        stop: AtomicBool::new(false),
        wake: Condvar::new(),
        state: Mutex::new(vec![Mailbox::new(&scope)]),
    });
    let volume = Volume {
        mount: root.root.clone(),
        guid: "isolated-test-volume".into(),
        serial: scope.inspect_root().unwrap().volume,
        filesystem: "NTFS".into(),
    };
    let checkpoint = |next_usn| {
        Some(Cursor {
            volume: volume.clone(),
            journal_id: 21,
            next_usn,
        })
    };
    let saved_position = || {
        store::load_journal_checkpoint(&scope)
            .unwrap()
            .map(|c| c.next_usn)
    };
    assert_eq!(saved_position(), None);
    store::update_with_checkpoint(&scope, Job::Full, 0, shared.clone(), checkpoint(100)).unwrap();
    assert_eq!(saved_position(), Some(100));

    let snapshot = Snapshot::open(&root.storage).unwrap();
    let renamed = root.root.join("after-checkpoint.txt");
    fs::rename(&file, &renamed).unwrap();
    let repair = |parents: BTreeSet<PathBuf>| {
        let report_progress = !parents.is_empty();
        Job::Journal(journal::Repair {
            parents,
            report_progress,
            ..Default::default()
        })
    };
    store::update_with_checkpoint(
        &scope,
        repair(BTreeSet::from([root.root.clone()])),
        0,
        shared.clone(),
        checkpoint(200),
    )
    .unwrap();
    assert_eq!(saved_position(), Some(200));
    assert!(results(&snapshot, "before-checkpoint").is_empty());
    assert_eq!(results(&snapshot, "after-checkpoint"), [renamed]);
    let revision = snapshot.revision().unwrap();

    store::update(&scope, Job::Changes(Arc::new(Batch::Paths(BTreeMap::new()))), 0, shared.clone()).unwrap();
    assert_eq!(saved_position(), Some(200));
    for (requested, expected) in [(300, 300), (250, 300)] {
        store::update_with_checkpoint(
            &scope,
            repair(BTreeSet::new()),
            0,
            shared.clone(),
            checkpoint(requested),
        )
        .unwrap();
        assert_eq!(saved_position(), Some(expected));
        assert_eq!(snapshot.revision().unwrap(), revision);
    }
    store::update_with_checkpoint(
        &scope,
        Job::Journal(journal::Repair {
            parents: BTreeSet::new(),
            moved: BTreeSet::new(),
            report_progress: true,
            ..Default::default()
        }),
        0,
        shared.clone(),
        checkpoint(300),
    )
    .unwrap();
    assert_eq!(snapshot.revision().unwrap(), revision);
    assert_eq!(shared.state.lock().unwrap()[0].status.entries, 0);
    shared.stop.store(true, Ordering::Release);
    assert!(
        store::update_with_checkpoint(
            &scope,
            repair(BTreeSet::new()),
            0,
            shared.clone(),
            checkpoint(400),
        )
        .is_err()
    );
    assert_eq!(saved_position(), Some(300));
    shared.stop.store(false, Ordering::Release);
    store::update(&scope, Job::Full, 0, shared).unwrap();
    assert_eq!(saved_position(), None);
}

#[test]
fn recent_names_survive_reopen_and_merge_without_rewriting_packed_postings_on_each_change() {
    let fixture = Fixture::new();
    let root = fixture.root("deferred-postings");
    let old = root.root.join("original-qax.txt");
    let new = root.root.join("鲜见-novelzv.txt");
    let transient = root.root.join("scratch-ephemeral.txt");
    fs::write(&old, "").unwrap();
    let scope = Scope::new(root.clone(), &HashSet::from([key(&root.storage)])).unwrap();
    let shared = Arc::new(Shared {
        stop: AtomicBool::new(false),
        wake: Condvar::new(),
        state: Mutex::new(vec![Mailbox::new(&scope)]),
    });
    store::update(&scope, Job::Full, 0, shared.clone()).unwrap();
    let original = Snapshot::open(&root.storage).unwrap();
    let packed_blocks = |snapshot: &Snapshot| -> i64 {
        snapshot.0.query_row("SELECT count(*) FROM node_blocks", [], |row| row.get(0)).unwrap()
    };
    let before = packed_blocks(&original);
    assert_eq!(packed::delta_count(&original.0).unwrap(), 0);
    let change = |path: &Path| {
        let changes = BTreeMap::from([(path.to_owned(), Change { structural: true, ..Default::default() })]);
        store::update(&scope, Job::Changes(Arc::new(Batch::Paths(changes))), 0, shared.clone()).unwrap();
    };

    fs::remove_file(&old).unwrap();
    change(&old);
    fs::write(&new, "").unwrap();
    change(&new);
    fs::write(&transient, "").unwrap();
    change(&transient);
    fs::remove_file(&transient).unwrap();
    change(&transient);
    assert_eq!(packed_blocks(&original), before);
    assert_eq!(packed::delta_count(&original.0).unwrap(), 2);
    drop(original);

    let snapshot = Snapshot::open(&root.storage).unwrap();
    assert!(results(&snapshot, "original-qax").is_empty());
    assert_eq!(results(&snapshot, "鲜见"), [new.clone()]);
    assert_eq!(results(&snapshot, "novelzv"), [new.clone()]);
    assert!(results(&snapshot, "scratch-ephemeral").is_empty());
    let revision = snapshot.revision().unwrap();
    assert_eq!(store::merge_postings(&scope, &shared).unwrap(), 0);
    assert_eq!(packed::delta_count(&snapshot.0).unwrap(), 0);
    assert_eq!(snapshot.revision().unwrap(), revision);
    assert_eq!(results(&snapshot, "鲜见"), [new]);
    assert!(results(&snapshot, "original-qax").is_empty());
}

#[test]
fn compact_live_store_opens_at_a_long_selected_location() {
    let fixture = Fixture::new();
    let mut root = fixture.root("long-path-source");
    let file = root.root.join("long-index-location.txt");
    fs::write(&file, "").unwrap();
    let mut storage = fixture.path.clone();
    for _ in 0..8 {
        storage.push("selected-index-location-with-long-name");
    }
    assert!(storage.as_os_str().encode_wide().count() > 260);
    root.storage = storage;
    let index = LiveIndex::start(vec![root.clone()]).unwrap();
    wait_for(|| ready(&index) || index.status()[0].phase == LivePhase::Retrying);
    assert!(ready(&index), "{:?}", index.status());
    let compact = Snapshot::open(&root.storage).unwrap();
    assert_eq!(results(&compact, "long-index-location"), [file]);
}

#[test]
fn only_whole_local_drives_start_with_a_streaming_build() {
    let storage = PathBuf::from(r"C:\index-fixture");
    let scope = |root| Scope::new(root, &HashSet::new()).unwrap();
    for root in [r"D:\", r"\\?\D:\"] {
        assert!(scope(LiveRoot::local(root.into(), storage.clone(), Vec::new())).is_whole_drive());
    }
    assert!(!scope(LiveRoot::local(r"D:\project".into(), storage.clone(), Vec::new())).is_whole_drive());
    assert!(!scope(LiveRoot::network(
        r"Z:\".into(), storage, Vec::new(), RefreshPolicy::NetworkManual,
    )).is_whole_drive());
}

#[test]
fn a_ready_peers_check_does_not_defer_a_first_build_on_the_shared_writer() {
    let fixture = Fixture::new();
    let indexed = fixture.root("already-indexed");
    let new_drive = fixture.root("first-build");
    fs::write(indexed.root.join("existing.txt"), "").unwrap();
    let mut initial = LiveIndex::start(vec![indexed.clone()]).unwrap();
    wait_for(|| ready(&initial));
    initial.shutdown().unwrap();

    let added = indexed.root.join("changed-while-building.txt");
    let first = new_drive.root.join("first-catalog-entry.txt");
    fs::write(&added, "").unwrap();
    fs::write(&first, "").unwrap();
    let roots = [indexed.clone(), new_drive.clone()];
    let stores = roots.iter().map(|root| key(&root.storage)).collect();
    let scopes: Vec<_> = roots.into_iter().map(|root| Scope::new(root, &stores).unwrap()).collect();
    assert_eq!(writer_groups(&scopes), [vec![0, 1]]);

    // Begin with the unindexed root at the head of the write queue while its
    // peer already has a snapshot and a pending refresh.
    let mut mailboxes: Vec<_> = scopes.iter().map(Mailbox::new).collect();
    for mailbox in &mut mailboxes {
        mailbox.watching = Some(true);
        mailbox.status.watching = true;
    }
    mailboxes[0].status.ready = true;
    let shared = Arc::new(Shared {
        stop: AtomicBool::new(false),
        state: Mutex::new(mailboxes),
        wake: Condvar::new(),
    });
    let writer = {
        let shared = shared.clone();
        thread::spawn(move || scan_roots(&scopes, &[1, 0], &shared))
    };
    let runtime = LiveIndex { shared, threads: vec![writer] };

    wait_for(|| runtime.status()[0].phase != LivePhase::Queued);
    let status = runtime.status();
    assert!(status[1].ready, "peer refresh began before the first catalog was committed: {status:?}");
    assert_eq!(status[1].build_method, Some(LiveBuildMethod::Directories));
    assert_eq!(results(&Snapshot::open(&new_drive.storage).unwrap(), "first-catalog"), [first]);
    wait_for(|| ready(&runtime));
    assert_eq!(results(&Snapshot::open(&indexed.storage).unwrap(), "changed-while-building"), [added]);
}

#[test]
fn two_roots_follow_changes_and_resume_with_open_readers() {
    let fixture = Fixture::new();
    let mut first = fixture.root("first");
    let second = fixture.root("second");
    let excluded = first.root.join("private-fixture");
    fs::create_dir(&excluded).unwrap();
    first.exclude.push(excluded.clone());
    fs::write(excluded.join("not-searchable.txt"), "").unwrap();
    fs::create_dir(first.root.join("tree")).unwrap();
    fs::write(first.root.join("tree/初始.txt"), "").unwrap();
    fs::write(second.root.join("beta.txt"), "").unwrap();
    let mut rt = LiveIndex::start(vec![first.clone(), second.clone()]).unwrap();
    wait_for(|| ready(&rt));
    assert!(
        rt.status()
            .iter()
            .all(|source| source.phase == LivePhase::Ready
                && source.watching
                && source.entries > 0)
    );
    let a = Snapshot::open(&first.storage).unwrap();
    let b = Snapshot::open(&second.storage).unwrap();
    assert!(a.source_identity().unwrap().is_some());
    assert_eq!(
        results(&a, "初始"),
        [first.root.join("tree").join("初始.txt")]
    );
    assert_eq!(results(&b, "beta"), [second.root.join("beta.txt")]);
    assert!(results(&a, "not-searchable").is_empty());
    assert!(results(&a, "private-database").is_empty());

    let old_revision = a.revision().unwrap();
    fs::write(first.root.join("fresh.txt"), "").unwrap();
    fs::rename(first.root.join("tree"), first.root.join("moved")).unwrap();
    fs::rename(second.root.join("beta.txt"), second.root.join("BETA.txt")).unwrap();
    wait_for(|| {
        a.revision().unwrap() > old_revision
            && results(&a, "fresh") == [first.root.join("fresh.txt")]
            && results(&a, "初始") == [first.root.join("moved").join("初始.txt")]
            && results(&b, "beta")
                .first()
                .is_some_and(|path| path.file_name().unwrap() == "BETA.txt")
    });
    fs::remove_dir_all(first.root.join("moved")).unwrap();
    fs::write(excluded.join("not-searchable-again.txt"), "").unwrap();
    wait_for(|| results(&a, "初始").is_empty());
    assert!(results(&a, "not-searchable-again").is_empty());
    let revision = b.revision().unwrap();
    let changes = rt.changes_for(&second.storage).unwrap();
    let before = changes.revision();
    let beta = second.root.join("BETA.txt");
    let permissions = fs::metadata(&beta).unwrap().permissions();
    let mut read_only = permissions.clone();
    read_only.set_readonly(true);
    fs::set_permissions(&beta, read_only).unwrap();
    wait_for(|| changes.revision() > before && b.revision().unwrap() > revision);
    fs::set_permissions(&beta, permissions).unwrap();
    assert_eq!(results(&b, "beta"), [beta]);

    rt.shutdown().unwrap();
    fs::remove_file(first.root.join("fresh.txt")).unwrap();
    fs::write(first.root.join("offline.txt"), "").unwrap();
    assert_eq!(results(&a, "fresh"), [first.root.join("fresh.txt")]);
    let rt = LiveIndex::start(vec![first.clone(), second]).unwrap();
    wait_for(|| ready(&rt) && results(&a, "offline") == [first.root.join("offline.txt")]);
    assert!(results(&a, "fresh").is_empty());
    let saved_revision = a.revision().unwrap();
    rt.rebuild(&first.root).unwrap();
    wait_for(|| ready(&rt));
    assert_eq!(a.revision().unwrap(), saved_revision);
    thread::sleep(Duration::from_millis(400));
    assert_eq!(
        saved_revision,
        a.revision().unwrap(),
        "self-generated WAL changes must not cause scanning"
    );
}

#[test]
fn requesting_ntfs_indexing_interrupts_only_the_selected_scan() {
    let fixture = Fixture::new();
    let first = Scope::new(fixture.root("first-volume"), &HashSet::new()).unwrap();
    let second = Scope::new(fixture.root("second-volume"), &HashSet::new()).unwrap();
    let mut mailboxes = vec![Mailbox::new(&first), Mailbox::new(&second)];
    let selected_scan = fm_contracts::Cancel::default();
    let other_scan = fm_contracts::Cancel::default();
    mailboxes[0].active_scan = Some(selected_scan.clone());
    mailboxes[1].active_scan = Some(other_scan.clone());
    mailboxes[0].status.ntfs_volume = true;
    mailboxes[1].status.ntfs_volume = true;
    let index = LiveIndex {
        shared: Arc::new(Shared {
            stop: AtomicBool::new(false), state: Mutex::new(mailboxes), wake: Condvar::new(),
        }),
        threads: Vec::new(),
    };

    index.rebuild_ntfs(&first.root.root, 10).unwrap();
    assert!(selected_scan.is_cancelled());
    assert!(!other_scan.is_cancelled());
    assert!(index.rebuild_ntfs(&first.root.root, 11).is_err());
    let state = index.shared.state.lock().unwrap();
    assert_eq!(state[0].ntfs_owner, Some(10));
    assert!(state[0].status.ntfs_requested && state[0].force_full);
    assert!(state[1].ntfs_owner.is_none() && !state[1].force_full);
}

#[test]
fn warm_store_handles_offline_replacement_of_files_and_directories() {
    let fixture = Fixture::new();
    let root = fixture.root("source");
    let folder = root.root.join("changing-folder");
    let file = root.root.join("changing-file");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("no-longer-present.txt"), "").unwrap();
    fs::write(&file, "").unwrap();
    let mut rt = LiveIndex::start(vec![root.clone()]).unwrap();
    wait_for(|| ready(&rt));
    rt.shutdown().unwrap();

    let snapshot = Snapshot::open(&root.storage).unwrap();
    let revision = snapshot.revision().unwrap();
    assert!(snapshot.search("changing-folder", 5).unwrap()[0].is_dir);

    fs::remove_file(folder.join("no-longer-present.txt")).unwrap();
    fs::remove_dir(&folder).unwrap();
    fs::write(&folder, "").unwrap();
    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    let added = file.join("现有索引中的新文件.txt");
    fs::write(&added, "").unwrap();

    let rt = LiveIndex::start(vec![root]).unwrap();
    wait_for(|| ready(&rt));
    assert!(snapshot.revision().unwrap() > revision);
    assert!(!snapshot.search("changing-folder", 5).unwrap()[0].is_dir);
    assert!(snapshot.search("changing-file", 5).unwrap()[0].is_dir);
    assert_eq!(results(&snapshot, "索引中的"), [added]);
    assert!(results(&snapshot, "no-longer-present").is_empty());
}

#[test]
fn recovery_retries_back_off_without_changing_the_watcher_retry() {
    let mut schedule = ReconcileSchedule::new();
    let elapsed = Duration::from_secs(20);
    schedule.complete(Coverage::GapDuringScan, elapsed);
    assert_eq!(schedule.backoff, Some(RESCAN_DELAY));
    schedule.complete(Coverage::GapDuringScan, elapsed);
    assert_eq!(schedule.backoff, Some(DEGRADED_RESCAN_MIN));
    schedule.complete(Coverage::GapDuringScan, Duration::from_secs(180));
    assert_eq!(schedule.backoff, Some(Duration::from_secs(180)));
    schedule.complete(Coverage::NoWatcher, Duration::from_secs(1200));
    assert_eq!(schedule.backoff, Some(DEGRADED_RESCAN_MAX));
    schedule.complete(Coverage::Current, elapsed);
    assert_eq!(schedule.backoff, None);
    schedule.complete(Coverage::Failed, Duration::from_secs(1));
    assert_eq!(schedule.backoff, Some(WATCH_RETRY));
    schedule.complete(Coverage::Current, elapsed);
    schedule.complete(Coverage::NoWatcher, elapsed);
    assert_eq!(schedule.backoff, Some(DEGRADED_RESCAN_MIN));

    for _ in 0..5 {
        let before = Instant::now();
        schedule.complete(Coverage::GapWithJournal, Duration::from_secs(180));
        assert!(schedule.next.duration_since(before) < RESCAN_DELAY + Duration::from_secs(1));
        assert_eq!(schedule.backoff, None);
    }
}

#[test]
fn usable_snapshot_exposes_pending_changes_before_its_next_full_check() {
    let fixture = Fixture::new();
    let root = fixture.root("source");
    fs::write(root.root.join("existing.txt"), "").unwrap();
    let rt = LiveIndex::start(vec![root.clone()]).unwrap();
    wait_for(|| ready(&rt));
    let snapshot = Snapshot::open(&root.storage).unwrap();
    let changes = rt.changes_for(&root.storage).unwrap();
    rt.shared.edit(|mail| mail[0].require_rescan());
    let added = root.root.join("known-change.txt");
    fs::write(&added, "").unwrap();

    let start = Instant::now();
    wait_for(|| {
        rt.status()[0].phase == LivePhase::Queued
            && changes.view().paths.get(&added) == Some(&true)
    });
    assert!(start.elapsed() < RESCAN_DELAY);
    rt.rebuild(&root.root).unwrap();
    wait_for(|| ready(&rt));
    assert_eq!(results(&snapshot, "known-change"), [added]);
}

#[test]
fn retry_wakes_a_queued_check_without_waiting_for_automatic_backoff() {
    let fixture = Fixture::new();
    let root = fixture.root("retry");
    fs::write(root.root.join("existing.txt"), "").unwrap();
    let rt = LiveIndex::start(vec![root.clone()]).unwrap();
    wait_for(|| ready(&rt));
    rt.shared.edit(|mail| mail[0].require_rescan());
    assert_eq!(rt.status()[0].phase, LivePhase::Queued);

    let started = Instant::now();
    rt.retry(&root.root).unwrap();
    wait_for(|| ready(&rt));
    assert!(started.elapsed() < RESCAN_DELAY);
}

#[test]
fn overflow_discards_the_unsafe_delta_and_requests_reconciliation() {
    let fixture = Fixture::new();
    let scope = Scope::new(fixture.root("only"), &HashSet::new()).unwrap();
    let mut mail = Mailbox::new(&scope);
    mail.rescan = false;
    mail.status.scanning = false;
    mail.record(
        (0..=MAX_PENDING_PATHS)
            .map(|index| {
                (
                    scope.root.root.join(format!("event-{index}.txt")),
                    Change::default(),
                )
            })
            .collect(),
    );
    assert!(mail.rescan && mail.status.scanning);
    assert!(mail.pending.is_empty());
}

#[test]
fn ordinary_backlog_is_scoped_but_a_kernel_gap_still_requires_a_full_scan() {
    let fixture = Fixture::new();
    let scope = Scope::new(fixture.root("compact"), &HashSet::new()).unwrap();
    let mut mail = Mailbox::new(&scope);
    mail.rescan = false;
    mail.status.scanning = false;
    let busy = scope.root.root.join("busy");
    let second = scope.root.root.join("other");
    mail.record(
        (0..=MAX_PENDING_PATHS)
            .map(|index| (busy.join(format!("event-{index}.txt")), Change::default()))
            .collect(),
    );
    mail.record(vec![
        (busy.join("nested/another.txt"), Change::default()),
        (second.join("new.txt"), Change::default()),
        (
            scope.root.root.join("root-metadata.txt"),
            Change {
                metadata: true,
                ..Change::default()
            },
        ),
    ]);
    assert!(!mail.rescan);
    assert!(mail.pending.is_empty());
    assert_eq!(
        mail.pending_directories.as_ref().unwrap().paths,
        BTreeSet::from([busy, second])
    );
    assert!(mail.pending_directories.as_ref().unwrap().root_metadata);
    // The Watch::Poll::Rescan path has no reliable parent information.
    mail.require_rescan();
    assert!(mail.rescan && mail.pending_directories.is_none());
}

#[test]
fn scoped_repair_updates_descendants_without_sweeping_unrelated_paths() {
    let fixture = Fixture::new();
    let source = fixture.root("scope-only");
    let busy = source.root.join("busy");
    let nested = busy.join("nested");
    fs::create_dir_all(&nested).unwrap();
    fs::write(nested.join("retired-child.txt"), "").unwrap();
    let scope = Scope::new(source.clone(), &HashSet::from([key(&source.storage)])).unwrap();
    let shared = Arc::new(Shared {
        stop: AtomicBool::new(true),
        wake: Condvar::new(),
        state: Mutex::new(vec![Mailbox::new(&scope)]),
    });
    // An aborted first scan does not make a partial database searchable.
    assert!(store::update(&scope, Job::Full, 0, shared.clone()).is_err());
    assert!(Snapshot::open(&source.storage).is_err());
    shared.stop.store(false, Ordering::Release);
    store::update(&scope, Job::Full, 0, shared.clone()).unwrap();
    let snapshot = Snapshot::open(&source.storage).unwrap();
    let mode: String = snapshot
        .0
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .unwrap();
    assert_eq!(mode, "wal");
    fs::remove_file(nested.join("retired-child.txt")).unwrap();
    fs::write(nested.join("live-child.txt"), "").unwrap();
    fs::write(source.root.join("outside-scope.txt"), "").unwrap();
    store::update(
        &scope,
        Job::Changes(Arc::new(Batch::Directories(DirtyDirectories {
            paths: BTreeSet::from([busy]),
            ..DirtyDirectories::default()
        }))),
        0,
        shared.clone(),
    )
    .unwrap();
    assert!(results(&snapshot, "retired-child").is_empty());
    assert_eq!(
        results(&snapshot, "live-child"),
        [nested.join("live-child.txt")]
    );
    assert!(results(&snapshot, "outside-scope").is_empty());
    store::update(&scope, Job::Full, 0, shared).unwrap();
    assert_eq!(
        results(&snapshot, "outside-scope"),
        [source.root.join("outside-scope.txt")]
    );
}

#[test]
fn denied_incremental_directories_are_skipped_without_aborting_sibling_changes() {
    let fixture = Fixture::new();
    let source = fixture.root("source");
    let paths = source.root.join("blocked-paths");
    let subtrees = source.root.join("blocked-subtrees");
    let accessible = source.root.join("allowed");
    for path in [&paths, &subtrees, &accessible] {
        fs::create_dir(path).unwrap();
    }
    let old_path = paths.join("stale-path-child.txt");
    let old_subtree = subtrees.join("stale-subtree-child.txt");
    for path in [&old_path, &old_subtree] {
        fs::write(path, "").unwrap();
    }
    let scope = Scope::new(source.clone(), &HashSet::from([key(&source.storage)])).unwrap();
    let shared = Arc::new(Shared {
        stop: AtomicBool::new(false),
        wake: Condvar::new(),
        state: Mutex::new(vec![Mailbox::new(&scope)]),
    });
    store::update(&scope, Job::Full, 0, shared.clone()).unwrap();
    let snapshot = Snapshot::open(&source.storage).unwrap();
    assert_eq!(results(&snapshot, "stale-path-child"), [old_path.clone()]);
    assert_eq!(results(&snapshot, "stale-subtree-child"), [old_subtree]);

    let _paths_deny = DeniedFixtureAccess::add(&fixture, &paths, "RD");
    let _subtrees_deny = DeniedFixtureAccess::add(&fixture, &subtrees, "RD");
    for path in [&paths, &subtrees] {
        assert!(fs::symlink_metadata(path).unwrap().is_dir());
        assert_eq!(fs::read_dir(path).err().unwrap().raw_os_error(), Some(5));
    }
    let accessible_file = accessible.join("new-path-child.txt");
    fs::write(&accessible_file, "").unwrap();
    let change = Change {
        structural: true,
        ..Change::default()
    };
    let skipped = store::update(
        &scope,
        Job::Changes(Arc::new(Batch::Paths(BTreeMap::from([
            (old_path, change),
            (accessible_file.clone(), change),
        ])))),
        0,
        shared.clone(),
    )
    .unwrap();
    assert_eq!(skipped, 1);
    assert!(results(&snapshot, "stale-path-child").is_empty());
    assert_eq!(results(&snapshot, "blocked-paths"), [paths]);
    assert_eq!(results(&snapshot, "new-path-child"), [accessible_file]);

    let next_file = accessible.join("new-subtree-child.txt");
    fs::write(&next_file, "").unwrap();
    let skipped = store::update(
        &scope,
        Job::Changes(Arc::new(Batch::Directories(DirtyDirectories {
            paths: BTreeSet::from([subtrees.clone(), accessible]),
            ..DirtyDirectories::default()
        }))),
        0,
        shared,
    )
    .unwrap();
    assert_eq!(skipped, 1);
    assert!(results(&snapshot, "stale-subtree-child").is_empty());
    assert_eq!(results(&snapshot, "blocked-subtrees"), [subtrees]);
    assert_eq!(results(&snapshot, "new-subtree-child"), [next_file]);
}

#[test]
fn denied_root_and_store_report_which_path_failed() {
    let fixture = Fixture::new();
    let mut source = fixture.root("source");
    source.storage = fixture.path.join("store");
    fs::create_dir(&source.storage).unwrap();
    let scope = Scope::new(source.clone(), &HashSet::new()).unwrap();
    let shared = Arc::new(Shared {
        stop: AtomicBool::new(false),
        wake: Condvar::new(),
        state: Mutex::new(vec![Mailbox::new(&scope)]),
    });
    let store_deny = DeniedFixtureAccess::add(&fixture, &source.storage, "WD");
    assert_eq!(
        fs::File::create(source.storage.join(DATABASE))
            .unwrap_err()
            .raw_os_error(),
        Some(5)
    );
    let error = store::update(&scope, Job::Full, 0, shared.clone())
        .unwrap_err()
        .to_string();
    assert!(
        error.starts_with("Could not open index storage for writing"),
        "{error}"
    );
    assert!(
        error.contains(&source.storage.to_string_lossy().to_string()),
        "{error}"
    );
    drop(store_deny);

    let _source_deny = DeniedFixtureAccess::add(&fixture, &source.root, "RD");
    let error = store::update(&scope, Job::Full, 0, shared)
        .unwrap_err()
        .to_string();
    assert!(
        error.starts_with("Could not enumerate index directory"),
        "{error}"
    );
    assert!(
        error.contains(&source.root.to_string_lossy().to_string()),
        "{error}"
    );
    assert!(error.contains("os error 5"), "{error}");
    assert!(Snapshot::open(&source.storage).is_err());
}

#[test]
fn a_replaced_root_does_not_adopt_the_previous_store() {
    let fixture = Fixture::new();
    let mut source = fixture.root("replaceable");
    source.storage = fixture.path.join("store");
    fs::write(source.root.join("before.txt"), "").unwrap();
    let mut rt = LiveIndex::start(vec![source.clone()]).unwrap();
    wait_for(|| ready(&rt));
    let snapshot = Snapshot::open(&source.storage).unwrap();
    rt.shutdown().unwrap();
    // Keep the first directory object alive so its file ID cannot be reused.
    fs::rename(&source.root, fixture.path.join("retired")).unwrap();
    fs::create_dir(&source.root).unwrap();
    fs::write(source.root.join("after.txt"), "").unwrap();
    assert!(snapshot.source_identity().is_err());
    let rt = LiveIndex::start(vec![source]).unwrap();
    wait_for(|| rt.status()[0].detail.is_some());
    assert!(!rt.status()[0].ready);
    assert_eq!(rt.status()[0].phase, LivePhase::Retrying);
    assert!(results(&snapshot, "after").is_empty());
}

#[test]
fn writers_share_a_single_queue_for_indexes_on_the_same_storage_drive() {
    let drives = [r"C:\one", r"D:\two", r"c:\three", r"E:\four"];
    let scopes = drives
        .iter()
        .enumerate()
        .map(|(index, path)| {
            Scope::new(
                LiveRoot::local(
                    PathBuf::from(path),
                    PathBuf::from(format!(r"F:\{index}")),
                    Vec::new(),
                ),
                &HashSet::new(),
            )
            .unwrap()
        })
        .collect::<Vec<_>>();
    assert_eq!(writer_groups(&scopes), [vec![0, 1, 2, 3]]);

    let mut separate = scopes;
    separate[1].root.storage = PathBuf::from(r"G:\index");
    separate[3].root.storage = PathBuf::from(r"H:\index");
    assert_eq!(writer_groups(&separate), [vec![0, 2, 3], vec![1]]);
}

#[test]
fn network_nas_roots_isolate_writers_normalize_unc_and_retain_offline_snapshots() {
    // 1. UNC normalization & path validation
    assert_eq!(
        key(Path::new(r"\\?\UNC\Synology\Media\")),
        key(Path::new(r"\\synology\media"))
    );
    assert!(validate_source_path(Path::new(r"\\192.168.1.88\Media"), true).is_ok());
    assert!(validate_source_path(Path::new(r"\\192.168.1.88\Media"), false).is_err());
    assert!(validate_source_path(Path::new(r"\\192.168.1.88\"), true).is_err());
    assert_ne!(
        deterministic_network_root_id(Path::new(r"\\nas\media")),
        deterministic_network_root_id(Path::new(r"\\nas\docs"))
    );

    // 2. Network writer group isolation (never shares local writer thread!)
    let local_scope = Scope::new(
        LiveRoot::local(r"C:\local".into(), r"F:\local-db".into(), Vec::new()),
        &HashSet::new(),
    )
    .unwrap();
    let net_scope = Scope::new(
        LiveRoot::network(
            r"\\192.168.1.88\Media".into(),
            r"F:\net-db".into(),
            Vec::new(),
            RefreshPolicy::NetworkEvery6Hours,
        ),
        &HashSet::new(),
    )
    .unwrap();
    assert_eq!(writer_groups(&[local_scope, net_scope]), [vec![0], vec![1]]);

    // 3. End-to-end build -> delete source (simulate NAS offline) -> restart zero-wakeup reuse!
    let fixture = Fixture::new();
    let nas_root = fixture.path.join("simulated-nas-share");
    let movies = nas_root.join("Movies");
    fs::create_dir_all(&movies).unwrap();
    fs::write(movies.join("Interstellar-4K.mkv"), b"movie").unwrap();
    fs::write(movies.join("Inception-HDR.mkv"), b"movie").unwrap();
    let storage = fixture.path.join("nas-cache-db");

    let live = LiveIndex::start(vec![LiveRoot::network(
        nas_root.clone(),
        storage.clone(),
        Vec::new(),
        RefreshPolicy::NetworkManual,
    )])
    .unwrap();

    let deadline = Instant::now() + Duration::from_secs(10);
    let ready_status = loop {
        let s = live.status().pop().unwrap();
        if s.ready && !s.scanning {
            break s;
        }
        assert!(Instant::now() < deadline, "timed out waiting for initial NAS index: {s:?}");
        thread::sleep(Duration::from_millis(25));
    };
    assert!(ready_status.network);
    assert!(!ready_status.offline);
    assert!(!ready_status.watching, "NetworkManual must not hold SMB watcher open");
    assert!(ready_status.last_synced_unix_ms.is_some());
    assert!(ready_status.indexed_entries.unwrap_or(0) >= 3);
    drop(live);

    // Simulate NAS going completely offline / powered down!
    fs::remove_dir_all(&nas_root).unwrap();

    // Restart with NetworkManual -> MUST immediately load cached SQLite snapshot ready=true, scanning=false!
    let offline_live = LiveIndex::start(vec![LiveRoot::network(
        nas_root.clone(),
        storage.clone(),
        Vec::new(),
        RefreshPolicy::NetworkManual,
    )])
    .unwrap();
    let deadline2 = Instant::now() + Duration::from_secs(5);
    let reused = loop {
        let s = offline_live.status().pop().unwrap();
        if s.ready && s.phase == LivePhase::Ready {
            break s;
        }
        assert!(Instant::now() < deadline2, "offline NAS snapshot was not immediately reused: {s:?}");
        thread::sleep(Duration::from_millis(20));
    };
    assert!(reused.ready);
    assert!(!reused.scanning, "Manual zero-wakeup mode must not scan on startup when cached");
    assert!(reused.indexed_entries.unwrap_or(0) >= 3);

    // Snapshot opens & searches cleanly while source is offline!
    let snap = Snapshot::open(&storage).unwrap();
    assert!(snap.is_network_snapshot().unwrap());
    assert!(snap.source_identity().unwrap().is_some());
    let hits = snap.search("interstellar", 10).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].name, "Interstellar-4K.mkv");

    // Trigger explicit manual sync while offline -> MUST retain ready=true & mark offline=true!
    offline_live.retry(&nas_root).unwrap();
    let deadline3 = Instant::now() + Duration::from_secs(5);
    let after_offline_sync = loop {
        let s = offline_live.status().pop().unwrap();
        if s.offline && s.ready && s.phase == LivePhase::Ready {
            break s;
        }
        assert!(Instant::now() < deadline3, "offline sync failed to retain cached snapshot: {s:?}");
        thread::sleep(Duration::from_millis(20));
    };
    assert!(after_offline_sync.ready && after_offline_sync.offline);
    drop(offline_live);
}
