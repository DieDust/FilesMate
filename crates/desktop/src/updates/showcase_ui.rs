//! Visual, low-friction, interactive "What's New" showcase modal with live-themed native GPUI
//! feature illustrations and 1-click "Try it now" CTAs.

use super::showcase::{FeatureHighlight, ReleaseShowcase, TryAction, VisualScene, parse_showcase};
use crate::{Browser, ui_catalog::Glyph, ui_icons, ui_style};
use fm_contracts::ThemeSnapshot;
use fm_settings::localization::tr;
use gpui::{prelude::*, *};
use std::rc::Rc;

const SHOWCASE_CTL: u64 = (1 << 44) + 75400;

/// Transient presentation state for the active What's New showcase modal.
#[derive(Default)]
pub(crate) struct ShowcaseUiState {
    pub slide: usize,
    pub more_collapsed: bool,
}
impl Global for ShowcaseUiState {}

pub(crate) fn reset_showcase(cx: &mut App) {
    cx.set_global(ShowcaseUiState::default());
}

fn ensure_showcase_state(cx: &App) -> (usize, bool) {
    cx.try_global::<ShowcaseUiState>()
        .map_or((0, false), |s| (s.slide, s.more_collapsed))
}

fn set_slide(index: usize, cx: &mut App) {
    cx.default_global::<ShowcaseUiState>().slide = index;
}

fn toggle_more(cx: &mut App) {
    let state = cx.default_global::<ShowcaseUiState>();
    state.more_collapsed = !state.more_collapsed;
}

fn scene_glyph(scene: VisualScene) -> Glyph {
    match scene {
        VisualScene::SpaceMap => Glyph::SpaceMap,
        VisualScene::AiMcp => Glyph::Share,
        VisualScene::Git => Glyph::Files,
        VisualScene::Updates => Glyph::Refresh,
        VisualScene::SplitTabs => Glyph::Files,
        VisualScene::Search => Glyph::Search,
        VisualScene::Preview => Glyph::Info,
        VisualScene::Transfer => Glyph::Share,
        VisualScene::Collection => Glyph::Tag,
        VisualScene::Themes => Glyph::Settings,
        VisualScene::General => Glyph::Info,
    }
}

fn friendly_version_badge(version: &str) -> String {
    let clean = version.trim().trim_start_matches('v');
    if let Some((_, polish)) = clean.split_once(".polish") {
        return format!("Polish{polish}");
    }
    format!("v{clean}")
}

