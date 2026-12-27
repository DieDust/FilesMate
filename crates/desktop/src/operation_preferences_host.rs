//! Minimal hub adapter; integration owns the existing confirmation/notification surfaces.
use crate::*;
use fm_application::operation_policy::{Admitted, Preferences};
pub(super) fn snapshot(cx: &App) -> Preferences {
    let shared = shared_preferences::entity(cx);
    let p = &shared.read(cx).prefs;
    Preferences {
        operations: p.operations.clone(),
        file_backup: p.file_backup.clone(),
    }
}
impl OperationHub {
    pub(super) fn sync_operation_preferences(&mut self, cx: &mut Context<Self>) {
        let shared = shared_preferences::entity(cx);
        let prefs = &shared.read(cx).prefs;
        let applied = self.operation_policy.preferences();
        if applied.operations == prefs.operations && applied.file_backup == prefs.file_backup {
            return;
        }
        if let Err(e) = self.operation_policy.apply(snapshot(cx)) {
            self.message = e;
        }
        self.history_ui_revision = self.history_ui_revision.wrapping_add(1);
        cx.notify();
    }
    /// Call after every existing shared-hub admission guard, including recycle/native Shell gates.
    pub(super) fn request_with_preferences(
        &mut self,
        request: FileRequest,
        content: Option<Vec<u8>>,
        cx: &mut Context<Self>,
    ) -> bool {
        let fallback_request = request.clone();
        let result = (|| {
            if self.busy || self.system_pending > 0 || self.operation_ids_exhausted {
                return Err("Shared operation center is busy or unavailable".to_owned());
            }
            self.operation_policy.apply(snapshot(cx))?;
            match self.operation_policy.prepare(request)? {
                Some(admitted) => self.start_preference_request(admitted, content).map(|()| true),
                None => {
                    self.message.clear();
                    Ok(false)
                }
            }
        })();
        let accepted = result.unwrap_or_else(|error| {
            #[cfg(windows)]
            if !fm_platform_windows::elevation::is_elevated()
                && fm_platform_windows::elevation::is_access_denied_error(&error)
                && let Some(op) = elevated_op_from_request(&fallback_request, None)
            {
                self.pending_elevation = Some(PendingElevation {
                    id: fallback_request.captured.id,
                    completed: 0,
                    total: op.item_count(),
                    cut: None,
                    op: op.into(),
                    reason: error.clone(),
                });
            }
            self.message = error;
            false
        });
        self.history_ui_revision = self.history_ui_revision.wrapping_add(1);
        cx.notify();
        accepted
    }
    // The MCP card just approved these exact file identities. Keep the normal
    // coordinator, journaling and undo, but do not inherit permanent deletion.
    pub(crate) fn start_mcp_recycle(&mut self,id:u64,sources:Vec<LocatedFile>,cx:&mut Context<Self>)->bool{
        if !self.settings_delete_available() || self.operation_policy.pending_delete().is_some() || self.pending_elevation.is_some() {return false}
        let run=||->Result<Admitted,String>{
            let parent=sources.first().and_then(|f|f.path.parent()).ok_or("Invalid source")?;
            let target=fm_platform_windows::locate(parent).map_err(|e|e.to_string())?;
            let request=FileRequest{schema:OPERATION_SCHEMA,command:FileCommand::Recycle,
                captured:OperationIntent{id,origin:CommandOrigin::List,kind:OperationKind::Copy,sources,target}};
            let mut preferences=snapshot(cx);
            preferences.operations.permanent_delete=false;
            let mut gate=fm_application::operation_policy::Gate::default();
            gate.apply(preferences)?;
            let admitted=match gate.prepare(request)?{
                Some(a)=>a,
                None=>gate.confirm_delete(id)?,
            };
            if !matches!(admitted.request.command,FileCommand::Recycle){return Err("Recycle only".into())}
            Ok(admitted)
        };
        let Ok(admitted)=run() else{return false};
        if self.start_preference_request(admitted,None).is_err(){return false}
        self.mcp_recycle=Some(id);
        cx.notify();
        true
    }
    fn start_preference_request(&mut self, admitted: Admitted, content: Option<Vec<u8>>) -> Result<(), String> {
        let recycle = matches!(admitted.request.command, FileCommand::Recycle);
        let deletes_network = matches!(admitted.request.command, FileCommand::DeleteNetwork { .. });
        let deletes_permanently = matches!(admitted.request.command, FileCommand::DeletePermanent);
        let submitted_copy = admitted.request.clone();
        self.runtime.operate_request_with_content(
            admitted.request,
            self.roots.clone(),
            admitted.preferences,
            admitted.approval,
            content,
        )?;
        self.delete_feedback.started(&submitted_copy);
        self.active_file_request = Some(submitted_copy);
        self.pending_elevation = None;
        self.busy = true;
        self.progress = None;
        self.conflict = None;
        self.operation_effects = None;
        self.message = if recycle { fm_settings::localization::tr("正在移到回收站").into() }
            else if deletes_network { fm_settings::localization::tr("operation.network_deleting").into() }
            else if deletes_permanently { fm_settings::localization::tr("operation.permanent_deleting").into() }
            else { String::new() };
        Ok(())
    }
    /// The caller must re-run current recycle/native Shell/native-drag admission guards.
    pub(super) fn confirm_preference_delete(&mut self, operation: u64, cx: &mut Context<Self>) {
        let result = (|| {
            if self.busy || self.system_pending > 0 || self.operation_ids_exhausted {
                return Err("Shared operation center is busy or unavailable".to_owned());
            }
            self.operation_policy.apply(snapshot(cx))?;
            let admitted = self.operation_policy.confirm_delete(operation)?;
            self.start_preference_request(admitted, None)
        })();
        if let Err(e) = result {
            self.delete_feedback.error(operation,e.clone());
            self.message = e;
        }
        self.history_ui_revision = self.history_ui_revision.wrapping_add(1);
        cx.notify();
    }
    pub(super) fn accept_operation_effects(
        &mut self,
        effects: fm_operations::preferences::Effects,
    ) {
        record(serde_json::json!({"event":"operation_policy_effects","effects":effects}));
        self.operation_effects = Some(effects);
    }
    pub(super) fn take_operation_notification(
        &mut self,
    ) -> Option<fm_operations::preferences::CompletionNotice> {
        self.operation_effects
            .as_mut()
            .and_then(|e| e.notification.take())
    }
}
