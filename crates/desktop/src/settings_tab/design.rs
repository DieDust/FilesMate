//! Shared geometry for the settings tab at 100% application text scale.
//! Values are GPUI logical pixels: the framework applies monitor DPI exactly once.
//! This module contains geometry only; colors, font families, focus and selection
//! are provided by the host's shared theme and control services.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Design {
    pub text_scale: f32,
    pub heading: f32,
    pub card_title: f32,
    pub field: f32,
    pub description: f32,
    pub card_padding: f32,
    pub card_gap: f32,
    pub section_gap: f32,
    pub row_padding: f32,
    pub column_gap: f32,
    pub control_height: f32,
    pub toggle_width: f32,
    pub toggle_height: f32,
    pub toggle_thumb: f32,
    pub navigation_height: f32,
    overview: bool,
}

impl Design {
    pub fn standard() -> Self {
        use crate::ui_style::Typography as T;
        Self { text_scale: 1., heading: T::PAGE, card_title: T::SECTION,
            field: T::BODY, description: T::HELP, card_padding: 16., card_gap: 10.,
            section_gap: 16., row_padding: 6., column_gap: 16.,
            control_height: T::CONTROL_HEIGHT, toggle_width: 38., toggle_height: 22.,
            toggle_thumb: 16., navigation_height: T::NAVIGATION_HEIGHT, overview: true }
    }
    /// Resizing reflows the page without changing typography or control sizes.
    /// GPUI applies monitor DPI independently of these logical metrics.
    pub fn for_width(_width: f32) -> Self { Self::standard() }
    pub fn is_overview(&self) -> bool { self.overview }

    pub fn page(&self, width: f32) -> PageGeometry {
        self.page_with_content_limit(width, 1000.)
    }

    pub fn page_with_content_limit(&self, width: f32, max_content: f32) -> PageGeometry {
        let width = if width.is_finite() { width.max(160.) } else { 1120. };
        let compact = width < 680.;
        let rail = if compact { 46. } else { (width * 0.18).clamp(176., 212.) };
        let padding = if compact { 12. } else { 20. };
        let content = (width - rail - padding * 2.).clamp(0., max_content.max(0.));
        PageGeometry { rail, compact, padding, content }
    }

    pub fn panel(&self, width: f32) -> PanelGeometry {
        let width = if width.is_finite() { width.max(0.) } else { 0. };
        let inner = (width - 2.).max(0.);
        let padding = self.card_padding.min(inner / 2.);
        PanelGeometry { padding, content: inner - padding * 2. }
    }

    pub fn choice_gap(&self) -> f32 { self.card_gap * 0.8 }

    /// Two side insets, the sample-to-label gap and both 1px borders.
    pub fn sample_padding(&self) -> f32 { 3. * self.choice_gap() + 2. }

    pub fn theme_tile(&self, width: f32) -> f32 {
        let gap = self.choice_gap();
        if width >= 330. { ((width - 2. * gap) / 3.).min(176.) }
        else if width >= 230. { (width - gap) / 2. }
        else { width }
    }

    pub fn color_preview(&self, content: f32) -> ColorPreviewGeometry {
        let palette_width = self.control_height * 8. + self.card_gap / 2. * 7.;
        let available = (content - self.card_gap).max(0.);
        let inline = available >= palette_width + 232.;
        let (controls, preview) = if inline {
            let controls = (available * 0.36).clamp(palette_width, 328_f32.max(palette_width));
            (controls, available - controls)
        } else {
            (content, content)
        };
        ColorPreviewGeometry { inline, controls, preview }
    }

