//! Signed horizontal translation for explicitly opted-in PDF page inputs.
//! The input's flex row centers its line box vertically. All coordinate users
//! subtract this same value, so centering also moves caret, selection and IME.

/// Reserve a pixel for the end caret. Oversized edits scroll as in ordinary
/// inputs; fitting text is centered by its shaped advance width, independent
/// of the active selection edge and without applying the display scale twice.
pub(super) fn page_text_scroll(viewport_width: f32, line_width: f32, caret_x: f32) -> f32 {
    if line_width + 1. <= viewport_width {
        -(viewport_width - line_width) * 0.5
    } else {
        (caret_x - viewport_width + 5.).max(0.)
    }
}

#[cfg(test)]
mod tests {
    use super::page_text_scroll;

    fn close(a: f32, b: f32) {
        assert!((a - b).abs() < 0.0001, "{a} != {b}");
    }

    #[test]
    fn one_to_three_digits_have_equal_advance_insets_at_each_host_width() {
        for outer_width in [36., 48., 56.] {
            // Two 4px paddings and two 1px borders, as rendered by Input.
            let width = outer_width - 10.;
            for digits in 1..=3 {
                let text_width = digits as f32 * 7.;
                let scroll = page_text_scroll(width, text_width, text_width);
                close(-scroll, width - (text_width - scroll));
                assert!(text_width - scroll + 1. <= width);
            }
        }
    }

    #[test]
    fn home_end_and_selection_direction_do_not_move_a_fitting_page() {
        let start = page_text_scroll(38., 21., 0.);
        for caret in [0., 7., 14., 21.] {
            close(start, page_text_scroll(38., 21., caret));
        }
    }

    #[test]
    fn painted_positions_round_trip_through_the_existing_hit_test_formula() {
        for width in [26., 38., 46.] {
            for text_width in [0., 7., 21., 70.] {
                for caret in [0., text_width * 0.5, text_width] {
                    let scroll = page_text_scroll(width, text_width, caret);
                    for glyph_x in [0., text_width * 0.5, text_width] {
                        let painted = 100. + glyph_x - scroll;
                        let hit_x = painted - 100. + scroll;
                        close(glyph_x, hit_x);
                    }
                    // Selection and IME use these same endpoint equations.
                    close((100. + text_width - scroll) - (100. - scroll), text_width);
                }
            }
        }
    }

    #[test]
    fn overflow_keeps_the_active_caret_visible_and_releases_on_shorter_edits() {
        for caret in [0., 7., 21., 42., 70.] {
            let scroll = page_text_scroll(26., 70., caret);
            assert!((0. ..=26.).contains(&(caret - scroll)));
        }
        assert!(page_text_scroll(26., 70., 70.) > 0.);
        assert!(page_text_scroll(26., 7., 7.) < 0.);
    }

    #[test]
    fn an_exact_fit_reserves_the_caret_instead_of_clipping_it() {
        for width in [1., 26., 38.] {
            let scroll = page_text_scroll(width, width, width);
            close(scroll, 5.);
        }
    }

    #[test]
    fn logical_center_stays_the_same_at_common_display_scales() {
        let width = 26.;
        let text_width = 7.;
        let scroll = page_text_scroll(width, text_width, text_width);
        for scale in [1., 1.25, 1.5, 1.75, 2.] {
            let physical_left = -scroll * scale;
            let physical_right = (width - (text_width - scroll)) * scale;
            close(physical_left, physical_right);
        }
    }
}
