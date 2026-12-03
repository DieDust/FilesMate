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
    host.operations.update(cx, move |hub, cx| {
        hub.begin_recorded_recycle(FileCommand::EmptyRecycleBin,
            |recycle, operation| recycle.empty(session, ticket, false, operation, confirmation),
            cx,
        );
    });
}
