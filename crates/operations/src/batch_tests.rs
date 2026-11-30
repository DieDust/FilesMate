use crate::{batch, coordinator::Coordinator};
use fm_contracts::*;
use fm_platform_windows as platform;
use std::sync::atomic::{AtomicU64, Ordering};
use std::{path::PathBuf, time::SystemTime};
static OPERATION_IDS: AtomicU64 = AtomicU64::new(500);
struct Fixture {
    path: PathBuf,
    coordinator: Coordinator,
}
impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "fm-m13-batch-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(path.join("left")).unwrap();
        std::fs::create_dir(path.join("right")).unwrap();
        let coordinator =
            Coordinator::new(vec![path.clone()], &path.join("journal.jsonl")).unwrap();
        Self { path, coordinator }
    }
    fn put(&self, name: &str, text: &str) -> LocatedFile {
        let path = self.path.join(name);
        std::fs::write(&path, text).unwrap();
        platform::locate(&path).unwrap()
    }
    fn request(&self, sources: Vec<LocatedFile>, rule: RenameRule) -> FileRequest {
        let plan = batch::preview(&sources, rule.clone(), &Cancel::default()).unwrap();
        FileRequest {
            schema: OPERATION_SCHEMA,
            captured: OperationIntent {
                id: OPERATION_IDS.fetch_add(1, Ordering::Relaxed),
                origin: CommandOrigin::Keyboard,
                kind: OperationKind::Move,
                target: platform::locate(&self.path.join("left")).unwrap(),
                sources,
            },
            command: FileCommand::BatchRename {
                rule,
                targets: plan.targets,
            },
        }
    }
    fn run(&mut self, r: &FileRequest) -> FileReport {
        self.coordinator
            .run(r, &Cancel::default(), |_| {}, |_| ConflictChoice::Cancel)
    }
    fn undo(&mut self) -> FileReport {
        self.run(&FileRequest {
            schema: OPERATION_SCHEMA,
            command: FileCommand::Undo,
            captured: OperationIntent {
                id: OPERATION_IDS.fetch_add(1, Ordering::Relaxed),
                origin: CommandOrigin::Keyboard,
                kind: OperationKind::Move,
                sources: vec![],
                target: platform::locate(&self.path).unwrap(),
            },
        })
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let path = self.path.canonicalize().unwrap();
        assert!(
            path.starts_with(std::env::temp_dir().canonicalize().unwrap())
                && path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("fm-m13-batch-")
        );
        let _ = std::fs::remove_dir_all(path);
    }
}
fn complete(r: &FileReport) {
    assert!(
        !r.items.is_empty()
            && r.items
                .iter()
                .all(|i| matches!(i.state, ItemState::Complete)),
        "{r:?}"
    )
}
#[test]
fn prefix_numbering_follows_the_captured_order_and_preserves_names_and_extensions() {
    let fixture = Fixture::new();
    let first = fixture.put("left/中文.txt", "one");
    let second = fixture.put("left/Name.tar.gz", "two");
    let rule = RenameRule {
        number_start: Some(1),
        number_width: 2,
        number_position: RenameNumberPosition::Prefix,
        number_separator: " - ".to_owned(),
        ..Default::default()
    };
    let names = batch::names(&[(first, false), (second, false)], &rule).unwrap();
    assert_eq!(names, ["01 - 中文.txt", "02 - Name.tar.gz"]);

    let mut older = serde_json::to_value(&rule).unwrap();
    let fields = older.as_object_mut().unwrap();
    fields.remove("number_position");
    fields.remove("number_separator");
    let decoded: RenameRule = serde_json::from_value(older).unwrap();
    assert_eq!(decoded.number_position, RenameNumberPosition::Suffix);
    assert!(decoded.number_separator.is_empty());
}

