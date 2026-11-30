//! Presentation metrics for the existing information renderer, without another palette/model.
use fm_contracts::ThemeSnapshot;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DetailsDensity {
    #[default]
    Full,
    /// Approved 642 x 160 reference card, with icon/name/type/modified summary.
    Compact,
}
#[derive(Clone, Copy, Debug)]
pub struct DetailsMetrics {
    pub min_height: f32,
    pub icon: f32,
    pub gap: f32,
    pub padding_x: f32,
    pub padding_y: f32,
    pub name: f32,
    pub kind: f32,
    pub modified: f32,
}
impl DetailsDensity {
    pub fn metrics(self, t: &ThemeSnapshot) -> DetailsMetrics {
        let s = (t.font_size / 13.).clamp(0.5, 3.);
        match self {
            Self::Full => DetailsMetrics {
                min_height: 0.,
                icon: t.gap * 7.,
                gap: t.gap * 1.5,
                padding_x: 0.,
                padding_y: 0.,
                name: t.font_size * 18. / 13.,
                kind: t.details_font_size,
                modified: t.details_font_size,
            },
            Self::Compact => DetailsMetrics {
                min_height: 160. * s,
                icon: 88. * s,
                gap: 51. * s,
                padding_x: 46. * s,
                padding_y: 28. * s,
                name: 20. * s,
                kind: 17. * s,
                modified: 16. * s,
            },
        }
    }
}
