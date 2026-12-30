//! Metrics and common content rendering derived from the shared theme.
use crate::ui_catalog::{Glyph, Presentation};
mod typography;
pub(crate) mod explorer;
pub(crate) mod button;
pub(crate) mod color_math;
pub(crate) mod elevation;
pub(crate) mod keycap;
pub(crate) mod motion;
pub(crate) mod toggle;
mod popup_animation;
pub use popup_animation::PopupAnimation;
pub(crate) use popup_animation::SubmenuOpenings;
mod content_metrics;
use content_metrics::ContentMetrics;
pub use typography::Typography;
pub mod control_state;
use fm_contracts::{ThemeSnapshot, Skin};
use gpui::{prelude::*, *};
/// Geometry of FilesMate-owned rectangular surfaces, in logical pixels.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CornerRadii {
    pub surface: f32,
    pub control: f32,
    pub row: f32,
}

impl CornerRadii {
    pub fn new(theme: &ThemeSnapshot) -> Self {
        if theme.radius <= 0. {
            return Self { surface: 0., control: 0., row: 0. };
        }
        let control = theme.radius.clamp(6., 10.);
        Self {
            surface: control + 4.,
            control,
            row: (control - 2.).max(4.),
        }
    }
}

/// The inset stroke or fill shares the center of its outer corner arc.
pub(crate) fn inset_radius(outer: f32, inset: f32) -> f32 {
    (outer - inset.max(0.)).max(0.)
}

/// Radius roles for the independent PDF window and its attached controls.
#[derive(Clone, Copy)]
pub(crate) struct PdfChromeRadii { pub frame:f32, pub control:f32 }
impl PdfChromeRadii {
    pub fn new(theme:&ThemeSnapshot)->Self {
        let frame=theme.radius.clamp(0.,8.);
        Self{frame,control:inset_radius(frame, 2.)}
    }
}
/// Applying an unchanged Windows composition policy is a native window mutation, not paint.
/// Keep this cache with the rendering window/element rather than in process-global state:
/// first appearance, a recreated window, and opacity changes still reach the platform.
pub(crate) fn sync_window_composition(w: &mut Window, cx: &mut App, transparent: bool) {
    sync_window_material(w, cx, if transparent { WindowBackgroundAppearance::Transparent }
        else { WindowBackgroundAppearance::Opaque });
}

pub(crate) fn sync_window_material(w: &mut Window, cx: &mut App, material: WindowBackgroundAppearance) {
    let applied = w.use_keyed_state("filesmate-native-composition", cx,
        |_, _| std::cell::Cell::new(None::<WindowBackgroundAppearance>));
    if applied.read(cx).replace(Some(material)) != Some(material) {
        w.set_background_appearance(material);
    }
}

/// Synchronize rounded DirectComposition corner clipping & DWM frame preference on popup/tool windows
/// so rounded cards never show square OS corners underneath.
pub(crate) fn sync_popup_corners(window: &mut Window, cx: &mut App, radius: f32) -> f32 {
    let radius = if window.is_maximized() || window.is_fullscreen() {
        0.
    } else if radius.is_finite() {
        radius.max(0.)
    } else {
        0.
    };
    let tenths = (radius * 10.).round() as i32;
    let state = window.use_keyed_state("filesmate-popup-corners", cx, |_, _| {
        std::cell::Cell::new(None::<(i32, bool)>)
    });
    if let Some((prev_tenths, prev_comp)) = state.read(cx).get()
        && prev_tenths == tenths
    {
        return if prev_comp { radius } else if radius > 0. { radius.min(8.) } else { 0. };
    }
    let composited = window.set_composition_corner_radius(px(radius));
    #[cfg(windows)]
    {
        use std::mem::size_of_val;
        use windows::Win32::{
            Foundation::HWND,
            Graphics::Dwm::{
                DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
                DWMWCP_ROUND, DwmSetWindowAttribute,
            },
        };
        let hwnd = crate::host_search::native_window_handle(window);
        if hwnd != 0 {
            let win_hwnd = HWND(hwnd as *mut _);
            let corners = if composited { DWMWCP_DONOTROUND } else { DWMWCP_ROUND };
            let border_none: u32 = 0xffff_fffe;
            unsafe {
                let _ = DwmSetWindowAttribute(
                    win_hwnd,
                    DWMWA_WINDOW_CORNER_PREFERENCE,
                    std::ptr::from_ref(&corners).cast(),
                    size_of_val(&corners) as u32,
                );
                let _ = DwmSetWindowAttribute(
                    win_hwnd,
                    DWMWA_BORDER_COLOR,
                    std::ptr::from_ref(&border_none).cast(),
                    size_of_val(&border_none) as u32,
                );
            }
        }
    }
    state.read(cx).set(Some((tenths, composited)));
    if composited { radius } else if radius > 0. { radius.min(8.) } else { 0. }
}

