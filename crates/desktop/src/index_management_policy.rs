//! Presentation and admission rules shared by the index controller and cards.
pub(super) use fm_application::index_management_flow::ReadPhase;
pub(super) fn should_refresh(phase: ReadPhase, pending: bool, elapsed: bool, scanning: bool) -> bool {
    !pending && (phase == ReadPhase::Unread || phase == ReadPhase::Ready && elapsed && scanning)
}
/// A background status request never replaces the page with an initial loading state.
pub(super) fn show_loading(has_snapshot: bool, background: bool) -> bool { !has_snapshot && !background }
pub(super) fn incomplete(complete: bool, empty: bool) -> bool { !complete && !empty }
pub(super) fn accept_picker(closing: bool, same_settings_session: bool, index_category: bool) -> bool {
    !closing && same_settings_session && index_category
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn first_open_reads_without_manual_refresh() { assert!(should_refresh(ReadPhase::Unread, false, false, false)); }
    #[test] fn repeated_clicks_do_not_queue_reads() { assert!(!should_refresh(ReadPhase::Unread, true, true,true)); assert!(!should_refresh(ReadPhase::Reading, false, true,true)); }
    #[test] fn failures_require_explicit_retry() { assert!(!should_refresh(ReadPhase::Failed, false, true,true)); }
    #[test] fn only_active_builds_refresh_at_interval() { assert!(should_refresh(ReadPhase::Ready,false,true,true)); assert!(!should_refresh(ReadPhase::Ready,false,false,true)); }
    #[test] fn empty_and_settled_pages_never_reenter_loading() {
        for _ in 0..120 { assert!(!should_refresh(ReadPhase::Ready,false,true,false)); }
        assert!(show_loading(false,false)); assert!(!show_loading(true,false)); assert!(!show_loading(true,true));
    }
    #[test] fn only_terminal_complete_or_empty_is_complete() { assert!(incomplete(false, false)); assert!(!incomplete(true, false)); assert!(!incomplete(false, true)); }
    #[test] fn read_labels_are_distinct() { assert_ne!(ReadPhase::Unread.label(), ReadPhase::Reading.label()); assert_ne!(ReadPhase::Failed.label(), ReadPhase::Ready.label()); }
    #[test] fn late_picker_cannot_add_after_navigation_or_close() {
        assert!(accept_picker(false, true, true));
        assert!(!accept_picker(true, true, true));
        assert!(!accept_picker(false, false, true));
        assert!(!accept_picker(false, true, false));
    }
}

/// Product roots report build/recovery failures independently; they must remain removable,
/// cancellable and rebuildable. The legacy database-wide quota lock is legacy-only.
pub(super) fn recovery_blocks_command(product:bool,recovery:bool,key:&str)->bool {
    !product && recovery && !matches!(key,"index-refresh"|"index-budget")
}
#[cfg(test)] mod product_routes {
    use super::*;
    #[test] fn product_recovery_never_locks_root_management() {
        for key in ["index-pick","index-disks","index-register","index-change","index-rebuild","index-remove","index-cancel","index-refresh"] {
            assert!(!recovery_blocks_command(true,true,key),"{key}");
        }
    }
    #[test] fn legacy_recovery_preserves_existing_quota_repair_gate() {
        assert!(recovery_blocks_command(false,true,"index-rebuild"));
        assert!(!recovery_blocks_command(false,true,"index-budget"));
        assert!(!recovery_blocks_command(false,true,"index-refresh"));
        assert!(!recovery_blocks_command(false,false,"index-rebuild"));
    }
}

/// Process PID is not a readiness witness for an in-process product owner.
pub(super) fn reset_unavailable(product:bool,pid:u32)->Option<&'static str>{
 if product{Some("新索引随 FilesMate 运行，没有独立服务可重启。先读取状态 / 重试；若仍失败，请关闭所有 FilesMate 窗口后重新打开，并保留具体错误。")}
 else if pid==0{Some("尚未确认可用的索引后台，请读取状态核对")}else{None}
}
#[cfg(test)]mod product_service_policy_tests{
 use super::*;
 #[test]fn in_process_owner_is_never_diagnosed_from_pid(){
  let message=reset_unavailable(true,0).unwrap();assert!(!message.contains("尚未确认"));assert_eq!(Some(message),reset_unavailable(true,42));
  assert!(reset_unavailable(false,0).unwrap().contains("尚未确认"));assert!(reset_unavailable(false,42).is_none());
 }
}
