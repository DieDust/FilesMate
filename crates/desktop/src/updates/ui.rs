use super::*;
use crate::{div, px, rgb, FontWeight, Window, AnyElement, Context, Div, ui_style};
use gpui::prelude::*;
use fm_settings::localization::{current, Language};

fn text(zh: &'static str, tw: &'static str, en: &'static str, ja: &'static str) -> &'static str {
    match current() { Language::ZhCn => zh, Language::ZhTw => tw, Language::En => en, Language::Ja => ja }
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
        let detail = match &state.phase {
            Phase::Idle => String::new(),
            Phase::Checking { .. } => text("正在检查 GitHub…", "正在檢查 GitHub…", "Checking GitHub…", "GitHub を確認中…").into(),
            Phase::Current => text("已是此通道的最新版本", "已是此通道的最新版本", "You're up to date on this channel", "このチャンネルの最新バージョンです").into(),
            Phase::Available => format!("{} {}", text("可更新到", "可更新至", "Available", "利用可能"), state.available.as_ref().map_or("", |r| r.version.as_str())),
            Phase::Downloading { shown_percent, .. } => format!("{} {shown_percent}%", text("正在下载", "正在下載", "Downloading", "ダウンロード中")),
            Phase::Staged { .. } => text("更新已下载，等待安装", "更新已下載，等待安裝", "Downloaded and ready to install", "ダウンロード済み、インストール待ち").into(),
            Phase::Starting | Phase::Installing { .. } => text("正在准备安装…", "正在準備安裝…", "Preparing to install…", "インストール準備中…").into(),
            Phase::Failed(error) => error.clone(),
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
        let mut body = div().w_full().min_w_0().flex().flex_col().gap(px(d.card_gap / 2.))
            .child(self.settings_note(&format!("{} {} · GitHub",
                text("当前版本", "目前版本", "Version", "現在のバージョン"), diagnostics::VERSION), cx))
            .when(!detail.is_empty(), |body| body.child(self.settings_note(&detail, cx)))
            .child(actions);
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
        self.settings_card("settings-software-update", fm_settings::localization::tr("软件更新"),
            width, body, cx).into_any_element()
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
        let phase = &state.phase;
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
                    _ => version,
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
        let body = crate::notification_card::surface(&theme, "software-update-card", width)
            .p(px(theme.gap * 1.7)).gap(px(theme.gap))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
            .child(div().whitespace_normal().text_color(rgb(theme.muted)).child(detail))
            .when(!notes.is_empty(), |body| body.child(
                div().id("software-update-notes").max_h(px(max_notes)).min_w_0().overflow_y_scroll()
                    .child(div().whitespace_normal().children(notes.lines().map(|line| {
                        div().min_h(px(12.)).child(line.to_owned())
                    })))))
            .child(actions);
        div().child(crate::notification_card::place(window, crate::notification_card::Position::Updates,
            ui_style::appear_menu("software-update-entry", body, &theme, true), 92))
    }
}
