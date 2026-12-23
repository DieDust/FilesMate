//! Right Remote Device Pane — true native FilesMate dual-pane peer.
//!
//! Shares the main window's single top toolbar and bottom status bar (zero duplicate toolbar or
//! duplicate footer), matches the left pane's slim native pane header height (`m.control_height`),
//! `presentation::details_surface`, `presentation::header_frame`, `views::geometry::physical_row_height`,
//! `columns::Layout` left/right insets, and `table_parts` cells so left and right table headers and
//! every file row align horizontally to the exact pixel.

use super::{RemoteFileDrag, RemoteInlineAction, RemotePreviewContent, RemoteSortCol, l10n, permission_label};
use crate::{
    Browser, FileDrag, chrome_context::Menu, chrome_ui as chrome, columns,
    drag_visuals::{self, FileIcon},
    ui_catalog::Glyph,
    ui_icons, ui_style,
    views::{
        body_selection::{Viewport, can_start},
        geometry,
        presentation::{self, table_parts},
    },
};
use fm_settings::Column;
use fm_transfer::{RemoteEntry, RemoteRootKind, format_bytes};
use gpui::{prelude::*, *};
use std::{cell::Cell, path::Path, rc::Rc};
#[path = "remote_layout.rs"]
mod remote_layout;
use remote_layout::{BUTTON, GAP, SEPARATOR};

struct RemoteDragPreview {
    icons: Vec<FileIcon>,
    count: usize,
    source_offset: Point<Pixels>,
    destination: crate::drag_destination::Hint,
    theme: fm_contracts::ThemeSnapshot,
}

impl Render for RemoteDragPreview {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        drag_visuals::stack_drag_ghost(
            &self.icons, self.count, self.source_offset,
            self.destination.label(self.count, window), &self.theme,
        )
    }
}

#[derive(Clone)]
struct RemoteMarquee {
    owner: WeakEntity<Browser>,
    request: u64,
    rows: Rc<Vec<(String, Bounds<Pixels>)>>,
    scroll: ScrollHandle,
    accent: u32,
}

impl RemoteMarquee {
    fn viewport(&self, hit: &Hitbox, origin: Point<Pixels>) -> Viewport {
        Viewport { bounds: hit.bounds, content_origin: origin + self.scroll.offset() }
    }

    fn active(&self, cx: &App) -> bool {
        self.owner.upgrade().is_some_and(|host| {
            let drawer = &host.read(cx).transfer_ui.remote_drawer;
            drawer.browse_request == self.request && drawer.selection.active(self.request)
        })
    }

    fn element(self) -> AnyElement {
        let measure = self.scroll.clone();
        canvas(move |outer, window, _| {
            let list = measure.bounds();
            let hit = window.insert_hitbox(list.intersect(&outer).intersect(&window.content_mask().bounds), HitboxBehavior::Normal);
            (hit, list.origin)
        }, move |_, (hit, origin), window, cx| {
            if let Some(host) = self.owner.upgrade()
                && let Some(rectangle) = host.read(cx).transfer_ui.remote_drawer.selection
                    .rectangle(self.request, self.viewport(&hit, origin))
            {
                window.paint_quad(quad(rectangle, px(2.), rgba((self.accent << 8) | 0x22),
                    px(1.), rgb(self.accent), BorderStyle::Solid));
            }

            let start = self.clone();
            let start_hit = hit.clone();
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture || event.button != MouseButton::Left
                    || cx.has_active_drag() || !start_hit.is_hovered(window)
                {
                    return;
                }
                let viewport = start.viewport(&start_hit, origin);
                if !can_start(viewport, event.position, px(8.), &start.rows, &[]) { return; }
                let started = start.owner.update(cx, |host, cx| {
                    let drawer = &mut host.transfer_ui.remote_drawer;
                    if drawer.browse_request != start.request || drawer.loading || drawer.root_picker_open {
                        return false;
                    }
                    drawer.selection.begin(start.request, event.position, viewport, event.modifiers);
                    window.focus(&drawer.focus);
                    host.set_remote_drawer_active(true, cx);
                    cx.notify();
                    true
                }).unwrap_or(false);
                if started { cx.stop_propagation(); }
            });

            let motion = self.clone();
            let motion_hit = hit.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                if phase != DispatchPhase::Capture || !motion.active(cx) { return; }
                let viewport = motion.viewport(&motion_hit, origin);
                let _ = motion.owner.update(cx, |host, cx| {
                    let selection = &mut host.transfer_ui.remote_drawer.selection;
                    if event.pressed_button != Some(MouseButton::Left) {
                        selection.cancel();
                    } else {
                        selection.update(motion.request, event.position, viewport, &motion.rows);
                    }
                    cx.notify();
                });
                cx.stop_propagation();
            });

            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                if phase != DispatchPhase::Capture || event.button != MouseButton::Left || !self.active(cx) { return; }
                let viewport = self.viewport(&hit, origin);
                let _ = self.owner.update(cx, |host, cx| {
                    let selection = &mut host.transfer_ui.remote_drawer.selection;
                    selection.update(self.request, event.position, viewport, &self.rows);
                    if !selection.finish(self.request) && !event.modifiers.modified() {
                        selection.clear();
                        if event.click_count >= 2 && viewport.bounds.contains(&event.position)
                            && host.preferences.read(cx).prefs.opening.double_click_blank_parent
                        {
                            host.remote_drawer_up(cx);
                        }
                    }
                    cx.notify();
                });
                cx.stop_propagation();
            });
        }).absolute().inset_0().into_any_element()
    }
}

const SPLITTER_WIDTH: f32 = crate::sidebar::splitter::geometry::HIT_WIDTH;

#[derive(Clone)]
enum ResizeTarget {
    Split { available: f32, minimum: f32, width: f32 },
    Column { column: Column, widths: Vec<(Column, f32)>, width: f32 },
}

impl ResizeTarget {
    fn apply(&self, drawer: &mut super::RemoteDrawerState, delta: f32) {
        use crate::workspace_host::column_layout::{resized, with_target_width};
        match self {
            Self::Split { available, minimum, width } => {
                let next = resized(0., *width, -delta, *minimum, available - minimum);
                drawer.split_fraction = Some(next / available);
            }
            Self::Column { column, widths, width } => {
                let next = resized(0., *width, delta, fm_settings::view_preferences::minimum_width(*column), 1200.);
                drawer.column_widths = Some(with_target_width(widths, *column, next));
            }
        }
    }
}

#[derive(Clone)]
struct DrawerResize {
    owner: WeakEntity<Browser>,
    origin: Rc<Cell<Option<Pixels>>>,
    target: ResizeTarget,
}

