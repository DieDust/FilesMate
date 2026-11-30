//! UI roles do not inherit file-name/detail size preferences. GPUI applies DPI.
pub struct Typography;
impl Typography {
    pub const PAGE: f32 = 24.;
    pub const SECTION: f32 = 16.;
    pub const BODY: f32 = 14.;
    pub const HELP: f32 = 13.;
    pub const NAVIGATION: f32 = Self::BODY;
    pub const TAB: f32 = 10.5;
    pub const ICON: f32 = 18.;
    pub const CONTROL_HEIGHT: f32 = 32.;
    pub const NAVIGATION_HEIGHT: f32 = 36.;
    pub const TAB_HEIGHT: f32 = 27.;
    pub const TITLE_HEIGHT: f32 = 212. / 7.;
}
