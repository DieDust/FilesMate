//! Pointer ownership shared by selection, menus and folder drops.
use crate::item_interaction::{NameHit, name_contains};
use gpui::{Pixels, Point};

#[derive(Clone, Default)]
pub(super) struct RowPointer {
    pub name: NameHit,
    pub item: NameHit,
    pub control: NameHit,
}

impl RowPointer {
    pub fn hits(&self, position: Point<Pixels>) -> (bool, bool, bool) {
        let position = Some(position);
        (name_contains(&self.name, position), name_contains(&self.item, position),
            name_contains(&self.control, position))
    }

    pub fn target(&self, position: Point<Pixels>) -> PressTarget {
        let (name, item, control) = self.hits(position);
        press_target(name, item, control)
    }
}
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
    use gpui::{Bounds, point, px, size};

    #[test]
    fn row_pointer_uses_the_painted_item_and_leaves_gutters_and_controls_unclaimed() {
        let pointer = RowPointer::default();
        let rect = |left, top, width, height| {
            Bounds::new(point(px(left), px(top)), size(px(width), px(height)))
        };
        pointer.item.borrow_mut().push(rect(30., 12., 95., 26.));
        pointer.name.borrow_mut().push(rect(29., 16., 32., 15.));
        pointer.control.borrow_mut().push(rect(30., 12., 8., 9.));
        for (x, y, expected) in [
            (25., 20., PressTarget::Blank),
            (29., 20., PressTarget::Item),
            (32., 20., PressTarget::Control),
            (118., 20., PressTarget::Item),
            (125., 20., PressTarget::Blank),
            (42., 38., PressTarget::Blank),
        ] {
            assert_eq!(pointer.target(point(px(x), px(y))), expected, "{x}, {y}");
        }
    }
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