#[derive(Clone, Copy, Debug)]
pub struct Metrics {
    pub control_height: f32,
    pub title_height: f32,
    pub tab_height: f32,
    pub toolbar_height: f32,
    pub input_height: f32,
    pub quick_query_size: f32,
    pub quick_query_height: f32,
    pub quick_result_height: f32,
    pub quick_name_size: f32,
    pub quick_details_size: f32,
    pub quick_icon_size: f32,
    pub quick_glyph_slot: f32,
    pub sidebar_width: f32,
    pub sidebar_compact_width: f32,
    pub sidebar_item_height: f32,
    pub control_radius: f32,
    pub row_radius: f32,
    pub address_radius: f32,
    pub card_radius: f32,
    pub gap: f32,
    pub menu_height: f32,
    pub settings_nav_width: f32,
    pub settings_compact_nav_width: f32,
    pub settings_content_padding: f32,
    pub settings_row_padding_x: f32,
    pub settings_row_padding_y: f32,
    pub settings_title_size: f32,
    pub settings_description_size: f32,
    pub settings_heading_size: f32,
    pub glyph_slot: f32,
    pub details_icon_size: f32,
    pub name_cell_padding: f32,
    pub command_icon_size: f32,
    pub badge_radius: f32,
}
impl Metrics {
    pub fn new(t: &ThemeSnapshot) -> Self {
        let radii = CornerRadii::new(t);
        let content = ContentMetrics::new(t);
        let control_height = content.control_height;
        let quick_query_size = (content.name_size + 5.).max(20.);
        Self {
            control_height,
            title_height: (control_height + 8.).max(48.),
            tab_height: (control_height + 6.).max(38.),
            toolbar_height: (control_height + 8.).max(44.),
            input_height: content.input_height,
            // Quick gives the editor primacy while keeping the configured font and list sizing.
            quick_query_size,
            quick_query_height: content.input_height.max((quick_query_size * 1.3).ceil() + 10.),
            quick_name_size: content.name_size.max(16.),
            quick_details_size: content.details_size.max(13.),
            quick_icon_size: 24.,
            quick_glyph_slot: 32.,
            quick_result_height: content.quick_result_height,
            sidebar_width: 220.,
            sidebar_compact_width: 52.,
            sidebar_item_height: (control_height + 2.).max(34.),
            control_radius: radii.control,
            row_radius: radii.row,
            address_radius: radii.control,
            card_radius: radii.surface,
            gap: t.gap,
            menu_height: control_height.max(32.),
            settings_nav_width: 240.,
            settings_compact_nav_width: 52.,
            settings_content_padding: t.gap * 4.,
            settings_row_padding_x: t.gap * 2.25,
            settings_row_padding_y: t.gap * 1.75,
            settings_title_size: Typography::BODY,
            settings_description_size: Typography::HELP,
            settings_heading_size: Typography::PAGE,
            glyph_slot: 24.,
            details_icon_size: 20.,
            name_cell_padding: t.gap * 0.5,
            command_icon_size: 16.,
            badge_radius: 17.,
        }
    }
}
pub fn font(t: &ThemeSnapshot) -> Font {
    Font { family: t.font.clone().into(), features: FontFeatures::default(),
        fallbacks: Some(FontFallbacks::from_fonts(t.fallbacks.clone())),
        weight: FontWeight(t.font_weight as f32), style: FontStyle::Normal }
}
pub fn glyph(icon: Glyph, size: f32, ink: u32) -> Div {
    glyph_inherited(icon, size).text_color(rgb(ink))
}

