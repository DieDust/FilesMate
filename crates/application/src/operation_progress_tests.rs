use super::*;
use std::path::PathBuf;

fn file(n: u64, name: &str) -> LocatedFile {
    LocatedFile {
        id: FileId {
            volume: 1,
            object: n,
        },
        path: PathBuf::from(name),
    }
}
fn request(command: FileCommand, count: usize) -> FileRequest {
    FileRequest {
        schema: OPERATION_SCHEMA,
        command,
        captured: OperationIntent {
            id: 91,
            origin: CommandOrigin::Menu,
            kind: OperationKind::Copy,
            sources: (0..count)
                .map(|i| file(i as u64 + 1, &format!("source/资料{i}.txt")))
                .collect(),
            target: file(900, "target/目录"),
        },
    }
}
fn send(t: &mut Tracker, detail: OperationProgressDetail) {
    t.observe(&OperationProgress {
        operation: 91,
        completed_bytes: 0,
        total_bytes: 0,
        phase: "test".into(),
        detail: Some(detail),
    });
}
fn start(t: &mut Tracker, index: usize, total: usize) {
    send(t, OperationProgressDetail::ItemStarted { index, total });
}
fn bytes(t: &mut Tracker, completed: u64, total: Option<u64>) {
    send(t, OperationProgressDetail::Bytes { completed, total });
}
fn receipt(r: &FileRequest, item: usize, state: ItemState) -> ItemReceipt {
    ItemReceipt {
        item,
        source: r.captured.sources.get(item).cloned(),
        destination: Some(file(100 + item as u64, "target/文件.txt")),
        state,
        source_removed: false,
        undoable: false,
    }
}
fn report(r: &FileRequest, states: Vec<ItemState>) -> FileReport {
    FileReport {
        operation: r.captured.id,
        command: r.command.clone(),
        items: states
            .into_iter()
            .enumerate()
            .map(|(i, s)| receipt(r, i, s))
            .collect(),
        undo_depth: 0,
        changed: vec![],
    }
}

#[test]
fn progress_data_unknown_zero_and_capped_byte_totals() {
    let r = request(FileCommand::Transfer(OperationKind::Copy), 1);
    let mut t = Tracker::new(&r);
    assert!(t.snapshot().indeterminate);
    assert_eq!(t.snapshot().bytes.unwrap().total, None);
    start(&mut t, 0, 1);
    bytes(&mut t, 5, None);
    assert_eq!(t.snapshot().percentage, None);
    bytes(&mut t, 50, Some(100));
    assert_eq!(
        t.snapshot().percentage,
        Some(ProgressPercentage {
            value: 50,
            basis: ProgressBasis::Bytes
        })
    );
    bytes(&mut t, 100, Some(100));
    assert_eq!(t.snapshot().percentage.unwrap().value, 99);
    t.finish(&report(&r, vec![ItemState::Complete]));
    assert_eq!(t.snapshot().percentage.unwrap().value, 100);
    let mut zero = Tracker::new(&r);
    start(&mut zero, 0, 1);
    bytes(&mut zero, 0, Some(0));
    assert_eq!(zero.snapshot().bytes.unwrap().total, Some(0));
    assert!(zero.snapshot().indeterminate);
    zero.finish(&report(&r, vec![ItemState::Complete]));
    assert_eq!(zero.snapshot().percentage.unwrap().value, 100);
}

#[test]
fn progress_data_multi_item_bytes_require_every_total_and_do_not_reset() {
    let r = request(FileCommand::Transfer(OperationKind::Copy), 2);
    let mut t = Tracker::new(&r);
    start(&mut t, 0, 2);
    bytes(&mut t, 100, Some(100));
    send(
        &mut t,
        OperationProgressDetail::ItemFinished {
            receipt: receipt(&r, 0, ItemState::Complete),
        },
    );
    assert_eq!(t.snapshot().items.completed, 1);
    assert_eq!(t.snapshot().bytes.unwrap().total, None);
    start(&mut t, 1, 2);
    assert_eq!(t.snapshot().source, Some(r.captured.sources[1].clone()));
    bytes(&mut t, 50, Some(300));
    let s = t.snapshot();
    assert_eq!(
        s.bytes.unwrap(),
        ProgressCounter {
            completed: 150,
            total: Some(400),
            overflowed: false
        }
    );
    assert_eq!(s.percentage.unwrap().value, 37);
    assert_eq!(s.current_bytes.unwrap().completed, 50);
    bytes(&mut t, 25, Some(300));
    assert_eq!(t.snapshot().bytes.unwrap().completed, 150);
}

