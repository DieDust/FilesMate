//! Only pre-dispatch selection requests live here. Receiving or expiring a
//! request consumes its ID exactly once. Running file operations are separate.
use crate::*;
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct PendingCaptures(HashMap<u64, (CapturedAction, Instant)>);

impl PendingCaptures {
    pub(super) fn len(&self) -> usize {
        self.0.len()
    }
    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub(super) fn contains_key(&self, id: &u64) -> bool {
        self.0.contains_key(id)
    }
    pub(super) fn values(&self) -> impl Iterator<Item = &CapturedAction> {
        self.0.values().map(|(action, _)| action)
    }
    pub(super) fn retain(&mut self, mut keep: impl FnMut(&u64, &CapturedAction) -> bool) {
        self.0.retain(|id, (action, _)| keep(id, action));
    }
    pub(super) fn insert(&mut self, id: u64, action: CapturedAction) {
        let budget = match action {
            CapturedAction::ContextMenu(_)
            | CapturedAction::ContextMenuAuthorize { .. }
            | CapturedAction::NativeDrag(_) => Duration::from_secs(3),
            _ => Duration::from_secs(5),
        };
        self.0.insert(id, (action, Instant::now() + budget));
    }
    pub(super) fn take_at(&mut self, id: u64, now: Instant) -> Option<(CapturedAction, bool)> {
        self.0
            .remove(&id)
            .map(|(action, deadline)| (action, now >= deadline))
    }
    fn expired(&self, now: Instant) -> Option<u64> {
        self.0
            .iter()
            .find_map(|(&id, (_, deadline))| (now >= *deadline).then_some(id))
    }
}

impl Browser {
    pub(super) fn expire_pending_captures(&mut self, cx: &mut Context<Self>) {
        if self.pending_operations.is_empty() {
            return;
        }
        let now = Instant::now();
        while let Some(id) = self.pending_operations.expired(now) {
            if let Some((action, _)) = self.pending_operations.take_at(id, now) {
                self.pending_drag_claims.remove(&id);
                self.capture_timed_out(id, action, cx);
            }
        }
    }

    pub(super) fn capture_timed_out(
        &mut self,
        id: u64,
        action: CapturedAction,
        cx: &mut Context<Self>,
    ) {
        record(serde_json::json!({"event":"selection_capture_timeout", "request":id}));
        if let CapturedAction::ContextMenu(binding) = action {
            self.file_context_capture_timed_out(Some(binding), cx);
            return;
        }
        self.capture_failed(
            action,
            fm_settings::localization::tr("目标核验超时，操作未执行").into(),
            cx,
        );
    }

    pub(super) fn capture_failed(
        &mut self,
        action: CapturedAction,
        error: String,
        cx: &mut Context<Self>,
    ) {
        match action {
            CapturedAction::ClipboardCapture(capture) => {
                self.finish_file_clipboard(capture, Err(error), cx)
            }
            CapturedAction::System(request, _, _) => {
                self.operations.update(cx, |hub, _| {
                    hub.navigation_intents
                        .failed_new_tab(request.session, request.id)
                });
                if !self.is_primary && request.command == SystemCommand::Open {
                    host_search::report_quick_open_result(
                        request.session,
                        request.id,
                        Err(error.clone()),
                        cx,
                    );
                }
                self.operation_error(error, cx);
            }
            CapturedAction::NativeDrag(binding) => {
                self.native_drag_capture_failed(binding, error, cx)
            }
            CapturedAction::Execute(r) if matches!(r.command, FileCommand::Recycle) => {
                let error = crate::operation_feedback_model::recycle_capture_error(error);
                self.operations.update(cx, |hub, cx| {
                    hub.delete_feedback.error(r.captured.id, error.clone());
                    hub.message = error;
                    cx.notify();
                });
            }
            CapturedAction::Properties(capture) => self.failed_properties(capture, error, cx),
            CapturedAction::ContextMenu(binding) => {
                self.failed_file_context_capture(binding, error, cx)
            }
            CapturedAction::ContextMenuAuthorize { .. } => {
                self.close_file_context(cx);
                self.operation_error(error, cx);
            }
            _ => self.operation_error(error, cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_reply_releases_capacity_without_retiring_a_newer_capture() {
        let mut pending = PendingCaptures::default();
        let now = Instant::now();
        pending.0.insert(10, (CapturedAction::PickerConfirm, now));
        pending.insert(11, CapturedAction::PickerConfirm);
        assert_eq!(pending.expired(now), Some(10));
        assert!(matches!(pending.take_at(10, now), Some((_, true))));
        assert!(pending.take_at(10, now).is_none());
        assert_eq!(pending.expired(now), None);
        assert!(matches!(pending.take_at(11, now), Some((_, false))));
        assert!(pending.is_empty());
    }

    #[test]
    fn a_stalled_menu_frees_capacity_without_aborting_an_accepted_operation() {
        let mut pending = PendingCaptures::default();
        let binding = fm_application::context_menu::Binding {
            owner: 1,
            ticket: Ticket {
                session: 1,
                lane: Lane::Directory,
                generation: 1,
            },
            revision: 1,
            query_generation: 0,
            selection_epoch: 1,
            menu_generation: 1,
        };
        pending.insert(1, CapturedAction::ContextMenu(binding));
        for id in 2..=4 {
            pending.insert(id, CapturedAction::PickerConfirm);
        }
        assert_eq!(pending.len(), 4);
        let now = Instant::now();
        let later = now + Duration::from_secs(4);
        assert_eq!(pending.expired(later), Some(1));
        assert!(matches!(pending.take_at(1, later), Some((_, true))));
        assert_eq!(pending.len(), 3);
        assert!(matches!(pending.take_at(2, later), Some((_, false))));
        // Once handed off there is no deadline left here for that operation.
        assert!(pending.take_at(2, now + Duration::from_secs(60)).is_none());
        assert!(pending.expired(later).is_none());
    }

    #[test]
    fn late_receipt_cannot_win_a_race_with_maintenance_or_user_cancel() {
        let mut pending = PendingCaptures::default();
        pending.insert(7, CapturedAction::PickerConfirm);
        let later = Instant::now() + Duration::from_secs(6);
        assert!(matches!(pending.take_at(7, later), Some((_, true))));
        assert_eq!(pending.expired(later), None);
        pending.insert(8, CapturedAction::PickerConfirm);
        pending.retain(|_, _| false);
        assert!(pending.take_at(8, later).is_none());
    }
}
