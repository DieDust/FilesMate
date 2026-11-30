use super::*;
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let p = std::env::temp_dir().join(format!(
            "fm-m12-index-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(p.join("root")).unwrap();
        std::fs::create_dir_all(p.join("cache")).unwrap();
        std::fs::write(p.join("root/中文-m12.txt"), b"actual index data").unwrap();
        Self(p)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let p = self.0.canonicalize().unwrap();
        assert!(
            p.starts_with(std::env::temp_dir().canonicalize().unwrap())
                && p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("fm-m12-index-")
        );
        let _ = std::fs::remove_dir_all(p);
    }
}
fn insert(store: &Store, root: &LocatedFile, e: &Entry) {
    store.db.execute("INSERT INTO entry(path,parent,root,epoch,json,namekey,pathkey,scopepath,ext,dir,size,modified,identity,pathtext) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?)",params![raw(&e.file.path),scope_key(&root.path),raw(&root.path),1,serde_json::to_string(e).unwrap(),e.name.to_lowercase(),key(&e.file.path),scope_key(&e.file.path),"txt",e.is_dir,e.size,e.modified_ms,format!("{}:{}",e.file.id.volume,e.file.id.object),e.file.path.to_string_lossy()]).unwrap();
}
#[test]
fn m12_journal_paths_preserve_known_aliases_map_new_names_and_rebuild_structural_or_over_budget_changes()
 {
    let f = Fixture::new();
    let store = Store::open(&f.0.join("cache")).unwrap();
    let root = fm_platform_windows::locate(&f.0.join("root")).unwrap();
    let e = fm_platform_windows::inspect(&f.0.join("root/中文-m12.txt")).unwrap();
    insert(&store, &root, &e);
    let rec = |file, parent, name, reason, attrs| fm_platform_windows::ntfs::Record {
        file,
        parent,
        name,
        reason,
        attributes: attrs,
        usn: 10,
        timestamp: 0,
    };
    let paths = journal_paths(
        &store,
        &root,
        &[rec(
            e.file.id.object,
            root.id.object,
            "new-name.txt".into(),
            0x2000,
            32,
        )],
    )
    .unwrap()
    .unwrap();
    assert!(paths.contains(&e.file.path) && paths.contains(&root.path.join("new-name.txt")));
    assert!(
        journal_paths(&store, &root, &[rec(99, 98, "outside".into(), 0x100, 32)])
            .unwrap()
            .unwrap()
            .is_empty()
    );
    assert!(
        journal_paths(
            &store,
            &root,
            &[rec(99, root.id.object, "directory".into(), 0x2000, 16)]
        )
        .unwrap()
        .is_none()
    );
    assert!(
        journal_paths(
            &store,
            &root,
            &[rec(
                e.file.id.object,
                root.id.object,
                "link".into(),
                0x10000,
                32
            )]
        )
        .unwrap()
        .is_none()
    );
    let many = (0..1025)
        .map(|i| rec(i, root.id.object, format!("new-{i}").into(), 0x100, 32))
        .collect::<Vec<_>>();
    assert!(journal_paths(&store, &root, &many).unwrap().is_none());
    assert_eq!(std::fs::read(&e.file.path).unwrap(), b"actual index data");
}
#[test]
fn m12_cursor_commit_failure_never_advances_checkpoint() {
    let f = Fixture::new();
    let mut store = Store::open(&f.0.join("cache")).unwrap();
    let root = f.0.join("root");
    let bound = fm_platform_windows::locate(&root).unwrap();
    store
        .db
        .execute(
            "INSERT INTO roots VALUES(?,?,1,'Complete')",
            params![raw(&bound.path), serde_json::to_string(&bound).unwrap()],
        )
        .unwrap();
    let mut c = ntfs_backend::Cursor {
        volume: fm_platform_windows::ntfs::Volume {
            mount: "E:\\".into(),
            guid: "test-volume".into(),
            serial: 1,
            filesystem: "NTFS".into(),
        },
        journal_id: 7,
        next_usn: 10,
    };
    persist_cursor(&mut store, &bound.path, &c).unwrap();
    store.db.execute_batch("CREATE TRIGGER fail_cursor BEFORE INSERT ON volume_cursor BEGIN SELECT RAISE(ABORT,'owned failure fixture'); END").unwrap();
    c.next_usn = 20;
    assert!(persist_cursor(&mut store, &bound.path, &c).is_err());
    assert_eq!(
        store
            .db
            .query_row(
                "SELECT next_usn FROM volume_cursor WHERE root=?",
                [raw(&bound.path)],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        10
    );
    assert_eq!(
        cursor_recovery::load(&store, &bound)
            .unwrap()
            .unwrap()
            .cursor
            .next_usn,
        10
    );
}

#[test]
fn m12_recovery_proof_excludes_dirty_or_replaced_roots_and_promotes_only_verified_epoch() {
    let f = Fixture::new();
    let mut store = Store::open(&f.0.join("cache")).unwrap();
    let root = fm_platform_windows::locate(&f.0.join("root")).unwrap();
    let e = fm_platform_windows::inspect(&f.0.join("root/中文-m12.txt")).unwrap();
    insert(&store, &root, &e);
    store
        .db
        .execute(
            "INSERT INTO roots VALUES(?,?,1,'Complete')",
            params![raw(&root.path), serde_json::to_string(&root).unwrap()],
        )
        .unwrap();
    let c = ntfs_backend::Cursor {
        volume: fm_platform_windows::ntfs::Volume {
            mount: "E:\\".into(),
            guid: "synthetic-test-only".into(),
            serial: 1,
            filesystem: "NTFS".into(),
        },
        journal_id: 7,
        next_usn: 10,
    };
    persist_cursor(&mut store, &root.path, &c).unwrap();
    assert!(cursor_recovery::load(&store, &root).unwrap().is_some());
    let mut replaced = root.clone();
    replaced.id.object += 1;
    assert!(cursor_recovery::load(&store, &replaced).unwrap().is_none());
    store.db.execute("UPDATE entry SET refresh=-1", []).unwrap();
    assert!(cursor_recovery::load(&store, &root).unwrap().is_none());
    assert!(persist_cursor(&mut store, &root.path, &c).is_err());
    store.db.execute("UPDATE entry SET refresh=0", []).unwrap();
    store
        .db
        .execute("UPDATE roots SET epoch=2,state='pending'", [])
        .unwrap();
    assert!(cursor_recovery::load(&store, &root).unwrap().is_none());
    // Synthetic continuity proof: this does not measure actual NTFS access.
    cursor_recovery::promote(&mut store, &root, 1, 2, &[]).unwrap();
    let epoch: i64 = store
        .db
        .query_row("SELECT epoch FROM entry", [], |r| r.get(0))
        .unwrap();
    assert_eq!(epoch, 2);
    assert!(cursor_recovery::load(&store, &root).unwrap().is_none());
    persist_cursor(&mut store, &root.path, &c).unwrap();
    assert_eq!(
        cursor_recovery::load(&store, &root).unwrap().unwrap().epoch,
        2
    );
    assert_eq!(std::fs::read(&e.file.path).unwrap(), b"actual index data");
}
#[test]
fn m12_real_readonly_ntfs_fallback_keeps_old_index_and_publishes_actual_metadata() {
    let f = Fixture::new();
    let cache = f.0.join("cache");
    std::fs::write(
        cache.join("index-v3.sqlite"),
        b"retained private previous index",
    )
    .unwrap();
    let client = Client::start(cache.clone()).unwrap();
    let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
    let ticket = Ticket {
        session: 401,
        lane: Lane::Directory,
        generation: 1,
    };
    let root = fm_platform_windows::locate(&f.0.join("root")).unwrap();
    client
        .send(Command::Search {
            ticket,
            path: root.path.clone(),
            expected: Some(root.id),
            scope: Scope::Subtree,
            options: ViewOptions {
                query: Some("m12".into()),
                ..Default::default()
            },
            query_generation: 1,
            cancel: Cancel::default(),
            reply,
        })
        .unwrap();
    let mut backend = None;
    let mut view = None;
    let until = Instant::now() + Duration::from_secs(12);
    while Instant::now() < until {
        if let Ok(e) = rx.recv_timeout(Duration::from_millis(100)) {
            match e {
                DirectoryUpdate::IndexBackend { mode, reason, .. } => {
                    backend = Some((mode, reason))
                }
                DirectoryUpdate::View(v)
                    if v.total == 1
                        && matches!(v.state, LoadState::Complete | LoadState::Partial(_)) =>
                {
                    view = Some(v)
                }
                _ => {}
            }
            if backend.is_some() && view.is_some() {
                break;
            }
        }
    }
    let (mode, reason) = backend.expect("backend capability must be explicit");
    if fm_platform_windows::ntfs::Reader::open(&root.path).is_err() {
        assert_eq!(mode, "普通枚举");
        assert!(reason.contains("回退"));
    }
    let v = view.expect("actual queried row");
    client
        .send(Command::Directory(DirectoryCommand::Page {
            ticket,
            revision: v.revision,
            start: 0,
        }))
        .unwrap();
    let rows = loop {
        match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
            DirectoryUpdate::Page { rows, .. } => break rows,
            _ => {}
        }
    };
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].entry.size, 17);
    assert_eq!(
        rows[0].entry.file,
        fm_platform_windows::locate(&f.0.join("root/中文-m12.txt")).unwrap()
    );
    assert!(rows[0].entry.details.attributes.is_some());
    assert_eq!(
        std::fs::read(cache.join("index-v3.sqlite")).unwrap(),
        b"retained private previous index"
    );
    assert!(cache.join("index-v4.sqlite").exists());
    client
        .send(Command::Directory(DirectoryCommand::Close(401)))
        .unwrap();
}
