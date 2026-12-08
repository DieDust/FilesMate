use std::{cell::Cell, path::PathBuf, rc::Rc, sync::Arc};

use fm_settings::runtime_preferences::BackgroundImageCrop;
use gpui::{prelude::*, *};

use super::{appearance::SettingsUi, material_studio::l10n};
use crate::{Browser, ui_style, window_material};

const MIN_ZOOM: f32 = 1.0;
const MAX_ZOOM: f32 = 4.0;
const ZOOM_STEP: f32 = 0.15;

struct Preview {
    image: Arc<RenderImage>,
    width: u32,
    height: u32,
}

impl Preview {
    fn from_pixels(pixels: fm_application::PreviewPixels) -> Self {
        Self {
            width: pixels.width,
            height: pixels.height,
            image: crate::preview_window::render_image(pixels),
        }
    }

    fn aspect(&self) -> f32 {
        self.width as f32 / self.height as f32
    }

    fn rotate(&mut self, turns: u8, cx: &mut App) {
        if turns == 0 {
            return;
        }
        let pixel_image = image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(
            self.width,
            self.height,
            self.image.as_bytes(0).expect("single preview frame"),
        )
        .expect("verified preview dimensions");
        // Pixels are already in BGRA order. Rotation just moves whole pixels.
        let rotated = match turns {
            1 => image::imageops::rotate90(&pixel_image),
            2 => image::imageops::rotate180(&pixel_image),
            3 => image::imageops::rotate270(&pixel_image),
            _ => return,
        };
        let (width, height) = rotated.dimensions();
        let next = Self::from_pixels(fm_application::PreviewPixels {
            width,
            height,
            bgra: rotated.into_raw(),
        });
        let old = std::mem::replace(self, next);
        cx.defer(move |cx| cx.drop_image(old.image, None));
    }
}

#[derive(Clone, Copy)]
struct Crop {
    center: [f32; 2],
    aspect: Option<f32>,
    zoom: f32,
    turns: u8,
}

impl Crop {
    fn new() -> Self {
        Self {
            center: [0.5, 0.5],
            aspect: None,
            zoom: MIN_ZOOM,
            turns: 0,
        }
    }

    fn output_aspect(self, source_aspect: f32) -> f32 {
        self.aspect.unwrap_or(source_aspect)
    }

    fn extent(self, source_aspect: f32) -> [f32; 2] {
        let ratio = self.output_aspect(source_aspect) / source_aspect;
        [
            ratio.min(1.0) / self.zoom,
            ratio.recip().min(1.0) / self.zoom,
        ]
    }

    fn constrain(&mut self, source_aspect: f32) {
        let [width, height] = self.extent(source_aspect);
        self.center[0] = self.center[0].clamp(width / 2.0, 1.0 - width / 2.0);
        self.center[1] = self.center[1].clamp(height / 2.0, 1.0 - height / 2.0);
    }

    fn region(mut self, source_aspect: f32) -> [f32; 4] {
        self.constrain(source_aspect);
        let [width, height] = self.extent(source_aspect);
        [
            self.center[0] - width / 2.0,
            self.center[1] - height / 2.0,
            width,
            height,
        ]
    }

    fn from_saved(saved: BackgroundImageCrop, source_aspect: f32) -> Self {
        let scale = f32::from(BackgroundImageCrop::SCALE);
        let [x, y, w, h] = saved.region.map(|n| f32::from(n) / scale);
        let aspect = source_aspect * w / h;
        Self {
            center: [x + w / 2.0, y + h / 2.0],
            aspect: ((aspect / source_aspect - 1.0).abs() > 0.001).then_some(aspect),
            zoom: (1.0 / w.max(h)).max(MIN_ZOOM),
            turns: saved.quarter_turns,
        }
    }

    fn stored(self, source_aspect: f32) -> Option<BackgroundImageCrop> {
        let [x, y, w, h] = self.region(source_aspect);
        let max = BackgroundImageCrop::SCALE;
        let quantize = |v: f32| (v.clamp(0.0, 1.0) * f32::from(max)).round() as u16;
        let x_start = quantize(x).min(max - 1);
        let y_start = quantize(y).min(max - 1);
        let region = [
            x_start,
            y_start,
            quantize(x + w).max(x_start + 1) - x_start,
            quantize(y + h).max(y_start + 1) - y_start,
        ];
        (self.turns != 0 || region != [0, 0, max, max]).then_some(BackgroundImageCrop {
            quarter_turns: self.turns,
            region,
        })
    }
}

