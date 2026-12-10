use super::*;
use crate::{div, px, relative, rgb, rgba, FontWeight, Window, AnyElement, Context, Div, ui_style};
use gpui::prelude::*;
use fm_settings::localization::{current, Language};

fn text(zh: &'static str, tw: &'static str, en: &'static str, ja: &'static str) -> &'static str {
    match current() { Language::ZhCn => zh, Language::ZhTw => tw, Language::En => en, Language::Ja => ja }
}

/// Split an item line like `统一文件对话框：详细说明...` into `(highlight_title, detail)` when concise.
fn split_item_lead(text: &str) -> Option<(&str, &str)> {
    let sep_pos = text.find('：').map(|i| (i, '：'.len_utf8()))
        .or_else(|| text.find(": ").map(|i| (i, 2)));
    let (idx, sep_len) = sep_pos?;
    let head = text[..idx].trim();
    let tail = text[idx + sep_len..].trim();
    let head_chars = head.chars().count();
    if (2..=24).contains(&head_chars) && !tail.is_empty() {
        Some((head, tail))
    } else {
        None
    }
}

/// Renders update / release notes as a colored Hero Summary Callout + structured visual sections
/// & highlighted key-point cards instead of a flat wall of plain lines.
pub(crate) fn structured_notes_view(notes: &str, theme: &fm_contracts::ThemeSnapshot) -> Div {
    let radii = ui_style::CornerRadii::new(theme);
    let dark = ui_style::color_math::dark_surface(theme.canvas);
    let item_bg = ui_style::surface(theme, theme.panel);
    let item_border = rgb(ui_style::blend(theme.border, theme.panel, 0.44));
    let summary_bg = rgba((theme.accent << 8) | if dark { 0x24 } else { 0x16 });
    let summary_border = rgba((theme.accent << 8) | if dark { 0x52 } else { 0x42 });
    let summary_badge_bg = rgba((theme.accent << 8) | if dark { 0x38 } else { 0x24 });
    let body_ink = rgb(ui_style::blend(theme.text, theme.muted, 0.72));
    let summary_badge_label = text("版本概览", "版本概覽", "Overview", "概要");

    let mut container = div().w_full().min_w_0().flex().flex_col().gap(px(7.));
    let mut rendered_any = false;
    let mut has_heading = false;

    for raw in notes.lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let is_quote_summary = trimmed.starts_with('>');
        let is_md_heading = trimmed.starts_with('#');
        let is_bullet = trimmed.starts_with("- ") || trimmed.starts_with("* ") || trimmed.starts_with("• ");
        let is_colon_heading = !is_quote_summary
            && !is_bullet
            && (trimmed.ends_with(':') || trimmed.ends_with('：'))
            && trimmed.chars().count() <= 28;

        // First standalone summary line (either `> ...` quote or a lead paragraph before any section)
        // gets a distinct accent-tinted Hero Summary Callout banner.
        if is_quote_summary || (!rendered_any && !has_heading && !is_md_heading && !is_colon_heading && !is_bullet && split_item_lead(trimmed).is_none()) {
            let summary_text = trimmed.trim_start_matches('>').trim();
            if !summary_text.is_empty() {
                rendered_any = true;
                container = container.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .rounded(px(radii.control))
                        .overflow_hidden()
                        .border_1()
                        .border_color(summary_border)
                        .bg(summary_bg)
                        .flex()
                        .child(
                            div()
                                .py(px(8.))
                                .pl(px(8.))
                                .flex_none()
                                .flex()
                                .child(
                                    div()
                                        .w(px(3.5))
                                        .h_full()
                                        .rounded_full()
                                        .bg(rgb(theme.accent)),
                                ),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .pl(px(9.))
                                .pr(px(11.))
                                .py(px(9.))
                                .flex()
                                .flex_col()
                                .gap(px(5.))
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
                                                .bg(summary_badge_bg)
                                                .text_size(px((theme.details_font_size - 1.0).max(10.5)))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(rgb(theme.accent))
                                                .child(summary_badge_label),
                                        ),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .whitespace_normal()
                                        .text_size(px(theme.details_font_size))
                                        .font_weight(FontWeight::MEDIUM)
                                        .line_height(relative(1.5))
                                        .text_color(rgb(theme.text))
                                        .child(summary_text.to_owned()),
                                ),
                        ),
                );
            }
            continue;
        }

        if is_md_heading || is_colon_heading {
            let heading = trimmed
                .trim_start_matches('#')
                .trim()
                .trim_end_matches([':', '：']);
            if !heading.is_empty() {
                has_heading = true;
                let top_pad = if rendered_any { 7. } else { 2. };
                rendered_any = true;
                container = container.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .pt(px(top_pad))
                        .pb(px(1.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .px(px(9.))
                                .py(px(2.5))
                                .rounded_full()
                                .bg(rgba((theme.accent << 8) | if dark { 0x26 } else { 0x18 }))
                                .border_1()
                                .border_color(rgba((theme.accent << 8) | 0x36))
                                .text_size(px((theme.details_font_size - 0.5).max(11.)))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(theme.accent))
                                .child(heading.to_owned()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .h(px(1.))
                                .bg(rgba((theme.border << 8) | 0x52)),
                        ),
                );
            }
            continue;
        }

        rendered_any = true;
        let cleaned = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .or_else(|| trimmed.strip_prefix("• "))
            .unwrap_or(trimmed);

        let content_el: AnyElement = if let Some((lead, detail)) = split_item_lead(cleaned) {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .whitespace_normal()
                        .text_size(px(theme.details_font_size))
                        .font_weight(FontWeight::SEMIBOLD)
                        .line_height(relative(1.35))
                        .text_color(rgb(theme.text))
                        .child(lead.to_owned()),
                )
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .whitespace_normal()
                        .text_size(px((theme.details_font_size - 0.5).max(11.5)))
                        .line_height(relative(1.48))
                        .text_color(body_ink)
                        .child(detail.to_owned()),
                )
                .into_any_element()
        } else {
            div()
                .flex_1()
                .min_w_0()
                .whitespace_normal()
                .text_size(px(theme.details_font_size))
                .line_height(relative(1.48))
                .text_color(rgb(theme.text))
                .child(cleaned.to_owned())
                .into_any_element()
        };

        container = container.child(
            div()
                .w_full()
                .min_w_0()
                .px(px(11.))
                .py(px(8.5))
                .rounded(px(radii.row))
                .border_1()
                .border_color(item_border)
                .bg(item_bg)
                .flex()
                .items_start()
                .gap(px(9.))
                .child(
                    div()
                        .mt(px(6.))
                        .size(px(5.5))
                        .flex_none()
                        .rounded_full()
                        .bg(rgb(theme.accent)),
                )
                .child(content_el),
        );
    }
    container
}

