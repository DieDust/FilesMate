//! Exact viewport intersection, without measurement callbacks or overscan demand.
use super::geometry::{Geometry, LayoutKind};
pub fn sources(g: Geometry, x: f32, y: f32, width: f32, height: f32, rows: usize) -> Vec<usize> {
    if rows == 0 || !width.is_finite() || !height.is_finite() || width <= 0. || height <= 0. {
        return vec![];
    }
    let x = if x.is_finite() { x.max(0.) } else { 0. };
    let y = if y.is_finite() { y.max(0.) } else { 0. };
    let first = (y / g.band_height).floor() as usize;
    let end = ((y + height) / g.band_height).ceil() as usize;
    let mut result = vec![];
    let columns = if g.kind == LayoutKind::List {
        let stride = g.item_width + g.gap;
        let start = ((x / stride).floor() as usize).min(g.column_count(rows));
        let end = (((x + width) / stride).ceil() as usize).min(g.column_count(rows));
        start..end
    } else {
        0..g.columns
    };
    for band in first..end.min(g.bands(rows)) {
        for source in g.sources_in_band(band, rows, columns.clone()) {
            let column = if g.kind == LayoutKind::List {
                source / g.list_rows
            } else {
                source % g.columns
            };
            let left = column as f32 * (g.item_width + g.gap);
            if left < x + width && left + g.item_width > x {
                result.push(source);
            }
        }
    }
    result.sort_unstable();
    result.dedup();
    result.truncate(super::thumbnail_model::MAX_ROWS);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn thumbnail_measurement_has_no_visible_area_and_never_requests() {
        let g = Geometry::new(LayoutKind::Icons, 600., 28., 13., 8., 48., 100);
        assert!(sources(g, 0., 0., 0., 0., 1000).is_empty());
        assert!(sources(g, 0., 0., 600., f32::NAN, 1000).is_empty());
    }
    #[test]
    fn thumbnail_demand_excludes_overscan_columns_and_first_measurement_row() {
        let g =
            Geometry::new(LayoutKind::List, 240., 28., 13., 8., 48., 160).with_list_height(600.);
        let x = g.horizontal_offset_for(2048);
        let y = g.offset_for(2048, 0.);
        let visible = sources(g, x, y, 240., 56., 10000);
        assert!(!visible.is_empty());
        assert!(!visible.contains(&0));
        assert!(
            visible
                .iter()
                .all(|i| *i / g.list_rows == 2048 / g.list_rows)
        );
        let gap = g.item_width + 1.;
        assert!(sources(g, gap, 0., g.gap - 2., 28., 1000).is_empty());
    }
    #[test]
    fn thumbnail_last_partial_grid_row_and_partial_cells_are_visible() {
        let g = Geometry::new(LayoutKind::Icons, 600., 28., 13., 8., 48., 100);
        let last = 1000;
        let visible = sources(g, 0., g.offset_for(last, 0.), 600., g.band_height, 1001);
        assert!(visible.contains(&last));
        assert!(visible.iter().all(|i| *i <= last));
        assert!(sources(g, 0., g.band_height - 1., 600., 2., 1001).contains(&g.columns));
    }
}
