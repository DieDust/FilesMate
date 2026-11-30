//! The card may undo only the coordinator's current top transaction.
use fm_operations::coordinator::{history::{HistorySnapshot,HistoryDirection},history_availability::Availability};
pub(crate) fn undo_target(s:&HistorySnapshot,busy:bool)->Option<u64> {
    if busy || s.outcome_unknown || !s.can_undo {return None;}
    s.undo.last().filter(|t|!t.blocked && t.remaining_actions>0 && s.checks.state(s,t,HistoryDirection::Undo)==Availability::Available).map(|t|t.operation)
}
pub(crate) fn redo_target(s:&HistorySnapshot,busy:bool)->Option<u64> {
    if busy || s.outcome_unknown || !s.can_redo {return None;}
    s.redo.last().filter(|t|!t.blocked && t.remaining_actions>0 && s.checks.state(s,t,HistoryDirection::Redo)==Availability::Available).map(|t|t.operation)
}
pub(crate) fn dependent(s:&HistorySnapshot,id:u64)->bool {
    s.undo.iter().position(|t|t.operation==id).is_some_and(|i|i+1<s.undo.len())
}
pub(crate) fn undo_reason(s:&HistorySnapshot,id:u64,busy:bool)->Option<&'static str> {
    if undo_target(s,busy)==Some(id) {return None;}
    if !busy {if let Some(reason)=check_reason(s,id) {return Some(reason);}}
    if s.outcome_unknown {return Some("history.card.undo_uncertain");}
    if busy {return Some("history.availability.busy");}
    if dependent(s,id) {return Some("history.card.undo_later_first");}
    if s.undo.iter().any(|t|t.operation==id && t.blocked) {return Some("history.card.undo_blocked");}
    Some("history.card.undo_unavailable")
}
pub(crate) fn check_reason(s:&HistorySnapshot,id:u64)->Option<&'static str> {
    if s.outcome_unknown {return None;}
    for (tx,direction,enabled) in [(s.undo.last(),HistoryDirection::Undo,s.can_undo),(s.redo.last(),HistoryDirection::Redo,s.can_redo)] {
        if let Some(tx)=tx.filter(|tx|enabled && tx.operation==id && !tx.blocked && tx.remaining_actions>0) {return s.checks.state(s,tx,direction).reason();}
    }
    None
}
#[cfg(test)] mod tests {
    use super::*;
    use fm_contracts::{FileCommand,OperationKind};
    use fm_operations::coordinator::history::HistoryTransaction;
    fn snapshot()->HistorySnapshot {
        HistorySnapshot{checks:fm_operations::coordinator::history_availability::HistoryChecks{next_operation_id:Some(3),transactions:vec![1,2,3].into_iter().flat_map(|id|[HistoryDirection::Undo,HistoryDirection::Redo].map(move|direction|fm_operations::coordinator::history_availability::CheckedTransaction{operation:id,direction,remaining:1,completed:0,state:Availability::Available})).collect()},next_operation_id:Some(3),undo:vec![1,2].into_iter().map(|id|HistoryTransaction{operation:id,command:FileCommand::Transfer(OperationKind::Copy),remaining_actions:1,completed_actions:0,blocked:false,locations:vec![]}).collect(),redo:vec![],preserved:vec![],recent:vec![],retained_bytes:0,can_undo:true,can_redo:false,outcome_unknown:false,completed_move:None,shell_recovery:vec![]}
    }
    #[test] fn each_row_exposes_undo_only_when_it_becomes_the_current_safe_transaction() {
        let mut s=snapshot();assert_eq!(undo_reason(&s,1,false),Some("history.card.undo_later_first"));assert_eq!(undo_reason(&s,2,false),None);
        s.undo.pop();assert_eq!(undo_reason(&s,1,false),None);
        s.undo[0].blocked=true;assert_eq!(undo_reason(&s,1,false),Some("history.card.undo_blocked"));
        s.outcome_unknown=true;assert_eq!(undo_reason(&s,1,false),Some("history.card.undo_uncertain"));
        s.outcome_unknown=false;assert_eq!(undo_reason(&s,1,true),Some("history.availability.busy"));
        assert_eq!(undo_reason(&s,99,false),Some("history.card.undo_unavailable"));
    }
    #[test] fn popup_undo_targets_only_the_latest_dependency() {
        let s=snapshot();assert_eq!(undo_target(&s,false),Some(2));assert!(dependent(&s,1));assert!(!dependent(&s,2));
        assert_ne!(undo_target(&s,false),Some(1));
    }
    #[test] fn popup_does_not_offer_undo_for_busy_uncertain_blocked_or_empty_history() {
        let mut s=snapshot();assert_eq!(undo_target(&s,true),None);
        s.outcome_unknown=true;assert_eq!(undo_target(&s,false),None);s.outcome_unknown=false;
        s.undo.last_mut().unwrap().blocked=true;assert_eq!(undo_target(&s,false),None);
        s.undo.last_mut().unwrap().blocked=false;s.undo.last_mut().unwrap().remaining_actions=0;assert_eq!(undo_target(&s,false),None);
        s.undo.clear();assert_eq!(undo_target(&s,false),None);
    }
    #[test] fn popup_stale_button_cannot_undo_a_newer_transaction() {
        let mut s=snapshot();let captured=undo_target(&s,false).unwrap();
        s.undo.last_mut().unwrap().operation=3;assert_ne!(undo_target(&s,false),Some(captured));
    }
    #[test] fn popup_redo_requires_its_own_current_transaction() {
        let mut s=snapshot();s.redo.push(s.undo.pop().unwrap());s.can_redo=true;
        assert_eq!(redo_target(&s,false),Some(2));assert_eq!(redo_target(&s,true),None);
        s.can_redo=false;assert_eq!(redo_target(&s,false),None);
    }
    #[test] fn availability_pending_and_confirmed_conflicts_have_different_reasons() {
        let mut s=snapshot();s.checks=Default::default();
        assert_eq!(undo_target(&s,false),None);
        assert_eq!(undo_reason(&s,2,false),Some("history.card.check_pending"));
        for state in [Availability::Changed,Availability::Missing,Availability::Replaced,Availability::Occupied,Availability::Unavailable] {
            s=snapshot();s.checks.transactions.iter_mut().filter(|c|c.operation==2).for_each(|c|c.state=state);
            assert_eq!(undo_target(&s,false),None);assert_eq!(undo_reason(&s,2,false),state.reason());
        }
    }
    #[test] fn availability_stale_checks_do_not_enable_a_different_history_tip() {
        let mut s=snapshot();s.checks.next_operation_id=Some(2);assert_eq!(undo_target(&s,false),None);
        s=snapshot();s.undo.last_mut().unwrap().remaining_actions=2;assert_eq!(undo_target(&s,false),None);
        s=snapshot();s.undo[0].blocked=true;assert_eq!(undo_target(&s,false),Some(2));
        let saved=s.checks.clone();for _ in 0..20{s.checks=saved.clone();assert_eq!(undo_target(&s,false),Some(2));}
    }
    #[test] fn availability_display_proofs_are_never_restored_from_serialized_history() {
        let s=snapshot();let json=serde_json::to_value(&s).unwrap();assert!(json.get("checks").is_none());
        let restored:HistorySnapshot=serde_json::from_value(json).unwrap();
        assert_eq!(undo_target(&restored,false),None);assert_eq!(undo_reason(&restored,2,false),Some("history.card.check_pending"));
    }
}