impl DrawerResize {
    fn update(&self, pointer: Pixels, cx: &mut App) {
        let Some(origin) = self.origin.get() else { return; };
        let delta = f32::from(pointer - origin);
        let _ = self.owner.update(cx, |host, cx| {
            let drawer = &mut host.transfer_ui.remote_drawer;
            if drawer.open {
                self.target.apply(drawer, delta);
                cx.notify();
            }
        });
    }
}

impl Render for DrawerResize {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

fn remote_empty_label(loading: bool, failed: bool, entries: usize, has_root: bool) -> Option<&'static str> {
    if loading || failed || entries != 0 {
        return None;
    }
    Some(if has_root { "此文件夹为空" } else { "context.reason.destination" })
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn a_remote_error_or_pending_directory_never_invites_a_drop() {
    for has_root in [true, false] {
        assert_eq!(remote_empty_label(true, false, 0, has_root), None);
        assert_eq!(remote_empty_label(false, true, 0, has_root), None);
        assert_eq!(remote_empty_label(false, false, 1, has_root), None);
    }
    assert_eq!(remote_empty_label(false, false, 0, false), Some("context.reason.destination"));
    assert_eq!(remote_empty_label(false, false, 0, true), Some("此文件夹为空"));
}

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
        .size(px(BUTTON))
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
    fn remote_resize_handle(
        &self,
        id: u64,
        label: String,
        target: ResizeTarget,
        grip: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let focus = self.semantic_focus(id, cx).tab_stop(true);
        let mouse_focus = focus.clone();
        let key_focus = focus.clone();
        // Focus and hover repaint the grip during a drag, so share the press
        // position across renders just like the main pane dividers.
        let origin = self.transfer_ui.remote_drawer.resize_origin.clone();
        let release = origin.clone();
        let release_outside = origin.clone();
        let drag = DrawerResize { owner: cx.weak_entity(), origin: origin.clone(), target: target.clone() };
        let grip = grip
            .track_focus(&focus)
            .occlude()
            .cursor(CursorStyle::ResizeLeftRight)
            .on_mouse_down(MouseButton::Left, move |event, window, _| {
                origin.set(Some(event.position.x));
                window.focus(&mouse_focus);
            })
            .on_mouse_up(MouseButton::Left, move |_, _, _| release.set(None))
            .on_mouse_up_out(MouseButton::Left, move |_, _, _| release_outside.set(None))
            .on_drag(drag, |drag, _, window, cx| {
                drag.update(window.mouse_position().x, cx);
                cx.new(|_| drag.clone())
            })
            .on_click(|_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(move |host, event: &KeyDownEvent, window, cx| {
                if !key_focus.is_focused(window) || event.keystroke.modifiers.modified() { return; }
                let delta = match event.keystroke.key.as_str() {
                    "left" => -16.,
                    "right" => 16.,
                    _ => return,
                };
                target.apply(&mut host.transfer_ui.remote_drawer, delta);
                cx.notify();
                cx.stop_propagation();
            }));
        crate::semantic::element(grip, id, 1, fm_platform_windows::accessibility::Role::Splitter,
            label, None, Some(focus), self.accessibility_frame.as_ref().expect("drawer frame"))
            .into_any_element()
    }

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
        self.focus_remote_control(w, cx);
        let dt = presentation::main_details_theme(&t);
        let details = presentation::DetailsMetrics::main(&dt);
        let m = chrome::metrics(&t);
        let radii = ui_style::CornerRadii::new(&t);
        let alternating = self.preferences.read(cx).prefs.view.alternating_rows;
        let scale = self.last_scale.unwrap_or(1.);
        let in_panel_mode = crate::workspace_host::panel_mode(self);
        let reveal = self.remote_drawer_reveal();

        // Responsive split width that protects local pane(s) in both single-pane and multi-pane modes.
        let vp_w = f32::from(w.viewport_size().width);
        let density = chrome::Density::for_width(vp_w);
        let sidebar_w = self.main_sidebar_width(vp_w, density, cx);
        let avail_w = (vp_w - sidebar_w - t.gap * 2. - SPLITTER_WIDTH).max(1.);
        let minimum = (avail_w * 0.33).clamp(180., 280.).min(avail_w / 2.);

        let rd = &self.transfer_ui.remote_drawer;
        let can_upload = rd.upload_destination().is_ok();
        let remote_active = rd.active;
        let root_picker_open = rd.root_picker_open;
        let address_editing = rd.address_editing;
        let address_input = rd.address_input.clone();
        let fraction = rd.split_fraction.unwrap_or(if in_panel_mode { 0.36 } else { 0.49 });
        let width = (avail_w * fraction).clamp(minimum, avail_w - minimum).round();
        let animated_width = (width * reveal).round().max(1.);
        let saved_columns = rd.column_widths.clone();

        let title = if rd.title.is_empty() {
            l10n("远端设备", "遠端裝置", "Remote Device", "リモートデバイス").to_owned()
        } else {
            rd.title.clone()
        };
        let proto = rd.protocol_badge.clone();
        let copy_hint = format!("{} · {title}", l10n("复制到远端", "複製到遠端", "Copy to remote", "リモートにコピー"));
        let perm = rd.permission;
        let roots = rd.roots.clone();
        let current_root_id = rd.current_root_id.clone();
        let current_rel_path = rd.current_rel_path.clone();
        let request = rd.browse_request;
        let list_scroll = rd.scroll.clone();
        let sort_col = rd.sort_col;
        let sort_asc = rd.sort_asc;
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