/// Resolve the colour at paint time so inherited hover and disabled states work.
/// GPUI caches the monochrome tile by artwork path and physical size.
pub fn glyph_inherited(icon: Glyph, size: f32) -> Div {
    div().size(px(size)).flex_none().flex().items_center().justify_center().child(
        canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                let color = window.text_style().color;
                let _ = window.paint_svg(bounds, icon.path().into(), Default::default(), color, cx);
            },
        ).size(px(size)).flex_none(),
    )
}
pub fn command_content(p: &Presentation, show_label: bool, t: &ThemeSnapshot) -> Div {
    let mut d = div().flex().items_center().gap(px(t.gap * 0.5)).min_w_0();
    if let Some(icon) = p.spec.icon {
        d = d.child(glyph(
            icon,
            16.,
            if p.state.enabled { t.text } else { t.disabled },
        ));
    }
    if show_label || p.spec.icon.is_none() {
        d = d.child(p.spec.label);
    }
    d
}
pub struct Hint {
    pub text: String,
    pub theme: ThemeSnapshot,
}
impl Render for Hint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        hint_body(self.text.clone(), &self.theme)
    }
}

pub(crate) fn hint_body(text: String, t: &ThemeSnapshot) -> Div {
    div()
        .max_w(px(360.))
        .px(px(t.gap.max(6.)))
        .py(px((t.gap * 0.65).max(4.)))
        .rounded(px(CornerRadii::new(t).control))
        .bg(floating_material(t))
        .shadow(elevation::shadows(t, elevation::Elevation::Popover))
        .border_1()
        .border_color(rgb(t.border))
        .font(font(t))
        .text_size(px(t.details_font_size))
        .text_color(rgb(t.text))
        .child(text)
}

