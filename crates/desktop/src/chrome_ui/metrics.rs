use crate::ui_style::Metrics;
use fm_contracts::ThemeSnapshot;

/// Main-window comfort roles after the 2026-10-16 05:57 native-window review.
/// Colors, font family, spacing preferences and radii remain theme-owned.
/// Chrome labels use UI roles rather than the file-name font preference.
pub struct ChromeRoles;
impl ChromeRoles {
    pub const TAB: f32 = 14.;
    pub const TAB_CLOSE_SLOT: f32 = 24.;
    pub const TAB_ICON: f32 = 16.;
    pub const TAB_ICON_SLOT: f32 = 18.;
    pub const LABEL: f32 = 12.;
    pub const NAVIGATION: f32 = 14.;
    pub const TOOLBAR_LABEL: f32 = 13.;
    pub const TOOLBAR_CONTROL: f32 = 30.;
    pub const TOOLBAR_ICON: f32 = 18.;
    pub const TOOLBAR_ICON_SLOT: f32 = 22.;
    pub const SIDEBAR: f32 = 13.5;
    pub const SIDEBAR_HEADING: f32 = 12.;
    pub const SIDEBAR_ICON: f32 = 17.;
    pub const SIDEBAR_ICON_SLOT: f32 = 23.;
    pub const SIDEBAR_LABEL_GAP: f32 = 4.;
    pub const SIDEBAR_ROW_HEIGHT: f32 = 29.;
    pub const SIDEBAR_CLOUD_HEIGHT: f32 = Self::SIDEBAR_ROW_HEIGHT;
    pub const SIDEBAR_DRIVE_ICON: f32 = 24.;
    pub const TOOL_GAP: f32 = 2.;
    pub const BOOKMARK_GAP: f32 = 2.;
    pub const SECONDARY: f32 = 11.;
    pub const STATUS: f32 = 10.;
    pub const CHEVRON: f32 = 9.;
}
/// Popup commands are application UI, independent of file-name/detail sizing.
/// Reuse the approved shared text hierarchy; monitor scaling stays GPUI-owned.
pub struct MenuRoles;
impl MenuRoles {
    pub const LABEL: f32 = crate::ui_style::Typography::BODY;
    pub const SECONDARY: f32 = crate::ui_style::Typography::HELP;
    pub const ROW_HEIGHT: f32 = Self::LABEL * 1.5 + 10.;
    pub const ICON: f32 = 17.;
    pub const ICON_SLOT: f32 = 22.;
}
pub fn action_min_width(_t: &ThemeSnapshot) -> f32 { ChromeRoles::TOOLBAR_CONTROL + 4. }
/// Check remaining chrome width without squeezing the path or stealing
/// space from the separate search field. The More menu remains usable.
pub(crate) fn address_bookmark_fits(width: f32, gap: f32, beside_search: bool) -> bool {
    let button = (22. + gap * 1.5).max(34.);
    let navigation = (22. + gap * 1.5).max(28.) * 4. + gap * 1.5;
    let search = if beside_search { (width * 0.27).clamp(224., 360.) + gap } else { 0. };
    let address = 58. + gap * 2.;
    width.is_finite() && width >= navigation + search + address + 2.75 * gap + button + 20.
}
#[cfg(test)]
mod address_bookmark_tests {
    #[test]
    fn address_bookmark_yields_on_narrow_panes_without_losing_ordinary_windows() {
        assert!(!super::address_bookmark_fits(480., 6., true));
        assert!(super::address_bookmark_fits(640., 6., true));
        assert!(super::address_bookmark_fits(380., 6., false));
        assert!(!super::address_bookmark_fits(215., 6., false));
        assert!(!super::address_bookmark_fits(f32::NAN, 6., false));
    }
}
pub fn navigation_height(t: &ThemeSnapshot) -> f32 {
    let m=metrics(t); (m.input_height + m.gap * 2.).max(40.)
}
pub fn bookmarks_height(t: &ThemeSnapshot) -> f32 {
    let m=metrics(t); (m.control_height + m.gap * 0.25).max(184. / 7.)
}
pub fn metrics(t: &ThemeSnapshot) -> Metrics {
    let mut m = Metrics::new(t);
    m.title_height = 44.;
    m.tab_height = 38.;
    m.gap = t.gap * 0.75;
    m.control_height = 28.;
    m.glyph_slot = 20.;
    m.input_height = 34.;
    m.toolbar_height = ChromeRoles::TOOLBAR_CONTROL + m.gap.max(12.);
    m.menu_height = MenuRoles::ROW_HEIGHT;
    m.command_icon_size = 16.;
    m.badge_radius = 6.;
    if t.explorer {
        m.card_radius = 8.;
        m.control_radius = 4.;
        m.address_radius = 5.;
    }
    m
}

/// Match the settings rail proportion at the actual pane width. Fonts/DPI remain unchanged.
pub fn sidebar_width(viewport_width: f32, density: super::Density) -> f32 {
    if !density.sidebar_labels() { return 52.; }
    let width = if viewport_width.is_finite() { viewport_width.max(0.) } else { 1120. };
    (width * (283. / 1487.)).clamp(176., 240.)
}

/// Popup spacing is shared by directory commands, search flyouts and owner cards.
/// Keep approved typography and row heights; never squeeze text to fit a popup.
pub fn popup_padding(t:&ThemeSnapshot)->f32 { t.gap.clamp(6.,8.) }
pub fn popup_row_padding(t:&ThemeSnapshot)->f32 { (t.gap*1.5).max(12.) }
pub fn popup_row_height(t:&ThemeSnapshot)->f32 {
    metrics(t).menu_height.max(t.font_size*1.5+6.)
}