pub(crate) struct WallpaperEditor {
    path: PathBuf,
    preview: Option<Preview>,
    crop: Crop,
    window_aspect: f32,
    error: Option<String>,
    focus: FocusHandle,
    focus_pending: bool,
    frame: Rc<Cell<Bounds<Pixels>>>,
    drag: Option<Point<Pixels>>,
    _load: Task<()>,
}

impl WallpaperEditor {
    pub(super) fn release(self, cx: &mut App) {
        if let Some(preview) = self.preview {
            cx.defer(move |cx| cx.drop_image(preview.image, None));
        }
    }

    fn change(&mut self, action: Edit, cx: &mut App) {
        let Some(preview) = &mut self.preview else {
            return;
        };
        match action {
            Edit::Aspect(aspect) => self.crop.aspect = aspect,
            Edit::Zoom(delta) => {
                self.crop.zoom = (self.crop.zoom + delta).clamp(MIN_ZOOM, MAX_ZOOM);
            }
            Edit::Rotate => {
                preview.rotate(1, cx);
                self.crop.turns = (self.crop.turns + 1) % 4;
                let [x, y] = self.crop.center;
                self.crop.center = [1.0 - y, x];
            }
            Edit::Reset => {
                preview.rotate((4 - self.crop.turns) % 4, cx);
                self.crop = Crop::new();
            }
            Edit::Pan(dx, dy) => {
                self.crop.center[0] += dx;
                self.crop.center[1] += dy;
            }
        }
        self.crop.constrain(preview.aspect());
    }
}

#[derive(Clone, Copy)]
enum Edit {
    Aspect(Option<f32>),
    Zoom(f32),
    Rotate,
    Reset,
    Pan(f32, f32),
}

impl Browser {
    pub(crate) fn begin_wallpaper_edit(
        &mut self,
        page: Entity<SettingsUi>,
        path: PathBuf,
        saved: Option<BackgroundImageCrop>,
        viewport: Size<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let extension = path
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if !matches!(extension.as_str(), "png" | "jpg" | "jpeg" | "webp" | "bmp") {
            self.preferences.update(cx, |state, cx| {
                state.notice = l10n(
                    "请选择 PNG、JPG、WebP 或 BMP 格式的图片文件。",
                    "請選擇 PNG、JPG、WebP 或 BMP 格式的圖片檔案。",
                    "Select a PNG, JPG, WebP, or BMP image.",
                    "PNG・JPG・WebP・BMP 形式の画像ファイルを選択してください。",
                )
                .into();
                cx.notify();
            });
            return;
        }
        let window_aspect =
            (f32::from(viewport.width) / f32::from(viewport.height).max(1.0)).max(0.1);
        page.update(cx, |ui, cx| {
            if let Some(editor) = ui.wallpaper_editor.take() {
                editor.release(cx);
            }
            ui.dismiss_picker(false);
            let source = path.clone();
            let decode = cx
                .background_executor()
                .spawn(async move { window_material::decode_wallpaper_editor(&source) });
            let load = cx.spawn(async move |page, cx| {
                let pixels = decode.await;
                let _ = page.update(cx, |ui, cx| {
                    let Some(editor) = &mut ui.wallpaper_editor else {
                        return;
                    };
                    match pixels {
                        Ok(pixels) => {
                            let mut preview = Preview::from_pixels(pixels);
                            if let Some(saved) = saved {
                                preview.rotate(saved.quarter_turns, cx);
                                editor.crop = Crop::from_saved(saved, preview.aspect());
                            }
                            editor.preview = Some(preview);
                        }
                        Err(error) => editor.error = Some(error),
                    }
                    cx.notify();
                });
            });
            ui.wallpaper_editor = Some(WallpaperEditor {
                path,
                preview: None,
                crop: Crop::new(),
                window_aspect,
                error: None,
                focus: cx.focus_handle(),
                focus_pending: true,
                frame: Rc::new(Cell::new(Bounds::default())),
                drag: None,
                _load: load,
            });
            cx.notify();
        });
    }

