//! Nearby and remote entries use the same columns, selection and keyboard
//! behaviour as the other sidebar links. Only the drop actions vary by target.
use super::{Endpoint, ServerModalKind, device_glyph, sidebar_menu::DevicesMenu};
use crate::{
    Browser, FileDrag, chrome_ui as chrome, drag_destination, semantic, sidebar::presentation,
    ui_catalog::Glyph, ui_style,
};
use fm_contracts::ThemeSnapshot;
use fm_settings::{
    localization::{format as localize, tr},
    sidebar::Group,
};
use fm_transfer::{ProtocolKind, RemoteSource};
use gpui::{prelude::*, *};
use std::rc::Rc;

struct Link {
    node: u64,
    key: &'static str,
    label: SharedString,
    glyph: Glyph,
    selected: bool,
    menu: DevicesMenu,
    run: semantic::Command,
}

impl Link {
    fn render(
        self,
        host: &Browser,
        density: chrome::Density,
        theme: &ThemeSnapshot,
        frame: &semantic::Frame,
        cx: &mut Context<Browser>,
        decorate: impl FnOnce(Stateful<Div>, &Context<Browser>) -> Stateful<Div>,
    ) -> AnyElement {
        let Self {
            node,
            key,
            label,
            glyph,
            selected,
            menu,
            run,
        } = self;
        let focus = host.semantic_focus(node, cx);
        let keyboard_focus = focus.clone();
        let mouse = run.clone();
        let keyboard = run.clone();
        let icon = ui_style::glyph_inherited(glyph, presentation::metrics(theme).icon);
        let row = chrome::sidebar_item(
            (key, node),
            label.clone(),
            icon.into_any_element(),
            selected,
            density,
            theme,
        )
        .track_focus(&focus)
        .tab_stop(true)
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |s, event: &MouseDownEvent, window, cx| {
                s.open_devices_context(menu.clone(), event.position, window, cx);
                cx.stop_propagation();
            }),
        )
        .on_click(cx.listener(move |s, event: &ClickEvent, _, cx| {
            if !event.is_keyboard() {
                mouse(s, cx);
            }
            cx.stop_propagation();
        }))
        .on_key_down(cx.listener(move |s, event: &KeyDownEvent, window, cx| {
            if keyboard_focus.is_focused(window)
                && matches!(event.keystroke.key.as_str(), "enter" | "space")
            {
                if !event.is_held {
                    keyboard(s, cx);
                }
                cx.stop_propagation();
            }
        }));
        semantic::element(
            decorate(row, cx),
            node,
            1,
            fm_platform_windows::accessibility::Role::Button,
            label.to_string(),
            Some(semantic::Route::Button { key, run }),
            Some(focus),
            frame,
        )
        .sidebar_row_focus()
        .into_any_element()
    }
}

fn drop_feedback(row: Stateful<Div>, accent: u32, hint: String, priority: u8) -> Stateful<Div> {
    let highlight = rgba((accent << 8) | 0x2e);
    row.drag_over::<FileDrag>(move |s, _, _, _| s.bg(highlight))
        .drag_over::<ExternalPaths>(move |s, _, _, _| s.bg(highlight))
        .on_drag_move(move |ev: &DragMoveEvent<FileDrag>, w, cx| {
            drag_destination::offer_transfer(ev, w, cx, hint.clone(), priority, ev.bounds);
        })
}

fn quick_drop(row: Stateful<Div>, accent: u32, priority: u8, cx: &Context<Browser>) -> Stateful<Div> {
    drop_feedback(row, accent, tr("快速传送到默认设备").into(), priority)
        .on_drop(cx.listener(|s, drag: &FileDrag, _, cx| {
            s.quick_drop_selection(drag, cx);
            cx.stop_propagation();
        }))
        .on_drop(cx.listener(|s, paths: &ExternalPaths, _, cx| {
            s.quick_drop_paths_to_default_or_hub(crate::external_drag::transfer_drop_paths(paths), cx);
            cx.stop_propagation();
        }))
}

