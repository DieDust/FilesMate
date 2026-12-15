use super::*;
use crate::{div, px, relative, rgb, rgba, FontWeight, Window, AnyElement, Context, Div, ui_style};
use gpui::prelude::*;
use fm_settings::localization::{current, tr};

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
    let summary_badge_label = tr("版本概览");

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

fn download_ratio(phase: &Phase) -> Option<f32> {
    match phase {
        Phase::Downloading { shown_percent, .. } => Some(*shown_percent as f32 / 100.),
        _ => None,
    }
}

fn update_status(phase: &Phase) -> Option<(u8, String)> {
    match phase {
        Phase::Idle | Phase::Current | Phase::Available => None,
        Phase::Checking { .. } => Some((1, tr("正在连接 GitHub 检查更新…").into())),
        Phase::Downloading { shown_percent, .. } => Some((0, format!("{} {shown_percent}%", tr("正在下载更新")))),
        Phase::Staged { mode: Mode::Manual, .. } => Some((2, tr("更新已下载，文件操作结束后将自动安装。").into())),
        Phase::Staged { .. } => Some((2, tr("更新已下载，等待安装").into())),
        Phase::Starting | Phase::Installing { .. } => Some((0, tr("正在校验并准备安装…").into())),
        Phase::Failed(error) => Some((3, error.clone())),
    }
}

impl Browser {
    fn update_now_button(&self, id: u64, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = cx.global::<State>();
        let label = state.phase.manual_action(state.owner.is_some(), state.available.is_some())?;
        let version = state.available.as_ref()?.version.clone();
        Some(self.settings_primary_button(id, tr(label), true, move |_, cx| {
            // Another window can change the offer between drawing and activation.
            let state = cx.global::<State>();
            if state.available.as_ref().is_some_and(|r| r.version == version)
                && state.phase.manual_action(state.owner.is_some(), true) == Some(label) {
                download(cx, Mode::Manual);
                cx.notify();
            }
        }, cx))
    }

