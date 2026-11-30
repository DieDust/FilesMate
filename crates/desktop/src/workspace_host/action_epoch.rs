//! A focus notification does not change the meaning of an already accepted action.
//! All node properties, routing generations and active command context still do.
use fm_platform_windows::accessibility::TreeUpdate;

pub(super) fn changed(previous: Option<&TreeUpdate>, current: &TreeUpdate, context_changed: bool) -> bool {
    let Some(previous) = previous else { return true; };
    context_changed || previous.nodes != current.nodes || previous.tree != current.tree
        || previous.tree_id != current.tree_id
}
