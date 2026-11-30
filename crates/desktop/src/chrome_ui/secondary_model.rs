//! Pure projection and bounds for the approved side-by-side filter lists.
use super::{Item, Kind, Model, Navigation};
use std::collections::BTreeMap;

pub(super) fn filtered(
    source: &Model,
    queries: &BTreeMap<u64, String>,
    empty: &BTreeMap<u64, String>,
) -> Model {
    fn visit(items: &mut [Item], queries: &BTreeMap<u64, String>, empty: &BTreeMap<u64, String>) {
        for item in items {
            if let Kind::Submenu(children) = &mut item.kind {
                if let Some(query) = queries.get(&item.id).filter(|query| !query.is_empty()) {
                    children.retain(|child| {
                        !child.choice
                            || child.label.to_lowercase().contains(query)
                            || child
                                .shortcut
                                .as_ref()
                                .is_some_and(|text| text.to_lowercase().contains(query))
                    });
                    if !children.iter().any(|child| child.choice) {
                        children.insert(
                            0,
                            Item::heading(empty.get(&item.id).cloned().unwrap_or_default()),
                        );
                    }
                }
                visit(children, queries, empty);
            }
        }
    }
    let mut result = source.clone();
    visit(&mut result.items, queries, empty);
    result
}
pub(super) fn extent(
    rows: usize,
    row: f32,
    input: f32,
    gap: f32,
    hint: bool,
    viewport: (f32, f32),
) -> (f32, f32) {
    let row = if row.is_finite() { row.max(24.) } else { 32. };
    let gap = if gap.is_finite() { gap.max(4.) } else { 8. };
    let width = (row * 9.).clamp(260., 360.).min((viewport.0 - 16.).max(1.));
    let header = row + gap + input.max(row) + gap + if hint { row + gap } else { 0. };
    let height =
        (header + rows.clamp(1, 8) as f32 * row + gap * 2. + 2.).min((viewport.1 - 16.).max(1.));
    (width, height)
}
pub(super) fn choice_at_cursor(model: &Model, navigation: &Navigation) -> bool {
    navigation
        .cursor
        .and_then(|index| model.at(&navigation.branch).get(index))
        .is_some_and(|item| item.choice && item.focusable())
}
#[cfg(test)]
mod tests {
    use super::*;
    fn source() -> Model {
        Model::plain(vec![
            Item::submenu(
                1,
                "Category",
                vec![
                    Item::command(2, "Photos").selected(true),
                    Item::command(3, "Documents").selected(false),
                    Item::command(4, "Unavailable photo")
                        .selected(false)
                        .enabled(false),
                ],
            ),
            Item::command(9, "Apply"),
        ])
    }
    #[test]
    fn search_keeps_ids_order_disabled_matches_and_source_immutable() {
        let before = source();
        let after = filtered(
            &before,
            &BTreeMap::from([(1, "photo".into())]),
            &BTreeMap::new(),
        );
        assert_eq!(
            after
                .at(&[0])
                .iter()
                .map(|item| item.id)
                .collect::<Vec<_>>(),
            vec![2, 4]
        );
        assert!(!after.at(&[0])[1].enabled);
        assert_eq!(before.at(&[0]).len(), 3);
        assert_eq!(after.items[1].id, 9);
    }
    #[test]
    fn empty_search_restores_every_row_without_changing_selection() {
        let before = source();
        assert_eq!(
            filtered(
                &before,
                &BTreeMap::from([(1, String::new())]),
                &BTreeMap::new()
            )
            .items,
            before.items
        );
        let after = filtered(
            &before,
            &BTreeMap::from([(1, "missing".into())]),
            &BTreeMap::from([(1, "Empty".into())]),
        );
        assert_eq!(after.at(&[0]).len(), 1);
        assert!(!after.at(&[0])[0].focusable());
    }
    #[test]
    fn long_lists_large_fonts_and_small_viewports_are_bounded() {
        for viewport in [(1280., 800.), (580., 260.), (180., 120.)] {
            for rows in [0, 7, 32, 64] {
                for row in [28., 44., 72.] {
                    let (w, h) = extent(rows, row, row, 8., true, viewport);
                    assert!(w > 0. && h > 0. && w <= viewport.0 - 16. && h <= viewport.1 - 16.);
                    assert_eq!(
                        extent(64, row, row, 8., true, viewport),
                        extent(8, row, row, 8., true, viewport)
                    );
                }
            }
        }
    }
    #[test]
    fn empty_search_enter_cannot_invoke_an_unrelated_advanced_command() {
        let mut before = source();
        if let Kind::Submenu(children) = &mut before.items[0].kind {
            children.push(Item::command(99, "Advanced"));
        }
        let after = filtered(
            &before,
            &BTreeMap::from([(1, "missing".into())]),
            &BTreeMap::from([(1, "Empty".into())]),
        );
        let nav = Navigation {
            branch: vec![0],
            cursor: Some(1),
            quick_cursor: None,
        };
        assert_eq!(after.at(&nav.branch)[1].id, 99);
        assert!(!choice_at_cursor(&after, &nav));
        assert!(choice_at_cursor(
            &before,
            &Navigation {
                branch: vec![0],
                cursor: Some(0),
                quick_cursor: None
            }
        ));
        assert!(!choice_at_cursor(
            &before,
            &Navigation {
                branch: vec![0],
                cursor: Some(2),
                quick_cursor: None
            }
        ));
    }
}
