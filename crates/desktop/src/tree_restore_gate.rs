//! Serialize explicit selection/reveal after initial tree expansion, without retrying commands.
pub(super) fn wait(initial_expansion_pending:bool,session_loading:bool)->bool {
    initial_expansion_pending || session_loading
}
#[cfg(test)]mod tests{
 use super::*;
 #[test]fn complete_old_view_does_not_admit_restore_before_initial_expand(){assert!(wait(true,false));}
 #[test]fn submitted_expand_retains_restore_until_terminal_projection(){assert!(wait(false,true));assert!(!wait(false,false));}
 #[test]fn ordinary_ready_navigation_is_not_delayed(){assert!(!wait(false,false));}
}
