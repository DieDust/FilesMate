//! Visibility differs from enablement: omit unsupported or inapplicable rows,
//! but keep supported actions disabled when their current target is unavailable.
pub fn visible(key: &str, implemented: bool, selected: usize, directories: usize) -> bool {
    if !implemented {
        return false;
    }
    match key {
        "system-open" => selected == 1,
        "system-open-with" => selected == 1 && directories == 0,
        "system-terminal" => selected == 1 && directories == 1,
        "system-copy-path" | "manage-tags" | "collect-selection" | "move-target" => selected > 0,
        "lock-owners" => selected > 0 && selected <= 64,
        "bookmark-selection" => selected == 1,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn file_folder_and_multiple_selection_have_distinct_real_actions() {
        assert!(visible("system-open-with", true, 1, 0));
        assert!(!visible("system-open-with", true, 1, 1));
        assert!(visible("system-terminal", true, 1, 1));
        assert!(!visible("system-terminal", true, 1, 0));
        for key in ["system-open", "system-open-with", "system-terminal"] {
            assert!(!visible(key, true, 2, 0));
        }
        assert!(visible("manage-tags", true, 2, 0));
        assert!(visible("move-target", true, 2, 1));
        assert!(!visible("move-target", true, 0, 0));
        assert!(!visible("move-target", false, 1, 0));
        assert!(visible("system-copy-path", true, 2, 1));
        assert!(!visible("manage-tags", false, 1, 0));
        assert!(!visible("compress-selection", false, 1, 0));
        assert!(!visible("system-copy-path", true, 0, 0));
        assert!(visible("bookmark-selection", true, 1, 1));
        assert!(visible("bookmark-selection", true, 1, 0));
        assert!(!visible("bookmark-selection", true, 2, 2));
        assert!(visible("collect-selection", true, 2, 1));
        assert!(!visible("collect-selection", false, 2, 1));
        assert!(!visible("collect-selection", true, 0, 0));
    }
}

pub fn reason_key(reason: fm_application::context_menu::Disabled) -> &'static str {
    use fm_application::context_menu::{Disabled::*,Unavailable};
    match reason {
        SelectionPending=>"context.reason.pending",
        SelectionUnavailable=>"context.reason.unavailable",
        SelectItems=>"context.reason.select_items",
        SelectOne=>"context.reason.select_one",
        FilesOnly=>"context.reason.files",
        DirectoriesOnly=>"context.reason.folders",
        NoDestination=>"context.reason.destination",
        NoClipboard=>"context.reason.clipboard",
        MutationBlocked=>"context.reason.blocked",
        ModuleNotConnected=>"context.reason.not_connected",
        NotImplemented=>"context.reason.not_implemented",
        StaleContext=>"context.reason.stale",
        HostRejected=>"context.reason.host_rejected",
        ShellUnavailable(Unavailable::Busy|Unavailable::QueryRequired)=>"context.reason.windows_checking",
        ShellUnavailable(Unavailable::TimedOut)=>"context.reason.windows_timeout",
        ShellUnavailable(_)=>"context.reason.windows_unavailable",
    }
}

/// Quick uses a Directory-shaped query host. Window role, not its backing tab alone,
/// determines the default menu presentation. Saved customization still takes priority.
pub fn indexed_scene(is_primary:bool,is_directory:bool)->bool { !is_primary || !is_directory }
#[cfg(test)]mod scene_tests {
 use super::indexed_scene;
 #[test]fn quick_directory_shaped_host_is_always_indexed(){assert!(indexed_scene(false,true));assert!(indexed_scene(false,false));}
 #[test]fn ordinary_main_directory_stays_full(){assert!(!indexed_scene(true,true));}
 #[test]fn main_search_tab_stays_indexed(){assert!(indexed_scene(true,false));}
}