    pub(crate) fn finish_wallpaper_edit(
        &mut self,
        page: &Entity<SettingsUi>,
        apply: bool,
        cx: &mut Context<Self>,
    ) {
        let selection = page.update(cx, |ui, cx| {
            let editor = ui.wallpaper_editor.as_ref()?;
            let result = if apply {
                let preview = editor.preview.as_ref()?;
                Some((
                    editor.path.to_string_lossy().into_owned(),
                    editor.crop.stored(preview.aspect()),
                ))
            } else {
                None
            };
            if let Some(editor) = ui.wallpaper_editor.take() {
                editor.release(cx);
            }
            cx.notify();
            result
        });
        if let Some((path, crop)) = selection {
            self.preferences.update(cx, |state, cx| {
                state.change(
                    |prefs| {
                        let mut material = prefs.window_material();
                        material.background_image = Some(path);
                        material.image_crop = crop;
                        if material.image_opacity == 0 {
                            material.image_opacity = 42;
                        }
                        prefs.set_window_material(material);
                    },
                    cx,
                );
            });
        }
    }

    pub(crate) fn render_wallpaper_editor(
        &self,
        page: Entity<SettingsUi>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = self.theme.read(cx).clone();
        let Some(editor) = page.read(cx).wallpaper_editor.as_ref() else {
            return div().into_any_element();
        };
        let focus = editor.focus.clone();
        let key_focus = focus.clone();
        let key_page = page.clone();
        let focus_pending = editor.focus_pending;
        let name = editor
            .path
            .file_name()
            .unwrap_or(editor.path.as_os_str())
            .to_string_lossy()
            .into_owned();
        let drawing = editor.preview.as_ref().map(|preview| {
            (
                preview.image.clone(),
                preview.aspect(),
                editor.crop,
                editor.frame.clone(),
            )
        });
        let error = editor.error.clone();
        let crop = editor.crop;
        let window_aspect = editor.window_aspect;
        let ready = drawing.is_some();
        if focus_pending {
            page.update(cx, |ui, _| {
                if let Some(editor) = &mut ui.wallpaper_editor {
                    editor.focus_pending = false;
                }
            });
            let focus = focus.clone();
            window.defer(cx, move |window, _| focus.focus(window));
        }

        let cancel = page.clone();
        let apply = page.clone();
        let board = if let Some((image, source_aspect, crop, frame)) = drawing {
            self.wallpaper_canvas(&page, &theme, image, source_aspect, crop, frame, cx)
        } else {
            let label = error.unwrap_or_else(|| {
                l10n(
                    "正在加载图片…",
                    "正在載入圖片…",
                    "Loading image…",
                    "画像を読み込み中…",
                )
                .into()
            });
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(10.))
                .bg(rgb(theme.canvas))
                .text_color(rgb(theme.muted))
                .px(px(14.))
                .child(label)
                .into_any_element()
        };
        let control = |id, label, enabled, edit, cx: &mut Context<Self>| {
            let page = page.clone();
            self.settings_button(
                id,
                label,
                enabled,
                move |_, cx| update_crop(&page, edit, cx),
                cx,
            )
        };
        let choices = [
            (
                76320,
                l10n("原图比例", "原圖比例", "Original", "元の比率"),
                None,
            ),
            (
                76321,
                l10n("窗口比例", "視窗比例", "Window ratio", "ウィンドウ比率"),
                Some(window_aspect),
            ),
            (76322, "1:1", Some(1.0)),
        ]
        .into_iter()
        .map(|(id, label, aspect)| {
            let page = page.clone();
            let selected = match (aspect, crop.aspect) {
                (Some(a), Some(b)) => (a - b).abs() < 0.001,
                (None, None) => true,
                _ => false,
            };
            self.settings_segment_radio_choice(
                id,
                label,
                selected,
                ready,
                move |_, cx| update_crop(&page, Edit::Aspect(aspect), cx),
                cx,
            )
        })
        .collect::<Vec<_>>();
        let adjustments = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap(px(6.))
            .child(control(
                76323,
                l10n("缩小", "縮小", "Zoom out", "縮小"),
                ready && crop.zoom > MIN_ZOOM,
                Edit::Zoom(-ZOOM_STEP),
                cx,
            ))
            .child(
                div()
                    .min_w(px(42.))
                    .text_center()
                    .text_color(rgb(theme.muted))
                    .child(format!("{}%", (crop.zoom * 100.0).round() as u32)),
            )
            .child(control(
                76324,
                l10n("放大", "放大", "Zoom in", "拡大"),
                ready && crop.zoom < MAX_ZOOM,
                Edit::Zoom(ZOOM_STEP),
                cx,
            ))
            .child(control(
                76325,
                l10n("旋转 90°", "旋轉 90°", "Rotate 90°", "90° 回転"),
                ready,
                Edit::Rotate,
                cx,
            ))
            .child(control(
                76326,
                l10n("重置", "重設", "Reset", "リセット"),
                ready,
                Edit::Reset,
                cx,
            ));
        let actions = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(self.settings_button(
                76327,
                l10n("取消", "取消", "Cancel", "キャンセル"),
                true,
                move |host, cx| host.finish_wallpaper_edit(&cancel, false, cx),
                cx,
            ))
            .child(self.settings_primary_button(
                76328,
                l10n("应用背景", "套用背景", "Apply background", "背景を適用"),
                ready,
                move |host, cx| host.finish_wallpaper_edit(&apply, true, cx),
                cx,
            ));

