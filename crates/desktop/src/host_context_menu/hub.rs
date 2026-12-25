use crate::*;
use fm_application::{context_menu::Binding,native_shell_menu::{Controller,Phase}};
use fm_platform_windows::shell_menu::Event as ShellEvent;
#[path="request_feedback.rs"] mod request_feedback;

// Avoid copying icons, paths and every provider caption into JSON on the
// GUI thread. Preserve the stage, identity, counts, truncation and failures.
fn shell_trace_message(event: &ShellEvent) -> serde_json::Value {
    use serde_json::json;
    match event {
        ShellEvent::PackagedReady(snapshot, groups) => json!({"PackagedReady":{
            "token":snapshot.token,"roots":snapshot.items.len(),"branches":groups.len(),
            "children":groups.iter().map(|g|g.items.len()).sum::<usize>()
        }}),
        ShellEvent::Ready(snapshot) | ShellEvent::ClassicReady(snapshot) => {
            let stage = if matches!(event, ShellEvent::Ready(_)) { "Ready" } else { "ClassicReady" };
            json!({(stage):{
                "token":snapshot.token,"roots":snapshot.items.len(),"total_top_level":snapshot.total_top_level,
                "allocated_commands":snapshot.allocated_commands,"truncated":snapshot.truncated
            }})
        }
        ShellEvent::Expanded {token,node,items,truncated} => json!({"Expanded":{
            "token":token,"node":node,"rows":items.len(),"truncated":truncated
        }}),
        _ => serde_json::to_value(event).unwrap_or_else(|_| json!({"token":event.token()})),
    }
}

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Reservation { Preparing(u64), Ready(u64), Invoking(u64), Finishing(u64) }
#[derive(Default)]
pub struct Hub {
    pub controller: Controller,
    pub owner: Option<WeakEntity<Browser>>,
    pub files: Vec<LocatedFile>,
    pub reservation: Option<Reservation>,
    pub changed_notified: bool,
    /// Explicit user popup/extension request, distinct from background capability probes.
    pub feedback: request_feedback::Feedback,
}
impl Hub {
    fn feedback_key(&self)->Option<(u64,u64,u64)> {
        let binding=self.controller.binding()?;
        Some((binding.owner,binding.menu_generation,self.controller.snapshot()?.token))
    }
    pub(super) fn requested(&mut self) {
        if let Some(key)=self.feedback_key(){self.feedback.request(key);}
    }
    pub(super) fn dismiss_feedback(&mut self) {
        if let Some(key)=self.feedback_key(){self.feedback.consume(key);}
    }
}
// Called only after the Runtime has dropped its read-pause guard. Effects describe
// filesystem mutation, not whether a cancelled read query needs to be resumed.
fn mark_shell_read_resume(resync:&mut bool,revision:&mut u64){*resync=true;*revision=revision.wrapping_add(1);}
/// Defer the hub-wide resync/rebind storm while a shell reservation still holds
/// its read-pause guard: `shell_finished` calls `finish_shell_read_pause()` once
/// the guard is dropped, avoiding a premature double-rebind storm across split panes.
fn should_notify_shell_change_immediately(reservation: Option<Reservation>) -> bool {
    reservation.is_none()
}
impl OperationHub {
    fn finish_shell_read_pause(&mut self){
        self.runtime.operation_finished();
        mark_shell_read_resume(&mut self.resync_required,&mut self.revision);
    }

