//! A paste must never capture the previous directory during asynchronous Open.
use std::path::Path;

pub(super) fn ready_target<'a>(path: &'a Path, current_directory: bool,
    capture_pending: bool, system_pending: bool, navigation_queued: bool) -> Option<&'a Path> {
    (current_directory && !capture_pending && !system_pending && !navigation_queued).then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn double_click_then_paste_never_falls_back_to_parent_at_any_open_boundary() {
        let parent = Path::new("C:/isolated/parent");
        let child = parent.join("target");
        // Capture response, native validation, queued navigation, first projection.
        for (path, current, capture, system, queued) in [
            (parent, true, true, false, false),
            (parent, true, false, true, false),
            (parent, true, false, false, true),
            (child.as_path(), false, false, false, false),
        ] {
            assert_eq!(ready_target(path, current, capture, system, queued), None);
        }
        assert_eq!(ready_target(&child, true, false, false, false), Some(child.as_path()));
    }
    #[test]
    fn failed_navigation_cannot_accept_paste_until_explicit_recovery() {
        let target = Path::new("C:/isolated/target");
        assert_eq!(ready_target(target, false, false, false, false), None);
        assert_eq!(ready_target(target, true, false, false, false), Some(target));
    }
}
