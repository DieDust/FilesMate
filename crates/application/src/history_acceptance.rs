#[cfg(test)]
mod tests {
    use fm_contracts::*;
    use fm_operations::coordinator::Coordinator;
    use std::{fs, path::PathBuf};

    fn request(id: u64, root: &PathBuf, sources: Vec<LocatedFile>, prefix: &str) -> FileRequest {
        let rule = RenameRule {
            prefix: prefix.into(),
            ..Default::default()
        };
        let targets = fm_operations::batch::preview(&sources, rule.clone(), &Cancel::default())
            .unwrap()
            .targets;
        FileRequest {
            schema: OPERATION_SCHEMA,
            command: FileCommand::BatchRename { rule, targets },
            captured: OperationIntent {
                id,
                origin: CommandOrigin::Keyboard,
                kind: OperationKind::Move,
                sources,
                target: fm_platform_windows::locate(root).unwrap(),
            },
        }
    }
    #[test]
    fn history_namespace_guard_preserves_all_file_identities_and_bytes_after_unknown() {
        let root =
            std::env::temp_dir().join(format!("fm-app-history-guard-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("a.txt"), b"a").unwrap();
        fs::write(root.join("b.txt"), b"b").unwrap();
        let a = fm_platform_windows::locate(&root.join("a.txt")).unwrap();
        let b = fm_platform_windows::locate(&root.join("b.txt")).unwrap();
        let first = request(700, &root, vec![a.clone(), b.clone()], "first-");
        let mut coordinator =
            Coordinator::new(vec![root.clone()], &root.join("journal.jsonl")).unwrap();
        let cancel = Cancel::default();
        let signal = cancel.clone();
        let result = coordinator.run(
            &first,
            &cancel,
            |p| {
                if p.phase == "batch-stage" && p.completed_bytes == 1 {
                    fs::write(&a.path, b"foreign").unwrap();
                    signal.cancel();
                }
            },
            |_| ConflictChoice::Cancel,
        );
        assert!(
            result
                .items
                .iter()
                .all(|i| matches!(i.state, ItemState::OutcomeUnknown(_)))
        );
        assert!(coordinator.history_snapshot().outcome_unknown);
        let state = |path: &PathBuf| {
            let mut values = fs::read_dir(path)
                .unwrap()
                .map(|e| {
                    let p = e.unwrap().path();
                    (
                        p.clone(),
                        fm_platform_windows::locate(&p).unwrap().id,
                        fs::read(&p).unwrap(),
                    )
                })
                .collect::<Vec<_>>();
            values.sort_by(|a, b| a.0.cmp(&b.0));
            values
        };
        let before = state(&root);
        let paused_snapshot = format!("{:?}", coordinator.history_snapshot());
        assert!(coordinator.history_snapshot().outcome_unknown);
        let blocked = coordinator.run(
            &request(701, &root, vec![b], "second-"),
            &Cancel::default(),
            |_| {},
            |_| ConflictChoice::Cancel,
        );
        assert!(
            blocked
                .items
                .iter()
                .all(|i| matches!(i.state, ItemState::Failed(_)))
        );
        assert_eq!(state(&root), before);
        assert_eq!(
            format!("{:?}", coordinator.history_snapshot()),
            paused_snapshot
        );
        assert!(!root.join("second-b.txt").exists());
        assert!(!coordinator.history_snapshot().can_undo);
        assert!(!coordinator.history_snapshot().can_redo);
        eprintln!("retained isolated uncertain fixture: {}", root.display());
    }
}
