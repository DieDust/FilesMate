use super::*;
use crate::{
    native_search_runtime as runtime,
    settings_tab::{appearance::SettingsActionState, management::Action},
    ui_elided_label, ui_style,
};
use fm_index::native_filename_index::{
    LiveBuildMethod, LiveCheck, LiveJournalStage, LivePhase, NtfsIndexMode, RefreshPolicy,
};
use fm_platform_windows::accessibility::Role;
use fm_settings::localization::{format as localized, index_text, is_text, render, tr};
use std::path::Path;

const CONTROL: u64 = (1 << 44) + 77400;
const STORAGE_TITLE: u64 = CONTROL + 96;
const STORAGE_PATH: u64 = CONTROL + 97;
const STORAGE_USAGE: u64 = CONTROL + 98;
const REQUEST_NOTICE: u64 = CONTROL + 102;
const NTFS_SERVICE_BUTTON: u64 = CONTROL + 110;
const NTFS_SERVICE_STATUS: u64 = CONTROL + 111;
const NAS_ADD_BUTTON: u64 = CONTROL + 300;
const NAS_PICK_BUTTON: u64 = CONTROL + 301;
const NAS_MAP_BUTTON: u64 = CONTROL + 302;
const NAS_DRIVE_BASE: u64 = CONTROL + 320;
const NAS_POLICY_BASE: u64 = CONTROL + 400;
const EXCLUDE_ADD_BUTTON: u64 = CONTROL + 500;
const EXCLUDE_ITEM_BASE: u64 = CONTROL + 510;
const WHITELIST_ADD_BUTTON: u64 = CONTROL + 650;
const WHITELIST_ITEM_BASE: u64 = CONTROL + 660;
const AUTO_MUTED_WHITELIST_BASE: u64 = CONTROL + 800;
const AUTO_MUTED_EXCLUDE_BASE: u64 = CONTROL + 880;
const AUTO_MUTED_RESUME_BASE: u64 = CONTROL + 960;

#[derive(Clone, Copy)]
enum FolderChoice {
    Storage,
    Scope,
    NetworkScope,
    Exclude,
    Whitelist,
}

fn network_policy_key(policy: RefreshPolicy) -> &'static str {
    match policy {
        RefreshPolicy::NetworkManual => "仅手动 (零唤醒)",
        RefreshPolicy::NetworkHourly => "每 1 小时",
        RefreshPolicy::NetworkEvery6Hours => "每 6 小时 (推荐)",
        RefreshPolicy::NetworkDaily => "每天 1 次",
        RefreshPolicy::NetworkWatchPeriodic => "SMB 实时监听",
        RefreshPolicy::LocalRealtime => "实时更新",
    }
}

fn format_last_synced(ts_ms: Option<u64>) -> Option<String> {
    let ts = ts_ms?;
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_millis()).ok())?;
    let secs = now_ms.saturating_sub(ts) / 1000;
    if secs < 60 {
        Some(tr("刚刚同步").into())
    } else if secs < 3600 {
        Some(localized("{count} 分钟前同步", &[("count", (secs / 60).to_string())]))
    } else if secs < 86_400 {
        Some(localized("{count} 小时前同步", &[("count", (secs / 3600).to_string())]))
    } else {
        Some(localized("{count} 天前同步", &[("count", (secs / 86_400).to_string())]))
    }
}

fn same_path(a: &Path, b: &Path) -> bool {
    runtime::contains(a, b) && runtime::contains(b, a)
}

fn display(path: &Path) -> String {
    crate::ui_elided_label::directory_label::display(&path.to_string_lossy())
}

#[derive(Clone, Copy)]
enum TotalUsage {
    Reading,
    Unknown,
    AtLeast(u64),
    Exact(u64),
}

impl TotalUsage {
    fn label(self) -> String {
        match self {
            Self::Reading => tr("正在读取索引占用…").into(),
            Self::Unknown => tr("大小未知").into(),
            Self::AtLeast(bytes) => localized("至少 {size}", &[("size", crate::columns::format_size(bytes))]),
            Self::Exact(bytes) => crate::columns::format_size(bytes),
        }
    }

    fn visible_logical(self, allocated: &str) -> Option<String> {
        if matches!(self, Self::Exact(_) | Self::AtLeast(_)) {
            let label = self.label();
            return (label != allocated).then_some(label);
        }
        None
    }
}

fn total_usage(view: &runtime::View, bytes_for: impl Fn(&runtime::Source) -> Option<u64>) -> TotalUsage {
    if !view.started { return TotalUsage::Reading; }
    if view.sources.is_empty() && (!view.roots.is_empty() || view.error.is_some()) {
        return TotalUsage::Unknown;
    }
    let mut unreadable = false;
    let sum = view.sources.iter().try_fold(0u64, |sum, source| {
        if let Some(bytes) = bytes_for(source) {
            sum.checked_add(bytes)
        } else {
            unreadable = true;
            Some(sum)
        }
    });
    match sum {
        Some(0) if unreadable => TotalUsage::Unknown,
        Some(bytes) if unreadable => TotalUsage::AtLeast(bytes),
        Some(bytes) => TotalUsage::Exact(bytes),
        None => TotalUsage::Unknown,
    }
}

fn format_count_commas(value: u64) -> String {
    let raw = value.to_string();
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len() + raw.len() / 3);
    for (idx, &b) in bytes.iter().enumerate() {
        if idx > 0 && (bytes.len() - idx) % 3 == 0 {
            out.push(',');
        }
        out.push(b as char);
    }
    out
}

fn source_usage(source: &runtime::Source, scanning: bool) -> String {
    let allocated = source.storage_allocated_bytes;
    let logical = source.storage_bytes;
    if allocated == Some(0) && logical == Some(0) && !source.ready && !scanning {
        return tr("未建立").into();
    }
    let allocated_size = allocated.map(crate::columns::format_size);
    let allocation_label = allocated_size.as_ref().map_or_else(
        || tr("磁盘占用未知").into(),
        |size| localized("磁盘占用 {size}", &[("size", size.clone())]),
    );
    let logical = logical.map_or(TotalUsage::Unknown, TotalUsage::Exact);
    if let Some(size) = logical.visible_logical(allocated_size.as_deref().unwrap_or_default()) {
        let logical_label = localized("逻辑大小 {size}", &[("size", size)]);
        format!("{allocation_label} · {logical_label}")
    } else {
        allocation_label
    }
}

impl Browser {
    pub(crate) fn render_native_index_locations(&self, width: f32, frame: &semantic::Frame,
        window: &Window, cx: &mut Context<Self>) -> AnyElement {
        self.index_location_controls(width, frame, window, None, cx)
    }

