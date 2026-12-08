//! Right Remote Device Drawer — native FilesMate split-pane experience!
//! Docks cleanly at the right edge without breaking 1/2/3/4 local split panes.
//! Uses FilesMate's native Details table, clickable breadcrumbs, file-type badges,
//! right-click context menu, keyboard shortcuts (F2/Delete/Backspace/Enter/Up/Down),
//! and drag-and-drop copy for FM-Link QUIC, WebDAV, and SFTP.

use super::{RemoteInlineAction, RemoteSortCol, l10n, permission_label};
use crate::{
    Browser, FileDrag, columns, preview_window::common_header, ui_catalog::Glyph, ui_style,
    views::presentation,
};
use fm_transfer::{RemoteEntry, RemoteRootKind, format_bytes};
use gpui::{prelude::*, *};
use std::path::Path;

impl Browser {
    pub(crate) fn render_remote_drawer_or_inspector(
        &mut self,
        inspector: Option<AnyElement>,
        _w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.transfer_ui.remote_drawer.open
            || self.is_picker()
            || !self.preferences.read(cx).prefs.transfer.enabled
        {
            return inspector;
        }
        Some(self.render_remote_drawer_panel(inspector.is_some(), cx))
    }

    fn render_remote_drawer_panel(
        &mut self,
        has_inspector_behind: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let radii = ui_style::CornerRadii::new(&t);
        let divider_rgba = common_header::divider_color(&t);
        let dark = t.skin == fm_contracts::Skin::Dark;
        let accent_bar_color = if dark { 0x38bdf8 } else { 0x0284c7 };
        let alternating = self.preferences.read(cx).prefs.view.alternating_rows;

        let rd = &self.transfer_ui.remote_drawer;
        let expanded_wide = rd.expanded_wide;
        let width = if expanded_wide { 560. } else { 408. };
        let title = if rd.title.is_empty() {
            l10n("远端设备", "遠端裝置", "Remote Device", "リモートデバイス").to_owned()
        } else {
            rd.title.clone()
        };
        let proto = rd.protocol_badge.clone();
        let perm = rd.permission;
        let roots = rd.roots.clone();
        let current_root_id = rd.current_root_id.clone();
        let current_rel_path = rd.current_rel_path.clone();
        let selected_rel = rd.selected_rel.clone();
        let sort_col = rd.sort_col;
        let sort_asc = rd.sort_asc;
        let context_menu = rd.context_menu.clone();
        let drawer_focus = rd.focus.clone();
        let loading = rd.loading;
        let error = rd.error.clone();
        let needs_pairing = rd.needs_pairing;
        let pairing_busy = rd.pairing_busy;
        let pairing_status = rd.pairing_status.clone();
        let inline_action = rd.inline_action.clone();
        let preview = rd.preview.clone();
        let filter_query = rd.filter_input.read(cx).buffer.text.trim().to_lowercase();

        let mut entries: Vec<RemoteEntry> = rd
            .entries
            .iter()
            .filter(|e| filter_query.is_empty() || e.name.to_lowercase().contains(&filter_query))
            .cloned()
            .collect();
        entries.sort_by(|a, b| {
            // Folders always grouped first, identical to native FilesMate Details view
            b.is_dir.cmp(&a.is_dir).then_with(|| {
                let ord = match sort_col {
                    RemoteSortCol::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                    RemoteSortCol::Size => a.size.cmp(&b.size),
                    RemoteSortCol::Modified => a.modified_ms.cmp(&b.modified_ms),
                };
                if sort_asc { ord } else { ord.reverse() }
            })
        });

        let total_visible = entries.len();
        let entry_order: Vec<(String, bool)> = entries
            .iter()
            .map(|e| (e.rel_path.clone(), e.is_dir))
            .collect();
        let can_back = rd.history_pos > 0;
        let can_fwd = rd.history_pos + 1 < rd.history.len();
        let can_up = !current_rel_path.trim_matches('/').is_empty();
        let has_source = rd.source.is_some();
        let filter_input = rd.filter_input.clone();
        let inline_input = rd.inline_input.clone();
        let active_root_label = roots
            .iter()
            .find(|r| r.id == current_root_id)
            .map(|r| r.label.clone())
            .unwrap_or_else(|| "/".to_owned());

        // ── 1. Native Chrome Header (clean 2px remote identity top line + icon-only controls) ──
        let tip_wide = if expanded_wide {
            l10n("切换标准宽度", "切換標準寬度", "Standard width", "標準幅に戻す")
        } else {
            l10n("切换宽屏分栏", "切換寬螢幕分欄", "Expand split width", "幅を広げる")
        };
        let tip_refresh = l10n("刷新远端目录", "重新整理遠端目錄", "Refresh remote folder", "更新");
        let tip_close = l10n("关闭远端抽屉", "關閉遠端抽屜", "Close remote drawer", "閉じる");
        let t_w = t.clone();
        let t_r = t.clone();
        let t_c = t.clone();

        let header = div()
            .w_full()
            .flex_none()
            .flex()
            .flex_col()
            .border_b_1()
            .border_color(divider_rgba)
            .bg(ui_style::surface(&t, common_header::chrome_color(&t)))
            .child(div().w_full().h(px(2.)).bg(rgb(accent_bar_color)))
            .child(
                div()
                    .w_full()
                    .h(px(40.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .child(
                        div()
                            .size(px(24.))
                            .flex_none()
                            .rounded(px(6.))
                            .bg(rgba((accent_bar_color << 8) | 0x1c))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(ui_style::glyph(Glyph::DesktopPc, 13., accent_bar_color)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(t.text))
                                    .child(title),
                            )
                            .when(!proto.is_empty(), |d| {
                                d.child(
                                    div()
                                        .truncate()
                                        .text_size(px(10.5))
                                        .text_color(rgb(t.muted))
                                        .child(format!("{proto} · {}", permission_label(perm))),
                                )
                            }),
                    )
                    .child(
                        div()
                            .id("remote-drawer-wide")
                            .size(px(26.))
                            .rounded(px(radii.control - 1.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                            .tooltip(move |_, cx| {
                                cx.new(|_| ui_style::Hint {
                                    text: tip_wide.into(),
                                    theme: t_w.clone(),
                                })
                                .into()
                            })
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.transfer_ui.remote_drawer.expanded_wide =
                                    !s.transfer_ui.remote_drawer.expanded_wide;
                                cx.notify();
                                cx.stop_propagation();
                            }))
                            .child(ui_style::glyph(
                                if expanded_wide {
                                    Glyph::ClosePane
                                } else {
                                    Glyph::OpenPane
                                },
                                12.5,
                                t.muted,
                            )),
                    )
                    .child(
                        div()
                            .id("remote-drawer-refresh")
                            .size(px(26.))
                            .rounded(px(radii.control - 1.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                            .tooltip(move |_, cx| {
                                cx.new(|_| ui_style::Hint {
                                    text: tip_refresh.into(),
                                    theme: t_r.clone(),
                                })
                                .into()
                            })
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.remote_drawer_refresh(cx);
                                cx.stop_propagation();
                            }))
                            .child(ui_style::glyph(Glyph::Refresh, 12.5, t.muted)),
                    )
                    .child(
                        div()
                            .id("remote-drawer-close")
                            .size(px(26.))
                            .rounded(px(radii.control - 1.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|d| d.bg(rgba(0xe8112324)))
                            .tooltip(move |_, cx| {
                                cx.new(|_| ui_style::Hint {
                                    text: tip_close.into(),
                                    theme: t_c.clone(),
                                })
                                .into()
                            })
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.transfer_ui.remote_drawer.open = false;
                                s.transfer_ui.remote_drawer.context_menu = None;
                                cx.notify();
                                cx.stop_propagation();
                            }))
                            .child(ui_style::glyph(Glyph::Close, 11.5, t.muted)),
                    ),
            )
            .when(has_inspector_behind, |d| {
                d.child(
                    div()
                        .px(px(10.))
                        .pb(px(5.))
                        .text_size(px(10.5))
                        .text_color(rgb(t.muted))
                        .child(l10n(
                            "关闭此面板后自动恢复右侧预览 · 左侧分屏不受影响",
                            "關閉此面板後自動恢復右側預覽 · 左側分割不受影響",
                            "Close drawer to return to preview · split panes untouched",
                            "閉じるとプレビューへ戻ります・分割ペインは維持",
                        )),
                )
            });

        // ── 2. Shared Root Switcher Strip (clean pills, zero Globe crosshair!) ──
        let root_strip = (roots.len() > 1).then(|| {
            div()
                .w_full()
                .flex_none()
                .px(px(8.))
                .py(px(5.))
                .border_b_1()
                .border_color(divider_rgba)
                .bg(ui_style::surface(&t, t.panel))
                .flex()
                .flex_wrap()
                .gap(px(4.))
                .children(roots.iter().enumerate().map(|(idx, root)| {
                    let is_active = root.id == current_root_id;
                    let rid = root.id.clone();
                    let icon = match root.kind {
                        RemoteRootKind::Inbox => Glyph::Download,
                        RemoteRootKind::ActiveFolder => Glyph::Open,
                        RemoteRootKind::Drive => Glyph::DesktopPc,
                        RemoteRootKind::WebDav | RemoteRootKind::Sftp => Glyph::Files,
                        RemoteRootKind::Folder => Glyph::Folder,
                    };
                    div()
                        .id(("remote-root-pill", idx))
                        .h(px(23.))
                        .px(px(8.))
                        .rounded(px(radii.control - 1.))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .text_size(px(11.))
                        .bg(if is_active {
                            Hsla::from(rgba((accent_bar_color << 8) | 0x22))
                        } else {
                            Hsla::from(rgb(t.canvas))
                        })
                        .hover(|s| s.bg(ui_style::surface(&t, t.hover)))
                        .text_color(rgb(if is_active { accent_bar_color } else { t.text }))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.transfer_ui.remote_drawer.context_menu = None;
                            s.remote_drawer_navigate(rid.clone(), String::new(), true, cx);
                            cx.stop_propagation();
                        }))
                        .child(ui_style::glyph(
                            icon,
                            11.,
                            if is_active { accent_bar_color } else { t.muted },
                        ))
                        .child(root.label.clone())
                }))
        });

        // ── 3. Native Navigation + Clickable Breadcrumb Address Bar + Native Command Bar ──
        let nav_and_toolbar = (has_source && !needs_pairing).then(|| {
            let has_sel = selected_rel.is_some();
            let segments: Vec<(String, String)> = {
                let mut acc = Vec::new();
                let mut running = String::new();
                for part in current_rel_path.trim_matches('/').split('/').filter(|s| !s.is_empty()) {
                    if !running.is_empty() {
                        running.push('/');
                    }
                    running.push_str(part);
                    acc.push((part.to_owned(), running.clone()));
                }
                acc
            };
            let root_for_crumb = current_root_id.clone();

            div()
                .w_full()
                .flex_none()
                .px(px(8.))
                .py(px(6.))
                .border_b_1()
                .border_color(divider_rgba)
                .bg(ui_style::surface(&t, t.canvas))
                .flex()
                .flex_col()
                .gap(px(6.))
                // Row A: Back / Forward / Up + Clickable Breadcrumb Address Bar
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(3.))
                        .child(self.remote_nav_icon_btn(
                            "remote-nav-back",
                            Glyph::Back,
                            can_back,
                            l10n("后退", "上一頁", "Back", "戻る"),
                            &t,
                            |s, cx| s.remote_drawer_history(false, cx),
                            cx,
                        ))
                        .child(self.remote_nav_icon_btn(
                            "remote-nav-fwd",
                            Glyph::Forward,
                            can_fwd,
                            l10n("前进", "下一頁", "Forward", "進む"),
                            &t,
                            |s, cx| s.remote_drawer_history(true, cx),
                            cx,
                        ))
                        .child(self.remote_nav_icon_btn(
                            "remote-nav-up",
                            Glyph::Up,
                            can_up,
                            l10n("上一级 (Backspace)", "上一層 (Backspace)", "Up (Backspace)", "上へ (Backspace)"),
                            &t,
                            |s, cx| s.remote_drawer_up(cx),
                            cx,
                        ))
                        // Clickable Breadcrumb Bar (mirrors FilesMate main address bar!)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h(px(28.))
                                .px(px(7.))
                                .rounded(px(radii.control))
                                .border_1()
                                .border_color(divider_rgba)
                                .bg(rgb(t.panel))
                                .overflow_hidden()
                                .flex()
                                .items_center()
                                .gap(px(2.))
                                .child({
                                    let rid = root_for_crumb.clone();
                                    div()
                                        .id("remote-crumb-root")
                                        .px(px(5.))
                                        .py(px(2.))
                                        .rounded(px(4.))
                                        .cursor_pointer()
                                        .hover(|s| s.bg(ui_style::surface(&t, t.hover)))
                                        .text_size(px(11.5))
                                        .font_weight(if segments.is_empty() {
                                            FontWeight::MEDIUM
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .text_color(rgb(if segments.is_empty() { t.text } else { t.muted }))
                                        .on_click(cx.listener(move |s, _, _, cx| {
                                            s.remote_drawer_navigate(rid.clone(), String::new(), true, cx);
                                            cx.stop_propagation();
                                        }))
                                        .child(active_root_label)
                                })
                                .children(segments.iter().enumerate().map(|(idx, (name, full_rel))| {
                                    let is_last = idx + 1 == segments.len();
                                    let rid = root_for_crumb.clone();
                                    let rel_go = full_rel.clone();
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(2.))
                                        .child(ui_style::glyph(Glyph::ChevronRight, 9.5, t.muted))
                                        .child(
                                            div()
                                                .id(("remote-crumb-seg", idx))
                                                .max_w(px(110.))
                                                .px(px(5.))
                                                .py(px(2.))
                                                .rounded(px(4.))
                                                .cursor_pointer()
                                                .hover(|s| s.bg(ui_style::surface(&t, t.hover)))
                                                .truncate()
                                                .text_size(px(11.5))
                                                .font_weight(if is_last {
                                                    FontWeight::MEDIUM
                                                } else {
                                                    FontWeight::NORMAL
                                                })
                                                .text_color(rgb(if is_last { t.text } else { t.muted }))
                                                .on_click(cx.listener(move |s, _, _, cx| {
                                                    s.remote_drawer_navigate(
                                                        rid.clone(),
                                                        rel_go.clone(),
                                                        true,
                                                        cx,
                                                    );
                                                    cx.stop_propagation();
                                                }))
                                                .child(name.clone()),
                                        )
                                })),
                        ),
                )
                // Row B: Native Compact Command Toolbar + Quick Filter
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .child(self.remote_cmd_btn(
                            "remote-act-upload",
                            Glyph::Upload,
                            l10n("上传本地选中项到此目录", "上傳本機選取項目到此目錄", "Upload local selection", "選択項目をアップロード"),
                            perm.can_write(),
                            true,
                            &t,
                            |s, cx| {
                                let paths = s.selected_local_paths_for_transfer();
                                s.remote_drawer_upload_local_paths(paths, cx);
                            },
                            cx,
                        ))
                        .child(self.remote_cmd_btn(
                            "remote-act-download",
                            Glyph::Download,
                            l10n("复制到当前本地目录", "複製到目前本機目錄", "Copy to local folder", "ローカルへコピー"),
                            has_sel,
                            false,
                            &t,
                            |s, cx| s.remote_drawer_download_selected(cx),
                            cx,
                        ))
                        .child(self.remote_cmd_btn(
                            "remote-act-preview",
                            Glyph::Preview,
                            l10n("流式预览选中文件", "串流預覽選取檔案", "Quick preview", "プレビュー"),
                            has_sel,
                            false,
                            &t,
                            |s, cx| s.remote_drawer_preview_selected(cx),
                            cx,
                        ))
                        .child(common_header::action_divider(&t))
                        .child(self.remote_cmd_btn(
                            "remote-act-mkdir",
                            Glyph::NewFolder,
                            l10n("新建文件夹", "新增資料夾", "New folder", "新規フォルダー"),
                            perm.can_write(),
                            false,
                            &t,
                            |s, cx| s.remote_drawer_begin_new_folder(cx),
                            cx,
                        ))
                        .child(self.remote_cmd_btn(
                            "remote-act-rename",
                            Glyph::Rename,
                            l10n("重命名 (F2)", "重新命名 (F2)", "Rename (F2)", "名前変更 (F2)"),
                            has_sel && perm.can_write(),
                            false,
                            &t,
                            |s, cx| s.remote_drawer_begin_rename(cx),
                            cx,
                        ))
                        .child(self.remote_cmd_btn(
                            "remote-act-recycle",
                            Glyph::Recycle,
                            l10n("移入对方回收站 (Delete)", "移至對方回收筒 (Delete)", "Move to peer Recycle Bin (Delete)", "相手のごみ箱へ移動 (Delete)"),
                            has_sel && perm.can_recycle(),
                            false,
                            &t,
                            |s, cx| s.remote_drawer_recycle_selected(cx),
                            cx,
                        ))
                        .child(div().flex_1().min_w(px(72.)).h(px(26.)).child(filter_input)),
                )
        });

        // ── 4. Inline New Folder / Rename Bar ────────────────────────────────────
        let inline_bar = inline_action.map(|act| {
            let label = match act {
                RemoteInlineAction::NewFolder => {
                    l10n("新建文件夹：", "新增資料夾：", "New folder:", "新規フォルダー:")
                }
                RemoteInlineAction::Rename { .. } => {
                    l10n("重命名为：", "重新命名為：", "Rename to:", "新しい名前:")
                }
            };
            div()
                .w_full()
                .flex_none()
                .px(px(10.))
                .py(px(6.))
                .border_b_1()
                .border_color(divider_rgba)
                .bg(rgba((accent_bar_color << 8) | 0x14))
                .flex()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(t.text))
                        .child(label),
                )
                .child(div().flex_1().min_w_0().h(px(26.)).child(inline_input))
                .child(
                    div()
                        .id("remote-inline-ok")
                        .h(px(26.))
                        .px(px(10.))
                        .rounded(px(radii.control))
                        .bg(rgb(t.accent))
                        .flex()
                        .items_center()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(t.on_accent))
                        .cursor_pointer()
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.remote_drawer_commit_inline(cx);
                            cx.stop_propagation();
                        }))
                        .child(l10n("确定", "確定", "OK", "確定")),
                )
                .child(
                    div()
                        .id("remote-inline-cancel")
                        .h(px(26.))
                        .px(px(8.))
                        .rounded(px(radii.control))
                        .cursor_pointer()
                        .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                        .flex()
                        .items_center()
                        .text_size(px(11.5))
                        .text_color(rgb(t.muted))
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.transfer_ui.remote_drawer.inline_action = None;
                            cx.notify();
                            cx.stop_propagation();
                        }))
                        .child(l10n("取消", "取消", "Cancel", "キャンセル")),
                )
        });

        // ── 5. Main Pane Body: Launcher OR Pairing Gate OR Native FilesMate Details Table ──
        let body: AnyElement = if !has_source {
            self.render_remote_launcher(&t, radii, divider_rgba, accent_bar_color, cx)
        } else if needs_pairing {
            self.render_remote_pairing_gate(
                &t,
                radii,
                accent_bar_color,
                pairing_busy,
                pairing_status,
                error.clone(),
                cx,
            )
        } else {
            let show_modified = expanded_wide;
            let header_h = presentation::header_height(&t);
            let row_h = t.row_height.clamp(28., 36.);

            let sort_glyph = |col: RemoteSortCol| -> Option<AnyElement> {
                (sort_col == col).then(|| {
                    ui_style::glyph(
                        if sort_asc {
                            Glyph::SortAscending
                        } else {
                            Glyph::SortDescending
                        },
                        9.5,
                        t.accent,
                    )
                    .into_any_element()
                })
            };

            let col_header = div()
                .w_full()
                .h(px(header_h))
                .flex_none()
                .px(px(10.))
                .border_b_1()
                .border_color(divider_rgba)
                .bg(ui_style::surface(&t, t.panel))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(t.details_font_size))
                .text_color(rgb(t.muted))
                .child(
                    div()
                        .id("remote-col-name")
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .hover(|s| s.text_color(rgb(t.text)))
                        .on_click(cx.listener(|s, _, _, cx| {
                            let rd = &mut s.transfer_ui.remote_drawer;
                            if rd.sort_col == RemoteSortCol::Name {
                                rd.sort_asc = !rd.sort_asc;
                            } else {
                                rd.sort_col = RemoteSortCol::Name;
                                rd.sort_asc = true;
                            }
                            cx.notify();
                            cx.stop_propagation();
                        }))
                        .child(l10n("名称", "名稱", "Name", "名前"))
                        .children(sort_glyph(RemoteSortCol::Name)),
                )
                .child(
                    div()
                        .id("remote-col-size")
                        .w(px(72.))
                        .flex_none()
                        .h_full()
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(px(4.))
                        .hover(|s| s.text_color(rgb(t.text)))
                        .on_click(cx.listener(|s, _, _, cx| {
                            let rd = &mut s.transfer_ui.remote_drawer;
                            if rd.sort_col == RemoteSortCol::Size {
                                rd.sort_asc = !rd.sort_asc;
                            } else {
                                rd.sort_col = RemoteSortCol::Size;
                                rd.sort_asc = false;
                            }
                            cx.notify();
                            cx.stop_propagation();
                        }))
                        .child(l10n("大小", "大小", "Size", "サイズ"))
                        .children(sort_glyph(RemoteSortCol::Size)),
                )
                .when(show_modified, |d| {
                    d.child(
                        div()
                            .id("remote-col-mod")
                            .w(px(126.))
                            .flex_none()
                            .h_full()
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(4.))
                            .hover(|s| s.text_color(rgb(t.text)))
                            .on_click(cx.listener(|s, _, _, cx| {
                                let rd = &mut s.transfer_ui.remote_drawer;
                                if rd.sort_col == RemoteSortCol::Modified {
                                    rd.sort_asc = !rd.sort_asc;
                                } else {
                                    rd.sort_col = RemoteSortCol::Modified;
                                    rd.sort_asc = false;
                                }
                                cx.notify();
                                cx.stop_propagation();
                            }))
                            .child(l10n("修改日期", "修改日期", "Modified", "更新日時"))
                            .children(sort_glyph(RemoteSortCol::Modified)),
                    )
                });

            let rows = entries.into_iter().enumerate().map(|(idx, entry)| {
                let is_sel = selected_rel.as_deref() == Some(entry.rel_path.as_str());
                let rel_click = entry.rel_path.clone();
                let rel_dbl = entry.rel_path.clone();
                let rel_ctx = entry.rel_path.clone();
                let is_dir = entry.is_dir;
                let rid = current_root_id.clone();
                let fglyph = common_header::file_glyph(Path::new(&entry.name), is_dir);
                let (badge_fill, badge_ink) = ui_style::type_badge_colors(&t, &entry.name, is_dir);
                let size_text = if is_dir {
                    "—".to_owned()
                } else {
                    columns::format_size(entry.size)
                };
                let mod_text = if entry.modified_ms == 0 {
                    "—".to_owned()
                } else {
                    columns::format_local_timestamp(entry.modified_ms)
                };

                let base_row = div()
                    .id(("remote-entry-row", idx))
                    .h(px(row_h))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .cursor_pointer();
                let banded = if is_sel {
                    base_row.w_full().bg(ui_style::surface(&t, t.selected))
                } else {
                    presentation::details_band(base_row, idx, alternating, &t)
                };

                banded
                    .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |s, e: &MouseDownEvent, window, cx| {
                            window.focus(&s.transfer_ui.remote_drawer.focus);
                            s.transfer_ui.remote_drawer.selected_rel = Some(rel_ctx.clone());
                            s.transfer_ui.remote_drawer.context_menu =
                                Some((e.position, Some(rel_ctx.clone())));
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    )
                    .on_click(cx.listener(move |s, e: &ClickEvent, window, cx| {
                        window.focus(&s.transfer_ui.remote_drawer.focus);
                        s.transfer_ui.remote_drawer.context_menu = None;
                        s.transfer_ui.remote_drawer.selected_rel = Some(rel_click.clone());
                        if e.click_count() >= 2 {
                            if is_dir {
                                s.remote_drawer_navigate(rid.clone(), rel_dbl.clone(), true, cx);
                            } else {
                                s.remote_drawer_preview_selected(cx);
                            }
                        } else {
                            cx.notify();
                        }
                        cx.stop_propagation();
                    }))
                    // Native FilesMate file-type icon badge
                    .child(
                        div()
                            .size(px(20.))
                            .flex_none()
                            .rounded(px(5.))
                            .bg(rgb(badge_fill))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(ui_style::glyph(fglyph, 12., badge_ink)),
                    )
                    // Name column
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px((t.font_size - 0.5).max(11.5)))
                            .text_color(rgb(t.text))
                            .child(entry.name),
                    )
                    // Size column
                    .child(
                        div()
                            .w(px(72.))
                            .flex_none()
                            .text_right()
                            .text_size(px(t.details_font_size))
                            .text_color(rgb(t.muted))
                            .child(size_text),
                    )
                    // Modified column (wide mode)
                    .when(show_modified, |d| {
                        d.child(
                            div()
                                .w(px(126.))
                                .flex_none()
                                .text_right()
                                .truncate()
                                .text_size(px(t.details_font_size))
                                .text_color(rgb(t.muted))
                                .child(mod_text),
                        )
                    })
            });

            let table_inner = div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_col()
                .child(col_header)
                .child(
                    div()
                        .id("remote-drawer-list")
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|s, _, window, cx| {
                                window.focus(&s.transfer_ui.remote_drawer.focus);
                                if s.transfer_ui.remote_drawer.context_menu.is_some() {
                                    s.transfer_ui.remote_drawer.context_menu = None;
                                    cx.notify();
                                }
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(|s, e: &MouseDownEvent, window, cx| {
                                window.focus(&s.transfer_ui.remote_drawer.focus);
                                s.transfer_ui.remote_drawer.context_menu = Some((e.position, None));
                                cx.notify();
                                cx.stop_propagation();
                            }),
                        )
                        .when_some(error, |d, err| {
                            d.child(
                                div()
                                    .m(px(8.))
                                    .px(px(10.))
                                    .py(px(7.))
                                    .rounded(px(radii.control))
                                    .bg(rgba((0xef4444 << 8) | 0x16))
                                    .text_size(px(11.5))
                                    .text_color(rgb(0xef4444))
                                    .child(err),
                            )
                        })
                        .when(loading, |d| {
                            d.child(
                                div()
                                    .px(px(12.))
                                    .py(px(16.))
                                    .text_center()
                                    .text_size(px(12.))
                                    .text_color(rgb(t.muted))
                                    .child(l10n(
                                        "正在加载远端目录…",
                                        "正在載入遠端目錄…",
                                        "Loading remote folder…",
                                        "読み込み中…",
                                    )),
                            )
                        })
                        .when(!loading && total_visible == 0, |d| {
                            d.child(
                                div()
                                    .px(px(12.))
                                    .py(px(28.))
                                    .text_center()
                                    .text_size(px(12.))
                                    .text_color(rgb(t.muted))
                                    .child(if filter_query.is_empty() {
                                        l10n(
                                            "此远端目录为空 · 可直接从左侧拖入文件复制上传",
                                            "此遠端目錄為空 · 可直接從左側拖入檔案複製上傳",
                                            "Folder is empty · drag files here to copy",
                                            "フォルダーは空です・ドロップでコピー送信",
                                        )
                                    } else {
                                        l10n("没有匹配筛选条件的文件", "沒有符合篩選條件的檔案", "No matching files", "一致する項目がありません")
                                    }),
                            )
                        })
                        .children(rows),
                );

            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .pt(px(t.gap))
                .flex()
                .flex_col()
                .child(presentation::details_surface(table_inner, &t).flex_1().min_h_0())
                .into_any_element()
        };

        // ── 6. Optional Streaming Quick Preview Card ─────────────────────────────
        let preview_card = preview.map(|pv| {
            div()
                .w_full()
                .max_h(px(200.))
                .flex_none()
                .border_t_1()
                .border_color(divider_rgba)
                .bg(ui_style::surface(&t, t.panel))
                .p(px(10.))
                .flex()
                .flex_col()
                .gap(px(5.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(t.text))
                                .child(format!("{} · {}", pv.file_name, format_bytes(pv.size))),
                        )
                        .child(
                            div()
                                .id("remote-preview-close")
                                .size(px(20.))
                                .rounded(px(5.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.transfer_ui.remote_drawer.preview = None;
                                    cx.notify();
                                    cx.stop_propagation();
                                }))
                                .child(ui_style::glyph(Glyph::Close, 10., t.muted)),
                        ),
                )
                .child(
                    div()
                        .id("remote-preview-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .text_size(px(11.5))
                        .text_color(rgb(if pv.error.is_some() { 0xef4444 } else { t.muted }))
                        .child(if pv.loading {
                            l10n("流式拉取预览中…", "串流擷取預覽中…", "Streaming preview…", "プレビュー取得中…").to_owned()
                        } else if let Some(err) = pv.error {
                            err
                        } else {
                            pv.text_preview.unwrap_or_default()
                        }),
                )
        });

        // ── 7. Native Slim Status Bar ────────────────────────────────────────────
        let status_left = if !has_source || needs_pairing {
            l10n("远端文件分栏", "遠端檔案分欄", "Remote Pane", "リモートペイン").to_owned()
        } else if selected_rel.is_some() {
            format!("共 {total_visible} 项 · 已选 1 项")
        } else {
            format!("共 {total_visible} 项")
        };
        let footer = div()
            .w_full()
            .h(px(26.))
            .flex_none()
            .px(px(10.))
            .border_t_1()
            .border_color(divider_rgba)
            .bg(ui_style::surface(&t, common_header::chrome_color(&t)))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .text_size(px(10.5))
            .text_color(rgb(t.muted))
            .child(status_left)
            .child(l10n(
                "拖入默认复制 · 删除入回收站",
                "拖入預設複製 · 刪除入回收筒",
                "Drop to copy · Delete to Recycle Bin",
                "ドロップでコピー・削除はごみ箱へ",
            ));

        // ── 8. Native Right-Click Context Menu Overlay ───────────────────────────
        let ctx_menu_overlay = context_menu.map(|(pos, target_rel)| {
            self.render_remote_context_menu(pos, target_rel, perm, &t, radii, divider_rgba, cx)
        });

        let rid_key = current_root_id.clone();
        div()
            .id("remote-device-drawer")
            .relative()
            .w(px(width))
            .h_full()
            .min_h_0()
            .flex_none()
            .flex()
            .flex_col()
            .bg(ui_style::surface(&t, t.canvas))
            .border_l_1()
            .border_color(divider_rgba)
            .track_focus(&drawer_focus)
            .on_key_down(cx.listener(move |s, e: &KeyDownEvent, _, cx| {
                // Don't hijack typing when inline input or filter input has focus
                if s.transfer_ui.remote_drawer.inline_action.is_some() {
                    if e.keystroke.key == "enter" {
                        s.remote_drawer_commit_inline(cx);
                        cx.stop_propagation();
                    } else if e.keystroke.key == "escape" {
                        s.transfer_ui.remote_drawer.inline_action = None;
                        cx.notify();
                        cx.stop_propagation();
                    }
                    return;
                }
                match e.keystroke.key.as_str() {
                    "escape" => {
                        if s.transfer_ui.remote_drawer.context_menu.is_some() {
                            s.transfer_ui.remote_drawer.context_menu = None;
                            cx.notify();
                            cx.stop_propagation();
                        } else if s.transfer_ui.remote_drawer.preview.is_some() {
                            s.transfer_ui.remote_drawer.preview = None;
                            cx.notify();
                            cx.stop_propagation();
                        }
                    }
                    "f2" => {
                        s.remote_drawer_begin_rename(cx);
                        cx.stop_propagation();
                    }
                    "delete" => {
                        if s.transfer_ui.remote_drawer.permission.can_recycle() {
                            s.remote_drawer_recycle_selected(cx);
                            cx.stop_propagation();
                        }
                    }
                    "backspace" => {
                        s.remote_drawer_up(cx);
                        cx.stop_propagation();
                    }
                    "enter" => {
                        if let Some(sel) = s.transfer_ui.remote_drawer.selected_rel.clone()
                            && let Some((_, is_dir)) =
                                entry_order.iter().find(|(p, _)| *p == sel)
                        {
                            if *is_dir {
                                s.remote_drawer_navigate(rid_key.clone(), sel, true, cx);
                            } else {
                                s.remote_drawer_preview_selected(cx);
                            }
                            cx.stop_propagation();
                        }
                    }
                    "up" | "down" => {
                        if !entry_order.is_empty() {
                            let cur = s
                                .transfer_ui
                                .remote_drawer
                                .selected_rel
                                .as_deref()
                                .and_then(|sel| entry_order.iter().position(|(p, _)| p == sel));
                            let next = match (cur, e.keystroke.key.as_str()) {
                                (None, "down") => 0,
                                (None, _) => entry_order.len() - 1,
                                (Some(i), "down") => (i + 1).min(entry_order.len() - 1),
                                (Some(i), _) => i.saturating_sub(1),
                            };
                            s.transfer_ui.remote_drawer.selected_rel =
                                Some(entry_order[next].0.clone());
                            cx.notify();
                            cx.stop_propagation();
                        }
                    }
                    _ => {}
                }
            }))
            .drag_over::<FileDrag>(move |s, _, _, _| s.border_color(rgb(accent_bar_color)))
            .drag_over::<ExternalPaths>(move |s, _, _, _| s.border_color(rgb(accent_bar_color)))
            .on_drop(cx.listener(|s, drag: &FileDrag, _, cx| {
                let paths = s.drag_source_paths(drag);
                s.remote_drawer_upload_local_paths(paths, cx);
                cx.stop_propagation();
            }))
            .on_drop(cx.listener(|s, paths: &ExternalPaths, _, cx| {
                s.remote_drawer_upload_local_paths(paths.paths().to_vec(), cx);
                cx.stop_propagation();
            }))
            .child(header)
            .children(root_strip)
            .children(nav_and_toolbar)
            .children(inline_bar)
            .child(body)
            .children(preview_card)
            .child(footer)
            .children(ctx_menu_overlay)
            .into_any_element()
    }

    fn render_remote_launcher(
        &self,
        t: &fm_contracts::ThemeSnapshot,
        radii: ui_style::CornerRadii,
        divider_rgba: Rgba,
        accent_bar_color: u32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let peers = self.transfer_ui.snapshot.peers.clone();
        let davs = self.preferences.read(cx).prefs.transfer.webdav_servers.clone();
        let sftps = self.preferences.read(cx).prefs.transfer.sftp_servers.clone();
        let mut choices: Vec<AnyElement> = Vec::new();
        for (idx, peer) in peers.iter().enumerate() {
            if !peer.supports_fmlink() {
                continue;
            }
            let pid = peer.id.clone();
            choices.push(
                div()
                    .id(("drawer-pick-peer", idx))
                    .w_full()
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(radii.control))
                    .border_1()
                    .border_color(divider_rgba)
                    .bg(ui_style::surface(t, t.panel))
                    .cursor_pointer()
                    .hover(|d| d.border_color(rgb(accent_bar_color)))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.open_remote_peer(pid.clone(), cx);
                        cx.stop_propagation();
                    }))
                    .child(ui_style::glyph(Glyph::DesktopPc, 14., 0x10b981))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(t.text))
                            .child(peer.alias.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(rgb(t.muted))
                            .child(peer.ip.clone()),
                    )
                    .into_any_element(),
            );
        }
        for (idx, srv) in davs.iter().enumerate() {
            let sid = srv.id.clone();
            choices.push(
                div()
                    .id(("drawer-pick-dav", idx))
                    .w_full()
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(radii.control))
                    .border_1()
                    .border_color(divider_rgba)
                    .bg(ui_style::surface(t, t.panel))
                    .cursor_pointer()
                    .hover(|d| d.border_color(rgb(accent_bar_color)))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.open_remote_webdav(sid.clone(), cx);
                        cx.stop_propagation();
                    }))
                    .child(ui_style::glyph(Glyph::Files, 14., 0x3b82f6))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(rgb(t.text))
                            .child(srv.label.clone()),
                    )
                    .child(div().text_size(px(10.5)).text_color(rgb(0x3b82f6)).child("WebDAV"))
                    .into_any_element(),
            );
        }
        for (idx, srv) in sftps.iter().enumerate() {
            let sid = srv.id.clone();
            choices.push(
                div()
                    .id(("drawer-pick-sftp", idx))
                    .w_full()
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(radii.control))
                    .border_1()
                    .border_color(divider_rgba)
                    .bg(ui_style::surface(t, t.panel))
                    .cursor_pointer()
                    .hover(|d| d.border_color(rgb(accent_bar_color)))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.open_remote_sftp(sid.clone(), cx);
                        cx.stop_propagation();
                    }))
                    .child(ui_style::glyph(Glyph::Files, 14., 0x8b5cf6))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(rgb(t.text))
                            .child(srv.label.clone()),
                    )
                    .child(div().text_size(px(10.5)).text_color(rgb(0x8b5cf6)).child("SFTP"))
                    .into_any_element(),
            );
        }

        div()
            .flex_1()
            .w_full()
            .p(px(18.))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(10.))
            .child(
                div()
                    .size(px(42.))
                    .rounded(px(12.))
                    .bg(rgba((accent_bar_color << 8) | 0x1a))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(ui_style::glyph(Glyph::OpenPane, 19., accent_bar_color)),
            )
            .child(
                div()
                    .text_size(px(13.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(t.text))
                    .child("选择要实时浏览的远端设备"),
            )
            .child(
                div()
                    .text_center()
                    .text_size(px(11.5))
                    .text_color(rgb(t.muted))
                    .child("远端目录以原生文件栏呈现在右侧，不干扰左侧本地分屏；支持双向拖拽复制、右键菜单与快捷键操作。"),
            )
            .children(choices)
            .child(
                div()
                    .pt(px(4.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .id("drawer-launch-hub")
                            .px(px(12.))
                            .py(px(6.))
                            .rounded(px(radii.control))
                            .bg(rgb(t.accent))
                            .cursor_pointer()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(t.on_accent))
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.open_transfer_hub_window(Vec::new(), super::HubTab::Send, cx);
                                cx.stop_propagation();
                            }))
                            .child("打开快传添加设备"),
                    )
                    .child(
                        div()
                            .id("drawer-launch-srv")
                            .px(px(12.))
                            .py(px(6.))
                            .rounded(px(radii.control))
                            .border_1()
                            .border_color(divider_rgba)
                            .bg(ui_style::surface(t, t.panel))
                            .cursor_pointer()
                            .hover(|d| d.bg(ui_style::surface(t, t.hover)))
                            .text_size(px(11.5))
                            .text_color(rgb(t.text))
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.open_transfer_hub_window(Vec::new(), super::HubTab::Servers, cx);
                                cx.stop_propagation();
                            }))
                            .child("连接 WebDAV / SFTP"),
                    ),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_remote_pairing_gate(
        &self,
        t: &fm_contracts::ThemeSnapshot,
        radii: ui_style::CornerRadii,
        accent_bar_color: u32,
        pairing_busy: bool,
        pairing_status: Option<String>,
        error: Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .flex_1()
            .w_full()
            .p(px(20.))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.))
            .child(
                div()
                    .size(px(46.))
                    .rounded(px(13.))
                    .bg(rgba((accent_bar_color << 8) | 0x1e))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(ui_style::glyph(Glyph::Shield, 22., accent_bar_color)),
            )
            .child(
                div()
                    .text_size(px(13.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(t.text))
                    .child(l10n("需要首次安全配对", "需要首次安全配對", "First-time Pairing Required", "初回ペアリングが必要です")),
            )
            .child(
                div()
                    .text_center()
                    .text_size(px(11.5))
                    .text_color(rgb(t.muted))
                    .child(l10n(
                        "点击下方按钮向对方电脑发送配对请求，对方确认后即可像本地文件栏一样实时浏览、双向复制与管理目录。",
                        "點擊下方按鈕向對方電腦傳送配對要求，對方確認後即可即時瀏覽、雙向複製及管理目錄。",
                        "Send a pairing request to live-browse and transfer files like a native local pane.",
                        "相手 PC へペアリング要求を送信します。承認後、リアルタイム閲覧と送受信が可能になります。",
                    )),
            )
            .when_some(pairing_status, |d, msg| {
                d.child(
                    div()
                        .px(px(10.))
                        .py(px(6.))
                        .rounded(px(radii.control))
                        .bg(rgba((accent_bar_color << 8) | 0x18))
                        .text_size(px(11.5))
                        .text_color(rgb(accent_bar_color))
                        .child(msg),
                )
            })
            .when_some(error, |d, err| {
                d.child(
                    div()
                        .px(px(10.))
                        .py(px(6.))
                        .rounded(px(radii.control))
                        .bg(rgba((0xef4444 << 8) | 0x18))
                        .text_size(px(11.5))
                        .text_color(rgb(0xef4444))
                        .child(err),
                )
            })
            .child(
                div()
                    .id("remote-drawer-start-pair")
                    .px(px(16.))
                    .py(px(7.))
                    .rounded(px(radii.control))
                    .bg(rgb(t.accent))
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(t.on_accent))
                    .when(!pairing_busy, |d| {
                        d.cursor_pointer()
                            .hover(|d| d.opacity(0.92))
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.remote_drawer_request_pairing(cx);
                                cx.stop_propagation();
                            }))
                    })
                    .child(if pairing_busy {
                        l10n("等待对方确认…", "等待對方確認…", "Waiting for approval…", "承認待ち…")
                    } else {
                        l10n("发起安全配对请求", "發起安全配對要求", "Request Pairing", "ペアリングを要求")
                    }),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_remote_context_menu(
        &self,
        _pos: Point<Pixels>,
        target_rel: Option<String>,
        perm: fm_transfer::RemotePermission,
        t: &fm_contracts::ThemeSnapshot,
        radii: ui_style::CornerRadii,
        divider_rgba: Rgba,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let menu_item = |id: &'static str,
                         icon: Glyph,
                         label: &'static str,
                         shortcut: &'static str,
                         danger: bool,
                         enabled: bool,
                         run: fn(&mut Browser, &mut Context<Browser>),
                         cx: &mut Context<Self>| {
            let fg = if !enabled {
                t.muted
            } else if danger {
                0xef4444
            } else {
                t.text
            };
            div()
                .id(id)
                .w_full()
                .h(px(28.))
                .px(px(9.))
                .rounded(px(radii.control - 1.5))
                .flex()
                .items_center()
                .gap(px(8.))
                .when(enabled, |d| {
                    d.cursor_pointer()
                        .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.transfer_ui.remote_drawer.context_menu = None;
                            run(s, cx);
                            cx.stop_propagation();
                        }))
                })
                .when(!enabled, |d| d.opacity(0.45))
                .child(ui_style::glyph(icon, 12., if danger && enabled { 0xef4444 } else if enabled { t.accent } else { t.muted }))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(12.))
                        .text_color(rgb(fg))
                        .child(label),
                )
                .when(!shortcut.is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(px(10.5))
                            .text_color(rgb(t.muted))
                            .child(shortcut),
                    )
                })
        };

        let is_item = target_rel.is_some();
        let is_dir = target_rel
            .as_deref()
            .and_then(|rel| {
                self.transfer_ui
                    .remote_drawer
                    .entries
                    .iter()
                    .find(|e| e.rel_path == rel)
            })
            .is_some_and(|e| e.is_dir);

        let menu_box = div()
            .w(px(196.))
            .p(px(4.))
            .rounded(px(radii.surface))
            .border_1()
            .border_color(divider_rgba)
            .bg(ui_style::floating_material(t))
            .shadow(ui_style::elevation::shadows(
                t,
                ui_style::elevation::Elevation::Popover,
            ))
            .flex()
            .flex_col()
            .gap(px(1.))
            .when(is_item, |d| {
                d.child(menu_item(
                    "remote-ctx-open",
                    if is_dir { Glyph::Open } else { Glyph::Preview },
                    if is_dir { "打开文件夹" } else { "流式预览" },
                    "Enter",
                    false,
                    true,
                    |s, cx| {
                        if let Some(sel) = s.transfer_ui.remote_drawer.selected_rel.clone() {
                            let is_d = s
                                .transfer_ui
                                .remote_drawer
                                .entries
                                .iter()
                                .find(|e| e.rel_path == sel)
                                .is_some_and(|e| e.is_dir);
                            if is_d {
                                let rid = s.transfer_ui.remote_drawer.current_root_id.clone();
                                s.remote_drawer_navigate(rid, sel, true, cx);
                            } else {
                                s.remote_drawer_preview_selected(cx);
                            }
                        }
                    },
                    cx,
                ))
                .when(!is_dir, |d| {
                    d.child(menu_item(
                        "remote-ctx-download",
                        Glyph::Download,
                        "复制到本地目录",
                        "",
                        false,
                        true,
                        |s, cx| s.remote_drawer_download_selected(cx),
                        cx,
                    ))
                })
                .child(div().my(px(2.)).h(px(1.)).bg(divider_rgba))
                .child(menu_item(
                    "remote-ctx-rename",
                    Glyph::Rename,
                    "重命名",
                    "F2",
                    false,
                    perm.can_write(),
                    |s, cx| s.remote_drawer_begin_rename(cx),
                    cx,
                ))
                .child(menu_item(
                    "remote-ctx-recycle",
                    Glyph::Recycle,
                    "移入对方回收站",
                    "Del",
                    true,
                    perm.can_recycle(),
                    |s, cx| s.remote_drawer_recycle_selected(cx),
                    cx,
                ))
            })
            .when(!is_item, |d| {
                d.child(menu_item(
                    "remote-ctx-mkdir",
                    Glyph::NewFolder,
                    "新建文件夹",
                    "",
                    false,
                    perm.can_write(),
                    |s, cx| s.remote_drawer_begin_new_folder(cx),
                    cx,
                ))
                .child(menu_item(
                    "remote-ctx-upload",
                    Glyph::Upload,
                    "上传本地选中项",
                    "",
                    false,
                    perm.can_write(),
                    |s, cx| {
                        let paths = s.selected_local_paths_for_transfer();
                        s.remote_drawer_upload_local_paths(paths, cx);
                    },
                    cx,
                ))
                .child(div().my(px(2.)).h(px(1.)).bg(divider_rgba))
                .child(menu_item(
                    "remote-ctx-refresh",
                    Glyph::Refresh,
                    "刷新目录",
                    "",
                    false,
                    true,
                    |s, cx| s.remote_drawer_refresh(cx),
                    cx,
                ))
            });

        let menu_y = f32::from(_pos.y).clamp(96.0, 520.0);
        div()
            .id("remote-ctx-backdrop")
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, _, _, cx| {
                    s.transfer_ui.remote_drawer.context_menu = None;
                    cx.notify();
                    cx.stop_propagation();
                }),
            )
            .child(
                div()
                    .absolute()
                    .top(px(menu_y))
                    .right(px(14.))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(menu_box),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn remote_nav_icon_btn(
        &self,
        id: &'static str,
        glyph: Glyph,
        enabled: bool,
        tip: &'static str,
        t: &fm_contracts::ThemeSnapshot,
        run: fn(&mut Browser, &mut Context<Browser>),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t_tip = t.clone();
        div()
            .id(id)
            .size(px(26.))
            .flex_none()
            .rounded(px(ui_style::CornerRadii::new(t).control - 1.))
            .flex()
            .items_center()
            .justify_center()
            .tooltip(move |_, cx| {
                cx.new(|_| ui_style::Hint {
                    text: tip.into(),
                    theme: t_tip.clone(),
                })
                .into()
            })
            .when(enabled, |d| {
                d.cursor_pointer()
                    .hover(|d| d.bg(ui_style::surface(t, t.hover)))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        run(s, cx);
                        cx.stop_propagation();
                    }))
            })
            .when(!enabled, |d| d.opacity(0.4))
            .child(ui_style::glyph(
                glyph,
                12.,
                if enabled { t.text } else { t.muted },
            ))
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn remote_cmd_btn(
        &self,
        id: &'static str,
        glyph: Glyph,
        tip: &'static str,
        enabled: bool,
        accent: bool,
        t: &fm_contracts::ThemeSnapshot,
        run: fn(&mut Browser, &mut Context<Browser>),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t_tip = t.clone();
        div()
            .id(id)
            .size(px(26.))
            .flex_none()
            .rounded(px(ui_style::CornerRadii::new(t).control - 1.))
            .flex()
            .items_center()
            .justify_center()
            .tooltip(move |_, cx| {
                cx.new(|_| ui_style::Hint {
                    text: tip.into(),
                    theme: t_tip.clone(),
                })
                .into()
            })
            .when(enabled, |d| {
                d.cursor_pointer()
                    .hover(|d| d.bg(ui_style::surface(t, t.hover)))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        run(s, cx);
                        cx.stop_propagation();
                    }))
            })
            .when(!enabled, |d| d.opacity(0.38))
            .child(ui_style::glyph(
                glyph,
                12.5,
                if !enabled {
                    t.muted
                } else if accent {
                    t.accent
                } else {
                    t.text
                },
            ))
            .into_any_element()
    }
}
