//! Approved Home geometry in logical pixels; hidden panels have no reserved slot.
pub(crate) const TILE_ICON: f32 = 34.;

pub(super) fn tile_height(font_size: f32, details_size: f32, gap: f32) -> f32 {
    // Both cards reserve a name line and a second line for the path or capacity bar.
    let line = (font_size.max(details_size) * 1.5).ceil();
    let content = (line * 2. + gap * 0.5).max(TILE_ICON);
    (content + gap * 2. + 2.).ceil().max((font_size.max(details_size) * 3.).ceil() + gap * 3.)
}

pub(crate) fn tile_columns(available: f32, font_size: f32, gap: f32) -> u16 {
    let available = sane(available, 900.).max(1.);
    let scale = (sane(font_size, 13.) / 13.).max(1.);
    let gap = sane(gap, 16.).max(0.);
    ((available + gap) / (240. * scale + gap)).floor().clamp(1., 3.) as u16
}
fn sane(value: f32, fallback: f32) -> f32 { if value.is_finite() { value } else { fallback } }

#[cfg(test)]
mod tile_tests {
    use super::*;
    #[test]
    fn quick_access_and_drives_fit_the_pane_at_the_current_font_size() {
        for (width, count) in [(190., 1), (495., 1), (496., 2), (750., 2), (752., 3)] {
            assert_eq!(tile_columns(width, 13., 16.), count);
        }
        assert_eq!(tile_columns(600., 19.5, 16.), 1);
    }
    #[test]
    fn shared_tiles_fit_both_icons_and_two_lines_at_different_text_sizes() {
        assert_eq!(tile_height(13., 12., 8.), 63.);
        for (font, detail, gap) in [(10., 10., 4.), (13., 12., 8.), (14., 19., 6.), (20., 11., 10.)] {
            let inside = tile_height(font, detail, gap) - 2. * gap - 2.;
            assert!(inside >= TILE_ICON);
            assert!(inside >= (font.max(detail) * 1.5).ceil() + gap * 0.5 + (detail * 1.5).ceil());
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LowerLayout { pub recent: Option<f32>, pub bookmarks: Option<f32>, pub side_by_side: bool }
impl LowerLayout {
    pub fn new(available: f32, font_size: f32, gap: f32, recent: bool, bookmarks: bool) -> Self {
        // Leave two logical pixels for fractional flex rounding at monitor DPI.
        let available = (sane(available, 900.).max(1.) - 2.).max(1.);
        let scale = (sane(font_size, 13.) / 13.).max(1.);
        let gap = sane(gap, 16.).max(0.);
        let side_by_side = recent && bookmarks && available >= 600. * scale + gap;
        let bookmark_width = if side_by_side { ((available - gap) * 0.38).max(260. * scale) } else { available };
        Self { recent: recent.then_some(if side_by_side { available - gap - bookmark_width } else { available }),
            bookmarks: bookmarks.then_some(bookmark_width), side_by_side }
    }
}
// Recent modes reserve identical geometry, including their empty states.
pub(crate) const RECENT_RAIL_WIDTH: f32 = 12.;
pub(crate) fn recent_wide(width: f32, font_size: f32) -> bool {
    sane(width, 1.) >= 560. * (sane(font_size, 13.) / 13.).max(1.)
}
pub(crate) fn recent_row_padding(gap: f32) -> f32 {
    sane(gap, 8.).max(0.) * 0.25
}
pub(crate) fn recent_row_height(width: f32, font_size: f32, details_size: f32, gap: f32) -> f32 {
    let font = sane(font_size, 13.).max(1.);
    let details = sane(details_size, 12.).max(1.);
    let gap = sane(gap, 8.).max(0.);
    // ElidedLabel reserves ceil(font * 1.5), independently for each caption.
    // Include the 20 DIP icon, narrow caption gap, vertical padding and borders.
    let name_height = (font * 1.5).ceil();
    let detail_height = (details * 1.5).ceil();
    let wide = recent_wide(width, font.max(details));
    let captions = if wide {
        name_height.max(detail_height)
    } else {
        name_height + detail_height + gap * 0.25
    };
    let content = (captions.max(20.) + recent_row_padding(gap) * 2. + 2.).ceil();
    // Retain the existing one-line density target; two-line rows reserve only
    // their real, elided captions and compact padding, never wrapped content.
    if wide { content.max((font.max(details) * 1.5).ceil() + gap) } else { content }
}
pub(crate) fn recent_viewport_height(width: f32, font_size: f32, details_size: f32, gap: f32) -> f32 {
    recent_row_height((width - RECENT_RAIL_WIDTH).max(1.), font_size, details_size, gap) * 5.
        + sane(gap, 8.).max(0.) * 0.5 * 4.
}
use fm_settings::workspace_policy::home::{Component, HomePreferences};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum RecentView { #[default] Used, Closed, Frequent }
impl RecentView {
    pub const ALL: [Self; 3] = [Self::Used, Self::Closed, Self::Frequent];

    pub fn component(self) -> Component {
        match self {
            Self::Used => Component::RecentUsed,
            Self::Closed => Component::RecentClosed,
            Self::Frequent => Component::FrequentFolders,
        }
    }

    pub fn offset(self) -> u64 {
        match self { Self::Used => 10, Self::Closed => 11, Self::Frequent => 14 }
    }

    pub fn scroll_slot(self) -> usize {
        // Slot 2 belongs to the adjacent bookmarks list.
        match self { Self::Used => 0, Self::Closed => 1, Self::Frequent => 3 }
    }

    pub fn visible(prefs: &HomePreferences) -> impl Iterator<Item = Self> + '_ {
        Self::ALL.into_iter().filter(|view| prefs.visible(view.component()))
    }

    pub fn resolve(self, prefs: &HomePreferences) -> Option<Self> {
        if prefs.visible(self.component()) { Some(self) } else { Self::visible(prefs).next() }
    }
}

#[cfg(test)]
mod recent_tests {
    use super::*;
    #[test]
    fn every_combination_keeps_the_selected_visible_view_or_uses_the_first_remaining_one() {
        for mask in 0..8 {
            let prefs = HomePreferences {
                show_recent_used: mask & 1 != 0, show_recent_closed: mask & 2 != 0,
                show_frequent_folders: mask & 4 != 0, ..Default::default()
            };
            let visible = RecentView::visible(&prefs).collect::<Vec<_>>();
            assert_eq!(visible.len(), (mask as u32).count_ones() as usize);
            for view in RecentView::ALL {
                let wanted = if visible.contains(&view) { Some(view) } else { visible.first().copied() };
                assert_eq!(view.resolve(&prefs), wanted);
            }
        }
    }
}
