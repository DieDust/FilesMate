//! Single approved copy/move batch. Use the same capture leases, staging,
//! collision checks, NTFS security descriptors and verified source retirement
//! as an ordinary operation. Never open the unelevated user's history for write.
use super::*;
use platform::elevation::ElevatedOutcome;

/// Entry point injected into the one-shot Windows worker by the desktop host.
pub fn run_permission_transfer(
    kind: OperationKind,
    sources: &[LocatedFile],
    target: &LocatedFile,
) -> ElevatedOutcome {
    let refused = || ElevatedOutcome {
        succeeded: 0,
        failed: sources
            .iter()
            .map(|s| s.path.display().to_string())
            .collect(),
    };
    if sources.is_empty()
        || sources.len() > DIRECTORY_OPERATION_LIMIT
        || !source_snapshot::local_fixed_path(&target.path)
        || sources
            .iter()
            .any(|s| !source_snapshot::local_fixed_path(&s.path))
    {
        return refused();
    }
    // The helper owns only a new, private, delete-on-close journal. Receipts
    // in a more privileged process must never become ordinary Undo authority.
    const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
    let seq = IDS.fetch_add(1, Ordering::Relaxed);
    let journal =
        std::env::temp_dir().join(format!("fm-permission-{}-{seq}.jsonl", std::process::id()));
    let Ok(mut worker) =
        Coordinator::create_journal(Vec::new(), true, &journal, FILE_FLAG_DELETE_ON_CLOSE)
    else {
        return refused();
    };
    transfer(&mut worker, kind, sources, target)
}

pub(super) fn transfer(
    worker: &mut Coordinator,
    kind: OperationKind,
    sources: &[LocatedFile],
    target: &LocatedFile,
) -> ElevatedOutcome {
    let request = FileRequest {
        schema: OPERATION_SCHEMA,
        command: FileCommand::Transfer(kind),
        captured: OperationIntent {
            id: IDS.fetch_add(1, Ordering::Relaxed),
            origin: CommandOrigin::Menu,
            kind,
            sources: sources.to_vec(),
            target: target.clone(),
        },
    };
    // A name occupied before or during UAC is never approval to replace it.
    let report = worker.run(
        &request,
        &Cancel::default(),
        |_| {},
        |_| ConflictChoice::Skip,
    );
    let mut out = ElevatedOutcome::default();
    let complete = !worker.uncertain && report.items.len() == sources.len();
    for (i, source) in sources.iter().enumerate() {
        let ok = complete
            && report.items.get(i).is_some_and(|item| {
                item.item == i
                    && item.source.as_ref() == Some(source)
                    && matches!(item.state, ItemState::Complete)
                    && item.source_removed == (kind == OperationKind::Move)
                    && item.destination.as_ref().is_some_and(|dest| {
                        dest.path.parent() == Some(target.path.as_path())
                            && platform::verify(dest).is_ok()
                    })
                    && match kind {
                        OperationKind::Copy => platform::verify(source).is_ok(),
                        OperationKind::Move => matches!(fs::symlink_metadata(&source.path),
                        Err(e) if e.kind() == io::ErrorKind::NotFound),
                    }
            });
        if ok {
            out.succeeded += 1;
        } else {
            out.failed.push(source.path.display().to_string());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use platform::elevation::{ElevatedOp, dispatch_authorized};

    #[test]
    fn permission_retry_transfer_batch_uses_verified_worker_and_skips_collisions() {
        let root = std::env::temp_dir().join(format!(
            "fm-permission-transfer-{}-{}",
            std::process::id(),
            IDS.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        let src = root.join("from");
        let dst = root.join("to");
        fs::create_dir(&src).unwrap();
        fs::create_dir(&dst).unwrap();
        let target_dir = platform::locate(&dst).unwrap();
        let sources: Vec<_> = ["one.txt", "two.txt", "three.txt"]
            .into_iter()
            .map(|name| {
                let p = src.join(name);
                fs::write(&p, name).unwrap();
                platform::locate(&p).unwrap()
            })
            .collect();
        fs::write(dst.join("two.txt"), "keep me").unwrap();
        let batch = ElevatedOp::Copy {
            sources: sources.clone(),
            target_dir: target_dir.clone(),
        };
        let copied = dispatch_authorized(&batch, run_permission_transfer);
        assert_eq!(copied.succeeded, 2, "{copied:?}");
        assert_eq!(copied.failed, [sources[1].path.display().to_string()]);
        for source in &sources {
            platform::verify(source).unwrap();
        }
        assert_eq!(fs::read(dst.join("three.txt")).unwrap(), b"three.txt");
        assert_eq!(fs::read(dst.join("two.txt")).unwrap(), b"keep me");
        fs::remove_file(dst.join("one.txt")).unwrap();
        let batch = ElevatedOp::Move {
            sources: sources.clone(),
            target_dir: target_dir.clone(),
        };
        let moved = dispatch_authorized(&batch, run_permission_transfer);
        assert_eq!(moved.succeeded, 1, "{moved:?}");
        assert_eq!(moved.failed.len(), 2);
        assert_eq!(fs::read(dst.join("one.txt")).unwrap(), b"one.txt");
        assert_eq!(fs::read(dst.join("two.txt")).unwrap(), b"keep me");
        assert!(!src.join("one.txt").exists());
        assert!(src.join("two.txt").exists());
        fs::rename(&dst, root.join("previous")).unwrap();
        fs::create_dir(&dst).unwrap();
        let changed = run_permission_transfer(OperationKind::Move, &sources[1..], &target_dir);
        assert_eq!(changed.succeeded, 0);
        assert_eq!(fs::read_dir(&dst).unwrap().count(), 0);
        fs::rename(src.join("two.txt"), src.join("original")).unwrap();
        fs::write(src.join("two.txt"), "different file").unwrap();
        let replaced = run_permission_transfer(
            OperationKind::Move,
            &sources[1..2],
            &platform::locate(&dst).unwrap(),
        );
        assert_eq!(replaced.succeeded, 0);
        assert_eq!(fs::read(src.join("two.txt")).unwrap(), b"different file");
        assert_eq!(fs::read_dir(&dst).unwrap().count(), 0);
        assert_eq!(
            root.canonicalize().unwrap().parent(),
            Some(std::env::temp_dir().canonicalize().unwrap().as_path())
        );
        fs::remove_dir_all(root).unwrap();
    }
}