pub fn checkbox(checked: bool, t: &ThemeSnapshot) -> Div {
    div()
        .w(px(16.))
        .h(px(16.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px((Metrics::new(t).control_radius / 3.).min(4.)))
        .border_1()
        .border_color(rgb(if checked { t.accent } else { t.muted }))
        .bg(rgb(if checked { t.accent } else { t.panel }))
        .when(checked, |d| d.child(glyph(Glyph::Check, 12., t.on_accent)))
}

/// Shared presentation surfaces from archived SkinPalette and actual reference samples.
/// Keep component-specific light/dark fills here; components never own a second palette.
#[derive(Clone, Copy)]
pub enum SurfaceRole { SettingsControl, SettingsControlBorder, TypographyPreview,
    Sidebar, ControlHover, QuickCanvas, QuickResult, QuickSelected, Floating,
    FileStripe, FileHover, FileSelected, FileSelectedHover, FileHoverBorder }
pub fn ink(t: &ThemeSnapshot, role: SurfaceRole) -> u32 {
    use SurfaceRole::*;
    if t.custom_colors || t.skin == Skin::Light {
        return match role {
            Sidebar => t.sidebar,
            SettingsControl | TypographyPreview | Floating => t.raised,
            SettingsControlBorder | FileHoverBorder => t.border,
            QuickCanvas => t.canvas,
            QuickResult => t.panel,
            QuickSelected | FileSelected => t.selected,
            ControlHover | FileHover => t.hover,
            FileSelectedHover => control_state::selected_hover_rgb(t.text, t.selected),
            FileStripe => blend(t.muted, t.panel, 0.045),
        };
    }
    match (role, t.skin) {
        (Sidebar, _) => t.sidebar,
        (SettingsControl, Skin::Dark) => 0x323232,
        (SettingsControl, _) => t.raised,
        (SettingsControlBorder, _) => t.border,
        (TypographyPreview, _) => t.raised,
        (Floating, Skin::Dark) => 0x2c2c2c,
        (QuickCanvas | Floating, _) => t.canvas,
        (QuickResult, _) => t.panel,
        (QuickSelected, Skin::Dark) => 0x3a3c40,
        (QuickSelected, _) => t.selected,
        (FileStripe, _) => blend(t.muted, t.panel, 0.045),
        (FileHover, _) => blend(t.text, t.panel, 24. / 255.),
        (FileSelected, _) => blend(t.accent, t.panel, 61. / 255.),
        (FileSelectedHover, _) => blend(t.accent, t.panel, 72. / 255.),
        (FileHoverBorder, _) => blend(t.text, t.panel, 66. / 255.),
        (ControlHover, _) => blend(t.text, t.panel, control_state::CONTROL_HOVER_ALPHA),
    }
}

/// Shared monospace font token used across hash verification, code preview,
/// and tabular numeric badges so components never hardcode `"Consolas"`.
pub fn mono_font(t: &ThemeSnapshot) -> Font {
    let mut f = gpui::font("Consolas");
    f.weight = FontWeight(t.font_weight as f32);
    f
}

/// WCAG-checked semantic status inks adapted to both light and dark surfaces
/// (including Dark, Forest, and custom user skins).
pub mod status {
    use super::color_math;
    use fm_contracts::ThemeSnapshot;

    pub fn success(t: &ThemeSnapshot, surface: u32) -> u32 {
        let seed = if color_math::dark_surface(surface) { 0x34d399 } else { 0x107c10 };
        let _ = t;
        color_math::readable(seed, surface, 4.5)
    }

    pub fn warning(t: &ThemeSnapshot, surface: u32) -> u32 {
        let seed = if color_math::dark_surface(surface) { 0xfbbf24 } else { 0xb45309 };
        let _ = t;
        color_math::readable(seed, surface, 4.5)
    }

    pub fn info(t: &ThemeSnapshot, surface: u32) -> u32 {
        let seed = if color_math::dark_surface(surface) { 0x60a5fa } else { 0x2563eb };
        let _ = t;
        color_math::readable(seed, surface, 4.5)
    }

    pub fn danger(t: &ThemeSnapshot, surface: u32) -> u32 {
        color_math::readable(t.danger, surface, 4.5)
    }
}
pub(crate) use fm_contracts::skin::blend;

pub fn type_badge_colors(t:&ThemeSnapshot,name:&str,directory:bool)->(u32,u32) {
    type_badge_palette(t, name, directory, false)
}
pub(crate) fn type_badge_palette(t:&ThemeSnapshot,name:&str,directory:bool,selected:bool)->(u32,u32) {
    let extension = std::path::Path::new(name).extension().and_then(|extension| extension.to_str())
        .unwrap_or("").to_ascii_lowercase();
    let tone = if directory { 3 } else { match extension.as_str() {
        "doc"|"docx"|"odt"|"rtf"=>1,
        "xls"|"xlsx"|"ods"|"csv"|"exe"|"com"=>2,
        "zip"|"7z"|"rar"|"tar"|"gz"|"js"|"ts"|"cs"|"cpp"|"py"|"html"|"css"|"json"|"xml"=>3,
        "png"|"jpg"|"jpeg"|"gif"|"webp"|"heic"|"svg"|"psd"|"mp4"|"mkv"|"mov"|"webm"=>4,
        "pdf"|"ppt"|"pptx"|"mp3"|"wav"|"flac"|"m4a"|"ogg"=>5,
        _=>0,
    }};
    let surface = if selected { ink(t, SurfaceRole::FileSelected) } else { t.panel };
    let light = color_math::light_surface(t.panel);
    let tones = if light {
        [t.muted, 0x256cbb, 0x007665, 0x996013, 0x6b3fb4, 0xc4313b]
    } else {
        [t.muted, 0x92c6ef, 0x7fcbb0, 0xe4c082, 0xc4acf0, 0xe7a0aa]
    };
    let seed = tones[tone];
    let fill = blend(seed, surface, if light { 0.13 } else { 0.18 });
    (fill, color_math::readable(seed, fill, 4.5))
}
pub fn role_surface(t: &ThemeSnapshot, role: SurfaceRole) -> Hsla { surface(t, ink(t,role)) }

/// Search owners supply verified match spans; every result renderer shares these colors.
pub fn search_highlight(t: &ThemeSnapshot) -> HighlightStyle {
    HighlightStyle { color: Some(rgb(t.search_hit_text).into()),
        background_color: Some(rgb(t.search_hit).into()), ..Default::default() }
}

/// Common fill behind the tabs, navigation row, and sidebar.
pub(crate) fn browser_frame(t: &ThemeSnapshot) -> Hsla {
    underlay_surface(t, if t.explorer { t.sidebar } else { blend(t.sidebar, t.panel, 0.35) })
}

pub fn surface(t: &ThemeSnapshot, ink: u32) -> Hsla {
    let mut color: Hsla = rgb(ink).into();
    color.a = t.background_alpha.clamp(0., 1.);
    color
}

/// Divide the canvas opacity between overlapping background fills. Two such
/// fills combine to the user's chosen opacity while controls keep their contrast.
pub(crate) fn underlay_surface(t: &ThemeSnapshot, ink: u32) -> Hsla {
    let mut color = surface(t, ink);
    color.a = 1. - (1. - color.a).sqrt();
    color
}

pub fn card_surface(t: &ThemeSnapshot, ink: u32) -> Hsla {
    let mut color: Hsla = rgb(ink).into();
    let a = t.background_alpha.clamp(0., 1.);
    color.a = if a < 0.99 { (a + 0.14).clamp(0.32, 0.94) } else { a };
    color
}

pub fn layered_canvas(t: &ThemeSnapshot, ink: u32, wallpaper_active: bool) -> Hsla {
    let mut color = underlay_surface(t, ink);
    if wallpaper_active {
        color.a = (t.background_alpha * 0.42).clamp(0.06, 0.72);
    }
    color
}

pub(crate) fn picker_canvas(t: &ThemeSnapshot) -> Hsla {
    // The picker shares a redirected surface with its native document previews.
    // Resolve its backing before drawing the translucent chrome and content.
    let tint = (1. - t.background_alpha.clamp(0., 1.)) * 0.45;
    rgb(blend(t.sidebar, t.canvas, tint)).into()
}

fn floating_alpha(alpha: f32) -> f32 {
    0.90 + 0.10 * alpha.clamp(0., 1.)
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn floating_cards_track_opacity_without_fading_their_foreground() {
    let values = [0., 0.15, 0.4, 0.7, 0.9, 1.].map(floating_alpha);
    assert!(values.windows(2).all(|a| a[0] < a[1]));
    assert_eq!(values[0], 0.90);
    assert_eq!(values[5], 1.);
}

pub(crate) fn floating_material(t: &ThemeSnapshot) -> Background {
    let top = blend(t.sidebar, t.raised, 0.16);
    let bottom = blend(t.panel, t.raised, 0.46);
    let mut top_c: Hsla = rgb(top).into();
    let mut bot_c: Hsla = rgb(bottom).into();
    // Keep text readable over file rows without collapsing every opacity
    // below 90% into one identical setting. Only the backdrop is translucent.
    let alpha = floating_alpha(t.background_alpha);
    top_c.a = alpha;
    bot_c.a = alpha;
    linear_gradient(160., linear_color_stop(top_c, 0.), linear_color_stop(bot_c, 1.))
}
/// Direction-aware menu paint only; the owner keeps its opening ID across native
/// publications. Reduced motion skips both translation and opacity completely.
pub fn appear_menu<E: IntoElement + Styled + 'static>(
    id: impl Into<ElementId>, body: E, t: &ThemeSnapshot, above_anchor: bool,
) -> AnyElement {
    if t.reduce_motion || t.animation_ms == 0 { return body.into_any_element(); }
    body.with_animation(id, Animation::new(std::time::Duration::from_millis(u64::from(t.animation_ms.min(120)))),
        move |element, progress| {
            let (alpha, offset)=popup_animation::entry_sample(progress, above_anchor);
            element.opacity(alpha).top(px(offset))
        }).into_any_element()
}

pub(crate) fn appear_submenu(id: impl Into<ElementId>, body: AnyElement, t: &ThemeSnapshot) -> AnyElement {
    let duration = motion_duration(t, MotionRole::Popup).min(std::time::Duration::from_millis(90));
    if duration.is_zero() { return body; }
    div().absolute().inset_0().child(body)
        .with_animation(id, Animation::new(duration), |element, progress| {
            let (opacity, _) = popup_animation::entry_sample(progress, false);
            element.opacity(0.5 + 0.5 * opacity)
        })
        .into_any_element()
}

/// A settings destination owns its entry ID; changes within the page never restart it.
pub fn appear_page<E: IntoElement + Styled + 'static>(
    id: impl Into<ElementId>, body: E, t: &ThemeSnapshot,
) -> AnyElement {
    appear_destination(id, body, t, false)
}