fn open_offer(cx: &mut App) {
    let state = cx.global_mut::<State>();
    state.panel = Some(Panel::Offer);
    state.skipped = None;
}

fn dismiss(cx: &mut App, panel: Panel) {
    let state = cx.global_mut::<State>();
    if state.panel != Some(panel) { return; }
    state.panel = None;
    if panel == Panel::Receipt {
        if let Some(owner) = &state.owner {
            transfer::ack_receipt(&owner.updates);
        }
    } else if !matches!(state.phase, Phase::Installing { authorized: true, .. }) {
        state.skipped = state.available.as_ref().map(|r| r.version.clone());
    }
}

impl Browser {
    pub(crate) fn render_update_settings(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let Some(state) = cx.try_global::<State>() else { return div().into_any_element(); };
        let prefs = policy(&self.preferences.read(cx).prefs);
        let owned = state.owner.is_some();
        let writable = self.preferences.read(cx).sidebar_writable();
        let has_log = release::has_current_notes() || state.receipt.is_some();
        let can_check = matches!(state.phase, Phase::Idle | Phase::Current | Phase::Available | Phase::Failed(_));
        let can_offer = state.available.is_some() && !matches!(state.phase, Phase::Checking { .. });
        let available_version = state.available.as_ref().map(|r| {
            if r.version.starts_with('v') { r.version.clone() } else { format!("v{}", r.version) }
        });
        let current_version = format!("v{}", diagnostics::VERSION);
        let is_checking = matches!(state.phase, Phase::Checking { .. });
        let is_current = matches!(state.phase, Phase::Current);
        let transient_note: Option<(u8, String)> = match &state.phase {
            Phase::Idle | Phase::Current | Phase::Available => None,
            Phase::Checking { .. } => Some((1, text("正在连接 GitHub 检查更新…", "正在連接 GitHub 檢查更新…", "Checking GitHub for updates…", "GitHub の更新を確認中…").into())),
            Phase::Downloading { shown_percent, .. } => Some((0, format!("{} {shown_percent}%", text("正在下载更新", "正在下載更新", "Downloading update", "更新をダウンロード中")))),
            Phase::Staged { .. } => Some((2, text("更新已下载，等待安装", "更新已下載，等待安裝", "Downloaded and ready to install", "ダウンロード済み、インストール待ち").into())),
            Phase::Starting | Phase::Installing { .. } => Some((0, text("正在准备安装…", "正在準備安裝…", "Preparing to install…", "インストール準備中…").into())),
            Phase::Failed(error) => Some((3, error.clone())),
        };
        let d = self.settings_design(cx);
        let inner = (width - 2. * d.card_padding).max(0.);
        let check_button = self.settings_button(897641,
            text("立即检查更新", "立即檢查更新", "Check for updates", "更新を確認"), can_check, |_, cx| {
                cx.global_mut::<State>().skipped = None;
                check(cx, true);
                cx.notify();
            }, cx);
        let mut actions = div().flex().items_center().flex_wrap().gap(px(d.card_gap)).child(check_button);
        if can_offer {
            actions = actions.child(self.settings_button(897645,
                text("查看可用更新", "查看可用更新", "View available update", "利用可能な更新"), true, |_, cx| {
                    open_offer(cx);
                    cx.notify();
                }, cx));
        }
        if has_log {
            actions = actions.child(self.settings_button(897646,
                text("查看更新日志", "查看更新日誌", "What's new", "更新履歴"), true, |_, cx| {
                    cx.global_mut::<State>().panel = Some(Panel::Receipt);
                    cx.notify();
                }, cx));
        }
        let theme = self.theme.read(cx).clone();
        let radii = ui_style::CornerRadii::new(&theme);
        let dark = ui_style::color_math::dark_surface(theme.canvas);
        let has_newer = available_version.is_some();
        let newer_green = if dark { 0x4fd18b } else { 0x18864b };
        let current_pill_ink = if has_newer { theme.danger } else { theme.text };
        let current_pill_bg: gpui::Hsla = if has_newer {
            rgba((theme.danger << 8) | 0x16).into()
        } else {
            ui_style::surface(&theme, theme.panel)
        };
        let current_pill_border = if has_newer {
            rgba((theme.danger << 8) | 0x4a)
        } else {
            rgba((theme.border << 8) | 0x72)
        };
        let (latest_text, latest_ink, latest_bg, latest_border): (String, u32, gpui::Hsla, gpui::Rgba) = if let Some(newer) = available_version {
            (
                newer,
                newer_green,
                rgba((newer_green << 8) | 0x18).into(),
                rgba((newer_green << 8) | 0x52),
            )
        } else if is_checking {
            (
                text("检查中…", "檢查中…", "Checking…", "確認中…").to_owned(),
                theme.muted,
                ui_style::surface(&theme, theme.panel),
                rgba((theme.border << 8) | 0x62),
            )
        } else if is_current {
            (
                current_version.clone(),
                theme.text,
                ui_style::surface(&theme, theme.panel),
                rgba((theme.border << 8) | 0x72),
            )
        } else {
            (
                current_version.clone(),
                theme.text,
                ui_style::surface(&theme, theme.panel),
                rgba((theme.border << 8) | 0x72),
            )
        };
        let version_label = |caption: &'static str| {
            div()
                .w(px(62.))
                .flex_none()
                .whitespace_nowrap()
                .text_size(px(theme.details_font_size))
                .text_color(rgb(theme.muted))
                .child(caption)
        };
        let version_pill = |value: String, ink: u32, fill: gpui::Hsla, edge: gpui::Rgba| {
            div()
                .px(px(8.))
                .py(px(1.5))
                .rounded_full()
                .bg(fill)
                .border_1()
                .border_color(edge)
                .font_family("Consolas")
                .text_size(px((theme.details_font_size - 0.5).max(11.)))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(ink))
                .child(value)
        };
        let hero_banner = div()
            .w_full()
            .min_w_0()
            .p(px(12.))
            .rounded(px(radii.control))
            .border_1()
            .border_color(rgb(ui_style::blend(theme.border, theme.panel, 0.56)))
            .bg(ui_style::surface(&theme, theme.canvas))
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .min_w_0()
                    .child(
                        div()
                            .size(px(40.))
                            .flex_none()
                            .rounded(px(radii.control))
                            .border_1()
                            .border_color(rgba((theme.accent << 8) | 0x36))
                            .bg(rgba((theme.accent << 8) | 0x14))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(crate::ui_icons::brand(24.)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(5.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .flex_wrap()
                                    .gap(px(6.))
                                    .child(version_label(text("当前版本", "目前版本", "Current", "現在")))
                                    .child(version_pill(current_version, current_pill_ink, current_pill_bg, current_pill_border)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .flex_wrap()
                                    .gap(px(6.))
                                    .child(version_label(text("最新版本", "最新版本", "Latest", "最新")))
                                    .child(version_pill(latest_text, latest_ink, latest_bg, latest_border))
                                    .child(
                                        div()
                                            .px(px(7.))
                                            .py(px(1.5))
                                            .rounded_full()
                                            .bg(rgba((theme.accent << 8) | 0x14))
                                            .text_size(px((theme.details_font_size - 1.).max(10.5)))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(theme.accent))
                                            .child("GitHub"),
                                    ),
                            )
                            .when_some(transient_note, |col, (kind, note)| {
                                let dot = match kind {
                                    1 => 0xc88a1e,
                                    2 => newer_green,
                                    3 => theme.danger,
                                    _ => theme.accent,
                                };
                                col.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .pt(px(1.))
                                        .child(div().size(px(6.)).flex_none().rounded_full().bg(rgb(dot)))
                                        .child(
                                            div()
                                                .text_size(px(theme.details_font_size))
                                                .text_color(rgb(if kind == 3 { theme.danger } else { theme.muted }))
                                                .child(note),
                                        ),
                                )
                            }),
                    ),
            )
            .child(actions);
        let mut body = div().w_full().min_w_0().flex().flex_col().gap(px(d.card_gap * 0.75))
            .child(hero_banner);
        for (id, title, description, checked, enabled, field) in [
            (897642, text("自动检查更新", "自動檢查更新", "Check automatically", "更新を自動確認"), "",
                prefs.auto_check, writable, 0),
            (897644, text("自动安装更新", "自動安裝更新", "Install automatically", "更新を自動インストール"),
                if owned {
                    text("空闲时安装并重新打开 FilesMate", "閒置時安裝並重新開啟 FilesMate",
                        "Installs and reopens FilesMate when idle", "アイドル時にインストールして FilesMate を開き直します")
                } else {
                    text("使用安装版可在应用内更新", "使用安裝版可在應用程式內更新",
                        "Available with an installed copy", "インストール版で利用できます")
                }, prefs.auto_install && owned, owned && writable, 2),
        ] {
            let toggle = self.settings_toggle_available(id, title, checked, enabled, move |host, cx| {
                let was_checking = policy(&host.preferences.read(cx).prefs).auto_check;
                host.preferences.update(cx, |state, cx| {
                    state.change(|p| {
                        let mut next = policy(p);
                        match field {
                            0 => {
                                next.auto_check = !next.auto_check;
                                next.auto_install &= next.auto_check;
                            }
                            _ => {
                                next.auto_install = !next.auto_install;
                                next.auto_check |= next.auto_install;
                            }
                        }
                        if let Ok(value) = serde_json::to_value(next) {
                            p.extensions.insert(PREF_KEY.into(), value);
                        }
                    }, cx);
                });
                if !was_checking && policy(&host.preferences.read(cx).prefs).auto_check {
                    cx.global_mut::<State>().next_check = Instant::now();
                }
                cx.notify();
            }, cx);
            body = body.child(self.settings_content_row(title, description, inner, d.toggle_width, toggle, cx));
        }
        self.settings_card_with_icon("settings-software-update", fm_settings::localization::tr("软件更新"),
            Some(crate::ui_catalog::Glyph::Refresh), width, body, cx).into_any_element()
    }

    pub(crate) fn render_update_popup(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        if !self.is_primary || !window.is_window_active() { return div(); }
        let Some(state) = cx.try_global::<State>() else { return div(); };
        let Some(panel) = state.panel else { return div(); };
        if panel == Panel::Receipt {
            let version = state.receipt.as_ref().map_or_else(|| diagnostics::VERSION.to_owned(), |receipt| receipt.to_version.clone());
            let mut notes = release::current_notes();
            if notes.is_empty() && let Some(receipt) = &state.receipt {
                notes = release::display_notes(&release::update_notes(&receipt.notes), current());
            }
            return div().child(self.release_notes_card(
                "automatic-release-notes", &version, notes, window,
                |_, cx| { dismiss(cx, Panel::Receipt); cx.notify(); }, cx,
            ));
        }
        let version = state.available.as_ref().map_or_else(String::new, |r| r.version.clone());
        let version_badge = (!version.is_empty()).then(|| version.clone());
        let phase = &state.phase;
        let downloading = match phase {
            Phase::Downloading { shown_percent, .. } => Some((*shown_percent as f32 / 100.).clamp(0., 1.)),
            _ => None,
        };
        let button = match phase {
            Phase::Available | Phase::Staged { .. } => Some(text("立即更新", "立即更新", "Update now", "今すぐ更新")),
            Phase::Failed(_) if !version.is_empty() => Some(text("重试下载", "重試下載", "Retry download", "再ダウンロード")),
            _ => None,
        };
        let show_update = button.is_some() && state.owner.is_some();
        let (title, detail, notes) = match panel {
            Panel::Receipt => unreachable!(),
            Panel::Offer => {
                let detail = match phase {
                    Phase::Downloading { shown_percent, .. } =>
                        format!("{} {shown_percent}%", text("正在下载", "正在下載", "Downloading", "ダウンロード中")),
                    Phase::Staged { .. } => text("已下载。文件操作结束后安装。", "已下載。檔案操作結束後安裝。",
                        "Downloaded. Waiting for file operations.", "ダウンロード済み。ファイル操作の終了を待機中。").into(),
                    Phase::Starting | Phase::Installing { .. } => text("正在校验并准备安装…", "正在驗證並準備安裝…",
                        "Verifying and preparing to install…", "確認してインストールを準備中…").into(),
                    Phase::Failed(error) => error.clone(),
                    _ => String::new(),
                };
                (text("FilesMate 有新版本", "FilesMate 有新版本", "FilesMate update available", "FilesMate の新バージョン"),
                    detail, state.available.as_ref().map_or_else(String::new, |r| release::display_notes(&r.notes, current())))
            }
        };
        let theme = self.theme.read(cx).clone();
        let width = (f32::from(window.viewport_size().width) - 32.).clamp(220., 480.);
        let max_notes = (f32::from(window.viewport_size().height) * 0.42).clamp(68., 294.);
        let dismiss_label = if panel == Panel::Offer && show_update {
            text("稍后", "稍後", "Later", "後で")
        } else {
            text("关闭", "關閉", "Close", "閉じる")
        };
        let close = self.settings_button(897647, dismiss_label, true, move |_, cx| {
            dismiss(cx, panel);
            cx.notify();
        }, cx);
        let mut actions = div().flex().flex_wrap().justify_end().items_center().gap(px(theme.gap)).child(close);
        if let Some(button) = button.filter(|_| panel == Panel::Offer && show_update) {
            actions = actions.child(self.settings_primary_button(897648, button, true, |_, cx| {
                download(cx, Mode::Manual);
                cx.notify();
            }, cx));
        }
        let header = div().w_full().min_w_0().flex().items_center().gap(px(10.))
            .child(div().size(px(34.)).flex_none().rounded(px(9.))
                .bg(rgba((theme.accent << 8) | 0x16))
                .border_1().border_color(rgba((theme.accent << 8) | 0x2a))
                .flex().items_center().justify_center()
                .child(ui_style::glyph(crate::ui_catalog::Glyph::Refresh, 16., theme.accent)))
            .child(div().flex_1().min_w_0().flex().flex_col().gap(px(3.))
                .child(div().flex().items_center().flex_wrap().gap(px(6.))
                    .child(div().text_size(px(ui_style::Typography::SECTION)).font_weight(FontWeight::SEMIBOLD).child(title))
                    .when_some(version_badge, |d, v| d.child(
                        div().px(px(7.)).py(px(1.5)).rounded_full()
                            .bg(rgba((theme.accent << 8) | 0x16))
                            .font_family("Consolas").text_size(px((theme.details_font_size - 0.5).max(10.5)))
                            .font_weight(FontWeight::SEMIBOLD).text_color(rgb(theme.accent))
                            .child(v)
                    )))
                .when(!detail.is_empty(), |d| d.child(
                    div().whitespace_normal().text_size(px(theme.details_font_size))
                        .text_color(rgb(theme.muted)).child(detail)
                )));
        let body = crate::notification_card::surface(&theme, "software-update-card", width)
            .p(px((theme.gap * 1.75).max(14.))).gap(px((theme.gap * 1.1).max(9.)))
            .child(header)
            .when_some(downloading, |body, ratio| body.child(
                div().w_full().h(px(6.)).rounded_full().overflow_hidden()
                    .bg(rgba((theme.border << 8) | 0x85))
                    .child(div().h_full().w(relative(ratio)).rounded_full().bg(rgb(theme.accent)))
            ))
            .when(!notes.is_empty(), |body| body.child(
                div().id("software-update-notes").w_full().max_h(px(max_notes)).min_w_0().overflow_y_scroll()
                    .p(px(10.)).rounded(px(ui_style::CornerRadii::new(&theme).control))
                    .bg(ui_style::surface(&theme, theme.canvas))
                    .border_1().border_color(rgba((theme.border << 8) | 0x60))
                    .child(structured_notes_view(&notes, &theme))))
            .child(div().w_full().pt(px(2.)).child(actions));
        div().child(crate::notification_card::place(window, crate::notification_card::Position::Updates,
            ui_style::appear_menu("software-update-entry", body, &theme, true), 92))
    }
}
