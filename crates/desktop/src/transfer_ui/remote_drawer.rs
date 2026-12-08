//! Right Remote Device Pane — true native FilesMate dual-pane peer.
//!
//! Shares the main window's single top toolbar and bottom status bar (zero duplicate toolbar or
//! duplicate footer), matches the left pane's slim native pane header height (`m.control_height`),
//! `presentation::details_surface`, `presentation::header_frame`, `views::geometry::physical_row_height`,
//! `columns::Layout` left/right insets, and `table_parts` cells so left and right table headers and
//! every file row align horizontally to the exact pixel.

use super::{RemoteInlineAction, RemoteSortCol, l10n, permission_label};
use crate::{
    Browser, FileDrag, chrome_ui as chrome, columns,
    ui_catalog::Glyph,
    ui_icons, ui_style,
    views::{
        geometry,
        presentation::{self, table_parts},
    },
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

/// Compact 22×22 icon button for the slim native pane header bar — guaranteed never to inflate
/// the bar beyond `chrome::metrics(t).control_height`.
fn slim_header_icon_btn(
    id: impl Into<ElementId>,
    glyph: Glyph,
    tip: &'static str,
    enabled: bool,
    active: bool,
    t: &fm_contracts::ThemeSnapshot,
) -> Stateful<Div> {
    let radii = ui_style::CornerRadii::new(t);
    let hover_bg = ui_style::role_surface(t, ui_style::SurfaceRole::ControlHover);
    let fg = if !enabled {
        t.muted
    } else if active {
        t.accent
    } else {
        t.text
    };
    let hint_theme = t.clone();
    div()
        .id(id)
        .size(px(22.))
        .flex_none()
        .rounded(px(radii.row))
        .flex()
        .items_center()
        .justify_center()
        .when(active && enabled, |d| d.bg(rgba((t.accent << 8) | 0x18)))
        .when(enabled, |d| d.cursor_pointer().hover(move |s| s.bg(hover_bg)))
        .when(!enabled, |d| d.opacity(0.38))
        .tooltip(move |_, cx| {
            cx.new(|_| ui_style::Hint {
                text: tip.to_owned(),
                theme: hint_theme.clone(),
            })
            .into()
        })
        .child(ui_style::glyph(glyph, 12.5, fg))
}

impl Browser {
    pub(crate) fn render_remote_drawer_or_inspector(
        &mut self,
        inspector: Option<AnyElement>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.remote_drawer_mounted(cx) {
            return inspector;
        }
        Some(self.render_remote_drawer_panel(w, cx))
    }

    fn render_remote_drawer_panel(&mut self, w: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let dt = presentation::main_details_theme(&t);
        let details = presentation::DetailsMetrics::main(&dt);
        let m = chrome::metrics(&t);
        let radii = ui_style::CornerRadii::new(&t);
        let alternating = self.preferences.read(cx).prefs.view.alternating_rows;
        let scale = self.last_scale.unwrap_or(1.);
        let in_panel_mode = crate::workspace_host::panel_mode(self);
        let reveal = self.remote_drawer_reveal();

        // Responsive split width that protects local pane(s) in both single-pane and multi-pane modes.
        let vp_w = f32::from(w.viewport_size().width).max(760.);
        let density = chrome::Density::for_width(vp_w);
        let sidebar_w = self.main_sidebar_width(vp_w, density, cx);
        let avail_w = (vp_w - sidebar_w).max(520.);

        let rd = &self.transfer_ui.remote_drawer;
        let expanded_wide = rd.expanded_wide;
        let remote_active = rd.active;
        let root_picker_open = rd.root_picker_open;
        let address_editing = rd.address_editing;
        let address_input = rd.address_input.clone();
        let width = if in_panel_mode {
            if expanded_wide {
                (avail_w * 0.44).clamp(360., 560.).min((avail_w - 320.).max(280.)).round()
            } else {
                (avail_w * 0.36).clamp(300., 460.).min((avail_w - 360.).max(260.)).round()
            }
        } else if expanded_wide {
            (avail_w * 0.56).clamp(400., 700.).min((avail_w - 260.).max(280.)).round()
        } else {
            (avail_w * 0.49).clamp(340., 560.).min((avail_w - 280.).max(260.)).round()
        };
        let animated_width = (width * reveal).round().max(1.);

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
        let inline_input = rd.inline_input.clone();

        let mut entries: Vec<RemoteEntry> = rd.entries.clone();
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
        let can_up = !current_rel_path.trim_matches('/').is_empty();
        let has_source = rd.source.is_some();
        let active_root_label = roots
            .iter()
            .find(|r| r.id == current_root_id)
            .map(|r| r.label.clone())
            .unwrap_or_else(|| "/".to_owned());

        // Exact vertical header insets matching the left pane (`workspace_host::remote_pane_header_insets`).
        let (header_mt, header_mb) = crate::workspace_host::remote_pane_header_insets(self, cx);
        let animate_vertical_header = !in_panel_mode && header_mt == 0. && header_mb > 0.;
        let anim_hdr_h = if animate_vertical_header {
            (m.control_height * reveal).round()
        } else {
            m.control_height
        };
        let anim_hdr_mb = if animate_vertical_header {
            (header_mb * reveal).round()
        } else {
            header_mb
        };

        // ── 1. Slim Native Pane Header Bar (IDENTICAL height & insets to Left Pane Header!) ──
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
        let has_multiple_roots = roots.len() > 1;
        let peer_tooltip = if proto.is_empty() {
            title.clone()
        } else {
            format!("{title} · {proto} · {}", permission_label(perm))
        };
        let t_peer_tip = t.clone();
        let header_surface = if remote_active {
            ui_style::blend(t.selected, t.panel, 0.64)
        } else {
            t.panel
        };
        let header_border = if remote_active {
            rgba((t.accent << 8) | 0x45)
        } else {
            rgba((t.border << 8) | 0x40)
        };
        let hover_ctrl = ui_style::role_surface(&t, ui_style::SurfaceRole::ControlHover);

        let blank_edit_tip = l10n(
            "点击输入远端路径 (Ctrl+L)",
            "點擊輸入遠端路徑 (Ctrl+L)",
            "Click to enter remote path (Ctrl+L)",
            "クリックしてパスを入力 (Ctrl+L)",
        );
        let t_edit_tip = t.clone();

        let header_content = div()
            .id("remote-dual-pane-header")
            .h(px(m.control_height))
            .w_full()
            .flex_shrink_0()
            .px(px((t.gap * 0.65).max(5.)))
            .rounded(px(m.control_radius))
            .border_1()
            .border_color(if address_editing { rgb(t.accent).into() } else { header_border })
            .bg(ui_style::surface(
                &t,
                if address_editing { t.panel } else { header_surface },
            ))
            .flex()
            .items_center()
            .gap(px(4.))
            .text_size(px(t.font_size))
            .text_color(rgb(if remote_active { t.text } else { t.muted }))
            // Compact Back / Up / Refresh buttons (22×22)
            .when(has_source && !needs_pairing, |row| {
                row.child(
                    slim_header_icon_btn(
                        "remote-back",
                        Glyph::Back,
                        l10n("后退", "上一頁", "Back", "戻る"),
                        can_back,
                        false,
                        &t,
                    )
                    .when(can_back, |b| {
                        b.on_click(cx.listener(|s, _, window, cx| {
                            s.set_remote_drawer_active(true, cx);
                            window.focus(&s.transfer_ui.remote_drawer.focus);
                            s.remote_drawer_history(false, cx);
                            cx.stop_propagation();
                        }))
                    }),
                )
                .child(
                    slim_header_icon_btn(
                        "remote-up",
                        Glyph::Up,
                        l10n("上一级 (Backspace)", "上一層 (Backspace)", "Up (Backspace)", "上へ"),
                        can_up,
                        false,
                        &t,
                    )
                    .when(can_up, |b| {
                        b.on_click(cx.listener(|s, _, window, cx| {
                            s.set_remote_drawer_active(true, cx);
                            window.focus(&s.transfer_ui.remote_drawer.focus);
                            s.remote_drawer_up(cx);
                            cx.stop_propagation();
                        }))
                    }),
                )
                .child(
                    slim_header_icon_btn(
                        "remote-refresh",
                        Glyph::Refresh,
                        l10n("刷新远端目录", "重新整理遠端目錄", "Refresh remote folder", "更新"),
                        true,
                        false,
                        &t,
                    )
                    .on_click(cx.listener(|s, _, window, cx| {
                        s.set_remote_drawer_active(true, cx);
                        window.focus(&s.transfer_ui.remote_drawer.focus);
                        s.remote_drawer_refresh(cx);
                        cx.stop_propagation();
                    })),
                )
                .child(div().w(px(1.)).h(px(13.)).mx(px(1.)).bg(rgba((t.border << 8) | 0x55)))
            })
            // Center slot: either live inline address Input OR clickable breadcrumbs + blank edit area!
            .when(address_editing && has_source && !needs_pairing, |row| {
                row.child(
                    div()
                        .id("remote-addr-editor-slot")
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .overflow_hidden()
                                .flex()
                                .items_center()
                                .child(address_input.clone()),
                        )
                        .child(
                            slim_header_icon_btn(
                                "remote-addr-go",
                                Glyph::Check,
                                l10n("前往该路径 (Enter)", "前往該路徑 (Enter)", "Go (Enter)", "移動 (Enter)"),
                                true,
                                true,
                                &t,
                            )
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|s, _, window, cx| {
                                s.commit_remote_address_edit(cx);
                                window.focus(&s.transfer_ui.remote_drawer.focus);
                                cx.stop_propagation();
                            })),
                        ),
                )
            })
            .when(!address_editing || !has_source || needs_pairing, |row| {
                row.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .child(
                            div()
                                .id("remote-addr-device")
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(5.))
                                .px(px(4.))
                                .py(px(1.))
                                .rounded(px(radii.row))
                                .tooltip(move |_, cx| {
                                    cx.new(|_| ui_style::Hint {
                                        text: peer_tooltip.clone(),
                                        theme: t_peer_tip.clone(),
                                    })
                                    .into()
                                })
                                .child(ui_style::glyph(
                                    Glyph::DesktopPc,
                                    13.,
                                    if remote_active { t.accent } else { t.muted },
                                ))
                                .child(
                                    div()
                                        .max_w(px(118.))
                                        .truncate()
                                        .font_weight(if remote_active {
                                            FontWeight::MEDIUM
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .text_color(rgb(if remote_active { t.text } else { t.muted }))
                                        .child(title),
                                ),
                        )
                        .when(has_source && !needs_pairing, |bar| {
                            let rid = root_for_crumb.clone();
                            let has_segs = !segments.is_empty();
                            bar.child(ui_style::glyph(Glyph::ChevronRight, 9.5, t.muted))
                                .child(
                                    div()
                                        .id("remote-crumb-root")
                                        .flex_none()
                                        .max_w(px(124.))
                                        .px(px(5.))
                                        .py(px(1.))
                                        .rounded(px(radii.row))
                                        .cursor_pointer()
                                        .when(root_picker_open, |d| d.bg(hover_ctrl))
                                        .hover(move |s| s.bg(hover_ctrl))
                                        .flex()
                                        .items_center()
                                        .gap(px(3.))
                                        .text_size(px(t.font_size))
                                        .text_color(rgb(if !has_segs && remote_active {
                                            t.text
                                        } else {
                                            t.muted
                                        }))
                                        .on_click(cx.listener(move |s, _, window, cx| {
                                            s.set_remote_drawer_active(true, cx);
                                            window.focus(&s.transfer_ui.remote_drawer.focus);
                                            if has_multiple_roots && !has_segs {
                                                s.transfer_ui.remote_drawer.root_picker_open =
                                                    !s.transfer_ui.remote_drawer.root_picker_open;
                                                cx.notify();
                                            } else if has_segs {
                                                s.remote_drawer_navigate(rid.clone(), String::new(), true, cx);
                                            }
                                            cx.stop_propagation();
                                        }))
                                        .child(div().min_w_0().truncate().child(active_root_label))
                                        .when(has_multiple_roots && !has_segs, |d| {
                                            d.child(ui_style::glyph(Glyph::ChevronDown, 9., t.muted))
                                        }),
                                )
                                .when(has_multiple_roots && has_segs, |bar| {
                                    bar.child(
                                        slim_header_icon_btn(
                                            "remote-root-switch-trigger",
                                            Glyph::ChevronDown,
                                            l10n("切换远端共享根目录", "切換遠端共享根目錄", "Switch remote root", "ルート切替"),
                                            true,
                                            root_picker_open,
                                            &t,
                                        )
                                        .on_click(cx.listener(|s, _, window, cx| {
                                            s.set_remote_drawer_active(true, cx);
                                            window.focus(&s.transfer_ui.remote_drawer.focus);
                                            s.transfer_ui.remote_drawer.root_picker_open =
                                                !s.transfer_ui.remote_drawer.root_picker_open;
                                            cx.notify();
                                            cx.stop_propagation();
                                        })),
                                    )
                                })
                                .children(segments.iter().enumerate().map(|(idx, (name, full_rel))| {
                                    let is_last = idx + 1 == segments.len();
                                    let rid = root_for_crumb.clone();
                                    let rel_go = full_rel.clone();
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(2.))
                                        .min_w_0()
                                        .child(ui_style::glyph(Glyph::ChevronRight, 9.5, t.muted))
                                        .child(
                                            div()
                                                .id(("remote-crumb-seg", idx))
                                                .max_w(px(100.))
                                                .px(px(4.))
                                                .py(px(1.))
                                                .rounded(px(radii.row))
                                                .cursor_pointer()
                                                .hover(move |s| s.bg(hover_ctrl))
                                                .truncate()
                                                .text_size(px(t.font_size))
                                                .text_color(rgb(if is_last && remote_active {
                                                    t.text
                                                } else {
                                                    t.muted
                                                }))
                                                .on_click(cx.listener(move |s, _, window, cx| {
                                                    s.set_remote_drawer_active(true, cx);
                                                    window.focus(&s.transfer_ui.remote_drawer.focus);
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
                                // Clickable blank address area -> switches in-place to editable path input!
                                .child(
                                    div()
                                        .id("remote-addr-blank-edit")
                                        .flex_1()
                                        .min_w(px(16.))
                                        .h_full()
                                        .cursor_text()
                                        .tooltip(move |_, cx| {
                                            cx.new(|_| ui_style::Hint {
                                                text: blank_edit_tip.to_owned(),
                                                theme: t_edit_tip.clone(),
                                            })
                                            .into()
                                        })
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|s, _, window, cx| {
                                                s.begin_remote_address_edit(window, cx);
                                                cx.stop_propagation();
                                            }),
                                        ),
                                )
                        }),
                )
            })
            // Compact width toggle + close button (22×22)
            .child(
                slim_header_icon_btn(
                    "remote-drawer-wide",
                    if expanded_wide {
                        Glyph::ClosePane
                    } else {
                        Glyph::OpenPane
                    },
                    if expanded_wide {
                        l10n("恢复标准双栏宽度", "恢復標準雙欄寬度", "Standard split width", "標準幅に戻す")
                    } else {
                        l10n("加宽远端分栏", "加寬遠端分欄", "Wider remote split", "幅を広げる")
                    },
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
                slim_header_icon_btn(
                    "remote-drawer-close",
                    Glyph::Close,
                    l10n("关闭远端分栏", "關閉遠端分欄", "Close remote pane", "閉じる"),
                    true,
                    false,
                    &t,
                )
                .on_click(cx.listener(|s, _, _, cx| {
                    s.close_remote_drawer(cx);
                    cx.stop_propagation();
                })),
            );

        let pane_header = div()
            .w_full()
            .h(px(anim_hdr_h))
            .mt(px(header_mt))
            .mb(px(anim_hdr_mb))
            .pr(px(t.gap))
            .flex_shrink_0()
            .overflow_hidden()
            .child(header_content);

        // ── 2. Main Content: Launcher OR Pairing OR Native FilesMate Details Table! ──
        // ZERO toolbar above the table so `名称 ▴` and Row 1 align at 0.0px with the Left Pane!
        let body: AnyElement = if !has_source {
            let inner = self.render_remote_launcher(&t, radii, cx);
            presentation::details_surface(
                div().flex_1().min_h_0().w_full().flex().flex_col().child(inner),
                &t,
            )
            .ml(px(0.))
            .when(remote_active, |d| d.border_color(rgba((t.accent << 8) | 0x55)))
            .into_any_element()
        } else if needs_pairing {
            let inner = self.render_remote_pairing_gate(
                &t,
                radii,
                pairing_busy,
                pairing_status,
                error.clone(),
                cx,
            );
            presentation::details_surface(
                div().flex_1().min_h_0().w_full().flex().flex_col().child(inner),
                &t,
            )
            .ml(px(0.))
            .when(remote_active, |d| d.border_color(rgba((t.accent << 8) | 0x55)))
            .into_any_element()
        } else {
            // Exact `columns::Layout` outer insets matching `columns.rs:283-284` (`gap*1.5` / `gap*2.0`)
            let inner_w = (width - t.gap - 2.).max(240.);
            let left_pad = dt.gap * 1.5;
            let right_pad = dt.gap * 2.0;
            let type_w = 78.;
            let show_size = inner_w >= 330.;
            let size_w = if show_size { 68. } else { 0. };
            let show_modified = inner_w >= 430.;
            let mod_w = if show_modified {
                if expanded_wide { 148. } else { 134. }
            } else {
                0.
            };
            let name_w = (inner_w - left_pad - right_pad - type_w - size_w - mod_w).max(120.);
            let mut cells = vec![(Column::Name, name_w), (Column::Type, type_w)];
            if show_size {
                cells.push((Column::Size, size_w));
            }
            if show_modified {
                cells.push((Column::Modified, mod_w));
            }
            let layout = columns::Layout {
                cells,
                content_width: left_pad + name_w + type_w + size_w + mod_w + right_pad,
                gap: 0.,
                left: left_pad,
                right: right_pad,
            };
            let name_leading = presentation::name_leading_with(&layout, &dt, &details);
            let name_inset = table_parts::name_inset(&layout, &dt, &details);
            // EXACT same DPI-snapped row height as Left Pane (`views/mod.rs:194`)!
            let row_h = geometry::physical_row_height(dt.row_height, scale);
            let highlight_h = (row_h - 2.).max(1.);
            let row_radius = presentation::file_row_radius(&dt, highlight_h);

            // Native `presentation::header_frame` matching Left Pane's exact typography & sort arrows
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
                    let heading = presentation::column_heading(col);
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
                        .gap(px(dt.gap / 2.))
                        .when(col == Column::Size, |d| d.justify_end().text_right())
                        .when(col == Column::Type && !details.left_align_type, |d| {
                            d.justify_center()
                        })
                        .text_size(px(dt.details_font_size))
                        .text_color(rgb(dt.muted))
                        .hover(|s| s.text_color(rgb(dt.text)))
                        .on_click(cx.listener(move |s, _, window, cx| {
                            s.set_remote_drawer_active(true, cx);
                            window.focus(&s.transfer_ui.remote_drawer.focus);
                            let rd = &mut s.transfer_ui.remote_drawer;
                            if rd.sort_col == target_sort {
                                rd.sort_asc = !rd.sort_asc;
                            } else {
                                rd.sort_col = target_sort;
                                rd.sort_asc =
                                    matches!(target_sort, RemoteSortCol::Name | RemoteSortCol::Type);
                            }
                            cx.notify();
                            cx.stop_propagation();
                        }))
                        .child(div().min_w_0().truncate().child(heading))
                        .when(active, |d| {
                            d.child(ui_style::glyph(
                                if sort_asc {
                                    Glyph::SortAscending
                                } else {
                                    Glyph::SortDescending
                                },
                                10.,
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

            // Native FilesMate Details Rows built with `table_parts` + `ui_icons::file_icon` + `type_badge`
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
                let selected_fill = ui_style::role_surface(&dt, ui_style::SurfaceRole::FileSelected);
                let selected_border =
                    ui_style::role_surface(&dt, ui_style::SurfaceRole::FileHoverBorder);

                let base_row = div()
                    .id(("remote-entry-row", idx))
                    .relative()
                    .h(px(row_h))
                    .flex_shrink_0()
                    .pl(px(layout.left))
                    .pr(px(layout.right))
                    .flex()
                    .items_center()
                    .cursor_pointer();
                let banded = if is_sel {
                    base_row.w_full().child(
                        div()
                            .absolute()
                            .left(px(layout.left))
                            .right(px(layout.right * 0.5))
                            .top(px(1.))
                            .h(px(highlight_h))
                            .rounded(px(row_radius))
                            .border_1()
                            .border_color(selected_border)
                            .bg(selected_fill),
                    )
                } else {
                    presentation::details_band(base_row, idx, alternating, &dt)
                };

                banded
                    .hover(move |d| d.bg(hover_fill))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |s, e: &MouseDownEvent, window, cx| {
                            s.set_remote_drawer_active(true, cx);
                            window.focus(&s.transfer_ui.remote_drawer.focus);
                            s.transfer_ui.remote_drawer.root_picker_open = false;
                            s.transfer_ui.remote_drawer.selected_rel = Some(rel_ctx.clone());
                            s.transfer_ui.remote_drawer.context_menu =
                                Some((e.position, Some(rel_ctx.clone())));
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    )
                    .on_click(cx.listener(move |s, e: &ClickEvent, window, cx| {
                        s.set_remote_drawer_active(true, cx);
                        window.focus(&s.transfer_ui.remote_drawer.focus);
                        s.transfer_ui.remote_drawer.context_menu = None;
                        s.transfer_ui.remote_drawer.root_picker_open = false;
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
                    // Column 1: Name
                    .child(
                        table_parts::cell(Column::Name, name_w, &dt)
                            .child(table_parts::name_content(name_w, name_inset, icon, label, &details)),
                    )
                    // Column 2: Type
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
                    // Column 3: Size (responsive)
                    .when(show_size, |row| {
                        row.child(table_parts::metadata_cell(
                            table_parts::cell(Column::Size, size_w, &dt),
                            Column::Size,
                            size_text,
                            &dt,
                            &details,
                        ))
                    })
                    // Column 4: Modified (responsive)
                    .when(show_modified, |row| {
                        row.child(table_parts::metadata_cell(
                            table_parts::cell(Column::Modified, mod_w, &dt),
                            Column::Modified,
                            mod_text,
                            &dt,
                            &details,
                        ))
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
                                s.set_remote_drawer_active(true, cx);
                                window.focus(&s.transfer_ui.remote_drawer.focus);
                                if s.transfer_ui.remote_drawer.context_menu.is_some()
                                    || s.transfer_ui.remote_drawer.root_picker_open
                                {
                                    s.transfer_ui.remote_drawer.context_menu = None;
                                    s.transfer_ui.remote_drawer.root_picker_open = false;
                                    cx.notify();
                                }
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(|s, e: &MouseDownEvent, window, cx| {
                                s.set_remote_drawer_active(true, cx);
                                window.focus(&s.transfer_ui.remote_drawer.focus);
                                s.transfer_ui.remote_drawer.root_picker_open = false;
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
                                    .child(l10n(
                                        "此远端目录为空 · 可直接从左侧拖入文件复制上传",
                                        "此遠端目錄為空 · 可直接從左側拖入檔案複製上傳",
                                        "Folder is empty · drag files here to copy",
                                        "フォルダーは空です・ドロップでコピー送信",
                                    )),
                            )
                        })
                        .children(rows),
                );

            presentation::details_surface(table_inner, &t)
                .ml(px(0.))
                .when(remote_active, |d| d.border_color(rgba((t.accent << 8) | 0x55)))
                .flex_1()
                .min_h_0()
                .into_any_element()
        };

        // ── 3. Floating Inline Editor Overlay (New Folder / Rename — 0px when closed!) ──
        let inline_overlay = inline_action.map(|act| {
            let label = match act {
                RemoteInlineAction::NewFolder => {
                    l10n("新建文件夹", "新增資料夾", "New folder", "新規フォルダー")
                }
                RemoteInlineAction::Rename { .. } => {
                    l10n("重命名", "重新命名", "Rename", "名前変更")
                }
            };
            div()
                .absolute()
                .top(px(header_mt + m.control_height + header_mb + 6.))
                .left(px(8.))
                .right(px(t.gap + 8.))
                .px(px(10.))
                .py(px(7.))
                .rounded(px(radii.surface))
                .border_1()
                .border_color(rgb(t.accent))
                .bg(ui_style::floating_material(&t))
                .shadow(ui_style::elevation::shadows(
                    &t,
                    ui_style::elevation::Elevation::Popover,
                ))
                .flex()
                .items_center()
                .gap(px(6.))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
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

        // ── 4. Floating Root Picker Popover (0px when closed — replaces redundant root toolbar!) ──
        let root_picker_overlay = (root_picker_open && roots.len() > 1).then(|| {
            let cur_rid = current_root_id.clone();
            let menu_hover = ui_style::role_surface(&t, ui_style::SurfaceRole::ControlHover);
            div()
                .id("remote-root-picker-backdrop")
                .absolute()
                .inset_0()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|s, _, _, cx| {
                        s.transfer_ui.remote_drawer.root_picker_open = false;
                        cx.notify();
                        cx.stop_propagation();
                    }),
                )
                .child(
                    div()
                        .absolute()
                        .top(px(header_mt + m.control_height + 2.))
                        .left(px(88.))
                        .w(px(210.))
                        .p(px(4.))
                        .rounded(px(radii.surface))
                        .border_1()
                        .border_color(rgb(t.border))
                        .bg(ui_style::floating_material(&t))
                        .shadow(ui_style::elevation::shadows(
                            &t,
                            ui_style::elevation::Elevation::Popover,
                        ))
                        .flex()
                        .flex_col()
                        .gap(px(1.))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .children(roots.iter().enumerate().map(|(idx, root)| {
                            let is_active = root.id == cur_rid;
                            let rid = root.id.clone();
                            let icon = match root.kind {
                                RemoteRootKind::Inbox => Glyph::Download,
                                RemoteRootKind::ActiveFolder => Glyph::Open,
                                RemoteRootKind::Drive => Glyph::DesktopPc,
                                RemoteRootKind::WebDav | RemoteRootKind::Sftp => Glyph::Files,
                                RemoteRootKind::Folder => Glyph::Folder,
                            };
                            div()
                                .id(("remote-root-menu-item", idx))
                                .w_full()
                                .h(px(28.))
                                .px(px(8.))
                                .rounded(px(radii.control - 1.5))
                                .cursor_pointer()
                                .when(is_active, |d| d.bg(rgba((t.accent << 8) | 0x14)))
                                .hover(move |s| s.bg(menu_hover))
                                .flex()
                                .items_center()
                                .gap(px(7.))
                                .on_click(cx.listener(move |s, _, window, cx| {
                                    s.set_remote_drawer_active(true, cx);
                                    window.focus(&s.transfer_ui.remote_drawer.focus);
                                    s.transfer_ui.remote_drawer.root_picker_open = false;
                                    s.remote_drawer_navigate(rid.clone(), String::new(), true, cx);
                                    cx.stop_propagation();
                                }))
                                .child(ui_style::glyph(
                                    icon,
                                    12.5,
                                    if is_active { t.accent } else { t.muted },
                                ))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(12.))
                                        .font_weight(if is_active {
                                            FontWeight::MEDIUM
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .text_color(rgb(t.text))
                                        .child(root.label.clone()),
                                )
                                .when(is_active, |d| d.child(ui_style::glyph(Glyph::Check, 11.5, t.accent)))
                        })),
                )
        });

        // ── 5. Optional Streaming Quick Preview Card (overlay inside bottom of right pane) ──
        let preview_card = preview.map(|pv| {
            div()
                .absolute()
                .left(px(0.))
                .right(px(t.gap))
                .bottom(px(t.gap))
                .max_h(px(200.))
                .rounded(px(m.control_radius))
                .border_1()
                .border_color(rgb(t.border))
                .bg(ui_style::floating_material(&t))
                .shadow(ui_style::elevation::shadows(
                    &t,
                    ui_style::elevation::Elevation::Popover,
                ))
                .p(px(10.))
                .flex()
                .flex_col()
                .gap(px(5.))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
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
                            slim_header_icon_btn(
                                "remote-preview-close",
                                Glyph::Close,
                                l10n("关闭预览", "關閉預覽", "Close preview", "閉じる"),
                                true,
                                false,
                                &t,
                            )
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

        // ── 6. Native Right-Click Context Menu Overlay ───────────────────────────
        let ctx_menu_overlay = context_menu.map(|(pos, target_rel)| {
            self.render_remote_context_menu(pos, target_rel, perm, &t, radii, cx)
        });

        let rid_key = current_root_id.clone();
        let accent = t.accent;
        let inner_panel = div()
            .id("remote-device-drawer")
            .relative()
            .w(px(width))
            .h_full()
            .min_h_0()
            .flex_none()
            .flex()
            .flex_col()
            .track_focus(&drawer_focus)
            .capture_any_mouse_down(cx.listener(|s, _, window, cx| {
                s.set_remote_drawer_active(true, cx);
                if s.transfer_ui.remote_drawer.inline_action.is_none()
                    && !s.transfer_ui.remote_drawer.address_editing
                {
                    window.focus(&s.transfer_ui.remote_drawer.focus);
                }
            }))
            .on_key_down(cx.listener(move |s, e: &KeyDownEvent, _, cx| {
                if s.transfer_ui.remote_drawer.address_editing {
                    return;
                }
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
                        if s.transfer_ui.remote_drawer.root_picker_open {
                            s.transfer_ui.remote_drawer.root_picker_open = false;
                            cx.notify();
                            cx.stop_propagation();
                        } else if s.transfer_ui.remote_drawer.context_menu.is_some() {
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
            .drag_over::<FileDrag>(move |s, _, _, _| s.bg(rgba((accent << 8) | 0x0a)))
            .drag_over::<ExternalPaths>(move |s, _, _, _| s.bg(rgba((accent << 8) | 0x0a)))
            .on_drop(cx.listener(|s, drag: &FileDrag, _, cx| {
                let paths = s.drag_source_paths(drag);
                s.remote_drawer_upload_local_paths(paths, cx);
                cx.stop_propagation();
            }))
            .on_drop(cx.listener(|s, paths: &ExternalPaths, _, cx| {
                s.remote_drawer_upload_local_paths(paths.paths().to_vec(), cx);
                cx.stop_propagation();
            }))
            .child(pane_header)
            .child(body)
            .children(inline_overlay)
            .children(root_picker_overlay)
            .children(preview_card)
            .children(ctx_menu_overlay);

        div()
            .id("remote-device-drawer-motion")
            .w(px(animated_width))
            .h_full()
            .min_h_0()
            .flex_none()
            .overflow_hidden()
            .opacity(reveal)
            .child(inner_panel)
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
                    .child("远端目录直接以 FilesMate 原生双栏呈现，共享顶部工具栏与拖拽互传。"),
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
                        "复制到当前本地目录",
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