#[test]
fn m13_rules_unicode_literal_regex_number_case_extension_and_directory() {
    let f = Fixture::new();
    let file = f.put("left/中文 Foo.txt", "bytes");
    let rule = RenameRule {
        find: "foo".into(),
        replace: "$literal".into(),
        prefix: "前-".into(),
        suffix: "-后".into(),
        number_start: Some(7),
        number_width: 3,
        ..Default::default()
    };
    assert_eq!(
        batch::preview(&[file.clone()], rule, &Cancel::default())
            .unwrap()
            .targets[0]
            .name,
        "前-中文 $literal-后007.txt"
    );
    let rule = RenameRule {
        regex: Some("(中文) (Foo)".into()),
        regex_replacement: "${2}-${1}".into(),
        case: RenameCase::Lower,
        ..Default::default()
    };
    assert_eq!(
        batch::preview(&[file], rule, &Cancel::default())
            .unwrap()
            .targets[0]
            .name,
        "foo-中文.txt"
    );
    let dot = f.put("left/.env", "private");
    assert_eq!(
        batch::preview(
            &[dot],
            RenameRule {
                base_name: Some("named".into()),
                ..Default::default()
            },
            &Cancel::default()
        )
        .unwrap()
        .targets[0]
            .name,
        "named.env"
    );
    let directory = platform::locate(&f.path.join("right")).unwrap();
    assert_eq!(
        batch::preview(
            &[directory],
            RenameRule {
                suffix: ".folder".into(),
                ..Default::default()
            },
            &Cancel::default()
        )
        .unwrap()
        .targets[0]
            .name,
        "right.folder"
    );
}
#[test]
fn m13_duplicates_external_conflicts_and_invalid_names_reject_before_mutation() {
    let mut f = Fixture::new();
    let a = f.put("left/a.txt", "a");
    let b = f.put("left/b.txt", "b");
    let r = f.request(
        vec![a.clone(), b.clone()],
        RenameRule {
            base_name: Some("same".into()),
            ..Default::default()
        },
    );
    let report = f.run(&r);
    assert!(
        report
            .items
            .iter()
            .all(|i| matches!(i.state, ItemState::Failed(_)))
    );
    assert!(a.path.exists() && b.path.exists());
    let _foreign = f.put("left/x-a.txt", "foreign");
    let r = f.request(
        vec![a.clone()],
        RenameRule {
            prefix: "x-".into(),
            ..Default::default()
        },
    );
    assert!(matches!(f.run(&r).items[0].state, ItemState::Failed(_)));
    let r = f.request(
        vec![a.clone()],
        RenameRule {
            base_name: Some("CON".into()),
            ..Default::default()
        },
    );
    assert!(matches!(f.run(&r).items[0].state, ItemState::Failed(_)));
    assert_eq!(std::fs::read(&a.path).unwrap(), b"a");
}
#[test]
fn m13_real_name_cycle_and_group_undo_preserve_physical_identity() {
    let mut f = Fixture::new();
    let a = f.put("left/f1.txt", "one");
    let b = f.put("left/f2.txt", "two");
    let r = f.request(
        vec![b.clone(), a.clone()],
        RenameRule {
            base_name: Some("f".into()),
            number_start: Some(1),
            ..Default::default()
        },
    );
    complete(&f.run(&r));
    assert_eq!(platform::locate(&a.path).unwrap().id, b.id);
    assert_eq!(platform::locate(&b.path).unwrap().id, a.id);
    assert_eq!(f.coordinator.undo_depth(), 1);
    complete(&f.undo());
    assert_eq!(platform::locate(&a.path).unwrap().id, a.id);
    assert_eq!(std::fs::read(&a.path).unwrap(), b"one");
    assert_eq!(std::fs::read(&b.path).unwrap(), b"two");
}
#[test]
fn m13_mixed_parents_and_captured_parent_replacement() {
    let mut f = Fixture::new();
    let a = f.put("left/a.txt", "a");
    let b = f.put("right/b.txt", "b");
    let r = f.request(
        vec![a.clone(), b.clone()],
        RenameRule {
            prefix: "x-".into(),
            ..Default::default()
        },
    );
    complete(&f.run(&r));
    assert_eq!(
        platform::locate(&f.path.join("left/x-a.txt")).unwrap().id,
        a.id
    );
    assert_eq!(
        platform::locate(&f.path.join("right/x-b.txt")).unwrap().id,
        b.id
    );
    complete(&f.undo());
    let r = f.request(
        vec![a.clone(), b.clone()],
        RenameRule {
            prefix: "y-".into(),
            ..Default::default()
        },
    );
    std::fs::rename(f.path.join("right"), f.path.join("right-old")).unwrap();
    std::fs::create_dir(f.path.join("right")).unwrap();
    let _foreign = f.put("right/b.txt", "replacement");
    assert!(
        f.run(&r)
            .items
            .iter()
            .all(|i| matches!(i.state, ItemState::Failed(_)))
    );
    assert!(a.path.exists());
    assert_eq!(
        std::fs::read(f.path.join("right/b.txt")).unwrap(),
        b"replacement"
    );
}
#[test]
fn m13_cancel_after_stage_or_partial_commit_restores_cycle_without_temporary_names() {
    for phase in ["batch-stage", "batch-commit"] {
        let mut f = Fixture::new();
        let a = f.put("left/f1.txt", "one");
        let b = f.put("left/f2.txt", "two");
        let r = f.request(
            vec![b.clone(), a.clone()],
            RenameRule {
                base_name: Some("f".into()),
                number_start: Some(1),
                ..Default::default()
            },
        );
        let cancel = Cancel::default();
        let token = cancel.clone();
        let report = f.coordinator.run(
            &r,
            &cancel,
            |p| {
                if p.phase == phase && p.completed_bytes % 2 == 1 {
                    token.cancel()
                }
            },
            |_| ConflictChoice::Cancel,
        );
        assert!(
            report
                .items
                .iter()
                .all(|i| matches!(i.state, ItemState::Cancelled)),
            "{report:?}"
        );
        assert_eq!(platform::locate(&a.path).unwrap().id, a.id);
        assert_eq!(platform::locate(&b.path).unwrap().id, b.id);
        assert_eq!(std::fs::read_dir(f.path.join("left")).unwrap().count(), 2);
        assert_eq!(f.coordinator.undo_depth(), 0);
    }
}
#[test]
fn m13_foreign_target_race_never_overwrites_and_verified_recovery_keeps_sources() {
    let mut f = Fixture::new();
    let a = f.put("left/a.txt", "a");
    let b = f.put("left/b.txt", "b");
    let r = f.request(
        vec![a.clone(), b.clone()],
        RenameRule {
            prefix: "new-".into(),
            ..Default::default()
        },
    );
    let target = f.path.join("left/new-a.txt");
    let report = f.coordinator.run(
        &r,
        &Cancel::default(),
        |p| {
            if p.phase == "batch-commit" && p.completed_bytes == 2 {
                std::fs::write(&target, b"foreign").unwrap()
            }
        },
        |_| ConflictChoice::Cancel,
    );
    assert!(
        report
            .items
            .iter()
            .all(|i| matches!(i.state, ItemState::Failed(_))),
        "{report:?}"
    );
    assert_eq!(std::fs::read(target).unwrap(), b"foreign");
    assert_eq!(platform::locate(&a.path).unwrap().id, a.id);
    assert_eq!(std::fs::read(&b.path).unwrap(), b"b");
}
#[test]
fn m13_unrecoverable_namespace_race_is_reported_and_blocks_new_mutation() {
    let mut f = Fixture::new();
    let a = f.put("left/a.txt", "a");
    let b = f.put("left/b.txt", "b");
    let r = f.request(
        vec![a.clone(), b.clone()],
        RenameRule {
            prefix: "new-".into(),
            ..Default::default()
        },
    );
    let old = a.path.clone();
    let unresolved_request = r.clone();
    let cancel = Cancel::default();
    let token = cancel.clone();
    let report = f.coordinator.run(
        &r,
        &cancel,
        |p| {
            if p.phase == "batch-stage" && p.completed_bytes == 1 {
                std::fs::write(&old, b"foreign").unwrap();
                token.cancel()
            }
        },
        |_| ConflictChoice::Cancel,
    );
    assert!(
        report
            .items
            .iter()
            .all(|i| matches!(i.state, ItemState::OutcomeUnknown(_))),
        "{report:?}"
    );
    assert!(report.items.iter().all(|i| !i.source_removed), "{report:?}");
    assert_eq!(std::fs::read(&a.path).unwrap(), b"foreign");
    let capture_files = || {
        let mut files = std::fs::read_dir(f.path.join("left"))
            .unwrap()
            .map(|entry| {
                let path = entry.unwrap().path();
                (
                    platform::locate(&path).unwrap(),
                    std::fs::read(&path).unwrap(),
                )
            })
            .collect::<Vec<_>>();
        files.sort_by(|a, b| a.0.path.cmp(&b.0.path));
        files
    };
    let before = capture_files();
    assert_eq!(
        before.iter().find(|(file, _)| file.id == a.id).unwrap().1,
        b"a"
    );
    assert_eq!(
        before.iter().find(|(file, _)| file.id == b.id).unwrap().1,
        b"b"
    );
    let journal_before = std::fs::read(f.path.join("journal.jsonl")).unwrap();
    let history_before = serde_json::to_vec(&f.coordinator.history_snapshot()).unwrap();
    let status = f.coordinator.history_snapshot();
    assert!(status.outcome_unknown && !status.can_undo && !status.can_redo);
    let r = f.request(
        vec![b.clone()],
        RenameRule {
            prefix: "second-".into(),
            ..Default::default()
        },
    );
    let refused = f
        .coordinator
        .run(&r, &Cancel::default(), |_| {}, |_| ConflictChoice::Cancel);
    assert!(
        refused
            .items
            .iter()
            .all(|i| matches!(i.state, ItemState::Failed(_)))
    );
    assert!(refused.changed.is_empty());
    assert!(!f.path.join("left/second-b.txt").exists());
    assert_eq!(capture_files(), before);
    assert_eq!(
        std::fs::read(f.path.join("journal.jsonl")).unwrap(),
        journal_before
    );
    assert_eq!(
        serde_json::to_vec(&f.coordinator.history_snapshot()).unwrap(),
        history_before
    );
    let mut history_request = FileRequest {
        schema: OPERATION_SCHEMA,
        command: FileCommand::Undo,
        captured: OperationIntent {
            id: OPERATION_IDS.fetch_add(1, Ordering::Relaxed),
            origin: CommandOrigin::Keyboard,
            kind: OperationKind::Move,
            sources: vec![],
            target: platform::locate(&f.path).unwrap(),
        },
    };
    let undo = f.coordinator.run(
        &history_request,
        &Cancel::default(),
        |_| {},
        |_| ConflictChoice::Cancel,
    );
    assert!(
        undo.items
            .iter()
            .all(|i| matches!(i.state, ItemState::Failed(_)))
    );
    history_request.captured.id = OPERATION_IDS.fetch_add(1, Ordering::Relaxed);
    let redo = f
        .coordinator
        .redo(&history_request, &Cancel::default(), |_| {});
    assert!(
        redo.items
            .iter()
            .all(|i| matches!(i.state, ItemState::Failed(_)))
    );
    let repeated_original = f.coordinator.run(
        &unresolved_request,
        &Cancel::default(),
        |_| {},
        |_| ConflictChoice::Cancel,
    );
    assert!(
        repeated_original
            .items
            .iter()
            .all(|i| matches!(i.state, ItemState::OutcomeUnknown(_)))
    );
    assert!(repeated_original.changed.is_empty());
    assert_eq!(capture_files(), before);
    assert_eq!(
        std::fs::read(f.path.join("journal.jsonl")).unwrap(),
        journal_before
    );
    assert_eq!(
        serde_json::to_vec(&f.coordinator.history_snapshot()).unwrap(),
        history_before
    );
    eprintln!(
        "namespace guard: original unknown retained; fresh request/Undo/Redo Failed; paths, identities, bytes, journal and paused snapshot unchanged"
    );
    assert_eq!(std::fs::read(&b.path).unwrap(), b"b");
}
#[test]
fn m13_real_directory_and_case_only_rename_have_one_guarded_group_undo() {
    let mut f = Fixture::new();
    std::fs::create_dir(f.path.join("left/目录.one")).unwrap();
    let child = f.put("left/目录.one/inside.txt", "inside");
    let folder = platform::locate(&f.path.join("left/目录.one")).unwrap();
    let case = f.put("left/Lower.TXT", "case");
    let request = f.request(
        vec![folder.clone(), case.clone()],
        RenameRule {
            case: RenameCase::Upper,
            ..Default::default()
        },
    );
    let report = f.run(&request);
    assert!(
        report
            .items
            .iter()
            .any(|i| matches!(i.state, ItemState::Complete)),
        "{report:?}"
    );
    let after = platform::locate(&f.path.join("left/LOWER.TXT")).unwrap();
    assert_eq!(after.id, case.id);
    assert_eq!(platform::locate(&child.path).unwrap().id, child.id);
    complete(&f.undo());
    assert_eq!(platform::locate(&case.path).unwrap().id, case.id);
    let request = f.request(
        vec![folder.clone()],
        RenameRule {
            prefix: "new-".into(),
            ..Default::default()
        },
    );
    complete(&f.run(&request));
    let moved_child = platform::locate(&f.path.join("left/new-目录.one/inside.txt")).unwrap();
    assert_eq!(moved_child.id, child.id);
    complete(&f.undo());
    assert_eq!(std::fs::read(&child.path).unwrap(), b"inside");
}
#[test]
fn m13_group_undo_rejects_foreign_occupant_and_changed_data_before_any_inverse() {
    let mut f = Fixture::new();
    let a = f.put("left/a.txt", "a");
    let b = f.put("left/b.txt", "b");
    let request = f.request(
        vec![a, b],
        RenameRule {
            prefix: "x-".into(),
            ..Default::default()
        },
    );
    complete(&f.run(&request));
    std::fs::write(f.path.join("left/a.txt"), b"foreign").unwrap();
    let result = f.undo();
    assert!(matches!(result.items[0].state, ItemState::Failed(_)));
    assert!(f.path.join("left/x-a.txt").exists() && f.path.join("left/x-b.txt").exists());
    assert_eq!(
        std::fs::read(f.path.join("left/a.txt")).unwrap(),
        b"foreign"
    );
    std::fs::remove_file(f.path.join("left/a.txt")).unwrap();
    std::fs::write(f.path.join("left/x-b.txt"), b"changed").unwrap();
    let result = f.undo();
    assert!(matches!(result.items[0].state, ItemState::Failed(_)));
    assert!(f.path.join("left/x-a.txt").exists());
    assert!(!f.path.join("left/a.txt").exists());
    assert_eq!(
        std::fs::read(f.path.join("left/x-b.txt")).unwrap(),
        b"changed"
    );
}