#[test]
fn progress_data_cancellation_request_is_sticky_and_not_terminal_acknowledgement() {
    let r = request(FileCommand::Transfer(OperationKind::Copy), 2);
    let mut t = Tracker::new(&r);
    t.request_cancel();
    start(&mut t, 0, 2);
    bytes(&mut t, 5, Some(10));
    let s = t.snapshot();
    assert_eq!(s.status, FileProgressStatus::CancelRequested);
    assert!(s.cancellation.requested);
    assert!(!s.cancellation.acknowledged);
    assert_eq!(
        s.controls.cancel.reason,
        Some(ProgressControlUnavailable::CancellationPending)
    );
    t.finish(&report(&r, vec![ItemState::Complete, ItemState::Cancelled]));
    let s = t.snapshot();
    assert_eq!(s.status, FileProgressStatus::Cancelled);
    assert!(s.cancellation.acknowledged);
    assert_eq!(s.items.completed, 1);
    assert_eq!(s.items.cancelled, 1);
    assert_eq!(s.percentage, None);
    assert!(!s.indeterminate);
    // A late request can lose the race to a successful durable terminal.
    let mut late = Tracker::new(&r);
    late.request_cancel();
    late.finish(&report(&r, vec![ItemState::Complete, ItemState::Complete]));
    assert_eq!(late.snapshot().status, FileProgressStatus::Succeeded);
    assert!(!late.snapshot().cancellation.acknowledged);
}

#[test]
fn progress_data_conflicts_paths_and_control_capabilities() {
    let r = request(FileCommand::Transfer(OperationKind::Copy), 1);
    let mut t = Tracker::new(&r);
    t.conflict(&FileConflict {
        operation: 91,
        item: 0,
        source: r.captured.sources[0].clone(),
        existing: file(100, "target/已存在.txt"),
        directory: false,
        comparison: None,
        roster: Default::default(),
    });
    let s = t.snapshot();
    assert_eq!(s.status, FileProgressStatus::WaitingForConflict);
    assert!(!s.indeterminate);
    assert_eq!(
        s.current_destination,
        Some(PathBuf::from("target/已存在.txt"))
    );
    assert_eq!(s.target, Some(r.captured.target.clone()));
    assert!(s.controls.cancel.supported);
    assert!(!s.controls.pause.supported);
    assert!(!s.controls.resume.supported);
    assert_eq!(
        s.controls.pause.reason,
        Some(ProgressControlUnavailable::NoResumableCheckpoint)
    );
    send(
        &mut t,
        OperationProgressDetail::Destination {
            path: PathBuf::from("target/保留两者.txt"),
        },
    );
    assert_eq!(t.snapshot().status, FileProgressStatus::Running);
    let recycle = Tracker::new(&request(FileCommand::Recycle, 1)).snapshot();
    assert_eq!(recycle.target_kind, ProgressTargetKind::SystemRecycleBin);
    assert_eq!(recycle.target, None);
    let history = Tracker::new(&request(FileCommand::Undo, 0)).snapshot();
    assert_eq!(history.target_kind, ProgressTargetKind::Unknown);
    assert_eq!(history.items.total, None);
}

#[test]
fn progress_data_terminal_receipts_keep_skipped_failed_cancelled_and_unknown_distinct() {
    let r = request(FileCommand::Transfer(OperationKind::Copy), 5);
    let mut t = Tracker::new(&r);
    t.finish(&report(
        &r,
        vec![
            ItemState::Complete,
            ItemState::Skipped,
            ItemState::Cancelled,
            ItemState::Failed("failure".into()),
            ItemState::OutcomeUnknown("inspect receipt".into()),
        ],
    ));
    let s = t.snapshot();
    assert_eq!(s.status, FileProgressStatus::OutcomeUnknown);
    assert_eq!(
        s.items,
        ProgressItems {
            total: Some(5),
            completed: 1,
            skipped: 1,
            cancelled: 1,
            failed: 1,
            outcome_unknown: 1
        }
    );
    assert_eq!(s.errors, vec!["failure", "inspect receipt"]);
    assert_eq!(s.percentage, None);
    let one = request(FileCommand::Transfer(OperationKind::Move), 1);
    for (state, status) in [
        (ItemState::Skipped, FileProgressStatus::CompletedWithIssues),
        (ItemState::Failed("x".into()), FileProgressStatus::Failed),
    ] {
        let mut t = Tracker::new(&one);
        t.finish(&report(&one, vec![state]));
        assert_eq!(t.snapshot().status, status);
        assert_eq!(t.snapshot().percentage, None);
    }
}

#[test]
fn progress_data_stale_operations_and_post_terminal_updates_are_ignored() {
    let r = request(FileCommand::Transfer(OperationKind::Copy), 1);
    let mut t = Tracker::new(&r);
    let before = t.snapshot();
    t.observe(&OperationProgress {
        operation: 999,
        completed_bytes: 1,
        total_bytes: 1,
        phase: "stale".into(),
        detail: None,
    });
    let mut wrong = report(&r, vec![ItemState::Complete]);
    wrong.operation = 999;
    t.finish(&wrong);
    assert_eq!(t.snapshot(), before);
    t.finish(&report(&r, vec![ItemState::Complete]));
    let terminal = t.snapshot();
    start(&mut t, 0, 1);
    t.request_cancel();
    t.fail_start("late".into());
    assert_eq!(t.snapshot(), terminal);
}