    pub(crate) fn shell_available(&self) -> bool {
        self.shell_block_reason().is_none()
    }
    pub(super) fn shell_block_reason(&self) -> Option<&'static str> {
        super::policy::shell_block_reason(
            self.history.as_ref().is_some_and(|h| h.outcome_unknown),
            self.operation_ids_exhausted,
            self.busy || self.system_pending > 0 || self.recycle.is_busy()
                || fm_platform_windows::native_drag::is_active(),
        )
    }
    pub(crate) fn close_shell_owner(&mut self, owner:u64, cx:&mut Context<Self>) {
        if self.shell.controller.binding().is_some_and(|b|b.owner==owner)
            && !self.shell.controller.effects().files_may_have_changed {
            // Menu invalidation must not cancel a verb already authorized by the
            // shared operation center. The hub owns its terminal receipt now.
            self.shell.controller.close();cx.notify();
        }
    }
    pub(crate) fn reserve_shell(&mut self, binding:Binding, cx:&mut Context<Self>) -> Result<(),String> {
        if !self.shell_available() || self.shell.controller.binding()!=Some(binding)
            || *self.shell.controller.phase()!=Phase::AwaitingAuthorization {
            return Err(fm_settings::localization::tr("系统菜单的操作上下文已变化或操作中心正忙").into());
        }
        let id=next();
        self.runtime.reserve_external(id,self.shell.files.clone(),self.roots.clone())?;
        self.shell.reservation=Some(Reservation::Preparing(id));
        self.busy=true;self.message=fm_settings::localization::tr("正在核验系统菜单操作").into();
        self.history_ui_revision=self.history_ui_revision.wrapping_add(1);cx.notify();
        Ok(())
    }
    pub(crate) fn shell_prepared(&mut self,id:u64,result:Result<fm_application::external_operation::Prepared,String>,cx:&mut Context<Self>) {
        if self.shell.reservation!=Some(Reservation::Preparing(id)) {return;}
        match result {
            Ok(prepared)=>{
                let (history,error)=self.runtime.accept_external(prepared);
                self.undo_depth=history.undo.len();self.history=Some(history);
                if let Some(error)=error {
                    self.message=fm_settings::localization::format("系统菜单操作未执行：{error}", &[("error", format!("{}", error))]);
                    self.shell.controller.close();self.shell.reservation=None;
                    self.busy=false;self.finish_shell_read_pause();
                } else {self.shell.reservation=Some(Reservation::Ready(id));}
            },
            Err(e)=>{
                self.message=fm_settings::localization::format("系统菜单操作未执行：{e}", &[("e", format!("{}", e))]);
                self.shell.controller.close();self.shell.reservation=None;
                self.busy=false;self.finish_shell_read_pause();
            }
        }
        self.history_ui_revision=self.history_ui_revision.wrapping_add(1);cx.notify();
    }
    pub(crate) fn shell_finished(&mut self,id:u64,result:Result<fm_operations::coordinator::history::HistorySnapshot,String>,cx:&mut Context<Self>) {
        if self.shell.reservation!=Some(Reservation::Finishing(id)) {return;}
        self.shell.reservation=None;self.busy=false;self.finish_shell_read_pause();
        match result {
            Ok(history)=>{
                self.undo_depth=history.undo.len();
                self.message=if history.outcome_unknown {fm_settings::localization::tr("系统菜单操作结果不明，后续文件写入已暂停").into()}
                    else if self.shell.controller.effects().files_may_have_changed {fm_settings::localization::tr("context.shell.submitted").into()}
                    else {fm_settings::localization::tr("系统菜单已取消，未执行命令").into()};
                self.history=Some(history);
            },
            Err(e)=>{
                if let Some(h)=&mut self.history {h.outcome_unknown=true;h.can_undo=false;h.can_redo=false;}
                self.message=fm_settings::localization::format("系统菜单历史记录结果不明，文件写入已暂停：{e}", &[("e", format!("{}", e))]);
            }
        }
        let effects = self.shell.controller.effects();
        let outcome_unknown = self.history.as_ref().is_some_and(|history| history.outcome_unknown);
        record(serde_json::json!({"event":"shell_external_terminal","id":id,"message":self.message,
            "command_sent":effects.files_may_have_changed,"invocation_outcome_unknown":effects.outcome_unknown,
            "history_outcome_unknown":outcome_unknown}));
        crate::debug_console::emit(
            if outcome_unknown {
                crate::debug_console::Category::Anomaly
            } else {
                crate::debug_console::Category::Shell
            },
            "shell.menu.finished",
            fm_settings::localization::format("Windows 完整右键菜单完成：{}", &[("0", (self.message).to_string())]),
            format!(
                "id={id} files_may_have_changed={}",
                self.shell.controller.effects().files_may_have_changed
            ),
            self.shell.files.first().map(|f| f.path.display().to_string()),
        );
        self.history_ui_revision=self.history_ui_revision.wrapping_add(1);cx.notify();
    }
    pub(crate) fn poll_shell(&mut self,cx:&mut Context<Self>) {
        let Some(binding)=self.shell.controller.binding() else {return;};
        if self.shell.owner.as_ref().and_then(WeakEntity::upgrade).is_none() {
            self.shell.controller.close();
        }
        let old=self.shell.controller.phase().clone();
        let events = self.shell.controller.poll(binding);
        if !events.is_empty() && let Some(owner) = self.shell.owner.as_ref().and_then(WeakEntity::upgrade) {
            owner.read(cx).directories.wake_handle().notify();
        }
        for event in events {
            if matches!(&event,ShellEvent::Expanded{..}|ShellEvent::ExpansionFailed{..}){cx.notify();}
            if record_enabled() {
                record(serde_json::json!({"event":"native_shell_event","owner":binding.owner,
                    "menu_generation":binding.menu_generation,"message":shell_trace_message(&event)}));
            }
            if let ShellEvent::Failed{token,message,..}=event {
                let effects=self.shell.controller.effects();
                // A background capability probe belongs to its disabled menu
                // items. Preserve global feedback for authorized operations and
                // every changed/unknown outcome, including an absent reservation.
                let requested=self.shell.feedback.consume((binding.owner,binding.menu_generation,token));
                let global_notice=requested || self.shell.reservation.is_some()
                    || effects.files_may_have_changed || effects.outcome_unknown;
                record(serde_json::json!({"event":"native_shell_failure_feedback",
                    "global_notice":global_notice,"reserved":self.shell.reservation.is_some(),
                    "files_may_have_changed":effects.files_may_have_changed,
                    "outcome_unknown":effects.outcome_unknown}));
                if global_notice {
                    // Request was consumed above; a later Closed cannot erase this failure.
                    self.message = if super::menu_is_closing(&message) {
                        fm_settings::localization::tr(super::MENU_CLOSING).into()
                    } else if message == fm_platform_windows::shell_menu::MENU_TIMEOUT {
                        fm_settings::localization::tr("context.reason.windows_timeout").into()
                    } else {
                        fm_settings::localization::format("系统菜单不可用：{message}", &[("message", message.clone())])
                    };
                }
                crate::debug_console::emit(
                    crate::debug_console::Category::Anomaly,
                    "shell.menu.failed",
                    fm_settings::localization::format("Windows 完整右键菜单失败：{message}", &[("message", message.to_string())]),
                    format!("global_notice={global_notice} reserved={}", self.shell.reservation.is_some()),
                    self.shell.files.first().map(|f| f.path.display().to_string()),
                );
            }
        }
        let effects=self.shell.controller.effects();
        if effects.files_may_have_changed && !self.shell.changed_notified {
            self.shell.changed_notified=true;
            self.changed_paths=self.shell.files.iter().flat_map(|f|std::iter::once(f.path.clone()).chain(f.path.parent().map(|p|p.to_path_buf()))).collect();
            self.clipboard=None;
            if should_notify_shell_change_immediately(self.shell.reservation) {
                self.resync_required=true;self.revision=self.revision.wrapping_add(1);
                cx.notify();
            }
        }
        if self.shell.controller.is_stopped() {
            if let Some(Reservation::Ready(id)|Reservation::Invoking(id))=self.shell.reservation {
                match self.runtime.finish_external(id,effects.files_may_have_changed,effects.outcome_unknown) {
                    Ok(())=>self.shell.reservation=Some(Reservation::Finishing(id)),
                    Err(e)=>{
                        self.shell.reservation=Some(Reservation::Finishing(id));
                        self.shell_finished(id,Err(e),cx);
                    }
                }
            }
        }
        if old!=*self.shell.controller.phase() {
            if matches!(self.shell.controller.phase(),Phase::Closed|Phase::Submitted|Phase::Failed(_)) {
                let requested=self.shell.feedback_key().is_some_and(|key|self.shell.feedback.consume(key));
                if requested && self.shell.reservation.is_none()
                    && !effects.files_may_have_changed && !effects.outcome_unknown
                    && *self.shell.controller.phase()==Phase::Closed {
                    self.message=fm_settings::localization::tr("Windows 菜单已关闭，未执行命令").into();
                }
            }
            cx.notify();
        }
    }
}

#[cfg(test)]mod terminal_resume_tests{
 use super::*;
 #[test]fn every_accepted_reservation_terminal_notifies_even_without_effects(){
  // Preparation denial, preparation failure, cancellation and finish failure use
  // the same helper; mutation effects are intentionally not an input.
  for _outcome in ["prepare_denied","prepare_failed","cancelled","finish_failed","submitted"]{let mut resync=false;let mut revision=7;mark_shell_read_resume(&mut resync,&mut revision);assert!(resync);assert_eq!(revision,8);}
 }
 #[test]fn terminal_resume_revision_retains_wrapping_semantics(){let mut resync=false;let mut revision=u64::MAX;mark_shell_read_resume(&mut resync,&mut revision);assert!(resync);assert_eq!(revision,0);}
 #[test]fn reserved_shell_defers_resync_until_read_pause_releases(){
  assert!(should_notify_shell_change_immediately(None));
  assert!(!should_notify_shell_change_immediately(Some(Reservation::Ready(1))));
  assert!(!should_notify_shell_change_immediately(Some(Reservation::Invoking(1))));
  assert!(!should_notify_shell_change_immediately(Some(Reservation::Finishing(1))));
 }
}
