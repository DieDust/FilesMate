//! Selection presentation only; opening, dragging and selection authority stay in the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SelectionIconMode {
    Replace,
    OverlayTopLeft,
}
impl SelectionIconMode {
    /// The shared checkbox paints a 16-DIP square. Its overlay must not claim
    /// the remaining thumbnail pixels, which belong to the file row.
    pub(crate) fn target_edge(self, icon_edge: f32) -> f32 {
        if self == Self::OverlayTopLeft { 16. } else { icon_edge }
    }
    pub(crate) fn for_view(large_icons: bool, _recursive: bool) -> Self {
        if large_icons { Self::OverlayTopLeft } else { Self::Replace }
    }
    pub(crate) fn hide_icon_on_hover(self) -> bool { self == Self::Replace }
    pub(crate) fn hover_group(self) -> &'static str {
        if self == Self::OverlayTopLeft { "directory-row" } else { "item-selection-icon" }
    }
    pub(crate) fn show_checked_without_hover(self, selected: bool) -> bool {
        self == Self::OverlayTopLeft && selected
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_large_icon_view_keeps_the_art_under_the_overlay() {
        for (icons, recursive, mode) in [
            (true, false, SelectionIconMode::OverlayTopLeft),
            (false, false, SelectionIconMode::Replace),
            (false, true, SelectionIconMode::Replace),
            (true, true, SelectionIconMode::OverlayTopLeft),
        ] {
            let actual = SelectionIconMode::for_view(icons, recursive);
            assert_eq!(actual, mode);
            assert_eq!(actual.hide_icon_on_hover(), mode == SelectionIconMode::Replace);
        }
    }
    #[test]
    fn checked_overlay_remains_visible_while_replacement_waits_for_hover() {
        assert!(SelectionIconMode::OverlayTopLeft.show_checked_without_hover(true));
        assert!(!SelectionIconMode::OverlayTopLeft.show_checked_without_hover(false));
        assert!(!SelectionIconMode::Replace.show_checked_without_hover(true));
        assert_eq!(SelectionIconMode::OverlayTopLeft.hover_group(), "directory-row");
        assert_eq!(SelectionIconMode::Replace.hover_group(), "item-selection-icon");
    }
    #[test]
    fn overlay_press_target_stays_at_the_check_for_every_large_icon_size() {
        for edge in [48., 72., 96., 128., 256.] {
            let toggle_edge=SelectionIconMode::OverlayTopLeft.target_edge(edge);
            let toggle=|x:f32,y:f32|x>=0.&&y>=0.&&x<toggle_edge&&y<toggle_edge;
            assert!(toggle(1.,1.)&&toggle(15.9,15.9));
            assert!(!toggle(16.,8.)&&!toggle(8.,16.));
            assert!(!toggle(edge/2.,edge/2.)&&!toggle(edge-1.,edge-1.));
            assert_eq!(SelectionIconMode::Replace.target_edge(edge),edge);
        }
    }
}