#[test]
fn progress_data_steps_and_legacy_numbers_are_never_counted_as_bytes() {
    let r = request(FileCommand::Undo, 0);
    let mut t = Tracker::new(&r);
    t.observe(&OperationProgress {
        operation: 91,
        completed_bytes: 100,
        total_bytes: 200,
        phase: "undo".into(),
        detail: None,
    });
    assert_eq!(t.snapshot().bytes, None);
    assert_eq!(t.snapshot().percentage, None);
    send(
        &mut t,
        OperationProgressDetail::Steps {
            completed: 2,
            total: 4,
            source: Some(file(1, "source/历史.txt")),
        },
    );
    let s = t.snapshot();
    assert_eq!(
        s.percentage,
        Some(ProgressPercentage {
            value: 50,
            basis: ProgressBasis::Steps
        })
    );
    assert_eq!(s.bytes, None);
    assert!(s.source.is_some());
    t.finish(&report(&r, vec![ItemState::Complete]));
    assert_eq!(t.snapshot().items.total, Some(1));
    assert_eq!(t.snapshot().status, FileProgressStatus::Succeeded);
}

#[test]
fn progress_data_overflow_or_invalid_metrics_never_fabricate_percentage_or_receipt_failure() {
    let r = request(FileCommand::Transfer(OperationKind::Copy), 2);
    let mut t = Tracker::new(&r);
    start(&mut t, 0, 2);
    bytes(&mut t, u64::MAX, Some(u64::MAX));
    start(&mut t, 1, 2);
    bytes(&mut t, 1, Some(1));
    assert!(t.snapshot().bytes.unwrap().overflowed);
    assert_eq!(t.snapshot().percentage, None);
    let r = request(FileCommand::Transfer(OperationKind::Copy), 1);
    let mut t = Tracker::new(&r);
    start(&mut t, 0, 1);
    bytes(&mut t, 20, Some(10));
    assert!(!t.snapshot().counters_reliable);
    t.finish(&report(&r, vec![ItemState::Complete]));
    assert_eq!(t.snapshot().status, FileProgressStatus::Succeeded);
    assert_eq!(t.snapshot().percentage, None);
}

#[test]
fn progress_data_incomplete_or_duplicate_receipt_sets_never_claim_success() {
    let r = request(FileCommand::Transfer(OperationKind::Copy), 2);
    for mut report in [
        report(&r, vec![ItemState::Complete]),
        report(&r, vec![ItemState::Complete, ItemState::Complete]),
    ] {
        if report.items.len() == 2 {
            report.items[1].item = 0;
        }
        let mut t = Tracker::new(&r);
        t.finish(&report);
        assert_eq!(t.snapshot().status, FileProgressStatus::CompletedWithIssues);
        assert_eq!(t.snapshot().percentage, None);
    }
    let mut t = Tracker::new(&r);
    let mut mismatched = report(&r, vec![ItemState::Complete, ItemState::Complete]);
    mismatched.command = FileCommand::Undo;
    t.finish(&mismatched);
    assert_eq!(t.snapshot().status, FileProgressStatus::OutcomeUnknown);
}

#[test]
fn progress_data_contract_roundtrips_unicode_and_reads_legacy_progress_json() {
    let r = request(FileCommand::Transfer(OperationKind::Copy), 1);
    let mut t = Tracker::new(&r);
    start(&mut t, 0, 1);
    send(
        &mut t,
        OperationProgressDetail::Destination {
            path: PathBuf::from("target/中文 📄.txt"),
        },
    );
    let s = t.snapshot();
    assert_eq!(
        serde_json::from_slice::<FileOperationProgress>(&serde_json::to_vec(&s).unwrap()).unwrap(),
        s
    );
    let legacy: OperationProgress = serde_json::from_str(
        r#"{"operation":91,"completed_bytes":1,"total_bytes":2,"phase":"copy"}"#,
    )
    .unwrap();
    assert!(legacy.detail.is_none());
    let encoded = serde_json::to_value(legacy).unwrap();
    assert!(encoded.get("detail").is_none());
}

#[test]
fn progress_data_worker_start_failure_is_terminal_without_completed_items() {
    let mut t = Tracker::new(&request(FileCommand::Transfer(OperationKind::Copy), 1));
    t.fail_start("thread creation failed".into());
    let s = t.snapshot();
    assert_eq!(s.status, FileProgressStatus::Failed);
    assert_eq!(s.items.completed, 0);
    assert_eq!(s.percentage, None);
    assert_eq!(
        s.controls.cancel.reason,
        Some(ProgressControlUnavailable::Terminal)
    );
}
