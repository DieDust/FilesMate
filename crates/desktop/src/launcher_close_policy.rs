//! Closing the last file window can keep the desktop services available.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LastWindowClosed {
    KeepBackground,
    Exit,
}

pub(super) fn last_file_window_closed(keep_background: bool, tray_ready: bool) -> LastWindowClosed {
    if keep_background && tray_ready {
        LastWindowClosed::KeepBackground
    } else {
        LastWindowClosed::Exit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_requires_both_the_preference_and_a_tray() {
        assert_eq!(last_file_window_closed(true, true), LastWindowClosed::KeepBackground);
        assert_eq!(last_file_window_closed(false, true), LastWindowClosed::Exit);
        assert_eq!(last_file_window_closed(true, false), LastWindowClosed::Exit);
        assert_eq!(last_file_window_closed(false, false), LastWindowClosed::Exit);
    }
}
