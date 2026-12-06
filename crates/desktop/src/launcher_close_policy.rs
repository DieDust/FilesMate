//! Closing the last file window can keep the desktop services available.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LastWindowClosed {
    KeepBackground,
    Exit,
}

pub(super) fn can_reopen(show_tray_icon: bool, tray_ready: bool, activation_available: bool) -> bool {
    if show_tray_icon { tray_ready } else { activation_available }
}

pub(super) fn last_file_window_closed(keep_background: bool, can_reopen: bool) -> LastWindowClosed {
    if keep_background && can_reopen {
        LastWindowClosed::KeepBackground
    } else {
        LastWindowClosed::Exit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_requires_both_the_preference_and_a_reopen_route() {
        assert_eq!(last_file_window_closed(true, true), LastWindowClosed::KeepBackground);
        assert_eq!(last_file_window_closed(false, true), LastWindowClosed::Exit);
        assert_eq!(last_file_window_closed(true, false), LastWindowClosed::Exit);
        assert_eq!(last_file_window_closed(false, false), LastWindowClosed::Exit);
    }

    #[test]
    fn hidden_tray_relies_on_profile_activation() {
        assert!(can_reopen(false, false, true));
        assert!(!can_reopen(false, true, false));
        assert!(can_reopen(true, true, false));
        assert!(!can_reopen(true, false, true));
    }
}
