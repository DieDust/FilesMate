//! Standalone Floating, Draggable, Always-on-Top Native Transfer Hub Window (V3 Compact Quick-Preview Aesthetic).
//! Unifies:
//! 1. Unified "快传" tab: LAN FilesMate & LocalSend devices, Saved IPs, WebDAV & SFTP servers all in one cohesive list,
//!    with Quick-Preview icon-only header, 3-slot target folder selector (Default + 2 recent custom folders + inline folder picker),
//!    and drag-and-drop instant copy sending.
//! 2. Compact "扫码" tab: Mobile browser QR Web Drop with live in-place file updates (URL/QR never changes when adding files).

use super::{device_glyph, l10n, shared_transfer_handle};
use crate::{Browser, FileDrag, input, preview_window::common_header, ui_catalog::Glyph, ui_style};
use fm_contracts::ThemeSnapshot;
use fm_settings::transfer::{CustomTargetSetting, SftpServerSetting, WebDavServerSetting};
use fm_transfer::{
    PeerDevice, ProtocolKind, RemoteEntry, RemotePermission, RemoteRoot, RemoteRootKind,
    RemoteSource, SftpEndpoint, TransferDirection, TransferHandle, TransferSnapshot,
    TransferStatus, WebDavEndpoint, encode_qr, format_bytes, format_speed,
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
const HUB_WIDTH: f32 = 428.;
const HUB_SEND_HEIGHT: f32 = 524.;
const HUB_QR_HEIGHT: f32 = 556.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HubTab {
    Send,
    QrDrop,
    /// Opens the unified Send tab with the inline Add Device (WebDAV/SFTP) drawer expanded.
    Servers,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AddDeviceKind {
    FixedIp,
    WebDav,
    Sftp,
}

#[derive(Clone, Debug)]
enum UnifiedTarget {
    Lan(PeerDevice),
    WebDav(WebDavServerSetting),
    Sftp(SftpServerSetting),
}

impl UnifiedTarget {
    fn key(&self) -> String {
        match self {
            Self::Lan(p) => p.id.clone(),
            Self::WebDav(s) => format!("webdav:{}", s.id),
            Self::Sftp(s) => format!("sftp:{}", s.id),
        }
    }

    fn display_name(&self) -> &str {
        match self {
            Self::Lan(p) => &p.alias,
            Self::WebDav(s) => &s.label,
            Self::Sftp(s) => &s.label,
        }
    }

    fn supports_custom_folder(&self) -> bool {
        match self {
            Self::Lan(p) => p.online && p.supports_fmlink(),
            Self::WebDav(_) | Self::Sftp(_) => true,
        }
    }

    fn remote_source(&self) -> Option<RemoteSource> {
        match self {
            Self::Lan(p) if p.supports_fmlink() => Some(RemoteSource::FmLink {
                peer_id: p.id.clone(),
            }),
            Self::Lan(_) => None,
            Self::WebDav(s) => Some(RemoteSource::WebDav {
                server_id: s.id.clone(),
            }),
            Self::Sftp(s) => Some(RemoteSource::Sftp {
                server_id: s.id.clone(),
            }),
        }
    }
}

#[derive(Clone, Debug)]
struct RemoteFolderPickerState {
    target_key: String,
    source: RemoteSource,
    roots: Vec<RemoteRoot>,
    /// Empty means browsing the root list (for FM-Link); otherwise inside `current_root_id`.
    current_root_id: String,
    current_root_label: String,
    current_rel_path: String,
    entries: Vec<RemoteEntry>,
    loading: bool,
    error: Option<String>,
    needs_pairing: bool,
    pairing_busy: bool,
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

pub(crate) fn open_or_focus_hub_targeted(
    owner: WeakEntity<Browser>,
    preferences: Entity<crate::settings::State>,
    theme: Entity<ThemeSnapshot>,
    initial_paths: Vec<PathBuf>,
    target_key: String,
    open_picker: bool,
    cx: &mut App,
) {
    open_or_focus_hub(owner, preferences, theme, Vec::new(), HubTab::Send, cx);
    if let Some(lock) = HUB_WINDOW.get()
        && let Ok(guard) = lock.lock()
        && let Some(handle) = *guard
    {
        let _ = handle.update(cx, |view, window, cx| {
            view.tab = HubTab::Send;
            view.selected_target_ids = vec![target_key.clone()];
            view.chosen_target = None;
            for p in initial_paths {
                if !view.staged_paths.contains(&p) {
                    view.staged_paths.push(p);
                }
            }
            if open_picker
                && let Some(tgt) = view
                    .all_available_targets(cx)
                    .into_iter()
                    .find(|t| t.key() == target_key)
            {
                view.folder_picker = None;
                view.open_folder_picker(&tgt, cx);
            }
            window.activate_window();
            cx.notify();
        });
    }
}

pub(super) fn edit_saved_server(source: &RemoteSource, cx: &mut App) {
    let handle = HUB_WINDOW.get().and_then(|lock| lock.lock().ok()).and_then(|guard| *guard);
    let Some(handle) = handle else { return };
    let _ = handle.update(cx, |view, _, cx| match source {
        RemoteSource::WebDav { server_id } => {
            let server = view.preferences.read(cx).prefs.transfer.webdav_servers
                .iter().find(|server| server.id == *server_id).cloned();
            if let Some(server) = server {
                view.start_edit_webdav(&server, cx);
            }
        }
        RemoteSource::Sftp { server_id } => {
            let server = view.preferences.read(cx).prefs.transfer.sftp_servers
                .iter().find(|server| server.id == *server_id).cloned();
            if let Some(server) = server {
                view.start_edit_sftp(&server, cx);
            }
        }
        RemoteSource::FmLink { .. } => {}
    });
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
            view.apply_open_intent(initial_tab, Some(window), cx);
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

    let initial_height = if initial_tab == HubTab::QrDrop {
        HUB_QR_HEIGHT
    } else {
        HUB_SEND_HEIGHT
    };
    let handle_res = cx.open_window(
        WindowOptions {
            #[cfg(windows)]
            clip_composition_corners: true,
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(HUB_WIDTH), px(initial_height)),
                cx,
            ))),
            titlebar: Some(TitlebarOptions {
                title: Some(fm_settings::localization::tr("FilesMate · 快传").into()),
                appears_transparent: true,
                ..Default::default()
            }),
            show: true,
            focus: true,
            is_minimizable: true,
            window_min_size: Some(size(px(372.), px(340.))),
            ..Default::default()
        },
        move |window, cx| {
            crate::ui_scale::observe(window, cx);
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
    /// Only two visual tabs: `HubTab::Send` ("快传") and `HubTab::QrDrop` ("扫码").
    tab: HubTab,
    pinned: bool,
    snapshot: TransferSnapshot,
    service: Option<TransferHandle>,
    /// Multi-selected target keys (`peer.id`, `webdav:{id}`, `sftp:{id}`). Empty = default target.
    selected_target_ids: Vec<String>,
    /// Active custom destination override for single target: (target_key, root_id, rel_path, label).
    chosen_target: Option<(String, String, String, String)>,
    /// Inline remote folder browser for the "自定义…" destination slot.
    folder_picker: Option<RemoteFolderPickerState>,
    /// Staged local paths waiting for confirmation (when ask_target_on_send is true or no target online).
    staged_paths: Vec<PathBuf>,
    /// Dedicated "+ 添加 / 编辑设备" sub-view (Fixed IP / WebDAV / SFTP).
    add_panel_open: bool,
    add_kind: AddDeviceKind,
    editing_server_id: Option<String>,
    editing_existing_encrypted_pw: Option<String>,
    manual_ip_input: Entity<input::Input>,
    manual_busy: bool,
    manual_error: Option<String>,
    srv_label: Entity<input::Input>,
    srv_host: Entity<input::Input>,
    srv_port: Entity<input::Input>,
    srv_user: Entity<input::Input>,
    srv_secret: Entity<input::Input>,
    srv_dir: Entity<input::Input>,
    srv_allow_http: bool,
    srv_allow_self_tls: bool,
    srv_error: Option<String>,
    srv_test_busy: bool,
    srv_test_result: Option<(bool, String)>,
    /// Animated refresh burst epoch
    scan_epoch: u64,
    scan_anim_until: Option<Instant>,
    /// Quiet inline status notice
    notice: Option<(String, bool, Instant)>,
    /// QR Web Drop state (independently editable file list + bidirectional text box)
    qr_copied: bool,
    qr_starting: bool,
    qr_rotating: bool,
    qr_shared_paths: Vec<PathBuf>,
    qr_text_input: Entity<input::Input>,
    attachment_stagings: Vec<tempfile::TempDir>,
    _subs: Vec<Subscription>,
}

fn new_hub_input(
    placeholder: &str,
    theme: Entity<ThemeSnapshot>,
    cx: &mut Context<TransferHubView>,
) -> Entity<input::Input> {
    cx.new(|cx| input::Input::preview_find(placeholder, theme, cx))
}

fn set_input_text(inp: &Entity<input::Input>, value: &str, cx: &mut App) {
    inp.update(cx, |i, cx| {
        i.buffer.text = value.to_owned();
        let end = i.buffer.text.len();
        i.buffer.selection = end..end;
        i.buffer.anchor = end;
        cx.notify();
    });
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

        let manual_ip_input = new_hub_input(fm_settings::localization::tr("例如 192.168.1.20 或 192.168.1.20:53317"), theme.clone(), cx);
        let srv_label = new_hub_input(fm_settings::localization::tr("例如 家里群晖 NAS / 办公服务器"), theme.clone(), cx);
        let srv_host = new_hub_input("https://nas.example.com:5006/dav", theme.clone(), cx);
        let srv_port = cx.new(|cx| {
            let mut i = input::Input::preview_find("22", theme.clone(), cx);
            i.buffer.text = "22".into();
            i
        });
        let srv_user = new_hub_input("admin", theme.clone(), cx);
        let srv_secret = new_hub_input(fm_settings::localization::tr("登录密码（本机加密存储）"), theme.clone(), cx);
        let srv_dir = new_hub_input(fm_settings::localization::tr("/ 或 /home/user"), theme.clone(), cx);
        let qr_text_input = new_hub_input(fm_settings::localization::tr("输入网址、验证码或文字发给手机…"), theme.clone(), cx);

        let subs = vec![
            cx.observe(&theme, |_, _, cx| cx.notify()),
            cx.observe(&preferences, |this, _, cx| {
                this.refresh_service_handle(cx);
                cx.notify();
            }),
            cx.subscribe(&manual_ip_input, |this, _, _: &input::Submitted, cx| {
                this.probe_and_save_manual_ip(cx);
            }),
            cx.subscribe(&qr_text_input, |this, _, _: &input::Submitted, cx| {
                this.send_qr_text(cx);
            }),
        ];

        let (visual_tab, open_add, add_kind) = match initial_tab {
            HubTab::QrDrop => (HubTab::QrDrop, false, AddDeviceKind::FixedIp),
            HubTab::Servers => (HubTab::Send, true, AddDeviceKind::WebDav),
            HubTab::Send => (HubTab::Send, false, AddDeviceKind::FixedIp),
        };
        let (staged_paths, qr_shared_paths) = if initial_tab == HubTab::QrDrop {
            (Vec::new(), initial_paths)
        } else {
            (initial_paths, Vec::new())
        };

        let mut view = Self {
            owner,
            preferences,
            theme,
            focus,
            tab: visual_tab,
            pinned: false,
            snapshot: TransferSnapshot::default(),
            service: None,
            selected_target_ids: Vec::new(),
            chosen_target: None,
            folder_picker: None,
            staged_paths,
            add_panel_open: open_add,
            add_kind,
            editing_server_id: None,
            editing_existing_encrypted_pw: None,
            manual_ip_input,
            manual_busy: false,
            manual_error: None,
            srv_label,
            srv_host,
            srv_port,
            srv_user,
            srv_secret,
            srv_dir,
            srv_allow_http: false,
            srv_allow_self_tls: false,
            srv_error: None,
            srv_test_busy: false,
            srv_test_result: None,
            scan_epoch: 0,
            scan_anim_until: None,
            notice: None,
            qr_copied: false,
            qr_starting: false,
            qr_rotating: false,
            qr_shared_paths,
            qr_text_input,
            attachment_stagings: Vec::new(),
            _subs: subs,
        };
        view.refresh_service_handle(cx);
        view.trigger_scan_with_anim(cx);
        if visual_tab == HubTab::QrDrop {
            view.ensure_qr_started(cx);
        }
        view
    }

    fn apply_open_intent(
        &mut self,
        intent: HubTab,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        match intent {
            HubTab::QrDrop => {
                self.tab = HubTab::QrDrop;
                self.close_add_form(cx);
                self.refresh_service_handle(cx);
                self.ensure_qr_started(cx);
                if let Some(w) = window {
                    let cur_w = w.viewport_size().width.max(px(HUB_WIDTH));
                    w.resize(size(cur_w, px(HUB_QR_HEIGHT)));
                }
            }
            HubTab::Servers => {
                self.tab = HubTab::Send;
                self.open_add_device_form(AddDeviceKind::WebDav, cx);
                self.refresh_service_handle(cx);
                if let Some(w) = window {
                    let cur_w = w.viewport_size().width.max(px(HUB_WIDTH));
                    w.resize(size(cur_w, px(HUB_SEND_HEIGHT)));
                }
            }
            HubTab::Send => {
                self.tab = HubTab::Send;
                self.close_add_form(cx);
                self.refresh_service_handle(cx);
                if let Some(w) = window {
                    let cur_w = w.viewport_size().width.max(px(HUB_WIDTH));
                    w.resize(size(cur_w, px(HUB_SEND_HEIGHT)));
                }
            }
        }
        cx.notify();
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
            Timer::after(Duration::from_millis(3000)).await;
            let _ = this.update(cx, |v, cx| {
                if v.notice.as_ref().is_some_and(|(_, _, at)| *at == stamp) {
                    v.notice = None;
                    cx.notify();
                }
            });
        })
        .detach();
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
        self.scan_anim_until = Some(Instant::now() + Duration::from_millis(1400));
        cx.notify();
        cx.spawn(async move |this, cx| {
            Timer::after(Duration::from_millis(1450)).await;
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

    // ── Unified Targets (LAN Peers + WebDAV + SFTP) ──────────────────────────

    fn all_available_targets(&self, cx: &App) -> Vec<UnifiedTarget> {
        let tp = &self.preferences.read(cx).prefs.transfer;
        let mut out: Vec<_> = self.snapshot.nearby_peers()
            .cloned().map(UnifiedTarget::Lan).collect();
        for s in &tp.webdav_servers {
            out.push(UnifiedTarget::WebDav(s.clone()));
        }
        for s in &tp.sftp_servers {
            out.push(UnifiedTarget::Sftp(s.clone()));
        }
        out
    }

    fn effective_targets(&self, cx: &App) -> Vec<UnifiedTarget> {
        let all = self.all_available_targets(cx);
        if !self.selected_target_ids.is_empty() {
            let picked: Vec<UnifiedTarget> = all
                .iter()
                .filter(|t| self.selected_target_ids.contains(&t.key()))
                .cloned()
                .collect();
            if !picked.is_empty() {
                return picked;
            }
        }
        if let Some(def_id) = &self.preferences.read(cx).prefs.transfer.default_target_peer_id
            && let Some(t) = all.iter().find(|item| match item {
                UnifiedTarget::Lan(p) => {
                    &p.id == def_id || p.fingerprint.eq_ignore_ascii_case(def_id)
                }
                UnifiedTarget::WebDav(s) => format!("webdav:{}", s.id) == *def_id,
                UnifiedTarget::Sftp(s) => format!("sftp:{}", s.id) == *def_id,
            })
        {
            return vec![t.clone()];
        }
        all.first().cloned().into_iter().collect()
    }

    fn active_chosen_for(&self, target_key: &str) -> Option<(String, String, String)> {
        self.chosen_target.as_ref().and_then(|(tk, rid, rel, lbl)| {
            (tk == target_key).then(|| (rid.clone(), rel.clone(), lbl.clone()))
        })
    }

    fn record_recent_custom_target(
        &mut self,
        target_key: String,
        root_id: String,
        rel_path: String,
        label: String,
        cx: &mut Context<Self>,
    ) {
        self.chosen_target = Some((
            target_key.clone(),
            root_id.clone(),
            rel_path.clone(),
            label.clone(),
        ));
        let entry = CustomTargetSetting {
            peer_id: target_key.clone(),
            root_id: root_id.clone(),
            rel_path: rel_path.clone(),
            label: label.clone(),
        };
        let _ = self.owner.update(cx, |browser, cx| {
            browser.preferences.update(cx, |st, cx| {
                st.change(
                    |p| {
                        // Separate entries for this device vs other devices; keep at most 2 temporary
                        // slots per target device so choosing a 3rd automatically replaces the oldest!
                        let mut for_peer: Vec<CustomTargetSetting> = p
                            .transfer
                            .recent_custom_targets
                            .iter()
                            .filter(|x| {
                                x.peer_id == target_key
                                    && !(x.root_id == root_id && x.rel_path == rel_path)
                            })
                            .cloned()
                            .collect();
                        for_peer.insert(0, entry.clone());
                        for_peer.truncate(2);
                        p.transfer
                            .recent_custom_targets
                            .retain(|x| x.peer_id != target_key);
                        p.transfer.recent_custom_targets.extend(for_peer);
                    },
                    cx,
                );
            });
        });
        self.folder_picker = None;
        self.set_notice(fm_settings::localization::format("目标目录已设为「{label}」", &[("label", label.to_string())]), false, cx);
        cx.notify();
    }

    // ── Inline Remote Folder Picker ("自定义…") ──────────────────────────────

    fn open_folder_picker(&mut self, target: &UnifiedTarget, cx: &mut Context<Self>) {
        self.refresh_service_handle(cx);
        let Some(svc) = self.service.clone() else {
            self.set_notice(fm_settings::localization::tr("请先启用传输服务").into(), true, cx);
            return;
        };
        let Some(source) = target.remote_source() else {
            self.set_notice(fm_settings::localization::tr("该设备仅支持发送至默认接收目录").into(), false, cx);
            return;
        };
        let tkey = target.key();
        // Toggle closed if already open for this target
        if self
            .folder_picker
            .as_ref()
            .is_some_and(|fp| fp.target_key == tkey)
        {
            self.folder_picker = None;
            cx.notify();
            return;
        }
        self.folder_picker = Some(RemoteFolderPickerState {
            target_key: tkey.clone(),
            source: source.clone(),
            roots: Vec::new(),
            current_root_id: String::new(),
            current_root_label: String::new(),
            current_rel_path: String::new(),
            entries: Vec::new(),
            loading: true,
            error: None,
            needs_pairing: false,
            pairing_busy: false,
        });
        cx.notify();

        let rx = svc.remote_list_roots(source.clone());
        cx.spawn(async move |this, cx| {
            let res = rx.await;
            let _ = this.update(cx, |v, cx| {
                let Some(fp) = &mut v.folder_picker else {
                    return;
                };
                if fp.target_key != tkey {
                    return;
                }
                match res {
                    Ok(Ok((roots, _perm))) => {
                        let visible: Vec<RemoteRoot> = roots
                            .into_iter()
                            .filter(|r| r.kind != RemoteRootKind::Inbox)
                            .collect();
                        fp.roots = visible.clone();
                        fp.loading = false;
                        fp.error = None;
                        fp.needs_pairing = false;
                        // For single-root sources (WebDAV / SFTP), enter the root immediately
                        if visible.len() == 1
                            && matches!(
                                visible[0].kind,
                                RemoteRootKind::WebDav | RemoteRootKind::Sftp
                            )
                        {
                            let rid = visible[0].id.clone();
                            let rlbl = visible[0].label.clone();
                            v.picker_enter_dir(rid, rlbl, String::new(), cx);
                            return;
                        }
                    }
                    Ok(Err(e)) => {
                        fp.loading = false;
                        if e.contains("配对") || e.contains("权限") || e.contains("信任") {
                            fp.needs_pairing = true;
                        }
                        fp.error = Some(e);
                    }
                    Err(_) => {
                        fp.loading = false;
                        fp.error = Some(fm_settings::localization::tr("读取远端目录中断").into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn picker_enter_dir(
        &mut self,
        root_id: String,
        root_label: String,
        rel_path: String,
        cx: &mut Context<Self>,
    ) {
        let Some(svc) = self.service.clone() else {
            return;
        };
        let (tkey, source) = {
            let Some(fp) = &mut self.folder_picker else {
                return;
            };
            fp.current_root_id = root_id.clone();
            fp.current_root_label = root_label;
            fp.current_rel_path = rel_path.clone();
            fp.entries.clear();
            fp.loading = true;
            fp.error = None;
            (fp.target_key.clone(), fp.source.clone())
        };
        cx.notify();

        let rx = svc.remote_list_dir(source, root_id.clone(), rel_path.clone());
        cx.spawn(async move |this, cx| {
            let res = rx.await;
            let _ = this.update(cx, |v, cx| {
                let Some(fp) = &mut v.folder_picker else {
                    return;
                };
                if fp.target_key != tkey || fp.current_root_id != root_id {
                    return;
                }
                fp.loading = false;
                match res {
                    Ok(Ok(entries)) => {
                        fp.entries = entries.into_iter().filter(|e| e.is_dir).collect();
                        fp.error = None;
                    }
                    Ok(Err(e)) => {
                        fp.error = Some(e);
                    }
                    Err(_) => {
                        fp.error = Some(fm_settings::localization::tr("目录列表请求中断").into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn picker_go_up(&mut self, cx: &mut Context<Self>) {
        let Some(fp) = &mut self.folder_picker else {
            return;
        };
        let trimmed = fp.current_rel_path.trim_matches('/');
        if trimmed.is_empty() {
            // Back to root selection if multiple roots exist
            if fp.roots.len() > 1
                || !matches!(fp.source, RemoteSource::WebDav { .. } | RemoteSource::Sftp { .. })
            {
                fp.current_root_id.clear();
                fp.current_root_label.clear();
                fp.entries.clear();
                fp.error = None;
                cx.notify();
            }
            return;
        }
        let parent = trimmed
            .rsplit_once('/')
            .map(|(p, _)| p.to_owned())
            .unwrap_or_default();
        let rid = fp.current_root_id.clone();
        let rlbl = fp.current_root_label.clone();
        self.picker_enter_dir(rid, rlbl, parent, cx);
    }

    fn picker_request_pairing(&mut self, cx: &mut Context<Self>) {
        let Some(svc) = self.service.clone() else {
            return;
        };
        let peer_id = match self.folder_picker.as_ref().map(|fp| &fp.source) {
            Some(RemoteSource::FmLink { peer_id }) => peer_id.clone(),
            _ => return,
        };
        if let Some(fp) = &mut self.folder_picker {
            fp.pairing_busy = true;
            fp.error = None;
        }
        cx.notify();
        let rx = svc.request_pairing(peer_id.clone(), RemotePermission::ReadWriteRecycle);
        cx.spawn(async move |this, cx| {
            let res = rx.await;
            let _ = this.update(cx, |v, cx| {
                if let Some(fp) = &mut v.folder_picker {
                    fp.pairing_busy = false;
                }
                match res {
                    Ok(Ok(_)) => {
                        v.snapshot = svc.snapshot();
                        if let Some(target) = v
                            .all_available_targets(cx)
                            .into_iter()
                            .find(|t| t.key() == peer_id)
                        {
                            v.folder_picker = None;
                            v.open_folder_picker(&target, cx);
                        }
                    }
                    Ok(Err(e)) => {
                        if let Some(fp) = &mut v.folder_picker {
                            fp.error = Some(e);
                        }
                    }
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    // ── QR Web Drop (Independent Editable File List + Text Drop) ────────────

    fn ensure_qr_started(&mut self, cx: &mut Context<Self>) {
        self.refresh_service_handle(cx);
        let Some(svc) = self.service.clone() else {
            return;
        };
        if self.snapshot.web_drop.is_some() || self.qr_starting {
            return;
        }
        svc.set_web_drop_theme(self.theme.read(cx));
        let files = self.qr_shared_paths.clone();
        self.qr_starting = true;
        self.qr_copied = false;
        cx.notify();
        let rx = svc.start_web_drop(files, None);
        cx.spawn(async move |this, cx| {
            let res = rx.await;
            let _ = this.update(cx, |v, cx| {
                v.qr_starting = false;
                match res {
                    Ok(Ok(_)) => v.snapshot = svc.snapshot(),
                    Ok(Err(e)) => v.set_notice(fm_settings::localization::format("启动扫码服务失败：{e}", &[("e", e.to_string())]), true, cx),
                    Err(_) => v.set_notice(fm_settings::localization::tr("扫码网页服务启动中断").into(), true, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn sync_qr_shared_files(&mut self, notice: Option<String>, cx: &mut Context<Self>) {
        self.refresh_service_handle(cx);
        let Some(svc) = self.service.clone() else {
            self.set_notice(fm_settings::localization::tr("请先启用跨设备传输服务").into(), true, cx);
            return;
        };
        svc.set_web_drop_theme(self.theme.read(cx));
        let all_files = self.qr_shared_paths.clone();
        self.qr_starting = true;
        cx.notify();
        // Reuses active session in-place so the QR code & URL never change!
        let rx = svc.start_web_drop(all_files, None);
        cx.spawn(async move |this, cx| {
            let res = rx.await;
            let _ = this.update(cx, |v, cx| {
                v.qr_starting = false;
                match res {
                    Ok(Ok(_)) => {
                        v.snapshot = svc.snapshot();
                        if let Some(msg) = notice {
                            v.set_notice(msg, false, cx);
                        }
                    }
                    Ok(Err(e)) => v.set_notice(fm_settings::localization::format("同步扫码清单失败：{e}", &[("e", e.to_string())]), true, cx),
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn add_qr_share_files(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let mut added = 0usize;
        for p in paths {
            if (p.is_file() || p.is_dir()) && !self.qr_shared_paths.contains(&p) {
                self.qr_shared_paths.push(p);
                added += 1;
            }
        }
        if added == 0 {
            self.set_notice(fm_settings::localization::tr("这些项目已在扫码分享清单中").into(), false, cx);
            return;
        }
        self.sync_qr_shared_files(
            Some(fm_settings::localization::format("已添加 {added} 项到手机网页（无需重扫二维码）", &[("added", added.to_string())])),
            cx,
        );
    }

    fn remove_qr_share_path(&mut self, idx: usize, cx: &mut Context<Self>) {
        if idx < self.qr_shared_paths.len() {
            self.qr_shared_paths.remove(idx);
            self.sync_qr_shared_files(Some(fm_settings::localization::tr("已移除分享项，手机网页将自动更新").into()), cx);
        }
    }

    fn clear_qr_share_paths(&mut self, cx: &mut Context<Self>) {
        if self.qr_shared_paths.is_empty() {
            return;
        }
        self.qr_shared_paths.clear();
        self.sync_qr_shared_files(Some(fm_settings::localization::tr("已清空发给手机的文件清单").into()), cx);
    }

    fn import_staged_into_qr(&mut self, cx: &mut Context<Self>) {
        let to_add: Vec<PathBuf> = self
            .staged_paths
            .iter()
            .filter(|p| (p.is_file() || p.is_dir()) && !self.qr_shared_paths.contains(*p))
            .cloned()
            .collect();
        if to_add.is_empty() {
            return;
        }
        self.add_qr_share_files(to_add, cx);
    }

    fn rotate_qr_token(&mut self, cx: &mut Context<Self>) {
        self.refresh_service_handle(cx);
        let Some(svc) = self.service.clone() else {
            return;
        };
        if self.qr_rotating {
            return;
        }
        self.qr_rotating = true;
        self.qr_copied = false;
        cx.notify();
        let rx = svc.rotate_web_drop_token(self.qr_shared_paths.clone());
        cx.spawn(async move |this, cx| {
            let res = rx.await;
            let _ = this.update(cx, |v, cx| {
                v.qr_rotating = false;
                match res {
                    Ok(Ok(_)) => {
                        v.snapshot = svc.snapshot();
                        v.set_notice(fm_settings::localization::tr("已刷新二维码与访问口令，旧链接已失效").into(), false, cx);
                    }
                    Ok(Err(e)) => v.set_notice(fm_settings::localization::format("刷新口令失败：{e}", &[("e", e.to_string())]), true, cx),
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn send_qr_text(&mut self, cx: &mut Context<Self>) {
        self.refresh_service_handle(cx);
        let text = self.qr_text_input.read(cx).buffer.text.trim().to_owned();
        if text.is_empty() {
            self.set_notice(fm_settings::localization::tr("请先输入要发送到手机的文字或链接").into(), false, cx);
            return;
        }
        let Some(svc) = self.service.clone() else {
            self.set_notice(fm_settings::localization::tr("请先启用跨设备传输服务").into(), true, cx);
            return;
        };
        match svc.push_web_drop_text(text) {
            Ok(_) => {
                self.snapshot = svc.snapshot();
                set_input_text(&self.qr_text_input, "", cx);
                self.set_notice(fm_settings::localization::tr("已推送文字到手机网页").into(), false, cx);
            }
            Err(e) => self.set_notice(e, true, cx),
        }
        cx.notify();
    }

    fn paste_and_send_qr_text(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
        else {
            self.set_notice(fm_settings::localization::tr("剪贴板里没有可发送的文字").into(), false, cx);
            return;
        };
        self.refresh_service_handle(cx);
        let Some(svc) = self.service.clone() else {
            return;
        };
        match svc.push_web_drop_text(text) {
            Ok(_) => {
                self.snapshot = svc.snapshot();
                self.set_notice(fm_settings::localization::tr("已将剪贴板文字发送到手机").into(), false, cx);
            }
            Err(e) => self.set_notice(e, true, cx),
        }
        cx.notify();
    }

    fn remove_qr_text(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(svc) = &self.service {
            svc.remove_web_drop_text(id);
            self.snapshot = svc.snapshot();
            cx.notify();
        }
    }

    fn open_operation_history(&self, cx: &mut Context<Self>) {
        let _ = self.owner.update(cx, |browser, cx| browser.open_transfer_record(None, cx));
        self.activate_main_window(cx);
    }

    fn open_qr_receive_dir(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        let _ = self.owner.update(cx, |b, cx| {
            b.open_transfer_directory_tab(dir, cx);
        });
        self.activate_main_window(cx);
    }

    // ── Sending (Unified LAN + WebDAV + SFTP) ────────────────────────────────

    fn stage_paths_for_send(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        if self.tab == HubTab::QrDrop {
            self.add_qr_share_files(paths, cx);
            return;
        }
        let ask = self.preferences.read(cx).prefs.transfer.ask_target_on_send;
        let targets = self.effective_targets(cx);
        if !ask && !targets.is_empty() {
            self.dispatch_send(paths, targets, cx);
        } else {
            for p in paths {
                if !self.staged_paths.contains(&p) {
                    self.staged_paths.push(p);
                }
            }
            if targets.is_empty() {
                self.set_notice(fm_settings::localization::tr("已暂存；添加设备或切换「扫码」即可发送").into(), false, cx);
            } else {
                self.set_notice(fm_settings::localization::tr("请确认目标目录后点击「立即发送」").into(), false, cx);
            }
            cx.notify();
        }
    }

    fn dispatch_send(
        &mut self,
        paths: Vec<PathBuf>,
        targets: Vec<UnifiedTarget>,
        cx: &mut Context<Self>,
    ) {
        self.refresh_service_handle(cx);
        let Some(svc) = self.service.clone() else {
            self.set_notice(fm_settings::localization::tr("跨设备传输服务尚未启动").into(), true, cx);
            return;
        };
        if paths.is_empty() {
            self.set_notice(fm_settings::localization::tr("请先拖入或选择要发送的文件").into(), true, cx);
            return;
        }
        if targets.is_empty() {
            self.set_notice(fm_settings::localization::tr("暂无在线设备或已保存服务器").into(), true, cx);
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
        let single_key = (targets.len() == 1).then(|| targets[0].key());
        let mut ok_names = Vec::new();
        let mut last_err = None;
        for target in targets {
            let chosen = single_key
                .as_deref()
                .and_then(|k| self.active_chosen_for(k));
            match target {
                UnifiedTarget::Lan(peer) => {
                    match svc.send_files(peer.id.clone(), paths.clone(), chosen, pin.clone()) {
                        Ok(_) => ok_names.push(peer.alias),
                        Err(e) => last_err = Some(e),
                    }
                }
                UnifiedTarget::WebDav(srv) => {
                    let dest_rel = chosen.map(|(_, rel, _)| rel).unwrap_or_default();
                    let _ = svc.remote_upload_files(
                        RemoteSource::WebDav {
                            server_id: srv.id.clone(),
                        },
                        "root".into(),
                        dest_rel,
                        paths.clone(),
                    );
                    ok_names.push(srv.label);
                }
                UnifiedTarget::Sftp(srv) => {
                    let dest_rel = chosen
                        .map(|(_, rel, _)| rel)
                        .unwrap_or_else(|| srv.default_remote_dir.clone());
                    let _ = svc.remote_upload_files(
                        RemoteSource::Sftp {
                            server_id: srv.id.clone(),
                        },
                        "root".into(),
                        dest_rel,
                        paths.clone(),
                    );
                    ok_names.push(srv.label);
                }
            }
        }
        self.snapshot = svc.snapshot();
        if !ok_names.is_empty() {
            self.staged_paths.clear();
            self.set_notice(
                fm_settings::localization::format("已向 {} 发送 {} 项", &[("0", (ok_names.join("、")).to_string()), ("1", (paths.len()).to_string())]),
                false,
                cx,
            );
        } else if let Some(err) = last_err {
            self.set_notice(fm_settings::localization::format("发送失败：{err}", &[("err", err.to_string())]), true, cx);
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
                        l10n("选择要发送的文件夹", "選擇要傳送的資料夾", "Select Folders", "フォルダーを選択")
                    } else {
                        l10n("选择要发送的文件", "選擇要傳送的檔案", "Select Files", "ファイルを選択")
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

    // ── Dedicated Add / Edit Device Form (Fixed IP / WebDAV / SFTP) ──────────

    fn open_add_device_form(&mut self, kind: AddDeviceKind, cx: &mut Context<Self>) {
        self.editing_server_id = None;
        self.editing_existing_encrypted_pw = None;
        self.srv_test_busy = false;
        self.srv_test_result = None;
        self.srv_error = None;
        self.manual_error = None;
        self.srv_allow_http = false;
        self.srv_allow_self_tls = false;
        set_input_text(&self.srv_label, "", cx);
        set_input_text(&self.srv_host, "", cx);
        set_input_text(&self.srv_port, "22", cx);
        set_input_text(&self.srv_user, "", cx);
        set_input_text(&self.srv_secret, "", cx);
        set_input_text(&self.srv_dir, "/", cx);
        self.add_panel_open = true;
        self.set_add_kind(kind, cx);
    }

    fn start_edit_webdav(&mut self, srv: &WebDavServerSetting, cx: &mut Context<Self>) {
        self.editing_server_id = Some(srv.id.clone());
        self.editing_existing_encrypted_pw = Some(srv.encrypted_password.clone());
        self.srv_test_busy = false;
        self.srv_test_result = None;
        self.srv_error = None;
        self.srv_allow_http = srv.allow_insecure_http;
        self.srv_allow_self_tls = srv.allow_self_signed_tls;
        set_input_text(&self.srv_label, &srv.label, cx);
        set_input_text(&self.srv_host, &srv.url, cx);
        set_input_text(&self.srv_user, &srv.username, cx);
        set_input_text(&self.srv_secret, "", cx);
        self.add_panel_open = true;
        self.set_add_kind(AddDeviceKind::WebDav, cx);
        self.srv_secret.update(cx, |inp, cx| {
            inp.set_placeholder(fm_settings::localization::tr("留空保留原密码"));
            cx.notify();
        });
    }

    fn start_edit_sftp(&mut self, srv: &SftpServerSetting, cx: &mut Context<Self>) {
        self.editing_server_id = Some(srv.id.clone());
        self.editing_existing_encrypted_pw = None;
        self.srv_test_busy = false;
        self.srv_test_result = None;
        self.srv_error = None;
        set_input_text(&self.srv_label, &srv.label, cx);
        set_input_text(&self.srv_host, &srv.host, cx);
        set_input_text(&self.srv_port, &srv.port.to_string(), cx);
        set_input_text(&self.srv_user, &srv.username, cx);
        set_input_text(
            &self.srv_secret,
            &srv.identity_file
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default(),
            cx,
        );
        set_input_text(
            &self.srv_dir,
            if srv.default_remote_dir.is_empty() {
                "/"
            } else {
                &srv.default_remote_dir
            },
            cx,
        );
        self.add_panel_open = true;
        self.set_add_kind(AddDeviceKind::Sftp, cx);
    }

    fn close_add_form(&mut self, cx: &mut Context<Self>) {
        self.add_panel_open = false;
        self.editing_server_id = None;
        self.editing_existing_encrypted_pw = None;
        self.srv_error = None;
        self.manual_error = None;
        self.srv_test_result = None;
        self.srv_test_busy = false;
        cx.notify();
    }

    fn pick_sftp_key_file(&mut self, cx: &mut Context<Self>) {
        let response = crate::file_dialog::prompt_for_paths(
            PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some(
                    l10n("选择 SSH 私钥文件", "選擇 SSH 私鑰檔案", "Select SSH Private Key", "SSH 秘密鍵を選択").into(),
                ),
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = response.await
                && let Some(first) = paths.into_iter().next()
            {
                let _ = this.update(cx, |v, cx| {
                    set_input_text(&v.srv_secret, &first.to_string_lossy(), cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn set_add_kind(&mut self, kind: AddDeviceKind, cx: &mut Context<Self>) {
        self.add_kind = kind;
        self.srv_error = None;
        self.manual_error = None;
        self.srv_test_result = None;
        if kind != AddDeviceKind::FixedIp {
            self.srv_label.update(cx, |inp, cx| {
                inp.set_placeholder(if kind == AddDeviceKind::WebDav {
                    fm_settings::localization::tr("例如 家里群晖 NAS / Alist 网盘")
                } else {
                    fm_settings::localization::tr("例如 Ubuntu 服务器 / 工作室主机")
                });
                cx.notify();
            });
            self.srv_host.update(cx, |inp, cx| {
                inp.set_placeholder(if kind == AddDeviceKind::WebDav {
                    "https://nas.example.com:5006/dav"
                } else {
                    fm_settings::localization::tr("192.168.1.10 或 server.example.com")
                });
                cx.notify();
            });
            let editing = self.editing_server_id.is_some();
            self.srv_secret.update(cx, |inp, cx| {
                inp.set_placeholder(if kind == AddDeviceKind::WebDav {
                    if editing {
                        fm_settings::localization::tr("留空保留原密码")
                    } else {
                        fm_settings::localization::tr("登录密码（本机加密存储）")
                    }
                } else {
                    fm_settings::localization::tr("私钥文件路径（留空使用 ssh-agent）")
                });
                cx.notify();
            });
        }
        cx.notify();
    }

    fn test_inline_server(&mut self, cx: &mut Context<Self>) {
        self.refresh_service_handle(cx);
        let Some(svc) = self.service.clone() else {
            self.srv_test_result = Some((false, fm_settings::localization::tr("请先启用跨设备传输服务").into()));
            cx.notify();
            return;
        };
        let label = self.srv_label.read(cx).buffer.text.trim().to_owned();
        let host = self.srv_host.read(cx).buffer.text.trim().to_owned();
        let port_str = self.srv_port.read(cx).buffer.text.trim().to_owned();
        let user = self.srv_user.read(cx).buffer.text.trim().to_owned();
        let secret = self.srv_secret.read(cx).buffer.text.trim().to_owned();
        let rdir = self.srv_dir.read(cx).buffer.text.trim().to_owned();

        if host.is_empty() {
            self.srv_test_result = Some((false, fm_settings::localization::tr("请先填写服务器地址").into()));
            cx.notify();
            return;
        }

        self.srv_error = None;
        self.srv_test_busy = true;
        self.srv_test_result = None;
        cx.notify();

        match self.add_kind {
            AddDeviceKind::WebDav => {
                if !host.starts_with("https://")
                    && !(self.srv_allow_http && host.starts_with("http://"))
                {
                    self.srv_test_busy = false;
                    self.srv_test_result =
                        Some((false, fm_settings::localization::tr("请使用 https://，或打开下方「允许局域网 HTTP」").into()));
                    cx.notify();
                    return;
                }
                let encrypted_password = if !secret.is_empty() {
                    match fm_transfer::protect_secret(&secret) {
                        Ok(enc) => enc,
                        Err(e) => {
                            self.srv_test_busy = false;
                            self.srv_test_result = Some((false, e));
                            cx.notify();
                            return;
                        }
                    }
                } else {
                    self.editing_existing_encrypted_pw.clone().unwrap_or_default()
                };
                let ep = WebDavEndpoint {
                    id: "test".into(),
                    label: if label.is_empty() { "WebDAV".into() } else { label },
                    url: host,
                    username: user,
                    encrypted_password,
                    allow_insecure_http: self.srv_allow_http,
                    allow_self_signed_tls: self.srv_allow_self_tls,
                };
                let rx = svc.test_webdav_connection(ep);
                cx.spawn(async move |this, cx| {
                    let res = rx.await;
                    let _ = this.update(cx, |v, cx| {
                        v.srv_test_busy = false;
                        v.srv_test_result = Some(match res {
                            Ok(Ok(count)) => (true, fm_settings::localization::format("连接成功 · 根目录读取到 {count} 个项目", &[("count", count.to_string())])),
                            Ok(Err(e)) => (false, e),
                            Err(_) => (false, fm_settings::localization::tr("连接测试中断").into()),
                        });
                        cx.notify();
                    });
                })
                .detach();
            }
            AddDeviceKind::Sftp => {
                let port: u16 = port_str.parse().unwrap_or(22);
                let ep = SftpEndpoint {
                    id: "test".into(),
                    label: if label.is_empty() { "SFTP".into() } else { label },
                    host,
                    port,
                    username: user,
                    identity_file: (!secret.is_empty()).then(|| PathBuf::from(secret)),
                    default_remote_dir: if rdir.is_empty() { "/".into() } else { rdir },
                };
                let rx = svc.test_sftp_connection(ep);
                cx.spawn(async move |this, cx| {
                    let res = rx.await;
                    let _ = this.update(cx, |v, cx| {
                        v.srv_test_busy = false;
                        v.srv_test_result = Some(match res {
                            Ok(Ok(count)) => (true, fm_settings::localization::format("连接成功 · 目录读取到 {count} 个项目", &[("count", count.to_string())])),
                            Ok(Err(e)) => (false, e),
                            Err(_) => (false, fm_settings::localization::tr("连接测试中断").into()),
                        });
                        cx.notify();
                    });
                })
                .detach();
            }
            AddDeviceKind::FixedIp => {
                self.srv_test_busy = false;
            }
        }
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
            self.manual_error = Some(fm_settings::localization::tr("请输入 IP 或 IP:端口（如 192.168.1.20:53317）").into());
            cx.notify();
            return;
        }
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
            self.manual_error = Some(fm_settings::localization::tr("已记住该 IP，开启传输服务后将自动探测").into());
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
                        v.add_panel_open = false;
                        v.set_notice(fm_settings::localization::format("已连接并记住设备：{}", &[("0", (peer.alias).to_string())]), false, cx);
                    }
                    Ok(Err(e)) => {
                        v.manual_error = Some(fm_settings::localization::format("已记住 {addr}（当前离线：{e}）", &[("addr", addr.to_string()), ("e", e.to_string())]));
                    }
                    Err(_) => {
                        v.manual_error = Some(fm_settings::localization::tr("探测中断").into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save_inline_server(&mut self, cx: &mut Context<Self>) {
        let label = self.srv_label.read(cx).buffer.text.trim().to_owned();
        let host = self.srv_host.read(cx).buffer.text.trim().to_owned();
        let port_str = self.srv_port.read(cx).buffer.text.trim().to_owned();
        let user = self.srv_user.read(cx).buffer.text.trim().to_owned();
        let secret = self.srv_secret.read(cx).buffer.text.trim().to_owned();
        let rdir = self.srv_dir.read(cx).buffer.text.trim().to_owned();

        if label.is_empty() || host.is_empty() {
            self.srv_error = Some(fm_settings::localization::tr("请填写名称与服务器地址").into());
            cx.notify();
            return;
        }
        let edit_id = self.editing_server_id.clone();
        let id = edit_id
            .clone()
            .unwrap_or_else(|| format!("srv-{}", fm_transfer::now_ms()));
        match self.add_kind {
            AddDeviceKind::WebDav => {
                if !host.starts_with("https://")
                    && !(self.srv_allow_http && host.starts_with("http://"))
                {
                    self.srv_error = Some(fm_settings::localization::tr("请使用 https://，或打开下方「允许局域网 HTTP」").into());
                    cx.notify();
                    return;
                }
                let encrypted_password = if !secret.is_empty() {
                    match fm_transfer::protect_secret(&secret) {
                        Ok(enc) => enc,
                        Err(e) => {
                            self.srv_error = Some(e);
                            cx.notify();
                            return;
                        }
                    }
                } else if edit_id.is_some() {
                    self.editing_existing_encrypted_pw.clone().unwrap_or_default()
                } else {
                    String::new()
                };
                let entry = WebDavEndpoint {
                    id: id.clone(),
                    label: label.clone(),
                    url: host,
                    username: user,
                    encrypted_password,
                    allow_insecure_http: self.srv_allow_http,
                    allow_self_signed_tls: self.srv_allow_self_tls,
                };
                let setting = WebDavServerSetting {
                    id: entry.id,
                    label: entry.label,
                    url: entry.url,
                    username: entry.username,
                    encrypted_password: entry.encrypted_password,
                    allow_insecure_http: entry.allow_insecure_http,
                    allow_self_signed_tls: entry.allow_self_signed_tls,
                };
                let is_edit = edit_id.is_some();
                let _ = self.owner.update(cx, |browser, cx| {
                    browser.preferences.update(cx, |st, cx| {
                        st.change(
                            |p| {
                                if let Some(slot) = p
                                    .transfer
                                    .webdav_servers
                                    .iter_mut()
                                    .find(|s| s.id == setting.id)
                                {
                                    *slot = setting;
                                } else {
                                    p.transfer.webdav_servers.push(setting);
                                }
                            },
                            cx,
                        );
                    });
                    browser.sync_transfer_preferences(cx);
                });
                self.close_add_form(cx);
                self.set_notice(
                    if is_edit {
                        fm_settings::localization::format("已更新 WebDAV 设备：{label}", &[("label", label.to_string())])
                    } else {
                        fm_settings::localization::format("已添加 WebDAV 设备：{label}", &[("label", label.to_string())])
                    },
                    false,
                    cx,
                );
            }
            AddDeviceKind::Sftp => {
                let port: u16 = port_str.parse().unwrap_or(22);
                let setting = SftpServerSetting {
                    id: id.clone(),
                    label: label.clone(),
                    host,
                    port,
                    username: user,
                    identity_file: (!secret.is_empty()).then(|| PathBuf::from(secret)),
                    default_remote_dir: if rdir.is_empty() { "/".into() } else { rdir },
                };
                let is_edit = edit_id.is_some();
                let _ = self.owner.update(cx, |browser, cx| {
                    browser.preferences.update(cx, |st, cx| {
                        st.change(
                            |p| {
                                if let Some(slot) = p
                                    .transfer
                                    .sftp_servers
                                    .iter_mut()
                                    .find(|s| s.id == setting.id)
                                {
                                    *slot = setting;
                                } else {
                                    p.transfer.sftp_servers.push(setting);
                                }
                            },
                            cx,
                        );
                    });
                    browser.sync_transfer_preferences(cx);
                });
                self.close_add_form(cx);
                self.set_notice(
                    if is_edit {
                        fm_settings::localization::format("已更新 SFTP 设备：{label}", &[("label", label.to_string())])
                    } else {
                        fm_settings::localization::format("已添加 SFTP 设备：{label}", &[("label", label.to_string())])
                    },
                    false,
                    cx,
                );
            }
            AddDeviceKind::FixedIp => {}
        }
        cx.notify();
    }

    // ── Main Window Bridges ──────────────────────────────────────────────────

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
}

fn header_icon_button(
    id: &'static str,
    icon: AnyElement,
    tooltip_text: &'static str,
    active: bool,
    danger: bool,
    t: &ThemeSnapshot,
    radii: ui_style::CornerRadii,
) -> Stateful<Div> {
    let tip_theme = t.clone();
    let active_bg = rgba((t.accent << 8) | 0x22);
    let hover_bg = if danger {
        Hsla::from(rgba(0xe8112326))
    } else {
        ui_style::surface(t, t.hover)
    };
    div()
        .id(id)
        .size(px(26.))
        .flex_none()
        .rounded(px((radii.control - 1.5).max(4.)))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .when(active, |d| d.bg(active_bg))
        .hover(move |d| d.bg(hover_bg))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .tooltip(move |_, cx| {
            cx.new(|_| ui_style::Hint {
                text: tooltip_text.into(),
                theme: tip_theme.clone(),
            })
            .into()
        })
        .child(icon)
}

impl Render for TransferHubView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme.read(cx).clone();
        let radii = ui_style::CornerRadii::new(&t);
        let frame_radius = ui_style::sync_popup_corners(window, cx, radii.surface);
        let divider_rgba = common_header::divider_color(&t);
        let divider_u32 = ui_style::blend(t.border, t.panel, 0.52);
        let tp = self.preferences.read(cx).prefs.transfer.clone();
        let scanning = self.is_scanning_visual();

        // ── Quick-Preview Style Draggable Titlebar (Icon-Only Actions + Compact 2-Tab Pill) ──
        let status_tip = if !tp.enabled {
            fm_settings::localization::tr("跨设备传输服务未开启").to_owned()
        } else if self.snapshot.running
            && self.snapshot.localsend_port > 0
            && !self.snapshot.local_ip.is_empty()
        {
            fm_settings::localization::format("本机在线 · {}:{} (QUIC {})", &[("0", (self.snapshot.local_ip).to_string()), ("1", (self.snapshot.localsend_port).to_string()), ("2", (self.snapshot.fmlink_port).to_string())])
        } else {
            fm_settings::localization::tr("正在准备局域网传输服务…").to_owned()
        };
        let status_dot_color = if !tp.enabled {
            t.muted
        } else if scanning {
            t.accent
        } else {
            0x10b981
        };

        let refresh_glyph = {
            let g = ui_style::glyph(Glyph::Refresh, 13., if scanning { t.accent } else { t.muted });
            if scanning && !t.reduce_motion && t.animation_ms > 0 {
                g.with_animation(
                    ("hub-refresh-pulse", self.scan_epoch),
                    Animation::new(Duration::from_millis(650))
                        .repeat()
                        .with_easing(gpui::pulsating_between(0.32, 1.0)),
                    |el, delta| el.opacity(delta),
                )
                .into_any_element()
            } else {
                g.into_any_element()
            }
        };

        let seg_pill = |id: &'static str, kind: HubTab, label: &'static str, cx: &mut Context<Self>| {
            let active = self.tab == kind;
            div()
                .id(id)
                .h(px(22.))
                .px(px(11.))
                .rounded_full()
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .when(active, |d| {
                    d.bg(rgb(t.raised))
                        .shadow(vec![ui_style::elevation::control(&t)])
                })
                .when(!active, |d| d.hover(|s| s.bg(ui_style::surface(&t, t.hover))))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |v, _, window, cx| {
                    v.apply_open_intent(kind, Some(window), cx);
                    cx.stop_propagation();
                }))
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(rgb(if active { t.text } else { t.muted }))
                        .child(label),
                )
        };

        let t_tip = t.clone();
        let header = div()
            .w_full()
            .h(px(42.))
            .flex_none()
            .px(px(12.))
            .rounded_t(px(frame_radius))
            .bg(ui_style::surface(&t, common_header::chrome_color(&t)))
            .border_b_1()
            .border_color(divider_rgba)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .window_control_area(WindowControlArea::Drag)
            // Left: Minimal title + live status dot (hover shows local IP:port)
            .child(
                div()
                    .id("hub-title-identity")
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .tooltip(move |_, cx| {
                        cx.new(|_| ui_style::Hint {
                            text: status_tip.clone(),
                            theme: t_tip.clone(),
                        })
                        .into()
                    })
                    .child(
                        div()
                            .size(px(7.))
                            .rounded_full()
                            .bg(rgb(status_dot_color)),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(t.text))
                            .child(l10n("快传", "快傳", "Transfer", "転送")),
                    ),
            )
            // Center: Sleek Quick-Preview 2-tab pill switcher ("快传" | "扫码")
            .child(
                common_header::segmented_track(&t)
                    .gap(px(2.))
                    .child(seg_pill("hub-tab-send", HubTab::Send, l10n("快传", "快傳", "Devices", "デバイス"), cx))
                    .child(seg_pill("hub-tab-qr", HubTab::QrDrop, l10n("扫码", "掃碼", "QR", "QR"), cx)),
            )
            // Right: Quick-Preview icon-only controls with hover tooltips
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .child(
                        header_icon_button(
                            "hub-btn-refresh",
                            refresh_glyph,
                            l10n("刷新扫描局域网与固定 IP", "重新掃描區域網路與固定 IP", "Scan LAN & saved IPs", "デバイスを再スキャン"),
                            scanning,
                            false,
                            &t,
                            radii,
                        )
                        .on_click(cx.listener(|v, _, _, cx| {
                            v.trigger_scan_with_anim(cx);
                            cx.stop_propagation();
                        })),
                    )
                    .child(
                        header_icon_button(
                            "hub-btn-add-device",
                            ui_style::glyph(
                                Glyph::Add,
                                13.,
                                if self.add_panel_open { t.accent } else { t.muted },
                            )
                            .into_any_element(),
                            l10n("添加固定 IP / WebDAV / SFTP", "新增固定 IP / WebDAV / SFTP", "Add IP / WebDAV / SFTP", "IP / WebDAV / SFTP を追加"),
                            self.add_panel_open,
                            false,
                            &t,
                            radii,
                        )
                        .on_click(cx.listener(|v, _, window, cx| {
                            if v.tab == HubTab::QrDrop {
                                v.apply_open_intent(HubTab::Servers, Some(window), cx);
                            } else if v.add_panel_open {
                                v.close_add_form(cx);
                            } else {
                                v.open_add_device_form(AddDeviceKind::WebDav, cx);
                            }
                            cx.stop_propagation();
                        })),
                    )
                    .child(common_header::action_divider(&t))
                    .child(
                        header_icon_button(
                            "hub-btn-pin",
                            ui_style::glyph(
                                Glyph::Pin,
                                12.5,
                                if self.pinned { t.accent } else { t.muted },
                            )
                            .into_any_element(),
                            if self.pinned {
                                l10n("取消置顶", "取消置頂", "Unpin window", "最前面表示を解除")
                            } else {
                                l10n("置顶窗口", "置頂視窗", "Keep on top", "常に最前面に表示")
                            },
                            self.pinned,
                            false,
                            &t,
                            radii,
                        )
                        .on_click(cx.listener(|v, _, window, cx| {
                            v.toggle_pinned(window, cx);
                            cx.stop_propagation();
                        })),
                    )
                    .child(
                        header_icon_button(
                            "hub-btn-settings",
                            ui_style::glyph(Glyph::Settings, 12.5, t.muted).into_any_element(),
                            l10n("传输设置", "傳輸設定", "Transfer settings", "転送設定"),
                            false,
                            false,
                            &t,
                            radii,
                        )
                        .on_click(cx.listener(|v, _, _, cx| {
                            v.open_settings_in_main(cx);
                            cx.stop_propagation();
                        })),
                    )
                    .child(
                        header_icon_button(
                            "hub-btn-close",
                            ui_style::glyph(Glyph::Close, 11.5, t.muted).into_any_element(),
                            l10n("关闭", "關閉", "Close", "閉じる"),
                            false,
                            true,
                            &t,
                            radii,
                        )
                        .on_click(|_, window, _| window.remove_window()),
                    ),
            );

        let scan_bar = scanning.then(|| {
            crate::notification_card::progress_meter(self.scan_epoch, None, &t, t.accent)
                .h(px(1.5)).flex_none().bg(rgba((t.accent << 8) | 0x1c))
        });

        let notice_banner = self.notice.as_ref().map(|(msg, is_err, _)| {
            let tint = if *is_err { 0xef4444 } else { t.accent };
            div()
                .mx(px(12.))
                .mt(px(8.))
                .px(px(10.))
                .py(px(5.))
                .rounded(px(radii.control))
                .bg(rgba((tint << 8) | 0x16))
                .text_size(px(11.5))
                .text_color(rgb(if *is_err { 0xef4444 } else { t.text }))
                .child(msg.clone())
        });

        let body = match self.tab {
            HubTab::QrDrop => self.render_qr_tab(&t, radii, divider_rgba, divider_u32, &tp, cx),
            HubTab::Send | HubTab::Servers => {
                self.render_send_tab(&t, radii, divider_rgba, divider_u32, &tp, cx)
            }
        };

        div()
            .id("transfer-hub-root")
            .relative()
            .size_full()
            .rounded(px(frame_radius))
            .border_1()
            .border_color(divider_rgba)
            .overflow_hidden()
            .bg(rgb(t.canvas))
            .text_color(rgb(t.text))
            .font(ui_style::font(&t))
            .text_size(px(t.font_size))
            .flex()
            .flex_col()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|v, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape" {
                    if v.folder_picker.is_some() {
                        v.folder_picker = None;
                        cx.notify();
                    } else if v.add_panel_open {
                        v.close_add_form(cx);
                    } else {
                        window.remove_window();
                    }
                    cx.stop_propagation();
                }
            }))
            .child(header)
            .children(scan_bar)
            .children(notice_banner)
            .child(body)
    }
}

impl TransferHubView {
    fn render_send_tab(
        &self,
        t: &ThemeSnapshot,
        radii: ui_style::CornerRadii,
        divider_rgba: Rgba,
        divider_u32: u32,
        tp: &fm_settings::transfer::TransferPreferences,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !tp.enabled {
            return div()
                .flex_1()
                .p(px(20.))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.))
                .child(
                    div()
                        .size(px(42.))
                        .rounded(px(12.))
                        .bg(rgba((t.accent << 8) | 0x16))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(ui_style::glyph(Glyph::Share, 20., t.accent)),
                )
                .child(
                    div()
                        .text_size(px(13.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(t.text))
                        .child(fm_settings::localization::tr("跨设备传输未开启")),
                )
                .child(
                    div()
                        .text_center()
                        .text_size(px(12.))
                        .text_color(rgb(t.muted))
                        .child(fm_settings::localization::tr("开启后即可自动发现局域网设备，支持拖入发送、手机扫码与 WebDAV / SFTP。")),
                )
                .child(
                    div()
                        .id("hub-enable-now")
                        .px(px(16.))
                        .py(px(7.))
                        .rounded(px(radii.control))
                        .bg(rgb(t.accent))
                        .cursor_pointer()
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(t.on_accent))
                        .on_click(cx.listener(|v, _, _, cx| {
                            v.enable_transfer_from_hub(cx);
                            cx.stop_propagation();
                        }))
                        .child(fm_settings::localization::tr("立即启用")),
                )
                .into_any_element();
        }

        // Dedicated spacious Add / Edit Device sub-view so opening WebDAV/SFTP never clips the dropzone!
        if self.add_panel_open {
            return self.render_add_device_page(t, radii, divider_rgba, divider_u32, tp, cx);
        }

        let effective_targets = self.effective_targets(cx);
        let single_target = (effective_targets.len() == 1).then(|| effective_targets[0].clone());
        let ask_mode = tp.ask_target_on_send;
        let staged_count = self.staged_paths.len();

        let target_summary = if effective_targets.is_empty() {
            fm_settings::localization::tr("暂无在线设备（可先拖入暂存或点右上角 + 添加）").to_owned()
        } else if let Some(target) = &single_target {
            let folder = self
                .active_chosen_for(&target.key())
                .map(|(_, _, l)| l)
                .unwrap_or_else(|| fm_settings::localization::tr("默认接收目录").to_owned());
            format!("{} → {}", target.display_name(), folder)
        } else {
            fm_settings::localization::format("已选 {} 台设备 → 各自默认目录", &[("0", (effective_targets.len()).to_string())])
        };

        // ── 3-Slot Target Folder Selector: [默认接收目录] + [up to 2 recent custom slots] + [自定义…] ──
        let dest_slots_row: Option<AnyElement> = single_target
            .as_ref()
            .filter(|tgt| tgt.supports_custom_folder())
            .map(|tgt| {
                let tkey = tgt.key();
                let active_custom = self.active_chosen_for(&tkey);
                let is_default = active_custom.is_none();
                let recent_slots: Vec<CustomTargetSetting> = tp
                    .recent_custom_targets
                    .iter()
                    .filter(|r| r.peer_id == tkey)
                    .take(2)
                    .cloned()
                    .collect();
                let picker_open = self
                    .folder_picker
                    .as_ref()
                    .is_some_and(|fp| fp.target_key == tkey);
                let tgt_for_picker = tgt.clone();

                let pill_style = |selected: bool| {
                    let bg = if selected {
                        Hsla::from(rgba((t.accent << 8) | 0x1c))
                    } else {
                        Hsla::from(rgb(t.canvas))
                    };
                    let border = if selected {
                        Hsla::from(rgba((t.accent << 8) | 0x38))
                    } else {
                        Hsla::from(divider_rgba)
                    };
                    (bg, border)
                };

                let (def_bg, def_bd) = pill_style(is_default);
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(5.))
                    // Slot 1: Default Receive Directory
                    .child(
                        div()
                            .id("hub-dest-default")
                            .h(px(24.))
                            .px(px(9.))
                            .rounded(px(radii.control))
                            .border_1()
                            .border_color(def_bd)
                            .bg(def_bg)
                            .cursor_pointer()
                            .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                            .flex()
                            .items_center()
                            .text_size(px(11.))
                            .font_weight(if is_default {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(rgb(if is_default { t.accent } else { t.muted }))
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.chosen_target = None;
                                v.folder_picker = None;
                                cx.notify();
                                cx.stop_propagation();
                            }))
                            .child(fm_settings::localization::tr("默认接收目录")),
                    )
                    // Slots 2 & 3: Up to 2 recent temporary custom folders (FIFO/LRU replaced on new choice)
                    .children(recent_slots.into_iter().enumerate().map(|(i, slot)| {
                        let is_sel = active_custom.as_ref().is_some_and(|(rid, rel, _)| {
                            *rid == slot.root_id && *rel == slot.rel_path
                        });
                        let (s_bg, s_bd) = pill_style(is_sel);
                        let tk = tkey.clone();
                        let rid = slot.root_id.clone();
                        let rel = slot.rel_path.clone();
                        let lbl = slot.label.clone();
                        div()
                            .id(("hub-dest-recent", i))
                            .h(px(24.))
                            .max_w(px(124.))
                            .px(px(8.))
                            .rounded(px(radii.control))
                            .border_1()
                            .border_color(s_bd)
                            .bg(s_bg)
                            .cursor_pointer()
                            .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.chosen_target = Some((
                                    tk.clone(),
                                    rid.clone(),
                                    rel.clone(),
                                    lbl.clone(),
                                ));
                                v.folder_picker = None;
                                cx.notify();
                                cx.stop_propagation();
                            }))
                            .child(ui_style::glyph(
                                Glyph::Folder,
                                10.5,
                                if is_sel { t.accent } else { t.muted },
                            ))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.))
                                    .font_weight(if is_sel {
                                        FontWeight::MEDIUM
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(rgb(if is_sel { t.accent } else { t.text }))
                                    .child(slot.label),
                            )
                    }))
                    // Final Action Slot: Custom Remote Folder Picker ("自定义…")
                    .child({
                        let (c_bg, c_bd) = pill_style(picker_open);
                        div()
                            .id("hub-dest-custom-btn")
                            .h(px(24.))
                            .px(px(8.))
                            .rounded(px(radii.control))
                            .border_1()
                            .border_color(c_bd)
                            .bg(c_bg)
                            .cursor_pointer()
                            .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.open_folder_picker(&tgt_for_picker, cx);
                                cx.stop_propagation();
                            }))
                            .child(ui_style::glyph(
                                Glyph::Open,
                                10.5,
                                if picker_open { t.accent } else { t.muted },
                            ))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(if picker_open { t.accent } else { t.muted }))
                                    .child(fm_settings::localization::tr("自定义…")),
                            )
                    })
                    .into_any_element()
            });

        // ── Inline Remote Folder Picker (expands cleanly only when "自定义…" is clicked) ──
        let inline_folder_picker = self.folder_picker.as_ref().map(|fp| {
            let in_root_list = fp.current_root_id.is_empty();
            let current_crumb = if in_root_list {
                fm_settings::localization::tr("选择对方共享位置").to_owned()
            } else if fp.current_rel_path.is_empty() {
                fp.current_root_label.clone()
            } else {
                format!("{} / {}", fp.current_root_label, fp.current_rel_path)
            };
            let confirm_label = if fp.current_rel_path.is_empty() {
                fp.current_root_label.clone()
            } else {
                fp.current_rel_path
                    .rsplit('/')
                    .next()
                    .unwrap_or(&fp.current_root_label)
                    .to_owned()
            };
            let tk_confirm = fp.target_key.clone();
            let rid_confirm = fp.current_root_id.clone();
            let rel_confirm = fp.current_rel_path.clone();
            let can_confirm = !in_root_list && !fp.loading && fp.error.is_none();

            div()
                .w_full()
                .p(px(8.))
                .rounded(px(radii.control))
                .border_1()
                .border_color(divider_rgba)
                .bg(rgb(t.canvas))
                .flex()
                .flex_col()
                .gap(px(6.))
                // Picker breadcrumb bar
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .when(!in_root_list, |d| {
                            d.child(
                                div()
                                    .id("hub-fp-up")
                                    .size(px(22.))
                                    .rounded(px(5.))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                                    .on_click(cx.listener(|v, _, _, cx| {
                                        v.picker_go_up(cx);
                                        cx.stop_propagation();
                                    }))
                                    .child(ui_style::glyph(Glyph::Up, 11., t.text)),
                            )
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(11.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(t.text))
                                .child(current_crumb),
                        )
                        .when(can_confirm, |d| {
                            d.child(
                                div()
                                    .id("hub-fp-confirm")
                                    .h(px(22.))
                                    .px(px(8.))
                                    .rounded(px(5.))
                                    .bg(rgb(t.accent))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(t.on_accent))
                                    .on_click(cx.listener(move |v, _, _, cx| {
                                        v.record_recent_custom_target(
                                            tk_confirm.clone(),
                                            rid_confirm.clone(),
                                            rel_confirm.clone(),
                                            confirm_label.clone(),
                                            cx,
                                        );
                                        cx.stop_propagation();
                                    }))
                                    .child(fm_settings::localization::tr("选定此目录")),
                            )
                        })
                        .child(
                            div()
                                .id("hub-fp-close")
                                .size(px(22.))
                                .rounded(px(5.))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .justify_center()
                                .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                                .on_click(cx.listener(|v, _, _, cx| {
                                    v.folder_picker = None;
                                    cx.notify();
                                    cx.stop_propagation();
                                }))
                                .child(ui_style::glyph(Glyph::Close, 10., t.muted)),
                        ),
                )
                // Picker body
                .child(if fp.loading {
                    div()
                        .py(px(10.))
                        .text_center()
                        .text_size(px(11.))
                        .text_color(rgb(t.muted))
                        .child(fm_settings::localization::tr("正在读取远端目录…"))
                        .into_any_element()
                } else if fp.needs_pairing {
                    div()
                        .py(px(6.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(11.))
                                .text_color(rgb(t.muted))
                                .child(fm_settings::localization::tr("浏览对方自定义目录需要先完成一次安全配对")),
                        )
                        .child(
                            div()
                                .id("hub-fp-pair")
                                .h(px(24.))
                                .px(px(10.))
                                .rounded(px(6.))
                                .bg(rgb(t.accent))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .text_size(px(11.))
                                .text_color(rgb(t.on_accent))
                                .on_click(cx.listener(|v, _, _, cx| {
                                    v.picker_request_pairing(cx);
                                    cx.stop_propagation();
                                }))
                                .child(if fp.pairing_busy { fm_settings::localization::tr("等待确认…") } else { fm_settings::localization::tr("发起配对") }),
                        )
                        .into_any_element()
                } else if let Some(err) = &fp.error {
                    div()
                        .py(px(6.))
                        .text_size(px(11.))
                        .text_color(rgb(0xef4444))
                        .child(err.clone())
                        .into_any_element()
                } else if in_root_list {
                    div()
                        .id("hub-fp-roots")
                        .max_h(px(118.))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .when(fp.roots.is_empty(), |d| {
                            d.child(
                                div()
                                    .py(px(8.))
                                    .text_center()
                                    .text_size(px(11.))
                                    .text_color(rgb(t.muted))
                                    .child(fm_settings::localization::tr("对方未开放其他自定义目录")),
                            )
                        })
                        .children(fp.roots.iter().enumerate().map(|(i, root)| {
                            let rid = root.id.clone();
                            let rlbl = root.label.clone();
                            let icon = match root.kind {
                                RemoteRootKind::Drive => Glyph::DesktopPc,
                                _ => Glyph::Folder,
                            };
                            div()
                                .id(("hub-fp-root", i))
                                .h(px(26.))
                                .px(px(8.))
                                .rounded(px(5.))
                                .cursor_pointer()
                                .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    v.picker_enter_dir(
                                        rid.clone(),
                                        rlbl.clone(),
                                        String::new(),
                                        cx,
                                    );
                                    cx.stop_propagation();
                                }))
                                .child(ui_style::glyph(icon, 12., t.accent))
                                .child(
                                    div()
                                        .flex_1()
                                        .truncate()
                                        .text_size(px(11.5))
                                        .text_color(rgb(t.text))
                                        .child(root.label.clone()),
                                )
                                .child(ui_style::glyph(Glyph::ChevronRight, 10., t.muted))
                        }))
                        .into_any_element()
                } else {
                    let rid_now = fp.current_root_id.clone();
                    let rlbl_now = fp.current_root_label.clone();
                    div()
                        .id("hub-fp-entries")
                        .max_h(px(118.))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .when(fp.entries.is_empty(), |d| {
                            d.child(
                                div()
                                    .py(px(8.))
                                    .text_center()
                                    .text_size(px(11.))
                                    .text_color(rgb(t.muted))
                                    .child(fm_settings::localization::tr("当前目录无子文件夹，可直接点右上角「选定此目录」")),
                            )
                        })
                        .children(fp.entries.iter().enumerate().map(|(i, entry)| {
                            let rid = rid_now.clone();
                            let rlbl = rlbl_now.clone();
                            let next_rel = entry.rel_path.clone();
                            div()
                                .id(("hub-fp-sub", i))
                                .h(px(25.))
                                .px(px(8.))
                                .rounded(px(5.))
                                .cursor_pointer()
                                .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    v.picker_enter_dir(
                                        rid.clone(),
                                        rlbl.clone(),
                                        next_rel.clone(),
                                        cx,
                                    );
                                    cx.stop_propagation();
                                }))
                                .child(ui_style::glyph(Glyph::Folder, 12., 0xd97706))
                                .child(
                                    div()
                                        .flex_1()
                                        .truncate()
                                        .text_size(px(11.5))
                                        .text_color(rgb(t.text))
                                        .child(entry.name.clone()),
                                )
                                .child(ui_style::glyph(Glyph::ChevronRight, 10., t.muted))
                        }))
                        .into_any_element()
                })
        });

        // ── Compact Polished Drag-and-Drop Launchpad Card ────────────────────────
        let accent_drag = t.accent;
        let targets_send = effective_targets.clone();
        let drop_card = div()
            .id("hub-drop-zone")
            .w_full()
            .p(px(11.))
            .rounded(px(radii.surface))
            .border_1()
            .border_color(divider_rgba)
            .bg(rgb(t.panel))
            .drag_over::<ExternalPaths>(move |s, paths, _, _| {
                if paths.move_transfer().is_none() {
                    s.border_color(rgb(accent_drag))
                        .bg(rgba((accent_drag << 8) | 0x16))
                } else {
                    s
                }
            })
            .drag_over::<ExternalAttachments>(move |s, _, _, _| {
                s.border_color(rgb(accent_drag))
                    .bg(rgba((accent_drag << 8) | 0x16))
            })
            .drag_over::<FileDrag>(move |s, _, _, _| {
                s.border_color(rgb(accent_drag))
                    .bg(rgba((accent_drag << 8) | 0x16))
            })
            .on_drop(cx.listener(|v, paths: &ExternalPaths, _, cx| {
                let staged = crate::external_drag::transfer_drop_paths(paths, cx);
                if !staged.is_empty() {
                    v.stage_paths_for_send(staged, cx);
                }
                cx.stop_propagation();
            }))
            .on_drop(cx.listener(|v, files: &ExternalAttachments, _, cx| {
                match crate::external_drag::stage_attachments(files) {
                    Ok((staging, paths)) => {
                        files.accept_copy();
                        v.attachment_stagings.push(staging);
                        v.stage_paths_for_send(paths, cx);
                    }
                    Err(error) => v.set_notice(error, true, cx),
                }
                cx.stop_propagation();
            }))
            .on_drop(cx.listener(|v, drag: &FileDrag, _, cx| {
                let paths = v
                    .owner
                    .update(cx, |b, _| b.drag_source_paths(drag))
                    .unwrap_or_default();
                v.stage_paths_for_send(paths, cx);
                cx.stop_propagation();
            }))
            .flex()
            .flex_col()
            .gap(px(8.))
            // Row 1: Target summary + compact send-policy pill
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
                            .h(px(21.))
                            .px(px(7.))
                            .rounded_full()
                            .bg(if ask_mode {
                                Hsla::from(rgba((t.accent << 8) | 0x1e))
                            } else {
                                Hsla::from(rgb(t.canvas))
                            })
                            .border_1()
                            .border_color(if ask_mode {
                                Hsla::from(rgba((t.accent << 8) | 0x38))
                            } else {
                                Hsla::from(divider_rgba)
                            })
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .text_size(px(10.5))
                            .text_color(rgb(if ask_mode { t.accent } else { t.muted }))
                            .on_click(cx.listener(|v, _, _, cx| {
                                let _ = v.owner.update(cx, |b, cx| {
                                    b.preferences.update(cx, |st, cx| {
                                        st.change(
                                            |p| {
                                                p.transfer.ask_target_on_send =
                                                    !p.transfer.ask_target_on_send
                                            },
                                            cx,
                                        );
                                    });
                                });
                                cx.notify();
                                cx.stop_propagation();
                            }))
                            .child(if ask_mode { fm_settings::localization::tr("每次询问") } else { fm_settings::localization::tr("直发默认") }),
                    ),
            )
            // Row 2: 3-slot destination selector (only when a single browsable device is active)
            .children(dest_slots_row)
            // Optional inline folder picker
            .children(inline_folder_picker)
            // Row 3: Smooth, flat inset drop well
            .child(
                div()
                    .w_full()
                    .px(px(10.))
                    .py(px(11.))
                    .rounded(px(radii.control))
                    .border_1()
                    .border_color(divider_rgba)
                    .bg(rgb(t.canvas))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(7.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .child(ui_style::glyph(Glyph::Upload, 15., t.accent))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(t.text))
                                    .child(if staged_count > 0 {
                                        fm_settings::localization::format("已暂存 {staged_count} 项，可继续拖入或立即发送", &[("staged_count", staged_count.to_string())])
                                    } else if ask_mode {
                                        fm_settings::localization::tr("拖入文件或文件夹（确认目录后发送）").into()
                                    } else {
                                        fm_settings::localization::tr("把文件或文件夹直接拖到此处发送").into()
                                    }),
                            ),
                    )
                    .when(staged_count > 0, |d| {
                        d.child(
                            div()
                                .id("hub-staged-list")
                                .w_full()
                                .max_h(px(94.))
                                .overflow_y_scroll()
                                .flex()
                                .flex_col()
                                .gap(px(3.))
                                .children(self.staged_paths.iter().enumerate().map(|(i, p)| {
                                    let is_dir = p.is_dir();
                                    let fname = p
                                        .file_name()
                                        .map(|s| s.to_string_lossy().into_owned())
                                        .unwrap_or_else(|| p.to_string_lossy().into_owned());
                                    let meta_lbl = if is_dir {
                                        fm_settings::localization::tr("文件夹").to_owned()
                                    } else {
                                        std::fs::metadata(p)
                                            .map(|m| format_bytes(m.len()))
                                            .unwrap_or_default()
                                    };
                                    div()
                                        .id(("hub-staged-item", i))
                                        .w_full()
                                        .h(px(24.))
                                        .px(px(7.))
                                        .rounded(px(radii.control - 1.))
                                        .bg(rgb(t.panel))
                                        .border_1()
                                        .border_color(divider_rgba)
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .child(crate::ui_icons::file_icon(&fname, is_dir, 14.))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(px(11.))
                                                .text_color(rgb(t.text))
                                                .child(fname),
                                        )
                                        .when(!meta_lbl.is_empty(), |r| {
                                            r.child(
                                                div()
                                                    .flex_none()
                                                    .text_size(px(10.))
                                                    .text_color(rgb(t.muted))
                                                    .child(meta_lbl),
                                            )
                                        })
                                        .child(
                                            div()
                                                .id(("hub-staged-rm", i))
                                                .size(px(18.))
                                                .rounded(px(4.))
                                                .cursor_pointer()
                                                .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .on_click(cx.listener(move |v, _, _, cx| {
                                                    if i < v.staged_paths.len() {
                                                        v.staged_paths.remove(i);
                                                        cx.notify();
                                                    }
                                                    cx.stop_propagation();
                                                }))
                                                .child(ui_style::glyph(Glyph::Close, 9., t.muted)),
                                        )
                                })),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .id("hub-pick-files")
                                    .h(px(26.))
                                    .px(px(10.))
                                    .rounded(px(radii.control))
                                    .border_1()
                                    .border_color(divider_rgba)
                                    .bg(rgb(t.raised))
                                    .cursor_pointer()
                                    .hover(|d| d.bg(ui_style::surface(t, t.hover)))
                                    .flex()
                                    .items_center()
                                    .text_size(px(11.5))
                                    .text_color(rgb(t.text))
                                    .on_click(cx.listener(|v, _, _, cx| {
                                        v.pick_files_to_send(false, cx);
                                        cx.stop_propagation();
                                    }))
                                    .child(fm_settings::localization::tr("选择文件")),
                            )
                            .child(
                                div()
                                    .id("hub-pick-folders")
                                    .h(px(26.))
                                    .px(px(10.))
                                    .rounded(px(radii.control))
                                    .border_1()
                                    .border_color(divider_rgba)
                                    .bg(rgb(t.raised))
                                    .cursor_pointer()
                                    .hover(|d| d.bg(ui_style::surface(t, t.hover)))
                                    .flex()
                                    .items_center()
                                    .text_size(px(11.5))
                                    .text_color(rgb(t.text))
                                    .on_click(cx.listener(|v, _, _, cx| {
                                        v.pick_files_to_send(true, cx);
                                        cx.stop_propagation();
                                    }))
                                    .child(fm_settings::localization::tr("选择文件夹")),
                            )
                            .when(staged_count > 0, |d| {
                                let staged_send = self.staged_paths.clone();
                                d.child(
                                    div()
                                        .id("hub-send-staged-now")
                                        .h(px(26.))
                                        .px(px(11.))
                                        .rounded(px(radii.control))
                                        .bg(rgb(t.accent))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(t.on_accent))
                                        .on_click(cx.listener(move |v, _, _, cx| {
                                            v.dispatch_send(
                                                staged_send.clone(),
                                                targets_send.clone(),
                                                cx,
                                            );
                                            cx.stop_propagation();
                                        }))
                                        .child(fm_settings::localization::tr("立即发送")),
                                )
                                .child(
                                    div()
                                        .id("hub-clear-staged")
                                        .h(px(26.))
                                        .px(px(7.))
                                        .rounded(px(radii.control))
                                        .cursor_pointer()
                                        .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                                        .flex()
                                        .items_center()
                                        .text_size(px(11.))
                                        .text_color(rgb(t.muted))
                                        .on_click(cx.listener(|v, _, _, cx| {
                                            v.staged_paths.clear();
                                            cx.notify();
                                            cx.stop_propagation();
                                        }))
                                        .child(fm_settings::localization::tr("清空")),
                                )
                            }),
                    ),
            );

        // ── Unified Device & Server List (LAN + WebDAV + SFTP + Offline Saved IPs) ──
        let default_key = tp.default_target_peer_id.clone();
        let fallback_default_key = effective_targets.first().map(|x| x.key());
        let mut device_rows: Vec<AnyElement> = Vec::new();

        // 1. Discovered LAN peers
        for (idx, peer) in self.snapshot.nearby_peers().enumerate() {
            let key = peer.id.clone();
            let is_checked = self.selected_target_ids.contains(&key);
            let is_default = default_key.as_deref() == Some(key.as_str())
                || (default_key.is_none()
                    && self.selected_target_ids.is_empty()
                    && fallback_default_key.as_deref() == Some(key.as_str()));
            let is_fm = peer.protocol == ProtocolKind::FilesMateLan;
            let tint = if is_fm {
                0x10b981
            } else {
                0xf59e0b
            };
            let key_toggle = key.clone();
            let key_def = key.clone();
            let pid_browse = peer.id.clone();
            let t_tip = t.clone();

            device_rows.push(
                self.render_unified_device_row(
                    ("hub-lan-peer", idx),
                    is_checked,
                    is_default,
                    peer.online,
                    device_glyph(peer.device_kind, peer.protocol),
                    tint,
                    peer.alias.clone(),
                    if is_fm { "FilesMate" } else { "LocalSend" },
                    format!("{}:{}", peer.ip, peer.localsend_port),
                    t,
                    radii,
                    divider_rgba,
                    cx.listener(move |v, _, _, cx| {
                        v.toggle_select_target(&key_toggle, cx);
                        cx.stop_propagation();
                    }),
                    (!is_default && peer.online).then(|| {
                        div()
                            .id(("hub-lan-def", idx))
                            .px(px(6.))
                            .py(px(2.))
                            .rounded(px(5.))
                            .cursor_pointer()
                            .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                            .text_size(px(10.5))
                            .text_color(rgb(t.muted))
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.set_default_target(key_def.clone(), cx);
                                cx.stop_propagation();
                            }))
                            .child(fm_settings::localization::tr("设为默认"))
                            .into_any_element()
                    }),
                    (is_fm && peer.online).then(|| {
                        div()
                            .id(("hub-lan-browse", idx))
                            .size(px(26.))
                            .rounded(px(radii.control - 1.))
                            .cursor_pointer()
                            .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                            .flex()
                            .items_center()
                            .justify_center()
                            .tooltip(move |_, cx| {
                                cx.new(|_| ui_style::Hint {
                                    text: fm_settings::localization::tr("在右侧远端面板中浏览文件").into(),
                                    theme: t_tip.clone(),
                                })
                                .into()
                            })
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.open_peer_in_main_drawer(pid_browse.clone(), cx);
                                cx.stop_propagation();
                            }))
                            .child(ui_style::glyph(Glyph::OpenPane, 13., t.accent))
                            .into_any_element()
                    }),
                    None,
                ),
            );
        }

        // 2. Unified WebDAV servers (treated seamlessly as devices!)
        for (idx, srv) in tp.webdav_servers.iter().enumerate() {
            let key = format!("webdav:{}", srv.id);
            let is_checked = self.selected_target_ids.contains(&key);
            let is_default = default_key.as_deref() == Some(key.as_str())
                || (default_key.is_none()
                    && self.selected_target_ids.is_empty()
                    && fallback_default_key.as_deref() == Some(key.as_str()));
            let key_toggle = key.clone();
            let key_def = key.clone();
            let sid_browse = srv.id.clone();
            let sid_del = srv.id.clone();
            let srv_edit = srv.clone();
            let t_tip = t.clone();
            let t_tip_edit = t.clone();

            device_rows.push(
                self.render_unified_device_row(
                    ("hub-dav-dev", idx),
                    is_checked,
                    is_default,
                    true,
                    Glyph::Files,
                    0x3b82f6,
                    srv.label.clone(),
                    "WebDAV",
                    srv.url.clone(),
                    t,
                    radii,
                    divider_rgba,
                    cx.listener(move |v, _, _, cx| {
                        v.toggle_select_target(&key_toggle, cx);
                        cx.stop_propagation();
                    }),
                    (!is_default).then(|| {
                        div()
                            .id(("hub-dav-def", idx))
                            .px(px(6.))
                            .py(px(2.))
                            .rounded(px(5.))
                            .cursor_pointer()
                            .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                            .text_size(px(10.5))
                            .text_color(rgb(t.muted))
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.set_default_target(key_def.clone(), cx);
                                cx.stop_propagation();
                            }))
                            .child(fm_settings::localization::tr("设为默认"))
                            .into_any_element()
                    }),
                    Some(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.))
                            .child(
                                div()
                                    .id(("hub-dav-edit", idx))
                                    .size(px(24.))
                                    .rounded(px(radii.control - 1.5))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .tooltip(move |_, cx| {
                                        cx.new(|_| ui_style::Hint {
                                            text: fm_settings::localization::tr("编辑 WebDAV 配置").into(),
                                            theme: t_tip_edit.clone(),
                                        })
                                        .into()
                                    })
                                    .on_click(cx.listener(move |v, _, _, cx| {
                                        v.start_edit_webdav(&srv_edit, cx);
                                        cx.stop_propagation();
                                    }))
                                    .child(ui_style::glyph(Glyph::Rename, 11.5, t.muted)),
                            )
                            .child(
                                div()
                                    .id(("hub-dav-browse", idx))
                                    .size(px(24.))
                                    .rounded(px(radii.control - 1.5))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .tooltip(move |_, cx| {
                                        cx.new(|_| ui_style::Hint {
                                            text: fm_settings::localization::tr("在右侧远端面板中浏览 WebDAV").into(),
                                            theme: t_tip.clone(),
                                        })
                                        .into()
                                    })
                                    .on_click(cx.listener(move |v, _, _, cx| {
                                        v.open_webdav_in_main_drawer(sid_browse.clone(), cx);
                                        cx.stop_propagation();
                                    }))
                                    .child(ui_style::glyph(Glyph::OpenPane, 12.5, 0x3b82f6)),
                            )
                            .into_any_element(),
                    ),
                    Some(
                        div()
                            .id(("hub-dav-del", idx))
                            .size(px(22.))
                            .rounded(px(5.))
                            .cursor_pointer()
                            .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_click(cx.listener(move |v, _, _, cx| {
                                let _ = v.owner.update(cx, |b, cx| {
                                    b.preferences.update(cx, |st, cx| {
                                        st.change(
                                            |p| p.transfer.webdav_servers.retain(|s| s.id != sid_del),
                                            cx,
                                        );
                                    });
                                    b.sync_transfer_preferences(cx);
                                });
                                cx.stop_propagation();
                            }))
                            .child(ui_style::glyph(Glyph::Close, 10., t.muted))
                            .into_any_element(),
                    ),
                ),
            );
        }

        // 3. Unified SFTP servers
        for (idx, srv) in tp.sftp_servers.iter().enumerate() {
            let key = format!("sftp:{}", srv.id);
            let is_checked = self.selected_target_ids.contains(&key);
            let is_default = default_key.as_deref() == Some(key.as_str())
                || (default_key.is_none()
                    && self.selected_target_ids.is_empty()
                    && fallback_default_key.as_deref() == Some(key.as_str()));
            let key_toggle = key.clone();
            let key_def = key.clone();
            let sid_browse = srv.id.clone();
            let sid_del = srv.id.clone();
            let srv_edit = srv.clone();
            let t_tip = t.clone();
            let t_tip_edit = t.clone();

            device_rows.push(
                self.render_unified_device_row(
                    ("hub-sftp-dev", idx),
                    is_checked,
                    is_default,
                    true,
                    Glyph::Files,
                    0x8b5cf6,
                    srv.label.clone(),
                    "SFTP",
                    format!("{}@{}:{}", srv.username, srv.host, srv.port),
                    t,
                    radii,
                    divider_rgba,
                    cx.listener(move |v, _, _, cx| {
                        v.toggle_select_target(&key_toggle, cx);
                        cx.stop_propagation();
                    }),
                    (!is_default).then(|| {
                        div()
                            .id(("hub-sftp-def", idx))
                            .px(px(6.))
                            .py(px(2.))
                            .rounded(px(5.))
                            .cursor_pointer()
                            .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                            .text_size(px(10.5))
                            .text_color(rgb(t.muted))
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.set_default_target(key_def.clone(), cx);
                                cx.stop_propagation();
                            }))
                            .child(fm_settings::localization::tr("设为默认"))
                            .into_any_element()
                    }),
                    Some(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.))
                            .child(
                                div()
                                    .id(("hub-sftp-edit", idx))
                                    .size(px(24.))
                                    .rounded(px(radii.control - 1.5))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .tooltip(move |_, cx| {
                                        cx.new(|_| ui_style::Hint {
                                            text: fm_settings::localization::tr("编辑 SFTP 配置").into(),
                                            theme: t_tip_edit.clone(),
                                        })
                                        .into()
                                    })
                                    .on_click(cx.listener(move |v, _, _, cx| {
                                        v.start_edit_sftp(&srv_edit, cx);
                                        cx.stop_propagation();
                                    }))
                                    .child(ui_style::glyph(Glyph::Rename, 11.5, t.muted)),
                            )
                            .child(
                                div()
                                    .id(("hub-sftp-browse", idx))
                                    .size(px(24.))
                                    .rounded(px(radii.control - 1.5))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .tooltip(move |_, cx| {
                                        cx.new(|_| ui_style::Hint {
                                            text: fm_settings::localization::tr("在右侧远端面板中浏览 SFTP").into(),
                                            theme: t_tip.clone(),
                                        })
                                        .into()
                                    })
                                    .on_click(cx.listener(move |v, _, _, cx| {
                                        v.open_sftp_in_main_drawer(sid_browse.clone(), cx);
                                        cx.stop_propagation();
                                    }))
                                    .child(ui_style::glyph(Glyph::OpenPane, 12.5, 0x8b5cf6)),
                            )
                            .into_any_element(),
                    ),
                    Some(
                        div()
                            .id(("hub-sftp-del", idx))
                            .size(px(22.))
                            .rounded(px(5.))
                            .cursor_pointer()
                            .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_click(cx.listener(move |v, _, _, cx| {
                                let _ = v.owner.update(cx, |b, cx| {
                                    b.preferences.update(cx, |st, cx| {
                                        st.change(
                                            |p| p.transfer.sftp_servers.retain(|s| s.id != sid_del),
                                            cx,
                                        );
                                    });
                                    b.sync_transfer_preferences(cx);
                                });
                                cx.stop_propagation();
                            }))
                            .child(ui_style::glyph(Glyph::Close, 10., t.muted))
                            .into_any_element(),
                    ),
                ),
            );
        }

        // 4. Offline saved manual IPs (auto-probed periodically)
        for (idx, addr) in tp.saved_manual_peers.iter().enumerate() {
            let ip_part = addr.split(':').next().unwrap_or(addr.as_str());
            if self
                .snapshot
                .peers
                .iter()
                .any(|p| p.ip.eq_ignore_ascii_case(ip_part))
            {
                continue;
            }
            let addr_rm = addr.clone();
            device_rows.push(
                div()
                    .id(("hub-saved-ip", idx))
                    .w_full()
                    .h(px(36.))
                    .px(px(10.))
                    .rounded(px(radii.control))
                    .border_1()
                    .border_color(divider_rgba)
                    .bg(rgb(t.panel))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(ui_style::glyph(Glyph::DesktopPc, 12.5, t.muted))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.5))
                            .text_color(rgb(t.muted))
                            .child(fm_settings::localization::format("{addr} · 等待上线", &[("addr", addr.to_string())])),
                    )
                    .child(
                        div()
                            .id(("hub-saved-ip-del", idx))
                            .size(px(22.))
                            .rounded(px(5.))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                            .on_click(cx.listener(move |v, _, _, cx| {
                                let _ = v.owner.update(cx, |b, cx| {
                                    b.preferences.update(cx, |st, cx| {
                                        st.change(
                                            |p| {
                                                p.transfer
                                                    .saved_manual_peers
                                                    .retain(|a| a != &addr_rm)
                                            },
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

        // In-progress transfers remain actionable here. History is in the main window.
        let task_cards = self.render_compact_tasks(t, radii, divider_rgba, cx);

        div()
            .id("hub-send-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(12.))
            .py(px(10.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(drop_card)
            // Unified devices section
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .w_full()
                            .px(px(2.))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(t.muted))
                                    .child(fm_settings::localization::format("设备与服务器 · {}", &[("0", (device_rows.len()).to_string())])),
                            )
                            .child(
                                div()
                                    .id("hub-inline-add-link")
                                    .px(px(6.))
                                    .py(px(2.))
                                    .rounded(px(5.))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                                    .flex()
                                    .items_center()
                                    .gap(px(3.))
                                    .text_size(px(11.))
                                    .text_color(rgb(t.accent))
                                    .on_click(cx.listener(|v, _, _, cx| {
                                        v.open_add_device_form(AddDeviceKind::WebDav, cx);
                                        cx.stop_propagation();
                                    }))
                                    .child(ui_style::glyph(Glyph::Add, 10., t.accent))
                                    .child(fm_settings::localization::tr("添加 IP / 服务器")),
                            ),
                    )
                    .when(device_rows.is_empty(), |d| {
                        d.child(
                            div()
                                .w_full()
                                .px(px(12.))
                                .py(px(12.))
                                .rounded(px(radii.control))
                                .border_1()
                                .border_color(divider_rgba)
                                .bg(rgb(t.panel))
                                .text_center()
                                .text_size(px(11.5))
                                .text_color(rgb(t.muted))
                                .child(fm_settings::localization::tr("未发现附近设备 · 可点右上角「+」添加固定 IP、WebDAV 或 SFTP，或切换「扫码」发给手机")),
                        )
                    })
                    .children(device_rows),
            )
            .child(div().w_full().flex().flex_col().gap(px(5.))
                .child(div().w_full().flex().items_center().justify_end()
                    .when(!task_cards.is_empty(), |row| row.child(div().flex_1()
                        .text_size(px(11.)).text_color(rgb(t.muted)).child(fm_settings::localization::tr("正在传输"))))
                    .child(div().id("hub-open-history").px(px(6.)).py(px(1.5)).rounded(px(4.))
                        .cursor_pointer().hover(|style| style.bg(ui_style::surface(t, t.hover)))
                        .text_size(px(10.5)).text_color(rgb(t.accent))
                        .on_click(cx.listener(|hub, _, _, cx| {
                            hub.open_operation_history(cx);
                            cx.stop_propagation();
                        }))
                        .child(fm_settings::localization::tr("操作记录"))))
                .children(task_cards))
            .into_any_element()
    }

    fn toggle_select_target(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(pos) = self.selected_target_ids.iter().position(|x| x == key) {
            self.selected_target_ids.remove(pos);
        } else {
            self.selected_target_ids.push(key.to_owned());
        }
        self.folder_picker = None;
        cx.notify();
    }

    fn set_default_target(&mut self, key: String, cx: &mut Context<Self>) {
        let _ = self.owner.update(cx, |b, cx| {
            b.preferences.update(cx, |st, cx| {
                st.change(|p| p.transfer.default_target_peer_id = Some(key.clone()), cx);
            });
        });
        self.set_notice(fm_settings::localization::tr("已设为默认目标").into(), false, cx);
    }

    #[allow(clippy::too_many_arguments)]
    fn render_unified_device_row(
        &self,
        id: (&'static str, usize),
        is_checked: bool,
        is_default: bool,
        online: bool,
        icon: Glyph,
        tint: u32,
        name: String,
        proto_tag: &'static str,
        subtitle: String,
        t: &ThemeSnapshot,
        radii: ui_style::CornerRadii,
        divider_rgba: Rgba,
        on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        default_action: Option<AnyElement>,
        browse_action: Option<AnyElement>,
        remove_action: Option<AnyElement>,
    ) -> AnyElement {
        div()
            .id(id)
            .w_full()
            .px(px(9.))
            .py(px(7.))
            .rounded(px(radii.control))
            .border_1()
            .border_color(if is_checked {
                Hsla::from(rgba((t.accent << 8) | 0x60))
            } else {
                Hsla::from(divider_rgba)
            })
            .bg(if is_checked {
                Hsla::from(rgba((t.accent << 8) | 0x12))
            } else {
                Hsla::from(rgb(t.panel))
            })
            .flex()
            .items_center()
            .gap(px(8.))
            .cursor_pointer()
            .hover(|s| s.border_color(rgba((t.accent << 8) | 0x68)))
            .on_click(on_toggle)
            // Compact check circle
            .child(
                div()
                    .size(px(16.))
                    .flex_none()
                    .rounded_full()
                    .border_1()
                    .border_color(if is_checked {
                        Hsla::from(rgb(t.accent))
                    } else {
                        Hsla::from(divider_rgba)
                    })
                    .bg(if is_checked {
                        Hsla::from(rgb(t.accent))
                    } else {
                        Hsla::from(rgb(t.canvas))
                    })
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(is_checked, |d| {
                        d.child(ui_style::glyph(Glyph::Check, 9.5, t.on_accent))
                    }),
            )
            // Clean soft-tinted icon badge (no crosshair/globe!)
            .child(
                div()
                    .relative()
                    .size(px(28.))
                    .flex_none()
                    .rounded(px(7.))
                    .bg(rgba((tint << 8) | 0x1a))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(ui_style::glyph(icon, 14., tint))
                    .when(online, |d| {
                        d.child(
                            div()
                                .absolute()
                                .right(px(-1.))
                                .bottom(px(-1.))
                                .size(px(6.5))
                                .rounded_full()
                                .bg(rgb(tint)),
                        )
                    }),
            )
            // Name + protocol tag + address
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
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(t.text))
                                    .child(name),
                            )
                            .when(is_default, |d| {
                                d.child(
                                    div()
                                        .px(px(4.5))
                                        .py(px(0.5))
                                        .rounded(px(4.))
                                        .bg(rgba((t.accent << 8) | 0x1c))
                                        .text_size(px(9.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(t.accent))
                                        .child(fm_settings::localization::tr("默认")),
                                )
                            }),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(10.5))
                            .text_color(rgb(t.muted))
                            .child(format!("{proto_tag} · {subtitle}")),
                    ),
            )
            .children(default_action)
            .children(browse_action)
            .children(remove_action)
            .into_any_element()
    }

    fn render_add_device_page(
        &self,
        t: &ThemeSnapshot,
        radii: ui_style::CornerRadii,
        divider_rgba: Rgba,
        divider_u32: u32,
        tp: &fm_settings::transfer::TransferPreferences,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_edit = self.editing_server_id.is_some();
        let page_title = if is_edit {
            match self.add_kind {
                AddDeviceKind::WebDav => fm_settings::localization::tr("编辑 WebDAV 服务器"),
                AddDeviceKind::Sftp => fm_settings::localization::tr("编辑 SFTP 服务器"),
                AddDeviceKind::FixedIp => fm_settings::localization::tr("添加固定 IP 设备"),
            }
        } else {
            fm_settings::localization::tr("添加设备或服务器")
        };

        let field_box = |label: &'static str, hint: Option<&'static str>, control: AnyElement| {
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_size(px(11.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(t.text))
                                .child(label),
                        )
                        .when_some(hint, |d, h| {
                            d.child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(rgb(t.muted))
                                    .child(h),
                            )
                        }),
                )
                .child(control)
        };

        let mode_pill =
            |id: &'static str, kind: AddDeviceKind, label: &'static str, cx: &mut Context<Self>| {
                let active = self.add_kind == kind;
                div()
                    .id(id)
                    .flex_1()
                    .h(px(26.))
                    .rounded(px((radii.control - 1.5).max(5.)))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(active, |d| {
                        d.bg(rgb(t.panel))
                            .shadow(vec![ui_style::elevation::control(t)])
                    })
                    .when(!active, |d| d.hover(|s| s.bg(ui_style::surface(t, t.hover))))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.set_add_kind(kind, cx);
                        cx.stop_propagation();
                    }))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(if active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(rgb(if active { t.text } else { t.muted }))
                            .child(label),
                    )
            };

        let form_body = match self.add_kind {
            AddDeviceKind::FixedIp => {
                let saved_ips = tp.saved_manual_peers.clone();
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(field_box(
                        fm_settings::localization::tr("目标设备 IP 地址"),
                        Some(fm_settings::localization::tr("默认端口 53317")),
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(self.manual_ip_input.clone()),
                            )
                            .child(
                                div()
                                    .id("hub-add-ip-btn")
                                    .h(px(28.))
                                    .px(px(12.))
                                    .rounded(px(radii.control))
                                    .bg(rgb(t.accent))
                                    .flex()
                                    .items_center()
                                    .text_size(px(11.5))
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
                                    .child(if self.manual_busy {
                                        fm_settings::localization::tr("探测中…")
                                    } else {
                                        fm_settings::localization::tr("探测并添加")
                                    }),
                            )
                            .into_any_element(),
                    ))
                    .when_some(self.manual_error.clone(), |d, err| {
                        d.child(
                            div()
                                .w_full()
                                .px(px(10.))
                                .py(px(7.))
                                .rounded(px(radii.control))
                                .bg(rgba((0xef4444 << 8) | 0x14))
                                .text_size(px(11.))
                                .text_color(rgb(0xef4444))
                                .child(err),
                        )
                    })
                    .child(
                        div()
                            .w_full()
                            .p(px(10.))
                            .rounded(px(radii.control))
                            .bg(rgb(t.canvas))
                            .border_1()
                            .border_color(divider_rgba)
                            .flex()
                            .items_start()
                            .gap(px(7.))
                            .child(ui_style::glyph(Glyph::Info, 12.5, t.accent))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(11.))
                                    .text_color(rgb(t.muted))
                                    .child(fm_settings::localization::tr("适用于公司内网、跨网段或 Tailscale / ZeroTier 等拦截局域网广播的场景，保存后会自动记忆并持续探测。")),
                            ),
                    )
                    .when(!saved_ips.is_empty(), |d| {
                        d.child(
                            div()
                                .w_full()
                                .flex()
                                .flex_col()
                                .gap(px(5.))
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(t.muted))
                                        .child(fm_settings::localization::format("已记忆的固定 IP · {}", &[("0", (saved_ips.len()).to_string())])),
                                )
                                .children(saved_ips.into_iter().enumerate().map(|(i, addr)| {
                                    let addr_rm = addr.clone();
                                    div()
                                        .id(("hub-form-saved-ip", i))
                                        .w_full()
                                        .h(px(30.))
                                        .px(px(9.))
                                        .rounded(px(radii.control))
                                        .bg(rgb(t.canvas))
                                        .border_1()
                                        .border_color(divider_rgba)
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(8.))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(6.))
                                                .child(ui_style::glyph(Glyph::DesktopPc, 11.5, t.muted))
                                                .child(
                                                    div()
                                                        .font_family("Consolas")
                                                        .text_size(px(11.5))
                                                        .text_color(rgb(t.text))
                                                        .child(addr),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .id(("hub-form-saved-ip-rm", i))
                                                .size(px(20.))
                                                .rounded(px(4.))
                                                .cursor_pointer()
                                                .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .on_click(cx.listener(move |v, _, _, cx| {
                                                    let _ = v.owner.update(cx, |b, cx| {
                                                        b.preferences.update(cx, |st, cx| {
                                                            st.change(
                                                                |p| {
                                                                    p.transfer
                                                                        .saved_manual_peers
                                                                        .retain(|a| a != &addr_rm)
                                                                },
                                                                cx,
                                                            );
                                                        });
                                                        b.sync_transfer_preferences(cx);
                                                    });
                                                    cx.stop_propagation();
                                                }))
                                                .child(ui_style::glyph(Glyph::Close, 9.5, t.muted)),
                                        )
                                })),
                        )
                    })
                    .into_any_element()
            }
            AddDeviceKind::WebDav => {
                let allow_http = self.srv_allow_http;
                let allow_self = self.srv_allow_self_tls;
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(11.))
                    .child(field_box(
                        fm_settings::localization::tr("显示名称"),
                        Some(fm_settings::localization::tr("自定义备注")),
                        self.srv_label.clone().into_any_element(),
                    ))
                    .child(field_box(
                        fm_settings::localization::tr("WebDAV 地址"),
                        Some(fm_settings::localization::tr("群晖 / 飞牛 / Alist / Nextcloud")),
                        self.srv_host.clone().into_any_element(),
                    ))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_start()
                            .gap(px(8.))
                            .child(div().flex_1().min_w_0().child(field_box(
                                fm_settings::localization::tr("用户名"),
                                Some(fm_settings::localization::tr("选填")),
                                self.srv_user.clone().into_any_element(),
                            )))
                            .child(div().flex_1().min_w_0().child(field_box(
                                fm_settings::localization::tr("密码"),
                                Some(fm_settings::localization::tr("DPAPI 加密")),
                                self.srv_secret.clone().into_any_element(),
                            ))),
                    )
                    // Native toggle switches for TLS / LAN HTTP options
                    .child(
                        div()
                            .w_full()
                            .rounded(px(radii.control))
                            .border_1()
                            .border_color(divider_rgba)
                            .bg(rgb(t.canvas))
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .id("hub-srv-http")
                                    .w_full()
                                    .px(px(10.))
                                    .py(px(8.))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(10.))
                                    .on_click(cx.listener(|v, _, _, cx| {
                                        v.srv_allow_http = !v.srv_allow_http;
                                        cx.notify();
                                        cx.stop_propagation();
                                    }))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .child(
                                                div()
                                                    .text_size(px(11.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(rgb(t.text))
                                                    .child(fm_settings::localization::tr("允许局域网 HTTP")),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(10.))
                                                    .text_color(rgb(t.muted))
                                                    .child(fm_settings::localization::tr("适用于内网未启用 HTTPS 的 NAS / Alist")),
                                            ),
                                    )
                                    .child(ui_style::toggle::track(
                                        0x5744_0001,
                                        allow_http,
                                        true,
                                        [32., 18., 12., 3.],
                                        t,
                                    )),
                            )
                            .child(div().w_full().h(px(1.)).bg(divider_rgba))
                            .child(
                                div()
                                    .id("hub-srv-self-tls")
                                    .w_full()
                                    .px(px(10.))
                                    .py(px(8.))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(10.))
                                    .on_click(cx.listener(|v, _, _, cx| {
                                        v.srv_allow_self_tls = !v.srv_allow_self_tls;
                                        cx.notify();
                                        cx.stop_propagation();
                                    }))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .child(
                                                div()
                                                    .text_size(px(11.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(rgb(t.text))
                                                    .child(fm_settings::localization::tr("信任自签名证书")),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(10.))
                                                    .text_color(rgb(t.muted))
                                                    .child(fm_settings::localization::tr("允许自建 HTTPS 服务使用自签 TLS 证书")),
                                            ),
                                    )
                                    .child(ui_style::toggle::track(
                                        0x5744_0002,
                                        allow_self,
                                        true,
                                        [32., 18., 12., 3.],
                                        t,
                                    )),
                            ),
                    )
                    .into_any_element()
            }
            AddDeviceKind::Sftp => div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(11.))
                .child(field_box(
                    fm_settings::localization::tr("显示名称"),
                    Some(fm_settings::localization::tr("自定义备注")),
                    self.srv_label.clone().into_any_element(),
                ))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_start()
                        .gap(px(8.))
                        .child(div().flex_1().min_w_0().child(field_box(
                            fm_settings::localization::tr("主机地址"),
                            Some(fm_settings::localization::tr("IP 或域名")),
                            self.srv_host.clone().into_any_element(),
                        )))
                        .child(div().w(px(76.)).flex_none().child(field_box(
                            fm_settings::localization::tr("端口"),
                            None,
                            self.srv_port.clone().into_any_element(),
                        ))),
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_start()
                        .gap(px(8.))
                        .child(div().flex_1().min_w_0().child(field_box(
                            fm_settings::localization::tr("用户名"),
                            None,
                            self.srv_user.clone().into_any_element(),
                        )))
                        .child(div().flex_1().min_w_0().child(field_box(
                            fm_settings::localization::tr("默认远程目录"),
                            None,
                            self.srv_dir.clone().into_any_element(),
                        ))),
                )
                .child(field_box(
                    fm_settings::localization::tr("SSH 私钥文件"),
                    Some(fm_settings::localization::tr("选填 · 留空使用 ssh-agent")),
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(div().flex_1().min_w_0().child(self.srv_secret.clone()))
                        .child(
                            div()
                                .id("hub-sftp-pick-key")
                                .h(px(28.))
                                .px(px(10.))
                                .rounded(px(radii.control))
                                .border_1()
                                .border_color(divider_rgba)
                                .bg(rgb(t.raised))
                                .cursor_pointer()
                                .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                                .flex()
                                .items_center()
                                .text_size(px(11.))
                                .text_color(rgb(t.text))
                                .on_click(cx.listener(|v, _, _, cx| {
                                    v.pick_sftp_key_file(cx);
                                    cx.stop_propagation();
                                }))
                                .child(fm_settings::localization::tr("浏览…")),
                        )
                        .into_any_element(),
                ))
                .child(
                    div()
                        .w_full()
                        .px(px(9.))
                        .py(px(6.))
                        .rounded(px(radii.control))
                        .bg(rgb(t.canvas))
                        .border_1()
                        .border_color(divider_rgba)
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(ui_style::glyph(Glyph::Shield, 11.5, t.accent))
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(rgb(t.muted))
                                .child(fm_settings::localization::tr("调用 Windows 内置 OpenSSH 客户端，免密密钥直连")),
                        ),
                )
                .into_any_element(),
        };

        let server_footer = (self.add_kind != AddDeviceKind::FixedIp).then(|| {
            let testing = self.srv_test_busy;
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(8.))
                .when_some(self.srv_test_result.clone(), |d, (ok, msg)| {
                    let tint = if ok { 0x10b981 } else { 0xef4444 };
                    d.child(
                        div()
                            .w_full()
                            .px(px(10.))
                            .py(px(7.))
                            .rounded(px(radii.control))
                            .bg(rgba((tint << 8) | 0x16))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(ui_style::glyph(
                                if ok { Glyph::Check } else { Glyph::Info },
                                11.5,
                                tint,
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(11.))
                                    .text_color(rgb(tint))
                                    .child(msg),
                            ),
                    )
                })
                .when_some(self.srv_error.clone(), |d, err| {
                    d.child(
                        div()
                            .w_full()
                            .px(px(10.))
                            .py(px(7.))
                            .rounded(px(radii.control))
                            .bg(rgba((0xef4444 << 8) | 0x14))
                            .text_size(px(11.))
                            .text_color(rgb(0xef4444))
                            .child(err),
                    )
                })
                .child(
                    div()
                        .w_full()
                        .pt(px(4.))
                        .border_t_1()
                        .border_color(divider_rgba)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            div()
                                .id("hub-srv-test")
                                .h(px(28.))
                                .px(px(11.))
                                .rounded(px(radii.control))
                                .border_1()
                                .border_color(rgb(divider_u32))
                                .bg(rgb(t.raised))
                                .flex()
                                .items_center()
                                .gap(px(5.))
                                .text_size(px(11.5))
                                .text_color(rgb(if testing { t.muted } else { t.text }))
                                .when(!testing, |d| {
                                    d.cursor_pointer()
                                        .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                                        .on_click(cx.listener(|v, _, _, cx| {
                                            v.test_inline_server(cx);
                                            cx.stop_propagation();
                                        }))
                                })
                                .child(ui_style::glyph(
                                    Glyph::Link,
                                    11.5,
                                    if testing { t.muted } else { t.accent },
                                ))
                                .child(if testing { fm_settings::localization::tr("测试中…") } else { fm_settings::localization::tr("测试连接") }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .id("hub-srv-cancel")
                                        .h(px(28.))
                                        .px(px(12.))
                                        .rounded(px(radii.control))
                                        .border_1()
                                        .border_color(rgb(divider_u32))
                                        .cursor_pointer()
                                        .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                                        .flex()
                                        .items_center()
                                        .text_size(px(11.5))
                                        .text_color(rgb(t.muted))
                                        .on_click(cx.listener(|v, _, _, cx| {
                                            v.close_add_form(cx);
                                            cx.stop_propagation();
                                        }))
                                        .child(fm_settings::localization::tr("取消")),
                                )
                                .child(
                                    div()
                                        .id("hub-srv-save")
                                        .h(px(28.))
                                        .px(px(14.))
                                        .rounded(px(radii.control))
                                        .bg(rgb(t.accent))
                                        .cursor_pointer()
                                        .hover(|s| s.opacity(0.92))
                                        .flex()
                                        .items_center()
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(t.on_accent))
                                        .on_click(cx.listener(|v, _, _, cx| {
                                            v.save_inline_server(cx);
                                            cx.stop_propagation();
                                        }))
                                        .child(if is_edit { fm_settings::localization::tr("保存修改") } else { fm_settings::localization::tr("保存设备") }),
                                ),
                        ),
                )
        });

        div()
            .id("hub-add-page-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(12.))
            .py(px(10.))
            .flex()
            .flex_col()
            .gap(px(10.))
            // Sub-view top navigation bar ("← 返回" + clear page title)
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .id("hub-add-back")
                            .h(px(26.))
                            .px(px(8.))
                            .rounded(px(radii.control))
                            .cursor_pointer()
                            .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.close_add_form(cx);
                                cx.stop_propagation();
                            }))
                            .child(ui_style::glyph(Glyph::Back, 11.5, t.text))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(t.text))
                                    .child(fm_settings::localization::tr("返回")),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(t.text))
                            .child(page_title),
                    )
                    .child(div().w(px(48.))),
            )
            // Main spacious card
            .child(
                div()
                    .w_full()
                    .p(px(14.))
                    .rounded(px(radii.surface))
                    .border_1()
                    .border_color(divider_rgba)
                    .bg(rgb(t.panel))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .when(!is_edit, |d| {
                        d.child(
                            div()
                                .w_full()
                                .p(px(3.))
                                .rounded(px(radii.control))
                                .bg(rgb(t.canvas))
                                .border_1()
                                .border_color(divider_rgba)
                                .flex()
                                .items_center()
                                .gap(px(3.))
                                .child(mode_pill(
                                    "hub-add-kind-ip",
                                    AddDeviceKind::FixedIp,
                                    fm_settings::localization::tr("固定 IP"),
                                    cx,
                                ))
                                .child(mode_pill(
                                    "hub-add-kind-dav",
                                    AddDeviceKind::WebDav,
                                    "WebDAV",
                                    cx,
                                ))
                                .child(mode_pill(
                                    "hub-add-kind-sftp",
                                    AddDeviceKind::Sftp,
                                    "SFTP",
                                    cx,
                                )),
                        )
                    })
                    .child(form_body)
                    .children(server_footer),
            )
            .when(!is_edit, |d| {
                use crate::workspace_policy::home::network;
                d.child(
                    div().id("hub-map-network-drive").flex().items_center().gap(px(7.))
                        .w_full().px(px(12.)).py(px(8.)).cursor_pointer()
                        .rounded(px(radii.control)).border_1().border_color(divider_rgba)
                        .text_size(px(11.5)).text_color(rgb(t.accent))
                        .hover(|style| style.bg(ui_style::surface(t, t.hover)))
                        .child(ui_style::glyph(Glyph::Globe, 13., t.accent))
                        .child(network::map_label())
                        .on_click(cx.listener(|view, _, window, cx| {
                            network::open_map_dialog(
                                crate::host_search::native_window_handle(window), view.owner.clone(), cx,
                            );
                            cx.stop_propagation();
                        })),
                )
            })
            .into_any_element()
    }

    fn render_compact_tasks(
        &self,
        t: &ThemeSnapshot,
        radii: ui_style::CornerRadii,
        divider_rgba: Rgba,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        self.snapshot
            .tasks
            .iter()
            .filter(|task| task.is_active())
            .take(4)
            .enumerate()
            .map(|(idx, task)| {
                let tid = task.id.clone();
                let pct = (task.progress_ratio() * 100.0).round() as u32;
                let color = match task.status {
                    TransferStatus::Running => t.accent,

                    _ => 0xf59e0b,
                };
                let subtitle = match task.status {
                    TransferStatus::Running => format!(
                        "{} · {pct}% ({}/{})",
                        format_speed(task.speed_bps),
                        task.completed_files,
                        task.total_files
                    ),
                    TransferStatus::Paused => fm_settings::localization::tr("已暂停").into(),
                    _ => fm_settings::localization::tr("等待对方确认…").into(),
                };
                div()
                    .id(("hub-task-card", idx))
                    .w_full()
                    .px(px(9.))
                    .py(px(7.))
                    .rounded(px(radii.control))
                    .border_1()
                    .border_color(divider_rgba)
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
                                11.5,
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
                            .when(task.cancellation_available(), |d| {
                                d.child(
                                    div()
                                        .id(("hub-task-cancel", idx))
                                        .px(px(5.))
                                        .py(px(1.5))
                                        .rounded(px(4.))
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
                                        .child(fm_settings::localization::tr("取消")),
                                )
                            })
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(3.))
                            .rounded_full()
                            .bg(rgb(t.canvas))
                            .overflow_hidden()
                            .child(div().h_full().w(relative(task.progress_ratio())).bg(rgb(color))),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(rgb(t.muted))
                            .truncate()
                            .child(subtitle),
                    )
                    .into_any_element()
            })
            .collect()
    }

    fn render_qr_tab(
        &self,
        t: &ThemeSnapshot,
        radii: ui_style::CornerRadii,
        divider_rgba: Rgba,
        _divider_u32: u32,
        tp: &fm_settings::transfer::TransferPreferences,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !tp.enabled {
            return div()
                .flex_1()
                .p(px(20.))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.))
                .child(ui_style::glyph(Glyph::QrCode, 26., t.accent))
                .child(
                    div()
                        .text_size(px(13.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(fm_settings::localization::tr("手机扫码免装 App 互传")),
                )
                .child(
                    div()
                        .text_center()
                        .text_size(px(11.5))
                        .text_color(rgb(t.muted))
                        .child(fm_settings::localization::tr("开启传输服务后自动生成局域网二维码，手机扫码即可收发文件。")),
                )
                .child(
                    div()
                        .id("hub-qr-enable")
                        .px(px(16.))
                        .py(px(7.))
                        .rounded(px(radii.control))
                        .bg(rgb(t.accent))
                        .cursor_pointer()
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(t.on_accent))
                        .on_click(cx.listener(|v, _, _, cx| {
                            v.enable_transfer_from_hub(cx);
                            cx.stop_propagation();
                        }))
                        .child(fm_settings::localization::tr("开启并生成二维码")),
                )
                .into_any_element();
        }

        let wd = self.snapshot.web_drop.clone();
        let qr_widget = wd.as_ref().and_then(|s| {
            super::render_qr_canvas(&s.url, 118.0, 8.0, radii.surface, 0x0f172a, Some(divider_rgba), t)
        });

        let url_text = wd
            .as_ref()
            .map(|s| s.url.clone())
            .unwrap_or_else(|| fm_settings::localization::tr("正在生成局域网链接…").into());
        let url_copy = url_text.clone();
        let url_tip = url_text.clone();
        let copied = self.qr_copied;
        let rotating = self.qr_rotating;
        let recv_dir = wd.as_ref().map(|s| s.upload_target_dir.clone());
        let expanded_count = wd.as_ref().map_or(0, |s| s.shared_files.len());
        let expanded_bytes: u64 = wd
            .as_ref()
            .map_or(0, |s| s.shared_files.iter().map(|f| f.size).sum());
        let dl_count = wd.as_ref().map_or(0, |s| s.downloaded_count);
        let ul_count = wd.as_ref().map_or(0, |s| s.uploaded_count);
        let receiving = self.snapshot.tasks.iter().find(|task| task.protocol == ProtocolKind::WebDrop
            && task.direction == TransferDirection::Receive && task.status == TransferStatus::Running);
        let shared_texts = wd
            .as_ref()
            .map(|s| s.shared_texts.clone())
            .unwrap_or_default();

        // Count staged items from "快传" tab that aren't in QR share yet (explicit optional import!)
        let importable_count = self
            .staged_paths
            .iter()
            .filter(|p| (p.is_file() || p.is_dir()) && !self.qr_shared_paths.contains(*p))
            .count();

        let accent = t.accent;
        let t_url_tip = t.clone();
        let t_paste_tip = t.clone();

        let small_chip = |id: &'static str, label: &'static str, icon: Option<Glyph>, tint: u32| {
            div()
                .id(id)
                .h(px(24.))
                .px(px(8.))
                .rounded(px(radii.control - 1.))
                .border_1()
                .border_color(divider_rgba)
                .bg(rgb(t.raised))
                .cursor_pointer()
                .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                .flex()
                .items_center()
                .gap(px(4.))
                .when_some(icon, |d, g| d.child(ui_style::glyph(g, 11., tint)))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(t.text))
                        .child(label),
                )
        };

        div()
            .id("hub-qr-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(12.))
            .py(px(10.))
            .drag_over::<ExternalPaths>(move |s, paths, _, _| {
                if paths.move_transfer().is_none() { s.bg(rgba((accent << 8) | 0x10)) } else { s }
            })
            .drag_over::<ExternalAttachments>(move |s, _, _, _| s.bg(rgba((accent << 8) | 0x10)))
            .drag_over::<FileDrag>(move |s, _, _, _| s.bg(rgba((accent << 8) | 0x10)))
            .on_drop(cx.listener(|v, paths: &ExternalPaths, _, cx| {
                let staged = crate::external_drag::transfer_drop_paths(paths, cx);
                if !staged.is_empty() {
                    v.add_qr_share_files(staged, cx);
                }
                cx.stop_propagation();
            }))
            .on_drop(cx.listener(|v, files: &ExternalAttachments, _, cx| {
                match crate::external_drag::stage_attachments(files) {
                    Ok((staging, paths)) => {
                        files.accept_copy();
                        v.attachment_stagings.push(staging);
                        v.add_qr_share_files(paths, cx);
                    }
                    Err(error) => v.set_notice(error, true, cx),
                }
                cx.stop_propagation();
            }))
            .on_drop(cx.listener(|v, drag: &FileDrag, _, cx| {
                let paths = v
                    .owner
                    .update(cx, |b, _| b.drag_source_paths(drag))
                    .unwrap_or_default();
                v.add_qr_share_files(paths, cx);
                cx.stop_propagation();
            }))
            .flex()
            .flex_col()
            .gap(px(10.))
            // ── Card 1: Compact Side-by-Side QR + Session Controls ───────────────
            .child(if wd.is_some() {
                div()
                    .w_full()
                    .p(px(11.))
                    .rounded(px(radii.surface))
                    .border_1()
                    .border_color(divider_rgba)
                    .bg(rgb(t.panel))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .children(qr_widget)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(7.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(5.))
                                            .child(
                                                div()
                                                    .size(px(6.5))
                                                    .rounded_full()
                                                    .bg(rgb(0x10b981)),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(12.))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(rgb(t.text))
                                                    .child(fm_settings::localization::tr("手机扫码免装互传")),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id("hub-qr-stop")
                                            .px(px(6.))
                                            .py(px(2.))
                                            .rounded(px(5.))
                                            .bg(rgba((0xef4444 << 8) | 0x14))
                                            .cursor_pointer()
                                            .hover(|s| s.bg(rgba((0xef4444 << 8) | 0x22)))
                                            .text_size(px(10.))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(0xef4444))
                                            .on_click(cx.listener(|v, _, _, cx| {
                                                if let Some(svc) = &v.service {
                                                    svc.stop_web_drop();
                                                    v.snapshot = svc.snapshot();
                                                }
                                                v.qr_shared_paths.clear();
                                                cx.notify();
                                                cx.stop_propagation();
                                            }))
                                            .child(fm_settings::localization::tr("停止")),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(rgb(t.muted))
                                    .child(fm_settings::localization::format("已下载 {dl_count} · 已接收 {ul_count}", &[("dl_count", dl_count.to_string()), ("ul_count", ul_count.to_string())]))
                                    .when_some(receiving, |row, task| row.child(div().truncate().child(fm_settings::localization::format("正在接收 {} · {}", &[("0", (task.current_file).to_string()), ("1", (format_bytes(task.transferred_bytes)).to_string())])))),
                            )
                            .child(
                                div()
                                    .id("hub-qr-url-box")
                                    .w_full()
                                    .h(px(26.))
                                    .px(px(8.))
                                    .rounded(px(radii.control - 1.))
                                    .border_1()
                                    .border_color(divider_rgba)
                                    .bg(rgb(t.canvas))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .tooltip(move |_, cx| {
                                        cx.new(|_| ui_style::Hint {
                                            text: fm_settings::localization::format("点击复制：{url_tip}", &[("url_tip", url_tip.to_string())]),
                                            theme: t_url_tip.clone(),
                                        })
                                        .into()
                                    })
                                    .on_click(cx.listener({
                                        let u = url_copy.clone();
                                        move |v, _, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                u.clone(),
                                            ));
                                            v.qr_copied = true;
                                            v.set_notice(fm_settings::localization::tr("已复制局域网访问链接").into(), false, cx);
                                            cx.stop_propagation();
                                        }
                                    }))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .font_family("Consolas")
                                            .text_size(px(10.5))
                                            .text_color(rgb(t.text))
                                            .child(url_text),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(px(5.))
                                    .child(
                                        div()
                                            .id("hub-qr-copy")
                                            .h(px(24.))
                                            .px(px(9.))
                                            .rounded(px(radii.control - 1.))
                                            .bg(rgb(t.accent))
                                            .cursor_pointer()
                                            .hover(|s| s.opacity(0.92))
                                            .flex()
                                            .items_center()
                                            .gap(px(4.))
                                            .text_size(px(11.))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(t.on_accent))
                                            .on_click(cx.listener(move |v, _, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    url_copy.clone(),
                                                ));
                                                v.qr_copied = true;
                                                v.set_notice(
                                                    fm_settings::localization::tr("已复制局域网访问链接").into(),
                                                    false,
                                                    cx,
                                                );
                                                cx.stop_propagation();
                                            }))
                                            .child(if copied { fm_settings::localization::tr("已复制 ✓") } else { fm_settings::localization::tr("复制链接") }),
                                    )
                                    .child(
                                        small_chip(
                                            "hub-qr-rotate",
                                            if rotating { fm_settings::localization::tr("刷新中…") } else { fm_settings::localization::tr("换新码") },
                                            Some(Glyph::Refresh),
                                            t.muted,
                                        )
                                        .on_click(cx.listener(|v, _, _, cx| {
                                            v.rotate_qr_token(cx);
                                            cx.stop_propagation();
                                        })),
                                    )
                                    .child(small_chip("hub-qr-history", fm_settings::localization::tr("操作记录"),
                                        Some(Glyph::History), t.accent).on_click(cx.listener(|hub, _, _, cx| {
                                            hub.open_operation_history(cx);
                                            cx.stop_propagation();
                                        })))
                                    .when_some(recv_dir, |d, dir| {
                                        d.child(
                                            small_chip(
                                                "hub-qr-open-recv",
                                                fm_settings::localization::tr("接收目录"),
                                                Some(Glyph::Folder),
                                                0xd97706,
                                            )
                                            .on_click(cx.listener(move |v, _, _, cx| {
                                                v.open_qr_receive_dir(dir.clone(), cx);
                                                cx.stop_propagation();
                                            })),
                                        )
                                    }),
                            ),
                    )
                    .into_any_element()
            } else {
                div()
                    .w_full()
                    .p(px(18.))
                    .rounded(px(radii.surface))
                    .border_1()
                    .border_color(divider_rgba)
                    .bg(rgb(t.panel))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.))
                    .child(ui_style::glyph(Glyph::QrCode, 24., t.accent))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(t.muted))
                            .child(fm_settings::localization::tr("扫码服务已停止，点击下方重新开启二维码共享")),
                    )
                    .child(
                        div()
                            .id("hub-qr-start-again")
                            .h(px(28.))
                            .px(px(14.))
                            .rounded(px(radii.control))
                            .bg(rgb(t.accent))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(t.on_accent))
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.ensure_qr_started(cx);
                                cx.stop_propagation();
                            }))
                            .child(if self.qr_starting {
                                fm_settings::localization::tr("正在生成二维码…")
                            } else {
                                fm_settings::localization::tr("启动扫码网页")
                            }),
                    )
                    .into_any_element()
            })
            // ── Card 2: Independently Editable Shared File List (PC -> Phone) ────
            .when(wd.is_some(), |d| {
                let file_summary = if expanded_count > 0 {
                    fm_settings::localization::format("{expanded_count} 个文件 · {}", &[("expanded_count", expanded_count.to_string()), ("0", (format_bytes(expanded_bytes)).to_string())])
                } else {
                    fm_settings::localization::tr("独立于快传暂存").into()
                };
                d.child(
                    div()
                        .w_full()
                        .p(px(11.))
                        .rounded(px(radii.surface))
                        .border_1()
                        .border_color(divider_rgba)
                        .bg(rgb(t.panel))
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .child(
                                            div()
                                                .text_size(px(12.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(rgb(t.text))
                                                .child(fm_settings::localization::tr("发给手机的文件")),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.5))
                                                .text_color(rgb(t.muted))
                                                .child(file_summary),
                                        ),
                                )
                                .when(!self.qr_shared_paths.is_empty(), |r| {
                                    r.child(
                                        div()
                                            .id("hub-qr-clear-files")
                                            .px(px(6.))
                                            .py(px(2.))
                                            .rounded(px(5.))
                                            .cursor_pointer()
                                            .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                                            .text_size(px(10.5))
                                            .text_color(rgb(t.muted))
                                            .on_click(cx.listener(|v, _, _, cx| {
                                                v.clear_qr_share_paths(cx);
                                                cx.stop_propagation();
                                            }))
                                            .child(fm_settings::localization::tr("清空")),
                                    )
                                }),
                        )
                        // Quick add toolbar (+ 文件 | + 文件夹 | optional 导入快传暂存)
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    small_chip("hub-qr-add-files", fm_settings::localization::tr("添加文件"), Some(Glyph::Add), t.accent)
                                        .on_click(cx.listener(|v, _, _, cx| {
                                            v.pick_files_to_send(false, cx);
                                            cx.stop_propagation();
                                        })),
                                )
                                .child(
                                    small_chip("hub-qr-add-folders", fm_settings::localization::tr("添加文件夹"), Some(Glyph::Folder), 0xd97706)
                                        .on_click(cx.listener(|v, _, _, cx| {
                                            v.pick_files_to_send(true, cx);
                                            cx.stop_propagation();
                                        })),
                                )
                                .when(importable_count > 0, |r| {
                                    r.child(
                                        div()
                                            .id("hub-qr-import-staged")
                                            .h(px(24.))
                                            .px(px(8.))
                                            .rounded(px(radii.control - 1.))
                                            .bg(rgba((t.accent << 8) | 0x18))
                                            .border_1()
                                            .border_color(rgba((t.accent << 8) | 0x38))
                                            .cursor_pointer()
                                            .hover(|s| s.bg(rgba((t.accent << 8) | 0x26)))
                                            .flex()
                                            .items_center()
                                            .gap(px(4.))
                                            .text_size(px(11.))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(t.accent))
                                            .on_click(cx.listener(|v, _, _, cx| {
                                                v.import_staged_into_qr(cx);
                                                cx.stop_propagation();
                                            }))
                                            .child(fm_settings::localization::format("导入快传暂存 ({importable_count})", &[("importable_count", importable_count.to_string())])),
                                    )
                                }),
                        )
                        // Editable file list or clean dropzone empty well
                        .child(if self.qr_shared_paths.is_empty() {
                            div()
                                .w_full()
                                .px(px(10.))
                                .py(px(12.))
                                .rounded(px(radii.control))
                                .border_1()
                                .border_color(divider_rgba)
                                .bg(rgb(t.canvas))
                                .flex()
                                .items_center()
                                .justify_center()
                                .gap(px(6.))
                                .child(ui_style::glyph(Glyph::Upload, 13., t.muted))
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(rgb(t.muted))
                                        .child(fm_settings::localization::tr("拖入或添加文件 / 文件夹，手机网页自动实时出现")),
                                )
                                .into_any_element()
                        } else {
                            div()
                                .id("hub-qr-file-list")
                                .w_full()
                                .max_h(px(128.))
                                .overflow_y_scroll()
                                .flex()
                                .flex_col()
                                .gap(px(4.))
                                .children(self.qr_shared_paths.iter().enumerate().map(|(i, p)| {
                                    let is_dir = p.is_dir();
                                    let fname = p
                                        .file_name()
                                        .map(|s| s.to_string_lossy().into_owned())
                                        .unwrap_or_else(|| p.to_string_lossy().into_owned());
                                    let size_lbl = if is_dir {
                                        fm_settings::localization::tr("文件夹").to_owned()
                                    } else {
                                        std::fs::metadata(p)
                                            .map(|m| format_bytes(m.len()))
                                            .unwrap_or_default()
                                    };
                                    div()
                                        .id(("hub-qr-item", i))
                                        .w_full()
                                        .h(px(28.))
                                        .px(px(8.))
                                        .rounded(px(radii.control - 1.))
                                        .bg(rgb(t.canvas))
                                        .border_1()
                                        .border_color(divider_rgba)
                                        .flex()
                                        .items_center()
                                        .gap(px(7.))
                                        .child(crate::ui_icons::file_icon(&fname, is_dir, 14.))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(px(11.5))
                                                .text_color(rgb(t.text))
                                                .child(fname),
                                        )
                                        .when(!size_lbl.is_empty(), |r| {
                                            r.child(
                                                div()
                                                    .flex_none()
                                                    .text_size(px(10.5))
                                                    .text_color(rgb(t.muted))
                                                    .child(size_lbl),
                                            )
                                        })
                                        .child(
                                            div()
                                                .id(("hub-qr-item-rm", i))
                                                .size(px(20.))
                                                .rounded(px(5.))
                                                .cursor_pointer()
                                                .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .on_click(cx.listener(move |v, _, _, cx| {
                                                    v.remove_qr_share_path(i, cx);
                                                    cx.stop_propagation();
                                                }))
                                                .child(ui_style::glyph(Glyph::Close, 9.5, t.muted)),
                                        )
                                }))
                                .into_any_element()
                        }),
                )
                // ── Card 3: Bidirectional Text / Link Drop (PC <-> Phone) ────────
                .child(
                    div()
                        .w_full()
                        .p(px(11.))
                        .rounded(px(radii.surface))
                        .border_1()
                        .border_color(divider_rgba)
                        .bg(rgb(t.panel))
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(t.text))
                                        .child(fm_settings::localization::tr("文字与链接互传")),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(rgb(t.muted))
                                        .child(if shared_texts.is_empty() {
                                            fm_settings::localization::tr("电脑 ↔ 手机实时同步").into()
                                        } else {
                                            fm_settings::localization::format("{} 条消息", &[("0", (shared_texts.len()).to_string())])
                                        }),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(div().flex_1().min_w_0().child(self.qr_text_input.clone()))
                                .child(
                                    div()
                                        .id("hub-qr-text-paste")
                                        .size(px(28.))
                                        .rounded(px(radii.control))
                                        .border_1()
                                        .border_color(divider_rgba)
                                        .bg(rgb(t.raised))
                                        .cursor_pointer()
                                        .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .tooltip(move |_, cx| {
                                            cx.new(|_| ui_style::Hint {
                                                text: fm_settings::localization::tr("直接发送剪贴板文字到手机").into(),
                                                theme: t_paste_tip.clone(),
                                            })
                                            .into()
                                        })
                                        .on_click(cx.listener(|v, _, _, cx| {
                                            v.paste_and_send_qr_text(cx);
                                            cx.stop_propagation();
                                        }))
                                        .child(ui_style::glyph(Glyph::Paste, 12., t.text)),
                                )
                                .child(
                                    div()
                                        .id("hub-qr-text-send")
                                        .h(px(28.))
                                        .px(px(11.))
                                        .rounded(px(radii.control))
                                        .bg(rgb(t.accent))
                                        .cursor_pointer()
                                        .hover(|s| s.opacity(0.92))
                                        .flex()
                                        .items_center()
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(t.on_accent))
                                        .on_click(cx.listener(|v, _, _, cx| {
                                            v.send_qr_text(cx);
                                            cx.stop_propagation();
                                        }))
                                        .child(fm_settings::localization::tr("发送")),
                                ),
                        )
                        .when(!shared_texts.is_empty(), |box_d| {
                            box_d.child(
                                div()
                                    .id("hub-qr-text-list")
                                    .w_full()
                                    .max_h(px(112.))
                                    .overflow_y_scroll()
                                    .flex()
                                    .flex_col()
                                    .gap(px(5.))
                                    .children(shared_texts.into_iter().enumerate().map(|(i, item)| {
                                        let copy_val = item.text.clone();
                                        let del_id = item.id.clone();
                                        let tag_tint = if item.from_phone { 0x10b981 } else { t.accent };
                                        div()
                                            .id(("hub-qr-txt", i))
                                            .w_full()
                                            .px(px(8.))
                                            .py(px(6.))
                                            .rounded(px(radii.control - 1.))
                                            .bg(rgb(t.canvas))
                                            .border_1()
                                            .border_color(divider_rgba)
                                            .flex()
                                            .items_center()
                                            .gap(px(7.))
                                            .child(
                                                div()
                                                    .flex_none()
                                                    .px(px(5.))
                                                    .py(px(1.))
                                                    .rounded(px(4.))
                                                    .bg(rgba((tag_tint << 8) | 0x18))
                                                    .text_size(px(9.5))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(rgb(tag_tint))
                                                    .child(if item.from_phone { fm_settings::localization::tr("手机") } else { fm_settings::localization::tr("本机") }),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_size(px(11.5))
                                                    .text_color(rgb(t.text))
                                                    .child(item.text),
                                            )
                                            .child(
                                                div()
                                                    .id(("hub-qr-txt-cp", i))
                                                    .px(px(6.))
                                                    .py(px(2.))
                                                    .rounded(px(4.))
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                                                    .text_size(px(10.5))
                                                    .text_color(rgb(t.accent))
                                                    .on_click(cx.listener(move |v, _, _, cx| {
                                                        cx.write_to_clipboard(
                                                            ClipboardItem::new_string(copy_val.clone()),
                                                        );
                                                        v.set_notice(fm_settings::localization::tr("已复制文字到剪贴板").into(), false, cx);
                                                        cx.stop_propagation();
                                                    }))
                                                    .child(fm_settings::localization::tr("复制")),
                                            )
                                            .child(
                                                div()
                                                    .id(("hub-qr-txt-rm", i))
                                                    .size(px(18.))
                                                    .rounded(px(4.))
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(ui_style::surface(t, t.hover)))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .on_click(cx.listener(move |v, _, _, cx| {
                                                        v.remove_qr_text(&del_id, cx);
                                                        cx.stop_propagation();
                                                    }))
                                                    .child(ui_style::glyph(Glyph::Close, 9., t.muted)),
                                            )
                                    })),
                            )
                        }),
                )
            })
            .into_any_element()
    }
}
