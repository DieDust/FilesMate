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

pub(super) fn shell_block_reason(history_unknown: bool, ids_exhausted: bool, busy: bool) -> Option<&'static str> {
    if history_unknown {
        Some("context.reason.blocked")
    } else if ids_exhausted {
        Some("context.reason.host_rejected")
    } else {
        busy.then_some("请等待当前文件操作结束")
    }
}

pub(super) fn reason_key(reason: fm_application::context_menu::Disabled, shell_block: Option<&'static str>) -> &'static str {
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
        MutationBlocked=>shell_block.unwrap_or("context.reason.host_rejected"),
        ModuleNotConnected=>"context.reason.not_connected",
        NotImplemented=>"context.reason.not_implemented",
        StaleContext=>"context.reason.stale",
        HostRejected=>"context.reason.host_rejected",
        ShellUnavailable(Unavailable::Busy|Unavailable::QueryRequired)=>"context.reason.windows_checking",
        ShellUnavailable(Unavailable::TimedOut)=>"context.reason.windows_timeout",
        ShellUnavailable(_)=>"context.reason.windows_unavailable",
    }
}

#[cfg(test)]
mod shell_block_tests {
    use super::*;
    use fm_application::context_menu::Disabled;

    #[test]
    fn only_unknown_history_reports_a_history_write_block() {
        let busy = shell_block_reason(false, false, true);
        assert_eq!(reason_key(Disabled::MutationBlocked, busy), "请等待当前文件操作结束");
        let history = shell_block_reason(true, false, true);
        assert_eq!(reason_key(Disabled::MutationBlocked, history), "context.reason.blocked");
        assert_eq!(shell_block_reason(false, true, false), Some("context.reason.host_rejected"));
        assert_eq!(shell_block_reason(false, false, false), None);
    }
}
