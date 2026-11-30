//! Logical content measurements; no theme, font or DPI scaling is changed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IconGrid {
    pub cell: f32,
    pub gap: f32,
    pub columns: usize,
}
pub fn icon_grid(width: f32, cell: f32, font: f32, gap: f32) -> IconGrid {
    let width = if width.is_finite() {
        width.max(1.)
    } else {
        240.
    };
    let font = if font.is_finite() { font.max(1.) } else { 13. };
    let cell = cell.max(font * 6. + 8.);
    let gap = gap.max(8.);
    IconGrid {
        cell,
        gap,
        columns: ((width + gap) / (cell + gap)).floor().clamp(1., 64.) as usize,
    }
}

/// Reserve the actual shared navigation controls, search field and inner padding.
/// All shown crumbs receive a bounded box and measured middle ellipsis.
pub fn breadcrumb_width(width: f32, controls: f32, gap: f32, shown: usize) -> f32 {
    let search = (width * 0.18).clamp(144., 260.);
    let path = width - controls - search - gap * 7. - 14.;
    ((path - shown.saturating_sub(1) as f32 * (8. + gap * 0.5)) / shown.max(1) as f32)
        .clamp(1., 210.)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dense_icon_names_have_independent_cells_at_every_panel_width() {
        for width in [160., 240., 320., 400., 640., 1000.] {
            for font in [12., 13., 16., 24.] {
                for cell in [72., 80., 108., 140., 176., 224., 280.] {
                    let fit = icon_grid(width, cell, font, 2.);
                    assert!(fit.cell >= font * 6. + 8.);
                    assert!(fit.gap >= 8.);
                    let occupied =
                        fit.columns as f32 * fit.cell + (fit.columns - 1) as f32 * fit.gap;
                    assert!(fit.columns == 1 || occupied <= width + 0.01);
                    assert!(
                        (fit.columns + 1) as f32 * fit.cell + fit.columns as f32 * fit.gap > width
                    );
                }
            }
        }
    }
    #[test]
    fn shared_breadcrumbs_fit_with_search_and_navigation_retained() {
        for width in [640., 780., 992., 1280., 1920.] {
            for shown in [1, 2, 3, 4] {
                let cell = breadcrumb_width(width, 172., 8., shown);
                let used = cell * shown as f32 + (shown - 1) as f32 * 12.;
                let available = width - 172. - (width * 0.18).clamp(144., 260.) - 56. - 14.;
                assert!(used <= available + 0.01);
                assert!((1.0..=210.).contains(&cell));
            }
        }
    }
}