fn protocol_badge(protocol: &'static str, online: bool, t: &ThemeSnapshot) -> Div {
    let size = (t.font_size * 0.76).clamp(10., 14.);
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(4.))
        .h(px((size * 1.65).ceil()))
        .px(px(5.))
        .rounded(px(chrome::metrics(t).badge_radius))
        .bg(rgba((t.accent << 8) | 0x18))
        .text_color(rgb(t.accent))
        .text_size(px(size))
        .line_height(px(size * 1.4))
        .font_weight(FontWeight::SEMIBOLD)
        .when(online, |d| {
            d.child(div().size(px(4.)).rounded_full().bg(rgb(t.accent)))
        })
        .child(protocol)
}

impl Browser {
    fn render_transfer_target(
        &self,
        target: Endpoint,
        index: usize,
        density: chrome::Density,
        t: &ThemeSnapshot,
        frame: &semantic::Frame,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (key, base, name, source, glyph, protocol) = match &target {
            Endpoint::Peer(peer) => (
                "sidebar-peer",
                62490,
                &peer.alias,
                RemoteSource::FmLink {
                    peer_id: peer.id.clone(),
                },
                device_glyph(peer.device_kind, peer.protocol),
                if peer.protocol == ProtocolKind::FilesMateLan {
                    "FM"
                } else {
                    "LS"
                },
            ),
            Endpoint::WebDav { id, label, .. } => (
                "sidebar-webdav",
                (1u64 << 43) + 8_000_000,
                label,
                RemoteSource::WebDav {
                    server_id: id.clone(),
                },
                Glyph::WebDav,
                "DAV",
            ),
            Endpoint::Sftp(server) => (
                "sidebar-sftp",
                (1u64 << 43) + 9_000_000,
                &server.label,
                RemoteSource::Sftp {
                    server_id: server.id.clone(),
                },
                Glyph::Sftp,
                "SFTP",
            ),
        };
        let drawer = &self.transfer_ui.remote_drawer;
        let online = matches!(&target, Endpoint::Peer(peer) if peer.online);
        let hint = match &target {
            Endpoint::Peer(_) => localize("发送到 {name}", &[("name", name.clone())]),
            _ => localize(
                "上传到 {name} ({protocol})",
                &[
                    ("name", name.clone()),
                    (
                        "protocol",
                        if protocol == "DAV" { "WebDAV" } else { protocol }.into(),
                    ),
                ],
            ),
        };
        let link = Link {
            key,
            node: base + index as u64,
            label: name.clone().into(),
            glyph,
            selected: drawer.open && drawer.source.as_ref() == Some(&source),
            menu: DevicesMenu::Target(source.clone()),
            run: Rc::new(move |s, cx| s.toggle_remote_sidebar_source(source.clone(), cx)),
        };
        // Both drop routes refer to exactly the endpoint the user saw.
        let target = Rc::new(target);
        let external = target.clone();
        link.render(self, density, t, frame, cx, |row, cx| {
            drop_feedback(row, t.accent, hint, 5)
                .when(density.sidebar_labels(), |d| {
                    d.child(protocol_badge(protocol, online, t))
                })
                .on_drop(cx.listener(move |s, drag: &FileDrag, _, cx| {
                    s.drop_files_to_endpoint(drag, (*target).clone(), cx);
                    cx.stop_propagation();
                }))
                .on_drop(cx.listener(move |s, paths: &ExternalPaths, _, cx| {
                    let files = crate::external_drag::transfer_drop_paths(paths);
                    s.drop_to_endpoint((*external).clone(), files, cx);
                    cx.stop_propagation();
                }))
        })
    }
    pub(crate) fn render_devices_sidebar(
        &mut self,
        density: chrome::Density,
        frame: &semantic::Frame,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let add = density.sidebar_labels().then(|| {
            chrome::sidebar_heading_action(
                "sidebar-devices-add-server",
                Glyph::Add,
                tr("添加固定 IP / WebDAV / SFTP"),
                &t,
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|s, event: &MouseDownEvent, window, cx| {
                    s.open_devices_context(DevicesMenu::Section, event.position, window, cx);
                    cx.stop_propagation();
                }),
            )
            .on_click(cx.listener(|s, _, _, cx| {
                s.open_add_server_modal(ServerModalKind::WebDav, cx);
                cx.stop_propagation();
            }))
            .into_any_element()
        });
        let inner = self.sidebar_group_heading(
            Group::Devices,
            tr("附近与远程"),
            chrome::Icon::Shared(Glyph::Devices),
            add,
            density,
            frame,
            cx,
        );
        let heading = div()
            .id("sidebar-devices-heading-drop")
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|s, event: &MouseDownEvent, window, cx| {
                    s.open_devices_context(DevicesMenu::Section, event.position, window, cx);
                    cx.stop_propagation();
                }),
            )
            .w_full()
            .rounded(px(presentation::metrics(&t).radius))
            .child(inner);
        let heading = quick_drop(heading, t.accent, 4, cx).into_any_element();
        let mut rows = Vec::new();
        if self.sidebar_collapsed(Group::Devices, cx) {
            return chrome::sidebar_group(heading, rows, false, &t).into_any_element();
        }

        let snapshot = &self.transfer_ui.snapshot;
        for (index, peer) in snapshot.nearby_peers().enumerate() {
            rows.push(self.render_transfer_target(Endpoint::device(peer), index, density, &t, frame, cx));
        }
        let prefs = self.preferences.read(cx);
        let transfer = &prefs.prefs.transfer;
        let servers: Vec<_> = transfer
            .webdav_servers
            .iter()
            .map(Endpoint::dav)
            .enumerate()
            .chain(
                transfer
                    .sftp_servers
                    .iter()
                    .cloned()
                    .map(Endpoint::Sftp)
                    .enumerate(),
            )
            .collect();
        for (index, server) in servers {
            rows.push(self.render_transfer_target(server, index, density, &t, frame, cx));
        }
        if rows.is_empty() && density.sidebar_labels() {
            let metrics = presentation::metrics(&t);
            let message = if snapshot.scanning {
                tr("正在搜索局域网设备…")
            } else {
                tr("暂无附近设备")
            };
            rows.push(
                div()
                    .px(px(metrics.padding))
                    .py(px(2.))
                    .truncate()
                    .text_size(px(metrics.secondary))
                    .text_color(rgb(t.muted))
                    .child(message)
                    .into_any_element(),
            );
        }

        rows.push(
            Link {
                node: 62480,
                key: "sidebar-quick-send",
                label: tr("快传").into(),
                glyph: Glyph::QuickSend,
                selected: false,
                menu: DevicesMenu::QuickSend,
                run: Rc::new(|s, cx| s.open_quick_send_for_selection(cx)),
            }
            .render(self, density, &t, frame, cx, |row, cx| {
                quick_drop(row, t.accent, 5, cx)
            }),
        );
        rows.push(
            Link {
                node: 62482,
                key: "sidebar-remote-drawer",
                label: tr("远端文件抽屉").into(),
                glyph: Glyph::RemoteDrawer,
                selected: self.transfer_ui.remote_drawer.open
                    && self.transfer_ui.remote_drawer.source.is_none(),
                menu: DevicesMenu::RemoteDrawer,
                run: Rc::new(|s, cx| s.toggle_remote_drawer_launcher(cx)),
            }
            .render(self, density, &t, frame, cx, |row, _| row),
        );
        rows.push(
            Link {
                node: 62481,
                key: "sidebar-web-drop",
                label: tr("扫码网页收发").into(),
                glyph: Glyph::QrCode,
                selected: false,
                menu: DevicesMenu::QrDrop,
                run: Rc::new(|s, cx| s.start_web_drop_for_selection(cx)),
            }
            .render(self, density, &t, frame, cx, |row, cx| {
                drop_feedback(row, t.accent, tr("生成二维码发给手机").into(), 5)
                    .on_drop(cx.listener(|s, drag: &FileDrag, _, cx| {
                        s.prepare_transfer(
                            Ok(Some(super::TransferSource::drag(drag))),
                            cx,
                            Self::start_web_drop_with_paths,
                        );
                        cx.stop_propagation();
                    }))
                    .on_drop(cx.listener(|s, paths: &ExternalPaths, _, cx| {
                        s.start_web_drop_with_paths(
                            crate::external_drag::transfer_drop_paths(paths),
                            cx,
                        );
                        cx.stop_propagation();
                    }))
            }),
        );

        chrome::sidebar_group(heading, rows, false, &t).into_any_element()
    }
}