/// Renders a live-themed, crisp, zero-bloat native GPUI illustration representing the feature.
/// Automatically adapts to Light/Dark mode, all 4 FilesMate skins, custom accent, and all 4 locales!
pub(crate) fn render_visual_scene(scene: VisualScene, t: &ThemeSnapshot) -> Div {
    let dark = ui_style::color_math::dark_surface(t.canvas);
    let radii = ui_style::CornerRadii::new(t);
    let accent_read = ui_style::color_math::readable(t.accent, t.panel, 4.2);
    let stage_bg = ui_style::blend(t.accent, t.canvas, if dark { 0.14 } else { 0.08 });
    let stage_border = rgba((t.accent << 8) | if dark { 0x44 } else { 0x34 });
    let card_bg = ui_style::surface(t, t.panel);
    let card_border = rgba((t.border << 8) | if dark { 0x70 } else { 0x80 });
    let soft_bg = ui_style::surface(t, t.canvas);

    let stage = div()
        .w_full()
        .h(px(236.))
        .rounded(px(radii.surface.max(12.)))
        .border_1()
        .border_color(stage_border)
        .bg(rgb(stage_bg))
        .p(px(14.))
        .flex()
        .flex_col()
        .justify_center()
        .overflow_hidden();

    let inner = match scene {
        VisualScene::SpaceMap => {
            // Header bands and extension colours mirror the live analyzer.
            let band = |name: &'static str, size: &'static str, color: u32| {
                div().w_full().h(px(19.)).rounded(px(4.)).flex_none().flex().items_center().gap(px(4.))
                    .px(px(5.)).text_size(px(10.5))
                    .bg(rgb(ui_style::blend(color, t.panel, if dark { 0.10 } else { 0.05 })))
                    .child(ui_icons::file_icon(name, true, 12.))
                    .child(div().flex_1().truncate().font_weight(FontWeight::SEMIBOLD).child(name))
                    .child(div().flex_none().whitespace_nowrap().child(size))
            };
            let file = |name: &'static str, size: &'static str, color: u32| {
                let bg = ui_style::blend(color, t.panel, if dark { 0.34 } else { 0.245 });
                div().flex_1().min_w_0().min_h_0().flex().flex_col().justify_center()
                    .px(px(3.)).rounded(px(4.)).bg(rgb(bg)).text_size(px(10.5))
                    .text_color(rgb(ui_style::color_math::readable(t.text, bg, 5.2)))
                    .child(div().truncate().font_weight(FontWeight::MEDIUM).child(name))
                    .child(div().truncate().child(size))
            };
            let color = |ext: &str| crate::space_map::example_tint(ext, t);
            div().size_full().flex().flex_col().gap(px(4.)).p(px(7.))
                .rounded(px(9.)).border_1().border_color(card_border).bg(card_bg)
                .text_color(rgb(t.text)).overflow_hidden()
                .child(div().flex().items_center().gap(px(6.)).text_size(px(11.))
                    .child(ui_style::glyph(Glyph::View, 14., accent_read))
                    .child(div().flex_1().truncate().font_weight(FontWeight::SEMIBOLD)
                        .child(tr("磁盘空间分析")))
                    .child(div().text_color(rgb(accent_read)).child("32 GB")))
                .child(div().w_full().h(px(4.)).rounded_full().bg(rgb(t.accent)))
                .child(div().flex_1().min_h_0().flex().flex_col().gap(px(2.)).p(px(3.))
                    .rounded(px(7.)).border_1().border_color(rgba((t.accent << 8) | 0x77))
                    .bg(rgb(ui_style::blend(t.accent, t.panel, 0.10)))
                .child(band("Workspace", "32 GB", t.accent))
                .child(div().w_full().flex_1().min_h_0().flex().gap(px(3.))
                    .child(div().w(relative(0.58)).flex_none().min_w_0().flex().flex_col().gap(px(2.))
                        .child(band(tr("whats_new.art.space_media"), "18 GB", t.accent))
                        .child(div().flex().flex_1().min_h_0().gap(px(2.))
                            .child(file("Film.mp4", "12 GB", color(".mp4")))
                            .child(div().w(relative(0.37)).flex_none().min_w_0().flex().flex_col().gap(px(2.))
                                .child(div().w_full().flex_1().min_h_0().flex().child(file("A.mp4", "3 GB", color(".mp4"))))
                                .child(div().w_full().flex_1().min_h_0().flex().child(file("B.zip", "3 GB", color(".zip")))))))
                    .child(div().flex_1().min_w_0().flex().flex_col().gap(px(2.))
                        .child(band(tr("whats_new.art.space_assets"), "9 GB", color(".zip")))
                        .child(div().flex().flex_1().min_h_0().gap(px(2.))
                            .child(file("Maps.zip", "4.5 GB", color(".zip")))
                            .child(file("Art.psd", "4.5 GB", color(".psd"))))
                        .child(band(tr("whats_new.art.space_docs"), "5 GB", color(".pdf")))
                        .child(div().flex().h(px(34.)).child(file("Book.pdf", "5 GB", color(".pdf")))))))
        }
        VisualScene::Transfer => {
            // Show the actual direction and a one-file result, including in narrow panes.
            let section = |icon, label, detail: Div| {
                div().w_full().flex_1().min_h_0().flex().flex_col().justify_center()
                    .gap(px(7.)).p(px(10.)).rounded(px(9.)).bg(card_bg)
                    .border_1().border_color(card_border).overflow_hidden()
                    .child(div().flex().items_center().gap(px(6.)).text_color(rgb(accent_read))
                        .text_size(px(12.)).font_weight(FontWeight::SEMIBOLD)
                        .child(ui_style::glyph(icon, 15., accent_read))
                        .child(div().flex_1().truncate().child(label)))
                    .child(detail)
            };
            let path = div().flex().items_center().gap(px(6.)).rounded(px(6.))
                .border_1().border_color(stage_border).bg(soft_bg).px(px(8.)).py(px(5.))
                .child(div().flex_1().min_w_0().truncate().child(r"D:\Team\Report.zip"))
                .child(div().flex_none().rounded(px(4.)).bg(rgb(stage_bg)).px(px(5.))
                    .text_color(rgb(accent_read)).text_size(px(10.)).child("Enter"));
            let received = div().flex().items_center().gap(px(7.)).py(px(4.))
                .child(ui_icons::file_icon("Report.zip", false, 20.))
                .child(div().flex_1().min_w_0().truncate().child("Report.zip"))
                .child(div().flex_none().text_size(px(11.)).child("12 MB"))
                .child(ui_style::glyph(Glyph::Check, 16., accent_read));
            div().size_full().flex().flex_col().items_center().justify_center().gap(px(3.))
                .text_color(rgb(t.text)).text_size(px(12.))
                .child(section(Glyph::DesktopPc, tr("远端设备"), path))
                .child(ui_style::glyph(Glyph::Download, 18., accent_read))
                .child(section(Glyph::Folder, tr("当前文件夹"), received))
        }
        VisualScene::Git => {
            let row = |name: &'static str, status: &'static str, color: u32| {
                div().w_full().flex().items_center().gap(px(6.)).text_size(px(11.))
                    .child(ui_icons::file_icon(name, false, 14.))
                    .child(div().flex_1().truncate().child(name))
                    .child(div().text_color(rgb(ui_style::color_math::readable(color, t.panel, 4.5)))
                        .child(tr(status)))
            };
            div().size_full().p(px(12.)).rounded(px(10.)).border_1().border_color(card_border)
                .bg(card_bg).flex().flex_col().gap(px(8.)).text_color(rgb(t.text))
                .child(div().flex().items_center().gap(px(6.)).text_size(px(12.))
                    .child(div().font_weight(FontWeight::SEMIBOLD).flex_1().truncate().child(tr("git.studio_title")))
                    .child(div().rounded_full().px(px(8.)).bg(soft_bg).text_color(rgb(accent_read)).child("main")))
                .child(row("README.md", "git.modified", t.accent))
                .child(row("palette.json", "git.staged", 0x139766))
                .child(div().flex().flex_col().p(px(6.)).bg(soft_bg).rounded(px(5.)).text_size(px(11.))
                    .child(div().text_color(rgb(ui_style::color_math::readable(0xe05769, t.canvas, 4.5))).child("−  File types"))
                    .child(div().text_color(rgb(ui_style::color_math::readable(0x139766, t.canvas, 4.5))).child("+  Extensions"))
                    .child(div().text_color(rgb(ui_style::color_math::readable(0x139766, t.canvas, 4.5))).child("+  Largest files")))
                .child(div().flex().items_center().gap(px(6.)).text_size(px(11.))
                    .child(div().flex_1().truncate().text_color(rgb(t.muted)).child(tr("git.message")))
                    .child(div().rounded(px(5.)).px(px(9.)).py(px(3.)).bg(soft_bg)
                        .text_color(rgb(accent_read)).child(tr("git.commit"))))
        }
        VisualScene::AiMcp => {
            let green = if dark { 0x4fd18b } else { 0x18864b };
            div()
                .w_full()
                .h_full()
                .flex()
                .flex_col()
                .justify_between()
                .gap(px(8.))
                // Top: AI Clients Row
                .child(
                    div()
                        .w_full()
                        .rounded(px(9.))
                        .border_1()
                        .border_color(card_border)
                        .bg(card_bg)
                        .px(px(10.))
                        .py(px(8.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .size(px(22.))
                                        .rounded(px(6.))
                                        .bg(rgba((t.accent << 8) | 0x20))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(ui_style::glyph(Glyph::Share, 12., accent_read)),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(t.text))
                                        .child(tr("whats_new.art.mcp_clients")),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .children(["Claude", "Cursor", "Codex"].into_iter().map(|name| {
                                    div()
                                        .px(px(6.))
                                        .py(px(1.5))
                                        .rounded_full()
                                        .bg(soft_bg)
                                        .border_1()
                                        .border_color(rgba((t.border << 8) | 0x60))
                                        .text_size(px(9.5))
                                        .text_color(rgb(t.muted))
                                        .child(name)
                                })),
                        ),
                )
                // Middle: Live Bridge Connector Pill
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(8.))
                        .child(div().flex_1().h(px(1.)).bg(rgba((t.accent << 8) | 0x42)))
                        .child(
                            div()
                                .px(px(10.))
                                .py(px(4.))
                                .rounded_full()
                                .border_1()
                                .border_color(rgba((green << 8) | 0x60))
                                .bg(rgba((green << 8) | if dark { 0x24 } else { 0x16 }))
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(div().size(px(6.5)).rounded_full().bg(rgb(green)))
                                .child(
                                    div()
                                        .font_family("Consolas")
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(green))
                                        .child("FilesMate  ·  MCP + Skill"),
                                ),
                        )
                        .child(div().flex_1().h(px(1.)).bg(rgba((t.accent << 8) | 0x42))),
                )
                // Bottom: FilesMate Native Workspace & 4 Quick Capability Tiles
                .child(
                    div()
                        .w_full()
                        .flex_1()
                        .rounded(px(9.))
                        .border_1()
                        .border_color(card_border)
                        .bg(card_bg)
                        .p(px(9.))
                        .flex()
                        .flex_col()
                        .justify_between()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .child(ui_icons::brand(15.))
                                        .child(
                                            div()
                                                .text_size(px(11.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(rgb(t.text))
                                                .child("FilesMate"),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(9.5))
                                        .text_color(rgb(accent_read))
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(tr("mcp.client.linked")),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .gap(px(5.))
                                .children([
                                    (Glyph::SpaceMap, tr("whats_new.art.mcp_cap_space")),
                                    (Glyph::Search, tr("whats_new.art.mcp_cap_dup")),
                                    (Glyph::Files, tr("whats_new.art.mcp_cap_org")),
                                    (Glyph::Info, tr("只读")),
                                ].into_iter().map(|(icon, cap)| {
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .px(px(5.))
                                        .py(px(6.))
                                        .rounded(px(6.))
                                        .bg(soft_bg)
                                        .border_1()
                                        .border_color(rgba((t.border << 8) | 0x55))
                                        .flex()
                                        .flex_col()
                                        .items_center()
                                        .gap(px(3.))
                                        .child(ui_style::glyph(icon, 13., accent_read))
                                        .child(
                                            div()
                                                .max_w_full()
                                                .truncate()
                                                .text_size(px(9.5))
                                                .text_color(rgb(t.text))
                                                .child(cap),
                                        )
                                })),
                        ),
                )
        }

        VisualScene::Updates => {
            let green = if dark { 0x4fd18b } else { 0x18864b };
            div()
                .w_full()
                .h_full()
                .rounded(px(10.))
                .border_1()
                .border_color(card_border)
                .bg(card_bg)
                .p(px(13.))
                .flex()
                .flex_col()
                .justify_between()
                .gap(px(9.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .size(px(30.))
                                        .rounded(px(8.))
                                        .bg(rgba((t.accent << 8) | 0x1c))
                                        .border_1()
                                        .border_color(rgba((t.accent << 8) | 0x3a))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(ui_icons::brand(18.)),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.))
                                        .child(
                                            div()
                                                .text_size(px(12.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(rgb(t.text))
                                                .child(tr("软件更新")),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.))
                                                .text_color(rgb(t.muted))
                                                .child(tr("whats_new.art.update_inline_hint")),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .px(px(8.))
                                .py(px(2.5))
                                .rounded_full()
                                .bg(rgba((green << 8) | 0x1e))
                                .border_1()
                                .border_color(rgba((green << 8) | 0x55))
                                .text_size(px(10.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(green))
                                .child("SHA-256 ✓"),
                        ),
                )
                // Version upgrade pills + progress meter
                .child(
                    div()
                        .w_full()
                        .rounded(px(8.))
                        .bg(soft_bg)
                        .border_1()
                        .border_color(rgba((t.border << 8) | 0x55))
                        .p(px(9.))
                        .flex()
                        .flex_col()
                        .gap(px(7.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .px(px(7.))
                                        .py(px(1.5))
                                        .rounded_full()
                                        .bg(card_bg)
                                        .border_1()
                                        .border_color(rgba((t.border << 8) | 0x60))
                                        .font_family("Consolas")
                                        .text_size(px(10.))
                                        .text_color(rgb(t.muted))
                                        .child("Polish396"),
                                )
                                .child(div().text_size(px(11.)).text_color(rgb(t.muted)).child("→"))
                                .child(
                                    div()
                                        .px(px(7.))
                                        .py(px(1.5))
                                        .rounded_full()
                                        .bg(rgba((green << 8) | 0x1c))
                                        .border_1()
                                        .border_color(rgba((green << 8) | 0x52))
                                        .font_family("Consolas")
                                        .text_size(px(10.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(green))
                                        .child("Polish397"),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .h(px(6.))
                                .rounded_full()
                                .overflow_hidden()
                                .bg(rgba((t.border << 8) | 0x66))
                                .child(div().w(relative(0.76)).h_full().rounded_full().bg(rgb(t.accent))),
                        ),
                )
                // Mini action buttons
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(px(6.))
                        .child(
                            div()
                                .px(px(9.))
                                .py(px(4.))
                                .rounded(px(6.))
                                .border_1()
                                .border_color(rgba((t.border << 8) | 0x70))
                                .bg(soft_bg)
                                .text_size(px(10.5))
                                .text_color(rgb(t.text))
                                .child(tr("重试下载")),
                        )
                        .child(
                            div()
                                .px(px(10.))
                                .py(px(4.))
                                .rounded(px(6.))
                                .bg(rgb(t.accent))
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(t.on_accent))
                                .child(tr("立即更新")),
                        ),
                )
        }

        // Clean versatile visual template for other scenes (SplitTabs, Search, Preview, Transfer, Collection, Themes, General)
        other => {
            let glyph = scene_glyph(other);
            div()
                .w_full()
                .h_full()
                .rounded(px(10.))
                .border_1()
                .border_color(card_border)
                .bg(card_bg)
                .p(px(16.))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(12.))
                .child(
                    div()
                        .size(px(68.))
                        .rounded(px(18.))
                        .bg(rgba((t.accent << 8) | if dark { 0x26 } else { 0x16 }))
                        .border_1()
                        .border_color(rgba((t.accent << 8) | 0x48))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(if other == VisualScene::General {
                            ui_icons::brand(34.).into_any_element()
                        } else {
                            ui_style::glyph(glyph, 30., accent_read).into_any_element()
                        }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(div().w(px(34.)).h(px(6.)).rounded_full().bg(rgba((t.accent << 8) | 0x55)))
                        .child(div().w(px(62.)).h(px(6.)).rounded_full().bg(rgba((t.border << 8) | 0x80)))
                        .child(div().w(px(24.)).h(px(6.)).rounded_full().bg(rgba((t.border << 8) | 0x60))),
                )
        }
    };

    stage.child(inner)
}