    pub(crate) fn render_update_settings(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let Some(state) = cx.try_global::<State>() else { return div().into_any_element(); };
        let prefs = policy(&self.preferences.read(cx).prefs);
        let owned = state.owner.is_some();
        let writable = self.preferences.read(cx).sidebar_writable();
        let has_log = release::has_current_notes() || state.receipt.is_some();
        let can_check = state.phase.can_check();
        let can_offer = state.available.is_some() && !matches!(state.phase, Phase::Checking { .. });
        let available_version = state.available.as_ref().filter(|_| can_offer).map(|r| {
            if r.version.starts_with('v') { r.version.clone() } else { format!("v{}", r.version) }
        });
        let current_version = format!("v{}", diagnostics::VERSION);
        let latest_status = match state.phase {
            Phase::Checking { .. } => Some(tr("检查中…")),
            Phase::Idle => Some(tr("尚未检查")),
            Phase::Failed(_) if !can_offer => Some(tr("检查失败")),
            _ => None,
        };
        let transient_note = update_status(&state.phase);
        let downloading = download_ratio(&state.phase);
        let d = self.settings_design(cx);
        let inner = (width - 2. * d.card_padding).max(0.);
        let mut actions = div().flex().min_w_0().max_w_full().items_center().flex_wrap()
            .gap(px(d.card_gap)).children(self.update_now_button(897649, cx));
        if can_offer {
            actions = actions.child(self.settings_button(897645, tr("新版详情"), true, |_, cx| {
                open_offer(cx);
                cx.notify();
            }, cx));
        }
        actions = actions.child(self.settings_button(897641, tr("检查更新"), can_check, |_, cx| {
            check(cx, true);
            cx.notify();
        }, cx));
        if has_log {
            actions = actions.child(self.settings_button(897646,
                tr("更新日志"), true, |_, cx| {
                    showcase_ui::reset_showcase(cx);
                    cx.global_mut::<State>().panel = Some(Panel::Receipt);
                    cx.notify();
                }, cx));
        }
        let theme = self.theme.read(cx).clone();
        let radii = ui_style::CornerRadii::new(&theme);
        let dark = ui_style::color_math::dark_surface(theme.canvas);
        let newer_green = if dark { 0x4fd18b } else { 0x18864b };
        let current_pill_ink = if can_offer { theme.danger } else { theme.text };
        let current_pill_bg: gpui::Hsla = if can_offer {
            rgba((theme.danger << 8) | 0x16).into()
        } else {
            ui_style::surface(&theme, theme.panel)
        };
        let current_pill_border = if can_offer {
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
        } else if let Some(status) = latest_status {
            (
                status.to_owned(),
                theme.muted,
                ui_style::surface(&theme, theme.panel),
                rgba((theme.border << 8) | 0x62),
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
                                    .child(version_label(tr("当前版本")))
                                    .child(version_pill(current_version, current_pill_ink, current_pill_bg, current_pill_border)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .flex_wrap()
                                    .gap(px(6.))
                                    .child(version_label(tr("最新版本")))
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
            .child(hero_banner)
            .when_some(downloading, |body, ratio| body.child(
                crate::notification_card::progress_meter(897649, Some(ratio), &theme, theme.accent)
            ));
        for (id, title, description, checked, enabled, field) in [
            (897642, tr("自动检查更新"), "",
                prefs.auto_check, writable, 0),
            (897644, tr("自动安装更新"),
                if owned {
                    tr("空闲时安装并重新打开 FilesMate")
                } else {
                    tr("使用安装版可在应用内更新")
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
        self.settings_card_with_icon("settings-software-update", tr("软件更新"),
            Some(crate::ui_catalog::Glyph::Refresh), width, body, cx).into_any_element()
    }

    pub(crate) fn render_update_popup(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        if !self.is_primary || !window.is_window_active() { return div(); }
        let Some(state) = cx.try_global::<State>() else { return div(); };
        let Some(panel) = state.panel else { return div(); };
        if panel == Panel::Receipt {
            let version = state.receipt.as_ref().map_or_else(|| diagnostics::VERSION.to_owned(), |receipt| receipt.to_version.clone());
            let mut notes = release::current_raw_section();
            if notes.is_empty() && let Some(receipt) = &state.receipt {
                notes = release::raw_section(&release::update_notes(&receipt.notes), current());
            }
            return div().child(self.release_notes_card(
                "automatic-release-notes", &version, notes, window,
                |_, cx| { dismiss(cx, Panel::Receipt); cx.notify(); }, cx,
            ));
        }
        let Some(release) = &state.available else { return div(); };
        let version_badge = release.version.clone();
        let phase = &state.phase;
        let downloading = download_ratio(phase);
        let title = tr("FilesMate 有新版本");
        let detail = update_status(phase).map_or_else(String::new, |(_, note)| note);
        let notes = release::raw_section(&release.notes, current());
        let theme = self.theme.read(cx).clone();
        let width = (f32::from(window.viewport_size().width) - 32.).clamp(220., 480.);
        let max_notes = (f32::from(window.viewport_size().height) * 0.42).clamp(68., 294.);
        let button = self.update_now_button(897648, cx);
        let dismiss_label = if button.is_some() { tr("稍后") } else { tr("关闭") };
        let close = self.settings_button(897647, dismiss_label, true, move |_, cx| {
            dismiss(cx, panel);
            cx.notify();
        }, cx);
        let actions = div().flex().flex_wrap().justify_end().items_center().gap(px(theme.gap))
            .child(close).children(button);
        let header = div().w_full().min_w_0().flex().items_center().gap(px(10.))
            .child(div().size(px(34.)).flex_none().rounded(px(9.))
                .bg(rgba((theme.accent << 8) | 0x16))
                .border_1().border_color(rgba((theme.accent << 8) | 0x2a))
                .flex().items_center().justify_center()
                .child(ui_style::glyph(crate::ui_catalog::Glyph::Refresh, 16., theme.accent)))
            .child(div().flex_1().min_w_0().flex().flex_col().gap(px(3.))
                .child(div().flex().items_center().flex_wrap().gap(px(6.))
                    .child(div().text_size(px(ui_style::Typography::SECTION)).font_weight(FontWeight::SEMIBOLD).child(title))
                    .child(
                        div().max_w_full().truncate().px(px(7.)).py(px(1.5)).rounded_full()
                            .bg(rgba((theme.accent << 8) | 0x16))
                            .font_family("Consolas").text_size(px((theme.details_font_size - 0.5).max(10.5)))
                            .font_weight(FontWeight::SEMIBOLD).text_color(rgb(theme.accent))
                            .child(version_badge)
                    ))
                .when(!detail.is_empty(), |d| d.child(
                    div().whitespace_normal().text_size(px(theme.details_font_size))
                        .text_color(rgb(theme.muted)).child(detail)
                )));
        let body = crate::notification_card::floating(&theme, "software-update-card", width)
            .child(header)
            .when_some(downloading, |body, ratio| body.child(
                crate::notification_card::progress_meter(897648, Some(ratio), &theme, theme.accent)
            ))
            .when(!notes.is_empty(), |body| body.child(
                div().id("software-update-notes").w_full().max_h(px(max_notes)).min_w_0().overflow_y_scroll()
                    .p(px(10.)).rounded(px(ui_style::CornerRadii::new(&theme).control))
                    .bg(ui_style::surface(&theme, theme.canvas))
                    .border_1().border_color(rgba((theme.border << 8) | 0x60))
                    .child(showcase_ui::compact_offer_highlights(&notes, &theme))))
            .child(div().w_full().pt(px(2.)).child(actions));
        div().child(crate::notification_card::place(window, crate::notification_card::Position::Updates,
            ui_style::appear_menu("software-update-entry", body, &theme, true), 92))
    }
}
