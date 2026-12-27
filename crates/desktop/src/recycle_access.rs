//! Permission retry must use the confirmed selection and original file IDs.
//! Localized summaries, paths and unrelated failures are not retry authority.
use fm_contracts::{FileCommand, FileReport, FileRequest, ItemState};
use fm_platform_windows::{elevation::ElevatedOp, mutations::RECYCLE_ACCESS_DENIED};

pub(super) fn retry(request: &FileRequest, report: &FileReport) -> Option<ElevatedOp> {
    let intent = &request.captured;
    if !matches!(request.command, FileCommand::Recycle)
        || !matches!(report.command, FileCommand::Recycle)
        || intent.id != report.operation
        || report.items.len() != intent.sources.len()
    {
        return None;
    }

    let denied = std::io::Error::from_raw_os_error(5).to_string();
    let mut sources = Vec::new();
    for (index, (item, captured)) in report.items.iter().zip(&intent.sources).enumerate() {
        if item.item != index || item.source.as_ref() != Some(captured)
            || matches!(item.state, ItemState::OutcomeUnknown(_) | ItemState::Cancelled)
            || matches!(item.state, ItemState::Complete) != item.source_removed
        {
            return None;
        }
        // Besides verified Shell denials, allow a native permission failure
        // before mutation (e.g. opening the source). Never match text in paths.
        if let ItemState::Failed(error) = &item.state
            && (error == RECYCLE_ACCESS_DENIED || error == &denied)
        {
            if item.undoable || item.destination.is_some() || !captured.path.is_absolute()
                || captured.path.parent().is_none() || captured.id.volume == 0 || captured.id.object == 0
            {
                return None;
            }
            sources.push(captured.clone());
        }
    }
    (!sources.is_empty()).then_some(ElevatedOp::Recycle { sources })
}

/// Keep the original journal unchanged. Report this separately confirmed
/// attempt, and refresh both directories and the bin even on a lost receipt.
pub(super) fn feedback(
    count: usize,
    result: &Result<fm_platform_windows::elevation::ElevatedOutcome, String>,
) -> (String, bool, bool) {
    use fm_settings::localization::{format, tr};
    if matches!(result, Err(error) if error == "已取消管理员授权") {
        return (tr("已取消管理员授权").into(), false, false);
    }
    if let Ok(outcome) = result
        && count > 0 && outcome.succeeded.checked_add(outcome.failed.len()) == Some(count)
    {
        if outcome.succeeded == count {
            return (format("已以管理员权限完成{label}（{} 项）",
                &[("label", tr("移入回收站").into()), ("0", count.to_string())]), true, true);
        }
        let hint = tr("operation.recycle.retry_unconfirmed");
        return (format!("{} {}/{} · {hint}", tr("已移到回收站"), outcome.succeeded, count), false, true);
    }
    (tr("operation.recycle.retry_unconfirmed").into(), false, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_contracts::{CommandOrigin, FileId, ItemReceipt, LocatedFile, OperationIntent, OperationKind};

    #[test]
    fn recycle_access_cancellation_partial_and_missing_receipts_never_report_success() {
        use fm_platform_windows::elevation::ElevatedOutcome;
        let complete = Ok(ElevatedOutcome { succeeded: 3, failed: Vec::new() });
        assert!(feedback(3, &complete).1);
        assert!(!feedback(4, &complete).1);
        let partial = Ok(ElevatedOutcome { succeeded: 2, failed: vec!["failed".into()] });
        let (message, success, refresh) = feedback(3, &partial);
        assert!(!success && refresh && message.contains("2/3"));
        let (_, success, refresh) = feedback(3, &Err("已取消管理员授权".into()));
        assert!(!success && !refresh);
        let (_, success, refresh) = feedback(3, &Err("missing".into()));
        assert!(!success && refresh);
    }

    fn batch() -> (FileRequest, FileReport) {
        let files: Vec<_> = (1..=3).map(|object| LocatedFile {
            id: FileId { volume: 13, object }, path: format!(r"C:\sample-{object}.exe").into(),
        }).collect();
        let request = FileRequest {
            schema: fm_contracts::OPERATION_SCHEMA, command: FileCommand::Recycle,
            captured: OperationIntent {
                id: 513, origin: CommandOrigin::Keyboard, kind: OperationKind::Copy,
                target: LocatedFile { id: FileId { volume: 13, object: 4 }, path: r"C:\".into() },
                sources: files.clone(),
            },
        };
        let report = FileReport {
            operation: 513, command: FileCommand::Recycle, changed: vec![], undo_depth: 0,
            items: files.into_iter().enumerate().map(|(item, file)| ItemReceipt {
                item, source: Some(file), destination: None, undoable: false, source_removed: false,
                state: ItemState::Failed(RECYCLE_ACCESS_DENIED.into()),
            }).collect(),
        };
        (request, report)
    }

    #[test]
    fn recycle_access_retry_only_denied_files_even_after_partial_success() {
        let (req, mut report) = batch();
        let op = crate::elevated_op_from_request(&req, Some(&report)).unwrap();
        assert_eq!(op, ElevatedOp::Recycle { sources: req.captured.sources.clone() });
        assert!(crate::operation_feedback_model::permanent_delete_alternative(&req, &report).is_none());
        report.items[0].state = ItemState::Complete;
        report.items[0].source_removed = true;
        report.items[0].undoable = true;
        report.items[1].state = ItemState::Failed(r"C:\access denied\0x80270021".into());
        assert_eq!(retry(&req, &report), Some(ElevatedOp::Recycle {
            sources: vec![req.captured.sources[2].clone()],
        }));
        report.items[2].state = ItemState::Skipped;
        assert_eq!(retry(&req, &report), None);
        report.items[1].state = ItemState::Failed(std::io::Error::from_raw_os_error(5).to_string());
        assert_eq!(retry(&req, &report).unwrap().item_count(), 1);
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
        reject(|r| { r.items.pop(); });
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
