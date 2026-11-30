//! Keep navigation and window actions in the title bar while protecting filename width.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Plan {
    pub compact_modes: bool,
    pub inline_format: bool,
    pub label_default_open: bool,
}
pub(crate) const CHOICE_INSET: f32 = 2.;
pub(super) const TOOL_INSET: f32 = 2.;
pub(super) const TOOL_GAP: f32 = 2.;

pub(super) fn tool_group_width(items: &[f32]) -> f32 {
    items.iter().sum::<f32>() + TOOL_GAP * items.len().saturating_sub(1) as f32 + TOOL_INSET * 2. + 2.
}
pub(crate) fn document_choice_height(control: f32) -> f32 { (control - 4. - CHOICE_INSET * 2.).max(24.) }
pub(crate) fn document_choice_width(text: f32, gap: f32) -> f32 { (text.ceil() + gap * 2. + 2.).max(48.) }

pub(crate) fn plan(
    width: f32, gap: f32, edge: f32, font: f32, mode_labels: f32,
    format_choice: Option<f32>, default_open_label: Option<f32>,
) -> Plan {
    // Horizontal insets, three group gaps, short gaps inside controls, and the divider.
    let fixed = edge * 4. + gap * 6.5 + 3.;
    let title = edge + gap * 1.5 + font * 7.;
    let full_modes = mode_labels + 46.;
    let label_default_open = default_open_label.is_some_and(|label| {
        width >= fixed + title + full_modes + edge + gap * 2.5 + label
    });
    let fixed = fixed + default_open_label.map_or(0., |label| {
        if label_default_open { edge + gap * 2.5 + label } else { edge + gap }
    });
    let compact_modes = width < fixed + title + full_modes;
    let modes = if compact_modes { edge * 2. + 6. } else { full_modes };
    let inline_format = format_choice.is_some_and(|choice| {
        width >= fixed + title + modes + choice * 2. + CHOICE_INSET * 2. + 2. + gap
    });
    Plan { compact_modes, inline_format, label_default_open }
}
#[cfg(test)] mod tests {
    use super::*;
    #[test] fn localized_labels_keep_text_padding_and_group_inset() {
        for text in [24., 51., 89.4] {
            assert!(document_choice_width(text, 8.) >= text + 18.);
        }
        assert_eq!(document_choice_height(32.) + CHOICE_INSET * 2. + 2., 30.);
    }
    #[test] fn width_and_localized_labels_leave_room_for_file_identity() {
        let narrow = plan(360., 8., 24., 14., 110., Some(72.), Some(128.));
        assert!(narrow.compact_modes && !narrow.inline_format && !narrow.label_default_open);
        let medium = plan(510., 8., 24., 14., 110., Some(72.), Some(128.));
        assert!(!medium.compact_modes && !medium.inline_format && !medium.label_default_open);
        let wide = plan(850., 8., 24., 14., 110., Some(72.), Some(128.));
        assert!(!wide.compact_modes && wide.inline_format && wide.label_default_open);
        assert!(!plan(850., 8., 24., 14., 110., None, None).inline_format);
    }
}
