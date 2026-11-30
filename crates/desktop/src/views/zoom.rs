use crate::{Browser, record};
use fm_settings::view_preferences::{IconSize, ViewMode};
use gpui::{Context, ScrollWheelEvent, px};

fn next(mode: ViewMode, size: IconSize, delta: f32) -> (ViewMode, IconSize) {
    if !delta.is_finite() || delta == 0. {
        return (mode, size);
    }
    if mode == ViewMode::Details {
        return if delta > 0. {
            (ViewMode::Icons, IconSize::Small)
        } else {
            (mode, size)
        };
    }

    let sizes = IconSize::ALL;
    let at = sizes.iter().position(|v| *v == size).unwrap_or(1);
    if mode == ViewMode::Icons && at == 0 && delta < 0. {
        return (ViewMode::Details, size);
    }
    // List and TypeCards retain their previous entry into the icon sequence.
    let at = if delta > 0. {
        (at + 1).min(sizes.len() - 1)
    } else {
        at.saturating_sub(1)
    };
    (ViewMode::Icons, sizes[at])
}

impl Browser {
    pub(super) fn directory_zoom(&mut self, e: &ScrollWheelEvent, cx: &mut Context<Self>) -> bool {
        if !e.modifiers.control || e.modifiers.shift || e.modifiers.alt || self.naming.is_some() {
            return false;
        }
        let tab = &self.tabs[self.active];
        if tab.kind != crate::TabKind::Directory || tab.sleeping || tab.unavailable || tab.relocating {
            return false;
        }
        let delta = f32::from(e.delta.pixel_delta(px(20.)).y);
        if !delta.is_finite() || delta == 0. {
            return false;
        }
        let session = tab.session.id;
        let view = self.active_folder_view(cx);
        let target = next(view.mode, view.icon_size, delta);
        if target == (view.mode, view.icon_size)
            && (view.mode == ViewMode::Details || !self.recursive_view())
        {
            // Consume Ctrl+wheel at the endpoints without changing settings or scrolling.
            return true;
        }
        if !self.ordinary_view(cx) {
            return false;
        }

        let (mode, size) = target;
        self.change_folder_view(|view| { view.mode = mode; view.icon_size = size; }, cx);
        record(serde_json::json!({
            "event": "directory_icon_zoom",
            "mode": mode,
            "size": size,
            "session": session
        }));
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{IconSize, ViewMode::*, next};
    use ::core::prelude::v1::test;
    use IconSize::*;

    #[test]
    fn wheel_steps_follow_all_existing_sizes_in_both_directions() {
        assert_eq!(IconSize::ALL, [Small, Medium, Large, ExtraLarge, Huge, Jumbo, Maximum]);
        for pair in IconSize::ALL.windows(2) {
            assert_eq!(next(Icons, pair[0], 1.), (Icons, pair[1]));
            assert_eq!(next(Icons, pair[1], -1.), (Icons, pair[0]));
        }
        assert_eq!(next(Icons, Maximum, 1.), (Icons, Maximum));
    }

    #[test]
    fn details_is_the_step_below_small_icons_regardless_of_saved_size() {
        assert_eq!(next(Icons, Small, -1.), (Details, Small));
        for size in IconSize::ALL {
            assert_eq!(next(Details, size, 1.), (Icons, Small));
            assert_eq!(next(Details, size, -1.), (Details, size));
        }
    }

    #[test]
    fn no_vertical_delta_preserves_state_and_other_view_modes_keep_legacy_entry() {
        for delta in [0., -0., f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(next(Details, Large, delta), (Details, Large));
            assert_eq!(next(Icons, Small, delta), (Icons, Small));
        }
        for mode in [List, TypeCards] {
            assert_eq!(next(mode, Small, -1.), (Icons, Small));
            assert_eq!(next(mode, Medium, 1.), (Icons, Large));
        }
    }
}
