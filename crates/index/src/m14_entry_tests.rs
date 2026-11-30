use super::*;
use std::{
    fs,
    time::{SystemTime, UNIX_EPOCH},
};
struct Fixture {
    base: PathBuf,
    root: PathBuf,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        use std::os::windows::fs::MetadataExt;
        if self.root.parent() == Some(self.base.as_path())
            && self
                .root
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .starts_with("fm-m14-entry-")
            && fs::symlink_metadata(&self.root)
                .is_ok_and(|m| m.is_dir() && m.file_attributes() & 0x400 == 0)
        {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}
#[test]
fn m14_native_stream_under_unchanged_parent_keeps_selected_identities_in_path_exchange() {
    let base = std::env::temp_dir().canonicalize().unwrap();
    let f = Fixture {
        root: base.join(format!(
            "fm-m14-entry-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )),
        base,
    };
    let parent = f.root.join("parent");
    let a = parent.join("left-right");
    let b = parent.join("right-left");
    fs::create_dir_all(&a).unwrap();
    fs::create_dir(&b).unwrap();
    fs::write(a.join("content.txt"), "left").unwrap();
    fs::write(b.join("content.txt"), "right").unwrap();
    let mut store = Store::open(&f.root.join("index")).unwrap();
    let mut roots = HashMap::new();
    register(&store, &mut roots, parent.clone()).unwrap();
    let original_a = fm_platform_windows::inspect(&a.join("content.txt")).unwrap();
    let original_b = fm_platform_windows::inspect(&b.join("content.txt")).unwrap();
    let epoch = roots[&parent].epoch;
    let tx = store.db.transaction().unwrap();
    entry_ingest::entry(&tx, &original_a, &parent, epoch).unwrap();
    entry_ingest::entry(&tx, &original_b, &parent, epoch).unwrap();
    tx.commit().unwrap();
    let before = store
        .db
        .prepare("SELECT id,identity FROM entry ORDER BY id")
        .unwrap()
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    for (i, (id, _)) in before.iter().enumerate() {
        store
            .db
            .execute(
                "INSERT INTO selected VALUES(?,?)",
                params![14030 + i as i64, id],
            )
            .unwrap();
    }
    let sources = [
        fm_platform_windows::locate(&a).unwrap(),
        fm_platform_windows::locate(&b).unwrap(),
    ];
    let rule = RenameRule {
        regex: Some("^(.*)-(.*)$".into()),
        regex_replacement: "${2}-${1}".into(),
        ..Default::default()
    };
    let plan = fm_operations::batch::preview(&sources, rule.clone(), &Cancel::default()).unwrap();
    let request = FileRequest {
        schema: OPERATION_SCHEMA,
        command: FileCommand::BatchRename {
            rule,
            targets: plan.targets,
        },
        captured: OperationIntent {
            id: 14030,
            origin: CommandOrigin::Search,
            kind: OperationKind::Move,
            sources: sources.to_vec(),
            target: fm_platform_windows::locate(&parent).unwrap(),
        },
    };
    let mut coordinator = fm_operations::coordinator::Coordinator::new(
        vec![f.root.clone()],
        &f.root.join("operations.jsonl"),
    )
    .unwrap();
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
            .all(|i| matches!(i.state, ItemState::Complete))
    );
    // A parent full scan sees the other identity at the first occupied path.
    let epoch = epoch + 1;
    store
        .db
        .execute(
            "UPDATE roots SET epoch=? WHERE path=?",
            params![epoch, raw(&parent)],
        )
        .unwrap();
    store
        .db
        .execute("UPDATE entry SET refresh=1 WHERE root=?", [raw(&parent)])
        .unwrap();
    let new_b = fm_platform_windows::inspect(&a.join("content.txt")).unwrap();
    let new_a = fm_platform_windows::inspect(&b.join("content.txt")).unwrap();
    let tx = store.db.transaction().unwrap();
    entry_ingest::entry(&tx, &new_b, &parent, epoch).unwrap();
    entry_ingest::entry(&tx, &new_a, &parent, epoch).unwrap();
    tx.commit().unwrap();
    for (i, (id, identity)) in before.iter().enumerate() {
        let (actual, path, refresh): (i64, Vec<u8>, i64) = store
            .db
            .query_row(
                "SELECT id,path,refresh FROM entry WHERE identity=?",
                [identity],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(actual, *id);
        assert_eq!(refresh, 0);
        assert_eq!(
            path,
            raw(if i == 0 {
                &new_a.file.path
            } else {
                &new_b.file.path
            })
        );
        assert_eq!(
            store
                .db
                .query_row::<i64, _, _>(
                    "SELECT id FROM selected WHERE session=?",
                    [14030 + i as i64],
                    |r| r.get(0)
                )
                .unwrap(),
            *id
        );
    }
    assert_eq!(fs::read(new_a.file.path).unwrap(), b"left");
    assert_eq!(fs::read(new_b.file.path).unwrap(), b"right");
}