/// The heading and page use the same timing, even with a custom skin.
pub fn appear_header<E: IntoElement + Styled + 'static>(
    id: impl Into<ElementId>, body: E, t: &ThemeSnapshot,
) -> AnyElement {
    appear_destination(id, body, t, true)
}

fn appear_destination<E: IntoElement + Styled + 'static>(
    id: impl Into<ElementId>, body: E, t: &ThemeSnapshot, header: bool,
) -> AnyElement {
    let duration = motion_duration(t, MotionRole::Popup).min(std::time::Duration::from_millis(120));
    if duration.is_zero() { return body.into_any_element(); }
    body.with_animation(id, Animation::new(duration), move |element, progress| {
        let (alpha, offset) = popup_animation::entry_sample(progress, true);
        let element = element.opacity(alpha);
        if header { element.left(px(offset)) } else { element.top(px(offset)) }
    }).into_any_element()
}

/// Called only while the content is moving. The settled tree has no animation
/// wrapper or timer. Keep rows at their final vertical hit positions.
pub(crate) fn appear_content_switch<E: Styled>(
    body: E, (alpha, offset): (f32, f32), window: &Window,
) -> E {
    window.request_animation_frame();
    body.relative().opacity(alpha).left(px(offset))
}

pub(crate) fn content_duration(t: &ThemeSnapshot) -> std::time::Duration {
    motion_duration(t, MotionRole::Popup).min(std::time::Duration::from_millis(100))
}

