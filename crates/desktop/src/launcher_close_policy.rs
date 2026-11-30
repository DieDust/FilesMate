//! Folder window retention and launcher residency follow independent preferences.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LastWindowClosed {
    KeepLauncher,
    Exit,
}

pub(super) fn hide_file_window(keep_background: bool, tray_ready: bool) -> bool {
    keep_background && tray_ready
}

pub(super) fn last_file_window_closed(keep_launcher: bool, tray_ready: bool) -> LastWindowClosed {
    if keep_launcher && tray_ready {
        LastWindowClosed::KeepLauncher
    } else {
        LastWindowClosed::Exit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launcher_can_stay_resident_after_its_last_file_window_is_destroyed() {
        assert!(!hide_file_window(false, true));
        assert_eq!(last_file_window_closed(true, true), LastWindowClosed::KeepLauncher);
    }

    #[test]
    fn full_background_hides_the_file_window_and_requires_a_tray() {
        assert!(hide_file_window(true, true));
        assert!(!hide_file_window(true, false));
    }

    #[test]
    fn no_launcher_or_no_tray_allows_normal_exit() {
        assert_eq!(last_file_window_closed(false, true), LastWindowClosed::Exit);
        assert_eq!(last_file_window_closed(true, false), LastWindowClosed::Exit);
        assert_eq!(last_file_window_closed(false, false), LastWindowClosed::Exit);
    }
}
