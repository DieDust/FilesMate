use super::*;
use std::{
    fs,
    time::{SystemTime, UNIX_EPOCH},
};
struct Fixture {
    root: PathBuf,
    base: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let base = std::env::temp_dir().canonicalize().unwrap();
        let root = base.join(format!(
            "fm-m14-index-roots-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        Self { root, base }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        if self.root.parent() == Some(self.base.as_path())
            && self
                .root
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .starts_with("fm-m14-index-roots-")
            && fs::symlink_metadata(&self.root).is_ok_and(|m| {
                use std::os::windows::fs::MetadataExt;
                m.is_dir() && m.file_attributes() & 0x400 == 0
            })
        {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}
fn exchanged(
    f: &Fixture,
    store: &Store,
    roots: &mut HashMap<PathBuf, Root>,
) -> (
    LocatedFile,
    LocatedFile,
    fm_operations::coordinator::Coordinator,
    FileReport,
) {
    for name in ["left-right", "right-left"] {
        fs::create_dir(f.root.join(name)).unwrap();
        fs::write(f.root.join(name).join("content.txt"), name).unwrap();
    }
    let a = fm_platform_windows::locate(&f.root.join("left-right")).unwrap();
    let b = fm_platform_windows::locate(&f.root.join("right-left")).unwrap();
    let rule = RenameRule {
        regex: Some("^(.*)-(.*)$".into()),
        regex_replacement: "${2}-${1}".into(),
        ..Default::default()
    };
    let plan =
        fm_operations::batch::preview(&[a.clone(), b.clone()], rule.clone(), &Cancel::default())
            .unwrap();
    assert!(plan.valid());
    let request = FileRequest {
        schema: OPERATION_SCHEMA,
        command: FileCommand::BatchRename {
            rule,
            targets: plan.targets,
        },
        captured: OperationIntent {
            id: 14010,
            origin: CommandOrigin::Search,
            kind: OperationKind::Move,
            sources: vec![a.clone(), b.clone()],
            target: fm_platform_windows::locate(&f.root).unwrap(),
        },
    };
    let mut coordinator = fm_operations::coordinator::Coordinator::new(
        vec![f.root.clone()],
        &f.root.join("operations.jsonl"),
    )
    .unwrap();
    register(store, roots, a.path.clone()).unwrap();
    register(store, roots, b.path.clone()).unwrap();
    for (i, file) in [a.clone(), b.clone()].iter().enumerate() {
        let entry = fm_platform_windows::inspect(&file.path.join("content.txt")).unwrap();
        let identity = format!("{}:{}", entry.file.id.volume, entry.file.id.object);
        store.db.execute("INSERT INTO entry(path,parent,root,epoch,json,namekey,pathkey,scopepath,ext,dir,size,modified,identity,pathtext) VALUES(?,?,?,?,?,'content.txt',?,?, 'txt',0,?,?,?,?)",
            params![raw(&entry.file.path),scope_key(&file.path),raw(&file.path),roots[&file.path].epoch,serde_json::to_string(&entry).unwrap(),key(&entry.file.path),scope_key(&entry.file.path),entry.size as i64,entry.modified_ms as i64,identity,entry.file.path.to_string_lossy()]).unwrap();
        store
            .db
            .execute(
                "INSERT INTO selected VALUES(?,?)",
                params![14020 + i as i64, store.db.last_insert_rowid()],
            )
            .unwrap();
    }
    let report = coordinator.run(
        &request,
        &Cancel::default(),
        |_| {},
        |_| ConflictChoice::Cancel,
    );
    assert!(
        report
            .items
            .iter()
            .all(|i| matches!(i.state, ItemState::Complete)),
        "{report:?}"
    );
    (a, b, coordinator, report)
}
fn changes(report: &FileReport) -> Vec<(LocatedFile, Option<LocatedFile>)> {
    report
        .items
        .iter()
        .map(|i| (i.source.clone().unwrap(), i.destination.clone()))
        .collect()
}
#[test]
fn m14_real_directory_exchange_keeps_both_original_registered_roots_and_fences_old_scans() {
    let f = Fixture::new();
    let store = Store::open(&f.root.join("index")).unwrap();
    let mut roots = HashMap::new();
    let (a, b, mut coordinator, report) = exchanged(&f, &store, &mut roots);
    let old_epoch = roots.values().map(|r| r.epoch).max().unwrap();
    let before = store
        .db
        .prepare("SELECT id,identity FROM entry ORDER BY id")
        .unwrap()
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert!(root_changes::apply(&store, &mut roots, &changes(&report)).unwrap());
    assert_eq!(roots.len(), 2);
    assert_eq!(roots[&b.path].file.id, a.id);
    assert_eq!(roots[&a.path].file.id, b.id);
    assert!(roots.values().all(|r| r.epoch > old_epoch));
    for (i, (id, identity)) in before.iter().enumerate() {
        let (current, owner): (i64, Vec<u8>) = store
            .db
            .query_row(
                "SELECT id,root FROM entry WHERE identity=?",
                [identity],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(current, *id);
        assert_eq!(owner, raw(if i == 0 { &b.path } else { &a.path }));
        assert_eq!(
            store
                .db
                .query_row::<i64, _, _>(
                    "SELECT id FROM selected WHERE session=?",
                    [14020 + i as i64],
                    |r| r.get(0)
                )
                .unwrap(),
            *id
        );
    }
    let undo = FileRequest {
        schema: OPERATION_SCHEMA,
        command: FileCommand::Undo,
        captured: OperationIntent {
            id: 14011,
            origin: CommandOrigin::Toolbar,
            kind: OperationKind::Move,
            sources: vec![],
            target: fm_platform_windows::locate(&f.root).unwrap(),
        },
    };
    let report = coordinator.run(
        &undo,
        &Cancel::default(),
        |_| {},
        |_| ConflictChoice::Cancel,
    );
    assert!(
        report
            .items
            .iter()
            .all(|i| matches!(i.state, ItemState::Complete))
    );
    assert!(root_changes::apply(&store, &mut roots, &changes(&report)).unwrap());
    assert_eq!(roots[&a.path].file, a);
    assert_eq!(roots[&b.path].file, b);
    assert_eq!(fs::read(a.path.join("content.txt")).unwrap(), b"left-right");
    assert_eq!(fs::read(b.path.join("content.txt")).unwrap(), b"right-left");
}

#[test]
fn m14_group_root_metadata_transaction_failure_keeps_original_registry_and_does_not_retry_files() {
    let f = Fixture::new();
    let store = Store::open(&f.root.join("index")).unwrap();
    let mut roots = HashMap::new();
    let (a, b, _coordinator, report) = exchanged(&f, &store, &mut roots);
    let epochs = roots
        .iter()
        .map(|(p, r)| (p.clone(), r.epoch))
        .collect::<HashMap<_, _>>();
    store.db.execute_batch("CREATE TRIGGER m14_fail_delete BEFORE DELETE ON roots BEGIN SELECT RAISE(ABORT,'m14 injected root metadata failure'); END;").unwrap();
    assert!(root_changes::apply(&store, &mut roots, &changes(&report)).is_err());
    assert_eq!(roots.len(), 2);
    assert_eq!(roots[&a.path].file, a);
    assert_eq!(roots[&b.path].file, b);
    assert!(roots.iter().all(|(p, r)| epochs[p] == r.epoch));
    assert_eq!(
        store
            .db
            .query_row::<i64, _, _>("SELECT count(*) FROM roots", [], |row| row.get(0))
            .unwrap(),
        2
    );
    assert_eq!(fm_platform_windows::locate(&a.path).unwrap().id, b.id);
    assert_eq!(fm_platform_windows::locate(&b.path).unwrap().id, a.id);
}