impl Browser {
    /// Renders the upgraded, centered, visual & interactive "What's New" showcase modal.
    pub(crate) fn render_release_showcase_modal(
        &self,
        id: &'static str,
        version: &str,
        raw_section: &str,
        window: &Window,
        dismiss: impl Fn(&mut Browser, &mut Context<Browser>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let dismiss_rc: Rc<dyn Fn(&mut Browser, &mut Context<Browser>)> = Rc::new(dismiss);
        let d = self.settings_design(cx);
        let t = self.theme.read(cx).clone();
        let radii = ui_style::CornerRadii::new(&t);
        let dark = ui_style::color_math::dark_surface(t.canvas);
        let accent_read = ui_style::color_math::readable(t.accent, t.panel, 4.2);

        let showcase: ReleaseShowcase = parse_showcase(raw_section);
        let vp = window.viewport_size();
        let vp_w = f32::from(vp.width);
        let vp_h = f32::from(vp.height);
        let modal_w = (vp_w - 40.).clamp(320., (756. * d.text_scale).min(860.));
        let modal_max_h = (vp_h - 40.).clamp(280., (628. * d.text_scale).min(760.));
        let wide = modal_w >= 590.;

        let (raw_slide, more_collapsed) = ensure_showcase_state(cx);
        let total = showcase.highlights.len();
        let slide = if total == 0 { 0 } else { raw_slide.min(total - 1) };

        let close_cb = dismiss_rc.clone();
        let close_btn = self.settings_visual_action(
            SHOWCASE_CTL + 1,
            tr("关闭新版介绍"),
            fm_platform_windows::accessibility::Role::Button,
            crate::settings_tab::appearance::SettingsActionState::Checked(false),
            true,
            div()
                .size(px(30.))
                .flex_none()
                .rounded(px(radii.control))
                .flex()
                .items_center()
                .justify_center()
                .hover(|s| s.bg(rgb(t.hover)))
                .child(ui_style::glyph(Glyph::Close, 13.5, t.muted)),
            move |host, cx| {
                reset_showcase(cx);
                close_cb(host, cx);
            },
            cx,
        );

        let version_short = friendly_version_badge(version);
        let version_full = if version.starts_with('v') {
            version.to_owned()
        } else {
            format!("v{version}")
        };

        // --- Header ---
        let header = div()
            .w_full()
            .min_w_0()
            .flex()
            .items_start()
            .justify_between()
            .gap(px(12.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(11.))
                    .child(
                        div()
                            .size(px(38.))
                            .flex_none()
                            .rounded(px(10.))
                            .border_1()
                            .border_color(rgba((t.accent << 8) | 0x3c))
                            .bg(rgba((t.accent << 8) | 0x16))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(ui_icons::brand(22.)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .flex_wrap()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .text_size(px((t.font_size + 3.5).clamp(16., 21.)))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(rgb(t.text))
                                            .child(tr("新版功能介绍")),
                                    )
                                    .child(
                                        div()
                                            .px(px(8.))
                                            .py(px(1.5))
                                            .rounded_full()
                                            .bg(rgba((t.accent << 8) | if dark { 0x2c } else { 0x18 }))
                                            .border_1()
                                            .border_color(rgba((t.accent << 8) | 0x42))
                                            .font_family("Consolas")
                                            .text_size(px((t.details_font_size - 0.5).max(10.5)))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(accent_read))
                                            .child(version_short),
                                    )
                                    .when(version_full != friendly_version_badge(version), |d| {
                                        d.child(
                                            div()
                                                .font_family("Consolas")
                                                .text_size(px((t.details_font_size - 1.5).max(10.)))
                                                .text_color(rgb(t.muted))
                                                .child(version_full),
                                        )
                                    }),
                            )
                            .when_some(showcase.summary.clone(), |col, summary| {
                                col.child(
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .whitespace_normal()
                                        .text_size(px(t.details_font_size))
                                        .text_color(rgb(t.muted))
                                        .child(summary),
                                )
                            }),
                    ),
            )
            .child(close_btn);