        div()
            .id("wallpaper-editor")
            .size_full()
            .min_h_0()
            .min_w_0()
            .track_focus(&focus)
            .flex()
            .justify_center()
            .on_key_down(cx.listener(move |host, event: &KeyDownEvent, window, cx| {
                if !key_focus.is_focused(window) || event.keystroke.modifiers.modified() {
                    return;
                }
                let edit = match event.keystroke.key.as_str() {
                    "left" => Edit::Pan(-0.01, 0.0),
                    "right" => Edit::Pan(0.01, 0.0),
                    "up" => Edit::Pan(0.0, -0.01),
                    "down" => Edit::Pan(0.0, 0.01),
                    "enter" if !event.is_held => {
                        host.finish_wallpaper_edit(&key_page, true, cx);
                        cx.stop_propagation();
                        return;
                    }
                    _ => return,
                };
                update_crop(&key_page, edit, cx);
                cx.stop_propagation();
            }))
            .p(px(12.))
            .overflow_hidden()
            .child(
                div()
                    .w_full()
                    .max_w(px(900.))
                    .min_h_0()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .p(px(12.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(theme.border))
                    .bg(rgb(theme.raised))
                    .child(
                        div()
                            .min_w_0()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(9.))
                            .child(
                                div()
                                    .size(px(34.))
                                    .flex_none()
                                    .rounded(px(8.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .bg(rgb(ui_style::blend(theme.accent, theme.raised, 0.16)))
                                    .child(ui_style::glyph(
                                        crate::ui_catalog::Glyph::Picture,
                                        17.,
                                        theme.accent,
                                    )),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_size(px(16.))
                                            .child(l10n(
                                                "编辑背景图",
                                                "編輯背景圖",
                                                "Edit background image",
                                                "背景画像を編集",
                                            )),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(11.))
                                            .text_color(rgb(theme.muted))
                                            .child(name),
                                    ),
                            ),
                    )
                    .child(board)
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(px(4.))
                                    .children(choices),
                            )
                            .child(adjustments),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .border_t_1()
                            .border_color(rgb(theme.border))
                            .pt(px(8.))
                            .child(div().text_size(px(11.)).text_color(rgb(theme.muted)).child(
                                l10n(
                                    "拖动图片调整裁切位置",
                                    "拖曳圖片調整裁切位置",
                                    "Drag the image to position the crop",
                                    "画像をドラッグして切り抜く位置を調整",
                                ),
                            ))
                            .child(actions),
                    ),
            )
            .into_any_element()
    }

    fn wallpaper_canvas(
        &self,
        page: &Entity<SettingsUi>,
        theme: &fm_contracts::ThemeSnapshot,
        image: Arc<RenderImage>,
        aspect: f32,
        crop: Crop,
        frame: Rc<Cell<Bounds<Pixels>>>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let down = page.clone();
        let moving = page.clone();
        let up = page.clone();
        let up_out = page.clone();
        let scroll = page.clone();
        let board = ui_style::blend(theme.text, theme.canvas, 0.06);
        let accent = theme.accent;
        let crop_aspect = crop.output_aspect(aspect);
        let [x, y, width, height] = crop.region(aspect);
        div()
            .id("wallpaper-crop-canvas")
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .rounded(px(10.))
            .overflow_hidden()
            .bg(rgb(board))
            .cursor(CursorStyle::OpenHand)
            .child(
                canvas(
                    move |bounds, _, _| {
                        let available_width = (f32::from(bounds.size.width) - 28.0).max(1.0);
                        let available_height = (f32::from(bounds.size.height) - 28.0).max(1.0);
                        let display_width = available_width.min(available_height * crop_aspect);
                        let display_height = display_width / crop_aspect;
                        let crop_frame = Bounds::new(
                            bounds.origin
                                + point(
                                    (bounds.size.width - px(display_width)) / 2.0,
                                    (bounds.size.height - px(display_height)) / 2.0,
                                ),
                            size(px(display_width), px(display_height)),
                        );
                        frame.set(crop_frame);
                        crop_frame
                    },
                    move |_, frame, window, _| {
                        let full_width = frame.size.width / width;
                        let full_height = frame.size.height / height;
                        let full_image = Bounds::new(
                            frame.origin - point(full_width * x, full_height * y),
                            size(full_width, full_height),
                        );
                        window.paint_quad(fill(frame, rgb(board)));
                        window.with_content_mask(Some(ContentMask { bounds: frame }), |window| {
                            let _ =
                                window.paint_image(full_image, Corners::default(), image, 0, false);
                            for fraction in [1.0 / 3.0, 2.0 / 3.0] {
                                window.paint_quad(fill(
                                    Bounds::new(
                                        frame.origin + point(frame.size.width * fraction, px(0.)),
                                        size(px(1.), frame.size.height),
                                    ),
                                    rgba(0xffff_ff60),
                                ));
                                window.paint_quad(fill(
                                    Bounds::new(
                                        frame.origin + point(px(0.), frame.size.height * fraction),
                                        size(frame.size.width, px(1.)),
                                    ),
                                    rgba(0xffff_ff60),
                                ));
                            }
                        });
                        window.paint_quad(outline(frame, rgb(accent), BorderStyle::Solid));
                    },
                )
                .absolute()
                .inset_0(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |_, event: &MouseDownEvent, _, cx| {
                    down.update(cx, |ui, _| {
                        if let Some(editor) = ui.wallpaper_editor.as_mut()
                            && editor.frame.get().contains(&event.position)
                        {
                            editor.drag = Some(event.position);
                        }
                    });
                    cx.stop_propagation();
                }),
            )
            .on_mouse_move(cx.listener(move |_, event: &MouseMoveEvent, _, cx| {
                if event.pressed_button != Some(MouseButton::Left) {
                    return;
                }
                moving.update(cx, |ui, cx| {
                    let Some(editor) = ui.wallpaper_editor.as_mut() else {
                        return;
                    };
                    let Some(previous) = editor.drag else {
                        return;
                    };
                    let frame = editor.frame.get();
                    let delta = previous - event.position;
                    editor.drag = Some(event.position);
                    editor.change(
                        Edit::Pan(
                            f32::from(delta.x) / f32::from(frame.size.width).max(1.0) * width,
                            f32::from(delta.y) / f32::from(frame.size.height).max(1.0) * height,
                        ),
                        cx,
                    );
                    cx.notify();
                });
            }))
            .on_mouse_up(MouseButton::Left, move |_, _, cx| end_drag(&up, cx))
            .on_mouse_up_out(MouseButton::Left, move |_, _, cx| end_drag(&up_out, cx))
            .on_scroll_wheel(move |event, _, cx| {
                let delta = f32::from(event.delta.pixel_delta(px(16.)).y);
                if delta != 0.0 {
                    update_crop(&scroll, Edit::Zoom(delta.signum() * ZOOM_STEP), cx);
                    cx.stop_propagation();
                }
            })
            .into_any_element()
    }
}

fn update_crop(page: &Entity<SettingsUi>, edit: Edit, cx: &mut App) {
    page.update(cx, |ui, cx| {
        if let Some(editor) = &mut ui.wallpaper_editor {
            editor.change(edit, cx);
            cx.notify();
        }
    });
}

fn end_drag(page: &Entity<SettingsUi>, cx: &mut App) {
    page.update(cx, |ui, _| {
        if let Some(editor) = &mut ui.wallpaper_editor {
            editor.drag = None;
        }
    });
}
