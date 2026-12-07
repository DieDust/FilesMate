//! Fluent Window Material Studio: curated presets, Win11 material modes,
//! extended opacity (15%–100%), and custom background wallpaper controls.
use super::appearance::SettingsUi;
use crate::{Browser, semantic, ui_catalog::Glyph, ui_style, window_material};
use fm_contracts::ThemeSnapshot;
use fm_settings::{
    localization::{Language, current},
    runtime_preferences::{
        BackgroundImageFit, MATERIAL_PRESETS, WindowMaterialPreset, WindowMaterialSettings,
        WindowMaterialStyle,
    },
};
use gpui::{prelude::*, *};
use std::{
    cell::{Cell, RefCell},
    path::Path,
    rc::Rc,
};

fn l10n(zh: &'static str, tw: &'static str, en: &'static str, ja: &'static str) -> &'static str {
    match current() {
        Language::ZhCn => zh,
        Language::ZhTw => tw,
        Language::En => en,
        Language::Ja => ja,
    }
}

fn preset_title(id: &str) -> &'static str {
    match id {
        "solid_clean" => l10n("纯净默认", "純淨預設", "Clean Solid", "ピュア標準"),
        "mica_soft" => l10n("轻盈云母", "輕盈雲母", "Soft Mica", "ソフトマイカ"),
        "frosted_glass" => l10n("磨砂玻璃", "磨砂玻璃", "Frosted Glass", "すりガラス"),
        "deep_acrylic" => l10n("深邃亚克力", "深邃壓克力", "Deep Acrylic", "ディープアクリル"),
        "crystal_clear" => l10n("晶透极简", "晶透極簡", "Crystal Clear", "クリスタル透明"),
        _ => l10n("自定义", "自訂", "Custom", "カスタム"),
    }
}

fn style_label(style: WindowMaterialStyle) -> &'static str {
    match style {
        WindowMaterialStyle::Solid => l10n("纯净", "純淨", "Solid", "ソリッド"),
        WindowMaterialStyle::Mica => l10n("云母", "雲母", "Mica", "マイカ"),
        WindowMaterialStyle::Acrylic => l10n("亚克力", "壓克力", "Acrylic", "アクリル"),
        WindowMaterialStyle::FrostedGlass => l10n("磨砂玻璃", "磨砂玻璃", "Frosted", "すりガラス"),
        WindowMaterialStyle::Transparent => l10n("纯透明", "純透明", "Transparent", "透明"),
    }
}

fn style_description(style: WindowMaterialStyle) -> &'static str {
    match style {
        WindowMaterialStyle::Solid => l10n(
            "清晰利落的纯色表面，文字对比度最高，可配合低不透明度或背景图使用。",
            "清晰俐落的純色表面，文字對比度最高，可搭配低不透明度或背景圖使用。",
            "Crisp solid surface with maximum legibility; pairs cleanly with opacity or wallpaper.",
            "くっきりした単色サーフェス。高い視認性を保ち、透明度や背景画像と併用できます。",
        ),
        WindowMaterialStyle::Mica => l10n(
            "Windows 11 原生云母质感，柔和映射桌面色调，兼顾层次与低功耗。",
            "Windows 11 原生雲母質感，柔和映射桌面色調，兼顧層次與低功耗。",
            "Native Windows 11 Mica subtly reflects desktop tones with calm depth.",
            "Windows 11 ネイティブのマイカ質感で、デスクトップの色調を穏やかに映します。",
        ),
        WindowMaterialStyle::Acrylic => l10n(
            "实时桌面高斯模糊背景，搭配半透明层级，呈现立体通透的亚克力景深。",
            "即時桌面高斯模糊背景，搭配半透明層級，呈現立體通透的壓克力景深。",
            "Live translucent blur behind the window for layered Acrylic depth.",
            "ウィンドウ背面のリアルタイムぼかしで、立体的なアクリル奥行きを表現します。",
        ),
        WindowMaterialStyle::FrostedGlass => l10n(
            "融合实时模糊与柔和微光漫反射，打造温润通透的磨砂玻璃质感。",
            "融合即時模糊與柔和微光漫反射，打造溫潤通透的磨砂玻璃質感。",
            "Soft blur blended with a luminous satin sheen for refined frosted glass.",
            "リアルタイムぼかしと柔らかな光沢ベールで、上品なすりガラス質感を演出します。",
        ),
        WindowMaterialStyle::Transparent => l10n(
            "无模糊纯透明窗口，可低至 15% 不透明度，悬浮菜单与卡片仍保持清晰可读。",
            "無模糊純透明視窗，可低至 15% 不透明度，懸浮選單與卡片仍保持清晰可讀。",
            "Clear unblurred transparency down to 15%, while menus and cards remain crisp.",
            "ぼかしなしの純透明ウィンドウ（最小15%）。メニューやカードはくっきり保ちます。",
        ),
    }
}

