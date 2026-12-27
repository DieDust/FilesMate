use super::*;
use fm_operations::{
    coordinator::{Coordinator, ExecutionScope},
    copy_control::{CopyControl, CopyPausePhase},
};
use sha2::{Digest, Sha256};
use std::{
    thread,
    time::{Duration, Instant},
};

fn request(id: u64, sources: Vec<LocatedFile>, target: LocatedFile) -> FileRequest {
    FileRequest {
        schema: OPERATION_SCHEMA,
        command: FileCommand::Transfer(OperationKind::Copy),
        captured: OperationIntent {
            id,
            origin: CommandOrigin::Menu,
            kind: OperationKind::Copy,
            sources,
            target,
        },
    }
}
fn fixture(label: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!(
        "fm-copy-pause-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&p).unwrap();
    p
}
fn digest(path: &std::path::Path) -> String {
    format!("{:x}", Sha256::digest(std::fs::read(path).unwrap()))
}
fn wait(mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !condition() {
        assert!(Instant::now() < deadline, "copy pause state timeout");
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn copy_pause_capability_and_status_are_copy_only_and_acknowledgement_driven() {
    let dummy = LocatedFile {
        id: FileId {
            volume: 1,
            object: 1,
        },
        path: "fixture".into(),
    };
    let r = request(92, vec![dummy.clone()], dummy);
    let base = crate::operation_progress::Tracker::new(&r).snapshot();
    let snap = |requested, acknowledged, resume_pending, phase| CopyPauseSnapshot {
        requested,
        acknowledged,
        resume_pending,
        phase,
        revision: 9,
    };
    for (state, status) in [
        (
            snap(true, false, false, CopyPausePhase::Preparing),
            FileProgressStatus::PauseRequested,
        ),
        (
            snap(true, true, false, CopyPausePhase::Copying),
            FileProgressStatus::Paused,
        ),
        (
            snap(false, true, true, CopyPausePhase::Copying),
            FileProgressStatus::ResumeRequested,
        ),
    ] {
        let mut p = base.clone();
        apply(&mut p, state);
        assert_eq!(p.status, status);
        assert!(p.controls.cancel.supported);
        assert!(!p.controls.pause.supported);
        assert_eq!(p.pause.acknowledged, state.acknowledged);
        assert_eq!(p.controls.resume.supported, state.requested);
    }
    let mut outside = base.clone();
    apply(
        &mut outside,
        snap(false, false, false, CopyPausePhase::OutsideCopy),
    );
    assert!(!outside.controls.pause.supported);
    assert_eq!(
        outside.controls.pause.reason,
        Some(ProgressControlUnavailable::OutsideCopyPhase)
    );
    for kind in [
        FileOperationKind::Move,
        FileOperationKind::Recycle,
        FileOperationKind::Rename,
        FileOperationKind::BatchRename,
        FileOperationKind::Undo,
        FileOperationKind::Redo,
        FileOperationKind::CreateFile,
        FileOperationKind::CreateFolder,
    ] {
        let mut p = base.clone();
        p.kind = kind;
        apply(&mut p, snap(false, false, false, CopyPausePhase::Copying));
        assert!(!p.controls.pause.supported);
        assert!(!p.controls.resume.supported);
    }
    let mut cancelling = base;
    cancelling.cancellation.requested = true;
    cancelling.status = FileProgressStatus::CancelRequested;
    cancelling.controls = ProgressControls::for_status(cancelling.status);
    apply(
        &mut cancelling,
        snap(true, true, false, CopyPausePhase::Copying),
    );
    assert_eq!(cancelling.status, FileProgressStatus::CancelRequested);
    assert!(!cancelling.controls.resume.supported);
}

#[test]
fn copy_pause_terminal_revision_and_old_contract_remain_stable() {
    let dummy = LocatedFile {
        id: FileId {
            volume: 1,
            object: 1,
        },
        path: "fixture".into(),
    };
    let r = request(92, vec![dummy.clone()], dummy);
    let mut p = crate::operation_progress::Tracker::new(&r).snapshot();
    p.status = FileProgressStatus::Succeeded;
    p.controls = ProgressControls::for_status(p.status);
    let copy = CopyControl::new();
    copy.finish();
    let revision = p.revision;
    apply(&mut p, copy.snapshot());
    assert!(p.revision > revision);
    assert_eq!(p.status, FileProgressStatus::Succeeded);
    assert!(!p.controls.pause.supported);
    let mut old = serde_json::to_value(&p).unwrap();
    old.as_object_mut().unwrap().remove("pause");
    let decoded: FileOperationProgress = serde_json::from_value(old).unwrap();
    assert_eq!(decoded.pause, ProgressPause::default());
}

#[test]
fn copy_pause_runtime_resume_and_cancel_are_nonblocking_and_preserve_bytes() {
    let root = fixture("runtime");
    for name in ["source", "done", "cancelled", "profile"] {
        std::fs::create_dir(root.join(name)).unwrap();
    }
    configure_data_directory(&root.join("profile")).unwrap();
    let src = root.join("source/large.bin");
    let data = (0..64 * 1024 * 1024)
        .map(|i| (i % 251) as u8)
        .collect::<Vec<_>>();
    std::fs::write(&src, &data).unwrap();
    let before = digest(&src);
    let mut runtime = Runtime::new();
    runtime
        .configure_operation_scope(ExecutionScope::Isolated(vec![root.clone()]))
        .unwrap();
    assert!(runtime.pause_operation(92).is_err());
    assert!(runtime.resume_operation(92).is_err());
    let mut evidence = vec![];
    for (id, dest, do_cancel) in [(9201, "done", false), (9202, "cancelled", true)] {
        let req = request(
            id,
            vec![fm_platform_windows::locate(&src).unwrap()],
            fm_platform_windows::locate(&root.join(dest)).unwrap(),
        );
        let mut prefs = fm_operations::preferences::Preferences::default();
        prefs.operations.show_progress = false;
        runtime
            .operate_request_with_preferences(req, vec![root.clone()], prefs, None)
            .unwrap();
        assert!(runtime.pause_operation(id + 100).is_err());
        assert!(runtime.resume_operation(id + 100).is_err());
        runtime.pause_operation(id).unwrap();
        wait(|| runtime.file_operation_progress().unwrap().status == FileProgressStatus::Paused);
        let paused = runtime.file_operation_progress().unwrap();
        assert!(paused.pause.acknowledged);
        assert!(!paused.indeterminate);
        assert!(!root.join(dest).join("large.bin").exists());
        let started = Instant::now();
        assert!(runtime.review_owned_history(1).is_err());
        assert!(
            runtime
                .resume_owned_history(1, vec![], root.join("missing.jsonl"))
                .is_err()
        );
        assert!(runtime.reserve_external(1, vec![], vec![]).is_err());
        let gate_micros = started.elapsed().as_micros();
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "UI operation gates blocked while paused"
        );
        thread::sleep(Duration::from_millis(30));
        let still = runtime.file_operation_progress().unwrap();
        assert_eq!(still.bytes, paused.bytes);
        assert_eq!(still.items, paused.items);
        assert_eq!(still.status, FileProgressStatus::Paused);
        if do_cancel {
            runtime.cancel_operation();
        } else {
            runtime.resume_operation(id).unwrap();
        }
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut effects = false;
        loop {
            assert!(Instant::now() < deadline, "terminal did not arrive");
            match runtime.rx.recv_timeout(Duration::from_millis(20)) {
                Ok(Event::Progress(_)) => panic!("Hidden legacy progress was emitted"),
                Ok(Event::Conflict(_)) => panic!("Owned empty target unexpectedly conflicted"),
                Ok(Event::OperationEffects(_)) => effects = true,
                Ok(Event::FileOperation { report, .. }) => {
                    assert!(effects);
                    let final_value = runtime.file_operation_progress().unwrap();
                    if do_cancel {
                        assert_eq!(final_value.status, FileProgressStatus::Cancelled);
                        assert!(final_value.cancellation.acknowledged);
                        assert!(!root.join(dest).join("large.bin").exists());
                        assert!(
                            report
                                .items
                                .iter()
                                .all(|i| matches!(i.state, ItemState::Cancelled))
                        );
                    } else {
                        assert_eq!(final_value.status, FileProgressStatus::Succeeded);
                        assert_eq!(final_value.percentage.unwrap().value, 100);
                        assert_eq!(digest(&root.join(dest).join("large.bin")), before);
                    }
                    assert!(final_value.revision > paused.revision);
                    runtime.operation_finished();
                    assert_eq!(runtime.file_operation_progress(), Some(final_value.clone()));
                    assert!(runtime.pause_operation(id).is_err());
                    assert!(runtime.resume_operation(id).is_err());
                    evidence.push(serde_json::json!({"operation":id,"paused":paused,"terminal":final_value,"uiGateMicros":gate_micros,"report":report}));
                    break;
                }
                Ok(_) | Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(e) => panic!("{e}"),
            }
        }
        assert_eq!(digest(&src), before);
    }
    std::fs::write(
        root.join("EVIDENCE.json"),
        serde_json::to_vec_pretty(&serde_json::json!({"sourceSha256":before,"events":evidence}))
            .unwrap(),
    )
    .unwrap();
    println!("Preserved runtime pause fixture: {}", root.display());
}

#[test]
fn copy_pause_coordinator_repeated_checkpoints_partial_cancel_and_tree_integrity() {
    let root = fixture("coordinator");
    for name in [
        "source",
        "resumed",
        "partial-cancel",
        "tree-target",
        "journal",
    ] {
        std::fs::create_dir(root.join(name)).unwrap();
    }
    let src = root.join("source/chunks.bin");
    // Progress is coalesced at 4 MiB or 50 ms. A fast disk can finish a
    // 4 MiB sample with only one intermediate checkpoint. Leave room for
    // three distinct partial writes without relying on timer ticks.
    const SAMPLE_BYTES: usize = 16 * 1024 * 1024;
    let data = (0..SAMPLE_BYTES)
        .map(|i| (i % 239) as u8)
        .collect::<Vec<_>>();
    std::fs::write(&src, &data).unwrap();
    let before = digest(&src);
    let mut records = vec![];
    for (id, target, cancel_at_pause) in [(9211, "resumed", false), (9212, "partial-cancel", true)]
    {
        let req = request(
            id,
            vec![fm_platform_windows::locate(&src).unwrap()],
            fm_platform_windows::locate(&root.join(target)).unwrap(),
        );
        let control = CopyControl::new();
        let cancel = Cancel::default();
        let worker_control = control.clone();
        let worker_cancel = cancel.clone();
        let fixture_root = root.clone();
        let (paused_tx, paused_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let h = thread::spawn(move || {
            let mut coordinator = Coordinator::new_for_scope(
                ExecutionScope::Isolated(vec![fixture_root.clone()]),
                &fixture_root.join(format!("journal/{id}.jsonl")),
            )
            .unwrap();
            let mut pauses = 0;
            let outcome = coordinator.run_with_preferences_controlled(
                &req,
                &Default::default(),
                None,
                &worker_cancel,
                Some(&worker_control),
                |_| {},
                |p| {
                    if let Some(OperationProgressDetail::CopyCheckpoint { completed, .. }) =
                        &p.detail
                    {
                        if *completed > 0 && *completed < SAMPLE_BYTES as u64 && pauses < 3 {
                            worker_control.request_pause().unwrap();
                            paused_tx
                                .send((*completed, thread::current().id()))
                                .unwrap();
                            pauses += 1;
                        }
                    }
                    if matches!(&p.detail, Some(OperationProgressDetail::CopyPhaseEnded)) {
                        assert!(!worker_control.snapshot().acknowledged);
                    }
                },
                |_| panic!("No conflicts are allowed in this fixture"),
            );
            done_tx.send(outcome.report).unwrap();
        });
        let mut worker_id = None;
        let mut offsets = vec![];
        let mut stage_checks = vec![];
        for _ in 0..if cancel_at_pause { 1 } else { 3 } {
            let (offset, tid) = paused_rx.recv_timeout(Duration::from_secs(10)).unwrap();
            wait(|| control.snapshot().acknowledged);
            if let Some(old) = worker_id {
                assert_eq!(old, tid);
            }
            worker_id = Some(tid);
            assert!(offsets.last().is_none_or(|previous| *previous < offset));
            offsets.push(offset);
            let files = std::fs::read_dir(root.join(target))
                .unwrap()
                .map(|e| e.unwrap().path())
                .collect::<Vec<_>>();
            assert_eq!(files.len(), 1);
            let stage = &files[0];
            assert!(
                stage
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with(".filesmate-stage-")
            );
            let staged_bytes = std::fs::metadata(stage).unwrap().len();
            assert_eq!(staged_bytes, offset);
            let stage_hash = digest(stage);
            assert!(
                std::fs::OpenOptions::new().write(true).open(&src).is_err(),
                "Paused copying must retain its deny-write source lease"
            );
            thread::sleep(Duration::from_millis(30));
            assert_eq!(std::fs::metadata(stage).unwrap().len(), offset);
            assert_eq!(digest(stage), stage_hash);
            assert_eq!(digest(&src), before);
            stage_checks.push(serde_json::json!({"offset":offset,"length":staged_bytes,"sha256":stage_hash,"stableWhilePaused":true,"sourceWriteDenied":true}));
            if cancel_at_pause {
                cancel.cancel();
                control.wake();
            } else {
                control.request_resume().unwrap();
            }
        }
        let report = done_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        h.join().unwrap();
        assert_eq!(control.snapshot().phase, CopyPausePhase::Finished);
        assert!(control.request_pause().is_err());
        assert_eq!(digest(&src), before);
        if cancel_at_pause {
            assert!(
                report
                    .items
                    .iter()
                    .all(|i| matches!(i.state, ItemState::Cancelled))
            );
            assert!(!root.join(target).join("chunks.bin").exists());
            assert_eq!(std::fs::read_dir(root.join(target)).unwrap().count(), 0);
        } else {
            assert!(
                report
                    .items
                    .iter()
                    .all(|i| matches!(i.state, ItemState::Complete))
            );
            assert_eq!(digest(&root.join(target).join("chunks.bin")), before);
        }
        let journal = std::fs::read_to_string(root.join(format!("journal/{id}.jsonl"))).unwrap();
        let terminals = journal
            .lines()
            .filter(|line| {
                serde_json::from_str::<serde_json::Value>(line)
                    .unwrap()
                    .get("event")
                    .and_then(|e| e.as_str())
                    == Some("terminal")
            })
            .count();
        assert_eq!(terminals, 1, "Pause/resume must not replay the operation");
        records.push(serde_json::json!({"operation":id,"offsets":offsets,"checkpoints":stage_checks,"sameWorker":true,"sourceLeaseDeniedWrite":true,"partialStageStable":true,"terminalRecords":terminals,"report":report}));
    }
    // Folder and empty-file cases reuse the same executor; no replacement or Undo.
    let folder = root.join("source/tree");
    std::fs::create_dir_all(folder.join("nested")).unwrap();
    std::fs::write(folder.join("empty.bin"), []).unwrap();
    std::fs::write(folder.join("nested/content.bin"), &data[..400000]).unwrap();
    let target = root.join("tree-target");
    let req = request(
        9213,
        vec![fm_platform_windows::locate(&folder).unwrap()],
        fm_platform_windows::locate(&target).unwrap(),
    );
    let control = CopyControl::new();
    control.request_pause().unwrap();
    let observer = control.clone();
    let resumer = thread::spawn(move || {
        wait(|| observer.snapshot().acknowledged);
        observer.request_resume().unwrap();
    });
    let mut paused_once = false;
    let mut coordinator = Coordinator::new_for_scope(
        ExecutionScope::Isolated(vec![root.clone()]),
        &root.join("journal/9213.jsonl"),
    )
    .unwrap();
    let outcome = coordinator.run_with_preferences_controlled(
        &req,
        &Default::default(),
        None,
        &Cancel::default(),
        Some(&control),
        |_| {},
        |p| {
            if !paused_once
                && matches!(
                    &p.detail,
                    Some(OperationProgressDetail::CopyCheckpoint { .. })
                )
            {
                paused_once = true;
            }
        },
        |_| panic!("Unexpected tree conflict"),
    );
    resumer.join().unwrap();
    assert!(paused_once);
    assert!(
        outcome
            .report
            .items
            .iter()
            .all(|i| matches!(i.state, ItemState::Complete))
    );
    assert_eq!(
        std::fs::metadata(target.join("tree/empty.bin"))
            .unwrap()
            .len(),
        0
    );
    assert_eq!(
        digest(&target.join("tree/nested/content.bin")),
        digest(&folder.join("nested/content.bin"))
    );
    std::fs::write(root.join("EVIDENCE.json"),serde_json::to_vec_pretty(&serde_json::json!({"sourceSha256":before,"cases":records,"treeAndEmptyFileVerified":true,"treeActuallyPausedAndResumed":true})).unwrap()).unwrap();
    println!("Preserved coordinator pause fixture: {}", root.display());
}
