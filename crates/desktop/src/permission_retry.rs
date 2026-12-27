//! One permission decision per submitted operation, bound to its exact receipts.
//! A displayed message, affected path, or the name of a missing file is never
//! sufficient authority to start another operation.
use fm_contracts::{FileCommand, FileReport, FileRequest, ItemState, OperationKind};
use fm_operations::coordinator::permission_history::{self, PermissionUpdate};
use fm_platform_windows::elevation::{ElevatedOp, ElevatedOutcome};

pub(super) struct Completion {
    pub result: Result<ElevatedOutcome, String>,
    pub history: Option<PermissionUpdate>,
    pub saved: bool,
}

impl Completion {
    pub fn settle(
        id: u64,
        op: &ElevatedOp,
        mut result: Result<ElevatedOutcome, String>,
        start: std::time::SystemTime,
        record: impl FnOnce(&PermissionUpdate) -> bool,
    ) -> Self {
        let history = PermissionUpdate::resolve(id, op, &mut result, start);
        let saved = history.as_ref().is_none_or(record);
        Self {
            result,
            history,
            saved,
        }
    }
}

pub(super) fn retry(request: &FileRequest, report: &FileReport) -> Option<ElevatedOp> {
    use FileCommand::{DeletePermanent, Recycle, Transfer};
    let intent = &request.captured;
    let copy = match (&request.command, &report.command) {
        (Transfer(a), Transfer(b)) if a == b => *a == OperationKind::Copy,
        (Recycle, Recycle) | (DeletePermanent, DeletePermanent) => false,
        _ => return None,
    };
    if request.schema != fm_contracts::OPERATION_SCHEMA
        || intent.id != report.operation
        || report.items.len() != intent.sources.len()
    {
        return None;
    }

    let mut sources = Vec::new();
    for (index, (item, captured)) in report.items.iter().zip(&intent.sources).enumerate() {
        if item.item != index
            || item.source.as_ref() != Some(captured)
            || matches!(
                item.state,
                ItemState::OutcomeUnknown(_) | ItemState::Cancelled
            )
            || (matches!(item.state, ItemState::Complete) && !copy) != item.source_removed
        {
            return None;
        }
        if permission_history::denied(item, &request.command) {
            // A published destination or rollback receipt means this is no
            // longer an untouched item. Do not repeat a partially committed move.
            if item.undoable || item.destination.is_some() {
                return None;
            }
            sources.push(captured.clone());
        }
    }
    let op = match request.command {
        Transfer(OperationKind::Copy) => ElevatedOp::Copy {
            sources,
            target_dir: intent.target.clone(),
        },
        Transfer(OperationKind::Move) => ElevatedOp::Move {
            sources,
            target_dir: intent.target.clone(),
        },
        Recycle => ElevatedOp::Recycle { sources },
        DeletePermanent => ElevatedOp::DeletePermanent { sources },
        _ => return None,
    };
    op.valid_capture().then_some(op)
}

