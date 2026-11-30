//! All views use backend source indices and the same identity-anchored selection commands.
pub fn destination(
    key: &str,
    current: Option<usize>,
    rows: usize,
    columns: usize,
    page_bands: usize,
) -> Option<usize> {
    if rows == 0 {
        return None;
    }
    let last = rows - 1;
    let current_index = current.unwrap_or(0).min(last);
    let columns = columns.max(1);
    let page = columns.saturating_mul(page_bands.max(1));
    let index = match key {
        "home" => 0,
        "end" => last,
        "left" => current_index.saturating_sub(1),
        "right" => {
            if current.is_none() {
                0
            } else {
                current_index.saturating_add(1).min(last)
            }
        }
        "up" => current_index.saturating_sub(columns),
        "down" => {
            if current.is_none() {
                0
            } else {
                current_index.saturating_add(columns).min(last)
            }
        }
        "pageup" => current_index.saturating_sub(page),
        "pagedown" => current_index.saturating_add(page).min(last),
        _ => return None,
    };
    Some(index)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn list_page_keys_advance_one_visible_page_of_columns() {
        let g=super::super::geometry::Geometry::new(super::super::geometry::LayoutKind::List,
            1000.,28.,13.,8.,48.,100).with_list_height(600.);
        let rows=200;
        let page_columns=(1000. / (g.item_width+g.gap)).floor() as usize;
        assert_eq!(in_geometry("pagedown",Some(2),rows,g,20),Some(2+page_columns*g.list_rows));
        assert_eq!(in_geometry("pageup",Some(2+page_columns*g.list_rows),rows,g,20),Some(2));
        assert_eq!(in_geometry("down",Some(g.list_rows-1),rows,g,20),Some(g.list_rows-1));
    }
    #[test]
    fn grid_navigation_and_partial_last_band() {
        assert_eq!(destination("down", Some(3), 10, 4, 2), Some(7));
        assert_eq!(destination("down", Some(7), 10, 4, 2), Some(9));
        assert_eq!(destination("up", Some(9), 10, 4, 2), Some(5));
        assert_eq!(destination("left", Some(0), 10, 4, 2), Some(0));
        assert_eq!(destination("pagedown", Some(0), 10, 4, 2), Some(8));
        assert_eq!(destination("down", None, 10, 4, 2), Some(0));
    }
    #[test]
    fn empty_and_stale_primary_are_bounded() {
        assert_eq!(destination("end", None, 0, 0, 0), None);
        assert_eq!(destination("right", Some(999), 5, 0, usize::MAX), Some(4));
        assert_eq!(destination("pagedown", Some(0), 5, usize::MAX, 2), Some(4));
        assert_eq!(destination("other", Some(0), 5, 1, 12), None);
    }
}

pub fn in_geometry(
    key: &str,
    current: Option<usize>,
    rows: usize,
    geometry: super::geometry::Geometry,
    page_bands: usize,
) -> Option<usize> {
    if geometry.kind == super::geometry::LayoutKind::List {
        if rows == 0 {
            return None;
        }
        let index = current.unwrap_or(0).min(rows - 1);
        let column = index / geometry.list_rows;
        let band = index % geometry.list_rows;
        let page_columns = (geometry.viewport_width / (geometry.item_width + geometry.gap))
            .floor().max(1.) as usize;
        Some(match key {
            "home" => 0,
            "end" => rows - 1,
            "up" => {
                if band == 0 {
                    index
                } else {
                    index - 1
                }
            }
            "down" => {
                if current.is_none() {
                    0
                } else if band + 1 == geometry.list_rows {
                    index
                } else {
                    (index + 1).min(rows - 1)
                }
            }
            "left" => {
                if column == 0 {
                    index
                } else {
                    index - geometry.list_rows
                }
            }
            "right" => {
                if current.is_none() {
                    0
                } else if column + 1 >= geometry.column_count(rows) {
                    index
                } else {
                    index.saturating_add(geometry.list_rows).min(rows - 1)
                }
            }
            "pageup" => column.saturating_sub(page_columns) * geometry.list_rows + band,
            "pagedown" => {
                if current.is_none() { 0 } else {
                    column.saturating_add(page_columns)
                        .min(geometry.column_count(rows).saturating_sub(1))
                        .saturating_mul(geometry.list_rows).saturating_add(band).min(rows-1)
                }
            }
            _ => return None,
        })
    } else {
        destination(key, current, rows, geometry.columns, page_bands)
    }
}