pub fn appear<E: IntoElement + Styled + 'static>(
    id: impl Into<ElementId>,
    body: E,
    t: &ThemeSnapshot,
) -> AnyElement {
    let duration = motion_duration(t, MotionRole::Popup).min(std::time::Duration::from_millis(120));
    if duration.is_zero() { return body.into_any_element(); }
    body.with_animation(id, Animation::new(duration), |element, progress| {
        element.opacity(popup_animation::entry_sample(progress, false).0)
    }).into_any_element()
}

/// Shared card selection visuals. The caller retains radio/checkbox semantics and routes.
/// Action menu items use their ordinary command surface instead of this component.
#[derive(Clone, Copy, Debug)]
pub struct ChoiceCardState { pub selected: bool, pub enabled: bool }
/// State overlays tint the existing surface instead of repainting a pale opaque panel.
pub fn choice_tint(t: &ThemeSnapshot, selected: bool) -> Hsla {
    if t.custom_colors || t.skin == Skin::Light { return surface(t, if selected { t.selected } else { t.hover }); }
    let mut color: Hsla = rgb(t.accent).into();
    color.a = if selected { control_state::selected_alpha(t.skin == Skin::Light, t.background_alpha) }
        else { control_state::CHOICE_IDLE_HOVER_ALPHA * t.background_alpha.clamp(0., 1.) };
    color
}
/// Group children add only the residual needed to reach the same final tint as a single card.
pub(crate) fn choice_hover_tint(t: &ThemeSnapshot, selected: bool, grouped: bool) -> Hsla {
    if t.custom_colors { return surface(t, if selected { control_state::selected_hover_rgb(t.text, t.selected) } else { t.hover }); }
    if !selected { return choice_tint(t, false); }
    let mut tint = choice_tint(t, true);
    let target = control_state::hovered_selected_alpha(tint.a);
    tint.a = if grouped { control_state::overlay_alpha(tint.a, target) } else { target };
    tint
}
/// Ordinary commands keep a committed toggle surface while hovering.
pub fn command_hover_surface(t: &ThemeSnapshot, selected: bool) -> Hsla {
    if selected { surface(t, t.selected) } else { role_surface(t, SurfaceRole::ControlHover) }
}
pub fn sidebar_row<E: Styled>(body: E, t: &ThemeSnapshot) -> E {
    let m = Metrics::new(t);
    body.w_full().min_w_0().h(px(m.sidebar_item_height)).px(px(m.gap))
        .flex().items_center().gap(px(m.gap * 0.5)).rounded(px(m.row_radius))
        .font(font(t)).text_size(px(t.font_size))
}
pub fn sidebar_content(icon: impl IntoElement, label: Option<String>, t: &ThemeSnapshot) -> Div {
    let m = Metrics::new(t);
    let compact = label.is_none();
    div().w_full().min_w_0().flex().items_center().gap(px(m.gap * 0.5))
        .when(compact, |d| d.justify_center())
        .child(div().w(px(m.glyph_slot)).flex_shrink_0().flex().items_center().justify_center().child(icon))
        .when_some(label, |d, label| d.child(div().min_w_0().truncate().child(label)))
}
pub fn sidebar_command_content(p: &Presentation, label: &str, show_label: bool, t: &ThemeSnapshot) -> Div {
    let m = Metrics::new(t);
    let icon = p.spec.icon.map(|icon| glyph(icon, m.command_icon_size,
        if p.state.enabled { t.text } else { t.disabled }));
    sidebar_content(div().children(icon), show_label.then(|| label.to_owned()), t)
}
/// Opaque empty outline after content paint; no new layout, hitbox or shadow.
pub fn paint_control_focus(bounds: Bounds<Pixels>, t: &ThemeSnapshot, input: bool, on_accent: bool, w: &mut Window) {
    let Some(rect) = control_state::focus_rect([f32::from(bounds.left()), f32::from(bounds.top()),
        f32::from(bounds.size.width), f32::from(bounds.size.height)]) else { return; };
    let m = Metrics::new(t);
    let outer = if input { m.address_radius } else { m.control_radius };
    let radius = inset_radius(outer, rect[0] - f32::from(bounds.left()));
    w.paint_quad(outline(Bounds::new(point(px(rect[0]), px(rect[1])), size(px(rect[2]), px(rect[3]))),
        rgb(if on_accent && !t.custom_colors { t.on_accent } else { t.focus }), BorderStyle::default()).border_widths(px(control_state::FOCUS_WIDTH)).corner_radii(px(radius)));
}
/// A preview segment keeps keyboard focus below the capsule, not around selection.
pub fn paint_segment_focus(bounds: Bounds<Pixels>, t: &ThemeSnapshot, w: &mut Window) {
    let Some(r)=control_state::segment_focus_rect([f32::from(bounds.left()),f32::from(bounds.top()),
        f32::from(bounds.size.width),f32::from(bounds.size.height)]) else {return;};
    w.paint_quad(fill(Bounds::new(point(px(r[0]),px(r[1])),size(px(r[2]),px(r[3]))),rgb(t.focus)).corner_radii(px(0.75)));
}
/// Keyboard focus shares the selected choice surface's edge and radius.
pub fn paint_choice_focus(bounds: Bounds<Pixels>, t: &ThemeSnapshot, w: &mut Window) {
    let width=(f32::from(bounds.size.width)-1.).max(0.);
    let height=(f32::from(bounds.size.height)-1.).max(0.);
    if width<=0. || height<=0. { return; }
    let rect=Bounds::new(point(bounds.left()+px(0.5),bounds.top()+px(0.5)),size(px(width),px(height)));
    w.paint_quad(outline(rect,rgb(t.focus),BorderStyle::default())
        .border_widths(px(1.)).corner_radii(px(inset_radius(CornerRadii::new(t).control, 0.5))));
}
/// The compact group-row focus remains visible without crossing its label/icon.
pub fn paint_sidebar_row_focus(bounds:Bounds<Pixels>,t:&ThemeSnapshot,w:&mut Window) {
    let Some(rect)=control_state::sidebar_focus_rect([f32::from(bounds.left()),f32::from(bounds.top()),
        f32::from(bounds.size.width),f32::from(bounds.size.height)]) else {return;};
    w.paint_quad(outline(Bounds::new(point(px(rect[0]),px(rect[1])),size(px(rect[2]),px(rect[3]))),
        rgb(t.focus),BorderStyle::default()).border_widths(px(1.5)).corner_radii(px(
            inset_radius(CornerRadii::new(t).row, rect[0] - f32::from(bounds.left()))
        )));
}
pub fn choice_shadow(t: &ThemeSnapshot) -> BoxShadow {
    elevation::control(t)
}
#[derive(Clone, Copy)]
pub enum MotionRole { Popup, Selection, Segment }
pub fn motion_duration(t:&ThemeSnapshot, role:MotionRole)->std::time::Duration {
    if t.reduce_motion || t.animation_ms == 0 { return std::time::Duration::ZERO; }
    match role {
        MotionRole::Popup=>std::time::Duration::from_millis(t.animation_ms as u64),
        MotionRole::Selection=>std::time::Duration::from_millis((t.animation_ms as u64 + 30).clamp(100,180)),
        MotionRole::Segment=>choice_motion::segment_duration(t.animation_ms,t.reduce_motion),
    }
}
pub(crate) fn control_corner_radius(t: &ThemeSnapshot) -> f32 {
    CornerRadii::new(t).control
}