        // --- Body ---
        let mut body = div()
            .id((id, 10_u64))
            .w_full()
            .min_w_0()
            .flex_1()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(12.));

        if let Some(active) = showcase.highlights.get(slide) {
            let hero = self.render_spotlight_card(active, slide, wide, &t, dismiss_rc.clone(), cx);
            body = body.child(hero);

            // Clickable visual feature switcher strip
            if total > 1 {
                let mut tabs = div().w_full().min_w_0().flex().gap(px(8.));
                for (idx, hl) in showcase.highlights.iter().enumerate() {
                    let selected = idx == slide;
                    let glyph = scene_glyph(hl.visual);
                    let ink = if selected { accent_read } else { t.text };
                    let bg: gpui::Hsla = if selected {
                        rgba((t.accent << 8) | if dark { 0x26 } else { 0x16 }).into()
                    } else {
                        ui_style::surface(&t, t.canvas)
                    };
                    let border = if selected {
                        rgba((t.accent << 8) | 0x6a)
                    } else {
                        rgba((t.border << 8) | 0x62)
                    };
                    tabs = tabs.child(
                        div()
                            .id(("whats-new-tab", idx))
                            .flex_1()
                            .min_w_0()
                            .px(px(10.))
                            .py(px(8.))
                            .rounded(px(radii.control))
                            .border_1()
                            .border_color(border)
                            .bg(bg)
                            .cursor_pointer()
                            .hover(|s| {
                                if selected {
                                    s
                                } else {
                                    s.bg(ui_style::role_surface(&t, ui_style::SurfaceRole::ControlHover))
                                }
                            })
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .child(
                                div()
                                    .size(px(22.))
                                    .flex_none()
                                    .rounded(px(6.))
                                    .bg(rgba((t.accent << 8) | if selected { 0x28 } else { 0x12 }))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(ui_style::glyph(glyph, 12., if selected { accent_read } else { t.muted })),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(t.details_font_size))
                                    .font_weight(if selected { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                                    .text_color(rgb(ink))
                                    .child(hl.title.clone()),
                            )
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |_, _, _, cx| {
                                set_slide(idx, cx);
                                cx.notify();
                            })),
                    );
                }
                body = body.child(tabs);
            }
        } else {
            // Completely empty fallback
            body = body.child(
                div()
                    .w_full()
                    .p(px(16.))
                    .rounded(px(radii.control))
                    .bg(ui_style::surface(&t, t.canvas))
                    .text_size(px(t.details_font_size))
                    .text_color(rgb(t.muted))
                    .child(tr("暂无此版本的更新说明。")),
            );
        }

        // --- Compact "More improvements" strip ---
        if !showcase.more_items.is_empty() {
            let count = showcase.more_items.len();
            let show_items = !more_collapsed;
            let more_label = showcase
                .more_title
                .clone()
                .unwrap_or_else(|| tr("whats_new.more_title").to_owned());

            let mut more_box = div()
                .w_full()
                .flex_none()
                .min_w_0()
                .rounded(px(radii.control))
                .border_1()
                .border_color(rgba((t.border << 8) | 0x58))
                .bg(ui_style::surface(&t, t.canvas))
                .px(px(12.))
                .py(px(9.))
                .flex()
                .flex_col()
                .gap(px(7.));

            let header_row = div()
                .id("whats-new-more-toggle")
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|_, _, _, cx| {
                    toggle_more(cx);
                    cx.notify();
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_size(px(t.details_font_size))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(t.text))
                                .child(more_label),
                        )
                        .child(
                            div()
                                .px(px(6.))
                                .py(px(0.5))
                                .rounded_full()
                                .bg(rgba((t.muted << 8) | 0x22))
                                .text_size(px((t.details_font_size - 1.5).max(10.)))
                                .text_color(rgb(t.muted))
                                .child(count.to_string()),
                        ),
                )
                .child(
                    div()
                        .text_size(px(t.details_font_size - 0.5))
                        .text_color(rgb(accent_read))
                        .child(tr(if show_items { "收起详情" } else { "whats_new.expand_more" })),
                );
            more_box = more_box.child(header_row);

            if show_items {
                let mut grid = div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(7.));
                for item in &showcase.more_items {
                    let item_card = div()
                        .w_full()
                        .flex_none()
                        .min_w_0()
                        .flex()
                        .items_start()
                        .gap(px(7.))
                        .child(
                            div()
                                .mt(px(6.))
                                .size(px(5.))
                                .flex_none()
                                .rounded_full()
                                .bg(rgb(accent_read)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .whitespace_normal()
                                .text_size(px((t.details_font_size - 0.5).max(11.5)))
                                .line_height(relative(1.42))
                                .text_color(rgb(ui_style::blend(t.text, t.muted, 0.78)))
                                .when_some(item.lead.clone(), |el, lead| {
                                    el.child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(t.text))
                                            .child(lead),
                                    )
                                })
                                .child(item.detail.clone()),
                        );
                    grid = grid.child(item_card);
                }
                more_box = more_box.child(grid);
            }
            body = body.child(more_box);
        }

        // --- Footer Bar (Dots + Prev / Next or Done) ---
        let mut dots = div().flex().items_center().gap(px(5.));
        for idx in 0..total {
            let active = idx == slide;
            dots = dots.child(
                div()
                    .id(("whats-new-dot", idx))
                    .h(px(6.))
                    .w(px(if active { 18. } else { 6. }))
                    .rounded_full()
                    .bg(if active {
                        Hsla::from(rgb(t.accent))
                    } else {
                        Hsla::from(rgba((t.muted << 8) | 0x55))
                    })
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |_, _, _, cx| {
                        set_slide(idx, cx);
                        cx.notify();
                    })),
            );
        }

        let is_last = total <= 1 || slide + 1 >= total;
        let done_cb = dismiss_rc.clone();
        let prev_btn = (slide > 0).then(|| {
            self.settings_button(
                SHOWCASE_CTL + 2,
                tr("上一步"),
                true,
                move |_, cx| {
                    set_slide(slide.saturating_sub(1), cx);
                    cx.notify();
                },
                cx,
            )
        });
        let next_or_done = if is_last {
            self.settings_primary_button(
                SHOWCASE_CTL + 3,
                tr("whats_new.done"),
                true,
                move |host, cx| {
                    reset_showcase(cx);
                    done_cb(host, cx);
                },
                cx,
            )
        } else {
            self.settings_primary_button(
                SHOWCASE_CTL + 3,
                tr("下一步"),
                true,
                move |_, cx| {
                    set_slide(slide + 1, cx);
                    cx.notify();
                },
                cx,
            )
        };

        let footer = div()
            .w_full()
            .pt(px(4.))
            .border_t_1()
            .border_color(rgba((t.border << 8) | 0x45))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(dots)
                    .when(total > 1, |d| {
                        d.child(
                            div()
                                .text_size(px((t.details_font_size - 0.5).max(11.)))
                                .text_color(rgb(t.muted))
                                .child(format!("{} / {}", slide + 1, total)),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .children(prev_btn)
                    .child(next_or_done),
            );

        let card = crate::notification_card::floating(&t, id, modal_w)
            .max_h(px(modal_max_h))
            .p(px(18.))
            .gap(px(13.))
            .child(header)
            .child(body)
            .child(footer);

        // Centered modal over a gentle dim scrim; clicking outside dismisses cleanly.
        let backdrop_cb = dismiss_rc;
        let overlay = div()
            .id((id, 99_u64))
            .w(vp.width)
            .h(vp.height)
            .bg(rgba(if dark { 0x0000_0070 } else { 0x0f17_2a42 }))
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |host, _, _, cx| {
                    reset_showcase(cx);
                    backdrop_cb(host, cx);
                }),
            )
            .child(ui_style::appear_menu((id, 2_u64), card, &t, true));

        deferred(
            anchored()
                .position_mode(AnchoredPositionMode::Window)
                .anchor(Corner::TopLeft)
                .position(point(px(0.), px(0.)))
                .child(overlay),
        )
        .with_priority(95)
        .into_any_element()
    }

    fn render_spotlight_card(
        &self,
        hl: &FeatureHighlight,
        slide: usize,
        wide: bool,
        t: &ThemeSnapshot,
        dismiss: Rc<dyn Fn(&mut Browser, &mut Context<Browser>)>,
        cx: &mut Context<Self>,
    ) -> Div {
        let radii = ui_style::CornerRadii::new(t);
        let dark = ui_style::color_math::dark_surface(t.canvas);
        let accent_read = ui_style::color_math::readable(t.accent, t.panel, 4.2);

        let visual_pane = div()
            .when(wide, |d| d.w(relative(0.54)).flex_none())
            .when(!wide, |d| d.w_full())
            .min_w_0()
            .child(render_visual_scene(hl.visual, t));

        let badge_text = hl
            .badge
            .clone()
            .unwrap_or_else(|| tr("whats_new.highlight_badge").to_owned());

        let mut copy_col = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .justify_between()
            .gap(px(12.))
            .py(px(2.))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(9.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .px(px(8.))
                                    .py(px(2.))
                                    .rounded_full()
                                    .bg(rgba((t.accent << 8) | if dark { 0x2c } else { 0x18 }))
                                    .border_1()
                                    .border_color(rgba((t.accent << 8) | 0x42))
                                    .text_size(px((t.details_font_size - 1.).max(10.5)))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(accent_read))
                                    .child(badge_text),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .whitespace_normal()
                            .text_size(px((t.font_size + 3.).clamp(15.5, 20.)))
                            .font_weight(FontWeight::BOLD)
                            .line_height(relative(1.28))
                            .text_color(rgb(t.text))
                            .child(hl.title.clone()),
                    )
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .whitespace_normal()
                            .text_size(px(t.font_size.max(12.5)))
                            .line_height(relative(1.56))
                            .text_color(rgb(ui_style::blend(t.text, t.muted, 0.78)))
                            .child(hl.description.clone()),
                    )
                    .when(!hl.chips.is_empty(), |col| {
                        col.child(
                            div()
                                .w_full()
                                .pt(px(2.))
                                .flex()
                                .flex_wrap()
                                .gap(px(6.))
                                .children(hl.chips.iter().map(|chip| {
                                    div()
                                        .px(px(8.))
                                        .py(px(3.5))
                                        .rounded_full()
                                        .bg(ui_style::surface(t, t.canvas))
                                        .border_1()
                                        .border_color(rgba((t.border << 8) | 0x68))
                                        .flex()
                                        .items_center()
                                        .gap(px(5.))
                                        .child(
                                            div()
                                                .size(px(5.))
                                                .rounded_full()
                                                .bg(rgb(accent_read)),
                                        )
                                        .child(
                                            div()
                                                .text_size(px((t.details_font_size - 0.5).max(11.)))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(rgb(t.text))
                                                .child(chip.clone()),
                                        )
                                })),
                        )
                    }),
            );

        if let Some(action) = hl.try_action {
            let dismiss_for_cta = dismiss;
            let cta = div()
                .id(("whats-new-try-cta", slide))
                .px(px(12.))
                .py(px(7.))
                .rounded(px(radii.control))
                .border_1()
                .border_color(rgba((t.accent << 8) | 0x5c))
                .bg(rgba((t.accent << 8) | if dark { 0x26 } else { 0x16 }))
                .cursor_pointer()
                .hover(|s| s.bg(rgba((t.accent << 8) | if dark { 0x38 } else { 0x24 })))
                .flex()
                .items_center()
                .gap(px(6.))
                .child(ui_style::glyph(scene_glyph(hl.visual), 13.5, accent_read))
                .child(
                    div()
                        .text_size(px(t.details_font_size.max(12.)))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(accent_read))
                        .child(action.label()),
                )
                .child(
                    div()
                        .text_size(px(t.details_font_size.max(12.)))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(accent_read))
                        .child("→"),
                )
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |host, _, _, cx| {
                    reset_showcase(cx);
                    dismiss_for_cta(host, cx);
                    action.execute(host, cx);
                }));
            copy_col = copy_col.child(div().w_full().flex().items_center().child(cta));
        }

        div()
            .w_full()
            .min_w_0()
            .p(px(12.))
            .rounded(px(radii.surface.max(12.)))
            .border_1()
            .border_color(rgba((t.border << 8) | 0x56))
            .bg(ui_style::surface(t, t.panel))
            .flex()
            .when(wide, |d| d.flex_row().gap(px(16.)))
            .when(!wide, |d| d.flex_col().gap(px(12.)))
            .child(visual_pane)
            .child(copy_col)
    }
}