fn preset_matches(preset: &WindowMaterialPreset, mat: &WindowMaterialSettings, opacity: u8) -> bool {
    mat.style == preset.style && opacity == preset.opacity
}

fn ratio_to_value(bounds: Bounds<Pixels>, x: Pixels, min: i32, max: i32) -> Option<i32> {
    let inset = 8.0_f32;
    let usable = f32::from(bounds.size.width) - inset * 2.0;
    if usable <= 1.0 {
        return None;
    }
    let ratio = ((f32::from(x) - (f32::from(bounds.left()) + inset)) / usable).clamp(0.0, 1.0);
    Some((min as f32 + ratio * (max - min) as f32).round() as i32)
}

fn preset_swatch(style: WindowMaterialStyle, theme: &ThemeSnapshot) -> Div {
    let dark = !ui_style::color_math::light_surface(theme.panel);
    let accent = theme.accent;
    let base = match style {
        WindowMaterialStyle::Solid => theme.panel,
        WindowMaterialStyle::Mica => ui_style::blend(accent, theme.panel, if dark { 0.18 } else { 0.12 }),
        WindowMaterialStyle::Acrylic => ui_style::blend(accent, theme.canvas, if dark { 0.28 } else { 0.22 }),
        WindowMaterialStyle::FrostedGlass => ui_style::blend(0xffffff, theme.panel, if dark { 0.16 } else { 0.55 }),
        WindowMaterialStyle::Transparent => ui_style::blend(theme.muted, theme.canvas, 0.28),
    };
    let card_bar = ui_style::blend(theme.text, base, if dark { 0.16 } else { 0.08 });
    let mut box_div = div()
        .relative()
        .w_full()
        .h(px(30.))
        .rounded(px(6.))
        .overflow_hidden()
        .border_1()
        .border_color(rgb(ui_style::blend(theme.border, base, 0.5)))
        .bg(rgb(base));

    match style {
        WindowMaterialStyle::Transparent => {
            // Subtle checkerboard hint signaling clear transparency
            let sq = rgb(ui_style::blend(theme.text, base, if dark { 0.12 } else { 0.10 }));
            box_div = box_div
                .child(div().absolute().top_0().left_0().w(px(14.)).h(px(15.)).bg(sq))
                .child(div().absolute().top(px(15.)).left(px(14.)).w(px(14.)).h(px(15.)).bg(sq))
                .child(div().absolute().top_0().left(px(28.)).w(px(14.)).h(px(15.)).bg(sq))
                .child(div().absolute().top(px(15.)).left(px(42.)).w(px(14.)).h(px(15.)).bg(sq));
        }
        WindowMaterialStyle::FrostedGlass => {
            let mut top_c: Hsla = rgb(0xffffff).into();
            top_c.a = if dark { 0.24 } else { 0.72 };
            let mut bot_c: Hsla = rgb(accent).into();
            bot_c.a = if dark { 0.22 } else { 0.16 };
            box_div = box_div.child(div().absolute().inset_0().bg(linear_gradient(
                145.,
                linear_color_stop(top_c, 0.),
                linear_color_stop(bot_c, 1.),
            )));
        }
        WindowMaterialStyle::Acrylic => {
            let mut top_c: Hsla = rgb(accent).into();
            top_c.a = 0.28;
            let mut bot_c: Hsla = rgb(theme.canvas).into();
            bot_c.a = 0.35;
            box_div = box_div.child(div().absolute().inset_0().bg(linear_gradient(
                135.,
                linear_color_stop(top_c, 0.),
                linear_color_stop(bot_c, 1.),
            )));
        }
        WindowMaterialStyle::Mica => {
            let mut top_c: Hsla = rgb(accent).into();
            top_c.a = 0.16;
            let mut bot_c: Hsla = rgb(theme.panel).into();
            bot_c.a = 0.05;
            box_div = box_div.child(div().absolute().inset_0().bg(linear_gradient(
                120.,
                linear_color_stop(top_c, 0.),
                linear_color_stop(bot_c, 1.),
            )));
        }
        WindowMaterialStyle::Solid => {}
    }

    // Miniature window chrome & sidebar preview
    box_div.child(
        div()
            .absolute()
            .inset(px(4.))
            .rounded(px(4.))
            .bg(rgba((theme.raised << 8) | if style == WindowMaterialStyle::Solid { 0xee } else { 0xb8 }))
            .border_1()
            .border_color(rgba((theme.border << 8) | 0x80))
            .flex()
            .overflow_hidden()
            .child(div().w(px(12.)).h_full().bg(rgb(card_bar)))
            .child(
                div()
                    .flex_1()
                    .p(px(3.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(div().w(px(22.)).h(px(3.)).rounded_full().bg(rgb(accent)))
                    .child(div().w(px(32.)).h(px(2.5)).rounded_full().bg(rgb(card_bar))),
            ),
    )
}

impl Browser {
    pub(crate) fn render_window_material_studio(
        &self,
        width: f32,
        state: Entity<SettingsUi>,
        frame: &semantic::Frame,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let d = self.settings_design(cx);
        let prefs = self.preferences.read(cx).prefs.clone();
        let mat = prefs.window_material();
        let opacity = prefs.background_opacity;
        let radii = ui_style::CornerRadii::new(&t);
        let gap = d.card_gap;

        // 1. Curated One-Click Presets
        let preset_tile_w = if width >= 540. {
            ((width - gap * 2.) / 5.).clamp(92., 138.)
        } else if width >= 340. {
            ((width - gap) / 3.).clamp(96., 156.)
        } else {
            ((width - gap * 0.5) / 2.).clamp(96., 180.)
        };
        let mut preset_row = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap(px(gap * 0.5));
        for (preset_idx, preset) in MATERIAL_PRESETS.into_iter().enumerate() {
            let active = preset_matches(&preset, &mat, opacity);
            let tile_bg = if active {
                ui_style::surface(&t, t.selected)
            } else {
                ui_style::surface(&t, t.raised)
            };
            let tile_border = if active {
                rgb(t.accent)
            } else {
                rgb(ui_style::blend(t.border, t.panel, 0.62))
            };
            let hover_bg = ui_style::command_hover_surface(&t, active);
            preset_row = preset_row.child(
                div()
                    .id(("material-preset", preset_idx))
                    .w(px(preset_tile_w))
                    .flex_none()
                    .p(px(6.))
                    .rounded(px(radii.control))
                    .border_1()
                    .border_color(tile_border)
                    .bg(tile_bg)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(preset_swatch(preset.style, &t))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(4.))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px((d.description + 0.3).min(d.field)))
                                    .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                                    .text_color(rgb(if active { t.accent } else { t.text }))
                                    .child(preset_title(preset.id)),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .font_family("Consolas")
                                    .text_size(px(10.5))
                                    .text_color(rgb(t.muted))
                                    .child(format!("{}%", preset.opacity)),
                            ),
                    )
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.preferences.update(cx, |pref_state, cx| {
                            pref_state.change(
                                |p| {
                                    p.background_opacity = preset.opacity;
                                    let mut next_mat = p.window_material();
                                    next_mat.style = preset.style;
                                    if next_mat.has_background_image() {
                                        next_mat.image_opacity = preset.image_opacity;
                                        next_mat.image_brightness = preset.image_brightness;
                                        next_mat.image_blur = preset.image_blur;
                                    }
                                    p.set_window_material(next_mat);
                                },
                                cx,
                            );
                        });
                        cx.stop_propagation();
                    })),
            );
        }

        // 2. Window Material Mode Selector Pills
        let mut style_pills = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap(px(6.));
        for (idx, style) in WindowMaterialStyle::ALL.into_iter().enumerate() {
            let active = mat.style == style;
            let pill_bg = if active {
                ui_style::surface(&t, t.selected)
            } else {
                ui_style::surface(&t, t.raised)
            };
            let pill_border = if active {
                rgb(t.accent)
            } else {
                rgb(ui_style::blend(t.border, t.panel, 0.58))
            };
            let hover_bg = ui_style::command_hover_surface(&t, active);
            style_pills = style_pills.child(
                div()
                    .id(("material-style-pill", idx))
                    .h(px(d.control_height.min(32.)))
                    .px(px(12.))
                    .rounded(px(radii.control))
                    .border_1()
                    .border_color(pill_border)
                    .bg(pill_bg)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(d.field))
                    .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                    .text_color(rgb(if active { t.accent } else { t.text }))
                    .child(style_label(style))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.preferences.update(cx, |pref_state, cx| {
                            pref_state.change(
                                |p| {
                                    let mut next_mat = p.window_material();
                                    next_mat.style = style;
                                    p.set_window_material(next_mat);
                                    // Give immediate visual feedback when switching from 100% Solid to a translucent material
                                    if style != WindowMaterialStyle::Solid && p.background_opacity == 100 {
                                        p.background_opacity = match style {
                                            WindowMaterialStyle::Mica => 86,
                                            WindowMaterialStyle::FrostedGlass => 74,
                                            WindowMaterialStyle::Acrylic => 66,
                                            WindowMaterialStyle::Transparent => 45,
                                            WindowMaterialStyle::Solid => 100,
                                        };
                                    }
                                },
                                cx,
                            );
                        });
                        cx.stop_propagation();
                    })),
            );
        }

        // 3. Extended Window Opacity Slider (15%–100%)
        let opacity_width = width.min(540.);
        let opacity_row = div()
            .w(px(opacity_width))
            .max_w_full()
            .min_w_0()
            .child(self.settings_opacity(state.clone(), frame, opacity_width, window, cx));

        // 4. Custom Background Image Section
        let wallpaper_thumb = window_material::wallpaper_image(&mat, cx);
        let has_img = mat.has_background_image();
        let img_path = mat.background_image.clone().unwrap_or_default();
        let img_name = if has_img {
            Path::new(&img_path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| img_path.clone())
        } else {
            l10n(
                "未设置自定义背景图",
                "未設定自訂背景圖",
                "No custom background image",
                "カスタム背景画像は未設定です",
            )
            .to_owned()
        };
        let img_error = if has_img {
            window_material::wallpaper_error_for(&img_path)
        } else {
            None
        };
        let img_hint = img_error.clone().unwrap_or_else(|| {
            if has_img {
                img_path.clone()
            } else {
                l10n(
                    "支持 PNG / JPG / WebP / BMP，可自由调节透明度、明暗与磨砂模糊",
                    "支援 PNG / JPG / WebP / BMP，可自由調整透明度、明暗與磨砂模糊",
                    "Supports PNG / JPG / WebP / BMP with opacity, brightness & frosted blur",
                    "PNG / JPG / WebP / BMP に対応。透明度・明暗・ぼかしを自由に調整できます",
                )
                .to_owned()
            }
        });

        let preview_box = div()
            .w(px(78.))
            .h(px(48.))
            .flex_none()
            .rounded(px(radii.row))
            .overflow_hidden()
            .border_1()
            .border_color(rgb(ui_style::blend(t.border, t.panel, 0.55)))
            .bg(rgb(t.canvas))
            .flex()
            .items_center()
            .justify_center()
            .when_some(wallpaper_thumb, |d, img_handle| {
                d.child(img(img_handle).size_full().object_fit(ObjectFit::Cover))
            })
            .when(!has_img, |d| d.child(ui_style::glyph(Glyph::Theme, 18., t.muted)));

        let pick_btn_bg = ui_style::surface(&t, t.accent);
        let pick_btn_hover = ui_style::surface(&t, ui_style::blend(t.on_accent, t.accent, 0.12));
        let pick_btn = div()
            .id("material-pick-wallpaper")
            .h(px(d.control_height.min(30.)))
            .px(px(12.))
            .flex_none()
            .rounded(px(radii.control))
            .bg(pick_btn_bg)
            .text_color(rgb(t.on_accent))
            .text_size(px(d.field))
            .font_weight(FontWeight::MEDIUM)
            .cursor_pointer()
            .hover(move |s| s.bg(pick_btn_hover))
            .flex()
            .items_center()
            .justify_center()
            .child(l10n("选择图片…", "選擇圖片…", "Choose image…", "画像を選択…"))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|s, _, _, cx| {
                let prompt = l10n(
                    "选择窗口背景图片 (PNG / JPG / WebP / BMP)",
                    "選擇視窗背景圖片 (PNG / JPG / WebP / BMP)",
                    "Choose window background image",
                    "ウィンドウの背景画像を選択",
                );
                let receiver = crate::file_dialog::prompt_for_paths(
                    PathPromptOptions {
                        files: true,
                        directories: false,
                        multiple: false,
                        prompt: Some(prompt.into()),
                    },
                    cx,
                );
                cx.spawn(async move |browser, cx| {
                    if let Ok(Ok(Some(paths))) = receiver.await
                        && let Some(chosen) = paths.first()
                    {
                        let ext = chosen
                            .extension()
                            .and_then(|e| e.to_str())
                            .unwrap_or_default()
                            .to_ascii_lowercase();
                        let valid_ext = matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "bmp");
                        let chosen_str = chosen.to_string_lossy().into_owned();
                        let _ = browser.update(cx, |host, cx| {
                            host.preferences.update(cx, |pref_state, cx| {
                                if !valid_ext {
                                    pref_state.notice = l10n(
                                        "请选择 PNG、JPG、WebP 或 BMP 格式的图片文件。",
                                        "請選擇 PNG、JPG、WebP 或 BMP 格式的圖片檔案。",
                                        "Please select a PNG, JPG, WebP, or BMP image.",
                                        "PNG・JPG・WebP・BMP 形式の画像ファイルを選択してください。",
                                    )
                                    .to_owned();
                                    cx.notify();
                                    return;
                                }
                                pref_state.change(
                                    |p| {
                                        let mut next_mat = p.window_material();
                                        next_mat.background_image = Some(chosen_str);
                                        if next_mat.image_opacity == 0 {
                                            next_mat.image_opacity = 42;
                                        }
                                        p.set_window_material(next_mat);
                                    },
                                    cx,
                                );
                            });
                        });
                    }
                })
                .detach();
                cx.stop_propagation();
            }));

        let clear_hover = ui_style::command_hover_surface(&t, false);
        let clear_btn = has_img.then(|| {
            div()
                .id("material-clear-wallpaper")
                .h(px(d.control_height.min(30.)))
                .px(px(10.))
                .flex_none()
                .rounded(px(radii.control))
                .border_1()
                .border_color(rgb(ui_style::blend(t.border, t.panel, 0.58)))
                .bg(ui_style::surface(&t, t.raised))
                .text_color(rgb(t.text))
                .text_size(px(d.field))
                .cursor_pointer()
                .hover(move |s| s.bg(clear_hover))
                .flex()
                .items_center()
                .justify_center()
                .child(l10n("清除", "清除", "Clear", "クリア"))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|s, _, _, cx| {
                    s.preferences.update(cx, |pref_state, cx| {
                        pref_state.change(
                            |p| {
                                let mut next_mat = p.window_material();
                                next_mat.background_image = None;
                                p.set_window_material(next_mat);
                            },
                            cx,
                        );
                    });
                    cx.stop_propagation();
                }))
        });

        let wallpaper_header = div()
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(preview_box)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .overflow_hidden()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(t.text))
                            .child(crate::ui_elided_label::label(
                                img_name,
                                d.field,
                                crate::ui_elided_label::Elide::Middle,
                            )),
                    )
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .overflow_hidden()
                            .text_color(rgb(if img_error.is_some() { t.danger } else { t.muted }))
                            .child(crate::ui_elided_label::label(
                                img_hint,
                                d.description,
                                crate::ui_elided_label::Elide::Tail,
                            )),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(pick_btn)
                    .children(clear_btn),
            );

        let wallpaper_controls = has_img.then(|| {
            let img_opacity_row = self.material_slider_row(
                &state,
                "mat-img-opacity",
                l10n("图片不透明度", "圖片不透明度", "Image opacity", "画像の不透明度"),
                mat.image_opacity as i32,
                0,
                100,
                false,
                |v| format!("{v}%"),
                |p, v| {
                    let mut m = p.window_material();
                    m.image_opacity = v.clamp(0, 100) as u8;
                    p.set_window_material(m);
                },
                cx,
            );
            let img_brightness_row = self.material_slider_row(
                &state,
                "mat-img-brightness",
                l10n("明暗调节", "明暗調整", "Brightness", "明暗調整"),
                mat.image_brightness as i32,
                -50,
                50,
                true,
                |v| {
                    if v > 0 {
                        format!("+{v}%")
                    } else {
                        format!("{v}%")
                    }
                },
                |p, v| {
                    let mut m = p.window_material();
                    m.image_brightness = v.clamp(-50, 50) as i8;
                    p.set_window_material(m);
                },
                cx,
            );
            let img_blur_row = self.material_slider_row(
                &state,
                "mat-img-blur",
                l10n("磨砂模糊", "磨砂模糊", "Frosted blur", "すりガラスぼかし"),
                mat.image_blur as i32,
                0,
                100,
                false,
                |v| format!("{v}%"),
                |p, v| {
                    let mut m = p.window_material();
                    m.image_blur = v.clamp(0, 100) as u8;
                    p.set_window_material(m);
                },
                cx,
            );

            let fit_options = [
                (
                    BackgroundImageFit::Cover,
                    l10n("铺满裁切", "鋪滿裁切", "Cover", "全面表示"),
                ),
                (
                    BackgroundImageFit::Contain,
                    l10n("完整适应", "完整適應", "Contain", "全体表示"),
                ),
            ];
            let mut fit_pills = div().flex().items_center().gap(px(6.));
            for (idx, (fit_kind, label)) in fit_options.into_iter().enumerate() {
                let active = mat.image_fit == fit_kind;
                let bg = if active {
                    ui_style::surface(&t, t.selected)
                } else {
                    ui_style::surface(&t, t.raised)
                };
                let hover_bg = ui_style::command_hover_surface(&t, active);
                fit_pills = fit_pills.child(
                    div()
                        .id(("material-fit-pill", idx))
                        .h(px(26.))
                        .px(px(10.))
                        .rounded(px(radii.row))
                        .border_1()
                        .border_color(rgb(if active {
                            t.accent
                        } else {
                            ui_style::blend(t.border, t.panel, 0.58)
                        }))
                        .bg(bg)
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .flex()
                        .items_center()
                        .text_size(px(d.description))
                        .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                        .text_color(rgb(if active { t.accent } else { t.text }))
                        .child(label)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.preferences.update(cx, |pref_state, cx| {
                                pref_state.change(
                                    |p| {
                                        let mut m = p.window_material();
                                        m.image_fit = fit_kind;
                                        p.set_window_material(m);
                                    },
                                    cx,
                                );
                            });
                            cx.stop_propagation();
                        })),
                );
            }

            let fit_row = div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.))
                .child(
                    div()
                        .text_size(px(d.description))
                        .text_color(rgb(t.muted))
                        .child(l10n("填充方式", "填充方式", "Image fit", "表示方法")),
                )
                .child(fit_pills);

            div()
                .w_full()
                .min_w_0()
                .pt(px(8.))
                .mt(px(4.))
                .border_t_1()
                .border_color(rgb(ui_style::blend(t.border, t.panel, 0.45)))
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(img_opacity_row)
                .child(img_brightness_row)
                .child(img_blur_row)
                .child(fit_row)
        });

        let wallpaper_box = div()
            .w_full()
            .min_w_0()
            .p(px(10.))
            .rounded(px(radii.control))
            .border_1()
            .border_color(rgb(ui_style::blend(t.border, t.panel, 0.52)))
            .bg(ui_style::surface(&t, ui_style::blend(t.canvas, t.panel, 0.45)))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(wallpaper_header)
            .children(wallpaper_controls);

        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(gap))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(gap * 0.45))
                    .child(self.settings_subtitle(
                        l10n("一键风格预设", "一鍵風格預設", "Style presets", "スタイルプリセット"),
                        cx,
                    ))
                    .child(preset_row),
            )
            .child(self.settings_divider(cx))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(gap * 0.45))
                    .child(self.settings_subtitle(
                        l10n("窗口材质质感", "視窗材質質感", "Surface material", "ウィンドウ質感"),
                        cx,
                    ))
                    .child(style_pills)
                    .child(self.settings_note(style_description(mat.style), cx)),
            )
            .child(self.settings_divider(cx))
            .child(opacity_row)
            .child(self.settings_divider(cx))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(gap * 0.45))
                    .child(self.settings_subtitle(
                        l10n("自定义背景图", "自訂背景圖", "Custom background image", "カスタム背景画像"),
                        cx,
                    ))
                    .child(wallpaper_box),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn material_slider_row(
        &self,
        state: &Entity<SettingsUi>,
        id: &'static str,
        label: &'static str,
        value: i32,
        min: i32,
        max: i32,
        bipolar: bool,
        format_val: impl Fn(i32) -> String,
        apply: impl Fn(&mut fm_settings::Preferences, i32) + 'static,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = self.theme.read(cx).clone();
        let d = self.settings_design(cx);
        let (bounds_rc, dragging_rc) = state.update(cx, |ui, _| {
            let entry = ui
                .material_sliders
                .entry(id)
                .or_insert_with(|| (Rc::new(RefCell::new(None)), Rc::new(Cell::new(false))));
            (entry.0.clone(), entry.1.clone())
        });
        let shown_val = value.clamp(min, max);
        let ratio = ((shown_val - min) as f32 / (max - min).max(1) as f32).clamp(0.0, 1.0);
        let apply_rc = Rc::new(apply);
        let bounds_paint = bounds_rc.clone();
        let bounds_down = bounds_rc.clone();
        let bounds_move = bounds_rc.clone();
        let bounds_up = bounds_rc.clone();
        let drag_paint = dragging_rc.clone();
        let drag_down = dragging_rc.clone();
        let drag_move = dragging_rc.clone();
        let drag_up = dragging_rc.clone();
        let apply_down = apply_rc.clone();
        let apply_paint = apply_rc.clone();
        let apply_move = apply_rc.clone();
        let apply_up = apply_rc.clone();
        let prefs_entity = self.preferences.clone();
        let track_theme = t.clone();

        let track = div()
            .id(id)
            .flex_1()
            .min_w(px(100.))
            .h(px(24.))
            .cursor_pointer()
            .child(
                canvas(
                    move |bounds, _, _| *bounds_paint.borrow_mut() = Some(bounds),
                    move |bounds, _, w, _| {
                        if drag_paint.get() {
                            let cap_drag = drag_paint.clone();
                            let cap_bounds = bounds_rc.clone();
                            let cap_prefs = prefs_entity.clone();
                            let cap_apply = apply_paint.clone();
                            w.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                                if phase != DispatchPhase::Capture || !cap_drag.get() {
                                    return;
                                }
                                if e.pressed_button == Some(MouseButton::Left) {
                                    if let Some(next) = (*cap_bounds.borrow())
                                        .and_then(|b| ratio_to_value(b, e.position.x, min, max))
                                    {
                                        let apply = cap_apply.clone();
                                        cap_prefs.update(cx, |pref_state, cx| {
                                            pref_state.change(|p| apply(p, next), cx);
                                        });
                                    }
                                } else {
                                    cap_drag.set(false);
                                }
                                cx.stop_propagation();
                            });
                            let up_drag = drag_paint.clone();
                            let up_bounds = bounds_rc.clone();
                            let up_prefs = prefs_entity.clone();
                            let up_apply = apply_paint.clone();
                            w.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                                if phase != DispatchPhase::Capture
                                    || e.button != MouseButton::Left
                                    || !up_drag.replace(false)
                                {
                                    return;
                                }
                                if let Some(next) = (*up_bounds.borrow())
                                    .and_then(|b| ratio_to_value(b, e.position.x, min, max))
                                {
                                    let apply = up_apply.clone();
                                    up_prefs.update(cx, |pref_state, cx| {
                                        pref_state.change(|p| apply(p, next), cx);
                                    });
                                }
                                cx.stop_propagation();
                            });
                        }
                        let inset = px(8.);
                        let track_w = (bounds.size.width - inset * 2.).max(px(1.));
                        let rail_h = px(4.);
                        let rail_y = bounds.top() + (bounds.size.height - rail_h) / 2.;
                        let rail = Bounds::new(point(bounds.left() + inset, rail_y), size(track_w, rail_h));
                        w.paint_quad(
                            fill(rail, rgb(ui_style::blend(track_theme.border, track_theme.panel, 0.72)))
                                .corner_radii(rail_h / 2.),
                        );
                        if bipolar {
                            let mid_x = rail.left() + track_w * 0.5;
                            let thumb_x = rail.left() + track_w * ratio;
                            let left = mid_x.min(thumb_x);
                            let span = (thumb_x - mid_x).abs();
                            if span > px(0.5) {
                                w.paint_quad(
                                    fill(Bounds::new(point(left, rail_y), size(span, rail_h)), rgb(track_theme.accent))
                                        .corner_radii(rail_h / 2.),
                                );
                            }
                            // Center zero tick
                            w.paint_quad(
                                fill(
                                    Bounds::new(point(mid_x - px(0.75), rail_y - px(3.)), size(px(1.5), px(10.))),
                                    rgb(track_theme.muted),
                                )
                                .corner_radii(px(0.75)),
                            );
                        } else {
                            let filled = track_w * ratio;
                            if filled > px(0.5) {
                                w.paint_quad(
                                    fill(Bounds::new(rail.origin, size(filled, rail_h)), rgb(track_theme.accent))
                                        .corner_radii(rail_h / 2.),
                                );
                            }
                        }
                        let thumb_d = px(13.);
                        let cx_pos = rail.left() + track_w * ratio;
                        let thumb_bounds = Bounds::new(
                            point(cx_pos - thumb_d / 2., bounds.top() + (bounds.size.height - thumb_d) / 2.),
                            size(thumb_d, thumb_d),
                        );
                        w.paint_quad(fill(thumb_bounds, rgb(track_theme.raised)).corner_radii(thumb_d / 2.));
                        w.paint_quad(
                            outline(
                                thumb_bounds,
                                rgb(ui_style::blend(track_theme.border, track_theme.accent, 0.5)),
                                BorderStyle::default(),
                            )
                            .border_widths(px(1.5))
                            .corner_radii(thumb_d / 2.),
                        );
                        let dot_d = px(6.);
                        w.paint_quad(
                            fill(
                                Bounds::new(
                                    point(cx_pos - dot_d / 2., bounds.top() + (bounds.size.height - dot_d) / 2.),
                                    size(dot_d, dot_d),
                                ),
                                rgb(track_theme.accent),
                            )
                            .corner_radii(dot_d / 2.),
                        );
                    },
                )
                .size_full(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                    drag_down.set(true);
                    if let Some(next) = (*bounds_down.borrow())
                        .and_then(|b| ratio_to_value(b, e.position.x, min, max))
                    {
                        let apply = apply_down.clone();
                        s.preferences.update(cx, |pref_state, cx| {
                            pref_state.change(|p| apply(p, next), cx);
                        });
                    }
                    cx.stop_propagation();
                }),
            )
            .on_mouse_move(cx.listener(move |s, e: &MouseMoveEvent, _, cx| {
                if drag_move.get() && e.pressed_button == Some(MouseButton::Left) {
                    if let Some(next) = (*bounds_move.borrow())
                        .and_then(|b| ratio_to_value(b, e.position.x, min, max))
                    {
                        let apply = apply_move.clone();
                        s.preferences.update(cx, |pref_state, cx| {
                            pref_state.change(|p| apply(p, next), cx);
                        });
                    }
                    cx.stop_propagation();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |s, e: &MouseUpEvent, _, cx| {
                    if drag_up.replace(false) {
                        if let Some(next) = (*bounds_up.borrow())
                            .and_then(|b| ratio_to_value(b, e.position.x, min, max))
                        {
                            let apply = apply_up.clone();
                            s.preferences.update(cx, |pref_state, cx| {
                                pref_state.change(|p| apply(p, next), cx);
                            });
                        }
                        cx.stop_propagation();
                    }
                }),
            );

        div()
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(
                div()
                    .w(px(88.))
                    .flex_none()
                    .text_size(px(d.description))
                    .text_color(rgb(t.muted))
                    .child(label),
            )
            .child(track)
            .child(
                div()
                    .w(px(44.))
                    .flex_none()
                    .text_right()
                    .font_family("Consolas")
                    .text_size(px(d.description))
                    .text_color(rgb(t.text))
                    .child(format_val(shown_val)),
            )
    }
}