/// Selection shares a single edge with the control. Reserve the full focus
/// color for keyboard navigation, including on custom palettes.
pub(crate) fn choice_outline(t: &ThemeSnapshot, selected: bool) -> u32 {
    if selected {
        blend(t.accent, t.panel, if t.skin == Skin::Light { 0.62 } else { 0.72 })
    } else {
        blend(t.border, t.panel, 0.84)
    }
}
#[cfg(test)]
mod choice_edge_tests {
    use super::{CornerRadii, Metrics, Skin, ThemeSnapshot, choice_outline, control_corner_radius, inset_radius};

    #[test]
    fn control_and_selection_share_the_theme_radius_and_allow_square_themes() {
        for skin in [Skin::Light, Skin::Dark, Skin::Forest] {
            let mut theme = ThemeSnapshot::new(skin, 0);
            for radius in [0., 6., 8., 10., 16.] {
                theme.radius = radius;
                let corners = CornerRadii::new(&theme);
                assert_eq!(control_corner_radius(&theme), Metrics::new(&theme).control_radius);
                assert_eq!(inset_radius(corners.surface, 6.), corners.row);
            }
            assert_ne!(choice_outline(&theme, true), theme.accent);
            assert_ne!(choice_outline(&theme, true), choice_outline(&theme, false));
        }
    }
}

