//! Tab close policy. The caller supplies tab identities and the activity clock.
use std::time::{Duration, Instant};

pub(crate) fn keyboard_tab_direction(key: &str) -> Option<isize> {
    match key {
        "left" | "up" | "numpad4" | "numpad8" => Some(-1),
        "right" | "down" | "numpad6" | "numpad2" => Some(1),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tab {
    pub session: u64,
    pub navigable: bool,
    pub home: bool,
    pub pinned: bool,
    pub inactive: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseScope {
    One,
    Left,
    Right,
    Others,
    All,
    Inactive,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClosePlan {
    pub scope: CloseScope,
    /// Rightmost first, captured exactly once. Never recompute after a reorder.
    pub targets: Vec<u64>,
    pub retained_home: Option<u64>,
    pub needs_home: bool,
}
pub fn inactive_for_cleanup(active: bool, last_activity: Instant, now: Instant) -> bool {
    const INACTIVE_LIMIT: Duration = Duration::from_secs(5 * 60);
    !active && now.saturating_duration_since(last_activity) >= INACTIVE_LIMIT
}

pub fn close_plan(tabs: &[Tab], anchor: Option<u64>, scope: CloseScope) -> ClosePlan {
    let empty = || ClosePlan {
        scope,
        targets: vec![],
        retained_home: None,
        needs_home: false,
    };
    let at = anchor.and_then(|id| tabs.iter().position(|tab| tab.session == id));
    if tabs.is_empty() || (!matches!(scope, CloseScope::All | CloseScope::Inactive) && at.is_none()) {
        return empty();
    }
    let mut targets = tabs
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, tab)| !tab.pinned)
        .filter(|(index, tab)| match scope {
            CloseScope::One => Some(*index) == at,
            CloseScope::Left => *index < at.unwrap(),
            CloseScope::Right => *index > at.unwrap(),
            CloseScope::Others => Some(*index) != at,
            CloseScope::All => true,
            CloseScope::Inactive => tab.inactive,
        })
        .map(|(_, tab)| tab.session)
        .collect::<Vec<_>>();
    let has_navigable_survivor = tabs
        .iter()
        .any(|tab| tab.navigable && !targets.contains(&tab.session));
    let retained_home = if !has_navigable_survivor {
        tabs.iter().find(|tab| tab.home).map(|tab| tab.session)
    } else {
        None
    };
    if let Some(home) = retained_home {
        targets.retain(|id| *id != home);
    }
    let needs_home = !targets.is_empty() && !has_navigable_survivor && retained_home.is_none();
    ClosePlan {
        scope,
        targets,
        retained_home,
        needs_home,
    }
}

/// The active identity survives closing any background tab. Only a closed active
/// tab consults the existing configured preference, then its physical neighbor.
pub fn active_after_remove(
    tabs: &[u64],
    active: u64,
    closing: u64,
    preferred: Option<u64>,
) -> Option<u64> {
    let exists = |id: u64| id != closing && tabs.contains(&id);
    if exists(active) {
        return Some(active);
    }
    if let Some(id) = preferred.filter(|id| exists(*id)) {
        return Some(id);
    }
    let at = tabs.iter().position(|id| *id == closing)?;
    tabs.iter()
        .skip(at + 1)
        .copied()
        .find(|id| exists(*id))
        .or_else(|| tabs[..at].iter().rev().copied().find(|id| exists(*id)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchProgress {
    Advance,
    Wait,
    Abort,
}
pub fn batch_progress(
    target: u64,
    live: &[u64],
    pending: Option<u64>,
    failed: Option<u64>,
    expired: bool,
) -> BatchProgress {
    if !live.contains(&target) {
        BatchProgress::Advance
    } else if !expired && pending == Some(target) && failed != Some(target) {
        BatchProgress::Wait
    } else {
        BatchProgress::Abort
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_arrows_and_directional_keypad_keys_switch_tabs() {
        for key in ["left", "up", "numpad4", "numpad8"] {
            assert_eq!(keyboard_tab_direction(key), Some(-1));
        }
        for key in ["right", "down", "numpad6", "numpad2"] {
            assert_eq!(keyboard_tab_direction(key), Some(1));
        }
        for key in ["2", "4", "6", "8", "numpad5", "tab", "space"] {
            assert_eq!(keyboard_tab_direction(key), None);
        }
    }

    fn directory(session: u64) -> Tab {
        Tab {
            session,
            navigable: true,
            home: false,
            pinned: false,
            inactive: false,
        }
    }
    fn home(session: u64) -> Tab {
        Tab {
            session,
            navigable: true,
            home: true,
            pinned: false,
            inactive: false,
        }
    }
    fn other(session: u64) -> Tab {
        Tab {
            session,
            navigable: false,
            home: false,
            pinned: false,
            inactive: false,
        }
    }
    #[test]
    fn scopes_capture_exact_identities_rightmost_first() {
        let tabs = [directory(10), home(20), other(30), directory(40), other(50)];
        assert_eq!(
            close_plan(&tabs, Some(30), CloseScope::Left).targets,
            vec![20, 10]
        );
        assert_eq!(
            close_plan(&tabs, Some(30), CloseScope::Right).targets,
            vec![50, 40]
        );
        assert_eq!(
            close_plan(&tabs, Some(40), CloseScope::Others).targets,
            vec![50, 30, 20, 10]
        );
        assert_eq!(
            close_plan(&tabs, Some(30), CloseScope::One).targets,
            vec![30]
        );
    }
    #[test]
    fn all_and_last_directory_end_on_home_without_reusing_a_path() {
        let plan = close_plan(&[directory(10), other(20)], None, CloseScope::All);
        assert_eq!(plan.targets, vec![20, 10]);
        assert!(plan.needs_home);
        let plan = close_plan(&[directory(10)], Some(10), CloseScope::One);
        assert_eq!(plan.targets, vec![10]);
        assert!(plan.needs_home);
        let plan = close_plan(&[home(10), directory(20), other(30)], None, CloseScope::All);
        assert_eq!(plan.targets, vec![30, 20]);
        assert_eq!(plan.retained_home, Some(10));
        assert!(!plan.needs_home);
        assert!(
            close_plan(&[home(10)], Some(10), CloseScope::One)
                .targets
                .is_empty()
        );
    }
    #[test]
    fn closing_others_from_settings_retains_a_home_not_an_arbitrary_directory() {
        let plan = close_plan(&[directory(10), other(20)], Some(20), CloseScope::Others);
        assert_eq!(plan.targets, vec![10]);
        assert!(plan.needs_home);
        let plan = close_plan(&[home(10), other(20)], Some(20), CloseScope::Others);
        assert!(plan.targets.is_empty());
        assert_eq!(plan.retained_home, Some(10));
    }
    #[test]
    fn stale_context_targets_are_noops_and_captured_sets_survive_reorder() {
        assert!(
            close_plan(&[directory(1)], Some(99), CloseScope::Left)
                .targets
                .is_empty()
        );
        let original = [directory(1), directory(2), directory(3)];
        let captured = close_plan(&original, Some(2), CloseScope::Right).targets;
        let reordered = [3, 99, 1, 2];
        assert_eq!(
            captured
                .into_iter()
                .filter(|id| reordered.contains(id))
                .collect::<Vec<_>>(),
            vec![3]
        );
    }
    #[test]
    fn pinned_identity_survives_every_close_scope_and_needs_no_recovery_home() {
        let tabs = [
            directory(10),
            Tab { pinned: true, inactive: true, ..directory(20) },
            Tab { inactive: true, ..directory(30) },
        ];
        for (scope, anchor) in [
            (CloseScope::One, Some(20)),
            (CloseScope::Left, Some(30)),
            (CloseScope::Right, Some(10)),
            (CloseScope::Others, Some(30)),
            (CloseScope::All, None),
            (CloseScope::Inactive, None),
        ] {
            let plan = close_plan(&tabs, anchor, scope);
            assert!(!plan.targets.contains(&20), "{scope:?}");
            assert!(!plan.needs_home);
        }
        assert_eq!(close_plan(&tabs, None, CloseScope::All).targets, vec![30, 10]);
        assert_eq!(close_plan(&tabs, None, CloseScope::Inactive).targets, vec![30]);
    }

    #[test]
    fn inactive_cleanup_uses_five_minutes_of_background_time() {
        let last = Instant::now();
        assert!(!inactive_for_cleanup(false, last, last + Duration::from_millis(299_999)));
        assert!(inactive_for_cleanup(false, last, last + Duration::from_secs(300)));
        assert!(!inactive_for_cleanup(true, last, last + Duration::from_secs(300)));

        let now = last + Duration::from_secs(600);
        assert!(inactive_for_cleanup(false, last, now));
        assert!(!inactive_for_cleanup(false, now, now));
    }

    #[test]
    fn closing_middle_or_background_tab_selects_the_right_identity() {
        let tabs = [10, 20, 30, 40];
        assert_eq!(active_after_remove(&tabs, 40, 20, Some(30)), Some(40));
        assert_eq!(active_after_remove(&tabs, 20, 20, Some(30)), Some(30));
        assert_eq!(active_after_remove(&tabs, 20, 20, Some(10)), Some(10));
        assert_eq!(active_after_remove(&tabs, 20, 20, None), Some(30));
        assert_eq!(active_after_remove(&tabs, 40, 40, None), Some(30));
    }
    #[test]
    fn async_completion_never_closes_a_replacement_index_or_new_tab() {
        let captured = 20;
        let live = [10, 30, 99];
        assert!(!live.contains(&captured));
        assert_eq!(
            batch_progress(captured, &live, None, None, false),
            BatchProgress::Advance
        );
        assert_eq!(active_after_remove(&live, 30, captured, None), Some(30));
    }
    #[test]
    fn save_failure_or_timeout_stops_the_batch_without_force_retry() {
        assert_eq!(
            batch_progress(2, &[1, 2], Some(2), None, false),
            BatchProgress::Wait
        );
        assert_eq!(
            batch_progress(2, &[1, 2], None, Some(2), false),
            BatchProgress::Abort
        );
        assert_eq!(
            batch_progress(2, &[1, 2], Some(2), None, true),
            BatchProgress::Abort
        );
        assert_eq!(
            batch_progress(2, &[1], None, None, true),
            BatchProgress::Advance
        );
    }
    #[test]
    fn every_scope_is_bounded_and_preserves_a_navigable_result() {
        for count in 1..=8 {
            let tabs = (0..count)
                .map(|i| if i == 0 { home(i) } else { directory(i) })
                .collect::<Vec<_>>();
            for anchor in 0..count {
                for scope in [
                    CloseScope::One,
                    CloseScope::Left,
                    CloseScope::Right,
                    CloseScope::Others,
                    CloseScope::All,
                ] {
                    let plan = close_plan(&tabs, Some(anchor), scope);
                    let has_survivor = tabs
                        .iter()
                        .any(|tab| tab.navigable && !plan.targets.contains(&tab.session));
                    assert!(has_survivor || plan.needs_home);
                    assert!(plan.targets.iter().all(|id| *id < count));
                    let mut unique = plan.targets.clone();
                    unique.sort();
                    unique.dedup();
                    assert_eq!(unique.len(), plan.targets.len());
                }
            }
        }
    }
}

/// Copy only a settled authoritative root, not a saved unconfirmed path.
pub(super) fn duplicate_root_ready(root:Option<&fm_contracts::LocatedFile>,path:&std::path::Path,
    state:&fm_contracts::LoadState,current:bool,view_root:Option<&fm_contracts::LocatedFile>)->bool {
    current && matches!(state,fm_contracts::LoadState::Complete|fm_contracts::LoadState::Empty|fm_contracts::LoadState::Partial(_))
        && root.is_some_and(|root|root.path==path&&Some(root)==view_root)
}
#[cfg(test)] mod duplicate_root_tests {
 use super::duplicate_root_ready;use fm_contracts::{LocatedFile,FileId,LoadState};
 fn root()->LocatedFile{LocatedFile{id:FileId{volume:1,object:2},path:"C:/owned/中文".into()}}
 #[test]fn settled_exact_root_can_duplicate(){let r=root();for state in [LoadState::Complete,LoadState::Empty,LoadState::Partial("supplemental".into())]{assert!(duplicate_root_ready(Some(&r),&r.path,&state,true,Some(&r)));}}
 #[test]fn loading_or_identity_missing_never_creates_failed_copy(){let r=root();assert!(!duplicate_root_ready(Some(&r),&r.path,&LoadState::Loading,true,Some(&r)));assert!(!duplicate_root_ready(None,&r.path,&LoadState::Complete,true,None));assert!(!duplicate_root_ready(Some(&r),&r.path,&LoadState::Failed("denied".into()),true,Some(&r)));}
 #[test]fn stale_or_different_root_rejected(){let r=root();let mut other=r.clone();other.id.object+=1;assert!(!duplicate_root_ready(Some(&r),&r.path,&LoadState::Complete,true,Some(&other)));assert!(!duplicate_root_ready(Some(&r),std::path::Path::new("C:/owned/other"),&LoadState::Complete,true,Some(&r)));assert!(!duplicate_root_ready(Some(&r),&r.path,&LoadState::Complete,false,Some(&r)));}
}

#[cfg(test)] mod duplicate_opaque_identity_tests {
 #[test]fn confirmed_zero_fields_are_not_locally_reinterpreted(){use fm_contracts::{LocatedFile,FileId,LoadState};let r=LocatedFile{id:FileId{volume:0,object:0},path:"C:/owned/opaque".into()};assert!(super::duplicate_root_ready(Some(&r),&r.path,&LoadState::Complete,true,Some(&r)));}
}