/// Only a complete worker receipt can settle this attempt. A lost receipt
/// requires a refresh, never automatic resubmission.
pub(super) fn feedback(
    label: &'static str,
    count: usize,
    result: &Result<fm_platform_windows::elevation::ElevatedOutcome, String>,
) -> (String, bool, bool) {
    use fm_settings::localization::{format, tr};
    match result {
        Err(error) if error == "已取消管理员授权" => {
            (tr("已取消管理员授权").into(), false, false)
        }
        Err(error) if error == "operation.permission.unavailable" => {
            (tr("operation.permission.unavailable").into(), false, false)
        }
        Ok(outcome)
            if count > 0 && outcome.succeeded.checked_add(outcome.failed.len()) == Some(count) =>
        {
            if outcome.succeeded == count {
                (
                    format(
                        "已以管理员权限完成{label}（{} 项）",
                        &[("label", tr(label).into()), ("0", count.to_string())],
                    ),
                    true,
                    true,
                )
            } else {
                let hint = tr(if label == "移入回收站" {
                    "operation.recycle.retry_unconfirmed"
                } else {
                    "operation.permission.unconfirmed"
                });
                (
                    format!("{} {}/{} · {hint}", tr(label), outcome.succeeded, count),
                    false,
                    true,
                )
            }
        }
        _ => (tr("operation.permission.unconfirmed").into(), false, true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_contracts::{
        CommandOrigin, FileId, ItemReceipt, LocatedFile, OperationIntent, OperationKind,
    };
    use fm_platform_windows::mutations::{FILE_ACCESS_DENIED, RECYCLE_ACCESS_DENIED};

    #[test]
    fn recycle_access_cancellation_partial_and_missing_receipts_never_report_success() {
        use fm_platform_windows::elevation::ElevatedOutcome;
        let complete = Ok(ElevatedOutcome {
            succeeded: 3,
            failed: Vec::new(),
        });
        assert!(feedback("移入回收站", 3, &complete).1);
        assert!(!feedback("移入回收站", 4, &complete).1);
        let partial = Ok(ElevatedOutcome {
            succeeded: 2,
            failed: vec!["failed".into()],
        });
        let (message, success, refresh) = feedback("移入回收站", 3, &partial);
        assert!(!success && refresh && message.contains("2/3"));
        let (_, success, refresh) = feedback("移入回收站", 3, &Err("已取消管理员授权".into()));
        assert!(!success && !refresh);
        let (_, success, refresh) = feedback("移入回收站", 3, &Err("missing".into()));
        assert!(!success && refresh);
    }

    fn batch() -> (FileRequest, FileReport) {
        let files: Vec<_> = (1..=3)
            .map(|object| LocatedFile {
                id: FileId { volume: 13, object },
                path: format!(r"C:\sample-{object}.exe").into(),
            })
            .collect();
        let request = FileRequest {
            schema: fm_contracts::OPERATION_SCHEMA,
            command: FileCommand::Recycle,
            captured: OperationIntent {
                id: 513,
                origin: CommandOrigin::Keyboard,
                kind: OperationKind::Copy,
                target: LocatedFile {
                    id: FileId {
                        volume: 13,
                        object: 4,
                    },
                    path: r"C:\".into(),
                },
                sources: files.clone(),
            },
        };
        let report = FileReport {
            operation: 513,
            command: FileCommand::Recycle,
            changed: vec![],
            undo_depth: 0,
            items: files
                .into_iter()
                .enumerate()
                .map(|(item, file)| ItemReceipt {
                    item,
                    source: Some(file),
                    destination: None,
                    undoable: false,
                    source_removed: false,
                    state: ItemState::Failed(RECYCLE_ACCESS_DENIED.into()),
                })
                .collect(),
        };
        (request, report)
    }

    #[test]
    fn permission_retry_banner_and_history_use_the_same_verified_result() {
        let (req, report) = batch();
        let op = retry(&req, &report).unwrap();
        let mut snapshot = fm_operations::coordinator::history::HistorySnapshot {
            recent: vec![fm_operations::coordinator::history::HistoryEntry {
                recorded_at_ms: Some(17),
                direction: None,
                relocations: vec![],
                report,
            }],
            undo: vec![],
            redo: vec![],
            preserved: vec![],
            can_undo: false,
            can_redo: false,
            retained_bytes: 0,
            outcome_unknown: false,
            next_operation_id: Some(514),
            completed_move: None,
            shell_recovery: vec![],
            checks: Default::default(),
        };
        let mut recorded = false;
        let completion = Completion::settle(
            req.captured.id,
            &op,
            Ok(ElevatedOutcome {
                succeeded: 3,
                failed: vec![],
            }),
            std::time::SystemTime::now(),
            |_| {
                recorded = true;
                true
            },
        );
        assert!(recorded && completion.saved);
        assert!(feedback(op.action_label(), 3, &completion.result).1);
        assert!(completion.history.unwrap().update_view(&mut snapshot));
        assert_eq!(snapshot.recent.len(), 1);
        assert!(snapshot.recent[0].report.items.iter().all(|item| matches!(
            item.state,
            ItemState::Complete
        ) && item.source_removed
            && !item.undoable
            && crate::operation_feedback_model::file_failure(item).is_none()));
        let cancelled = Completion::settle(
            req.captured.id,
            &op,
            Err("已取消管理员授权".into()),
            std::time::SystemTime::now(),
            |_| panic!("cancellation must not commit a result"),
        );
        assert!(cancelled.history.is_none());
    }

    #[test]
    fn recycle_access_retry_only_denied_files_even_after_partial_success() {
        let (req, mut report) = batch();
        let op = crate::elevated_op_from_request(&req, Some(&report)).unwrap();
        assert_eq!(
            op,
            ElevatedOp::Recycle {
                sources: req.captured.sources.clone()
            }
        );
        assert!(
            crate::operation_feedback_model::permanent_delete_alternative(&req, &report).is_none()
        );
        report.items[0].state = ItemState::Complete;
        report.items[0].source_removed = true;
        report.items[0].undoable = true;
        report.items[1].state = ItemState::Failed(r"C:\access denied\0x80270021".into());
        assert_eq!(
            retry(&req, &report),
            Some(ElevatedOp::Recycle {
                sources: vec![req.captured.sources[2].clone()],
            })
        );
        report.items[2].state = ItemState::Skipped;
        assert_eq!(retry(&req, &report), None);
        report.items[1].state = ItemState::Failed(FILE_ACCESS_DENIED.into());
        assert_eq!(retry(&req, &report).unwrap().item_count(), 1);
    }

    #[test]
    fn permission_retry_one_batch_only_for_matching_untouched_denials() {
        for cmd in [
            FileCommand::Transfer(OperationKind::Copy),
            FileCommand::Transfer(OperationKind::Move),
            FileCommand::DeletePermanent,
            FileCommand::Recycle,
        ] {
            let (mut req, mut report) = batch();
            req.command = cmd.clone();
            report.command = cmd.clone();
            for item in &mut report.items {
                item.state = ItemState::Failed(FILE_ACCESS_DENIED.into());
            }
            let all = crate::elevated_op_from_request(&req, Some(&report)).unwrap();
            assert_eq!(all.batch().unwrap(), req.captured.sources);
            assert_eq!(all.item_count(), 3);
            assert!(matches!(
                (&cmd, &all),
                (
                    FileCommand::Transfer(OperationKind::Copy),
                    ElevatedOp::Copy { .. }
                ) | (
                    FileCommand::Transfer(OperationKind::Move),
                    ElevatedOp::Move { .. }
                ) | (
                    FileCommand::DeletePermanent,
                    ElevatedOp::DeletePermanent { .. }
                ) | (FileCommand::Recycle, ElevatedOp::Recycle { .. })
            ));
            report.items[0].state = ItemState::Complete;
            report.items[0].source_removed =
                !matches!(cmd, FileCommand::Transfer(OperationKind::Copy));
            report.items[1].state = ItemState::Failed(r"C:\permission denied\0x80270021".into());
            assert_eq!(
                retry(&req, &report).unwrap().batch().unwrap(),
                &req.captured.sources[2..]
            );
            report.items[2].undoable = true;
            assert!(retry(&req, &report).is_none());
            report.items[2].undoable = false;
            report.items[2].state = ItemState::Skipped;
            assert!(retry(&req, &report).is_none());
            report.items[2].state = ItemState::Failed(FILE_ACCESS_DENIED.into());
            report.command = FileCommand::Undo;
            assert!(retry(&req, &report).is_none());
            assert!(crate::elevated_op_from_request(&req, None).is_none());
        }
    }

    #[test]
    fn permission_retry_never_converts_a_recycle_denial_to_permanent_delete() {
        let (mut req, mut report) = batch();
        req.command = FileCommand::DeletePermanent;
        assert!(retry(&req, &report).is_none());
        report.command = FileCommand::DeletePermanent;
        assert!(retry(&req, &report).is_none());
        report.items[0].state = ItemState::Failed(FILE_ACCESS_DENIED.into());
        req.captured.sources[0].path = r"\\server\share\file".into();
        report.items[0].source = Some(req.captured.sources[0].clone());
        assert!(retry(&req, &report).is_none());
    }

    #[test]
    fn recycle_access_retry_rejects_mismatched_or_uncertain_batches() {
        let (req, original) = batch();
        let reject = |change: fn(&mut FileReport)| {
            let mut report = original.clone();
            change(&mut report);
            assert!(crate::elevated_op_from_request(&req, Some(&report)).is_none());
        };
        reject(|r| r.operation += 1);
        reject(|r| r.command = FileCommand::DeletePermanent);
        reject(|r| {
            r.items.pop();
        });
        reject(|r| r.items.swap(0, 2));
        reject(|r| r.items[1].source.as_mut().unwrap().id.object += 1);
        reject(|r| r.items[1].source = None);
        reject(|r| r.items[1].source_removed = true);
        reject(|r| r.items[1].destination = r.items[1].source.clone());
        reject(|r| r.items[1].undoable = true);
        reject(|r| r.items[1].state = ItemState::Cancelled);
        reject(|r| r.items[1].state = ItemState::OutcomeUnknown(RECYCLE_ACCESS_DENIED.into()));
        assert!(crate::elevated_op_from_request(&req, None).is_none());
    }
}
