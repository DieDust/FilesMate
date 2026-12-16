//! Pack extension choices without changing their IDs, search labels or accessibility paths.
use super::*;
use std::ops::Range;

const GAP: f32 = 6.;
const CORNER: f32 = 7.;

fn cell_height(row: f32) -> f32 {
    (row + 1.).max(28.)
}
const MIN_WIDTH: f32 = 70.;
const MAX_ROWS: usize = 7;

pub(super) fn suffix(item: &Item) -> Option<&str> {
    item.label
        .strip_prefix('.')
        .filter(|s| item.choice && !s.is_empty())
}

pub(super) struct Grid {
    rows: Vec<Range<usize>>,
    columns: usize,
    pitch: f32,
}

impl Grid {
    pub fn new(items: &[Item], width: f32, row_height: f32) -> Self {
        let columns = (((width + GAP) / (MIN_WIDTH + GAP)) as usize).clamp(1, 3);
        let mut rows = Vec::new();
        let mut start = 0;
        while start < items.len() {
            let mut end = start + 1;
            if compact(&items[start]) {
                while end < items.len() && end < start + columns && compact(&items[end]) {
                    end += 1;
                }
            }
            rows.push(start..end);
            start = end;
        }
        Self {
            rows,
            columns,
            pitch: cell_height(row_height) + GAP,
        }
    }

    pub fn body_height(&self) -> f32 {
        self.rows.len().clamp(1, MAX_ROWS) as f32 * self.pitch
    }

    pub fn row_index(&self, index: usize) -> usize {
        self.rows.partition_point(|row| row.end <= index)
    }

    pub fn target(&self, items: &[Item], index: usize, key: &str) -> Option<usize> {
        let y = self.row_index(index);
        let row = self.rows.get(y)?;
        let x = index - row.start;
        match key {
            "left" => (row.start..index).rev().find(|&i| items[i].focusable()),
            "right" => (index + 1..row.end).find(|&i| items[i].focusable()),
            "up" | "down" => {
                let n = self.rows.len();
                (1..=n).find_map(|step| {
                    let next = if key == "up" { y + n - step } else { y + step };
                    let row = &self.rows[next % n];
                    row.clone()
                        .filter(|&i| items[i].focusable())
                        .min_by_key(|i| (i - row.start).abs_diff(x))
                })
            }
            _ => None,
        }
    }

    pub fn compose(&self, items: &[Item], rendered: Vec<AnyElement>) -> Vec<AnyElement> {
        let mut cells = rendered.into_iter();
        self.rows
            .iter()
            .map(|row| {
                let slots = if compact(&items[row.start]) {
                    self.columns
                } else {
                    1
                };
                let mut line = div()
                    .flex()
                    .items_center()
                    .gap(px(GAP))
                    .w_full()
                    .flex_shrink_0()
                    .h(px(self.pitch));
                for col in 0..slots {
                    // Leave unused slots inert so the last row has the same alignment.
                    let mut slot = div().flex_1().min_w_0();
                    if col < row.len() {
                        slot = slot.child(cells.next().expect("one rendered cell per menu item"));
                    }
                    line = line.child(slot);
                }
                line.into_any_element()
            })
            .collect()
    }
}

// Commands, notices and unusually long custom extensions get their own row.
fn compact(item: &Item) -> bool {
    suffix(item).is_some_and(|s| {
        s.chars()
            .map(|c| if c.is_ascii() { 1 } else { 2 })
            .sum::<usize>()
            <= 5
    })
}

// Keep registered order and IDs. An extension typed in Advanced may not be
// registered. Expose it for deselection without persisting a new preference.
pub(crate) fn extension_choices(
    base: u64,
    registered: Vec<String>,
    current: &str,
) -> Vec<(u64, String, bool)> {
    let active = fm_query::filter_facets::normalize_extensions(current).unwrap_or_default();
    let mut out: Vec<_> = registered
        .into_iter()
        .enumerate()
        .map(|(index, suffix)| {
            let checked = active.contains(&suffix);
            (base + index as u64, suffix, checked)
        })
        .collect();
    for (index, suffix) in active.into_iter().enumerate() {
        if !out.iter().any(|(_, name, _)| name == &suffix) {
            // The command IDs following the 64 configured entries are reserved for tools.
            out.push((base * 1000 + index as u64, suffix, true));
        }
    }
    out
}

// The parent value is canonical and independent of the child search field.
// Never infer the selection from visible cells, which can be a filtered subset.
pub(super) fn selection(item: &Item) -> Option<Vec<String>> {
    if !item.selected {
        return None;
    }
    fm_query::filter_facets::normalize_extensions(&item.label)
        .ok()
        .filter(|v| !v.is_empty())
}

