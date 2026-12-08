//! Standalone Floating, Draggable, Always-on-Top ("置顶") Native Transfer Hub Window.
//! Unifies:
//! 1. LAN & Saved-IP Device Discovery (multi-select + default target + direct Remote Drawer launcher + drag-and-drop send)
//! 2. Integrated Mobile QR Web Drop (zero extra popup windows)
//! 3. Integrated WebDAV / SFTP Server Manager (zero extra popup windows)

use super::{ServerModalKind, device_glyph, l10n, shared_transfer_handle};
use crate::{Browser, FileDrag, input, ui_catalog::Glyph, ui_style};
use fm_contracts::ThemeSnapshot;
use fm_settings::transfer::{SftpServerSetting, WebDavServerSetting};
use fm_transfer::{
    PeerDevice, ProtocolKind, TransferDirection, TransferHandle, TransferSnapshot,
    TransferStatus, encode_qr, format_bytes, format_speed,
};
use gpui::{prelude::*, *};
use std::{
    path::PathBuf,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

#[link(name = "user32")]
unsafe extern "system" {
    fn SetWindowPos(
        hwnd: isize,
        after: isize,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        flags: u32,
    ) -> i32;
}

const HWND_TOPMOST: isize = -1;
const HWND_NOTOPMOST: isize = -2;
const SWP_TOPMOST_FLAGS: u32 = 0x0013; // SWP_NOSIZE | SWP_NOMOVE | SWP_NOACTIVATE

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HubTab {
    Send,
    QrDrop,
    Servers,
}

static HUB_WINDOW: OnceLock<Mutex<Option<WindowHandle<TransferHubView>>>> = OnceLock::new();

pub(crate) fn close_hub_window(cx: &mut App) {
    if let Some(lock) = HUB_WINDOW.get()
        && let Ok(mut guard) = lock.lock()
        && let Some(handle) = guard.take()
    {
        let _ = handle.update(cx, |_, window, _| {
            window.remove_window();
        });
    }
}

pub(crate) fn open_or_focus_hub(
    owner: WeakEntity<Browser>,
    preferences: Entity<crate::settings::State>,
    theme: Entity<ThemeSnapshot>,
    initial_paths: Vec<PathBuf>,
    initial_tab: HubTab,
    cx: &mut App,
) {
    let lock = HUB_WINDOW.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = lock.lock()
        && let Some(existing) = *guard
    {
        let updated = existing.update(cx, |view, window, cx| {
            view.set_tab(initial_tab, cx);
            if !initial_paths.is_empty() {
                view.stage_paths_for_send(initial_paths.clone(), cx);
            }
            window.activate_window();
            cx.notify();
        });
        if updated.is_ok() {
            return;
        }
        *guard = None;
    }

    let handle_res = cx.open_window(
        WindowOptions {
            #[cfg(windows)]
            clip_composition_corners: true,
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(464.), px(628.)),
                cx,
            ))),
            titlebar: Some(TitlebarOptions {
                title: Some("FilesMate · 极速快传".into()),
                appears_transparent: true,
                ..Default::default()
            }),
            show: true,
            focus: true,
            is_minimizable: true,
            window_min_size: Some(size(px(412.), px(500.))),
            ..Default::default()
        },
        move |window, cx| {
            cx.new(|cx| {
                TransferHubView::new(
                    owner,
                    preferences,
                    theme,
                    initial_paths,
                    initial_tab,
                    window,
                    cx,
                )
            })
        },
    );

    if let Ok(handle) = handle_res
        && let Ok(mut guard) = lock.lock()
    {
        *guard = Some(handle);
    }
}

pub(crate) struct TransferHubView {
    owner: WeakEntity<Browser>,
    preferences: Entity<crate::settings::State>,
    theme: Entity<ThemeSnapshot>,
    focus: FocusHandle,
    tab: HubTab,
    pinned: bool,
    snapshot: TransferSnapshot,
    service: Option<TransferHandle>,
    /// Multi-selected target peer IDs; empty means auto-target default peer or first online peer.
    selected_peer_ids: Vec<String>,
    /// Pre-selected target folder for single FilesMate peer: (root_id, rel_path, label).
    chosen_target: Option<(String, String, String)>,
    /// Staged files waiting for confirmation (when ask_target_on_send is true, or pre-loaded, or no online peer).
    staged_paths: Vec<PathBuf>,
    /// Manual IP input & feedback
    manual_ip_input: Entity<input::Input>,
    manual_busy: bool,
    manual_error: Option<String>,
    /// Animated refresh burst epoch
    scan_epoch: u64,
    scan_anim_until: Option<Instant>,
    /// Status banner feedback inside hub
    notice: Option<(String, bool, Instant)>,
    /// QR Web Drop state
    qr_copied: bool,
    qr_starting: bool,
    qr_shared_paths: Vec<PathBuf>,
    /// Inline WebDAV / SFTP add form state (inside Servers tab — zero extra modal!)
    add_server_open: bool,
    server_kind: ServerModalKind,
    srv_label: Entity<input::Input>,
    srv_host: Entity<input::Input>,
    srv_port: Entity<input::Input>,
    srv_user: Entity<input::Input>,
    srv_secret: Entity<input::Input>,
    srv_dir: Entity<input::Input>,
    srv_allow_http: bool,
    srv_allow_self_tls: bool,
    srv_error: Option<String>,
    _subs: Vec<Subscription>,
}

impl TransferHubView {
    fn new(
        owner: WeakEntity<Browser>,
        preferences: Entity<crate::settings::State>,
        theme: Entity<ThemeSnapshot>,
        initial_paths: Vec<PathBuf>,
        initial_tab: HubTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus);

        let manual_ip_input = cx.new(|cx| input::Input::new("192.168.1.x:53317", theme.clone(), cx));
        let srv_label = cx.new(|cx| input::Input::new("我的 NAS / 服务器", theme.clone(), cx));
        let srv_host = cx.new(|cx| input::Input::new("https://nas.example.com/dav", theme.clone(), cx));
        let srv_port = cx.new(|cx| input::Input::new("22", theme.clone(), cx));
        let srv_user = cx.new(|cx| input::Input::new("admin", theme.clone(), cx));
        let srv_secret = cx.new(|cx| input::Input::new("密码（Windows DPAPI 加密）", theme.clone(), cx));
        let srv_dir = cx.new(|cx| input::Input::new("/", theme.clone(), cx));

        let subs = vec![
            cx.observe(&theme, |_, _, cx| cx.notify()),
            cx.observe(&preferences, |this, _, cx| {
                this.refresh_service_handle(cx);
                cx.notify();
            }),
        ];

