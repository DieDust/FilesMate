//! One explicit confirmation enters the existing serialized recycle service.
//! No startup, refresh or automated UI path creates a confirmation token.
use super::*;
use fm_recycle_bin::{EmptyConfirmation, RecycleTicket};

pub(crate) fn install(cx:&mut App) {
    super::empty_entry::install(super::empty_entry::Route { available, execute },cx);
}
fn available(host:&Browser, _session:u64, cx:&App)->bool {
    let hub=host.operations.read(cx);
    hub.user_operations && !hub.operation_ids_exhausted && hub.conflict.is_none()
        && hub.operation_policy.pending_delete().is_none() && hub.history_pending.is_none()
        && !hub.history.as_ref().is_some_and(|history|history.outcome_unknown)
}
fn execute(host:&mut Browser,session:u64,ticket:RecycleTicket,confirmation:EmptyConfirmation,cx:&mut Context<Browser>) {
    if !available(host,session,cx){return;}
    host.operations.update(cx,move|hub,cx| {
        let blocked=hub.busy || hub.system_pending>0 || fm_platform_windows::native_drag::is_active();
        match hub.recycle.empty(session,ticket,blocked,next(),confirmation) {
            Ok(ticket)=>{
                hub.busy=true;hub.progress=None;
                hub.message=fm_settings::localization::tr("正在执行已确认的回收站清空请求").into();
                record(serde_json::json!({"event":"recycle_empty_started","ticket":ticket,"explicit_confirmation":true}));
                hub.runtime.wake_handle().notify();
            }
            Err(error)=>hub.message=failure_text(&error),
        }
        cx.notify();
    });
}
