//! Streaming, cancel-safe file checksum & hash verifier (MD5 / SHA-1 / SHA-256 / SHA-512).
//! Computes all four hashes in a single sequential 256 KiB streaming pass (< 1 MiB RAM even for huge ISOs).
use crate::{input, ui_catalog::Glyph, ui_style};
use fm_contracts::{Cancel, ThemeSnapshot};
use gpui::{prelude::*, *};
use ring::digest as ring_digest;
use sha2::{Digest, Sha256, Sha512};
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FileChecksums {
    pub md5: String,
    pub sha1: String,
    pub sha256: String,
    pub sha512: String,
    pub bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum MatchStatus {
    Empty,
    InvalidFormat,
    Matched(&'static str),
    Mismatch(&'static str),
}

/// Normalize a user-pasted hash string and compare it against computed checksums.
pub(crate) fn compare_expected(input_text: &str, sums: &FileChecksums) -> MatchStatus {
    let cleaned: String = input_text
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-' && *c != ':')
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if cleaned.is_empty() {
        return MatchStatus::Empty;
    }
    if !cleaned.bytes().all(|b| b.is_ascii_hexdigit()) {
        return MatchStatus::InvalidFormat;
    }
    match cleaned.len() {
        32 => {
            if cleaned == sums.md5 {
                MatchStatus::Matched("MD5")
            } else {
                MatchStatus::Mismatch("MD5")
            }
        }
        40 => {
            if cleaned == sums.sha1 {
                MatchStatus::Matched("SHA-1")
            } else {
                MatchStatus::Mismatch("SHA-1")
            }
        }
        64 => {
            if cleaned == sums.sha256 {
                MatchStatus::Matched("SHA-256")
            } else {
                MatchStatus::Mismatch("SHA-256")
            }
        }
        128 => {
            if cleaned == sums.sha512 {
                MatchStatus::Matched("SHA-512")
            } else {
                MatchStatus::Mismatch("SHA-512")
            }
        }
        _ => MatchStatus::InvalidFormat,
    }
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

/// Clean RFC 1321 streaming MD5 implementation (zero external crate dependency).
struct Md5 {
    state: [u32; 4],
    count_bits: u64,
    buffer: [u8; 64],
    buf_len: usize,
}

impl Md5 {
    fn new() -> Self {
        Self {
            state: [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476],
            count_bits: 0,
            buffer: [0u8; 64],
            buf_len: 0,
        }
    }

    fn update(&mut self, mut data: &[u8]) {
        self.count_bits = self.count_bits.wrapping_add((data.len() as u64) << 3);
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buffer[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buffer;
                self.transform(&block);
                self.buf_len = 0;
            }
        }
        while data.len() >= 64 {
            let block: [u8; 64] = data[..64].try_into().unwrap();
            self.transform(&block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buffer[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    fn finalize(mut self) -> [u8; 16] {
        let bit_len = self.count_bits;
        self.buffer[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            for b in &mut self.buffer[self.buf_len..64] {
                *b = 0;
            }
            let block = self.buffer;
            self.transform(&block);
            self.buf_len = 0;
        }
        for b in &mut self.buffer[self.buf_len..56] {
            *b = 0;
        }
        self.buffer[56..64].copy_from_slice(&bit_len.to_le_bytes());
        let block = self.buffer;
        self.transform(&block);
        let mut out = [0u8; 16];
        for (i, &w) in self.state.iter().enumerate() {
            out[i * 4..(i + 1) * 4].copy_from_slice(&w.to_le_bytes());
        }
        out
    }

    fn transform(&mut self, block: &[u8; 64]) {
        const S: [u32; 64] = [
            7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22,
            5,  9, 14, 20, 5,  9, 14, 20, 5,  9, 14, 20, 5,  9, 14, 20,
            4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23,
            6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
        ];
        const K: [u32; 64] = [
            0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
            0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
            0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
            0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
            0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
            0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
            0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
            0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
        ];
        let mut m = [0u32; 16];
        for i in 0..16 {
            m[i] = u32::from_le_bytes(block[i * 4..(i + 1) * 4].try_into().unwrap());
        }
        let [mut a, mut b, mut c, mut d] = self.state;
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let temp = d;
            d = c;
            c = b;
            let sum = a.wrapping_add(f).wrapping_add(K[i]).wrapping_add(m[g]);
            b = b.wrapping_add(sum.rotate_left(S[i]));
            a = temp;
        }
        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
    }
}

/// Stream a file in 256 KiB chunks and compute MD5, SHA-1, SHA-256, and SHA-512 in one pass.
pub(crate) fn compute_file_checksums(
    path: &Path,
    cancel: &Cancel,
    progress_bytes: Option<&AtomicU64>,
) -> Result<FileChecksums, String> {
    let mut file = File::open(path).map_err(|e| fm_settings::localization::format("无法读取文件：{e}", &[("e", e.to_string())]))?;
    let mut md5 = Md5::new();
    let mut sha1 = ring_digest::Context::new(&ring_digest::SHA1_FOR_LEGACY_USE_ONLY);
    let mut sha256 = Sha256::new();
    let mut sha512 = Sha512::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut total = 0u64;
    loop {
        if cancel.is_cancelled() {
            return Err(fm_settings::localization::tr("校验值计算已取消").into());
        }
        let read = file.read(&mut buf).map_err(|e| fm_settings::localization::format("读取文件出错：{e}", &[("e", e.to_string())]))?;
        if read == 0 {
            break;
        }
        let chunk = &buf[..read];
        md5.update(chunk);
        sha1.update(chunk);
        sha256.update(chunk);
        sha512.update(chunk);
        total += read as u64;
        if let Some(counter) = progress_bytes {
            counter.store(total, Ordering::Relaxed);
        }
    }
    Ok(FileChecksums {
        md5: hex_lower(&md5.finalize()),
        sha1: hex_lower(sha1.finish().as_ref()),
        sha256: hex_lower(&sha256.finalize()),
        sha512: hex_lower(&sha512.finalize()),
        bytes: total,
    })
}

/// Open a standalone, theme-matched File Hash / Checksum Verifier dialog for `path`.
pub(crate) fn open_dialog(path: PathBuf, theme: Entity<ThemeSnapshot>, cx: &mut App) {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    let window_title = fm_settings::localization::format("FilesMate · 文件校验值 - {name}", &[("name", name.to_string())]);
    let _ = cx.open_window(
        WindowOptions {
            #[cfg(windows)]
            clip_composition_corners: true,
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(640.), px(548.)),
                cx,
            ))),
            titlebar: Some(TitlebarOptions {
                title: Some(window_title.into()),
                appears_transparent: true,
                ..Default::default()
            }),
            show: true,
            focus: true,
            is_minimizable: false,
            window_min_size: Some(size(px(520.), px(480.))),
            ..Default::default()
        },
        move |window, cx| {
            crate::ui_scale::observe(window, cx);
            cx.new(|cx| HashVerifierView::new(path, theme, window, cx))
        },
    );
}

struct HashVerifierView {
    path: PathBuf,
    total_bytes: u64,
    progress_bytes: Arc<AtomicU64>,
    cancel: Cancel,
    result: Option<Result<FileChecksums, String>>,
    compare_input: Entity<input::Input>,
    copied_key: Option<&'static str>,
    theme: Entity<ThemeSnapshot>,
    focus: FocusHandle,
    _sub: Subscription,
}

impl HashVerifierView {
    fn new(
        path: PathBuf,
        theme: Entity<ThemeSnapshot>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let total_bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let progress_bytes = Arc::new(AtomicU64::new(0));
        let cancel = Cancel::default();
        let compare_input = cx.new(|cx| {
            input::Input::new(fm_settings::localization::tr("粘贴期望的 MD5 / SHA-1 / SHA-256 / SHA-512 自动比对..."), theme.clone(), cx)
        });
        let sub = cx.observe(&compare_input, |_, _, cx| cx.notify());
        let focus = cx.focus_handle();
        window.focus(&focus);

        let bg_path = path.clone();
        let bg_cancel = cancel.clone();
        let bg_progress = progress_bytes.clone();
        let compute = cx.background_executor().spawn(async move {
            compute_file_checksums(&bg_path, &bg_cancel, Some(&bg_progress))
        });

        // Poll progress cleanly while hashing large files.
        cx.spawn(async move |this, cx| {
            loop {
                Timer::after(Duration::from_millis(80)).await;
                let still_running = this
                    .update(cx, |this, cx| {
                        if this.result.is_some() {
                            return false;
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !still_running {
                    break;
                }
            }
        })
        .detach();

        cx.spawn(async move |this, cx| {
            let outcome = compute.await;
            let _ = this.update(cx, |this, cx| {
                this.result = Some(outcome);
                cx.notify();
            });
        })
        .detach();

        Self {
            path,
            total_bytes,
            progress_bytes,
            cancel,
            result: None,
            compare_input,
            copied_key: None,
            theme,
            focus,
            _sub: sub,
        }
    }

    fn copy_hash(&mut self, key: &'static str, value: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(value));
        self.copied_key = Some(key);
        cx.notify();
        cx.spawn(async move |this, cx| {
            Timer::after(Duration::from_millis(1500)).await;
            let _ = this.update(cx, |this, cx| {
                if this.copied_key == Some(key) {
                    this.copied_key = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

impl Drop for HashVerifierView {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl Render for HashVerifierView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme.read(cx).clone();
        let radii = ui_style::CornerRadii::new(&t);
        let frame_radius = ui_style::sync_popup_corners(window, cx, radii.surface);
        let divider = ui_style::blend(t.border, t.panel, 0.56);
        let header_bg = ui_style::blend(t.sidebar, t.panel, 0.45);
        let footer_bg = ui_style::blend(t.sidebar, t.panel, 0.38);
        let hover_bg = ui_style::blend(t.accent, t.panel, 0.10);
        let name = self
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.display().to_string());

        let body = match &self.result {
            None => {
                let done = self.progress_bytes.load(Ordering::Relaxed);
                let ratio = if self.total_bytes > 0 {
                    (done as f32 / self.total_bytes as f32).clamp(0.0, 1.0)
                } else {
                    0.5
                };
                div()
                    .flex_1()
                    .p(px(24.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .text_color(rgb(t.text))
                            .font_weight(FontWeight::MEDIUM)
                            .child(fm_settings::localization::format("正在单遍流式计算 MD5 / SHA-1 / SHA-256 / SHA-512… ({:.0}%)", &[("0:.0", format!("{:.0}", ratio * 100.0))])),
                    )
                    .child(
                        div()
                            .w(px(360.))
                            .h(px(6.))
                            .rounded(px(3.))
                            .bg(rgba((t.border << 8) | 0x90))
                            .overflow_hidden()
                            .child(div().h_full().w(relative(ratio)).bg(rgb(t.accent))),
                    )
                    .into_any_element()
            }
            Some(Err(err)) => div()
                .flex_1()
                .p(px(24.))
                .flex()
                .items_center()
                .justify_center()
                .text_color(rgb(0xd13438))
                .child(err.clone())
                .into_any_element(),
            Some(Ok(sums)) => {
                let expected = self.compare_input.read(cx).buffer.text.clone();
                let status = compare_expected(&expected, sums);
                let rows = [
                    ("MD5", sums.md5.clone()),
                    ("SHA-1", sums.sha1.clone()),
                    ("SHA-256", sums.sha256.clone()),
                    ("SHA-512", sums.sha512.clone()),
                ];
                let mut col = div()
                    .id("hash-verifier-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(16.))
                    .py(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(8.));

                for (idx, (alg, digest)) in rows.into_iter().enumerate() {
                    let copied = self.copied_key == Some(alg);
                    let copy_val = digest.clone();
                    col = col.child(
                        div()
                            .w_full()
                            .px(px(10.))
                            .py(px(8.))
                            .rounded(px(radii.control.max(8.)))
                            .border_1()
                            .border_color(rgb(divider))
                            .bg(rgb(t.panel))
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_size(px((t.font_size - 1.5).max(11.)))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(t.accent))
                                            .child(alg),
                                    )
                                    .child(
                                        div()
                                            .id(("copy-hash", idx))
                                            .h(px(24.))
                                            .px(px(8.))
                                            .rounded(px(5.))
                                            .border_1()
                                            .border_color(rgb(if copied { ui_style::status::success(&t, t.panel) } else { divider }))
                                            .bg(rgb(if copied {
                                                ui_style::blend(ui_style::status::success(&t, t.panel), t.panel, 0.14)
                                            } else {
                                                t.raised
                                            }))
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .gap(px(4.))
                                            .text_size(px(11.5))
                                            .text_color(rgb(if copied { ui_style::status::success(&t, t.panel) } else { t.text }))
                                            .hover(move |s| s.bg(rgb(hover_bg)))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.copy_hash(alg, copy_val.clone(), cx);
                                            }))
                                            .child(ui_style::glyph(
                                                if copied { Glyph::Check } else { Glyph::Copy },
                                                11.,
                                                if copied { ui_style::status::success(&t, t.panel) } else { t.muted },
                                            ))
                                            .child(if copied { fm_settings::localization::tr("已复制") } else { fm_settings::localization::tr("复制") }),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .font(ui_style::mono_font(&t))
                                    .text_size(px(12.))
                                    .text_color(rgb(t.text))
                                    .child(digest),
                            ),
                    );
                }

                let badge = match status {
                    MatchStatus::Empty => None,
                    MatchStatus::InvalidFormat => Some((
                        ui_style::status::warning(&t, header_bg),
                        fm_settings::localization::tr("格式未识别（请粘贴完整的 MD5 / SHA-1 / SHA-256 / SHA-512 十六进制值）").to_owned(),
                    )),
                    MatchStatus::Matched(alg) => {
                        Some((ui_style::status::success(&t, header_bg), fm_settings::localization::format("校验一致 · 与 {algorithm} 完全匹配", &[("algorithm", alg.to_string())])))
                    }
                    MatchStatus::Mismatch(alg) => {
                        Some((ui_style::status::danger(&t, header_bg), fm_settings::localization::format("校验不匹配 · 与 {algorithm} 结果不同", &[("algorithm", alg.to_string())])))
                    }
                };

                col = col.child(
                    div()
                        .w_full()
                        .mt(px(4.))
                        .p(px(10.))
                        .rounded(px(radii.control))
                        .border_1()
                        .border_color(rgb(divider))
                        .bg(rgb(header_bg))
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_size(px((t.font_size - 1.0).max(11.5)))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(t.text))
                                .child(fm_settings::localization::tr("快速比对校验值")),
                        )
                        .child(div().w_full().h(px(32.)).child(self.compare_input.clone()))
                        .when_some(badge, |d, (color, text)| {
                            d.child(
                                div()
                                    .px(px(10.))
                                    .py(px(5.))
                                    .rounded(px(6.))
                                    .bg(rgba((color << 8) | 0x1c))
                                    .border_1()
                                    .border_color(rgba((color << 8) | 0x55))
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(color))
                                    .child(text),
                            )
                        }),
                );

                col.into_any_element()
            }
        };

        div()
            .id("filesmate-hash-verifier-root")
            .relative()
            .size_full()
            .rounded(px(frame_radius))
            .overflow_hidden()
            .bg(rgb(t.canvas))
            .text_color(rgb(t.text))
            .font(ui_style::font(&t))
            .text_size(px(t.font_size))
            .flex()
            .flex_col()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|_, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    window.remove_window();
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .w_full()
                    .h(px(46.))
                    .flex_none()
                    .px(px(14.))
                    .bg(rgb(header_bg))
                    .border_b_1()
                    .border_color(rgb(divider))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .window_control_area(WindowControlArea::Drag)
                    .child(
                        div()
                            .size(px(26.))
                            .rounded(px(7.))
                            .bg(rgba((t.accent << 8) | 0x20))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(ui_style::glyph(Glyph::Check, 13., t.accent)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate()
                                    .child(fm_settings::localization::format("校验值 · {name}", &[("name", name.to_string())])),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(t.muted))
                                    .truncate()
                                    .child(self.path.display().to_string()),
                            ),
                    )
                    .child(
                        div()
                            .id("hash-dialog-close")
                            .size(px(28.))
                            .rounded(px(radii.control))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(rgba(0xe8112328)))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(|_, window, _| window.remove_window())
                            .child(ui_style::glyph(Glyph::Close, 12., t.muted)),
                    ),
            )
            .child(body)
            .child(
                div()
                    .w_full()
                    .h(px(48.))
                    .flex_none()
                    .px(px(14.))
                    .bg(rgb(footer_bg))
                    .border_t_1()
                    .border_color(rgb(divider))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(rgb(t.muted))
                            .child(fm_settings::localization::format("文件大小：{} 字节 · 单遍流式读取（低内存）", &[("0", (self.total_bytes).to_string())])),
                    )
                    .child(
                        div()
                            .id("hash-dialog-done")
                            .h(px(30.))
                            .px(px(16.))
                            .rounded(px(radii.control))
                            .border_1()
                            .border_color(rgb(divider))
                            .bg(rgb(t.raised))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .hover(move |s| s.bg(rgb(hover_bg)))
                            .on_click(|_, window, _| window.remove_window())
                            .child(fm_settings::localization::tr("关闭")),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(frame_radius))
                    .border_1()
                    .border_color(rgb(divider)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn md5_str(s: &[u8]) -> String {
        let mut h = Md5::new();
        h.update(s);
        hex_lower(&h.finalize())
    }

    #[::core::prelude::v1::test]
    fn md5_matches_rfc_1321_test_vectors() {
        assert_eq!(md5_str(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_str(b"a"), "0cc175b9c0f1b6a831c399e269772661");
        assert_eq!(md5_str(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(md5_str(b"message digest"), "f96b697d7cb7938d525a2f31aaf161d0");
        assert_eq!(
            md5_str(b"abcdefghijklmnopqrstuvwxyz"),
            "c3fcd3d76192e4007dfb496cca67e13b"
        );
    }

    #[::core::prelude::v1::test]
    fn streaming_file_checksums_match_known_abc_digests_and_compare() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("abc.txt");
        std::fs::write(&file, b"abc").unwrap();
        let sums = compute_file_checksums(&file, &Cancel::default(), None).unwrap();
        assert_eq!(sums.bytes, 3);
        assert_eq!(sums.md5, "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(sums.sha1, "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(
            sums.sha256,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sums.sha512,
            "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f"
        );
        assert_eq!(
            compare_expected("BA7816BF 8F01CFEA 414140DE 5DAE2223 B00361A3 96177A9C B410FF61 F20015AD", &sums),
            MatchStatus::Matched("SHA-256")
        );
        assert_eq!(
            compare_expected("00000000000000000000000000000000", &sums),
            MatchStatus::Mismatch("MD5")
        );
        assert_eq!(compare_expected("not-hex", &sums), MatchStatus::InvalidFormat);
    }
}
