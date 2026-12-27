//! A sharing conflict is a decision for the local user, never a background retry.
use super::*;
use fm_settings::localization::tr;

pub(crate) fn retry_request(request: &FileRequest, report: &FileReport) -> Option<FileRequest> {
    if !matches!(request.command, FileCommand::Recycle)
        || !matches!(report.command, FileCommand::Recycle)
        || report.operation != request.captured.id
        || report.items.len() != request.captured.sources.len()
    {
        return None;
    }
    let mut sources = Vec::new();
    for (index, (item, source)) in report.items.iter().zip(&request.captured.sources).enumerate() {
        if item.item != index || item.source.as_ref() != Some(source) {
            return None;
        }
        if matches!(item.state, ItemState::Complete) && item.source_removed {
            continue;
        }
        if !crate::operation_feedback_model::recycle_in_use(item)
            || source.id.volume == 0 || source.id.object == 0 || sources.len() >= 64
            || path_policy::normalize(&source.path).ok()?.1
        {
            return None;
        }
        sources.push(source.clone());
    }
    if sources.is_empty() {
        return None;
    }
    let mut retry = request.clone();
    retry.captured.sources = sources;
    Some(retry)
}

impl ActionReport {
    pub(super) fn released_for_recycle(&self, request: &FileRequest) -> bool {
        self.failed == 0 && self.touched > 0 && self.after.as_ref().is_ok_and(|report| {
            live_recycle::released(report, &request.captured.sources)
        })
    }
}

impl Browser {
    pub(crate) fn present_recycle_owners(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.operations.read(cx).delete_feedback.locked_recycle.is_none()
            || self.lock_owners.is_some() || self.is_picker() || self.session_closing.is_some()
            || self.operation_decision_open(cx)
        {
            return;
        }
        // The operation hub is shared. Only one window can claim this live request.
        if !window.is_window_active() && !self.is_primary {
            return;
        }
        let request = self.operations.update(cx, |hub, _| hub.delete_feedback.take_locked_recycle());
        if let Some(request) = request {
            self.watch_recycle_lock(request.captured.id, request.captured.sources.clone(), cx);
            self.open_lock_owners(request.captured.sources.clone(), cx);
            if let Some(state) = &mut self.lock_owners {
                state.recycle = Some(request);
            }
        }
    }

    pub(super) fn retry_locked_recycle(&mut self, generation: u64, cx: &mut Context<Self>) {
        let Some(state) = self.lock_owners.as_mut().filter(|s| {
            s.generation == generation && !s.busy && !s.acting && s.confirm_end.is_none()
        }) else { return; };
        let Some(request) = state.recycle.as_ref() else { return; };
        if !self.operations.read(cx).allows_recycle_retry(request, cx) {
            state.action_note = tr("lock.recycle.unavailable").into();
            cx.notify();
            return;
        }
        let Some(mut request) = state.recycle.take() else { return; };
        self.lock_owners = None;
        // Preserve the captured file IDs. Normal admission rechecks them and
        // still honors the user's Recycle Bin confirmation preference.
        request.captured.id = next();
        self.operations.update(cx, |hub, cx| hub.request(request, cx));
        cx.notify();
    }
}

