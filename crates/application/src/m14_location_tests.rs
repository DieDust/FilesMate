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
            "fm-m14-roots-{}-{}",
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
                .starts_with("fm-m14-roots-")
            && fs::symlink_metadata(&self.root).is_ok_and(|m| {
                use std::os::windows::fs::MetadataExt;
                m.is_dir() && m.file_attributes() & 0x400 == 0
            })
        {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}
#[test]
fn m14_real_batch_directory_exchange_maps_original_roots_and_descendants_once_then_undo() {
    let f = Fixture::new();
    for (name, bytes) in [
        ("left-right", b"left".as_slice()),
        ("right-left", b"right".as_slice()),
    ] {
        fs::create_dir_all(f.root.join(name).join("nested")).unwrap();
        fs::write(f.root.join(name).join("nested/content.txt"), bytes).unwrap();
    }
    let a = fm_platform_windows::locate(&f.root.join("left-right")).unwrap();
    let b = fm_platform_windows::locate(&f.root.join("right-left")).unwrap();
    let child = fm_platform_windows::locate(&a.path.join("nested")).unwrap();
    let target = fm_platform_windows::locate(&f.root).unwrap();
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
            id: 14001,
            origin: CommandOrigin::Search,
            kind: OperationKind::Move,
            sources: vec![a.clone(), b.clone()],
            target: target.clone(),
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
            .all(|i| matches!(i.state, ItemState::Complete)),
        "{report:?}"
    );
    let changes = location_changes(&report);
    assert_eq!(changes.len(), 2);
    let moved_a = resolve_root(a.clone(), &changes).unwrap();
    let moved_b = resolve_root(b.clone(), &changes).unwrap();
    let moved_child = resolve_root(child.clone(), &changes).unwrap();
    assert_eq!(moved_a.id, a.id);
    assert_eq!(moved_a.path, b.path);
    assert_eq!(moved_b.id, b.id);
    assert_eq!(moved_b.path, a.path);
    assert_eq!(moved_child.id, child.id);
    assert_eq!(moved_child.path, b.path.join("nested"));
    assert_eq!(
        fs::read(moved_child.path.join("content.txt")).unwrap(),
        b"left"
    );
    let undo = FileRequest {
        schema: OPERATION_SCHEMA,
        command: FileCommand::Undo,
        captured: OperationIntent {
            id: 14002,
            origin: CommandOrigin::Toolbar,
            kind: OperationKind::Move,
            sources: vec![],
            target,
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
            .all(|i| matches!(i.state, ItemState::Complete)),
        "{report:?}"
    );
    let changes = location_changes(&report);
    assert_eq!(resolve_root(moved_a, &changes).unwrap(), a);
    assert_eq!(resolve_root(moved_b, &changes).unwrap(), b);
    assert_eq!(resolve_root(moved_child, &changes).unwrap(), child);
}