fn summary_slots(values: &[String]) -> (usize, Vec<f32>) {
    // Keep the most recent selection in sight, reserving space for the count.
    let width = |s: &String| (s.len() as f32 * 7. + 12.).clamp(37., 122.);
    let mut hidden = values.len().saturating_sub(3);
    loop {
        let mut slots: Vec<_> = values[hidden..].iter().map(width).collect();
        let available = if hidden > 0 { 94. } else { 122. };
        if slots.len() == 1 {
            slots[0] = slots[0].min(available);
        }
        if slots.iter().sum::<f32>() + slots.len().saturating_sub(1) as f32 * 4. <= available {
            return (hidden, slots);
        }
        hidden += 1;
    }
}

pub(super) fn summary(values: &[String], t: &ThemeSnapshot) -> Div {
    use crate::views::presentation::centered_badge_text;
    let (hidden, widths) = summary_slots(values);
    let (accent, _) = selected_colors(t);
    let fill = ui_style::color_math::mix(t.panel, accent, 14, 100);
    let ink = ui_style::color_math::readable(accent, fill, 4.5);
    div()
        .flex()
        .items_center()
        .gap(px(4.))
        .flex_shrink_0()
        .children(values[hidden..].iter().zip(widths).map(|(value, width)| {
            div()
                .w(px(width))
                .h(px(21.))
                .rounded(px(5.))
                .overflow_hidden()
                .text_color(rgb(ink))
                .bg(rgb(fill))
                .child(centered_badge_text(value.to_ascii_uppercase(), 12.))
        }))
        .when(hidden > 0, |d| {
            d.child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(t.text))
                    .child(format!("+{hidden}")),
            )
        })
}

fn selected_colors(t: &ThemeSnapshot) -> (u32, u32) {
    use ui_style::color_math::light_surface;
    use ui_style::color_math::readable;
    // Choose the opposite surface polarity first. A mid-tone accent can
    // otherwise end up with dark text next to the light text of the toolbar.
    let label = if light_surface(t.panel) {
        0xffffff
    } else {
        0x10151c
    };
    let fill = readable(readable(t.accent, t.panel, 3.), label, 4.5);
    (fill, readable(label, fill, 4.5))
}

// The label has a single layout for every state. Selection swaps colors only.
fn colors(theme: &ThemeSnapshot, suffix: &str, selected: bool) -> (u32, u32) {
    if selected {
        selected_colors(theme)
    } else {
        use ui_style::color_math::{light_surface, mix, readable};
        let (_, tone) = ui_style::type_badge_palette(theme, &format!("_.{suffix}"), false, false);
        let density = if light_surface(theme.panel) { 5 } else { 8 };
        let fill = mix(theme.panel, theme.text, density, 100);
        (fill, readable(mix(tone, theme.text, 1, 4), fill, 4.5))
    }
}

// Hover and keyboard focus use the same hue as selection, never a second
// selection mark. Keep labels legible on both light and dark surfaces.
fn active_colors(fill: u32, ink: u32, selected: bool) -> (u32, u32) {
    use ui_style::color_math::{ink_endpoint, mix, readable};
    let bg = if selected {
        mix(fill, ink_endpoint(ink), 1, 9)
    } else {
        mix(fill, ink, 1, 8)
    };
    (bg, readable(ink, bg, 4.5))
}