        let mut view = Self {
            owner,
            preferences,
            theme,
            focus,
            tab: initial_tab,
            pinned: false,
            snapshot: TransferSnapshot::default(),
            service: None,
            selected_peer_ids: Vec::new(),
            chosen_target: None,
            staged_paths: initial_paths,
            manual_ip_input,
            manual_busy: false,
            manual_error: None,
            scan_epoch: 0,
            scan_anim_until: None,
            notice: None,
            qr_copied: false,
            qr_starting: false,
            qr_shared_paths: Vec::new(),
            add_server_open: false,
            server_kind: ServerModalKind::WebDav,
            srv_label,
            srv_host,
            srv_port,
            srv_user,
            srv_secret,
            srv_dir,
            srv_allow_http: false,
            srv_allow_self_tls: false,
            srv_error: None,
            _subs: subs,
        };
        view.refresh_service_handle(cx);
        view.trigger_scan_with_anim(cx);
        if initial_tab == HubTab::QrDrop {
            view.ensure_qr_started(cx);
        }
        view
    }

    fn refresh_service_handle(&mut self, cx: &mut Context<Self>) {
        if self.service.is_some() {
            if let Some(svc) = &self.service {
                self.snapshot = svc.snapshot();
            }
            return;
        }
        if let Some(handle) = shared_transfer_handle() {
            self.snapshot = handle.snapshot();
            let rx = handle.events();
            let h_clone = handle.clone();
            self.service = Some(handle);
            cx.spawn(async move |this, cx| {
                while rx.recv().await.is_ok() {
                    let snap = h_clone.snapshot();
                    let ok = this.update(cx, |v, cx| {
                        v.snapshot = snap;
                        cx.notify();
                    });
                    if ok.is_err() {
                        break;
                    }
                }
            })
            .detach();
        }
    }

    fn set_notice(&mut self, msg: String, is_err: bool, cx: &mut Context<Self>) {
        let stamp = Instant::now();
        self.notice = Some((msg, is_err, stamp));
        cx.notify();
        cx.spawn(async move |this, cx| {
            Timer::after(Duration::from_millis(3200)).await;
            let _ = this.update(cx, |v, cx| {
                if v.notice.as_ref().is_some_and(|(_, _, at)| *at == stamp) {
                    v.notice = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn set_tab(&mut self, tab: HubTab, cx: &mut Context<Self>) {
        self.tab = tab;
        self.refresh_service_handle(cx);
        if tab == HubTab::QrDrop {
            self.ensure_qr_started(cx);
        }
        cx.notify();
    }

    fn toggle_pinned(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.pinned = !self.pinned;
        let hwnd = crate::host_search::native_window_handle(window);
        if hwnd != 0 {
            let after = if self.pinned {
                HWND_TOPMOST
            } else {
                HWND_NOTOPMOST
            };
            unsafe {
                SetWindowPos(hwnd, after, 0, 0, 0, 0, SWP_TOPMOST_FLAGS);
            }
        }
        cx.notify();
    }

    fn trigger_scan_with_anim(&mut self, cx: &mut Context<Self>) {
        self.refresh_service_handle(cx);
        if let Some(svc) = &self.service {
            svc.trigger_scan();
        }
        self.scan_epoch = self.scan_epoch.wrapping_add(1);
        let until = Instant::now() + Duration::from_millis(1500);
        self.scan_anim_until = Some(until);
        cx.notify();
        cx.spawn(async move |this, cx| {
            Timer::after(Duration::from_millis(1550)).await;
            let _ = this.update(cx, |v, cx| {
                if v.scan_anim_until.is_some_and(|t| t <= Instant::now()) {
                    v.scan_anim_until = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn is_scanning_visual(&self) -> bool {
        self.snapshot.scanning
            || self
                .scan_anim_until
                .is_some_and(|until| until > Instant::now())
    }

    fn enable_transfer_from_hub(&mut self, cx: &mut Context<Self>) {
        let _ = self.owner.update(cx, |browser, cx| {
            browser.preferences.update(cx, |st, cx| {
                st.change(|p| p.transfer.enabled = true, cx);
            });
            browser.sync_transfer_preferences(cx);
        });
        self.refresh_service_handle(cx);
        self.trigger_scan_with_anim(cx);
        if self.tab == HubTab::QrDrop {
            self.ensure_qr_started(cx);
        }
        cx.notify();
    }

    fn ensure_qr_started(&mut self, cx: &mut Context<Self>) {
        self.refresh_service_handle(cx);
        let Some(svc) = self.service.clone() else {
            return;
        };
        if self.snapshot.web_drop.is_some() || self.qr_starting {
            return;
        }
        let files: Vec<PathBuf> = self
            .staged_paths
            .iter()
            .filter(|p| p.is_file())
            .cloned()
            .collect();
        self.qr_shared_paths = files.clone();
        self.qr_starting = true;
        self.qr_copied = false;
        cx.notify();
        let rx = svc.start_web_drop(files, None);
        cx.spawn(async move |this, cx| {
            let res = rx.await;
            let _ = this.update(cx, |v, cx| {
                v.qr_starting = false;
                match res {
                    Ok(Ok(_)) => {
                        v.snapshot = svc.snapshot();
                    }
                    Ok(Err(e)) => {
                        v.set_notice(format!("启动手机扫码服务失败：{e}"), true, cx);
                    }
                    Err(_) => {
                        v.set_notice("扫码网页服务启动中断".into(), true, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn add_qr_share_files(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.refresh_service_handle(cx);
        let Some(svc) = self.service.clone() else {
            self.set_notice("请先启用跨设备传输服务".into(), true, cx);
            return;
        };
        let mut all_files = self.qr_shared_paths.clone();
        let mut added = 0usize;
        for p in paths {
            if p.is_file() && !all_files.contains(&p) {
                all_files.push(p);
                added += 1;
            }
        }
        if added == 0 {
            self.set_notice("请选择或拖入单个或多个文件以供手机下载".into(), true, cx);
            return;
        }
        self.qr_shared_paths = all_files.clone();
        self.qr_starting = true;
        cx.notify();
        let rx = svc.start_web_drop(all_files, None);
        cx.spawn(async move |this, cx| {
            let res = rx.await;
            let _ = this.update(cx, |v, cx| {
                v.qr_starting = false;
                match res {
                    Ok(Ok(_)) => {
                        v.snapshot = svc.snapshot();
                        v.set_notice(format!("已添加 {added} 个文件到扫码下载页"), false, cx);
                    }
                    Ok(Err(e)) => v.set_notice(format!("更新分享失败：{e}"), true, cx),
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn effective_target_peers(&self, cx: &App) -> Vec<PeerDevice> {
        let online_peers: Vec<&PeerDevice> = self
            .snapshot
            .peers
            .iter()
            .filter(|p| p.online)
            .collect();
        if !self.selected_peer_ids.is_empty() {
            let picked: Vec<PeerDevice> = online_peers
                .iter()
                .filter(|p| self.selected_peer_ids.contains(&p.id))
                .map(|p| (*p).clone())
                .collect();
            if !picked.is_empty() {
                return picked;
            }
        }
        if let Some(def_id) = &self.preferences.read(cx).prefs.transfer.default_target_peer_id
            && let Some(p) = online_peers
                .iter()
                .find(|p| &p.id == def_id || p.fingerprint.eq_ignore_ascii_case(def_id))
        {
            return vec![(*p).clone()];
        }
        online_peers.first().map(|p| vec![(*p).clone()]).unwrap_or_default()
    }

    fn stage_paths_for_send(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        if self.tab == HubTab::QrDrop {
            self.add_qr_share_files(paths, cx);
            return;
        }
        let ask = self.preferences.read(cx).prefs.transfer.ask_target_on_send;
        let targets = self.effective_target_peers(cx);
        if !ask && !targets.is_empty() {
            self.dispatch_send(paths, targets, cx);
        } else {
            for p in paths {
                if !self.staged_paths.contains(&p) {
                    self.staged_paths.push(p);
                }
            }
            if targets.is_empty() {
                self.set_notice(
                    "已暂存文件；待发现设备、添加 IP 或切换「手机扫码」即可发送".into(),
                    false,
                    cx,
                );
            } else {
                self.set_notice(
                    "已开启「每次询问地址」：请确认下方目标目录后点击立即发送".into(),
                    false,
                    cx,
                );
            }
            cx.notify();
        }
    }

    fn dispatch_send(
        &mut self,
        paths: Vec<PathBuf>,
        targets: Vec<PeerDevice>,
        cx: &mut Context<Self>,
    ) {
        self.refresh_service_handle(cx);
        let Some(svc) = self.service.clone() else {
            self.set_notice("跨设备传输服务尚未启动".into(), true, cx);
            return;
        };
        if paths.is_empty() {
            self.set_notice("请先拖入或选择要发送的文件".into(), true, cx);
            return;
        }
        if targets.is_empty() {
            self.set_notice("暂未发现可接收的在线设备".into(), true, cx);
            return;
        }
        let pin = {
            let p = &self.preferences.read(cx).prefs.transfer;
            if p.require_pin && !p.pin.is_empty() {
                Some(p.pin.clone())
            } else {
                None
            }
        };
        let target_override = if targets.len() == 1 {
            self.chosen_target.clone()
        } else {
            None
        };
        let mut ok_names = Vec::new();
        let mut last_err = None;
        for peer in targets {
            match svc.send_files(
                peer.id.clone(),
                paths.clone(),
                target_override.clone(),
                pin.clone(),
            ) {
                Ok(_) => ok_names.push(peer.alias),
                Err(e) => last_err = Some(e),
            }
        }
        self.snapshot = svc.snapshot();
        if !ok_names.is_empty() {
            self.staged_paths.clear();
            self.set_notice(
                format!(
                    "已开始向 {} 复制发送 {} 项",
                    ok_names.join("、"),
                    paths.len()
                ),
                false,
                cx,
            );
        } else if let Some(err) = last_err {
            self.set_notice(format!("发送失败：{err}"), true, cx);
        }
    }

    fn pick_files_to_send(&mut self, directories: bool, cx: &mut Context<Self>) {
        let response = crate::file_dialog::prompt_for_paths(
            PathPromptOptions {
                files: !directories,
                directories,
                multiple: true,
                prompt: Some(
                    if directories {
                        l10n("选择要发送的文件夹", "選擇要傳送的資料夾", "Select Folders to Send", "送信するフォルダーを選択")
                    } else {
                        l10n("选择要发送的文件", "選擇要傳送的檔案", "Select Files to Send", "送信するファイルを選択")
                    }
                    .into(),
                ),
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            let picked = match response.await {
                Ok(Ok(Some(paths))) => paths,
                _ => Vec::new(),
            };
            if !picked.is_empty() {
                let _ = this.update(cx, |v, cx| {
                    v.stage_paths_for_send(picked, cx);
                });
            }
        })
        .detach();
    }

    fn probe_and_save_manual_ip(&mut self, cx: &mut Context<Self>) {
        self.refresh_service_handle(cx);
        let addr = self
            .manual_ip_input
            .read(cx)
            .buffer
            .text
            .trim()
            .to_owned();
        if addr.is_empty() {
            self.manual_error = Some("请输入 IP 或 IP:端口（例如 192.168.1.20:53317）".into());
            cx.notify();
            return;
        }
        // Persist in saved_manual_peers so future auto-scans probe it automatically!
        let _ = self.owner.update(cx, |browser, cx| {
            browser.preferences.update(cx, |st, cx| {
                st.change(
                    |p| {
                        if !p
                            .transfer
                            .saved_manual_peers
                            .iter()
                            .any(|x| x.eq_ignore_ascii_case(&addr))
                        {
                            p.transfer.saved_manual_peers.push(addr.clone());
                        }
                    },
                    cx,
                );
            });
            browser.sync_transfer_preferences(cx);
        });
        let Some(svc) = self.service.clone() else {
            self.manual_error = Some("已保存该 IP，开启传输服务后将自动探测".into());
            cx.notify();
            return;
        };
        self.manual_busy = true;
        self.manual_error = None;
        cx.notify();
        let rx = svc.probe_manual_peer(addr.clone());
        cx.spawn(async move |this, cx| {
            let res = rx.await;
            let _ = this.update(cx, |v, cx| {
                v.manual_busy = false;
                match res {
                    Ok(Ok(peer)) => {
                        v.manual_error = None;
                        v.snapshot = svc.snapshot();
                        v.manual_ip_input.update(cx, |inp, cx| {
                            inp.buffer.text.clear();
                            inp.buffer.selection = 0..0;
                            cx.notify();
                        });
                        v.set_notice(format!("已连接并记住设备：{}", peer.alias), false, cx);
                    }
                    Ok(Err(e)) => {
                        v.manual_error = Some(format!("已记住 {addr}（当前离线：{e}）"));
                    }
                    Err(_) => {
                        v.manual_error = Some("探测中断".into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_peer_in_main_drawer(&mut self, peer_id: String, cx: &mut Context<Self>) {
        let _ = self.owner.update(cx, |browser, cx| {
            browser.open_remote_peer(peer_id, cx);
        });
        self.activate_main_window(cx);
    }

    fn open_webdav_in_main_drawer(&mut self, sid: String, cx: &mut Context<Self>) {
        let _ = self.owner.update(cx, |browser, cx| {
            browser.open_remote_webdav(sid, cx);
        });
        self.activate_main_window(cx);
    }

    fn open_sftp_in_main_drawer(&mut self, sid: String, cx: &mut Context<Self>) {
        let _ = self.owner.update(cx, |browser, cx| {
            browser.open_remote_sftp(sid, cx);
        });
        self.activate_main_window(cx);
    }

    fn open_settings_in_main(&mut self, cx: &mut Context<Self>) {
        let _ = self.owner.update(cx, |browser, cx| {
            browser.open_settings_category(
                crate::settings_tab::category::Category::Devices.index(),
                cx,
            );
        });
        self.activate_main_window(cx);
    }

    fn activate_main_window(&self, cx: &mut App) {
        if let Some(browser) = self.owner.upgrade() {
            let target_id = browser.entity_id();
            for win in cx.windows() {
                if let Some(root) = win.downcast::<Browser>()
                    && root.entity(cx).ok().is_some_and(|e| e.entity_id() == target_id)
                {
                    let _ = root.update(cx, |_, window, _| window.activate_window());
                    break;
                }
            }
        }
    }

    fn set_server_kind(&mut self, kind: ServerModalKind, cx: &mut Context<Self>) {
        self.server_kind = kind;
        self.srv_error = None;
        self.srv_host.update(cx, |inp, cx| {
            inp.set_placeholder(if kind == ServerModalKind::WebDav {
                "https://nas.example.com/dav"
            } else {
                "192.168.1.10 或 my-server.com"
            });
            cx.notify();
        });
        self.srv_secret.update(cx, |inp, cx| {
            inp.set_placeholder(if kind == ServerModalKind::WebDav {
                "密码（Windows DPAPI 加密）"
            } else {
                "SSH 私钥路径（可选，留空使用 ssh-agent）"
            });
            cx.notify();
        });
        cx.notify();
    }

    fn save_inline_server(&mut self, cx: &mut Context<Self>) {
        let label = self.srv_label.read(cx).buffer.text.trim().to_owned();
        let host = self.srv_host.read(cx).buffer.text.trim().to_owned();
        let port_str = self.srv_port.read(cx).buffer.text.trim().to_owned();
        let user = self.srv_user.read(cx).buffer.text.trim().to_owned();
        let secret = self.srv_secret.read(cx).buffer.text.trim().to_owned();
        let rdir = self.srv_dir.read(cx).buffer.text.trim().to_owned();

        if label.is_empty() || host.is_empty() {
            self.srv_error = Some("请填写名称与服务器地址".into());
            cx.notify();
            return;
        }
        let id = format!("srv-{}", fm_transfer::now_ms());
        match self.server_kind {
            ServerModalKind::WebDav => {
                if !host.starts_with("https://") && !(self.srv_allow_http && host.starts_with("http://")) {
                    self.srv_error = Some("请使用 https://，或勾选「允许局域网明文 HTTP」".into());
                    cx.notify();
                    return;
                }
                let encrypted_password = if secret.is_empty() {
                    String::new()
                } else {
                    match fm_transfer::protect_secret(&secret) {
                        Ok(enc) => enc,
                        Err(e) => {
                            self.srv_error = Some(e);
                            cx.notify();
                            return;
                        }
                    }
                };
                let entry = WebDavServerSetting {
                    id: id.clone(),
                    label: label.clone(),
                    url: host,
                    username: user,
                    encrypted_password,
                    allow_insecure_http: self.srv_allow_http,
                    allow_self_signed_tls: self.srv_allow_self_tls,
                };
                let _ = self.owner.update(cx, |browser, cx| {
                    browser.preferences.update(cx, |st, cx| {
                        st.change(|p| p.transfer.webdav_servers.push(entry), cx);
                    });
                    browser.sync_transfer_preferences(cx);
                    browser.open_remote_webdav(id, cx);
                });
                self.add_server_open = false;
                self.srv_error = None;
                self.set_notice(format!("已保存并连接 WebDAV：{label}"), false, cx);
                self.activate_main_window(cx);
            }
            ServerModalKind::Sftp => {
                let port: u16 = port_str.parse().unwrap_or(22);
                let entry = SftpServerSetting {
                    id: id.clone(),
                    label: label.clone(),
                    host,
                    port,
                    username: user,
                    identity_file: (!secret.is_empty()).then(|| PathBuf::from(secret)),
                    default_remote_dir: if rdir.is_empty() { "/".into() } else { rdir },
                };
                let _ = self.owner.update(cx, |browser, cx| {
                    browser.preferences.update(cx, |st, cx| {
                        st.change(|p| p.transfer.sftp_servers.push(entry), cx);
                    });
                    browser.sync_transfer_preferences(cx);
                    browser.open_remote_sftp(id, cx);
                });
                self.add_server_open = false;
                self.srv_error = None;
                self.set_notice(format!("已保存并连接 SFTP：{label}"), false, cx);
                self.activate_main_window(cx);
            }
        }
    }
}

impl Render for TransferHubView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme.read(cx).clone();
        let radii = ui_style::CornerRadii::new(&t);
        let frame_radius = ui_style::sync_popup_corners(window, cx, radii.surface);
        let divider = ui_style::blend(t.border, t.panel, 0.56);
        let header_bg = ui_style::blend(t.sidebar, t.panel, 0.45);
        let tp = self.preferences.read(cx).prefs.transfer.clone();
        let scanning = self.is_scanning_visual();

        // ── Custom Draggable Titlebar with Animated Refresh & Pin ("置顶") ───────
        let status_subtitle = if !tp.enabled {
            "未启用传输服务".to_owned()
        } else if scanning {
            "正在扫描局域网与固定 IP…".to_owned()
        } else if self.snapshot.running
            && self.snapshot.localsend_port > 0
            && !self.snapshot.local_ip.is_empty()
        {
            format!("{}:{}", self.snapshot.local_ip, self.snapshot.localsend_port)
        } else {
            "正在准备局域网端口…".to_owned()
        };

        let refresh_icon = {
            let icon = ui_style::glyph(
                Glyph::Refresh,
                13.,
                if scanning { t.accent } else { t.muted },
            );
            if scanning {
                icon.with_animation(
                    ("hub-refresh-pulse", self.scan_epoch),
                    Animation::new(Duration::from_millis(650))
                        .repeat()
                        .with_easing(gpui::pulsating_between(0.35, 1.0)),
                    |el, delta| el.opacity(delta),
                )
                .into_any_element()
            } else {
                icon.into_any_element()
            }
        };

        let pin_active = self.pinned;
        let header = div()
            .w_full()
            .h(px(48.))
            .flex_none()
            .px(px(14.))
            .rounded_t(px(frame_radius))
            .bg(rgb(header_bg))
            .border_b_1()
            .border_color(rgb(divider))
            .flex()
            .items_center()
            .gap(px(8.))
            .window_control_area(WindowControlArea::Drag)
            .child(
                div()
                    .size(px(28.))
                    .flex_none()
                    .rounded(px(8.))
                    .bg(rgba((t.accent << 8) | 0x20))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(ui_style::glyph(Glyph::Share, 14., t.accent)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(t.text))
                            .child(l10n("极速快传", "極速快傳", "Quick Transfer", "クイック転送")),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(if scanning { t.accent } else { t.muted }))
                            .truncate()
                            .child(status_subtitle),
                    ),
            )
            // Refresh button with live scanning animation
            .child(
                div()
                    .id("hub-btn-refresh")
                    .h(px(28.))
                    .px(px(8.))
                    .rounded(px(radii.control))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .when(scanning, |d| d.bg(rgba((t.accent << 8) | 0x1a)))
                    .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.trigger_scan_with_anim(cx);
                        cx.stop_propagation();
                    }))
                    .child(refresh_icon)
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(rgb(if scanning { t.accent } else { t.muted }))
                            .child(if scanning {
                                l10n("扫描中", "掃描中", "Scanning", "検索中")
                            } else {
                                l10n("刷新", "重新整理", "Scan", "更新")
                            }),
                    ),
            )
            // Pin / Always-on-Top button ("置顶")
            .child(
                div()
                    .id("hub-btn-pin")
                    .h(px(28.))
                    .px(px(8.))
                    .rounded(px(radii.control))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .when(pin_active, |d| {
                        d.bg(rgb(t.accent)).text_color(rgb(t.on_accent))
                    })
                    .when(!pin_active, |d| {
                        d.border_1()
                            .border_color(rgb(divider))
                            .bg(ui_style::surface(&t, t.raised))
                            .text_color(rgb(t.text))
                            .hover(|s| s.bg(ui_style::surface(&t, t.hover)))
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|v, _, window, cx| {
                        v.toggle_pinned(window, cx);
                        cx.stop_propagation();
                    }))
                    .child(ui_style::glyph(
                        Glyph::Pin,
                        11.5,
                        if pin_active { t.on_accent } else { t.muted },
                    ))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(if pin_active {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .child(if pin_active {
                                l10n("已置顶", "已置頂", "Pinned", "固定中")
                            } else {
                                l10n("置顶", "置頂", "Pin", "最前面")
                            }),
                    ),
            )
            // Settings button
            .child(
                div()
                    .id("hub-btn-settings")
                    .size(px(28.))
                    .rounded(px(radii.control))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(|d| d.bg(ui_style::surface(&t, t.hover)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.open_settings_in_main(cx);
                        cx.stop_propagation();
                    }))
                    .child(ui_style::glyph(Glyph::Settings, 13., t.muted)),
            )
            // Close button
            .child(
                div()
                    .id("hub-btn-close")
                    .size(px(28.))
                    .rounded(px(radii.control))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(|d| d.bg(rgba(0xe8112328)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, window, _| window.remove_window())
                    .child(ui_style::glyph(Glyph::Close, 12., t.muted)),
            );

        // Smooth scanning progress shimmer strip right below titlebar
        let scan_bar = scanning.then(|| {
            div()
                .w_full()
                .h(px(2.))
                .flex_none()
                .bg(rgba((t.accent << 8) | 0x22))
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .w(relative(0.42))
                        .rounded(px(2.))
                        .bg(rgb(t.accent))
                        .with_animation(
                            ("hub-scan-bar", self.scan_epoch),
                            Animation::new(Duration::from_millis(1000)).repeat(),
                            |el, delta| el.ml(relative(delta * 0.65)),
                        ),
                )
        });

        // ── Integrated 3-Tab Segmented Bar ───────────────────────────────────────
        let tab_btn = |id: &'static str, kind: HubTab, icon: Glyph, label: &'static str, cx: &mut Context<Self>| {
            let active = self.tab == kind;
            div()
                .id(id)
                .flex_1()
                .h(px(30.))
                .rounded(px(radii.control - 1.5))
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(5.))
                .when(active, |d| {
                    d.bg(rgb(t.raised))
                        .border_1()
                        .border_color(rgb(divider))
                        .shadow(vec![ui_style::elevation::control(&t)])
                })
                .when(!active, |d| d.hover(|s| s.bg(ui_style::surface(&t, t.hover))))
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.set_tab(kind, cx);
                    cx.stop_propagation();
                }))
                .child(ui_style::glyph(icon, 12.5, if active { t.accent } else { t.muted }))
                .child(
                    div()
                        .text_size(px(12.))
                        .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                        .text_color(rgb(if active { t.text } else { t.muted }))
                        .child(label),
                )
        };

        let tab_bar = div()
            .w_full()
            .flex_none()
            .px(px(14.))
            .pt(px(10.))
            .pb(px(6.))
            .child(
                div()
                    .w_full()
                    .p(px(3.))
                    .rounded(px(radii.control))
                    .bg(rgb(t.panel))
                    .border_1()
                    .border_color(rgb(divider))
                    .flex()
                    .items_center()
                    .gap(px(3.))
                    .child(tab_btn(
                        "hub-tab-send",
                        HubTab::Send,
                        Glyph::Devices,
                        l10n("局域网快传", "區域網路快傳", "LAN Send", "LAN 送信"),
                        cx,
                    ))
                    .child(tab_btn(
                        "hub-tab-qr",
                        HubTab::QrDrop,
                        Glyph::QrCode,
                        l10n("手机扫码", "手機掃碼", "QR Drop", "スマホ QR"),
                        cx,
                    ))
                    .child(tab_btn(
                        "hub-tab-srv",
                        HubTab::Servers,
                        Glyph::Globe,
                        l10n("WebDAV / SFTP", "WebDAV / SFTP", "WebDAV / SFTP", "WebDAV / SFTP"),
                        cx,
                    )),
            );

        // Optional inline status notice banner
        let notice_banner = self.notice.as_ref().map(|(msg, is_err, _)| {
            let tint = if *is_err { 0xef4444 } else { t.accent };
            div()
                .mx(px(14.))
                .mb(px(4.))
                .px(px(10.))
                .py(px(6.))
                .rounded(px(radii.control))
                .bg(rgba((tint << 8) | 0x16))
                .border_1()
                .border_color(rgba((tint << 8) | 0x45))
                .text_size(px(11.5))
                .text_color(rgb(if *is_err { 0xef4444 } else { t.text }))
                .child(msg.clone())
        });

        let body = match self.tab {
            HubTab::Send => self.render_send_tab(&t, radii, divider, &tp, cx),
            HubTab::QrDrop => self.render_qr_tab(&t, radii, divider, &tp, cx),
            HubTab::Servers => self.render_servers_tab(&t, radii, divider, &tp, cx),
        };

        div()
            .id("transfer-hub-root")
            .relative()
            .size_full()
            .rounded(px(frame_radius))
            .border_1()
            .border_color(rgb(divider))
            .overflow_hidden()
            .bg(rgb(t.canvas))
            .text_color(rgb(t.text))
            .font(ui_style::font(&t))
            .text_size(px(t.font_size))
            .flex()
            .flex_col()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|_, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape" {
                    window.remove_window();
                    cx.stop_propagation();
                }
            }))
            .child(header)
            .children(scan_bar)
            .child(tab_bar)
            .children(notice_banner)
            .child(body)
    }
}

impl TransferHubView {
    fn render_send_tab(
        &self,
        t: &ThemeSnapshot,
        radii: ui_style::CornerRadii,
        divider: u32,
        tp: &fm_settings::transfer::TransferPreferences,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !tp.enabled {
            return div()
                .flex_1()
                .p(px(24.))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(12.))
                .child(
                    div()
                        .size(px(48.))
                        .rounded(px(14.))
                        .bg(rgba((t.accent << 8) | 0x18))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(ui_style::glyph(Glyph::Share, 22., t.accent)),
                )
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(t.text))
                        .child("跨设备局域网传输未开启"),
                )
                .child(
                    div()
                        .text_center()
                        .text_size(px(12.))
                        .text_color(rgb(t.muted))
                        .child("开启后即可自动发现同一局域网中的 FilesMate 与 LocalSend 设备，支持拖入即传与右侧远端实时浏览。"),
                )
                .child(
                    div()
                        .id("hub-enable-now")
                        .px(px(16.))
                        .py(px(8.))
                        .rounded(px(radii.control))
                        .bg(rgb(t.accent))
                        .cursor_pointer()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(t.on_accent))
                        .on_click(cx.listener(|v, _, _, cx| {
                            v.enable_transfer_from_hub(cx);
                            cx.stop_propagation();
                        }))
                        .child("立即启用跨设备传输"),
                )
                .into_any_element();
        }

        let effective_targets = self.effective_target_peers(cx);
        let default_peer_id = tp.default_target_peer_id.clone();

        // Build online/discovered peer cards
        let mut peer_cards: Vec<AnyElement> = Vec::new();
        for (idx, peer) in self.snapshot.peers.iter().enumerate() {
            let is_checked = self.selected_peer_ids.contains(&peer.id);
            let is_default = default_peer_id.as_deref() == Some(peer.id.as_str())
                || (default_peer_id.is_none()
                    && self.selected_peer_ids.is_empty()
                    && effective_targets.first().is_some_and(|e| e.id == peer.id));
            let is_fm = peer.protocol == ProtocolKind::FilesMateLan;
            let badge_color = if !peer.online {
                t.muted
            } else if is_fm {
                0x10b981
            } else {
                0xf59e0b
            };
            let pid_toggle = peer.id.clone();
            let pid_def = peer.id.clone();
            let pid_browse = peer.id.clone();

            peer_cards.push(
                div()
                    .id(("hub-peer-card", idx))
                    .w_full()
                    .px(px(10.))
                    .py(px(9.))
                    .rounded(px(radii.control))
                    .border_1()
                    .border_color(rgb(if is_checked {
                        t.accent
                    } else {
                        divider
                    }))
                    .bg(if is_checked {
                        rgba((t.accent << 8) | 0x14)
                    } else {
                        rgb(t.panel)
                    })
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .cursor_pointer()
                    .hover(|d| d.border_color(rgb(t.accent)))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        if let Some(pos) = v.selected_peer_ids.iter().position(|x| x == &pid_toggle) {
                            v.selected_peer_ids.remove(pos);
                        } else {
                            v.selected_peer_ids.push(pid_toggle.clone());
                        }
                        v.chosen_target = None;
                        cx.notify();
                        cx.stop_propagation();
                    }))
                    // Selection check circle
                    .child(
                        div()
                            .size(px(18.))
                            .flex_none()
                            .rounded(px(99.))
                            .border_1()
                            .border_color(rgb(if is_checked { t.accent } else { divider }))
                            .bg(if is_checked {
                                Hsla::from(rgb(t.accent))
                            } else {
                                Hsla::from(rgb(t.canvas))
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(is_checked, |d| d.child(ui_style::glyph(Glyph::Check, 10., t.on_accent))),
                    )
                    // Device icon + online status dot
                    .child(
                        div()
                            .relative()
                            .size(px(30.))
                            .flex_none()
                            .rounded(px(8.))
                            .bg(rgba((badge_color << 8) | 0x1e))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(ui_style::glyph(
                                device_glyph(peer.device_kind, peer.protocol),
                                15.,
                                badge_color,
                            ))
                            .child(
                                div()
                                    .absolute()
                                    .right(px(-1.))
                                    .bottom(px(-1.))
                                    .size(px(7.))
                                    .rounded(px(99.))
                                    .bg(rgb(badge_color)),
                            ),
                    )
                    // Alias & IP
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.))
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(12.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(t.text))
                                            .child(peer.alias.clone()),
                                    )
                                    .when(is_default, |d| {
                                        d.child(
                                            div()
                                                .px(px(5.))
                                                .py(px(1.))
                                                .rounded(px(4.))
                                                .bg(rgba((t.accent << 8) | 0x1e))
                                                .text_size(px(10.))
                                                .text_color(rgb(t.accent))
                                                .child("默认"),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.))
                                    .text_color(rgb(t.muted))
                                    .child(format!(
                                        "{} · {}:{}",
                                        if is_fm { "FilesMate" } else { "LocalSend" },
                                        peer.ip,
                                        peer.localsend_port
                                    )),
                            ),
                    )
                    // Set Default button
                    .when(!is_default && peer.online, |d| {
                        d.child(
                            div()
                                .id(("hub-peer-def", idx))
                                .px(px(6.))
                                .py(px(3.))
                                .rounded(px(radii.control - 2.))
                                .cursor_pointer()
                                .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                                .text_size(px(10.5))
                                .text_color(rgb(t.muted))
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    let _ = v.owner.update(cx, |b, cx| {
                                        b.preferences.update(cx, |st, cx| {
                                            st.change(
                                                |p| p.transfer.default_target_peer_id = Some(pid_def.clone()),
                                                cx,
                                            );
                                        });
                                    });
                                    v.set_notice("已设为默认发送设备".into(), false, cx);
                                    cx.stop_propagation();
                                }))
                                .child("设为默认"),
                        )
                    })
                    // Direct Remote Drawer button for FilesMate peers
                    .when(is_fm && peer.online, |d| {
                        d.child(
                            div()
                                .id(("hub-peer-browse", idx))
                                .px(px(8.))
                                .py(px(4.))
                                .rounded(px(radii.control - 1.))
                                .border_1()
                                .border_color(rgb(divider))
                                .bg(rgb(t.raised))
                                .cursor_pointer()
                                .hover(|s| s.border_color(rgb(t.accent)))
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .text_size(px(11.))
                                .text_color(rgb(t.accent))
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    v.open_peer_in_main_drawer(pid_browse.clone(), cx);
                                    cx.stop_propagation();
                                }))
                                .child(ui_style::glyph(Glyph::OpenPane, 11., t.accent))
                                .child("远端浏览"),
                        )
                    })
                    .into_any_element(),
            );
        }

        // Also show persisted manual IPs that are currently offline so user sees them clearly
        for (idx, addr) in tp.saved_manual_peers.iter().enumerate() {
            let ip_part = addr.split(':').next().unwrap_or(addr.as_str());
            let already_shown = self
                .snapshot
                .peers
                .iter()
                .any(|p| p.ip.eq_ignore_ascii_case(ip_part));
            if already_shown {
                continue;
            }
            let addr_rm = addr.clone();
            peer_cards.push(
                div()
                    .id(("hub-saved-ip", idx))
                    .w_full()
                    .px(px(10.))
                    .py(px(7.))
                    .rounded(px(radii.control))
                    .border_1()
                    .border_color(rgb(divider))
                    .bg(rgb(t.panel))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(ui_style::glyph(Glyph::Devices, 13., t.muted))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.5))
                            .text_color(rgb(t.muted))
                            .child(format!("{addr} · 等待上线（自动扫描）")),
                    )
                    .child(
                        div()
                            .id(("hub-saved-ip-del", idx))
                            .size(px(22.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                            .on_click(cx.listener(move |v, _, _, cx| {
                                let _ = v.owner.update(cx, |b, cx| {
                                    b.preferences.update(cx, |st, cx| {
                                        st.change(
                                            |p| p.transfer.saved_manual_peers.retain(|a| a != &addr_rm),
                                            cx,
                                        );
                                    });
                                    b.sync_transfer_preferences(cx);
                                });
                                cx.stop_propagation();
                            }))
                            .child(ui_style::glyph(Glyph::Close, 10., t.muted)),
                    )
                    .into_any_element(),
            );
        }

        // Target summary & optional pre-selection folder chips
        let target_summary = if effective_targets.is_empty() {
            "暂无在线设备（可先拖入文件暂存）".to_owned()
        } else if effective_targets.len() == 1 {
            let folder = self
                .chosen_target
                .as_ref()
                .map(|(_, _, l)| l.as_str())
                .unwrap_or("默认接收目录");
            format!("目标：{} → {}", effective_targets[0].alias, folder)
        } else {
            format!(
                "群发目标：{} 台设备 → 各自默认接收目录",
                effective_targets.len()
            )
        };

        let quick_folder_chips: Option<AnyElement> = (effective_targets.len() == 1
            && !effective_targets[0].quick_targets.is_empty())
        .then(|| {
            let peer = &effective_targets[0];
            let is_default_dir = self.chosen_target.is_none();
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(5.))
                .child(
                    div()
                        .id("hub-target-default-dir")
                        .px(px(8.))
                        .py(px(3.))
                        .rounded(px(radii.control - 2.))
                        .border_1()
                        .border_color(rgb(if is_default_dir { t.accent } else { divider }))
                        .bg(if is_default_dir {
                            rgba((t.accent << 8) | 0x1a)
                        } else {
                            rgb(t.panel)
                        })
                        .cursor_pointer()
                        .text_size(px(11.))
                        .text_color(rgb(if is_default_dir { t.accent } else { t.muted }))
                        .on_click(cx.listener(|v, _, _, cx| {
                            v.chosen_target = None;
                            cx.notify();
                            cx.stop_propagation();
                        }))
                        .child("默认接收目录"),
                )
                .children(
                    peer.quick_targets
                        .iter()
                        .filter(|root| root.kind != fm_transfer::RemoteRootKind::Inbox)
                        .enumerate()
                        .map(|(i, root)| {
                    let selected = self
                        .chosen_target
                        .as_ref()
                        .is_some_and(|(rid, _, _)| rid == &root.id);
                    let rid = root.id.clone();
                    let label = root.label.clone();
                    div()
                        .id(("hub-target-folder", i))
                        .px(px(8.))
                        .py(px(3.))
                        .rounded(px(radii.control - 2.))
                        .border_1()
                        .border_color(rgb(if selected { t.accent } else { divider }))
                        .bg(if selected {
                            rgba((t.accent << 8) | 0x1a)
                        } else {
                            rgb(t.panel)
                        })
                        .cursor_pointer()
                        .text_size(px(11.))
                        .text_color(rgb(if selected { t.accent } else { t.text }))
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.chosen_target = Some((rid.clone(), String::new(), label.clone()));
                            cx.notify();
                            cx.stop_propagation();
                        }))
                        .child(root.label.clone())
                }))
                .into_any_element()
        });

        let ask_mode = tp.ask_target_on_send;
        let accent_for_drag = t.accent;
        let targets_for_send = effective_targets.clone();
        let staged_count = self.staged_paths.len();

        // Drag-and-Drop Zone (accepts BOTH ExternalPaths & FileDrag!)
        let drop_zone = div()
            .id("hub-drop-zone")
            .w_full()
            .p(px(14.))
            .rounded(px(radii.surface))
            .border_1()
            .border_color(rgb(divider))
            .bg(rgb(t.panel))
            .drag_over::<ExternalPaths>(move |style, _, _, _| {
                style
                    .border_color(rgb(accent_for_drag))
                    .bg(rgba((accent_for_drag << 8) | 0x18))
            })
            .drag_over::<FileDrag>(move |style, _, _, _| {
                style
                    .border_color(rgb(accent_for_drag))
                    .bg(rgba((accent_for_drag << 8) | 0x18))
            })
            .on_drop(cx.listener(|v, paths: &ExternalPaths, _, cx| {
                v.stage_paths_for_send(paths.paths().to_vec(), cx);
                cx.stop_propagation();
            }))
            .on_drop(cx.listener(|v, _drag: &FileDrag, _, cx| {
                let paths = v
                    .owner
                    .update(cx, |b, _| b.selected_local_paths_for_transfer())
                    .unwrap_or_default();
                v.stage_paths_for_send(paths, cx);
                cx.stop_propagation();
            }))
            .flex()
            .flex_col()
            .gap(px(9.))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(t.text))
                            .child(target_summary),
                    )
                    .child(
                        div()
                            .id("hub-toggle-ask-dir")
                            .px(px(7.))
                            .py(px(2.5))
                            .rounded(px(radii.control - 2.))
                            .border_1()
                            .border_color(rgb(if ask_mode { t.accent } else { divider }))
                            .bg(if ask_mode {
                                rgba((t.accent << 8) | 0x1c)
                            } else {
                                rgb(t.canvas)
                            })
                            .cursor_pointer()
                            .text_size(px(10.5))
                            .text_color(rgb(if ask_mode { t.accent } else { t.muted }))
                            .on_click(cx.listener(|v, _, _, cx| {
                                let _ = v.owner.update(cx, |b, cx| {
                                    b.preferences.update(cx, |st, cx| {
                                        st.change(
                                            |p| p.transfer.ask_target_on_send = !p.transfer.ask_target_on_send,
                                            cx,
                                        );
                                    });
                                });
                                cx.notify();
                                cx.stop_propagation();
                            }))
                            .child(if ask_mode { "每次询问地址：开" } else { "直发默认地址" }),
                    ),
            )
            .children(quick_folder_chips)
            .child(
                div()
                    .w_full()
                    .py(px(14.))
                    .px(px(10.))
                    .rounded(px(radii.control))
                    .border_1()
                    .border_color(rgb(ui_style::blend(t.accent, divider, 0.35)))
                    .bg(rgb(t.canvas))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.))
                    .child(ui_style::glyph(Glyph::Upload, 20., t.accent))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(t.text))
                            .child(if staged_count > 0 {
                                format!("已暂存 {staged_count} 个项目，可继续拖入或立即发送")
                            } else if ask_mode {
                                "把文件或文件夹拖到此处（发送前先选目录）".into()
                            } else {
                                "把文件或文件夹直接拖到此处即可发送".into()
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .id("hub-pick-files")
                                    .px(px(10.))
                                    .py(px(5.))
                                    .rounded(px(radii.control))
                                    .border_1()
                                    .border_color(rgb(divider))
                                    .bg(rgb(t.raised))
                                    .cursor_pointer()
                                    .hover(|d| d.bg(ui_style::surface(t, t.hover)))
                                    .text_size(px(11.5))
                                    .text_color(rgb(t.text))
                                    .on_click(cx.listener(|v, _, _, cx| {
                                        v.pick_files_to_send(false, cx);
                                        cx.stop_propagation();
                                    }))
                                    .child("选择文件…"),
                            )
                            .child(
                                div()
                                    .id("hub-pick-folders")
                                    .px(px(10.))
                                    .py(px(5.))
                                    .rounded(px(radii.control))
                                    .border_1()
                                    .border_color(rgb(divider))
                                    .bg(rgb(t.raised))
                                    .cursor_pointer()
                                    .hover(|d| d.bg(ui_style::surface(t, t.hover)))
                                    .text_size(px(11.5))
                                    .text_color(rgb(t.text))
                                    .on_click(cx.listener(|v, _, _, cx| {
                                        v.pick_files_to_send(true, cx);
                                        cx.stop_propagation();
                                    }))
                                    .child("选择文件夹…"),
                            )
                            .when(staged_count > 0, |d| {
                                let staged_send = self.staged_paths.clone();
                                d.child(
                                    div()
                                        .id("hub-send-staged-now")
                                        .px(px(12.))
                                        .py(px(5.))
                                        .rounded(px(radii.control))
                                        .bg(rgb(t.accent))
                                        .cursor_pointer()
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(t.on_accent))
                                        .on_click(cx.listener(move |v, _, _, cx| {
                                            v.dispatch_send(
                                                staged_send.clone(),
                                                targets_for_send.clone(),
                                                cx,
                                            );
                                            cx.stop_propagation();
                                        }))
                                        .child("立即发送"),
                                )
                                .child(
                                    div()
                                        .id("hub-clear-staged")
                                        .px(px(8.))
                                        .py(px(5.))
                                        .rounded(px(radii.control))
                                        .cursor_pointer()
                                        .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                                        .text_size(px(11.5))
                                        .text_color(rgb(t.muted))
                                        .on_click(cx.listener(|v, _, _, cx| {
                                            v.staged_paths.clear();
                                            cx.notify();
                                            cx.stop_propagation();
                                        }))
                                        .child("清空"),
                                )
                            }),
                    ),
            );

        // Compact inline Add IP bar
        let add_ip_bar = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(5.))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().min_w_0().h(px(30.)).child(self.manual_ip_input.clone()))
                    .child(
                        div()
                            .id("hub-add-ip-btn")
                            .h(px(30.))
                            .px(px(12.))
                            .rounded(px(radii.control))
                            .bg(rgb(t.accent))
                            .flex()
                            .items_center()
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(t.on_accent))
                            .when(!self.manual_busy, |d| {
                                d.cursor_pointer()
                                    .hover(|s| s.opacity(0.9))
                                    .on_click(cx.listener(|v, _, _, cx| {
                                        v.probe_and_save_manual_ip(cx);
                                        cx.stop_propagation();
                                    }))
                            })
                            .child(if self.manual_busy { "探测中…" } else { "添加 IP" }),
                    ),
            )
            .when_some(self.manual_error.clone(), |d, err| {
                d.child(div().text_size(px(11.)).text_color(rgb(0xef4444)).child(err))
            });

        // Integrated active / recent transfer queue cards
        let task_cards: Vec<AnyElement> = self
            .snapshot
            .tasks
            .iter()
            .take(5)
            .enumerate()
            .map(|(idx, task)| {
                let tid = task.id.clone();
                let open_dir = task.destination_dir.clone();
                let pct = (task.progress_ratio() * 100.0).round() as u32;
                let color = match task.status {
                    TransferStatus::Running => t.accent,
                    TransferStatus::Completed => 0x10b981,
                    TransferStatus::Failed => 0xef4444,
                    TransferStatus::Cancelled => t.muted,
                    _ => 0xf59e0b,
                };
                let subtitle = match task.status {
                    TransferStatus::Running => format!(
                        "{} · {pct}% ({}/{})",
                        format_speed(task.speed_bps),
                        task.completed_files,
                        task.total_files
                    ),
                    TransferStatus::Completed => format!(
                        "已完成 · {} 项 · {}",
                        task.total_files,
                        format_bytes(task.transferred_bytes)
                    ),
                    TransferStatus::Failed => {
                        task.error.clone().unwrap_or_else(|| "传输失败".into())
                    }
                    TransferStatus::Cancelled => "已取消".into(),
                    _ => "等待对方确认…".into(),
                };
                div()
                    .id(("hub-task-card", idx))
                    .w_full()
                    .p(px(9.))
                    .rounded(px(radii.control))
                    .border_1()
                    .border_color(rgb(divider))
                    .bg(rgb(t.panel))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(ui_style::glyph(
                                if task.direction == TransferDirection::Send {
                                    Glyph::Upload
                                } else {
                                    Glyph::Download
                                },
                                12.,
                                color,
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(t.text))
                                    .child(format!(
                                        "{} · {}",
                                        task.peer_alias,
                                        if task.current_file.is_empty() {
                                            task.target_label.as_str()
                                        } else {
                                            task.current_file.as_str()
                                        }
                                    )),
                            )
                            .when(task.status == TransferStatus::Running, |d| {
                                d.child(
                                    div()
                                        .id(("hub-task-cancel", idx))
                                        .px(px(6.))
                                        .py(px(2.))
                                        .rounded(px(5.))
                                        .cursor_pointer()
                                        .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                                        .text_size(px(10.5))
                                        .text_color(rgb(0xef4444))
                                        .on_click(cx.listener(move |v, _, _, cx| {
                                            if let Some(svc) = &v.service {
                                                svc.cancel_task(&tid);
                                            }
                                            cx.stop_propagation();
                                        }))
                                        .child("取消"),
                                )
                            })
                            .when_some(
                                open_dir.filter(|_| task.status == TransferStatus::Completed),
                                |d, dir| {
                                    d.child(
                                        div()
                                            .id(("hub-task-open", idx))
                                            .px(px(6.))
                                            .py(px(2.))
                                            .rounded(px(5.))
                                            .cursor_pointer()
                                            .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                                            .text_size(px(10.5))
                                            .text_color(rgb(t.accent))
                                            .on_click(cx.listener(move |v, _, _, cx| {
                                                let _ = v.owner.update(cx, |b, cx| {
                                                    b.open_transfer_directory_tab(dir.clone(), cx);
                                                });
                                                v.activate_main_window(cx);
                                                cx.stop_propagation();
                                            }))
                                            .child("打开目录"),
                                    )
                                },
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(4.))
                            .rounded(px(99.))
                            .bg(rgb(t.canvas))
                            .overflow_hidden()
                            .child(div().h_full().w(relative(task.progress_ratio())).bg(rgb(color))),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(rgb(if task.status == TransferStatus::Failed {
                                0xef4444
                            } else {
                                t.muted
                            }))
                            .truncate()
                            .child(subtitle),
                    )
                    .into_any_element()
            })
            .collect();

        div()
            .id("hub-send-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(14.))
            .py(px(8.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(drop_zone)
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(7.))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(t.muted))
                                    .child(format!(
                                        "局域网与固定 IP 设备（勾选可群发，不选发默认设备）· {} 台",
                                        peer_cards.len()
                                    )),
                            ),
                    )
                    .when(peer_cards.is_empty(), |d| {
                        d.child(
                            div()
                                .w_full()
                                .px(px(12.))
                                .py(px(14.))
                                .rounded(px(radii.control))
                                .border_1()
                                .border_color(rgb(divider))
                                .bg(rgb(t.panel))
                                .text_center()
                                .text_size(px(11.5))
                                .text_color(rgb(t.muted))
                                .child("暂未发现局域网内其他 FilesMate 或 LocalSend 设备；可在下方输入对方 IP 添加，或切换「手机扫码」免装 App 传文件。"),
                        )
                    })
                    .children(peer_cards),
            )
            .child(add_ip_bar)
            .when(!task_cards.is_empty(), |d| {
                d.child(
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(t.muted))
                                        .child("最近传输进度"),
                                )
                                .child(
                                    div()
                                        .id("hub-clear-finished")
                                        .px(px(6.))
                                        .py(px(2.))
                                        .rounded(px(5.))
                                        .cursor_pointer()
                                        .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                                        .text_size(px(11.))
                                        .text_color(rgb(t.muted))
                                        .on_click(cx.listener(|v, _, _, cx| {
                                            if let Some(svc) = &v.service {
                                                svc.clear_finished_tasks();
                                                v.snapshot = svc.snapshot();
                                            }
                                            cx.notify();
                                            cx.stop_propagation();
                                        }))
                                        .child("清空已完成"),
                                ),
                        )
                        .children(task_cards),
                )
            })
            .into_any_element()
    }

    fn render_qr_tab(
        &self,
        t: &ThemeSnapshot,
        radii: ui_style::CornerRadii,
        divider: u32,
        tp: &fm_settings::transfer::TransferPreferences,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !tp.enabled {
            return div()
                .flex_1()
                .p(px(24.))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(12.))
                .child(ui_style::glyph(Glyph::QrCode, 28., t.accent))
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("手机免装 App 扫码互传"),
                )
                .child(
                    div()
                        .text_center()
                        .text_size(px(12.))
                        .text_color(rgb(t.muted))
                        .child("开启传输服务后即可生成局域网临时网页二维码，用手机扫码即可直接从电脑下载或向电脑传图/传文件。"),
                )
                .child(
                    div()
                        .id("hub-qr-enable")
                        .px(px(16.))
                        .py(px(8.))
                        .rounded(px(radii.control))
                        .bg(rgb(t.accent))
                        .cursor_pointer()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(t.on_accent))
                        .on_click(cx.listener(|v, _, _, cx| {
                            v.enable_transfer_from_hub(cx);
                            cx.stop_propagation();
                        }))
                        .child("开启并生成二维码"),
                )
                .into_any_element();
        }

        let wd = self.snapshot.web_drop.clone();
        let qr_widget = wd.as_ref().and_then(|s| encode_qr(&s.url)).map(|matrix| {
            let cell = (184.0 / matrix.size as f32).floor().max(3.0);
            let total_px = cell * matrix.size as f32;
            div()
                .p(px(14.))
                .rounded(px(14.))
                .bg(rgb(0xffffff))
                .border_1()
                .border_color(rgb(divider))
                .shadow_sm()
                .child(
                    div()
                        .size(px(total_px))
                        .flex()
                        .flex_col()
                        .children((0..matrix.size).map(|y| {
                            div()
                                .w(px(total_px))
                                .h(px(cell))
                                .flex()
                                .flex_row()
                                .children((0..matrix.size).map(|x| {
                                    div()
                                        .size(px(cell))
                                        .bg(rgb(if matrix.get(x, y) { 0x111827 } else { 0xffffff }))
                                }))
                        })),
                )
        });

        let url_text = wd
            .as_ref()
            .map(|s| s.url.clone())
            .unwrap_or_else(|| "正在启动本地临时网页服务…".into());
        let url_copy = url_text.clone();
        let copied = self.qr_copied;
        let stats = wd.as_ref().map(|s| {
            format!(
                "供手机下载：{} 个文件 · 已被下载 {} 次 · 收到手机上传 {} 个文件",
                s.shared_files.len(),
                s.downloaded_count,
                s.uploaded_count
            )
        });
        let accent = t.accent;

        div()
            .id("hub-qr-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(16.))
            .py(px(12.))
            .drag_over::<ExternalPaths>(move |s, _, _, _| s.bg(rgba((accent << 8) | 0x10)))
            .on_drop(cx.listener(|v, paths: &ExternalPaths, _, cx| {
                v.add_qr_share_files(paths.paths().to_vec(), cx);
                cx.stop_propagation();
            }))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .text_center()
                    .text_size(px(12.))
                    .text_color(rgb(t.muted))
                    .child("手机与电脑在同一 Wi-Fi 下，用手机相机 / 微信 / 浏览器扫码即可免装 App 双向收发文件（也可直接拖文件到此处供手机下载）"),
            )
            .children(qr_widget)
            .when(wd.is_none(), |d| {
                d.child(
                    div()
                        .id("hub-qr-start-again")
                        .px(px(14.))
                        .py(px(7.))
                        .rounded(px(radii.control))
                        .bg(rgb(t.accent))
                        .cursor_pointer()
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(t.on_accent))
                        .on_click(cx.listener(|v, _, _, cx| {
                            v.ensure_qr_started(cx);
                            cx.stop_propagation();
                        }))
                        .child(if self.qr_starting { "正在生成二维码…" } else { "启动扫码网页服务" }),
                )
            })
            .when(wd.is_some(), |d| {
                d.child(
                    div()
                        .w_full()
                        .px(px(10.))
                        .py(px(7.))
                        .rounded(px(radii.control))
                        .border_1()
                        .border_color(rgb(divider))
                        .bg(rgb(t.panel))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_family("Consolas")
                                .text_size(px(11.5))
                                .text_color(rgb(t.text))
                                .child(url_text),
                        )
                        .child(
                            div()
                                .id("hub-qr-copy")
                                .px(px(10.))
                                .py(px(4.))
                                .rounded(px(radii.control - 1.))
                                .bg(rgb(t.accent))
                                .cursor_pointer()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(t.on_accent))
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(url_copy.clone()));
                                    v.qr_copied = true;
                                    v.set_notice("已复制局域网访问链接".into(), false, cx);
                                    cx.stop_propagation();
                                }))
                                .child(if copied { "已复制" } else { "复制链接" }),
                        ),
                )
                .when_some(stats, |col, st| {
                    col.child(
                        div()
                            .text_center()
                            .text_size(px(11.5))
                            .text_color(rgb(t.muted))
                            .child(st),
                    )
                })
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .id("hub-qr-add-files")
                                .px(px(12.))
                                .py(px(6.))
                                .rounded(px(radii.control))
                                .border_1()
                                .border_color(rgb(divider))
                                .bg(rgb(t.raised))
                                .cursor_pointer()
                                .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                                .text_size(px(12.))
                                .text_color(rgb(t.text))
                                .on_click(cx.listener(|v, _, _, cx| {
                                    v.pick_files_to_send(false, cx);
                                    cx.stop_propagation();
                                }))
                                .child("添加发给手机的文件…"),
                        )
                        .child(
                            div()
                                .id("hub-qr-stop")
                                .px(px(12.))
                                .py(px(6.))
                                .rounded(px(radii.control))
                                .bg(rgba((0xef4444 << 8) | 0x1a))
                                .cursor_pointer()
                                .text_size(px(12.))
                                .text_color(rgb(0xef4444))
                                .on_click(cx.listener(|v, _, _, cx| {
                                    if let Some(svc) = &v.service {
                                        svc.stop_web_drop();
                                        v.snapshot = svc.snapshot();
                                    }
                                    v.qr_shared_paths.clear();
                                    v.set_notice("已关闭临时网页共享".into(), false, cx);
                                    cx.stop_propagation();
                                }))
                                .child("停止共享"),
                        ),
                )
            })
            .into_any_element()
    }

    fn render_servers_tab(
        &self,
        t: &ThemeSnapshot,
        radii: ui_style::CornerRadii,
        divider: u32,
        tp: &fm_settings::transfer::TransferPreferences,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut cards: Vec<AnyElement> = Vec::new();
        for (idx, srv) in tp.webdav_servers.iter().enumerate() {
            let sid_open = srv.id.clone();
            let sid_del = srv.id.clone();
            cards.push(
                div()
                    .id(("hub-dav-card", idx))
                    .w_full()
                    .px(px(10.))
                    .py(px(9.))
                    .rounded(px(radii.control))
                    .border_1()
                    .border_color(rgb(divider))
                    .bg(rgb(t.panel))
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .child(
                        div()
                            .size(px(28.))
                            .rounded(px(7.))
                            .bg(rgba((0x3b82f6 << 8) | 0x1c))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(ui_style::glyph(Glyph::Globe, 13.5, 0x3b82f6)),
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
                                    .child(srv.label.clone()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.))
                                    .text_color(rgb(t.muted))
                                    .child(format!("WebDAV · {}", srv.url)),
                            ),
                    )
                    .child(
                        div()
                            .id(("hub-dav-open", idx))
                            .px(px(9.))
                            .py(px(4.))
                            .rounded(px(radii.control - 1.))
                            .bg(rgb(t.accent))
                            .cursor_pointer()
                            .text_size(px(11.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(t.on_accent))
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.open_webdav_in_main_drawer(sid_open.clone(), cx);
                                cx.stop_propagation();
                            }))
                            .child("远端浏览"),
                    )
                    .child(
                        div()
                            .id(("hub-dav-del", idx))
                            .size(px(24.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                            .on_click(cx.listener(move |v, _, _, cx| {
                                let _ = v.owner.update(cx, |b, cx| {
                                    b.preferences.update(cx, |st, cx| {
                                        st.change(
                                            |p| p.transfer.webdav_servers.retain(|x| x.id != sid_del),
                                            cx,
                                        );
                                    });
                                    b.sync_transfer_preferences(cx);
                                });
                                cx.stop_propagation();
                            }))
                            .child(ui_style::glyph(Glyph::Close, 10.5, t.muted)),
                    )
                    .into_any_element(),
            );
        }

        for (idx, srv) in tp.sftp_servers.iter().enumerate() {
            let sid_open = srv.id.clone();
            let sid_del = srv.id.clone();
            cards.push(
                div()
                    .id(("hub-sftp-card", idx))
                    .w_full()
                    .px(px(10.))
                    .py(px(9.))
                    .rounded(px(radii.control))
                    .border_1()
                    .border_color(rgb(divider))
                    .bg(rgb(t.panel))
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .child(
                        div()
                            .size(px(28.))
                            .rounded(px(7.))
                            .bg(rgba((0x8b5cf6 << 8) | 0x1c))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(ui_style::glyph(Glyph::Globe, 13.5, 0x8b5cf6)),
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
                                    .child(srv.label.clone()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.))
                                    .text_color(rgb(t.muted))
                                    .child(format!("SFTP · {}@{}:{}", srv.username, srv.host, srv.port)),
                            ),
                    )
                    .child(
                        div()
                            .id(("hub-sftp-open", idx))
                            .px(px(9.))
                            .py(px(4.))
                            .rounded(px(radii.control - 1.))
                            .bg(rgb(t.accent))
                            .cursor_pointer()
                            .text_size(px(11.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(t.on_accent))
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.open_sftp_in_main_drawer(sid_open.clone(), cx);
                                cx.stop_propagation();
                            }))
                            .child("远端浏览"),
                    )
                    .child(
                        div()
                            .id(("hub-sftp-del", idx))
                            .size(px(24.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                            .on_click(cx.listener(move |v, _, _, cx| {
                                let _ = v.owner.update(cx, |b, cx| {
                                    b.preferences.update(cx, |st, cx| {
                                        st.change(
                                            |p| p.transfer.sftp_servers.retain(|x| x.id != sid_del),
                                            cx,
                                        );
                                    });
                                    b.sync_transfer_preferences(cx);
                                });
                                cx.stop_propagation();
                            }))
                            .child(ui_style::glyph(Glyph::Close, 10.5, t.muted)),
                    )
                    .into_any_element(),
            );
        }

        let is_dav = self.server_kind == ServerModalKind::WebDav;
        let show_form = self.add_server_open || cards.is_empty();
        let field = |label: &'static str, inp: Entity<input::Input>| {
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(div().text_size(px(11.)).text_color(rgb(t.muted)).child(label))
                .child(div().w_full().h(px(30.)).child(inp))
        };

        let inline_form = show_form.then(|| {
            div()
                .w_full()
                .p(px(12.))
                .rounded(px(radii.surface))
                .border_1()
                .border_color(rgb(divider))
                .bg(rgb(t.panel))
                .flex()
                .flex_col()
                .gap(px(9.))
                .child(
                    div()
                        .w_full()
                        .p(px(3.))
                        .rounded(px(radii.control))
                        .bg(rgb(t.canvas))
                        .border_1()
                        .border_color(rgb(divider))
                        .flex()
                        .gap(px(3.))
                        .child(
                            div()
                                .id("hub-srv-kind-dav")
                                .flex_1()
                                .py(px(5.))
                                .rounded(px(radii.control - 2.))
                                .text_center()
                                .cursor_pointer()
                                .bg(if is_dav {
                                    Hsla::from(rgb(t.accent))
                                } else {
                                    gpui::transparent_black()
                                })
                                .text_size(px(11.5))
                                .font_weight(if is_dav { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                                .text_color(rgb(if is_dav { t.on_accent } else { t.muted }))
                                .on_click(cx.listener(|v, _, _, cx| {
                                    v.set_server_kind(ServerModalKind::WebDav, cx);
                                    cx.stop_propagation();
                                }))
                                .child("WebDAV (NAS / Alist)"),
                        )
                        .child(
                            div()
                                .id("hub-srv-kind-sftp")
                                .flex_1()
                                .py(px(5.))
                                .rounded(px(radii.control - 2.))
                                .text_center()
                                .cursor_pointer()
                                .bg(if !is_dav {
                                    Hsla::from(rgb(t.accent))
                                } else {
                                    gpui::transparent_black()
                                })
                                .text_size(px(11.5))
                                .font_weight(if !is_dav { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                                .text_color(rgb(if !is_dav { t.on_accent } else { t.muted }))
                                .on_click(cx.listener(|v, _, _, cx| {
                                    v.set_server_kind(ServerModalKind::Sftp, cx);
                                    cx.stop_propagation();
                                }))
                                .child("SFTP (SSH 服务器)"),
                        ),
                )
                .child(field("服务器名称", self.srv_label.clone()))
                .child(field(
                    if is_dav { "WebDAV 地址 (URL)" } else { "主机名 / IP" },
                    self.srv_host.clone(),
                ))
                .when(!is_dav, |d| d.child(field("端口", self.srv_port.clone())))
                .child(field("用户名", self.srv_user.clone()))
                .child(field(
                    if is_dav { "密码（Windows DPAPI 本机加密）" } else { "SSH 私钥路径（可选）" },
                    self.srv_secret.clone(),
                ))
                .when(!is_dav, |d| d.child(field("默认远端目录", self.srv_dir.clone())))
                .when(is_dav, |d| {
                    let allow_http = self.srv_allow_http;
                    let allow_self = self.srv_allow_self_tls;
                    d.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .id("hub-srv-http")
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .cursor_pointer()
                                    .text_size(px(11.5))
                                    .text_color(rgb(t.muted))
                                    .on_click(cx.listener(|v, _, _, cx| {
                                        v.srv_allow_http = !v.srv_allow_http;
                                        cx.notify();
                                        cx.stop_propagation();
                                    }))
                                    .child(if allow_http { "☑" } else { "☐" })
                                    .child("允许明文 HTTP（仅局域网受信任环境）"),
                            )
                            .child(
                                div()
                                    .id("hub-srv-self-tls")
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .cursor_pointer()
                                    .text_size(px(11.5))
                                    .text_color(rgb(t.muted))
                                    .on_click(cx.listener(|v, _, _, cx| {
                                        v.srv_allow_self_tls = !v.srv_allow_self_tls;
                                        cx.notify();
                                        cx.stop_propagation();
                                    }))
                                    .child(if allow_self { "☑" } else { "☐" })
                                    .child("信任自签名 HTTPS 证书（家庭 NAS）"),
                            ),
                    )
                })
                .when_some(self.srv_error.clone(), |d, err| {
                    d.child(div().text_size(px(11.5)).text_color(rgb(0xef4444)).child(err))
                })
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(8.))
                        .pt(px(2.))
                        .when(!cards.is_empty(), |d| {
                            d.child(
                                div()
                                    .id("hub-srv-cancel")
                                    .px(px(10.))
                                    .py(px(6.))
                                    .rounded(px(radii.control))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                                    .text_size(px(12.))
                                    .text_color(rgb(t.muted))
                                    .on_click(cx.listener(|v, _, _, cx| {
                                        v.add_server_open = false;
                                        cx.notify();
                                        cx.stop_propagation();
                                    }))
                                    .child("收起"),
                            )
                        })
                        .child(
                            div()
                                .id("hub-srv-save")
                                .px(px(14.))
                                .py(px(6.))
                                .rounded(px(radii.control))
                                .bg(rgb(t.accent))
                                .cursor_pointer()
                                .text_size(px(12.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(t.on_accent))
                                .on_click(cx.listener(|v, _, _, cx| {
                                    v.save_inline_server(cx);
                                    cx.stop_propagation();
                                }))
                                .child("保存并打开远端浏览"),
                        ),
                )
        });

        div()
            .id("hub-servers-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(14.))
            .py(px(8.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .when(!cards.is_empty(), |d| {
                d.child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(t.muted))
                                .child("已保存的远程服务器"),
                        )
                        .when(!self.add_server_open, |row| {
                            row.child(
                                div()
                                    .id("hub-srv-add-toggle")
                                    .px(px(9.))
                                    .py(px(4.))
                                    .rounded(px(radii.control - 1.))
                                    .border_1()
                                    .border_color(rgb(divider))
                                    .bg(rgb(t.raised))
                                    .cursor_pointer()
                                    .hover(|s| s.border_color(rgb(t.accent)))
                                    .text_size(px(11.5))
                                    .text_color(rgb(t.accent))
                                    .on_click(cx.listener(|v, _, _, cx| {
                                        v.add_server_open = true;
                                        cx.notify();
                                        cx.stop_propagation();
                                    }))
                                    .child("+ 添加服务器"),
                            )
                        }),
                )
            })
            .children(cards)
            .children(inline_form)
            .into_any_element()
    }
}
