//! Fit complete control groups to the floating reader's logical client width.

use super::super::header_layout::tool_group_width;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Arrangement {
    Centered,
    Inline,
    Wrapped,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct TextWidths {
    pub mode: f32,
    pub page_number: f32,
    pub page_total: f32,
    pub percent: f32,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Plan {
    pub arrangement: Arrangement,
    pub mode_width: f32,
    pub page_number_width: f32,
    pub page_total_width: f32,
    pub percent_width: f32,
    pub zoom_steps: bool,
    pub gap: f32,
}

// The existing navigation and Find controls own their 28-DIP hit targets.
const SHORT_ACTION: f32 = 28.;

pub(crate) fn plan(width: f32, inset: f32, theme_gap: f32, action: f32, text: TextWidths) -> Plan {
    let mode_width = (text.mode.ceil() + 12.).max(44.);
    let page_number_width = (text.page_number.ceil() + 10.).max(32.);
    let page_total_width = text.page_total.ceil() + 2.;
    let percent_width = (text.percent.ceil() + 10.).max(52.);
    let gap = (theme_gap * 0.5).clamp(3., 8.);
    let reading = SHORT_ACTION + gap + tool_group_width(&[mode_width; 2]);
    let pages = tool_group_width(&[action, page_number_width, page_total_width, action]);
    let trailing_tools = SHORT_ACTION + action * 2. + gap * 3.;
    let wide = tool_group_width(&[action, percent_width, action]) + trailing_tools;
    let compact = tool_group_width(&[percent_width]) + trailing_tools;
    // The outer preview frame contributes two 1-DIP borders.
    let available = width - inset * 2. - 2.;
    let centered = available >= reading.max(wide) * 2. + pages + gap * 2.;
    let zoom_steps = available >= reading + pages + wide + gap * 2.;
    let arrangement = if centered {
        Arrangement::Centered
    } else if available >= reading + pages + compact + gap * 2. {
        Arrangement::Inline
    } else {
        Arrangement::Wrapped
    };
    Plan {
        arrangement,
        mode_width,
        page_number_width,
        page_total_width,
        percent_width,
        zoom_steps,
        gap,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_steps_fit_before_a_centered_layout_is_possible() {
        let normal = TextWidths { mode: 29., page_number: 14., page_total: 28., percent: 37. };
        let centered = plan(760., 10., 8., 25., normal);
        assert_eq!(centered.arrangement, Arrangement::Centered);
        assert!(centered.zoom_steps);
        let inline = plan(420., 10., 8., 25., normal);
        assert_eq!(inline.arrangement, Arrangement::Inline);
        assert!(!inline.zoom_steps);
        let inline_with_zoom = plan(465., 10., 8., 25., normal);
        assert_eq!(inline_with_zoom.arrangement, Arrangement::Inline);
        assert!(inline_with_zoom.zoom_steps);
    }

    #[test]
    fn long_labels_and_large_page_counts_keep_their_width_in_the_narrow_layout() {
        let text = TextWidths { mode: 55., page_number: 42., page_total: 52., percent: 44. };
        let narrow = plan(360., 10., 8., 34., text);
        assert_eq!(narrow.arrangement, Arrangement::Wrapped);
        assert_eq!(narrow.mode_width, 67.);
        assert_eq!(narrow.page_number_width, 52.);
        assert!(narrow.page_total_width > text.page_total);
        assert!(narrow.percent_width > text.percent);
        let inset = 10.;
        let width = 360. - inset * 2. - 2.;
        let reading_row = SHORT_ACTION * 2. + 34. + tool_group_width(&[narrow.mode_width; 2]) + narrow.gap * 3.;
        let settings_row = tool_group_width(&[34., narrow.page_number_width, narrow.page_total_width, 34.])
            + tool_group_width(&[narrow.percent_width]) + narrow.gap;
        assert!(reading_row <= width && settings_row <= width);
    }
}