    pub(crate) fn index_location_controls(&self, width: f32, frame: &semantic::Frame, window: &Window,
        setup: Option<Entity<crate::settings_tab::appearance::SettingsUi>>, cx: &mut Context<Self>) -> AnyElement {
        let show_details = setup.as_ref().is_none_or(|page| page.read(cx).setup_index_details);
        let view = runtime::status();
        let d = self.settings_design(cx);
        let writable = view.started && self.index_management.picker.is_none()
            && self.preferences.read(cx).sidebar_writable();
        let choose_scope = self.settings_button(CONTROL + 1, tr("添加文件夹…"), writable,
            |host, cx| host.choose_native_index_folder(FolderChoice::Scope, cx), cx);
        let scope = div().w(px(width)).max_w_full().min_w_0().flex_none()
            .flex().flex_wrap().items_center().gap(px(d.card_gap / 2.))
            .child(self.settings_subtitle(tr("搜索范围"), cx).mr(px(d.card_gap / 2.)).flex_none())
            .children(view.drives.iter().enumerate().map(|(index, drive)| {
                let checked = view.roots.iter().any(|path| same_path(path, drive));
                let path = drive.clone();
                self.settings_available_choice(CONTROL + 2 + index as u64, &display(drive), checked, writable,
                    move |host, cx| host.update_native_scope(path.clone(), !checked, cx), cx)
            }))
            .child(choose_scope);
        let notice = render(&self.index_management.notice);
        let status = if !view.started { tr("正在读取已连接磁盘…") }
            else if view.roots.is_empty() { tr("请选择要搜索的磁盘或文件夹。") }
            else { "" };

        let allocation = total_usage(&view, |source| source.storage_allocated_bytes);
        let allocated = allocation.label();
        let location = show_details.then(|| {
            let change_label = tr("更改位置");
            let change_width = self.settings_management_button_width(change_label, Action::Secondary, window, cx);
            let choose_location = self.settings_management_button(CONTROL, change_label, Action::Secondary, writable,
                |host, cx| host.choose_native_index_folder(FolderChoice::Storage, cx), cx);
            let open_label = tr("打开索引目录");
            let open_width = self.settings_management_button_width(open_label, Action::Secondary, window, cx);
            let open_location = self.settings_management_button(CONTROL + 99, open_label, Action::Secondary,
                view.started && view.location.is_some(), |host, cx| {
                    if let Some(path) = runtime::status().location { host.open_index_directory(path, cx); }
                }, cx);
            let logical = total_usage(&view, |source| source.storage_bytes);
            let mut usage = match allocation {
                TotalUsage::Reading => allocated.clone(),
                TotalUsage::Unknown => tr("磁盘占用未知").to_owned(),
                _ => format!("{} {allocated}", tr("当前索引占用")),
            };
            if let Some(logical) = logical.visible_logical(&allocated) {
                usage.push_str(&format!(" · {} {logical}", tr("文件逻辑大小")));
            }
            let title = tr("索引保存位置");
            let address = div().w_full().min_w_0().flex_none().flex().flex_col().gap(px(2.))
                .child(semantic::element(self.settings_subtitle(title, cx).w_full().flex_none(),
                    STORAGE_TITLE, 1, Role::Label, title, None, None, frame))
                .children(view.location.as_deref().map(|path| {
                    let path = display(path);
                    semantic::element(self.native_index_path("native-index-storage-path", path.clone(), true, cx),
                        STORAGE_PATH, 1, Role::Label, path, None, None, frame)
                }));
            // The measured header reserves a stable text lane for the path and usage.
            let summary_theme = self.theme.read(cx).clone();
            let usage_row = self.settings_note(&usage, cx).id("native-index-usage")
                .w_full().min_w_0().flex_none().overflow_hidden()
                .tooltip(move |_, cx| cx.new(|_| ui_style::Hint {
                    text: tr("合计包含当前保存位置所选索引的主库、WAL、SHM 和回滚日志。").to_owned(),
                    theme: summary_theme.clone(),
                }).into());
            let usage = semantic::element(usage_row, STORAGE_USAGE, 1, Role::Label, usage, None, None, frame);
            self.settings_management_header(width, address.child(usage),
                vec![(open_width, open_location), (change_width, choose_location)], cx)
        });
        let kpi_theme = self.theme.read(cx).clone();
        let kpi_radii = ui_style::CornerRadii::new(&kpi_theme);
        let total_entries: u64 = view.sources.iter().filter_map(|s| s.indexed_entries).sum();
        let ready_count = view.sources.iter().filter(|s| s.ready).count();
        let watching_count = view.sources.iter().filter(|s| s.ready && s.watching).count();
        let entries_value = if !view.started {
            "—".to_owned()
        } else if total_entries > 0 {
            format_count_commas(total_entries)
        } else if view.sources.iter().any(|s| matches!(s.phase, LivePhase::Enumerating | LivePhase::Finalizing)) {
            tr("扫描中…").to_owned()
        } else {
            "0".to_owned()
        };
        let entries_sub = if watching_count > 0 {
            tr("已就绪 · 实时可检索")
        } else if ready_count > 0 {
            tr("已就绪 · 定期校对")
        } else {
            tr("等待建立索引")
        };
        let scope_total = view.drives.len().max(view.roots.len()) + view.network_roots.len();
        let scope_active = view.roots.len() + view.network_roots.len();
        let scope_value = format!("{scope_active} / {scope_total}");
        let scope_sub = if !view.network_roots.is_empty() {
            tr("本地实时 + NAS 缓存索引")
        } else if watching_count > 0 {
            tr("磁盘变更实时同步")
        } else if !view.roots.is_empty() {
            tr("已选监控范围")
        } else {
            tr("尚未选择目录")
        };
        let kpi_tile = |icon: crate::ui_catalog::Glyph, title: &str, val: String, sub: &str, tint: u32| {
            div()
                .flex_1()
                .min_w(px(140.))
                .px(px(12.))
                .py(px(10.))
                .rounded(px(kpi_radii.control))
                .border_1()
                .border_color(rgb(ui_style::blend(kpi_theme.border, kpi_theme.panel, 0.56)))
                .bg(ui_style::surface(&kpi_theme, kpi_theme.canvas))
                .flex()
                .flex_col()
                .gap(px(5.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .child(
                            div()
                                .size(px(22.))
                                .flex_none()
                                .rounded(px(kpi_radii.row))
                                .bg(rgba((tint << 8) | 0x18))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(ui_style::glyph(icon, 12., tint)),
                        )
                        .child(
                            div()
                                .text_size(px((kpi_theme.details_font_size - 0.5).max(11.5)))
                                .text_color(rgb(kpi_theme.muted))
                                .child(title.to_owned()),
                        ),
                )
                .child(
                    div()
                        .font_family("Consolas")
                        .text_size(px(17.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .line_height(relative(1.15))
                        .text_color(rgb(kpi_theme.text))
                        .child(val),
                )
                .child(
                    div()
                        .text_size(px((kpi_theme.details_font_size - 1.).max(11.)))
                        .text_color(rgb(kpi_theme.muted))
                        .child(sub.to_owned()),
                )
        };
        let kpi_strip = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_wrap()
            .gap(px(8.))
            .child(kpi_tile(
                crate::ui_catalog::Glyph::Search,
                tr("已索引条目"),
                entries_value,
                entries_sub,
                kpi_theme.accent,
            ))
            .child(kpi_tile(
                crate::ui_catalog::Glyph::Folder,
                tr("索引磁盘占用"),
                allocated.clone(),
                tr("含主库与变更日志"),
                0x2b8a78,
            ))
            .child(kpi_tile(
                crate::ui_catalog::Glyph::Refresh,
                tr("监控范围"),
                scope_value,
                scope_sub,
                0x7c5fd4,
            ));
        let ntfs_card = self.render_ntfs_service_card(width, &view, frame, window, cx);
        let body = div().w(px(width)).max_w_full().min_w_0().flex_none().flex().flex_col().gap(px(d.card_gap * 0.75));
        // Put the actual search scope first during setup. Keep the settings page's order.
        let body = if let Some(page) = setup {
            let toggle = self.settings_available_choice(CONTROL+112, tr("setup.index_options"), show_details, true,
                move |host, cx| {
                    page.update(cx, |ui, cx| { ui.setup_index_details = !ui.setup_index_details; cx.notify(); });
                    host.accessibility_epoch += 1;
                    cx.notify();
                },cx);
            body.child(scope).child(kpi_strip).child(ntfs_card).child(toggle).children(location)
        } else {
            body.child(kpi_strip).child(ntfs_card).children(location)
                .child(self.settings_divider(cx)).child(scope)
        };
        body.when(show_details, |body| body.child(self.settings_divider(cx))
                .child(self.render_noise_control_section(width, &view, writable, cx))
                .child(self.settings_divider(cx))
                .child(self.render_nas_index_section(width, &view, writable, cx)))
            .when(!status.is_empty() && view.network_roots.is_empty(), |body| body.child(self.settings_note(status, cx)))
            .children(view.error.as_deref().map(|error| self.settings_note(&render(&index_text(error)), cx)))
            .when(!view.sources.is_empty(), |body| body.child(self.settings_divider(cx))
                .child(self.settings_subtitle(tr("索引状态"), cx)))
            .when(!notice.is_empty() && !is_text("读取状态后可管理登记根", &notice),
                |body| body.child(semantic::element(self.settings_note(&notice, cx),
                    REQUEST_NOTICE, 1, Role::Label, notice.clone(), None, None, frame)))
            .children(view.sources.iter().enumerate().map(|(index, source)| {
                let custom = source.network
                    || !view.drives.iter().any(|drive| same_path(drive, &source.root));
                self.render_native_index_source(index, source, custom, writable, width, frame, window, cx)
            }))
            .into_any_element()
    }

    /// One-time, non-blocking inline banner shown to new or upgrading users when
    /// whole-drive local indexing is active and the optional read-only NTFS service
    /// is bundled beside the executable but not yet installed.
    pub(crate) fn render_ntfs_first_run_banner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        const PROMPTED_KEY: &str = "ntfs_service_prompted_v1";
        if !self.is_primary || self.is_picker() || !runtime::enabled() {
            return None;
        }
        {
            let store = self.preferences.read(cx);
            if !store.sidebar_writable() {
                return None;
            }
            if store
                .prefs
                .extensions
                .get(PROMPTED_KEY)
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
            {
                return None;
            }
        }
        let view = runtime::status();
        if !view.started {
            return None;
        }
        if !matches!(
            view.ntfs_service.mode,
            runtime::NtfsServiceMode::NotInstalled | runtime::NtfsServiceMode::Stopped
        ) {
            return None;
        }
        // Only offer NTFS MFT/USN acceleration when at least one whole local drive is indexed
        // (avoids cluttering folder-only setups and automated folder-fixture smoke tests).
        let indexes_whole_drive = view
            .roots
            .iter()
            .any(|root| view.drives.iter().any(|drive| same_path(root, drive)));
        if !indexes_whole_drive {
            return None;
        }
        if fm_platform_windows::ntfs_service::locate_service_executable().is_err() {
            return None;
        }

        let t = self.theme.read(cx).clone();
        let radii = ui_style::CornerRadii::new(&t);
        let busy = view.ntfs_service.busy;

        Some(
            div()
                .id("ntfs-first-run-banner")
                .w_full()
                .min_w_0()
                .flex_none()
                .px(px(12.))
                .pt(px(6.))
                .pb(px(2.))
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(px(radii.control))
                        .border_1()
                        .border_color(rgba((t.accent << 8) | 0x48))
                        .bg(rgba((t.accent << 8) | 0x12))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(6.))
                                .child(div().size(px(7.)).flex_none().rounded_full().bg(rgb(t.accent)))
                                .child(
                                    div()
                                        .flex_none()
                                        .whitespace_nowrap()
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(t.text))
                                        .child(tr("需要授权启用 NTFS 极速索引服务")),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(200.))
                                        .text_size(px(12.))
                                        .text_color(rgb(t.muted))
                                        .child(tr("授权后可加快全盘索引，并随 NTFS 变更实时更新。")),
                                ),
                        )
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .id("ntfs-banner-enable")
                                        .px(px(10.))
                                        .py(px(5.))
                                        .rounded(px(radii.control))
                                        .bg(rgb(t.accent))
                                        .text_size(px(12.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(t.on_accent))
                                        .whitespace_nowrap()
                                        .when(!busy, |el| {
                                            el.cursor_pointer().on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|host, _, _, cx| {
                                                    host.mark_ntfs_prompted(cx);
                                                    let res = runtime::enable_ntfs_service(host.native_handle);
                                                    host.show_native_index_result(res, cx);
                                                }),
                                            )
                                        })
                                        .child(tr(if busy { "正在授权安装…" } else { "一键授权并建立索引" })),
                                )
                                .child(
                                    div()
                                        .id("ntfs-banner-dismiss")
                                        .px(px(9.))
                                        .py(px(5.))
                                        .rounded(px(radii.control))
                                        .border_1()
                                        .border_color(rgb(ui_style::blend(t.border, t.panel, 0.5)))
                                        .bg(ui_style::surface(&t, t.canvas))
                                        .text_size(px(12.))
                                        .text_color(rgb(t.muted))
                                        .whitespace_nowrap()
                                        .cursor_pointer()
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|host, _, _, cx| {
                                                host.mark_ntfs_prompted(cx);
                                                cx.notify();
                                            }),
                                        )
                                        .child(tr("稍后")),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }

    fn mark_ntfs_prompted(&mut self, cx: &mut Context<Self>) {
        self.preferences.update(cx, |state, cx| {
            state.change(
                |prefs| {
                    prefs.extensions.insert(
                        "ntfs_service_prompted_v1".into(),
                        serde_json::Value::Bool(true),
                    );
                },
                cx,
            );
        });
    }

    fn render_ntfs_service_card(
        &self,
        width: f32,
        view: &runtime::View,
        frame: &semantic::Frame,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let d = self.settings_design(cx);
        let theme = self.theme.read(cx).clone();
        let radii = ui_style::CornerRadii::new(&theme);
        let svc = &view.ntfs_service;
        let (badge_text, badge_color, dot_color, btn_label, enable_action) = match svc.mode {
            runtime::NtfsServiceMode::DirectAdmin => (
                tr("管理员直连 · MFT + USN 极速模式"),
                0x16a34a_u32,
                0x16a34a_u32,
                None,
                false,
            ),
            runtime::NtfsServiceMode::Running => (
                tr("极速服务运行中 · MFT 快速建库 + USN 实时同步"),
                0x16a34a_u32,
                0x16a34a_u32,
                Some(tr("停用并卸载服务")),
                false,
            ),
            runtime::NtfsServiceMode::Stopped => (
                tr("服务已停止 · 请启动以恢复全盘索引"),
                0xc88a1e_u32,
                0xc88a1e_u32,
                Some(tr("启动极速服务")),
                true,
            ),
            runtime::NtfsServiceMode::NotInstalled => (
                tr("等待授权启用 · 全盘 MFT 快速建库 + USN 实时同步"),
                0xc88a1e_u32,
                0xc88a1e_u32,
                Some(tr("一键授权并建立索引")),
                true,
            ),
        };
        let active_btn_label = if svc.busy {
            Some(tr("正在配置服务…"))
        } else {
            btn_label
        };
        let action_width = active_btn_label
            .map(|label| {
                let kind = if enable_action && !svc.busy {
                    Action::Primary
                } else {
                    Action::Secondary
                };
                self.settings_management_button_width(label, kind, window, cx)
            })
            .unwrap_or(0.);
        let card_inner = (width - 26.).max(0.);
        let layout = d.content_row(card_inner, action_width);

        let desc = tr("通过只读服务从 MFT 建立全盘索引，并用 USN 日志实时更新。文件变更合并后再写入磁盘。");
        let header_row = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(div().size(px(7.)).flex_none().rounded_full().bg(rgb(dot_color)))
            .child(self.settings_subtitle(tr("NTFS 极速索引引擎"), cx).flex_none().whitespace_nowrap())
            .child(
                div()
                    .flex_none()
                    .whitespace_nowrap()
                    .px(px(6.5))
                    .py(px(1.5))
                    .rounded(px(99.))
                    .bg(rgba((badge_color << 8) | 0x1c))
                    .text_size(px(10.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(badge_color))
                    .child(badge_text),
            );
        let text_col = div().flex_1().min_w_0().child(semantic::element(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(5.))
                .child(header_row)
                .child(self.settings_note(desc, cx).w_full().min_w_0())
                .children(svc.error.as_ref().map(|err| {
                    self.settings_note(&render(&index_text(err)), cx)
                        .w_full()
                        .min_w_0()
                        .text_color(rgb(theme.danger))
                })),
            NTFS_SERVICE_STATUS,
            1,
            Role::Label,
            localized("NTFS 极速索引引擎 · {status}", &[("status", badge_text.to_owned())]),
            None,
            None,
            frame,
        ));
        let action_btn = active_btn_label.map(|label| {
            let kind = if enable_action && !svc.busy {
                Action::Primary
            } else {
                Action::Secondary
            };
            self.settings_management_button(
                NTFS_SERVICE_BUTTON,
                label,
                kind,
                !svc.busy,
                move |host, cx| {
                    let hwnd = host.native_handle;
                    let res = if enable_action {
                        runtime::enable_ntfs_service(hwnd)
                    } else {
                        runtime::disable_ntfs_service(hwnd)
                    };
                    host.show_native_index_result(res, cx);
                },
                cx,
            )
        });
        div()
            .id("settings-ntfs-engine-card")
            .w_full()
            .min_w_0()
            .flex_none()
            .px(px(12.))
            .py(px(10.))
            .rounded(px(radii.control))
            .border_1()
            .border_color(rgb(ui_style::blend(theme.border, theme.panel, 0.56)))
            .bg(ui_style::surface(&theme, theme.canvas))
            .flex()
            .gap(px(if layout.stacked { d.card_gap / 2. } else { layout.gap }))
            .when(layout.stacked, |row| row.flex_col())
            .when(!layout.stacked, |row| row.items_center())
            .child(text_col)
            .when_some(action_btn, |row, btn| {
                row.child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .when(!layout.stacked, |box_| box_.justify_end())
                        .child(btn),
                )
            })
            .into_any_element()
    }

    fn render_noise_control_section(
        &self,
        width: f32,
        view: &runtime::View,
        writable: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let d = self.settings_design(cx);
        let t = self.theme.read(cx).clone();
        let radii = ui_style::CornerRadii::new(&t);

        let header = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .size(px(22.))
                    .flex_none()
                    .rounded(px(radii.row))
                    .bg(rgba(0x16a34a20))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(ui_style::glyph(crate::ui_catalog::Glyph::Shield, 12.5, 0x16a34a)),
            )
            .child(self.settings_subtitle(tr("排除目录与高频降噪"), cx))
            .child(
                div()
                    .px(px(6.))
                    .py(px(1.5))
                    .rounded(px(99.))
                    .bg(rgba(0x16a34a1c))
                    .text_size(px(10.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(0x16a34a))
                    .child(tr("自动暂停追踪 · 支持白名单")),
            );

        let desc = self.settings_note(
            tr("某个子目录连续 60 秒高频改写时会自动暂缓追踪以防高 CPU 与反复写盘，安静 5 分钟后自动恢复并补扫。可自定义永久排除，或加入白名单确保始终实时追踪。"),
            cx,
        );

        let auto_muted: Vec<(PathBuf, PathBuf)> = view
            .sources
            .iter()
            .flat_map(|source| {
                source
                    .auto_muted_dirs
                    .iter()
                    .map(|dir| (source.root.clone(), dir.clone()))
            })
            .take(64)
            .collect();

        let compact_action = |id: u64,
                              label: &str,
                              tint: Option<u32>,
                              enabled: bool,
                              action: Box<dyn Fn(&mut Self, &mut Context<Self>) + 'static>,
                              cx: &mut Context<Self>| {
            let fg = tint.unwrap_or(t.text);
            let border = tint
                .map(|c| rgba((c << 8) | 0x48))
                .unwrap_or_else(|| rgb(ui_style::blend(t.border, t.panel, 0.56)).into());
            let fill = tint
                .map(|c| rgba((c << 8) | 0x14))
                .unwrap_or_else(|| ui_style::surface(&t, t.raised).into());
            let body = div()
                .flex_none()
                .whitespace_nowrap()
                .px(px(8.))
                .py(px(3.))
                .rounded(px(radii.control.min(6.)))
                .border_1()
                .border_color(border)
                .bg(fill)
                .text_size(px((d.description + 0.5).max(11.5)))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(fg))
                .child(label.to_owned());
            self.settings_visual_action(
                id,
                label,
                Role::Button,
                SettingsActionState::Checked(false),
                enabled,
                body,
                move |host, cx| action(host, cx),
                cx,
            )
        };

        let auto_muted_card = if auto_muted.is_empty() {
            None
        } else {
            let mut rows = div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(6.));
            for (idx, (root, dir)) in auto_muted.iter().enumerate() {
                let path_text = display(dir);
                let wl_root = root.clone();
                let wl_dir = dir.clone();
                let ex_dir = dir.clone();
                let rs_root = root.clone();
                let rs_dir = dir.clone();
                let wl_btn = compact_action(
                    AUTO_MUTED_WHITELIST_BASE + idx as u64,
                    tr("加入白名单"),
                    Some(0x16a34a),
                    writable,
                    Box::new(move |host, cx| {
                        host.update_native_whitelist_path(wl_dir.clone(), true, cx);
                        let _ = runtime::unmute_dir(wl_root.clone(), wl_dir.clone());
                    }),
                    cx,
                );
                let ex_btn = compact_action(
                    AUTO_MUTED_EXCLUDE_BASE + idx as u64,
                    tr("永久排除"),
                    Some(0xc88a1e),
                    writable,
                    Box::new(move |host, cx| {
                        host.update_native_excluded_path(ex_dir.clone(), true, cx);
                    }),
                    cx,
                );
                let rs_btn = compact_action(
                    AUTO_MUTED_RESUME_BASE + idx as u64,
                    tr("恢复追踪"),
                    None,
                    writable,
                    Box::new(move |host, cx| {
                        host.show_native_index_result(
                            runtime::unmute_dir(rs_root.clone(), rs_dir.clone()),
                            cx,
                        );
                    }),
                    cx,
                );
                rows = rows.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(180.))
                                .child(self.native_index_path(
                                    ("native-auto-muted-dir", idx as u64),
                                    path_text,
                                    false,
                                    cx,
                                )),
                        )
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(5.))
                                .child(wl_btn)
                                .child(ex_btn)
                                .child(rs_btn),
                        ),
                );
            }
            Some(
                div()
                    .id("settings-auto-muted-dirs")
                    .w_full()
                    .min_w_0()
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(radii.control))
                    .border_1()
                    .border_color(rgba(0xc88a1e44))
                    .bg(rgba(0xc88a1e10))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(div().size(px(6.)).flex_none().rounded_full().bg(rgb(0xc88a1e)))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(0xc88a1e))
                                    .child(localized("已自动暂停追踪的目录（{count}）", &[("count", auto_muted.len().to_string())])),
                            ),
                    )
                    .child(rows),
            )
        };

        let render_path_chip = |id: u64,
                                path: &Path,
                                remove_prefix: &str,
                                accent_tint: Option<u32>,
                                action: Box<dyn Fn(&mut Self, &mut Context<Self>) + 'static>,
                                cx: &mut Context<Self>| {
            let label_text = display(path);
            let full_tooltip = label_text.clone();
            let hint_theme = t.clone();
            let border = accent_tint
                .map(|c| rgba((c << 8) | 0x44))
                .unwrap_or_else(|| rgb(ui_style::blend(t.border, t.panel, 0.56)).into());
            let fill = accent_tint
                .map(|c| rgba((c << 8) | 0x12))
                .unwrap_or_else(|| ui_style::surface(&t, t.canvas).into());
            let text_color = accent_tint.unwrap_or(t.text);
            let body = div()
                .min_h(px((d.control_height - 4.).max(26.)))
                .max_w_full()
                .min_w_0()
                .px(px(9.))
                .py(px(3.))
                .rounded(px(radii.control.min(8.)))
                .border_1()
                .border_color(border)
                .bg(fill)
                .flex()
                .items_center()
                .gap(px(6.))
                .when_some(accent_tint, |chip, c| {
                    chip.child(ui_style::glyph(crate::ui_catalog::Glyph::Shield, 11.5, c))
                })
                .child(
                    div()
                        .min_w_0()
                        .text_size(px(d.description.max(12.)))
                        .text_color(rgb(text_color))
                        .child(label_text.clone()),
                )
                .child(ui_style::glyph(crate::ui_catalog::Glyph::Close, 10.5, t.muted));
            let accessible = format!("{remove_prefix} {label_text}");
            let button = self.settings_visual_action(
                id,
                &accessible,
                Role::Button,
                SettingsActionState::Checked(false),
                writable,
                body,
                move |host, cx| action(host, cx),
                cx,
            );
            div()
                .id(("native-filter-chip", id))
                .max_w_full()
                .min_w_0()
                .child(button)
                .tooltip(move |_, cx| {
                    cx.new(|_| ui_style::Hint {
                        text: localized("点击移除：{path}", &[("path", full_tooltip.clone())]),
                        theme: hint_theme.clone(),
                    })
                    .into()
                })
                .into_any_element()
        };

        let add_exclude = self.settings_button(
            EXCLUDE_ADD_BUTTON,
            tr("添加排除文件夹…"),
            writable,
            |host, cx| host.choose_native_index_folder(FolderChoice::Exclude, cx),
            cx,
        );
        let excluded_row = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(d.card_gap / 2.))
            .child(self.settings_note(tr("排除目录："), cx).flex_none())
            .children(view.excluded_paths.iter().enumerate().take(128).map(|(idx, path)| {
                let remove_path = path.clone();
                render_path_chip(
                    EXCLUDE_ITEM_BASE + idx as u64,
                    path,
                    tr("移除排除目录"),
                    None,
                    Box::new(move |host, cx| {
                        host.update_native_excluded_path(remove_path.clone(), false, cx);
                    }),
                    cx,
                )
            }))
            .child(add_exclude);

        let add_whitelist = self.settings_button(
            WHITELIST_ADD_BUTTON,
            tr("添加白名单文件夹…"),
            writable,
            |host, cx| host.choose_native_index_folder(FolderChoice::Whitelist, cx),
            cx,
        );
        let whitelist_row = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(d.card_gap / 2.))
            .child(self.settings_note(tr("追踪白名单："), cx).flex_none())
            .children(view.whitelist_paths.iter().enumerate().take(128).map(|(idx, path)| {
                let remove_path = path.clone();
                render_path_chip(
                    WHITELIST_ITEM_BASE + idx as u64,
                    path,
                    tr("移除白名单目录"),
                    Some(0x16a34a),
                    Box::new(move |host, cx| {
                        host.update_native_whitelist_path(remove_path.clone(), false, cx);
                    }),
                    cx,
                )
            }))
            .child(add_whitelist);

        div()
            .id("settings-noise-control")
            .w(px(width))
            .max_w_full()
            .min_w_0()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(d.card_gap * 0.55))
            .child(header)
            .child(desc)
            .children(auto_muted_card)
            .child(excluded_row)
            .child(whitelist_row)
            .into_any_element()
    }

    fn render_nas_index_section(
        &self,
        width: f32,
        view: &runtime::View,
        writable: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let d = self.settings_design(cx);
        let t = self.theme.read(cx).clone();
        let radii = ui_style::CornerRadii::new(&t);
        let unc_input = self.nas_index_path.clone();

        let header = div()
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .size(px(22.))
                    .flex_none()
                    .rounded(px(radii.row))
                    .bg(rgba(0x0ea5e922))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(ui_style::glyph(crate::ui_catalog::Glyph::Globe, 12.5, 0x0ea5e9)),
            )
            .child(self.settings_subtitle(tr("NAS 与网络共享索引"), cx))
            .child(
                div()
                    .px(px(6.))
                    .py(px(1.5))
                    .rounded(px(99.))
                    .bg(rgba(0x0ea5e91c))
                    .text_size(px(10.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(0x0ea5e9))
                    .child(tr("SMB / 映射盘 · 离线秒搜")),
            );

        let desc = self.settings_note(
            tr("搜索读取本地索引缓存。支持保留离线快照、定时刷新或手动刷新，减少唤醒 NAS 硬盘的次数。"),
            cx,
        );

        let mapped_row = if !view.network_drives.is_empty() {
            Some(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(d.card_gap / 2.))
                    .child(self.settings_note(tr("已映射网络盘："), cx).flex_none())
                    .children(view.network_drives.iter().enumerate().map(|(idx, drive)| {
                        let checked = view
                            .network_roots
                            .iter()
                            .any(|cfg| same_path(&cfg.path, &drive.root));
                        let path = drive.root.clone();
                        let label = match &drive.unc {
                            Some(unc) if !drive.connected => {
                                format!("{} ({unc} · {})", display(&drive.root), tr("离线"))
                            }
                            Some(unc) => format!("{} ({unc})", display(&drive.root)),
                            None if !drive.connected => format!("{} ({})", display(&drive.root), tr("离线")),
                            None => display(&drive.root),
                        };
                        self.settings_available_choice(
                            NAS_DRIVE_BASE + idx as u64,
                            &label,
                            checked,
                            writable,
                            move |host, cx| host.update_network_scope(path.clone(), !checked, cx),
                            cx,
                        )
                    })),
            )
        } else {
            None
        };

        let add_btn = self.settings_button(
            NAS_ADD_BUTTON,
            tr("添加 NAS 路径"),
            writable,
            |host, cx| host.add_nas_unc_from_input(cx),
            cx,
        );
        let pick_btn = self.settings_button(
            NAS_PICK_BUTTON,
            tr("选择网络文件夹…"),
            writable,
            |host, cx| host.choose_native_index_folder(FolderChoice::NetworkScope, cx),
            cx,
        );
        use crate::workspace_policy::home::network;
        let map_btn = self.settings_button(
            NAS_MAP_BUTTON,
            network::map_label(),
            true,
            |host, cx| network::open_map_dialog(host.native_handle, cx.weak_entity(), cx),
            cx,
        );
        let unc_row = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(d.card_gap / 2.))
            .child(div().flex_1().min_w(px(210.)).child(unc_input))
            .child(add_btn)
            .child(pick_btn)
            .child(map_btn);

        div()
            .id("settings-nas-index")
            .w(px(width))
            .max_w_full()
            .min_w_0()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(d.card_gap * 0.55))
            .child(header)
            .child(desc)
            .children(mapped_row)
            .child(unc_row)
            .into_any_element()
    }

    fn native_index_path(&self, id: impl Into<ElementId>, path: String, muted: bool, cx: &App) -> Stateful<Div> {
        let t = self.theme.read(cx).clone();
        let d = self.settings_design(cx);
        let size = if muted { d.description } else { d.field };
        div().id(id).w_full().min_w_0().flex_none().overflow_hidden().line_height(relative(1.4))
            .text_color(rgb(if muted { t.muted } else { t.text }))
            .font_weight(if muted { FontWeight::NORMAL } else { FontWeight::MEDIUM })
            .child(ui_elided_label::label(path.clone(), size, ui_elided_label::Elide::Directory).with_inherited_line_height())
            .when(path.len() > 3, |row| row.tooltip(move |_, cx| cx.new(|_| ui_style::Hint {
                text: path.clone(), theme: t.clone(),
            }).into()))
    }

    fn render_native_index_source(&self, index: usize, source: &runtime::Source, custom: bool,
        writable: bool, width: f32, frame: &semantic::Frame, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let d = self.settings_design(cx);
        let scanning = matches!(source.phase, LivePhase::Enumerating | LivePhase::Finalizing);
        let incremental = source.check == Some(LiveCheck::Incremental);
        let layout_recovery = source.check == Some(LiveCheck::VolumeLayout);
        let gap_recovery = layout_recovery || source.check == Some(LiveCheck::JournalGap);
        let journal = source.journal_progress.filter(|_| scanning && incremental);
        let retry = source.network || matches!(source.phase, LivePhase::Queued | LivePhase::Retrying);
        let action = if source.network {
            tr(if scanning {
                "同步中…"
            } else if !source.ready {
                "立即连接并建立"
            } else {
                "立即同步"
            })
        } else {
            tr(match source.phase {
                LivePhase::Retrying => "重试",
                LivePhase::Queued if source.ready => "立即校对",
                _ if !source.ready => "建立索引",
                _ => "重新建立",
            })
        };
        let remove_label = tr("移除");
        let policy_label = source.network.then(|| tr(network_policy_key(source.refresh_policy)));
        let button_width = |label| self.settings_management_button_width(label, Action::Secondary, window, cx);
        let action_width = button_width(action)
            + if let Some(pl) = policy_label { button_width(pl) + d.card_gap / 2. } else { 0. }
            + if custom { button_width(remove_label) + d.card_gap / 2. } else { 0. };
        let label = if source.network {
            tr(if scanning {
                "正在扫描 NAS 文件名…"
            } else if source.offline && source.ready {
                "离线 · 使用本地缓存快照"
            } else if source.ready && source.watching {
                "可搜索 · SMB 实时监听"
            } else if source.ready {
                "可搜索 · NAS 缓存已就绪"
            } else if source.phase == LivePhase::Retrying {
                "NAS 暂不可达 · 等待重试"
            } else {
                "等待首次扫描 NAS"
            })
        } else if source.memory_ready {
            tr("可搜索 · 正在保存索引")
        } else if let Some(progress) = journal {
            tr(match progress.stage {
                LiveJournalStage::WaitingForBatch => "等待处理下一批变更",
                LiveJournalStage::ReadingJournal => "正在读取变更日志",
                LiveJournalStage::ResolvingPaths => "正在定位变更文件",
                LiveJournalStage::UpdatingFiles => "正在更新文件记录",
                LiveJournalStage::CheckingDirectories => "正在核对受影响的目录",
                LiveJournalStage::SavingIndex => "正在保存增量结果",
            })
        } else if !source.can_rebuild { tr("索引暂不可用") } else {
            tr(match source.phase {
                LivePhase::Queued if source.ready => "可搜索 · 等待校对",
                LivePhase::Queued => "等待扫描",
                LivePhase::Enumerating | LivePhase::Finalizing if incremental => "正在增量更新",
                LivePhase::Enumerating if layout_recovery => "可搜索 · 正在从 NTFS 主文件表恢复",
                LivePhase::Enumerating if gap_recovery => "可搜索 · 正在恢复断档后的索引",
                LivePhase::Enumerating if source.ready => "正在校对文件名索引",
                LivePhase::Enumerating => "正在建立文件名索引",
                LivePhase::Finalizing if gap_recovery => "可搜索 · 正在核对并保存恢复结果",
                LivePhase::Finalizing if source.ready => "正在保存校对结果",
                LivePhase::Finalizing => "正在整理并写入索引",
                LivePhase::Ready if source.ready && source.ntfs_mode != NtfsIndexMode::Standard => {
                    "可搜索 · NTFS USN 实时同步"
                }
                LivePhase::Ready if source.ready && source.watching => "可搜索 · 实时更新",
                LivePhase::Ready if source.ready => "可搜索 · 定期检查",
                LivePhase::Ready => "正在加载索引",
                LivePhase::Retrying if source.ready && incremental => "可搜索 · 增量更新待重试",
                LivePhase::Retrying if source.ready => "可搜索 · 校对等待重试",
                LivePhase::Retrying => "建立失败 · 等待重试",
            })
        };
        let mut status = vec![label.to_owned()];
        if source.network
            && let Some(synced) = format_last_synced(source.last_synced_unix_ms)
        {
            status.push(synced);
        }
        if let Some(percent) = journal.and_then(|progress| progress.percent()) {
            status.push(localized("变更日志已处理 {percent}%", &[("percent", percent.to_string())]));
        }
        if let Some(total) = source.indexed_entries {
            status.push(localized("索引共 {count} 项", &[("count", total.to_string())]));
        }
        let mut details = Vec::new();
        let counters = if gap_recovery && source.entries == 0 {
            None
        } else if scanning {
            let examined = if incremental { "本轮已核对 {count} 个目录项" }
                else if source.ready { "本轮已检查 {count} 项" } else { "本轮已扫描 {count} 项" };
            Some((examined, "本轮已跳过 {count} 项"))
        } else if source.phase == LivePhase::Ready && source.check.is_some() {
            let examined = if incremental { "上次核对 {count} 个目录项" }
                else if gap_recovery { "上次恢复核对 {count} 项" }
                else { "上次全量检查 {count} 项" };
            Some((examined, "上次跳过 {count} 项"))
        } else {
            None
        };
        if let Some((examined, skipped)) = counters {
            details.push(localized(examined, &[("count", source.entries.to_string())]));
            if source.skipped > 0 {
                details.push(localized(skipped, &[("count", source.skipped.to_string())]));
            }
        }
        let name = display(&source.root);
        let status = status.join(" · ");
        if !incremental && !gap_recovery && let Some(method) = source.build_method {
            details.push(tr(match method {
                LiveBuildMethod::NtfsVolume => "NTFS 快速索引",
                LiveBuildMethod::Directories => "逐目录扫描",
                LiveBuildMethod::DirectoriesVolumeAccessDenied => "逐目录扫描 · NTFS 卷读取受限",
            }).to_owned());
        }
        if !source.auto_muted_dirs.is_empty() {
            details.push(localized("已暂停追踪 {count} 个高频目录", &[("count", source.auto_muted_dirs.len().to_string())]));
        }
        details.push(source_usage(source, scanning));
        let detail = details.join(" · ");
        let error_detail = source.detail.as_deref().filter(|_| source.phase == LivePhase::Retrying)
            .map(|error| render(&index_text(error)));
        let mut accessible_label = format!("{name} · {status} · {detail}");
        if let Some(error) = &error_detail {
            accessible_label.push_str(" · ");
            accessible_label.push_str(error);
        }
        let theme = self.theme.read(cx).clone();
        let dot_color = if source.phase == LivePhase::Retrying {
            theme.danger
        } else if scanning || (source.network && source.offline) {
            0xc88a1e
        } else if source.network && source.ready {
            0x0ea5e9
        } else if source.ready {
            theme.accent
        } else {
            theme.muted
        };
        let card_inner = (width - 26.).max(0.);
        let card_layout = d.content_row(card_inner, action_width);
        let path_row = div()
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(6.))
            .when(source.network, |row| {
                row.child(
                    div()
                        .flex_none()
                        .px(px(5.5))
                        .py(px(1.))
                        .rounded(px(4.))
                        .bg(rgba(0x0ea5e920))
                        .text_size(px(10.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(0x0ea5e9))
                        .child("NAS"),
                )
            })
            .when(!source.network && source.ntfs_mode != NtfsIndexMode::Standard, |row| {
                row.child(
                    div()
                        .flex_none()
                        .px(px(5.5))
                        .py(px(1.))
                        .rounded(px(4.))
                        .bg(rgba(0x16a34a20))
                        .text_size(px(10.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(0x16a34a))
                        .child("MFT+USN"),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(self.native_index_path(("native-index-root-path", index as u64), name.clone(), true, cx)),
            );
        let progress = semantic::element(div().w(px(card_layout.label)).max_w_full().min_w_0().flex_none().flex().flex_col()
            .gap(px(4.))
            .child(path_row)
            .child(div().flex().items_center().gap(px(6.))
                .child(div().size(px(7.)).flex_none().rounded_full().bg(rgb(dot_color)))
                .child(self.settings_note(&status, cx).font_weight(FontWeight::MEDIUM).text_color(rgb(theme.text))))
            .child(self.settings_note(&detail, cx).font_family("Consolas"))
            .children(error_detail.as_deref().map(|error| self.settings_note(error, cx).text_color(rgb(theme.danger)))), CONTROL + 128 + index as u64,
            1, fm_platform_windows::accessibility::Role::Label, accessible_label, None, None, frame);
        let root = source.root.clone();
        let policy_btn = policy_label.map(|label| {
            let root = source.root.clone();
            self.settings_management_button(
                NAS_POLICY_BASE + index as u64,
                label,
                Action::Secondary,
                writable,
                move |host, cx| host.cycle_network_refresh_policy(root.clone(), cx),
                cx,
            )
        });
        let rebuild = self.settings_management_button(CONTROL + 32 + index as u64, action, Action::Secondary,
            writable && source.can_rebuild && !scanning && (matches!(source.phase, LivePhase::Ready | LivePhase::Retrying)
                || source.phase == LivePhase::Queued && source.ready),
            move |host, cx| {
                host.show_native_index_result(runtime::request_scan(root.clone(), retry), cx);
            }, cx);
        let is_net = source.network;
        let remove = custom.then(|| {
            let root = source.root.clone();
            self.settings_management_button(CONTROL + 64 + index as u64, remove_label, Action::Secondary, writable,
                move |host, cx| {
                    if is_net {
                        host.update_network_scope(root.clone(), false, cx);
                    } else {
                        host.update_native_scope(root.clone(), false, cx);
                    }
                }, cx)
        });
        div().w_full().min_w_0().flex_none()
            .px(px(12.)).py(px(10.))
            .rounded(px(ui_style::CornerRadii::new(&theme).control))
            .border_1().border_color(rgb(ui_style::blend(theme.border, theme.panel, 0.56)))
            .bg(ui_style::surface(&theme, theme.canvas))
            .flex()
            .gap(px(if card_layout.stacked { d.card_gap / 2. } else { card_layout.gap }))
            .when(card_layout.stacked, |row| row.flex_col())
            .when(!card_layout.stacked, |row| row.items_center())
            .child(progress)
            .child(div().w(px(card_layout.action)).min_w_0().max_w_full().flex_none()
                .flex().flex_wrap().items_center().gap(px(d.card_gap / 2.))
                .when(!card_layout.stacked, |actions| actions.justify_end())
                .children(policy_btn).children(remove).child(rebuild))
            .into_any_element()
    }

    fn show_native_index_result(&mut self, result: Result<(), String>, cx: &mut Context<Self>) {
        self.index_management.notice = match result {
            Ok(()) => UiText::message("已提交"),
            Err(error) => index_text(&error),
        };
        cx.notify();
    }

    fn open_index_directory(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let existing = self.tabs.iter().find(|tab| tab.kind == TabKind::Directory
            && same_path(&tab.session.directory, &path)).map(|tab| tab.session.id);
        let session = existing.map(Ok).unwrap_or_else(|| self.add_tab(path, cx)
            .map(|index| self.tabs[index].session.id));
        match session {
            Ok(session) => { self.activate_page_host(session, cx); }
            Err(error) => self.operation_error(error, cx),
        }
    }

    fn choose_native_index_folder(&mut self, choice: FolderChoice, cx: &mut Context<Self>) {
        if self.index_management.picker.is_some() || self.session_closing.is_some() { return; }
        let session = self.tabs[self.active].session.id;
        let response = crate::file_dialog::prompt_for_paths(PathPromptOptions {
            files: false, directories: true, multiple: false,
            prompt: Some(tr(match choice {
                FolderChoice::Storage => "选择保存索引的文件夹",
                FolderChoice::Scope => "选择搜索文件夹",
                FolderChoice::NetworkScope => "选择 NAS 或网络共享文件夹",
                FolderChoice::Exclude => "选择要排除索引的文件夹",
                FolderChoice::Whitelist => "选择要加入白名单的文件夹",
            }).into()),
        }, cx);
        self.index_management.picker = Some(cx.spawn(async move |host, cx| {
            let selected = match response.await {
                Ok(Ok(Some(paths))) if paths.len() == 1 => paths.into_iter().next(),
                _ => None,
            };
            let _ = host.update(cx, |host, cx| {
                host.index_management.picker = None;
                if host.session_closing.is_none() && host.tabs.get(host.active)
                    .is_some_and(|tab| tab.kind == TabKind::Settings && tab.session.id == session)
                    && let Some(path) = selected {
                    match choice {
                        FolderChoice::Storage => host.show_native_index_result(runtime::set_location(path), cx),
                        FolderChoice::Scope => {
                            if fm_platform_windows::shell_commands::features::home::is_network_path(&path) {
                                host.update_network_scope(path, true, cx);
                            } else {
                                host.update_native_scope(path, true, cx);
                            }
                        }
                        FolderChoice::NetworkScope => host.update_network_scope(path, true, cx),
                        FolderChoice::Exclude => host.update_native_excluded_path(path, true, cx),
                        FolderChoice::Whitelist => host.update_native_whitelist_path(path, true, cx),
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn add_nas_unc_from_input(&mut self, cx: &mut Context<Self>) {
        let raw = self.nas_index_path.read(cx).buffer.text.clone();
        match runtime::normalize_network_path(&raw) {
            Ok(path) => {
                self.nas_index_path.update(cx, |inp, cx| {
                    inp.buffer.text.clear();
                    inp.buffer.selection = 0..0;
                    cx.notify();
                });
                self.update_network_scope(path, true, cx);
            }
            Err(error) => {
                self.index_management.notice = index_text(&error);
                cx.notify();
            }
        }
    }

    fn update_network_scope(&mut self, path: PathBuf, include: bool, cx: &mut Context<Self>) {
        let clean = match runtime::normalize_network_path(&path.to_string_lossy()) {
            Ok(p) => p,
            Err(error) => {
                self.index_management.notice = index_text(&error);
                cx.notify();
                return;
            }
        };
        let mut net_roots = runtime::configured_network_roots(&self.preferences.read(cx).prefs);
        if include {
            if net_roots.iter().any(|cfg| runtime::contains(&cfg.path, &clean)) {
                self.index_management.notice = UiText::message("该 NAS 共享路径已在全局索引中");
                cx.notify();
                return;
            }
            net_roots.retain(|cfg| !runtime::contains(&clean, &cfg.path));
            let local_len = runtime::configured_roots(&self.preferences.read(cx).prefs)
                .map_or_else(|| runtime::status().roots.len(), |r| r.len());
            if local_len + net_roots.len() >= 64 {
                self.index_management.notice = UiText::message("最多选择 64 个索引位置");
                cx.notify();
                return;
            }
            net_roots.push(runtime::NetworkRootConfig {
                path: clean,
                refresh_policy: RefreshPolicy::NetworkEvery6Hours,
            });
            self.index_management.notice = UiText::message("已添加 NAS 索引位置（默认每 6 小时同步，支持离线秒搜）");
        } else {
            net_roots.retain(|cfg| !same_path(&cfg.path, &clean));
            self.index_management.notice = UiText::default();
        }
        self.preferences.update(cx, |state, cx| {
            state.change(|prefs| runtime::save_network_roots(prefs, &net_roots), cx)
        });
        cx.notify();
    }

    fn cycle_network_refresh_policy(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        let mut net_roots = runtime::configured_network_roots(&self.preferences.read(cx).prefs);
        if let Some(entry) = net_roots.iter_mut().find(|cfg| same_path(&cfg.path, &root)) {
            let next = entry.refresh_policy.cycle_network();
            entry.refresh_policy = next;
            self.index_management.notice = UiText::with(
                "已将 {path} 的刷新策略切换为：{policy}",
                &[
                    ("path", display(&root).into()),
                    ("policy", UiText::message(network_policy_key(next))),
                ],
            );
            self.preferences.update(cx, |state, cx| {
                state.change(|prefs| runtime::save_network_roots(prefs, &net_roots), cx)
            });
            cx.notify();
        }
    }

    fn update_native_scope(&mut self, path: PathBuf, include: bool, cx: &mut Context<Self>) {
        let mut roots = runtime::configured_roots(&self.preferences.read(cx).prefs)
            .unwrap_or_else(|| runtime::status().roots);
        if include {
            if roots.iter().any(|root| runtime::contains(root, &path)) {
                self.index_management.notice = UiText::message("该文件夹已在搜索范围内");
                cx.notify();
                return;
            }
            roots.retain(|root| !runtime::contains(&path, root));
            if roots.len() >= 26 {
                self.index_management.notice = UiText::message("最多选择 26 个索引位置");
                cx.notify();
                return;
            }
            roots.push(path);
        } else {
            roots.retain(|root| !same_path(root, &path));
        }
        self.index_management.notice = UiText::default();
        self.preferences.update(cx, |state, cx| state.change(|prefs| runtime::save_roots(prefs, &roots), cx));
        cx.notify();
    }

    fn update_native_excluded_path(&mut self, path: PathBuf, include: bool, cx: &mut Context<Self>) {
        if include {
            if !path.is_absolute()
                || path
                    .components()
                    .any(|part| matches!(part, std::path::Component::ParentDir))
            {
                self.index_management.notice = UiText::message("请选择有效的本地或网络文件夹路径");
                cx.notify();
                return;
            }
            let view = runtime::status();
            let covers_root = path.parent().is_none()
                || view.roots.iter().any(|root| runtime::contains(&path, root))
                || view
                    .network_roots
                    .iter()
                    .any(|cfg| runtime::contains(&path, &cfg.path));
            if covers_root {
                self.index_management.notice =
                    UiText::message("不能排除整个磁盘或索引根目录，请在“搜索范围”中取消勾选对应位置");
                cx.notify();
                return;
            }
        }
        let mut excluded = runtime::configured_excluded_paths(&self.preferences.read(cx).prefs);
        let mut whitelist = runtime::configured_whitelist_paths(&self.preferences.read(cx).prefs);
        let mut whitelist_changed = false;
        if include {
            if excluded.iter().any(|existing| runtime::contains(existing, &path)) {
                self.index_management.notice = UiText::message("该文件夹已在排除目录中");
                cx.notify();
                return;
            }
            excluded.retain(|existing| !runtime::contains(&path, existing));
            if excluded.len() >= 128 {
                self.index_management.notice = UiText::message("最多添加 128 个排除目录");
                cx.notify();
                return;
            }
            excluded.push(path.clone());
            let prev_wl_len = whitelist.len();
            whitelist.retain(|existing| !runtime::contains(&path, existing));
            whitelist_changed = whitelist.len() != prev_wl_len;
            self.index_management.notice =
                UiText::message("已添加到排除目录（仅跳过索引，不会删除原文件）");
        } else {
            excluded.retain(|existing| !same_path(existing, &path));
            self.index_management.notice = UiText::message("已从排除目录移除");
        }
        self.preferences.update(cx, |state, cx| {
            state.change(
                |prefs| {
                    runtime::save_excluded_paths(prefs, &excluded);
                    if whitelist_changed {
                        runtime::save_whitelist_paths(prefs, &whitelist);
                    }
                },
                cx,
            )
        });
        cx.notify();
    }

    fn update_native_whitelist_path(&mut self, path: PathBuf, include: bool, cx: &mut Context<Self>) {
        if include
            && (!path.is_absolute()
                || path
                    .components()
                    .any(|part| matches!(part, std::path::Component::ParentDir)))
        {
            self.index_management.notice = UiText::message("请选择有效的文件夹路径");
            cx.notify();
            return;
        }
        let mut whitelist = runtime::configured_whitelist_paths(&self.preferences.read(cx).prefs);
        let mut excluded = runtime::configured_excluded_paths(&self.preferences.read(cx).prefs);
        let mut excluded_changed = false;
        if include {
            if whitelist.iter().any(|existing| runtime::contains(existing, &path)) {
                self.index_management.notice = UiText::message("该文件夹已在追踪白名单中");
                cx.notify();
                return;
            }
            whitelist.retain(|existing| !runtime::contains(&path, existing));
            if whitelist.len() >= 128 {
                self.index_management.notice = UiText::message("最多添加 128 个白名单目录");
                cx.notify();
                return;
            }
            whitelist.push(path.clone());
            let prev_ex_len = excluded.len();
            excluded.retain(|existing| !runtime::contains(&path, existing));
            excluded_changed = excluded.len() != prev_ex_len;
            let blocked_by_parent_exclude = excluded
                .iter()
                .any(|existing| runtime::contains(existing, &path) && !same_path(existing, &path));
            self.index_management.notice = if blocked_by_parent_exclude {
                UiText::message("已加入白名单（注意：其上级目录仍在排除列表中，如需索引请先移除上级排除）")
            } else {
                UiText::message("已加入追踪白名单，该目录将始终保持实时索引，不会被自动降噪")
            };
        } else {
            whitelist.retain(|existing| !same_path(existing, &path));
            self.index_management.notice = UiText::message("已从追踪白名单移除");
        }
        self.preferences.update(cx, |state, cx| {
            state.change(
                |prefs| {
                    runtime::save_whitelist_paths(prefs, &whitelist);
                    if excluded_changed {
                        runtime::save_excluded_paths(prefs, &excluded);
                    }
                },
                cx,
            )
        });
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::TotalUsage;

    #[test]
    fn logical_size_is_shown_only_when_it_adds_another_value() {
        let mb = 1024 * 1024;
        let allocated = TotalUsage::Exact(255 * mb).label();

        assert_eq!(TotalUsage::Exact(255 * mb - 4096).visible_logical(&allocated), None);
        assert_eq!(TotalUsage::Unknown.visible_logical(&allocated), None);
        assert_eq!(TotalUsage::Exact(254 * mb).visible_logical(&allocated).as_deref(), Some("254 MB"));
    }
}