/// Compact visual summary list for the bottom-left "Update Available" teaser card (`Panel::Offer`).
pub(crate) fn compact_offer_highlights(raw_section: &str, t: &ThemeSnapshot) -> Div {
    let showcase = parse_showcase(raw_section);
    let radii = ui_style::CornerRadii::new(t);
    let dark = ui_style::color_math::dark_surface(t.canvas);
    let accent_read = ui_style::color_math::readable(t.accent, t.panel, 4.2);

    let mut col = div().w_full().min_w_0().flex().flex_col().gap(px(7.));
    if let Some(summary) = showcase.summary {
        col = col.child(
            div()
                .w_full()
                .px(px(10.))
                .py(px(8.))
                .rounded(px(radii.control))
                .bg(rgba((t.accent << 8) | if dark { 0x22 } else { 0x14 }))
                .border_1()
                .border_color(rgba((t.accent << 8) | 0x42))
                .text_size(px(t.details_font_size))
                .font_weight(FontWeight::MEDIUM)
                .line_height(relative(1.45))
                .text_color(rgb(t.text))
                .child(summary),
        );
    }

    for hl in showcase.highlights.into_iter().take(4) {
        let glyph = scene_glyph(hl.visual);
        col = col.child(
            div()
                .w_full()
                .px(px(10.))
                .py(px(8.))
                .rounded(px(radii.row))
                .border_1()
                .border_color(rgba((t.border << 8) | 0x56))
                .bg(ui_style::surface(t, t.panel))
                .flex()
                .items_start()
                .gap(px(9.))
                .child(
                    div()
                        .size(px(24.))
                        .flex_none()
                        .rounded(px(7.))
                        .bg(rgba((t.accent << 8) | if dark { 0x24 } else { 0x16 }))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(ui_style::glyph(glyph, 13., accent_read)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .text_size(px(t.details_font_size))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(t.text))
                                        .child(hl.title),
                                )
                                .when_some(hl.badge, |row, b| {
                                    row.child(
                                        div()
                                            .px(px(6.))
                                            .py(px(0.5))
                                            .rounded_full()
                                            .bg(rgba((t.accent << 8) | 0x1a))
                                            .text_size(px(10.))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(accent_read))
                                            .child(b),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .whitespace_normal()
                                .text_size(px((t.details_font_size - 0.5).max(11.5)))
                                .line_height(relative(1.42))
                                .text_color(rgb(ui_style::blend(t.text, t.muted, 0.74)))
                                .child(hl.description),
                        ),
                ),
        );
    }
    col
}