    pub fn row(&self, width: f32) -> RowGeometry { self.row_with_action(width, 184.) }
    pub fn row_with_action(&self, width: f32, desired_control: f32) -> RowGeometry {
        self.content_row((width - self.card_padding * 2. - 2.).max(0.),desired_control)
    }
    /// Width of actual card content, without charging the card inset twice.
    pub fn content_row(&self, width: f32, desired_control: f32) -> RowGeometry {
        let inner = if width.is_finite() { width.max(0.) } else { 0. };
        let gap = self.card_gap.min(inner);
        let desired_control = if desired_control.is_finite() { desired_control.max(0.) } else { 184. };
        let minimum_label = if desired_control <= self.control_height * 1.5 {
            self.field * 8.
        } else {
            180. * self.text_scale
        };
        let stacked = inner < desired_control + minimum_label + gap;
        let action = if stacked { inner } else { desired_control.min(inner) };
        RowGeometry { stacked, action, label: if stacked { inner } else { (inner - action - gap).max(0.) }, gap }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct PanelGeometry { pub padding: f32, pub content: f32 }

pub(crate) struct ColorPreviewGeometry {
    pub inline: bool,
    pub controls: f32,
    pub preview: f32,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct PageGeometry {
    pub rail: f32,
    pub compact: bool,
    pub padding: f32,
    pub content: f32,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct RowGeometry {
    pub stacked: bool,
    pub action: f32,
    pub label: f32,
    pub gap: f32,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn appearance_samples_allow_both_borders_and_the_full_inter_tile_gap() {
        let d = Design::standard();
        assert!(d.choice_gap() > d.card_gap / 2.);
        assert_eq!(d.sample_padding(), 2. * (1. + d.choice_gap()) + d.choice_gap());
        for width in [230., 300., 330., 390., 528., 780.] {
            let columns = if width < 330. { 2. } else { 3. };
            let used = d.theme_tile(width) * columns + d.choice_gap() * (columns - 1.);
            assert!(used <= width + 0.001);
        }
    }

    #[test]
    fn resizing_never_changes_logical_type_or_control_metrics() {
        let expected = Design::standard();
        for width in 160..=2000 { assert_eq!(Design::for_width(width as f32), expected); }
        for width in [f32::NAN, f32::INFINITY, -1.] {
            assert_eq!(Design::for_width(width), expected);
        }
        assert!(Design::for_width(620.).row(300.).stacked);
        assert!(!Design::for_width(1400.).row(700.).stacked);
    }
    #[test]
    fn shared_settings_roles_are_logical_and_do_not_read_file_size_preferences() {
        let d = Design::standard();
        assert_eq!((d.heading, d.field, d.description, d.control_height), (24., 14., 13., 32.));
        let page = d.page(1120.);
        assert!(!page.compact);
        assert!((page.rail / 1120. - 0.18).abs() < 0.001);
        assert_eq!(d.page(1920.).content, 1000.);
        assert_eq!(d.page_with_content_limit(1920., 1160.).content, 1160.);
        assert_eq!(d.page_with_content_limit(1920., f32::INFINITY).content, 1668.);
    }
    #[test]
    fn resizing_keeps_labels_and_controls_within_the_available_settings_width() {
        let d = Design::standard();
        assert!(!d.content_row(160., d.toggle_width).stacked);
        assert!(d.content_row(140., d.toggle_width).stacked);
        for width in 160..=1800 {
            let width = width as f32; let page = d.page(width);
            assert!(page.content + page.rail + page.padding * 2. <= width + 0.01);
            let panel = d.panel(page.content);
            assert!((panel.content - (page.content - 2. - d.card_padding * 2.).max(0.)).abs() < 0.01);
            let row = d.row(page.content);
            let occupied = if row.stacked { row.action } else { row.action + row.label + row.gap };
            assert!(occupied <= (page.content - d.card_padding * 2. - 2.).max(0.) + 0.01);
        }
        assert!(d.page(679.).compact); assert!(!d.page(680.).compact);
    }

    #[test]
    fn appearance_preview_reflows_without_squeezing_the_color_controls() {
        let design = Design::standard();
        for width in 30..=1160 {
            let width = width as f32;
            let layout = design.color_preview(width);
            assert!(layout.preview <= width);
            if layout.inline {
                let palette_width = design.control_height * 8. + design.card_gap / 2. * 7.;
                assert!(layout.controls + 0.01 >= palette_width);
                assert!(layout.preview >= 232.);
                assert!((layout.controls + design.card_gap + layout.preview - width).abs() < 0.01);
            } else {
                assert_eq!(layout.controls, width);
                assert_eq!(layout.preview, width);
            }
        }
        assert!(!design.color_preview(460.).inline);
        assert!(design.color_preview(850.).preview > design.color_preview(850.).controls);
        assert!(design.color_preview(1130.).preview > 700.);
    }
}