pub(super) fn badge(
    cell: Stateful<Div>,
    item: &Item,
    suffix: &str,
    focused: bool,
    hover: bool,
    height: f32,
    t: &ThemeSnapshot,
) -> Stateful<Div> {
    use crate::views::presentation::{DetailsMetrics, centered_badge_text, main_details_theme};
    let theme = main_details_theme(t);
    let font = DetailsMetrics::main(&theme).badge_font_size.clamp(13., 14.);
    let (fill, ink) = colors(&theme, suffix, item.selected);
    let h = cell_height(height);
    let active = active_colors(fill, ink, item.selected);
    let (fill, ink) = if focused { active } else { (fill, ink) };
    cell.h(px(h))
        .rounded(px(CORNER))
        .overflow_hidden()
        .flex()
        .items_center()
        .bg(rgb(fill))
        .text_color(rgb(ink))
        .when(item.enabled, |d| {
            d.cursor_pointer().when(hover, |d| {
                d.hover(|d| d.bg(rgb(active.0)).text_color(rgb(active.1)))
            })
        })
        .when(!item.enabled, |d| d.opacity(0.5))
        .child(centered_badge_text(suffix.to_uppercase(), font))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    use fm_contracts::Skin;

    fn options(count: usize) -> Vec<Item> {
        (0..count)
            .map(|i| Item::command(i as u64 + 1, format!(".x{i}")).selected(false))
            .collect()
    }

    #[test]
    fn selection_keeps_the_same_slots_and_only_changes_the_palette() {
        let mut items = options(8);
        let plain = Grid::new(&items, 242., 27.);
        items[2].selected = true;
        items[4].selected = true;
        let selected = Grid::new(&items, 242., 27.);
        assert_eq!(plain.rows, vec![0..3, 3..6, 6..8]);
        assert_eq!(selected.rows, plain.rows);
        assert_eq!(selected.columns, 3);
        assert_eq!(selected.body_height(), 102.);
        for skin in [Skin::Light, Skin::Dark, Skin::Forest] {
            let t = ThemeSnapshot::new(skin, 1);
            for s in ["jpg", "png", "pdf", "md", "zip", "docx", "xlsx"] {
                let (fill, ink) = colors(&t, s, false);
                let (highlight, label) = colors(&t, s, true);
                assert_eq!((highlight, label), selected_colors(&t));
                assert_eq!(fill, colors(&t, "pdf", false).0);
                assert!(ui_style::color_math::contrast(fill, highlight) >= 3.);
                let (hover, hover_ink) = active_colors(fill, ink, false);
                assert_ne!(hover, fill);
                assert_ne!(hover, highlight);
                assert!(ui_style::color_math::contrast(hover, hover_ink) >= 4.5);
                let (focus, focus_ink) = active_colors(highlight, label, true);
                assert!(ui_style::color_math::contrast(focus, focus_ink) >= 4.5);
                assert!(ui_style::color_math::contrast(fill, ink) >= 4.5);
                assert!(ui_style::color_math::contrast(highlight, label) >= 4.5);
            }
        }
    }

    #[test]
    fn keep_commands_empty_notices_and_long_suffixes_on_their_own_lines() {
        let mut items = options(4);
        items.insert(0, Item::command(50, "All").selected(false));
        items.insert(3, Item::command(51, ".customtype").selected(true));
        items.push(Item::heading("Empty"));
        let grid = Grid::new(&items, 242., 27.);
        assert_eq!(grid.rows, vec![0..1, 1..3, 3..4, 4..6, 6..7]);
        assert_eq!(grid.target(&items, 5, "down"), Some(0));
        assert_eq!(grid.target(&items, 0, "up"), Some(4));
        assert_eq!(Grid::new(&[], 242., 27.).body_height(), 34.);
    }

    #[test]
    fn arrows_follow_visible_columns_skip_disabled_and_wrap_vertically() {
        let mut items = options(8);
        items[4] = Item::command(5, ".skip").selected(false).enabled(false);
        let grid = Grid::new(&items, 242., 27.);
        assert_eq!(grid.target(&items, 3, "right"), Some(5));
        assert_eq!(grid.target(&items, 5, "left"), Some(3));
        assert_eq!(grid.target(&items, 3, "left"), None);
        assert_eq!(grid.target(&items, 2, "down"), Some(5));
        assert_eq!(grid.target(&items, 5, "down"), Some(7));
        assert_eq!(grid.target(&items, 7, "down"), Some(1));
        assert_eq!(grid.target(&items, 2, "up"), Some(7));
        assert_eq!(grid.target(&items, 2, "enter"), None);
    }

    #[test]
    fn custom_and_temporary_choices_remain_selectable_and_do_not_alias_commands() {
        let registered = vec!["png".into(), "fmx".into()];
        for base in [54600, 69400] {
            let choices = extension_choices(base, registered.clone(), ".FMX;tmpx;fmx");
            assert_eq!(choices.len(), 3);
            assert!(!choices[0].2);
            assert_eq!(choices[1], (base + 1, "fmx".to_string(), true));
            assert!(choices[2].2 && choices[2].0 > base + 100);
            assert_eq!(extension_choices(base, registered.clone(), "").len(), 2);
        }
    }

    #[test]
    fn summary_uses_the_full_selection_even_while_searching() {
        let item = Item::submenu(
            1,
            "png;pdf;fmx",
            vec![Item::command(2, ".fmx").selected(true)],
        )
        .selected(true);
        let values = selection(&item).unwrap();
        assert_eq!(values, ["png", "pdf", "fmx"]);
        assert_eq!(summary_slots(&values).0, 0);
        let mut more = values;
        more.push("customextension".into());
        assert_eq!(summary_slots(&more).0, 3);
        assert!(selection(&Item::submenu(1, "All", vec![]).selected(false)).is_none());
    }

    #[test]
    fn fit_narrow_popups_and_scroll_by_visual_rows() {
        let items = options(39);
        let grid = Grid::new(&items, 242., 27.);
        assert_eq!(grid.body_height(), 238.);
        assert_eq!(grid.row_index(20), 6);
        assert_eq!(grid.row_index(21), 7);
        assert_eq!(grid.row_index(38), 12);
        assert_eq!(Grid::new(&items, 175., 27.).row_index(6), 3);
        assert_eq!(Grid::new(&items, 95., 27.).row_index(6), 6);
    }
}
