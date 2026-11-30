//! Pure decisions shared by painted controls and their event adapters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PressTarget { Control, Item, Blank }

pub(crate) fn press_target(name: bool, item: bool, control: bool) -> PressTarget {
    if control { PressTarget::Control }
    else if name || item { PressTarget::Item }
    else { PressTarget::Blank }
}

// Right click on a tree control belongs to its row; gaps belong to the directory.
pub(crate) fn context_targets_item(name: bool, item: bool, control: bool) -> bool {
    !matches!(press_target(name,item,control), PressTarget::Blank)
}

pub(crate) fn header_radius(control: f32, height: f32) -> f32 {
    control.min(height * 0.5).max(0.)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn context_menu_ignores_row_gutters_but_accepts_item_and_tree_control() {
        assert!(!context_targets_item(false,false,false));
        assert!(context_targets_item(true,false,false));
        assert!(context_targets_item(false,true,false));
        assert!(context_targets_item(false,false,true));
    }
    #[test]
    fn recursive_arrow_is_a_control_even_when_its_pixels_overlap_a_row_region() {
        for name in [false, true] { for item in [false, true] {
            assert_eq!(press_target(name, item, true), PressTarget::Control);
        }}
        assert_eq!(press_target(false, false, false), PressTarget::Blank);
        assert_eq!(press_target(true, false, false), PressTarget::Item);
        assert_eq!(press_target(false, true, false), PressTarget::Item);
    }
    #[test]
    fn header_corners_keep_the_command_radius_and_fit_short_headers() {
        assert_eq!(header_radius(8., 24.), 8.);
        assert_eq!(header_radius(8., 6.), 3.);
        assert_eq!(header_radius(0., 24.), 0.);
    }
}