impl OperationHub {
    pub(crate) fn allows_recycle_retry(&self, request: &FileRequest, cx: &App) -> bool {
        matches!(request.command, FileCommand::Recycle)
            && self.settings_delete_available() && self.pending_elevation.is_none()
            && self.elevation_running.is_none() && self.operation_policy.pending_delete_operation().is_none()
            && !shared_preferences::entity(cx).read(cx).prefs.operations.permanent_delete
            && !request.captured.sources.iter().any(|source|
                fm_platform_windows::shell_commands::features::home::is_network_path(&source.path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_contracts::{FileId, ItemReceipt};
    use fm_platform_windows::mutations::RECYCLE_IN_USE;

    fn fixture() -> (FileRequest, FileReport) {
        let source = LocatedFile {
            id: FileId { volume: 1, object: 12 },
            path: PathBuf::from(r"E:\mods\old.jar"),
        };
        let request = FileRequest {
            schema: OPERATION_SCHEMA,
            captured: OperationIntent {
                id: 3, origin: CommandOrigin::Keyboard, kind: OperationKind::Move,
                sources: vec![source.clone()], target: source.clone(),
            },
            command: FileCommand::Recycle,
        };
        let report = FileReport {
            operation: 3, command: FileCommand::Recycle, undo_depth: 0, changed: vec![],
            items: vec![ItemReceipt {
                item: 0, source: Some(source), destination: None,
                state: ItemState::Failed(RECYCLE_IN_USE.into()), source_removed: false, undoable: false,
            }],
        };
        (request, report)
    }

    #[test]
    fn recycle_access_only_offers_matching_locked_files_and_consumes_prompt_once() {
        let (mut request, mut report) = fixture();
        let failed = report.items[0].clone();
        let mut completed = failed.clone();
        completed.item = 1;
        completed.state = ItemState::Complete;
        completed.source_removed = true;
        completed.undoable = true;
        let source = completed.source.as_mut().unwrap();
        source.id.object += 1;
        source.path.set_file_name("other.jar");
        request.captured.sources.push(source.clone());
        report.items.push(completed);
        let retry = retry_request(&request, &report).unwrap();
        assert_eq!(retry.captured.sources, request.captured.sources[..1]);
        assert!(matches!(retry.command, FileCommand::Recycle));
        assert!(operation_feedback_model::permanent_delete_alternative(&request, &report).is_none());
        assert!(permission_retry::retry(&request, &report).is_none());
        let mut state = delete_feedback::State::default();
        state.started(&request);
        state.finish(&report, Some(&request), true);
        state.recycle_status = Some((request.captured.id, "busy".into()));
        state.locked_recycle = Some(retry);
        assert!(state.take_locked_recycle().is_some());
        assert!(state.take_locked_recycle().is_none());
        assert!(state.recycle_status.is_some());
        state.started(&request);
        assert!(state.recycle_status.is_none());

        let reject = |change: fn(&mut ItemReceipt)| {
            let mut altered = report.clone();
            change(&mut altered.items[0]);
            assert!(retry_request(&request, &altered).is_none());
        };
        reject(|i| i.item = 1);
        reject(|i| i.source.as_mut().unwrap().id.object += 1);
        reject(|i| i.destination = i.source.clone());
        reject(|i| i.undoable = true);
        reject(|i| i.source_removed = true);
        reject(|i| i.state = ItemState::Cancelled);
        reject(|i| i.state = ItemState::Failed("0x80270027".into()));
        reject(|i| i.state = ItemState::OutcomeUnknown(RECYCLE_IN_USE.into()));
        report.operation += 1;
        assert!(retry_request(&request, &report).is_none());
        report.operation -= 1;
        request.command = FileCommand::DeletePermanent;
        assert!(retry_request(&request, &report).is_none());
    }

    fn owner(created: u64) -> native::Owner {
        native::Owner {
            pid: 9, created, image: "reader.exe".into(), image_file: None,
            can_end: true, files: vec![], references: vec![], modules: vec![],
        }
    }

    #[test]
    fn recycle_access_requires_a_complete_recheck_of_the_same_files_after_release() {
        let (request, _) = fixture();
        let sources = request.captured.sources.clone();
        let mut done = ActionReport {
            touched: 1, pending: 0, failed: 0, no_window: 0, first_error: None,
            previously_selected: BTreeSet::from([(9, 1)]),
            after: Ok(native::Report { targets: sources.clone(), scanned: 1, ..Default::default() }),
        };
        assert!(done.released_for_recycle(&request));
        done.failed = 1;
        assert!(!done.released_for_recycle(&request));
        done.failed = 0;
        for mut report in [
            native::Report { owners: vec![owner(2)], ..Default::default() },
            native::Report { partial: true, ..Default::default() },
            native::Report { cancelled: true, ..Default::default() },
        ] {
            report.targets.clone_from(&sources);
            report.scanned = 1;
            done.after = Ok(report);
            assert!(!done.released_for_recycle(&request));
        }
        let mut replaced = sources.clone();
        replaced[0].id.object += 1;
        done.after = Ok(native::Report { targets: replaced, scanned: 1, ..Default::default() });
        assert!(!done.released_for_recycle(&request));
        done.after = Err("unavailable".into());
        assert!(!done.released_for_recycle(&request));
        let mut panel = State::new(sources, None);
        panel.recycle = Some(request);
        panel.set_report(native::Report { owners: vec![owner(1)], ..Default::default() });
        assert_eq!(panel.selected().count(), 1);
        panel.set_report(native::Report { owners: vec![owner(2)], ..Default::default() });
        assert_eq!(panel.selected().count(), 0, "PID reuse invalidates the selection");
    }
}
