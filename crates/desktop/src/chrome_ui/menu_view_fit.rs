//! Fit decisions for the native View menu. Keep command/font/hit sizes intact;
//! only replace illustrations with the existing linear command presentation.
pub(super) fn card_body_height(
    gap: f32,
    mode_height: f32,
    pane_height: f32,
    secondary_font: f32,
    command_height: f32,
    panes: usize,
    additional: usize,
) -> f32 {
    let pane_rows = (panes.saturating_add(2) / 3) as f32;
    let divider = gap * 2. + 1.;
    mode_height * 4.
        + gap * 1.5
        + divider
        + secondary_font * 1.5
        + gap
        + pane_height * pane_rows
        + gap * (pane_rows - 1.).max(0.)
        + if additional == 0 {
            0.
        } else {
            divider + additional as f32 * command_height
        }
}

pub(super) fn needs_compact(card_height: f32, viewport_height: f32) -> bool {
    // Same 8 DIP top/bottom inset as place_menu_inset. Invalid geometry must not
    // select a tall presentation and hide commands while layout is being sized.
    !card_height.is_finite()
        || !viewport_height.is_finite()
        || card_height > (viewport_height - 16.).max(0.)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_view_commands_fit_at_175_percent_without_squeezing_rows() {
        let card = card_body_height(8., 56., 65.5, 13., 27., 6, 5) + 18.;
        let viewport = 500.571;
        assert!(needs_compact(card, viewport));
        // Actual root: four modes, six pane choices, five additional commands,
        // and one separator. Preserve all 27 DIP rows and 8 DIP shell padding.
        let commands = 15. * 27. + 7. + 18.;
        assert!(commands <= viewport - 16.);
        assert!(!needs_compact(card, 950.));
    }

    #[test]
    fn card_presentation_changes_at_the_real_inset_boundary() {
        let card = 600.;
        assert!(needs_compact(card, 615.99));
        assert!(!needs_compact(card, 616.));
        assert!(!needs_compact(card, 616.01));
    }

    #[test]
    fn invalid_or_tiny_viewports_choose_the_existing_scrollable_commands() {
        for height in [0., 1., 15., f32::NAN, f32::INFINITY] {
            assert!(needs_compact(600., height));
        }
        assert!(needs_compact(f32::NAN, 950.));
    }

    #[test]
    fn pane_rows_and_optional_section_share_the_card_measurement() {
        let size = |panes, extra| card_body_height(8., 56., 65.5, 13., 27., panes, extra);
        assert_eq!(size(3, 0), size(1, 0));
        assert_eq!(size(4, 0) - size(3, 0), 73.5);
        assert_eq!(size(6, 5) - size(6, 0), 152.);
    }
}
