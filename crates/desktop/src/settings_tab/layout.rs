//! Width decisions only; all presentation roles come from the host's shared metrics.
#[derive(Clone, Copy, Debug)]
pub struct Layout {
    pub navigation_width: f32,
    pub compact_navigation: bool,
    pub content_width: f32,
    pub padding: f32,
    pub font_columns: bool,
}
impl Layout {
    pub fn new(
        width: f32,
        navigation: f32,
        compact: f32,
        padding: f32,
        gap: f32,
        font: f32,
    ) -> Self {
        let width = if width.is_finite() {
            width.max(160.)
        } else {
            800.
        };
        // Keep enough room for a settings row before showing the labelled rail.
        // Growing the window must not suddenly make its content narrower than a card.
        let compact_navigation = width - navigation - padding * 2. < 560.;
        let navigation_width = if compact_navigation {
            compact
        } else {
            navigation
        }
        .min(width * 0.4)
        .max(0.);
        let available = (width - navigation_width).max(0.);
        let padding = padding.min(available / 12.).max(gap.min(available / 4.));
        // The approved main-window settings tab uses the available content width.
        // The historical 720-DIP appearance page is a reference size, not a cap
        // for every settings page on wide windows.
        let content_width = (available - padding * 2.).max(0.);
        Self {
            navigation_width,
            compact_navigation,
            content_width,
            padding,
            font_columns: Self::font_columns(content_width, gap * 2., font),
        }
    }
    pub fn row_stacks(width: f32) -> bool {
        !width.is_finite() || width < 560.
    }
    pub fn font_columns(width: f32, padding: f32, font: f32) -> bool {
        // TypographyFields_SizeChanged uses the inner field grid, not the card width.
        // Larger labels and numeric selectors need room before returning to two columns.
        width.is_finite()
            && font.is_finite()
            && Self::row_inner_width(width, padding) >= 540. * (font / 13.).max(1.)
    }
    fn row_inner_width(width: f32, padding: f32) -> f32 {
        (width - padding * 2. - 2.).max(0.) // The enclosing card's border edges.
    }
    pub fn label_width(width: f32, padding: f32, gap: f32) -> f32 {
        ((Self::row_inner_width(width, padding) - gap * 2.5).max(0.) * 0.4).min(gap * 40.)
    }
    pub fn action_width(width: f32, padding: f32, gap: f32) -> f32 {
        let inner = Self::row_inner_width(width, padding);
        if Self::row_stacks(width) {
            inner
        } else {
            (inner - gap * 2.5).max(0.) * 0.6
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ThemeTiles {
    pub horizontal: bool,
    pub tile_width: f32,
    pub preview_width: f32,
    pub preview_height: f32,
}
impl ThemeTiles {
    pub fn new(available: f32, gap: f32, font: f32) -> Self {
        let inset = gap + 2.; // Shared half-gap padding and the two border edges.
        let minimum = (gap * 8. + inset).max(font * 2. + inset);
        let horizontal = available >= minimum * 3. + gap * 2.;
        let tile_width = if horizontal {
            ((available - gap * 2.) / 3.).min(gap * 12. + inset)
        } else {
            available.max(0.)
        };
        let preview_width = if horizontal {
            (tile_width - inset).max(0.)
        } else {
            (gap * 6.).min((tile_width - inset).max(0.) / 3.)
        };
        Self {
            horizontal,
            tile_width,
            preview_width,
            preview_height: preview_width * 7. / 12.,
        }
    }
}

/// Reveal the first expanded group with the smallest scroll, preserving its start
/// if it is taller than the viewport. Coordinates are measured in the same frame.
pub fn reveal_offset(current: f32, top: f32, bottom: f32, start: f32, end: f32) -> f32 {
    if ![current, top, bottom, start, end]
        .iter()
        .all(|v| v.is_finite())
        || bottom <= top
        || end <= start
    {
        return current;
    }
    let delta = if start < top {
        top - start
    } else if end > bottom {
        -(end - bottom).min(start - top)
    } else {
        0.
    };
    (current + delta).min(0.)
}

/// Locate a setting in context and keep tall section titles in view.
pub(super) fn search_reveal_offset(
    current: f32, maximum: f32, top: f32, bottom: f32, start: f32, end: f32,
) -> f32 {
    let inset = 14.;
    let visible_top = top + inset;
    let visible_bottom = bottom - inset;
    let height = visible_bottom - visible_top;
    if ![current, maximum, height, start, end].into_iter().all(f32::is_finite)
        || maximum < 0. || height <= 0. || end <= start
    {
        return current;
    }
    if start >= visible_top && end <= visible_bottom {
        return current;
    }
    let shift = if end - start >= height {
        visible_top - start
    } else {
        (visible_top + visible_bottom - start - end) / 2.
    };
    (current + shift).clamp(-maximum, 0.)
}
pub fn preview_size(text: &str, applied: f32, min: f32, max: f32) -> f32 {
    text.trim()
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite() && (min..=max).contains(v))
        .unwrap_or(applied)
}
pub fn opacity_value(text: &str) -> Option<u8> {
    text.trim()
        .parse::<u8>()
        .ok()
        .filter(|value| (fm_settings::runtime_preferences::MIN_BACKGROUND_OPACITY..=fm_settings::runtime_preferences::MAX_BACKGROUND_OPACITY).contains(value))
}
pub fn opacity_at(x: f32, width: f32) -> Option<u8> {
    if !x.is_finite() || !width.is_finite() || width <= 0. {
        return None;
    }
    let min = fm_settings::runtime_preferences::MIN_BACKGROUND_OPACITY as f32;
    let span = (fm_settings::runtime_preferences::MAX_BACKGROUND_OPACITY - fm_settings::runtime_preferences::MIN_BACKGROUND_OPACITY) as f32;
    Some((min + (x / width).clamp(0., 1.) * span).round() as u8)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_focus_centers_a_hidden_row_or_aligns_a_tall_section() {
        assert_eq!(search_reveal_offset(-40., 700., 100., 500., 240., 290.), -40.);
        assert_eq!(search_reveal_offset(-40., 700., 100., 500., 560., 610.), -325.);
        assert_eq!(search_reveal_offset(-40., 700., 100., 500., 580., 1000.), -506.);
        assert_eq!(search_reveal_offset(-40., 175., 100., 500., 560., 610.), -175.);
        assert_eq!(search_reveal_offset(-40., 700., 0., 0., 40., 60.), -40.);
    }
    #[test]
    fn narrow_settings_keep_navigation_and_actions_inside_the_viewport() {
        for width in [320., 500., 640., 800., 1200.] {
            let layout = Layout::new(width, 240., 52., 32., 8., 13.);
            assert!(layout.content_width > 0.);
            assert!(
                layout.navigation_width + layout.content_width + layout.padding * 2.
                    <= width + 0.01
            );
            assert_eq!(layout.compact_navigation, width < 864.);
            assert_eq!(layout.font_columns, layout.content_width >= 574.);
        }
        assert!(Layout::new(1200., 240., 52., 32., 8., 13.).font_columns);
        assert!(!Layout::new(640., 240., 52., 32., 8., 13.).font_columns);
        assert_eq!(
            Layout::new(2000., 240., 52., 32., 8., 13.).content_width,
            1696.
        );
        assert!(!Layout::font_columns(573., 16., 13.));
        assert!(Layout::font_columns(574., 16., 13.));
    }
    #[test]
    fn large_fonts_stack_until_both_field_columns_fit() {
        assert!(Layout::font_columns(900., 16., 13.));
        assert!(!Layout::font_columns(900., 16., 24.));
        assert!(Layout::font_columns(1050., 16., 24.));
        assert!(!Layout::font_columns(1050., 16., f32::NAN));
        for width in 160..=1800 {
            let width = width as f32;
            let action = Layout::action_width(width, 18., 8.);
            let label = Layout::label_width(width, 18., 8.);
            let occupied = if Layout::row_stacks(width) {
                action
            } else {
                label + 20. + action
            };
            assert!(occupied + 38. <= width + 0.01);
        }
    }
    #[test]
    fn invalid_draft_size_does_not_change_the_applied_preview() {
        for value in ["NaN", "inf", "25", "bad", ""] {
            assert_eq!(preview_size(value, 13., 10., 24.), 13.);
        }
        assert_eq!(preview_size("24", 13., 10., 24.), 24.);
    }
    #[test]
    fn opacity_edits_respect_the_existing_preference_range() {
        for invalid in ["", "5", "14", "101", "80.5", "NaN", "-1", "80%"] {
            assert_eq!(opacity_value(invalid), None);
        }
        assert_eq!(opacity_value(" 15 "), Some(15));
        assert_eq!(opacity_value(" 73 "), Some(73));
        assert_eq!(opacity_at(-20., 200.), Some(15));
        assert_eq!(opacity_at(100., 200.), Some(58));
        assert_eq!(opacity_at(250., 200.), Some(100));
        assert_eq!(opacity_at(10., 0.), None);
        assert_eq!(opacity_at(f32::NAN, 200.), None);
        assert_eq!(opacity_at(10., f32::INFINITY), None);
    }
    #[test]
    fn theme_options_never_wrap_two_plus_one_or_exceed_the_action_width() {
        for font in [13., 24.] {
            for width in [160., 240., 309., 523., 524., 900., 1800.] {
                let available = Layout::action_width(width, 18., 8.);
                let tiles = ThemeTiles::new(available, 8., font);
                let occupied = if tiles.horizontal {
                    tiles.tile_width * 3. + 16.
                } else {
                    tiles.tile_width
                };
                assert!(occupied <= available + 0.01);
                assert!(tiles.preview_width >= 0.);
            }
        }
        assert!(ThemeTiles::new(309., 8., 13.).horizontal);
        assert!(!ThemeTiles::new(237., 8., 13.).horizontal);
        assert!(ThemeTiles::new(238., 8., 13.).horizontal);
        assert!(Layout::action_width(560., 18., 8.) < Layout::action_width(559., 18., 8.));
    }
    #[test]
    fn expansion_reveals_only_the_missing_part_and_handles_oversized_groups() {
        assert_eq!(reveal_offset(-100., 20., 420., 80., 380.), -100.);
        assert_eq!(reveal_offset(-100., 20., 420., 360., 500.), -180.);
        assert_eq!(reveal_offset(-100., 20., 420., 360., 900.), -440.);
        assert_eq!(reveal_offset(-100., 20., 420., -10., 200.), -70.);
        assert_eq!(reveal_offset(0., 20., 420., -10., 200.), 0.);
        assert_eq!(reveal_offset(-100., 20., 420., 20., 900.), -100.);
        assert_eq!(reveal_offset(-100., 20., 20., 80., 500.), -100.);
        assert_eq!(reveal_offset(-100., 20., 420., f32::NAN, 500.), -100.);
    }
}
