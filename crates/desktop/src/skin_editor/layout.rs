//! Settings editor geometry. GPUI owns DPI; file-name preferences do not scale this page.
#[derive(Clone, Copy, Debug)]
pub struct Layout {
    pub scale: f32,
    pub inline_header: bool,
    pub header_scale: f32,
    pub columns: bool,
    pub left: f32,
    pub right: f32,
    pub gap: f32,
    pub field_columns: usize,
    pub field_width: f32,
}
impl Layout {
    pub fn new(viewport: f32, content: f32, _font_size: f32) -> Self {
        let scale = 1.;
        let width = if content.is_finite() {
            content.max(0.)
        } else {
            0.
        };
        let gap = 10.;
        let columns = viewport >= 960. && width >= 820.;
        let left = if columns {
            ((width - gap) * 0.56)
                .max(420.)
                .min(width - gap - 340.)
        } else {
            width
        };
        let right = if columns { width - left - gap } else { width };
        let inner = (left - 52.).max(0.);
        let field_columns = if inner >= 470. { 2 } else { 1 };
        let field_width = if field_columns == 2 {
            (inner - 16.) / 2.
        } else {
            inner
        };
        Self {
            scale,
            inline_header: columns && width >= 1120.,
            // Reflow the header without resizing its typography or controls.
            header_scale: 1.,
            columns,
            left,
            right,
            gap,
            field_columns,
            field_width,
        }
    }
}
