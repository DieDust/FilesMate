//! Right Remote Device Pane — built directly with FilesMate's OWN native chrome & Details components
//! (`chrome_ui::action`, `chrome_ui::toolbar`, `chrome_ui::status`, `ui_icons::file_icon`,
//!  `presentation::main_details_theme`, `presentation::DetailsMetrics::main`, `presentation::header_frame`,
//!  `presentation::details_surface`, `presentation::details_band`, `table_parts::name_content`,
//!  `table_parts::type_cell`, `table_parts::type_badge`, `table_parts::metadata_cell`),
//! swapping only the backing data source to FM-Link QUIC / WebDAV / SFTP.

use super::{RemoteInlineAction, RemoteSortCol, l10n, permission_label};
use crate::{
    Browser, FileDrag, chrome_ui as chrome, columns,
    ui_catalog::Glyph,
    ui_icons, ui_style,
    views::presentation::{self, table_parts},
};
use fm_settings::Column;
use fm_transfer::{RemoteEntry, RemoteRootKind, format_bytes};
use gpui::{prelude::*, *};
use std::path::Path;

fn remote_type_badge_label(entry: &RemoteEntry) -> String {
    if entry.is_dir {
        return fm_settings::localization::tr("文件夹").to_owned();
    }
    let ext = Path::new(&entry.name)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    if ext.is_empty() {
        fm_settings::localization::tr("文件").to_owned()
    } else {
        ext.to_ascii_uppercase()
    }
}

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
        Some(self.render_remote_drawer_panel(cx))
    }

    fn render_remote_drawer_panel(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let dt = presentation::main_details_theme(&t);
        let details = presentation::DetailsMetrics::main(&dt);
        let m = chrome::metrics(&t);
        let radii = ui_style::CornerRadii::new(&t);
        let alternating = self.preferences.read(cx).prefs.view.alternating_rows;

        let rd = &self.transfer_ui.remote_drawer;
        let expanded_wide = rd.expanded_wide;
        let width = if expanded_wide { 620. } else { 508. };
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
            b.is_dir.cmp(&a.is_dir).then_with(|| {
                let ord = match sort_col {
                    RemoteSortCol::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                    RemoteSortCol::Type => {
                        remote_type_badge_label(a).cmp(&remote_type_badge_label(b))
                    }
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
        let has_sel = selected_rel.is_some();
        let filter_input = rd.filter_input.clone();
        let inline_input = rd.inline_input.clone();
        let active_root_label = roots
            .iter()
            .find(|r| r.id == current_root_id)
            .map(|r| r.label.clone())
            .unwrap_or_else(|| "/".to_owned());

        // ── 1. Native Pane Navigation & Breadcrumb Address Bar (matches main address bar!) ──
        let segments: Vec<(String, String)> = {
            let mut acc = Vec::new();
            let mut running = String::new();
            for part in current_rel_path
                .trim_matches('/')
                .split('/')
                .filter(|s| !s.is_empty())
            {
                if !running.is_empty() {
                    running.push('/');
                }
                running.push_str(part);
                acc.push((part.to_owned(), running.clone()));
            }
            acc
        };
        let root_for_crumb = current_root_id.clone();
        let peer_tooltip = if proto.is_empty() {
            title.clone()
        } else {
            format!("{title} · {proto} · {}", permission_label(perm))
        };
        let t_peer_tip = t.clone();

        let nav_bar = div()
            .w_full()
            .h(px(chrome::navigation_height(&t).min(40.)))
            .flex_none()
            .px(px(m.gap))
            .border_b_1()
            .border_color(rgba((t.border << 8) | 0x45))
            .flex()
            .items_center()
            .gap(px(m.gap * 0.5))
            // Native chrome Back / Forward / Up / Refresh buttons
            .when(has_source && !needs_pairing, |row| {
                row.child(
                    chrome::action("remote-back", l10n("后退", "上一頁", "Back", "戻る"), Glyph::Back.into(), false, can_back, false, &t)
                        .when(can_back, |b| {
                            b.on_click(cx.listener(|s, _, _, cx| {
                                s.remote_drawer_history(false, cx);
                                cx.stop_propagation();
                            }))
                        }),
                )
                .child(
                    chrome::action("remote-forward", l10n("前进", "下一頁", "Forward", "進む"), Glyph::Forward.into(), false, can_fwd, false, &t)
                        .when(can_fwd, |b| {
                            b.on_click(cx.listener(|s, _, _, cx| {
                                s.remote_drawer_history(true, cx);
                                cx.stop_propagation();
                            }))
                        }),
                )
                .child(
                    chrome::action("remote-up", l10n("上一级", "上一層", "Up", "上へ"), Glyph::Up.into(), false, can_up, false, &t)
                        .when(can_up, |b| {
                            b.on_click(cx.listener(|s, _, _, cx| {
                                s.remote_drawer_up(cx);
                                cx.stop_propagation();
                            }))
                        }),
                )
                .child(
                    chrome::action("remote-refresh", l10n("刷新", "重新整理", "Refresh", "更新"), Glyph::Refresh.into(), false, true, false, &t)
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.remote_drawer_refresh(cx);
                            cx.stop_propagation();
                        })),
                )
            })
            // Native rounded address bar pill containing Remote Device Badge + Clickable Breadcrumbs
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(m.input_height.min(30.)))
                    .px(px(6.))
                    .rounded(px(m.address_radius))
                    .border_1()
                    .border_color(rgb(t.border))
                    .bg(ui_style::surface(&t, t.panel))
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .child(
                        div()
                            .id("remote-addr-device")
                            .px(px(6.))
                            .py(px(2.))
                            .rounded(px(radii.row))
                            .bg(rgba((t.accent << 8) | 0x16))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .flex_none()
                            .tooltip(move |_, cx| {
                                cx.new(|_| ui_style::Hint {
                                    text: peer_tooltip.clone(),
                                    theme: t_peer_tip.clone(),
                                })
                                .into()
                            })
                            .child(ui_style::glyph(Glyph::DesktopPc, 11.5, t.accent))
                            .child(
                                div()
                                    .max_w(px(108.))
                                    .truncate()
                                    .text_size(px(chrome::ChromeRoles::LABEL))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(t.accent))
                                    .child(title),
                            ),
                    )
                    .when(has_source && !needs_pairing, |bar| {
                        let rid = root_for_crumb.clone();
                        bar.child(ui_style::glyph(Glyph::ChevronRight, 9.5, t.muted))
                            .child(
                                div()
                                    .id("remote-crumb-root")
                                    .px(px(5.))
                                    .py(px(2.))
                                    .rounded(px(radii.row))
                                    .cursor_pointer()
                                    .hover(|s| {
                                        s.bg(ui_style::role_surface(
                                            &t,
                                            ui_style::SurfaceRole::ControlHover,
                                        ))
                                    })
                                    .text_size(px(chrome::ChromeRoles::NAVIGATION))
                                    .text_color(rgb(if segments.is_empty() { t.text } else { t.muted }))
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        s.remote_drawer_navigate(rid.clone(), String::new(), true, cx);
                                        cx.stop_propagation();
                                    }))
                                    .child(active_root_label),
                            )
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
                                            .max_w(px(104.))
                                            .px(px(5.))
                                            .py(px(2.))
                                            .rounded(px(radii.row))
                                            .cursor_pointer()
                                            .hover(|s| {
                                                s.bg(ui_style::role_surface(
                                                    &t,
                                                    ui_style::SurfaceRole::ControlHover,
                                                ))
                                            })
                                            .truncate()
                                            .text_size(px(chrome::ChromeRoles::NAVIGATION))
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
                            }))
                    }),
            )
            // Native chrome pane width toggle & close controls
            .child(
                chrome::action(
                    "remote-drawer-wide",
                    if expanded_wide {
                        l10n("标准分栏宽度", "標準分欄寬度", "Standard split", "標準幅")
                    } else {
                        l10n("加宽远端分栏", "加寬遠端分欄", "Wider split", "幅を広げる")
                    },
                    if expanded_wide {
                        Glyph::ClosePane.into()
                    } else {
                        Glyph::OpenPane.into()
                    },
                    false,
                    true,
                    expanded_wide,
                    &t,
                )
                .on_click(cx.listener(|s, _, _, cx| {
                    s.transfer_ui.remote_drawer.expanded_wide =
                        !s.transfer_ui.remote_drawer.expanded_wide;
                    cx.notify();
                    cx.stop_propagation();
                })),
            )
            .child(
                chrome::action(
                    "remote-drawer-close",
                    l10n("关闭远端分栏", "關閉遠端分欄", "Close remote pane", "閉じる"),
                    Glyph::Close.into(),
                    false,
                    true,
                    false,
                    &t,
                )
                .on_click(cx.listener(|s, _, _, cx| {
                    s.transfer_ui.remote_drawer.open = false;
                    s.transfer_ui.remote_drawer.context_menu = None;
                    cx.notify();
                    cx.stop_propagation();
                })),
            );

        // ── 2. Native `chrome::toolbar` (EXACT same toolbar component & primary button as left pane!) ──
        let native_toolbar = (has_source && !needs_pairing).then(|| {
            let mut left_controls: Vec<AnyElement> = Vec::new();
            // Primary green "新建" button — identical to the left pane's "新建" button!
            left_controls.push(
                chrome::action_with_emphasis(
                    "remote-act-mkdir",
                    l10n("新建", "新增", "New", "新規"),
                    Glyph::NewFolder.into(),
                    true,
                    perm.can_write(),
                    false,
                    true,
                    &t,
                )
                .when(perm.can_write(), |b| {
                    b.on_click(cx.listener(|s, _, _, cx| {
                        s.remote_drawer_begin_new_folder(cx);
                        cx.stop_propagation();
                    }))
                })
                .into_any_element(),
            );
            left_controls.push(
                chrome::action(
                    "remote-act-upload",
                    l10n("上传本地选中项到此目录", "上傳本機選取項目到此目錄", "Upload local selection", "アップロード"),
                    Glyph::Upload.into(),
                    false,
                    perm.can_write(),
                    false,
                    &t,
                )
                .when(perm.can_write(), |b| {
                    b.on_click(cx.listener(|s, _, _, cx| {
                        let paths = s.selected_local_paths_for_transfer();
                        s.remote_drawer_upload_local_paths(paths, cx);
                        cx.stop_propagation();
                    }))
                })
                .into_any_element(),
            );
            left_controls.push(
                chrome::action(
                    "remote-act-download",
                    l10n("复制到当前本地目录", "複製到目前本機目錄", "Copy to local folder", "ローカルへコピー"),
                    Glyph::Download.into(),
                    false,
                    has_sel,
                    false,
                    &t,
                )
                .when(has_sel, |b| {
                    b.on_click(cx.listener(|s, _, _, cx| {
                        s.remote_drawer_download_selected(cx);
                        cx.stop_propagation();
                    }))
                })
                .into_any_element(),
            );
            left_controls.push(
                chrome::action(
                    "remote-act-rename",
                    l10n("重命名 (F2)", "重新命名 (F2)", "Rename (F2)", "名前変更 (F2)"),
                    Glyph::Rename.into(),
                    false,
                    has_sel && perm.can_write(),
                    false,
                    &t,
                )
                .when(has_sel && perm.can_write(), |b| {
                    b.on_click(cx.listener(|s, _, _, cx| {
                        s.remote_drawer_begin_rename(cx);
                        cx.stop_propagation();
                    }))
                })
                .into_any_element(),
            );
            left_controls.push(
                chrome::action(
                    "remote-act-recycle",
                    l10n("移入对方回收站 (Delete)", "移至對方回收筒 (Delete)", "Move to peer Recycle Bin", "相手のごみ箱へ"),
                    Glyph::Recycle.into(),
                    false,
                    has_sel && perm.can_recycle(),
                    false,
                    &t,
                )
                .when(has_sel && perm.can_recycle(), |b| {
                    b.on_click(cx.listener(|s, _, _, cx| {
                        s.remote_drawer_recycle_selected(cx);
                        cx.stop_propagation();
                    }))
                })
                .into_any_element(),
            );
            left_controls.push(
                chrome::action(
                    "remote-act-preview",
                    l10n("流式预览", "串流預覽", "Preview", "プレビュー"),
                    Glyph::Preview.into(),
                    false,
                    has_sel,
                    preview.is_some(),
                    &t,
                )
                .when(has_sel, |b| {
                    b.on_click(cx.listener(|s, _, _, cx| {
                        s.remote_drawer_preview_selected(cx);
                        cx.stop_propagation();
                    }))
                })
                .into_any_element(),
            );

            // Right side of toolbar: shared root pills (if >1) + compact filter input
            let mut right_controls: Vec<AnyElement> = Vec::new();
            if roots.len() > 1 {
                for (idx, root) in roots.iter().enumerate() {
                    let is_active = root.id == current_root_id;
                    let rid = root.id.clone();
                    let icon: chrome::Icon = match root.kind {
                        RemoteRootKind::Inbox => Glyph::Download.into(),
                        RemoteRootKind::ActiveFolder => Glyph::Open.into(),
                        RemoteRootKind::Drive => Glyph::DesktopPc.into(),
                        RemoteRootKind::WebDav | RemoteRootKind::Sftp => Glyph::Files.into(),
                        RemoteRootKind::Folder => Glyph::Folder.into(),
                    };
                    right_controls.push(
                        chrome::action(
                            ("remote-root-pill", idx),
                            root.label.clone(),
                            icon,
                            true,
                            true,
                            is_active,
                            &t,
                        )
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.transfer_ui.remote_drawer.context_menu = None;
                            s.remote_drawer_navigate(rid.clone(), String::new(), true, cx);
                            cx.stop_propagation();
                        }))
                        .into_any_element(),
                    );
                }
            }
            right_controls.push(
                div()
                    .w(px(if expanded_wide { 132. } else { 84. }))
                    .h(px(m.control_height))
                    .child(filter_input)
                    .into_any_element(),
            );

            div()
                .w_full()
                .h(px(m.toolbar_height))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(m.gap))
                .px(px(m.gap))
                .child(
                    div()
                        .id("remote-toolbar-left")
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(chrome::ChromeRoles::TOOL_GAP))
                        .children(left_controls),
                )
                .child(
                    div()
                        .id("remote-toolbar-right")
                        .flex_1()
                        .min_w_0()
                        .overflow_x_scroll()
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(px(chrome::ChromeRoles::TOOL_GAP))
                        .children(right_controls),
                )
        });

        // ── 3. Inline New Folder / Rename Editor Bar ─────────────────────────────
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
                .px(px(m.gap))
                .py(px(5.))
                .border_b_1()
                .border_color(rgba((t.border << 8) | 0x45))
                .bg(rgba((t.accent << 8) | 0x10))
                .flex()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .text_size(px(chrome::ChromeRoles::LABEL))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(t.text))
                        .child(label),
                )
                .child(div().flex_1().min_w_0().h(px(m.control_height)).child(inline_input))
                .child(
                    chrome::action_with_emphasis(
                        "remote-inline-ok",
                        l10n("确定", "確定", "OK", "確定"),
                        Glyph::Check.into(),
                        true,
                        true,
                        false,
                        true,
                        &t,
                    )
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.remote_drawer_commit_inline(cx);
                        cx.stop_propagation();
                    })),
                )
                .child(
                    chrome::action(
                        "remote-inline-cancel",
                        l10n("取消", "取消", "Cancel", "キャンセル"),
                        Glyph::Close.into(),
                        false,
                        true,
                        false,
                        &t,
                    )
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.transfer_ui.remote_drawer.inline_action = None;
                        cx.notify();
                        cx.stop_propagation();
                    })),
                )
        });

        // ── 4. Main Content: Launcher OR Pairing OR Native FilesMate Details Table! ──
        let body: AnyElement = if !has_source {
            self.render_remote_launcher(&t, radii, cx)
        } else if needs_pairing {
            self.render_remote_pairing_gate(&t, radii, pairing_busy, pairing_status, error.clone(), cx)
        } else {
            // Exact FilesMate columns::Layout matching the left pane (Name | Type | Size | Modified)
            let inner_w = (width - dt.gap * 2. - 2.).max(320.);
            let left_pad = dt.gap;
            let right_pad = dt.gap;
            let type_w = 72.;
            let size_w = 68.;
            let mod_w = if expanded_wide { 150. } else { 142. };
            let name_w = (inner_w - left_pad - right_pad - type_w - size_w - mod_w).max(148.);
            let layout = columns::Layout {
                cells: vec![
                    (Column::Name, name_w),
                    (Column::Type, type_w),
                    (Column::Size, size_w),
                    (Column::Modified, mod_w),
                ],
                content_width: left_pad + name_w + type_w + size_w + mod_w + right_pad,
                gap: 0.,
                left: left_pad,
                right: right_pad,
            };
            let name_leading = presentation::name_leading_with(&layout, &dt, &details);
            let name_inset = table_parts::name_inset(&layout, &dt, &details);
            let row_h = dt.row_height;
            let row_radius = presentation::file_row_radius(&dt, row_h);

            // Native `presentation::header_frame` with clickable sortable column headers + vertical hairlines
            let col_header = presentation::header_frame(&layout, &dt)
                .w(px(layout.content_width))
                .min_w_full()
                .children(layout.cells.iter().enumerate().map(|(cidx, &(col, col_w))| {
                    let target_sort = match col {
                        Column::Name => RemoteSortCol::Name,
                        Column::Type => RemoteSortCol::Type,
                        Column::Size => RemoteSortCol::Size,
                        _ => RemoteSortCol::Modified,
                    };
                    let active = sort_col == target_sort;
                    let inset_l = if col == Column::Name {
                        name_leading
                    } else {
                        details.cell_padding
                    };
                    let is_last = cidx + 1 == layout.cells.len();
                    div()
                        .id(("remote-col-hdr", cidx))
                        .relative()
                        .w(px(col_w))
                        .h_full()
                        .flex_none()
                        .min_w_0()
                        .overflow_hidden()
                        .pl(px(inset_l))
                        .pr(px(details.cell_padding))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .when(col == Column::Size, |d| d.justify_end().text_right())
                        .when(col == Column::Type && !details.left_align_type, |d| {
                            d.justify_center()
                        })
                        .text_color(rgb(if active { dt.text } else { dt.muted }))
                        .hover(|s| s.text_color(rgb(dt.text)))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            let rd = &mut s.transfer_ui.remote_drawer;
                            if rd.sort_col == target_sort {
                                rd.sort_asc = !rd.sort_asc;
                            } else {
                                rd.sort_col = target_sort;
                                rd.sort_asc = matches!(target_sort, RemoteSortCol::Name | RemoteSortCol::Type);
                            }
                            cx.notify();
                            cx.stop_propagation();
                        }))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .child(presentation::column_heading(col)),
                        )
                        .when(active, |d| {
                            d.child(ui_style::glyph(
                                if sort_asc {
                                    Glyph::SortAscending
                                } else {
                                    Glyph::SortDescending
                                },
                                9.,
                                dt.muted,
                            ))
                        })
                        .when(!is_last, |d| {
                            d.child(
                                div()
                                    .absolute()
                                    .right_0()
                                    .top(px(6.))
                                    .bottom(px(6.))
                                    .w(px(1.))
                                    .bg(rgba((dt.border << 8) | 0x45)),
                            )
                        })
                }));

            // Native FilesMate Details Rows built with `table_parts` + `ui_icons::file_icon` + `type_badge`!
            let rows = entries.into_iter().enumerate().map(|(idx, entry)| {
                let is_sel = selected_rel.as_deref() == Some(entry.rel_path.as_str());
                let rel_click = entry.rel_path.clone();
                let rel_dbl = entry.rel_path.clone();
                let rel_ctx = entry.rel_path.clone();
                let is_dir = entry.is_dir;
                let rid = current_root_id.clone();

                let icon = ui_icons::file_icon(&entry.name, is_dir, details.icon_size)
                    .into_any_element();
                let label = crate::ui_elided_label::label(
                    entry.name.clone(),
                    dt.font_size,
                    crate::ui_elided_label::Elide::Tail,
                )
                .into_any_element();
                let badge_label = remote_type_badge_label(&entry);
                let size_text = if is_dir {
                    String::new()
                } else {
                    columns::format_size(entry.size)
                };
                let mod_text = if entry.modified_ms == 0 {
                    "—".to_owned()
                } else {
                    columns::format_local_timestamp(entry.modified_ms)
                };

                let hover_fill = presentation::file_row_hover(&dt, is_sel);
                let base_row = div()
                    .id(("remote-entry-row", idx))
                    .h(px(row_h))
                    .pl(px(layout.left))
                    .pr(px(layout.right))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .when(is_sel, |d| {
                        d.rounded(px(row_radius))
                            .bg(ui_style::role_surface(&dt, ui_style::SurfaceRole::FileSelected))
                    });
                let banded = if is_sel {
                    base_row.w_full()
                } else {
                    presentation::details_band(base_row, idx, alternating, &dt)
                };

                banded
                    .hover(move |d| d.bg(hover_fill))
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
                    // Column 1: Name (real `table_parts::name_content` + `ui_icons::file_icon`)
                    .child(
                        table_parts::cell(Column::Name, name_w, &dt)
                            .child(table_parts::name_content(name_w, name_inset, icon, label, &details)),
                    )
                    // Column 2: Type (real `table_parts::type_cell` + `table_parts::type_badge`!)
                    .child(
                        table_parts::type_cell(table_parts::cell(Column::Type, type_w, &dt), type_w, &details)
                            .child(table_parts::type_badge(
                                badge_label,
                                &entry.name,
                                is_dir,
                                is_sel,
                                1.0,
                                &dt,
                                &details,
                            )),
                    )
                    // Column 3: Size (real `table_parts::metadata_cell`)
                    .child(table_parts::metadata_cell(
                        table_parts::cell(Column::Size, size_w, &dt),
                        Column::Size,
                        size_text,
                        &dt,
                        &details,
                    ))
                    // Column 4: Modified (real `table_parts::metadata_cell`)
                    .child(table_parts::metadata_cell(
                        table_parts::cell(Column::Modified, mod_w, &dt),
                        Column::Modified,
                        mod_text,
                        &dt,
                        &details,
                    ))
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
                                    .text_size(px(dt.font_size))
                                    .text_color(rgb(dt.muted))
                                    .child(l10n("正在加载远端目录…", "正在載入遠端目錄…", "Loading…", "読み込み中…")),
                            )
                        })
                        .when(!loading && total_visible == 0, |d| {
                            d.child(
                                div()
                                    .px(px(12.))
                                    .py(px(28.))
                                    .text_center()
                                    .text_size(px(dt.font_size))
                                    .text_color(rgb(dt.muted))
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

            presentation::details_surface(table_inner, &dt)
                .flex_1()
                .min_h_0()
                .into_any_element()
        };

        // ── 5. Optional Streaming Quick Preview Card ─────────────────────────────
        let preview_card = preview.map(|pv| {
            div()
                .w_full()
                .max_h(px(200.))
                .flex_none()
                .border_t_1()
                .border_color(rgb(t.border))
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
                            chrome::action("remote-preview-close", "关闭预览", Glyph::Close.into(), false, true, false, &t)
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.transfer_ui.remote_drawer.preview = None;
                                    cx.notify();
                                    cx.stop_propagation();
                                })),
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

        // ── 6. Native `chrome::status` Bar (EXACT same component as main window bottom bar!) ──
        let status_left = if !has_source || needs_pairing {
            l10n("远端文件分栏", "遠端檔案分欄", "Remote Pane", "リモートペイン").to_owned()
        } else if has_sel {
            format!("{total_visible} 项 · 已选择 1")
        } else {
            format!("{total_visible} 项")
        };
        let status_right = div()
            .text_color(rgb(t.muted))
            .child(l10n(
                "拖入默认复制 · 删除入回收站",
                "拖入預設複製 · 刪除入回收筒",
                "Drop to copy · Delete to Recycle Bin",
                "ドロップでコピー・削除はごみ箱へ",
            ))
            .into_any_element();
        let footer = chrome::status(status_left, status_right, &t);

        // ── 7. Native Right-Click Context Menu Overlay ───────────────────────────
        let ctx_menu_overlay = context_menu.map(|(pos, target_rel)| {
            self.render_remote_context_menu(pos, target_rel, perm, &t, radii, cx)
        });

        let rid_key = current_root_id.clone();
        let accent = t.accent;
        div()
            .id("remote-device-drawer")
            .relative()
            .w(px(width))
            .h_full()
            .min_h_0()
            .flex_none()
            .flex()
            .flex_col()
            .bg(ui_style::underlay_surface(&t, t.panel))
            .border_l_1()
            .border_color(rgb(t.border))
            .track_focus(&drawer_focus)
            .on_key_down(cx.listener(move |s, e: &KeyDownEvent, _, cx| {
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
            .drag_over::<FileDrag>(move |s, _, _, _| s.border_color(rgb(accent)))
            .drag_over::<ExternalPaths>(move |s, _, _, _| s.border_color(rgb(accent)))
            .on_drop(cx.listener(|s, drag: &FileDrag, _, cx| {
                let paths = s.drag_source_paths(drag);
                s.remote_drawer_upload_local_paths(paths, cx);
                cx.stop_propagation();
            }))
            .on_drop(cx.listener(|s, paths: &ExternalPaths, _, cx| {
                s.remote_drawer_upload_local_paths(paths.paths().to_vec(), cx);
                cx.stop_propagation();
            }))
            .child(nav_bar)
            .children(native_toolbar)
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
                    .border_color(rgb(t.border))
                    .bg(ui_style::surface(t, t.panel))
                    .cursor_pointer()
                    .hover(|d| d.border_color(rgb(t.accent)))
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
                    .border_color(rgb(t.border))
                    .bg(ui_style::surface(t, t.panel))
                    .cursor_pointer()
                    .hover(|d| d.border_color(rgb(t.accent)))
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
                    .border_color(rgb(t.border))
                    .bg(ui_style::surface(t, t.panel))
                    .cursor_pointer()
                    .hover(|d| d.border_color(rgb(t.accent)))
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
                    .bg(rgba((t.accent << 8) | 0x18))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(ui_style::glyph(Glyph::OpenPane, 19., t.accent)),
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
                    .child("远端目录直接以 FilesMate 原生列表呈现在右侧，不干扰左侧分屏。"),
            )
            .children(choices)
            .child(
                div()
                    .pt(px(4.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        chrome::action_with_emphasis(
                            "drawer-launch-hub",
                            "打开快传添加设备",
                            Glyph::Share.into(),
                            true,
                            true,
                            false,
                            true,
                            t,
                        )
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.open_transfer_hub_window(Vec::new(), super::HubTab::Send, cx);
                            cx.stop_propagation();
                        })),
                    )
                    .child(
                        chrome::action(
                            "drawer-launch-srv",
                            "连接 WebDAV / SFTP",
                            Glyph::Files.into(),
                            true,
                            true,
                            false,
                            t,
                        )
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.open_transfer_hub_window(Vec::new(), super::HubTab::Servers, cx);
                            cx.stop_propagation();
                        })),
                    ),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_remote_pairing_gate(
        &self,
        t: &fm_contracts::ThemeSnapshot,
        radii: ui_style::CornerRadii,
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
                    .bg(rgba((t.accent << 8) | 0x1a))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(ui_style::glyph(Glyph::Shield, 22., t.accent)),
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
                        "点击下方按钮向对方电脑发送配对请求，确认后即可实时浏览、双向复制与管理目录。",
                        "點擊下方按鈕向對方電腦傳送配對要求，確認後即可即時瀏覽、雙向複製及管理目錄。",
                        "Send a pairing request to live-browse and transfer files.",
                        "相手 PC へペアリング要求を送信します。承認後、リアルタイム閲覧と送受信が可能になります。",
                    )),
            )
            .when_some(pairing_status, |d, msg| {
                d.child(
                    div()
                        .px(px(10.))
                        .py(px(6.))
                        .rounded(px(radii.control))
                        .bg(rgba((t.accent << 8) | 0x16))
                        .text_size(px(11.5))
                        .text_color(rgb(t.accent))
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
                chrome::action_with_emphasis(
                    "remote-drawer-start-pair",
                    if pairing_busy {
                        l10n("等待对方确认…", "等待對方確認…", "Waiting for approval…", "承認待ち…")
                    } else {
                        l10n("发起安全配对请求", "發起安全配對要求", "Request Pairing", "ペアリングを要求")
                    },
                    Glyph::Shield.into(),
                    true,
                    !pairing_busy,
                    false,
                    true,
                    t,
                )
                .when(!pairing_busy, |b| {
                    b.on_click(cx.listener(|s, _, _, cx| {
                        s.remote_drawer_request_pairing(cx);
                        cx.stop_propagation();
                    }))
                }),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_remote_context_menu(
        &self,
        pos: Point<Pixels>,
        target_rel: Option<String>,
        perm: fm_transfer::RemotePermission,
        t: &fm_contracts::ThemeSnapshot,
        radii: ui_style::CornerRadii,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let divider = rgba((t.border << 8) | 0x60);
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
                        .hover(|s| {
                            s.bg(ui_style::role_surface(
                                t,
                                ui_style::SurfaceRole::ControlHover,
                            ))
                        })
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.transfer_ui.remote_drawer.context_menu = None;
                            run(s, cx);
                            cx.stop_propagation();
                        }))
                })
                .when(!enabled, |d| d.opacity(0.45))
                .child(ui_style::glyph(
                    icon,
                    12.,
                    if danger && enabled {
                        0xef4444
                    } else if enabled {
                        t.accent
                    } else {
                        t.muted
                    },
                ))
                .child(div().flex_1().text_size(px(12.)).text_color(rgb(fg)).child(label))
                .when(!shortcut.is_empty(), |d| {
                    d.child(div().text_size(px(10.5)).text_color(rgb(t.muted)).child(shortcut))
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
            .border_color(rgb(t.border))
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
                .child(div().my(px(2.)).h(px(1.)).bg(divider))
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
                .child(div().my(px(2.)).h(px(1.)).bg(divider))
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

        let menu_y = f32::from(pos.y).clamp(96.0, 520.0);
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
}
