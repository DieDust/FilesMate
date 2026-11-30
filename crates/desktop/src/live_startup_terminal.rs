//! Only the exact, authenticated Status returned by the current endpoint is eligible.
//! ReadOnlyProductLiveEndpoint exposes failure_stage from the caught startup exception.
//! A phase label, stale heartbeat, control/transport error or absent count is never evidence.
pub(super) fn failed_factory(phase:Option<&str>,ready:Option<bool>,observer:Option<bool>,
                            code:Option<&str>,stage:Option<&str>)->bool {
    if phase!=Some("needs_attention") || ready!=Some(false) || observer!=Some(false) {return false;}
    if !matches!(stage,Some("verifying"|"building"|"restoring"|"persisting"|"catching_up")) {return false;}
    // These codes indicate cleanup or infrastructure, not a conclusively failed factory.
    // Never infer that it is safe to run another writer from host/transport uncertainty.
    let Some(code)=code else{return false};
    !code.is_empty() && code.len()<=64 && code.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||b==b'_') &&
      !matches!(code,"resource_close_failure"|"close_failed"|"cancel_signal_failed"|"transport_ended"|"readiness_unconfirmed")
}
#[cfg(test)]mod tests{
use super::*;
#[test]fn definite_restore_or_build_failure_requests_graceful_cleanup(){for (f,s) in [("journal_gap","restoring"),("scanner_failed","building"),("memory_budget_exceeded","building"),("source_identity_changed","verifying"),("snapshot_volume_free_reserve","persisting"),("observer_unavailable","catching_up")] {assert!(failed_factory(Some("needs_attention"),Some(false),Some(false),Some(f),Some(s)));}}
#[test]fn unknown_or_live_states_never_trigger_cleanup(){for p in ["connected","verifying","restoring","building","persisting","catching_up","observing","closing_pending","closed"]{assert!(!failed_factory(Some(p),Some(false),Some(false),Some("scanner_failed"),Some("building")));} for (r,o) in [(None,None),(Some(false),None),(None,Some(false)),(Some(true),Some(false)),(Some(false),Some(true))]{assert!(!failed_factory(Some("needs_attention"),r,o,Some("scanner_failed"),Some("building")));}}
#[test]fn a_failure_without_confirmed_factory_stage_never_closes(){for stage in [None,Some(""),Some("observing"),Some("cleanup"),Some("closing"),Some("transport")]{assert!(!failed_factory(Some("needs_attention"),Some(false),Some(false),Some("upstream_failure"),stage));} for code in [None,Some(""),Some("resource_close_failure"),Some("readiness_unconfirmed"),Some("transport_ended"),Some("bad/path")]{assert!(!failed_factory(Some("needs_attention"),Some(false),Some(false),code,Some("building")));}}
}