        let empty_label = remote_empty_label(loading, error.is_some(), entries.len(), !current_root_id.is_empty());
        let entry_order = Rc::new(entries.iter().map(|e| e.rel_path.clone()).collect::<Vec<_>>());
        let open_preferences = self.preferences.read(cx).prefs.opening.clone();
        let folder_name_click = open_preferences.mode(true) == fm_contracts::item_interaction::ItemOpeningMode::NameClick;
        let file_name_click = open_preferences.mode(false) == fm_contracts::item_interaction::ItemOpeningMode::NameClick;
        let has_source = rd.source.is_some();
        let source_icon = match rd.source.as_ref() {
            Some(fm_transfer::RemoteSource::WebDav { .. }) => Glyph::WebDav,
            Some(fm_transfer::RemoteSource::Sftp { .. }) => Glyph::Sftp,
            Some(fm_transfer::RemoteSource::FmLink { peer_id }) => self.transfer_ui.snapshot.peers.iter()
                .find(|peer| &peer.id == peer_id)
                .map(|peer| super::device_glyph(peer.device_kind, peer.protocol))
                .unwrap_or(Glyph::DesktopPc),
            None => Glyph::RemoteDrawer,
        };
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
        let measure = |value: &str, size: f32, weight: FontWeight| {
            let mut font = ui_style::font(&t);
            font.weight = weight;
            crate::ui_elided_label::tab_title_width(value, size, font, rgb(t.text).into(), w).ceil()
        };
        let normal = FontWeight(t.font_weight as f32);
        let measure_text = |value: &str, size: f32| measure(value, size, normal);
        let inner_w = (width - t.gap - 2.).max(1.);
        let left_pad = dt.gap * 1.5;
        let right_pad = dt.gap * 2.;
        let row_w = (inner_w - left_pad - right_pad).max(1.);
        let order = [Column::Name, Column::Type, Column::Size, Column::Modified];
        let headings = order.map(|col| measure_text(presentation::column_heading(col), dt.details_font_size)
            + details.cell_padding * 2. + dt.gap / 2. + 10.);
        let mut column_minimum = [
            details.icon_slot + details.name_gap + dt.font_size * 9.,
            table_parts::folder_badge_width(fm_settings::localization::tr("文件夹"), &details) + details.cell_padding * 2.,
            measure_text("999.9 GB", dt.details_font_size) + details.cell_padding * 2.,
            measure_text("2026/12/30 23:59", dt.details_font_size) + details.cell_padding * 2.,
        ];
        for (width, heading) in column_minimum.iter_mut().zip(headings) { *width = width.max(heading); }
        let saved = saved_columns.as_ref().map(|cells| order.map(|col|
            cells.iter().find(|(column, _)| *column == col).map_or(0., |(_, width)| *width)));
        let rows_layout = remote_layout::rows(row_w, column_minimum, saved);
        let compact = matches!(rows_layout, remote_layout::Rows::Details { .. });
        let separate_date = matches!(rows_layout, remote_layout::Rows::Details { separate_date: true });
        let line_h = (dt.details_font_size * 1.5).ceil();
        let row_h = geometry::physical_row_height(if compact {
            dt.row_height + line_h * if separate_date { 2. } else { 1. } + 2.
        } else { dt.row_height }, scale);
        let header_pad = (t.gap * 0.65).max(5.);
        let address_space = (inner_w - 2. * header_pad - BUTTON - 4.).max(0.);
        let device_weight = if remote_active { FontWeight::MEDIUM } else { normal };
        let browsing = has_source && !needs_pairing;
        // A single WebDAV/SFTP share often repeats the server caption. Keep the
        // root as the clickable target and the device icon for connection details.
        let same_name = browsing && roots.len() == 1 && title == active_root_label;
        let device = if same_name { 0. } else { measure(&title, t.font_size, device_weight) + 1. };
        let text_width = |label: &str| measure_text(label, t.font_size) + 1.;
        let segment_widths: Vec<_> = segments.iter().map(|(name, _)| text_width(name)).collect();
        let address = remote_layout::address(
            address_space, device, text_width(&active_root_label), has_multiple_roots,
            &segment_widths, if segments.len() > 1 { text_width("…") } else { 0. },
        );
        let device_cap = if browsing { address.device } else { device.min((address_space - 26.).max(0.)) };
        let middle_label = |text: String| {
            crate::ui_elided_label::label(text, t.font_size, crate::ui_elided_label::Elide::Middle)
                .with_clipped_tooltip(Some(&t))
        };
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
            .px(px(header_pad))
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
            .on_mouse_down(MouseButton::Right, cx.listener(|s, e: &MouseDownEvent, window, cx| {
                s.open_remote_address_menu(e.position, window, cx);
                cx.stop_propagation();
            }))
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
                                l10n("打开远端文件夹或下载文件 (Enter)", "開啟遠端資料夾或下載檔案 (Enter)", "Open folder or download file (Enter)", "フォルダーを開く、またはファイルをダウンロード (Enter)"),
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
                        .gap(px(GAP))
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
                                    source_icon,
                                    13.,
                                    if remote_active { t.accent } else { t.muted },
                                ).w(px(13.)))
                                .when(device_cap > 0., |peer| peer.child(
                                    div().w(px(device_cap)).flex_none().overflow_hidden()
                                        .font_weight(device_weight)
                                        .child(crate::ui_elided_label::label(
                                            title, t.font_size, crate::ui_elided_label::Elide::Middle,
                                        )),
                                )),
                        )
                        .when(browsing, |bar| {
                            let rid = root_for_crumb.clone();
                            let has_segs = !segments.is_empty();
                            let separator = || ui_style::glyph(Glyph::ChevronRight, 9.5, t.muted).w(px(SEPARATOR));
                            bar.when(device_cap > 0., |bar| bar.child(separator()))
                                .child(
                                    div()
                                        .id("remote-crumb-root")
                                        .flex_none()
                                        .w(px(address.root + 10. + if has_multiple_roots && !has_segs { 12. } else { 0. }))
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
                                        .child(div().w(px(address.root)).flex_none().overflow_hidden().child(middle_label(active_root_label)))
                                        .when(has_multiple_roots && !has_segs, |d| {
                                            d.child(ui_style::glyph(Glyph::ChevronDown, 9., t.muted).w(px(9.)))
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
                                .when(address.first_visible > 0, |bar| {
                                    bar.child(div().id("remote-crumb-overflow").flex_none().px(px(4.))
                                            .rounded(px(radii.row)).cursor_pointer()
                                            .hover(move |style| style.bg(hover_ctrl))
                                            .child("…")
                                            .on_click(cx.listener(|host, _, window, cx| {
                                                host.begin_remote_address_edit(window, cx);
                                                cx.stop_propagation();
                                            })))
                                })
                                .children(segments.iter().enumerate().skip(address.first_visible).map(|(idx, (name, full_rel))| {
                                    let is_last = idx + 1 == segments.len();
                                    let label_width = if is_last {
                                        address.last
                                    } else {
                                        segment_widths[idx]
                                    };
                                    let rid = root_for_crumb.clone();
                                    let rel_go = full_rel.clone();
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(GAP))
                                        .flex_none()
                                        .child(separator())
                                        .child(
                                            div()
                                                .id(("remote-crumb-seg", idx))
                                                .flex_none()
                                                .w(px(label_width + 8.))
                                                .px(px(4.))
                                                .py(px(1.))
                                                .rounded(px(radii.row))
                                                .cursor_pointer()
                                                .hover(move |s| s.bg(hover_ctrl))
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
                                                .overflow_hidden().child(middle_label(name.clone())),
                                        )
                                }))
                                // Clickable blank address area -> switches in-place to editable path input!
                                .child(
                                    div()
                                        .id("remote-addr-blank-edit")
                                        .flex_1()
                                        .min_w(px(address.edit))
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
                div().flex_1().min_h_0().min_w_0().flex().flex_col().child(inner),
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
                div().flex_1().min_h_0().min_w_0().flex().flex_col().child(inner),
                &t,
            )
            .ml(px(0.))
            .when(remote_active, |d| d.border_color(rgba((t.accent << 8) | 0x55)))
            .into_any_element()
        } else {
            let widths = match rows_layout {
                remote_layout::Rows::Table(widths) => widths,
                remote_layout::Rows::Details { .. } => {
                    let required: f32 = headings.iter().sum();
                    headings.map(|label| if required <= row_w {
                        label + (row_w - required) / 4.
                    } else { (row_w / 2.).floor() })
                }
            };
            let cells = order.into_iter().zip(widths).collect::<Vec<_>>();
            let layout = columns::Layout {
                content_width: inner_w,
                cells,
                gap: 0.,
                left: left_pad,
                right: right_pad,
            };
            let name_w = layout.cells[0].1;
            let type_w = layout.cells[1].1;
            let size_w = layout.cells[2].1;
            let mod_w = layout.cells[3].1;
            let name_leading = presentation::name_leading_with(&layout, &dt, &details);
            let name_inset = table_parts::name_inset(&layout, &dt, &details);
            // EXACT same DPI-snapped row height as Left Pane (`views/mod.rs:194`)!
            let highlight_h = (row_h - 2.).max(1.);
            let row_radius = presentation::file_row_radius(&dt, highlight_h);

            // Native `presentation::header_frame` matching Left Pane's exact typography & sort arrows
            let col_header = presentation::header_frame(&layout, &dt)
                .w_full().min_w_0()
                .when(compact, |d| d.h_auto().flex_wrap())
                .children(layout.cells.iter().enumerate().map(|(cidx, &(col, col_w))| {
                    let target_sort = match col {
                        Column::Name => RemoteSortCol::Name,
                        Column::Type => RemoteSortCol::Type,
                        Column::Size => RemoteSortCol::Size,
                        _ => RemoteSortCol::Modified,
                    };
                    let active = sort_col == target_sort;
                    let inset_l = if col == Column::Name && !compact {
                        name_leading
                    } else {
                        details.cell_padding
                    };
                    let heading = presentation::column_heading(col);
                    let grip = div().id(("remote-column-divider", cidx)).absolute()
                        .right_0().top_0().h_full().w(px(9.))
                        .child(div().absolute().right_0().top(px(6.)).bottom(px(6.)).w(px(1.))
                            .bg(rgba((dt.border << 8) | 0x68)));
                    let resize = (!compact).then(|| self.remote_resize_handle(
                        7_101_001 + cidx as u64,
                        format!("{} · {heading}", l10n("调整列宽", "調整欄寬", "Resize column", "列幅を調整")),
                        ResizeTarget::Column { column: col, widths: layout.cells.clone(), width: col_w },
                        grip, cx,
                    ));
                    div()
                        .id(("remote-col-hdr", cidx))
                        .relative()
                        .w(px(col_w)).h(px(presentation::header_height(&dt)))
                        .flex_none()
                        .min_w_0()
                        .overflow_hidden()
                        .pl(px(inset_l))
                        .pr(px(if compact { 2. } else { details.cell_padding }))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(dt.gap / 2.))
                        .when(compact, |d| d.justify_center())
                        .when(!compact && col == Column::Size, |d| d.justify_end().text_right())
                        .when(!compact && col == Column::Type && !details.left_align_type, |d| {
                            d.justify_center()
                        })
                        .text_size(px(dt.details_font_size))
                        .text_color(rgb(dt.muted))
                        .when(compact && active, |d| d.text_color(rgb(dt.accent)).font_weight(FontWeight::MEDIUM))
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
                        .children(resize)
                }));

            let row_geometry = Rc::new(entry_order.iter().enumerate().map(|(index, path)| {
                (path.clone(), Bounds::new(point(px(layout.left), px(index as f32 * row_h)),
                    size(px(layout.content_width - layout.left - layout.right), px(row_h))))
            }).collect::<Vec<_>>());
            let marquee = (!loading && error.is_none()).then(|| {
                RemoteMarquee {
                    owner: cx.weak_entity(), request, rows: row_geometry,
                    scroll: list_scroll.clone(), accent: t.accent,
                }.element()
            });
            // Virtualize visible remote rows by scroll offset so large NAS/SFTP
            // folders with thousands of entries only construct ~35 DOM rows.
            let scroll_y = (-f32::from(list_scroll.offset().y)).max(0.);
            let viewport_h = f32::from(list_scroll.bounds().size.height);
            let total_entries = entries.len();
            let (vis_start, vis_end) = if viewport_h > 1. && row_h > 1. {
                let first = (scroll_y / row_h).floor() as usize;
                let count = (viewport_h / row_h).ceil() as usize + 12;
                (first.saturating_sub(6), (first + count).min(total_entries))
            } else {
                (0, total_entries.min(80))
            };
            let spacer_top = vis_start as f32 * row_h;
            let spacer_bottom = total_entries.saturating_sub(vis_end) as f32 * row_h;
            let rows = entries.into_iter().enumerate().skip(vis_start).take(vis_end.saturating_sub(vis_start)).map(|(idx, entry)| {
                let is_sel = rd.selection.contains(&entry.rel_path);
                let rel_click = entry.rel_path.clone();
                let rel_ctx = entry.rel_path.clone();
                let rel_name = entry.rel_path.clone();
                let order_click = entry_order.clone();
                let order_name = entry_order.clone();
                let is_dir = entry.is_dir;
                let open_on_name = if is_dir { folder_name_click } else { file_name_click };
                let row_drag = rd.capture(if is_sel { None } else { Some(&entry.rel_path) });
                let drag_theme = t.clone();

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
                let full_name = entry.name.clone();
                let hint_theme = dt.clone();
                let name = div().id(("remote-row-name", idx)).w_full().min_w_0().flex().items_center()
                    .tooltip(move |_, cx| cx.new(|_| ui_style::Hint {
                        text: full_name.clone(), theme: hint_theme.clone(),
                    }).into())
                    .when(open_on_name, |name| name.on_click(cx.listener(move |s, e: &ClickEvent, window, cx| {
                        s.remote_pick_row(request, &rel_name, &order_name, e, true, window, cx);
                    })))
                    .child(table_parts::name_content(if compact { row_w } else { name_w },
                        name_inset, icon, label, &details));
                let cells = if compact {
                    let facts = div().min_w_0().flex().items_center().gap(px(dt.gap))
                        .child(div().min_w_0().truncate().child(badge_label))
                        .when(!size_text.is_empty(), |d| d.child(div().flex_none().child(size_text)));
                    let date = div().flex_none().child(mod_text);
                    let metadata = div().w(px(row_w)).max_w_full().min_w_0().pl(px(name_leading))
                        .text_size(px(dt.details_font_size)).text_color(rgb(dt.muted)).flex();
                    let metadata = if separate_date {
                        metadata.flex_col().child(facts).child(date)
                    } else {
                        metadata.items_center().justify_between().gap(px(4.)).child(facts).child(date)
                    };
                    div().w(px(row_w)).max_w_full().min_w_0().flex().flex_col().justify_center()
                        .child(name).child(metadata)
                } else {
                    div().w_full().min_w_0().flex().items_center()
                        .child(table_parts::cell(Column::Name, name_w, &dt).child(name))
                        .child(table_parts::type_cell(table_parts::cell(Column::Type, type_w, &dt), type_w, &details)
                            .child(table_parts::type_badge(badge_label, &entry.name, is_dir, is_sel, 1., &dt, &details)))
                        .child(table_parts::metadata_cell(table_parts::cell(Column::Size, size_w, &dt),
                            Column::Size, size_text, &dt, &details))
                        .child(table_parts::metadata_cell(table_parts::cell(Column::Modified, mod_w, &dt),
                            Column::Modified, mod_text, &dt, &details))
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

                let drop_path = entry.rel_path.clone();
                let external_path = entry.rel_path.clone();
                banded
                    .hover(move |d| d.bg(hover_fill))
                    .when(is_dir && can_upload, |row| row
                        .drag_over::<FileDrag>(move |style, _, _, _| style.bg(selected_fill))
                        .drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(selected_fill))
                        .on_drop(cx.listener(move |host, files: &FileDrag, _, cx| {
                            if host.transfer_ui.remote_drawer.browse_request == request {
                                host.remote_drawer_upload_drag(files, Some(drop_path.clone()), cx);
                            }
                            cx.stop_propagation();
                        }))
                        .on_drop(cx.listener(move |host, files: &ExternalPaths, _, cx| {
                            let drawer = &host.transfer_ui.remote_drawer;
                            if drawer.browse_request == request
                                && let Ok(destination) = drawer.upload_destination_for(Some(&external_path))
                            {
                                let paths = crate::external_drag::transfer_drop_paths(files);
                                if !paths.is_empty() { host.upload_remote_paths(destination, paths, cx); }
                            }
                            cx.stop_propagation();
                        })))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |s, e: &MouseDownEvent, window, cx| {
                            s.set_remote_drawer_active(true, cx);
                            window.focus(&s.transfer_ui.remote_drawer.focus);
                            s.transfer_ui.remote_drawer.root_picker_open = false;
                            let drawer = &mut s.transfer_ui.remote_drawer;
                            if drawer.browse_request != request || drawer.loading { return; }
                            if !drawer.selection.contains(&rel_ctx) {
                                drawer.selection.pick(rel_ctx.clone(), &[], Modifiers::default());
                            }
                            s.open_remote_context_menu(e.position, Some(rel_ctx.clone()), window, cx);
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    )
                    .on_click(cx.listener(move |s, e: &ClickEvent, window, cx| {
                        s.remote_pick_row(request, &rel_click, &order_click, e, e.click_count() >= 2, window, cx);
                    }))
                    .when_some(row_drag, |row, payload| row.on_drag(payload, move |drag: &RemoteFileDrag, source_offset, _, cx| {
                        cx.new(|_| RemoteDragPreview {
                            icons: drag.entries.iter().take(3)
                                .map(|entry| FileIcon { name: entry.name.clone(), directory: entry.is_dir })
                                .collect(),
                            count: drag.entries.len(),
                            source_offset,
                            destination: drag.destination.clone(),
                            theme: drag_theme.clone(),
                        })
                    }))
                    .child(cells)
            });

            let table_inner = div()
                .relative()
                .h_full()
                .min_h_0()
                .w_full().min_w_0()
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
                        .track_scroll(&list_scroll)
                        .flex()
                        .flex_col()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|s, _, window, cx| {
                                s.set_remote_drawer_active(true, cx);
                                window.focus(&s.transfer_ui.remote_drawer.focus);
                                if s.transfer_ui.remote_drawer.root_picker_open {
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
                                s.open_remote_context_menu(e.position, None, window, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .when_some(error, |d, err| {
                            let danger = ui_style::status::danger(&t, t.panel);
                            d.child(
                                div()
                                    .m(px(8.))
                                    .px(px(10.))
                                    .py(px(7.))
                                    .rounded(px(radii.control))
                                    .bg(rgba((danger << 8) | 0x16))
                                    .text_size(px(t.details_font_size))
                                    .text_color(rgb(danger))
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
                        .when_some(empty_label, |d, label| {
                            d.child(
                                div()
                                    .px(px(12.))
                                    .py(px(28.))
                                    .text_center()
                                    .text_size(px(dt.font_size))
                                    .text_color(rgb(dt.muted))
                                    .child(fm_settings::localization::tr(label)),
                            )
                        })
                        .when(spacer_top > 0., |d| d.child(div().w_full().h(px(spacer_top)).flex_none()))
                        .children(rows)
                        .when(spacer_bottom > 0., |d| d.child(div().w_full().h(px(spacer_bottom)).flex_none())),
                ).children(marquee);

            let viewport = div().id("remote-drawer-table-width").w_full().flex_1().min_h_0()
                .overflow_x_scroll().child(table_inner);
            presentation::details_surface(div().min_w_0().flex_1().min_h_0().flex().flex_col().child(viewport), &t)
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
                .occlude()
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
                        .min_w_0().truncate()
                        .text_size(px(t.font_size))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(t.text))
                        .child(label),
                )
                .child(div().flex_1().min_w(px(54.)).h(px(m.control_height)).child(inline_input))
                .child(
                    chrome::action_with_emphasis(
                        "remote-inline-ok",
                        l10n("确定", "確定", "OK", "確定"),
                        Glyph::Check.into(),
                        width >= 320.,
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
                        s.transfer_ui.remote_drawer.focus_pending = true;
                        cx.notify();
                        cx.stop_propagation();
                    })),
                )
        });

        // ── 4. Floating Root Picker Popover (0px when closed — replaces redundant root toolbar!) ──
        let root_picker_overlay = (root_picker_open && roots.len() > 1).then(|| {
            let widest = roots.iter().map(|root| {
                let weight = if root.id == current_root_id { FontWeight::MEDIUM } else { normal };
                measure(&root.label, t.font_size, weight) + 1.
            }).fold(0., f32::max);
            let (menu_x, menu_width) = remote_layout::root_menu(
                width - t.gap, 1. + header_pad + address.root_offset, widest,
            );
            let cur_rid = current_root_id.clone();
            let menu_hover = ui_style::role_surface(&t, ui_style::SurfaceRole::ControlHover);
            div()
                .id("remote-root-picker-backdrop")
                .occlude()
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
                        .id("remote-root-picker-list")
                        .left(px(menu_x))
                        .w(px(menu_width))
                        .max_h(relative(0.8))
                        .overflow_y_scroll()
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
                                RemoteRootKind::Drive => Glyph::Drive,
                                RemoteRootKind::WebDav => Glyph::WebDav,
                                RemoteRootKind::Sftp => Glyph::Sftp,
                                RemoteRootKind::Folder => Glyph::Folder,
                            };
                            div()
                                .id(("remote-root-menu-item", idx))
                                .w_full()
                                .flex_none()
                                .h(px((t.font_size * 1.5 + 6.).ceil().max(28.)))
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
                                ).w(px(13.)))
                                .child(
                                    div().flex_1().min_w_0().overflow_hidden()
                                        .font_weight(if is_active { FontWeight::MEDIUM } else { normal })
                                        .text_color(rgb(t.text))
                                        .child(middle_label(root.label.clone())),
                                )
                                .when(is_active, |d| d.child(ui_style::glyph(Glyph::Check, 11.5, t.accent).w(px(12.))))
                        })),
                )
        });

        // ── 5. Optional Streaming Quick Preview Card (overlay inside bottom of right pane) ──
        let preview_card = preview.map(|pv| {
            let (text, color, truncated) = match pv.content {
                RemotePreviewContent::Loading => (
                    l10n("正在读取预览…", "正在讀取預覽…", "Loading preview…", "プレビューを読み込み中…").to_owned(),
                    t.muted,
                    false,
                ),
                RemotePreviewContent::Text { text, truncated } if !text.is_empty() => {
                    (text, t.text, truncated)
                }
                RemotePreviewContent::Text { .. } => (
                    l10n("文件为空", "檔案為空", "Empty file", "空のファイル").to_owned(),
                    t.muted,
                    false,
                ),
                RemotePreviewContent::Unsupported => (
                    l10n("此文件暂不支持流式预览", "此檔案暫不支援串流預覽", "Streaming preview is unavailable for this file", "このファイルのプレビューは利用できません").to_owned(),
                    t.muted,
                    false,
                ),
                RemotePreviewContent::Error(error) => (error, t.danger, false),
            };
            let download_label = l10n("下载到本地", "下載到本機", "Download to this PC", "このPCにダウンロード");
            div()
                .absolute()
                .left(px(0.))
                .right(px(t.gap))
                .bottom(px(t.gap))
                .occlude()
                .max_h(px((t.font_size * 15.).max(200.)))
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
                                .text_size(px(t.font_size))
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
                        .text_size(px(t.details_font_size))
                        .text_color(rgb(color))
                        .child(text),
                )
                .child(
                    div().flex().flex_none().items_center().gap(px(8.))
                        .child(
                            div().flex_1().text_size(px(t.details_font_size)).text_color(rgb(t.muted))
                                .when(truncated, |d| d.child(l10n(
                                    "仅显示文件开头", "僅顯示檔案開頭", "Showing the start of the file", "ファイルの先頭のみを表示",
                                ))),
                        )
                        .child(
                            div().id("remote-preview-download")
                                .flex().items_center().gap(px(5.)).px(px(8.)).py(px(4.))
                                .rounded(px(radii.control)).cursor_pointer()
                                .text_size(px(t.details_font_size)).text_color(rgb(t.accent))
                                .hover(|style| style.bg(ui_style::surface(&t, t.hover)))
                                .child(ui_style::glyph(Glyph::Download, 12., t.accent))
                                .child(download_label)
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    s.remote_drawer_download(pv.rel_path.clone(), cx);
                                    cx.stop_propagation();
                                })),
                        ),
                )
        });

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
            .font(ui_style::font(&t))
            .text_size(px(t.font_size))
            .text_color(rgb(t.text))
            .track_focus(&drawer_focus)
            .capture_any_mouse_down(cx.listener(|s, _, window, cx| {
                crate::workspace_host::take_remote_focus(s, cx);
                if s.transfer_ui.remote_drawer.inline_action.is_none()
                    && !s.transfer_ui.remote_drawer.address_editing
                {
                    window.focus(&s.transfer_ui.remote_drawer.focus);
                }
            }))
            .on_action(cx.listener(|host, _: &crate::BackDirectory, _, cx| {
                host.remote_drawer_history(false, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|host, _: &crate::ForwardDirectory, _, cx| {
                host.remote_drawer_history(true, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|host, _: &crate::ParentDirectory, _, cx| {
                host.remote_drawer_up(cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|host, _: &crate::Refresh, _, cx| {
                host.remote_drawer_refresh(cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|host, _: &crate::FocusAddress, window, cx| {
                host.begin_remote_address_edit(window, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|host, _: &crate::OpenSelected, _, cx| {
                host.remote_open_selection(cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|host, _: &crate::CopyFiles, _, cx| {
                host.copy_remote_selection(cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|_, _: &crate::CutFiles, _, cx| cx.stop_propagation()))
            .on_action(cx.listener(|host, _: &crate::PasteFiles, _, cx| {
                host.paste_local_files_into_remote(cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|host, _: &crate::NewFolder, _, cx| {
                host.remote_drawer_begin_new_folder(cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|host, _: &crate::RenameFile, _, cx| {
                host.remote_drawer_begin_rename(cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|host, _: &crate::RecycleFiles, _, cx| {
                host.remote_drawer_recycle_selected(cx);
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(move |s, e: &KeyDownEvent, _, cx| {
                let drawer = &mut s.transfer_ui.remote_drawer;
                if drawer.address_editing || drawer.browse_request != request {
                    return;
                }
                let key = e.keystroke.key.as_str();
                let mods = e.keystroke.modifiers;
                if drawer.inline_action.is_some() {
                    match key {
                        "enter" => s.remote_drawer_commit_inline(cx),
                        "escape" => { drawer.inline_action = None; cx.notify(); }
                        _ => return,
                    }
                } else if key == "escape" {
                    if drawer.root_picker_open || drawer.preview.is_some() || drawer.selection.cancel() {
                        drawer.root_picker_open = false;
                        drawer.preview = None;
                        cx.notify();
                    } else {
                        return;
                    }
                } else if mods.control && !mods.alt && !mods.shift && key.eq_ignore_ascii_case("a") {
                    drawer.selection.all(&entry_order);
                    cx.notify();
                } else if key == "backspace" && !mods.modified() {
                    s.remote_drawer_up(cx);
                } else if key == "enter" && !mods.modified() {
                    s.remote_open_selection(cx);
                } else if key == "space" && !mods.modified() {
                    s.remote_drawer_preview_selected(cx);
                } else if !drawer.loading && !mods.alt && !mods.platform {
                    let current = drawer.selection.primary().and_then(|primary| entry_order.iter().position(|path| *path == primary));
                    let page = (f32::from(drawer.scroll.bounds().size.height) / row_h).floor() as usize;
                    let Some(next) = crate::views::navigation::destination(key, current, entry_order.len(), 1, page) else { return };
                    drawer.selection.pick(entry_order[next].clone(), &entry_order, mods);
                    drawer.scroll.scroll_to_item(next);
                    cx.notify();
                } else {
                    return;
                }
                cx.stop_propagation();
            }))
            .when(can_upload, |pane| {
                pane.drag_over::<FileDrag>(move |s, _, _, _| s.bg(rgba((accent << 8) | 0x0a)))
                    .drag_over::<ExternalPaths>(move |s, paths, _, _| {
                        if paths.move_transfer().is_none() { s.bg(rgba((accent << 8) | 0x0a)) } else { s }
                    })
                    .drag_over::<ExternalAttachments>(move |s, _, _, _| s.bg(rgba((accent << 8) | 0x0a)))
                    .on_drag_move(move |event: &DragMoveEvent<FileDrag>, window, cx| {
                        crate::drag_destination::offer_transfer(event, window, cx, copy_hint.clone(), 5, event.bounds);
                    })
            })
            .on_drop(cx.listener(|s, drag: &FileDrag, _, cx| {
                s.remote_drawer_upload_drag(drag, None, cx);
                cx.stop_propagation();
            }))
            .on_drop(cx.listener(|s, paths: &ExternalPaths, _, cx| {
                let staged = crate::external_drag::transfer_drop_paths(paths);
                if !staged.is_empty() {
                    s.remote_drawer_upload_local_paths(staged, cx);
                }
                cx.stop_propagation();
            }))
            .on_drop(cx.listener(|s, files: &ExternalAttachments, _, cx| {
                match crate::external_drag::stage_attachments(files) {
                    Ok((staging, paths)) => {
                        files.accept_copy();
                        s.transfer_ui.remote_drawer.attachment_stagings.push(staging);
                        s.remote_drawer_upload_local_paths(paths, cx);
                    }
                    Err(error) => s.operation_error(error, cx),
                }
                cx.stop_propagation();
            }))
            .child(pane_header)
            .child(body)
            .children(inline_overlay)
            .children(root_picker_overlay)
            .children(preview_card);

        let inner_panel = crate::main_chrome::with_mouse_history_handler(inner_panel, cx, |host, forward, cx| {
            host.set_remote_drawer_active(true, cx);
            host.remote_drawer_history(forward, cx);
        });
        let grip = crate::sidebar::splitter::hit(self, 7_101_000, true, false, false, &t, cx)
            .w(px(SPLITTER_WIDTH)).h_full().flex_none();
        let divider = self.remote_resize_handle(
            7_101_000, fm_settings::localization::tr("调整分栏大小").to_owned(),
            ResizeTarget::Split { available: avail_w, minimum, width },
            grip, cx,
        );
        div()
            .h_full().min_h_0().flex_none().flex()
            .on_drag_move(|event: &DragMoveEvent<DrawerResize>, _, cx| {
                let drag = event.drag(cx).clone();
                drag.update(event.event.position.x, cx);
            })
            .child(divider)
            .child(div()
            .id("remote-device-drawer-motion")
            .w(px(animated_width))
            .h_full()
            .min_h_0()
            .flex_none()
            .overflow_hidden()
            .opacity(reveal)
            .child(inner_panel))
            .into_any_element()
    }

    fn render_remote_launcher(
        &self,
        t: &fm_contracts::ThemeSnapshot,
        radii: ui_style::CornerRadii,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let transfer = &self.preferences.read(cx).prefs.transfer;
        let davs = &transfer.webdav_servers;
        let sftps = &transfer.sftp_servers;
        let mut choices: Vec<AnyElement> = Vec::new();
        for (idx, peer) in self.transfer_ui.snapshot.nearby_peers().enumerate() {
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
                    .child(ui_style::glyph(super::device_glyph(peer.device_kind, peer.protocol), 16., t.text))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(t.font_size))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(t.text))
                            .child(peer.alias.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(t.details_font_size))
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
                    .child(ui_style::glyph(Glyph::WebDav, 16., t.text))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(t.font_size))
                            .text_color(rgb(t.text))
                            .child(srv.label.clone()),
                    )
                    .child(div().text_size(px(t.details_font_size)).text_color(rgb(t.accent)).child("WebDAV"))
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
                    .child(ui_style::glyph(Glyph::Sftp, 16., t.text))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(t.font_size))
                            .text_color(rgb(t.text))
                            .child(srv.label.clone()),
                    )
                    .child(div().text_size(px(t.details_font_size)).text_color(rgb(t.accent)).child("SFTP"))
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
                    .child(ui_style::glyph(Glyph::RemoteDrawer, 19., t.accent)),
            )
            .child(
                div()
                    .text_size(px(t.font_size))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(t.text))
                    .child(fm_settings::localization::tr("选择要实时浏览的远端设备")),
            )
            .child(
                div()
                    .text_center()
                    .text_size(px(t.details_font_size))
                    .text_color(rgb(t.muted))
                    .child(fm_settings::localization::tr("远端目录直接以 FilesMate 原生双栏呈现，共享顶部工具栏与拖拽互传。")),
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
                            fm_settings::localization::tr("打开快传添加设备"),
                            Glyph::QuickSend.into(),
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
                            fm_settings::localization::tr("连接 WebDAV / SFTP"),
                            Glyph::Server.into(),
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
                    .text_size(px(t.font_size))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(t.text))
                    .child(l10n("需要首次安全配对", "需要首次安全配對", "First-time Pairing Required", "初回ペアリングが必要です")),
            )
            .child(
                div()
                    .text_center()
                    .text_size(px(t.details_font_size))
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
                        .text_size(px(t.details_font_size))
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
                        .bg(rgba((t.danger << 8) | 0x18))
                        .text_size(px(t.details_font_size))
                        .text_color(rgb(t.danger))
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

    fn remote_pick_row(
        &mut self, request: u64, path: &str, order: &[String], event: &ClickEvent,
        open: bool, window: &mut Window, cx: &mut Context<Self>,
    ) {
        let drawer = &mut self.transfer_ui.remote_drawer;
        if drawer.browse_request != request || drawer.loading { return; }
        let modifiers = event.modifiers();
        drawer.selection.pick(path.to_owned(), order, modifiers);
        drawer.root_picker_open = false;
        window.focus(&drawer.focus);
        self.set_remote_drawer_active(true, cx);
        if open && !modifiers.modified() {
            self.remote_open_selection(cx);
        }
        cx.notify();
        cx.stop_propagation();
    }

    fn remote_open_selection(&mut self, cx: &mut Context<Self>) {
        let drawer = &self.transfer_ui.remote_drawer;
        if drawer.loading || !drawer.permission.can_browse() { return; }
        let Some(path) = drawer.single_selected() else { return };
        if drawer.entries.iter().any(|entry| entry.rel_path == path && entry.is_dir) {
            self.remote_drawer_navigate(drawer.current_root_id.clone(), path, true, cx);
        } else {
            self.remote_drawer_preview_selected(cx);
        }
    }

    fn open_remote_address_menu(
        &mut self, anchor: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>,
    ) {
        use fm_settings::localization::tr;
        let drawer = &self.transfer_ui.remote_drawer;
        let Some(source) = drawer.source.clone() else { return };
        if drawer.needs_pairing || drawer.inline_action.is_some() { return; }
        let request = drawer.browse_request;
        let path = self.remote_drawer_editable_path();
        let current = move |host: &Self| {
            let d = &host.transfer_ui.remote_drawer;
            d.open && d.active && !d.needs_pairing && d.source.as_ref() == Some(&source)
                && d.browse_request == request && d.inline_action.is_none()
        };
        let mut menu = Menu::default();
        let ready = drawer.roots.iter().any(|root| root.id == drawer.current_root_id);
        let still_current = current.clone();
        menu.add(62821, tr("复制路径"), Glyph::Link.into(), ready, move |host, cx| {
            if still_current(host) { cx.write_to_clipboard(ClipboardItem::new_string(path.clone())); }
        });
        let still_current = current.clone();
        menu.add(62822, tr("编辑路径"), Glyph::Rename.into(), true, move |host, cx| {
            if still_current(host) { host.request_remote_address_edit(cx); }
        });
        menu.shortcut("Ctrl+L");
        menu.separator();
        let text = cx.read_from_clipboard().and_then(|item| item.text());
        let path = text.as_deref().and_then(super::remote_clipboard_path).map(str::to_owned);
        menu.add(62823, tr("粘贴并转向"), Glyph::Paste.into(),
            ready && drawer.permission.can_browse() && path.is_some(), move |host, cx| {
                let Some(path) = &path else { return };
                if current(host) && host.transfer_ui.remote_drawer.permission.can_browse()
                    && cx.read_from_clipboard().and_then(|item| item.text()) == text
                {
                    host.go_to_remote_address(path, cx);
                }
            });
        menu.open(self, anchor, window, cx);
    }

    fn open_remote_context_menu(
        &mut self,
        anchor: Point<Pixels>,
        selected: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let drawer = &self.transfer_ui.remote_drawer;
        let Some(source) = drawer.source.clone() else { return };
        let request = drawer.browse_request;
        let permission = drawer.permission;
        let selected_one = drawer.selection.len() == 1;
        let entry = selected.as_deref()
            .and_then(|path| drawer.entries.iter().find(|entry| entry.rel_path == path));
        let bound = |run: fn(&mut Self, &mut Context<Self>)| {
            let selected = selected.clone();
            move |host: &mut Self, cx: &mut Context<Self>| {
                let drawer = &host.transfer_ui.remote_drawer;
                if drawer.open && !drawer.loading && drawer.browse_request == request
                    && selected.as_ref().is_none_or(|path| drawer.selection.contains(path))
                {
                    run(host, cx);
                }
            }
        };

        let mut menu = Menu::default();
        if let Some(entry) = entry {
            if selected_one {
                menu.add(62810, if entry.is_dir {
                    l10n("打开文件夹", "開啟資料夾", "Open folder", "フォルダーを開く")
                } else {
                    l10n("流式预览", "串流預覽", "Streaming preview", "ストリーミングプレビュー")
                }, if entry.is_dir { Glyph::Open } else { Glyph::Preview }.into(),
                    permission.can_browse(), bound(Self::remote_open_selection));
                menu.shortcut("Enter");
            }
            menu.add(62818, fm_settings::localization::tr("复制"),
                Glyph::Copy.into(), permission.can_browse(), bound(Self::copy_remote_selection));
            menu.shortcut("Ctrl+C");
            menu.add(62812, l10n("复制到当前本地目录", "複製到目前的本機目錄", "Copy to current local folder", "現在のローカルフォルダーへコピー"),
                Glyph::Download.into(), permission.can_browse(), bound(Self::remote_drawer_download_selected));
            menu.add(62819, l10n("复制远端路径", "複製遠端路徑", "Copy remote path", "リモートパスをコピー"),
                Glyph::Link.into(), true, bound(|host, cx| {
                    let drawer = &host.transfer_ui.remote_drawer;
                    let selected_paths: Vec<String> = drawer.entries.iter()
                        .filter(|e| drawer.selection.contains(&e.rel_path))
                        .map(|e| {
                            if e.rel_path.starts_with('/') { e.rel_path.clone() } else { format!("/{}", e.rel_path) }
                        })
                        .collect();
                    if !selected_paths.is_empty() {
                        let text = selected_paths.join("\r\n");
                        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                        host.operation_notice(format!("{}：{text}", l10n("已复制远端路径", "已複製遠端路徑", "Copied remote path", "リモートパスをコピーしました")), cx);
                    }
                }));
            menu.separator();
            menu.add(62813, fm_settings::localization::tr("重命名"), Glyph::Rename.into(),
                selected_one && permission.can_write(), bound(Self::remote_drawer_begin_rename));
            menu.shortcut("F2");
            let remove_label = if matches!(source, fm_transfer::RemoteSource::FmLink { .. }) {
                if permission.can_recycle() {
                    l10n("移入对方回收站", "移入對方資源回收筒", "Move to remote Recycle Bin", "リモートのごみ箱に移動")
                } else {
                    l10n("移入对方回收站（需对方授权）", "移入對方資源回收筒（需對方授權）",
                        "Move to remote Recycle Bin (permission required)", "リモートのごみ箱に移動（権限が必要）")
                }
            } else {
                l10n("从服务器删除…", "從伺服器刪除…", "Delete from server…", "サーバーから削除…")
            };
            menu.add(62814, remove_label, Glyph::Recycle.into(), permission.can_recycle(),
                bound(Self::remote_drawer_recycle_selected));
            menu.shortcut("Del");
        } else {
            menu.add(62815, fm_settings::localization::tr("新建文件夹"), Glyph::NewFolder.into(),
                permission.can_write(), bound(Self::remote_drawer_begin_new_folder));
            menu.add(62820, l10n("粘贴本地文件到此处", "貼上本機檔案到此處", "Paste local files here", "ローカルファイルをここに貼り付け"),
                Glyph::Paste.into(), permission.can_write(), bound(Self::paste_local_files_into_remote));
            menu.shortcut("Ctrl+V");
            let local = self.transfer_source(cx);
            let target = self.endpoint_for(&source, cx);
            let destination = drawer.upload_destination().ok();
            menu.add(62816, l10n("上传本地选中项", "上傳選取的本機項目", "Upload selected local items", "ローカルで選択した項目をアップロード"),
                Glyph::Upload.into(), permission.can_write() && destination.is_some() && !matches!(local, Ok(None)),
                move |host, cx| {
                    if let Some(destination) = destination.clone() {
                        host.remote_drawer_upload_source(local.clone(), request, None, destination, target.clone(), cx);
                    }
                });
            menu.separator();
            menu.add(62817, l10n("刷新目录", "重新整理目錄", "Refresh folder", "フォルダーを更新"),
                Glyph::Refresh.into(), true, bound(Self::remote_drawer_refresh));
        }
        menu.open(self, anchor, window, cx);
    }
}