fn choice_base(t: &ThemeSnapshot, state: ChoiceCardState, grouped: bool) -> Div {
    let radius = control_corner_radius(t);
    let border = choice_outline(t, state.selected && state.enabled);
    div().min_w_0().border_1().rounded(px(radius))
        .border_color(if grouped && state.selected { transparent_black() } else { rgb(border).into() })
        .bg(if state.selected && !grouped { choice_tint(t,true) } else { transparent_black() })
        .text_color(rgb(if state.enabled { t.text } else { t.disabled }))
        .when(state.enabled, |d| d.cursor_pointer()
            .hover(|d| d.bg(choice_hover_tint(t, state.selected, grouped))))
}
pub fn choice_card(t: &ThemeSnapshot, state: ChoiceCardState) -> Div { choice_base(t,state,false) }
pub fn choice_group_card(t: &ThemeSnapshot, state: ChoiceCardState) -> Div { choice_base(t,state,true) }
/// Borderless segment item sitting inside a `ChoiceGroup::segmented_track()` container.
pub fn choice_segment_item(t: &ThemeSnapshot, state: ChoiceCardState) -> Div {
    let active_ink = if !state.enabled {
        t.disabled
    } else if state.selected {
        color_math::readable(t.accent, t.panel, 4.5)
    } else {
        blend(t.text, t.muted, 0.86)
    };
    div().min_w_0().rounded(px(CornerRadii::new(t).row)).border_1().border_color(transparent_black())
        .bg(transparent_black())
        .text_color(rgb(active_ink))
        .when(state.selected, |d| d.font_weight(FontWeight::SEMIBOLD))
        .when(state.enabled, |d| d.cursor_pointer()
            .hover(|d| d.bg(if state.selected { transparent_black() } else { role_surface(t, SurfaceRole::ControlHover) })))
}
mod choice_motion;
mod choice;
pub use choice::ChoiceGroup;
