//! Desktop integration for FilesMate Cross-Device LAN / LocalSend v2.1 / FM-Link QUIC / WebDAV / SFTP / Web Drop.

pub(crate) mod endpoint;
mod hub_window;
mod selection;
mod popovers;
mod remote_drawer;
mod sidebar_group;
mod sidebar_menu;

pub(crate) use hub_window::HubTab;

use crate::{Browser, FileDrag, FileDragSource, TabKind, input, ui_catalog::Glyph};
use fm_contracts::{LocatedFile, ThemeSnapshot};
use crate::views::body_selection::Selection;
use endpoint::Endpoint;
use selection::{Selection as TransferSelection, Source as TransferSource};
use fm_settings::{
    localization::{Language, current},
    transfer::{
        RemotePermission as SettingsPermission, ShareAccessMode as SettingsAccessMode,
        SftpServerSetting, SharedRootSetting, TransferPreferences, TrustedPeerSetting,
        WebDavServerSetting,
    },
};
use fm_transfer::{
    DeviceKind, ProtocolKind, RemoteEntry, RemotePermission, RemoteRoot, RemoteSource,
    SftpEndpoint, ShareAccessMode, SharedRootEntry, TransferConfig, TransferEvent, TransferHandle,
    TransferSnapshot, TrustedPeerRecord, WebDavEndpoint,
};
use gpui::{prelude::*, *};
use std::{
    cell::Cell,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

static SHARED_SERVICE: OnceLock<Mutex<Option<TransferHandle>>> = OnceLock::new();

#[cfg(all(test, windows, feature = "experimental-compact-index"))]
mod receive_gpui_tests;

fn start_service(
    cfg: TransferConfig,
    id_dir: PathBuf,
    persist: Option<Arc<dyn Fn(TransferConfig) + Send + Sync>>,
) -> Result<TransferHandle, String> {
    TransferHandle::start_with_receiver(
        cfg,
        id_dir,
        persist,
        Some(Arc::new(fm_application::received_file)),
    )
}

pub(crate) fn l10n(zh: &'static str, tw: &'static str, en: &'static str, ja: &'static str) -> &'static str {
    match current() {
        Language::ZhCn => zh,
        Language::ZhTw => tw,
        Language::En => en,
        Language::Ja => ja,
    }
}

pub(crate) fn permission_label(perm: RemotePermission) -> &'static str {
    match perm {
        RemotePermission::DropOnly => l10n("仅收发", "僅收發", "Drop Only", "送受信のみ"),
        RemotePermission::ReadOnly => l10n("只读浏览", "唯讀瀏覽", "Read Only", "読み取り専用"),
        RemotePermission::ReadWrite => l10n("读写整理", "讀寫整理", "Read & Write", "読み書き"),
        RemotePermission::ReadWriteRecycle => {
            l10n("读写 + 回收站", "讀寫 + 回收筒", "Read/Write + Bin", "読み書き+ごみ箱")
        }
    }
}

pub(crate) fn next_permission(perm: RemotePermission) -> RemotePermission {
    match perm {
        RemotePermission::DropOnly => RemotePermission::ReadOnly,
        RemotePermission::ReadOnly => RemotePermission::ReadWrite,
        RemotePermission::ReadWrite => RemotePermission::ReadWriteRecycle,
        RemotePermission::ReadWriteRecycle => RemotePermission::DropOnly,
    }
}

pub(crate) fn settings_perm_to_transfer(p: SettingsPermission) -> RemotePermission {
    match p {
        SettingsPermission::DropOnly => RemotePermission::DropOnly,
        SettingsPermission::ReadOnly => RemotePermission::ReadOnly,
        SettingsPermission::ReadWrite => RemotePermission::ReadWrite,
        SettingsPermission::ReadWriteRecycle => RemotePermission::ReadWriteRecycle,
    }
}

pub(crate) fn transfer_perm_to_settings(p: RemotePermission) -> SettingsPermission {
    match p {
        RemotePermission::DropOnly => SettingsPermission::DropOnly,
        RemotePermission::ReadOnly => SettingsPermission::ReadOnly,
        RemotePermission::ReadWrite => SettingsPermission::ReadWrite,
        RemotePermission::ReadWriteRecycle => SettingsPermission::ReadWriteRecycle,
    }
}

pub(crate) fn config_from_settings(
    prefs: &TransferPreferences,
    active_dir: Option<PathBuf>,
) -> TransferConfig {
    TransferConfig {
        enabled: prefs.enabled,
        device_alias: prefs.device_alias.clone(),
        localsend_port: prefs.localsend_port,
        fmlink_port: prefs.fmlink_port,
        multicast_addr: prefs.multicast_addr.clone(),
        default_receive_dir: prefs
            .default_receive_dir
            .clone()
            .unwrap_or_else(fm_transfer::default_receive_directory),
        auto_accept_trusted: prefs.auto_accept_trusted,
        require_pin: prefs.require_pin,
        pin: prefs.pin.clone(),
        allow_cross_device_move: prefs.allow_cross_device_move,
        expose_active_folder_target: prefs.expose_active_folder_target,
        access_mode: match prefs.access_mode {
            SettingsAccessMode::Blacklist => ShareAccessMode::Blacklist,
            SettingsAccessMode::Whitelist => ShareAccessMode::Whitelist,
        },
        blacklist_paths: prefs.blacklist_paths.clone(),
        whitelist_roots: prefs
            .whitelist_roots
            .iter()
            .map(|r| SharedRootEntry {
                id: r.id.clone(),
                label: r.label.clone(),
                path: r.path.clone(),
            })
            .collect(),
        trusted_peers: prefs
            .trusted_peers
            .iter()
            .map(|p| TrustedPeerRecord {
                fingerprint: p.fingerprint.clone(),
                alias: p.alias.clone(),
                permission: settings_perm_to_transfer(p.permission),
                last_ip: p.last_ip.clone(),
                localsend_port: p.localsend_port,
                fmlink_port: p.fmlink_port,
            })
            .collect(),
        webdav_servers: prefs
            .webdav_servers
            .iter()
            .map(|s| WebDavEndpoint {
                id: s.id.clone(),
                label: s.label.clone(),
                url: s.url.clone(),
                username: s.username.clone(),
                encrypted_password: s.encrypted_password.clone(),
                allow_insecure_http: s.allow_insecure_http,
                allow_self_signed_tls: s.allow_self_signed_tls,
            })
            .collect(),
        sftp_servers: prefs
            .sftp_servers
            .iter()
            .map(|s| SftpEndpoint {
                id: s.id.clone(),
                label: s.label.clone(),
                host: s.host.clone(),
                port: s.port,
                username: s.username.clone(),
                identity_file: s.identity_file.clone(),
                default_remote_dir: s.default_remote_dir.clone(),
            })
            .collect(),
        saved_manual_peers: prefs.saved_manual_peers.clone(),
        active_local_dir: active_dir,
        bind_ip: None,
        enable_multicast: true,
    }
}

pub(crate) fn device_glyph(kind: DeviceKind, protocol: ProtocolKind) -> Glyph {
    match protocol {
        ProtocolKind::WebDav => Glyph::WebDav,
        ProtocolKind::Sftp => Glyph::Sftp,
        ProtocolKind::WebDrop => Glyph::QrCode,
        _ => match kind {
            DeviceKind::Mobile | DeviceKind::Tablet => Glyph::Phone,
            DeviceKind::Server => Glyph::Server,
            DeviceKind::Web => Glyph::QrCode,
            DeviceKind::Desktop | DeviceKind::Laptop => Glyph::DesktopPc,
        },
    }
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn transfer_icons_distinguish_targets_and_actions() {
    let mut artwork = std::collections::BTreeSet::new();
    for glyph in [
        device_glyph(DeviceKind::Server, ProtocolKind::WebDav),
        device_glyph(DeviceKind::Server, ProtocolKind::Sftp),
        device_glyph(DeviceKind::Desktop, ProtocolKind::FilesMateLan),
        device_glyph(DeviceKind::Server, ProtocolKind::FilesMateLan),
        device_glyph(DeviceKind::Mobile, ProtocolKind::FilesMateLan),
        device_glyph(DeviceKind::Web, ProtocolKind::WebDrop),
        Glyph::QuickSend, Glyph::RemoteDrawer, Glyph::Devices,
    ] {
        assert!(artwork.insert(Glyph::asset(glyph.path()).unwrap()), "{glyph:?}");
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RemoteSortCol {
    Name,
    Type,
    Size,
    Modified,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RemoteInlineAction {
    NewFolder,
    Rename { rel_path: String, original: String },
}

#[derive(Clone, Debug)]
pub(crate) struct RemotePreviewState {
    pub file_name: String,
    pub rel_path: String,
    pub size: u64,
    pub content: RemotePreviewContent,
}

#[derive(Clone, Debug)]
pub(crate) enum RemotePreviewContent {
    Loading,
    Text { text: String, truncated: bool },
    Unsupported,
    Error(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ServerModalKind {
    WebDav,
    Sftp,
}

pub(crate) struct ServerModalState {
    pub kind: ServerModalKind,
    pub label: Entity<input::Input>,
    pub url_or_host: Entity<input::Input>,
    pub port: Entity<input::Input>,
    pub username: Entity<input::Input>,
    pub password_or_key: Entity<input::Input>,
    pub remote_dir: Entity<input::Input>,
    pub allow_insecure_http: bool,
    pub allow_self_signed_tls: bool,
    pub error: Option<String>,
}

pub(crate) struct RemoteDrawerMotion {
    spring: Option<crate::ui_style::motion::Spring>,
    value: f32,
    animating: bool,
    last_target: Option<bool>,
    last_session: Option<u64>,
}

impl Default for RemoteDrawerMotion {
    fn default() -> Self {
        Self {
            spring: None,
            value: 0.0,
            animating: false,
            last_target: None,
            last_session: None,
        }
    }
}

impl RemoteDrawerMotion {
    pub(crate) fn value(&self) -> f32 {
        self.value.clamp(0.0, 1.0)
    }

    pub(crate) fn advance(
        &mut self,
        target_open: bool,
        session: u64,
        duration: Duration,
        now: Instant,
    ) -> bool {
        let target = if target_open { 1.0 } else { 0.0 };
        let changed_session = self.last_session.replace(session) != Some(session);
        if changed_session {
            self.spring = Some(crate::ui_style::motion::Spring::new(target, now));
            self.value = target;
            self.animating = false;
            self.last_target = Some(target_open);
            return false;
        }
        let changed = self.last_target.is_some_and(|old| old != target_open);
        let allow_motion = (changed || self.animating) && !duration.is_zero();
        let initial = if changed { self.value } else { target };
        let spring = self
            .spring
            .get_or_insert_with(|| crate::ui_style::motion::Spring::new(initial, now));
        let sample = spring.retarget(target, if allow_motion { duration } else { Duration::ZERO }, now);
        let mut next = sample.value.clamp(0.0, 1.0);
        let done = !sample.active
            || (target <= 0.0 && next <= 0.005)
            || (target >= 1.0 && next >= 0.995);
        if done {
            next = target;
            self.animating = false;
        } else {
            self.animating = true;
        }
        self.value = next;
        self.last_target = Some(target_open);
        self.animating
    }
}

/// Shared GPU-accelerated canvas QR code widget. Replaces ~1,300 nested `div()`
/// layout nodes with a single `canvas` paint pass while keeping crisp pixel-aligned modules.
pub(super) fn render_qr_canvas(
    url: &str,
    target_edge: f32,
    padding: f32,
    radius: f32,
    dark_module: u32,
    border: Option<Rgba>,
    t: &ThemeSnapshot,
) -> Option<Div> {
    let matrix = fm_transfer::encode_qr(url)?;
    let cell = (target_edge / matrix.size as f32).floor().max(3.0);
    let total_px = cell * matrix.size as f32;
    let size_n = matrix.size;
    let mut dark_cells = Vec::with_capacity(size_n * size_n / 2);
    for y in 0..size_n {
        for x in 0..size_n {
            if matrix.get(x, y) {
                dark_cells.push((x, y));
            }
        }
    }
    let mut frame = div()
        .flex_none()
        .p(px(padding))
        .rounded(px(radius))
        .bg(rgb(0xffffff))
        .shadow(vec![crate::ui_style::elevation::control(t)])
        .child(
            div().size(px(total_px)).child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let ox = f32::from(bounds.left());
                        let oy = f32::from(bounds.top());
                        let ink = rgb(dark_module);
                        for &(x, y) in &dark_cells {
                            let rect = Bounds::new(
                                point(px(ox + x as f32 * cell), px(oy + y as f32 * cell)),
                                size(px(cell), px(cell)),
                            );
                            window.paint_quad(gpui::fill(rect, ink));
                        }
                    },
                )
                .size_full(),
            ),
        );
    if let Some(b) = border {
        frame = frame.border_1().border_color(b);
    }
    Some(frame)
}

pub(crate) struct RemoteDrawerState {
    pub open: bool,
    pub active: bool,
    pub root_picker_open: bool,
    split_fraction: Option<f32>,
    column_widths: Option<Vec<(fm_settings::Column, f32)>>,
    resize_origin: Rc<Cell<Option<Pixels>>>,
    pub address_editing: bool,
    focus_pending: bool,
    pub address_input: Entity<input::Input>,
    pub motion: RemoteDrawerMotion,
    /// Snapshot pushed by root owner `Browser` during `tab_panes::assemble` so embedded panes
    /// never reentrantly call `owner.read(cx)` while the owner is mid-render.
    pub owner_active_caps: Option<(RemotePermission, bool, bool, bool, bool, bool, bool)>,
    pub source: Option<RemoteSource>,
    pub title: String,
    pub protocol_badge: String,
    pub permission: RemotePermission,
    pub roots: Vec<RemoteRoot>,
    pub current_root_id: String,
    pub current_rel_path: String,
    browse_request: u64,
    address_lookup: Option<u64>,
    pub entries: Vec<RemoteEntry>,
    pub selection: Selection<String, u64>,
    scroll: ScrollHandle,
    pub sort_col: RemoteSortCol,
    pub sort_asc: bool,
    pub focus: FocusHandle,
    pub loading: bool,
    pub error: Option<String>,
    pub needs_pairing: bool,
    pub pairing_busy: bool,
    pub pairing_status: Option<String>,
    pub filter_input: Entity<input::Input>,
    pub inline_action: Option<RemoteInlineAction>,
    pub inline_input: Entity<input::Input>,
    pub preview: Option<RemotePreviewState>,
    preview_request_id: u64,
    pub history: Vec<(String, String)>,
    pub history_pos: usize,
    pub attachment_stagings: Vec<tempfile::TempDir>,
}

#[derive(Clone)]
pub(crate) struct RemoteFileDrag {
    request: u64,
    source: RemoteSource,
    root_id: String,
    entries: Vec<RemoteEntry>,
    pub(crate) destination: crate::drag_destination::Hint,
}

struct RemoteClipboard {
    sequence: u32,
    service: TransferHandle,
    selection: RemoteFileDrag,
}
impl Global for RemoteClipboard {}

pub(crate) fn remote_clipboard_available(cx: &App) -> bool {
    cx.try_global::<RemoteClipboard>().is_some_and(|copy| {
        fm_platform_windows::file_clipboard::remote_copy_available(copy.sequence)
    })
}

impl RemoteDrawerState {
    // Re-entering the editor supersedes even a pending file request. Esc or
    // a rejected replacement path must not revive the previous download.
    fn cancel_address_lookup(&mut self) {
        if self.address_lookup.take() == Some(self.browse_request) {
            self.browse_request = crate::next();
            self.loading = false;
        }
    }

    fn single_selected(&self) -> Option<String> {
        (self.selection.len() == 1).then(|| self.selection.primary()).flatten()
    }

    fn capture(&self, item: Option<&str>) -> Option<RemoteFileDrag> {
        if !self.open || self.loading || self.needs_pairing || !self.permission.can_browse() {
            return None;
        }
        let entries: Vec<_> = self.entries.iter()
            .filter(|entry| match item {
                Some(path) => entry.rel_path == path,
                None => self.selection.contains(&entry.rel_path),
            })
            .cloned().collect();
        let source = self.source.clone()?;
        (!entries.is_empty()).then_some(RemoteFileDrag {
            request: self.browse_request,
            source,
            root_id: self.current_root_id.clone(),
            entries,
            destination: Default::default(),
        })
    }

    fn new(theme: &Entity<ThemeSnapshot>, cx: &mut App) -> Self {
        let address_input = cx.new(|cx| {
            let mut value = input::Input::new(
                l10n(
                    "输入远端路径（如 工作共享/目录 或 D:\\Projects）",
                    "輸入遠端路徑（如 工作共享/目錄 或 D:\\Projects）",
                    "Enter remote path (e.g. Share/Folder or D:\\Projects)",
                    "リモートパスを入力 (例: 共有/フォルダ または D:\\Projects)",
                ),
                theme.clone(),
                cx,
            );
            value.chrome = false;
            value.role = input::InputRole::ChromeField;
            value.compact_chrome = true;
            value
        });
        Self {
            open: false,
            active: false,
            root_picker_open: false,
            split_fraction: None,
            column_widths: None,
            resize_origin: Rc::default(),
            address_editing: false,
            focus_pending: false,
            address_input,
            motion: RemoteDrawerMotion::default(),
            owner_active_caps: None,
            source: None,
            title: String::new(),
            protocol_badge: String::new(),
            permission: RemotePermission::ReadOnly,
            roots: Vec::new(),
            current_root_id: String::new(),
            current_rel_path: String::new(),
            browse_request: 0,
            address_lookup: None,
            entries: Vec::new(),
            selection: Selection::default(),
            scroll: ScrollHandle::new(),
            sort_col: RemoteSortCol::Name,
            sort_asc: true,
            focus: cx.focus_handle(),
            loading: false,
            error: None,
            needs_pairing: false,
            pairing_busy: false,
            pairing_status: None,
            filter_input: cx.new(|cx| {
                input::Input::new(
                    l10n("筛选...", "篩選...", "Filter...", "検索..."),
                    theme.clone(),
                    cx,
                )
            }),
            inline_action: None,
            inline_input: cx.new(|cx| input::Input::new("", theme.clone(), cx)),
            preview: None,
            preview_request_id: 0,
            history: Vec::new(),
            history_pos: 0,
            attachment_stagings: Vec::new(),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct UploadDestination {
    source: RemoteSource,
    root: String,
    directory: String,
}

impl RemoteDrawerState {
    fn upload_destination(&self) -> Result<UploadDestination, &'static str> {
        if !self.open || self.loading || self.needs_pairing || !self.roots.iter().any(|root| root.id == self.current_root_id) {
            return Err(l10n("请先打开远端目标文件夹", "請先開啟遠端目標資料夾", "Open a remote destination folder first.", "先にリモートの対象フォルダーを開いてください。"));
        }
        if !self.permission.can_write() {
            return Err(l10n("此远端目录只读，无法上传", "此遠端目錄唯讀，無法上傳", "This remote folder is read-only.", "このリモートフォルダーは読み取り専用です。"));
        }
        let Some(source) = &self.source else {
            return Err(l10n("远端设备未连接", "遠端裝置未連線", "Remote device disconnected.", "リモート端末が接続されていません。"));
        };
        Ok(UploadDestination { source: source.clone(), root: self.current_root_id.clone(), directory: self.current_rel_path.clone() })
    }

    fn upload_destination_for(&self, folder: Option<&str>) -> Result<UploadDestination, &'static str> {
        let mut destination = self.upload_destination()?;
        if let Some(folder) = folder {
            destination.directory = self.entries.iter().find(|entry| entry.rel_path == folder && entry.is_dir)
                .ok_or_else(|| fm_settings::localization::tr("目录目标尚未就绪，未投放文件"))?
                .rel_path.clone();
        }
        Ok(destination)
    }
}

pub(crate) struct State {
    preparing_selection: bool,
    pub service: Option<TransferHandle>,
    pub init_attempted: bool,
    pub snapshot: TransferSnapshot,
    pub quick_send_open: bool,
    pub quick_send_sources: Vec<PathBuf>,
    pub expanded_peer_id: Option<String>,
    pub hover_peer_id: Option<(String, Instant)>,
    pub manual_ip_input: Entity<input::Input>,
    pub manual_connecting: bool,
    pub manual_error: Option<String>,
    pub web_drop_modal_open: bool,
    pub web_drop_copied: bool,
    pub remote_drawer: RemoteDrawerState,
    pub server_modal: Option<ServerModalState>,
    pub pairing_grant_perm: RemotePermission,
    // Settings page text editors
    pub settings_alias: Entity<input::Input>,
    pub settings_pin: Entity<input::Input>,
    pub settings_custom_path: Entity<input::Input>,
    pub settings_synced: bool,
}

impl State {
    pub(crate) fn new(theme: &Entity<ThemeSnapshot>, cx: &mut App) -> Self {
        Self {
            service: None,
            preparing_selection: false,
            init_attempted: false,
            snapshot: TransferSnapshot::default(),
            quick_send_open: false,
            quick_send_sources: Vec::new(),
            expanded_peer_id: None,
            hover_peer_id: None,
            manual_ip_input: cx.new(|cx| {
                input::Input::new("192.168.1.x:53317", theme.clone(), cx)
            }),
            manual_connecting: false,
            manual_error: None,
            web_drop_modal_open: false,
            web_drop_copied: false,
            remote_drawer: RemoteDrawerState::new(theme, cx),
            server_modal: None,
            pairing_grant_perm: RemotePermission::ReadWriteRecycle,
            settings_alias: cx.new(|cx| input::Input::new("FilesMate-PC", theme.clone(), cx)),
            settings_pin: cx.new(|cx| input::Input::new("PIN", theme.clone(), cx)),
            settings_custom_path: cx.new(|cx| {
                input::Input::new(r"D:\Work", theme.clone(), cx)
            }),
            settings_synced: false,
        }
    }

    pub(crate) fn has_any_popup(&self) -> bool {
        self.quick_send_open
            || self.web_drop_modal_open
            || self.server_modal.is_some()
    }
}

pub(crate) fn shared_transfer_handle() -> Option<TransferHandle> {
    SHARED_SERVICE
        .get()
        .and_then(|lock| lock.lock().ok())
        .and_then(|guard| guard.clone())
}

pub(crate) fn shutdown_shared_service() {
    if let Some(lock) = SHARED_SERVICE.get()
        && let Ok(mut guard) = lock.lock()
    {
        *guard = None;
    }
}

impl Browser {
    pub(crate) fn init_transfer_runtime(&mut self, cx: &mut Context<Self>) {
        if self.transfer_ui.service.is_some()
            || self.transfer_ui.init_attempted
            || self.is_picker()
        {
            return;
        }
        let prefs = self.preferences.read(cx).prefs.transfer.clone();
        if !prefs.enabled {
            return;
        }
        self.transfer_ui.init_attempted = true;
        let active_dir = self.active_local_directory_path();
        let cfg = config_from_settings(&prefs, active_dir);

        let lock = SHARED_SERVICE.get_or_init(|| Mutex::new(None));
        let handle = {
            let mut guard = match lock.lock() {
                Ok(g) => g,
                Err(_) => return,
            };
            if let Some(existing) = guard.as_ref() {
                existing.clone()
            } else {
                let id_dir = fm_application::data_directory().join("transfer");
                let prefs_entity = self.preferences.clone();
                let persist_queue = Arc::new(Mutex::new(Vec::<TransferConfig>::new()));
                let persist_ref = persist_queue.clone();
                let on_persist: Arc<dyn Fn(TransferConfig) + Send + Sync> =
                    Arc::new(move |updated| {
                        if let Ok(mut q) = persist_ref.lock() {
                            q.push(updated);
                        }
                    });
                match start_service(cfg, id_dir, Some(on_persist)) {
                    Ok(h) => {
                        *guard = Some(h.clone());
                        // Flush trust updates back into settings.json on the UI thread
                        let weak_prefs = prefs_entity.downgrade();
                        let rx_flush = h.events();
                        cx.spawn(async move |_, cx| {
                            while rx_flush.recv().await.is_ok() {
                                let drained: Vec<TransferConfig> = persist_queue
                                    .lock()
                                    .map(|mut q| std::mem::take(&mut *q))
                                    .unwrap_or_default();
                                for updated in drained {
                                    let _ = cx.update(|cx| {
                                        let _ = weak_prefs.update(cx, |state, cx| {
                                            state.change(
                                                |p| {
                                                    p.transfer.trusted_peers = updated
                                                        .trusted_peers
                                                        .iter()
                                                        .map(|tp| TrustedPeerSetting {
                                                            fingerprint: tp.fingerprint.clone(),
                                                            alias: tp.alias.clone(),
                                                            permission: transfer_perm_to_settings(
                                                                tp.permission,
                                                            ),
                                                            last_ip: tp.last_ip.clone(),
                                                            localsend_port: tp.localsend_port,
                                                            fmlink_port: tp.fmlink_port,
                                                        })
                                                        .collect();
                                                },
                                                cx,
                                            );
                                        });
                                    });
                                }
                            }
                        })
                        .detach();
                        h
                    }
                    Err(e) => {
                        self.transfer_ui.snapshot.status_notice = Some(e);
                        return;
                    }
                }
            }
        };

        self.transfer_ui.snapshot = handle.snapshot();
        let events_rx = handle.events();
        let handle_for_loop = handle.clone();
        self.transfer_ui.service = Some(handle);
        self.sync_transfer_history(cx);

        cx.spawn(async move |this, cx| {
            while let Ok(ev) = events_rx.recv().await {
                let snap = handle_for_loop.snapshot();
                let ok = this.update(cx, |s, cx| {
                    s.transfer_ui.snapshot = snap;
                    s.sync_transfer_history(cx);
                    if let TransferEvent::Notice(msg) = ev {
                        s.record_transfer_notice(msg, cx);
                    }
                    cx.notify();
                });
                if ok.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    pub(crate) fn sync_transfer_preferences(&mut self, cx: &mut Context<Self>) {
        let prefs = self.preferences.read(cx).prefs.transfer.clone();
        if !prefs.enabled {
            shutdown_shared_service();
            self.transfer_ui.service = None;
            self.transfer_ui.init_attempted = false;
            self.transfer_ui.snapshot = TransferSnapshot::default();
            self.sync_transfer_history(cx);
            self.transfer_ui.remote_drawer.open = false;
            self.transfer_ui.remote_drawer.source = None;
            self.dismiss_transfer_popups(cx);
            hub_window::close_hub_window(cx);
            cx.notify();
            return;
        }
        if self.transfer_ui.service.is_none() {
            self.transfer_ui.init_attempted = false;
            self.init_transfer_runtime(cx);
        }
        if let Some(svc) = &self.transfer_ui.service {
            let active_dir = self.active_local_directory_path();
            svc.update_config(config_from_settings(&prefs, active_dir));
            svc.trigger_scan();
            self.transfer_ui.snapshot = svc.snapshot();
        }
        cx.notify();
    }

    pub(crate) fn open_transfer_hub_window(
        &mut self,
        initial_paths: Vec<PathBuf>,
        tab: HubTab,
        cx: &mut Context<Self>,
    ) {
        if self.preferences.read(cx).prefs.transfer.enabled {
            self.init_transfer_runtime(cx);
        }
        self.dismiss_transfer_popups(cx);
        let owner = cx.weak_entity();
        let prefs = self.preferences.clone();
        let theme = self.theme.clone();
        cx.defer(move |cx| {
            hub_window::open_or_focus_hub(owner, prefs, theme, initial_paths, tab, cx);
        });
    }

    pub(crate) fn open_transfer_directory_tab(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let target_key = fm_contracts::path_key(&path);
        let existing = self
            .tabs
            .iter()
            .find(|tab| {
                tab.kind == TabKind::Directory
                    && fm_contracts::path_key(&tab.session.directory) == target_key
            })
            .map(|tab| tab.session.id);
        let session = existing
            .map(Ok)
            .unwrap_or_else(|| self.add_tab(path, cx).map(|index| self.tabs[index].session.id));
        match session {
            Ok(session) => {
                self.activate_page_host(session, cx);
            }
            Err(error) => self.operation_error(error, cx),
        }
    }

    pub(crate) fn open_remote_drawer_launcher(&mut self, cx: &mut Context<Self>) {
        if let Some(owner) = crate::workspace_host::remote_drawer_owner(self) {
            let _ = owner.update(cx, |root, cx| root.open_remote_drawer_launcher(cx));
            return;
        }
        self.init_transfer_runtime(cx);
        self.dismiss_transfer_popups(cx);
        if crate::workspace_host::inspector_visible(self) {
            crate::workspace_host::toggle_inspector(self, cx);
        }
        // Reopen the last source at its current location.
        if self.transfer_ui.remote_drawer.source.is_some() {
            self.transfer_ui.remote_drawer.open = true;
            self.transfer_ui.remote_drawer.active = true;
            self.transfer_ui.remote_drawer.focus_pending = true;
            self.transfer_ui.remote_drawer.root_picker_open = false;
            self.transfer_ui.remote_drawer.address_editing = false;
            self.remote_drawer_refresh(cx);
            cx.notify();
            return;
        }
        if let Some(peer) = self
            .transfer_ui
            .snapshot
            .peers
            .iter()
            .find(|p| p.online && p.supports_fmlink())
            .cloned()
        {
            self.open_remote_peer(peer.id, cx);
            return;
        }
        let first_dav = self
            .preferences
            .read(cx)
            .prefs
            .transfer
            .webdav_servers
            .first()
            .map(|s| s.id.clone());
        if let Some(sid) = first_dav {
            self.open_remote_webdav(sid, cx);
            return;
        }
        let first_sftp = self
            .preferences
            .read(cx)
            .prefs
            .transfer
            .sftp_servers
            .first()
            .map(|s| s.id.clone());
        if let Some(sid) = first_sftp {
            self.open_remote_sftp(sid, cx);
            return;
        }
        let rd = &mut self.transfer_ui.remote_drawer;
        rd.open = true;
        rd.source = None;
        rd.title = fm_settings::localization::tr("远端文件抽屉").into();
        rd.protocol_badge = l10n("双端实时浏览 · WebDAV · SFTP", "雙端即時瀏覽 · WebDAV · SFTP", "FM-Link · WebDAV · SFTP", "FM-Link · WebDAV · SFTP").into();
        rd.needs_pairing = false;
        rd.error = None;
        rd.roots.clear();
        rd.entries.clear();
        cx.notify();
    }

    fn toggle_remote_drawer_launcher(&mut self, cx: &mut Context<Self>) {
        self.toggle_remote_target(None, cx);
    }

    fn toggle_remote_sidebar_source(&mut self, source: RemoteSource, cx: &mut Context<Self>) {
        self.toggle_remote_target(Some(source), cx);
    }

    fn toggle_remote_target(&mut self, source: Option<RemoteSource>, cx: &mut Context<Self>) {
        use crate::workspace_host::{release_pane_popups, remote_drawer_owner, take_remote_focus};
        // The sidebar can be rendered by the local peer. Release its menu
        // directly before updating the owner to avoid re-entering that peer.
        let embedded = remote_drawer_owner(self).is_some();
        if embedded { release_pane_popups(self, cx); }
        self.with_remote_drawer_owner(cx, |host, cx| {
            if embedded {
                release_pane_popups(host, cx);
                host.set_remote_drawer_active(true, cx);
            } else {
                take_remote_focus(host, cx);
            }
            let drawer = &host.transfer_ui.remote_drawer;
            match source.filter(|target| drawer.source.as_ref() != Some(target)) {
                None if drawer.open => host.close_remote_drawer(cx),
                None => host.open_remote_drawer_launcher(cx),
                Some(RemoteSource::FmLink { peer_id }) => host.open_remote_peer(peer_id, cx),
                Some(RemoteSource::WebDav { server_id }) => host.open_remote_webdav(server_id, cx),
                Some(RemoteSource::Sftp { server_id }) => host.open_remote_sftp(server_id, cx),
            }
        });
    }

    pub(crate) fn sync_transfer_active_dir(&self) {
        if let Some(svc) = &self.transfer_ui.service {
            svc.set_active_local_dir(self.active_local_directory_path());
        }
    }

    pub(crate) fn active_local_directory_path(&self) -> Option<PathBuf> {
        let tab = self.tabs.get(self.active)?;
        if tab.kind == TabKind::Directory && !tab.session.directory.as_os_str().is_empty() {
            Some(tab.session.directory.clone())
        } else {
            None
        }
    }

    pub(crate) fn open_quick_send_for_selection(&mut self, cx: &mut Context<Self>) {
        self.prepare_transfer(self.transfer_source(cx), cx, Self::open_quick_send);
    }

    pub(crate) fn open_quick_send(&mut self, sources: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.open_transfer_hub_window(sources, HubTab::Send, cx);
    }

    pub(crate) fn open_quick_send_for_target(
        &mut self,
        sources: Vec<PathBuf>,
        destination: Endpoint,
        open_picker: bool,
        cx: &mut Context<Self>,
    ) {
        if self.preferences.read(cx).prefs.transfer.enabled {
            self.init_transfer_runtime(cx);
        }
        self.dismiss_transfer_popups(cx);
        let owner = cx.weak_entity();
        let prefs = self.preferences.clone();
        let theme = self.theme.clone();
        cx.defer(move |cx| {
            hub_window::open_or_focus_hub_targeted(
                owner,
                prefs,
                theme,
                sources,
                destination,
                open_picker,
                cx,
            );
        });
    }

    pub(crate) fn upload_paths_to_webdav(
        &mut self,
        server_id: String,
        sources: Vec<PathBuf>,
        dest_rel: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.init_transfer_runtime(cx);
        if sources.is_empty() {
            self.record_transfer_notice(fm_settings::localization::tr("请先选择或拖入要上传的文件").into(), cx);
            return;
        }
        let Some(svc) = self.transfer_ui.service.clone() else {
            self.record_transfer_notice(fm_settings::localization::tr("跨设备传输服务尚未就绪").into(), cx);
            return;
        };
        let source = RemoteSource::WebDav { server_id };
        let rel = dest_rel.unwrap_or_default();
        let rx = svc.remote_upload_files(source.clone(), "root".into(), rel.clone(), sources);
        cx.spawn(async move |this, cx| {
            let result = rx.await;
            let _ = this.update(cx, |s, cx| match result {
                Ok(Ok(())) => {
                    let drawer = &s.transfer_ui.remote_drawer;
                    if drawer.open && drawer.source.as_ref() == Some(&source)
                        && drawer.current_rel_path.trim_end_matches('/') == rel.trim_end_matches('/')
                    {
                        s.remote_drawer_refresh(cx);
                    }
                }
                Ok(Err(error)) => s.record_transfer_notice(error, cx),
                Err(_) => s.record_transfer_notice(fm_settings::localization::tr("远端传输结果未收到").into(), cx),
            });
        })
        .detach();
    }

    pub(crate) fn upload_paths_to_sftp(
        &mut self,
        server_id: String,
        sources: Vec<PathBuf>,
        dest_rel: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.init_transfer_runtime(cx);
        if sources.is_empty() {
            self.record_transfer_notice(fm_settings::localization::tr("请先选择或拖入要上传的文件").into(), cx);
            return;
        }
        let Some(svc) = self.transfer_ui.service.clone() else {
            self.record_transfer_notice(fm_settings::localization::tr("跨设备传输服务尚未就绪").into(), cx);
            return;
        };
        let source = RemoteSource::Sftp { server_id };
        let rel = dest_rel.unwrap_or_default();
        let rx = svc.remote_upload_files(source.clone(), "root".into(), rel.clone(), sources);
        cx.spawn(async move |this, cx| {
            let result = rx.await;
            let _ = this.update(cx, |s, cx| match result {
                Ok(Ok(())) => {
                    let drawer = &s.transfer_ui.remote_drawer;
                    if drawer.open && drawer.source.as_ref() == Some(&source)
                        && drawer.current_rel_path.trim_end_matches('/') == rel.trim_end_matches('/')
                    {
                        s.remote_drawer_refresh(cx);
                    }
                }
                Ok(Err(error)) => s.record_transfer_notice(error, cx),
                Err(_) => s.record_transfer_notice(fm_settings::localization::tr("远端传输结果未收到").into(), cx),
            });
        })
        .detach();
    }

    fn quick_drop_target(&self, cx: &App) -> Option<Endpoint> {
        let tp = &self.preferences.read(cx).prefs.transfer;
        if !tp.enabled || tp.ask_target_on_send {
            return None;
        }
        Endpoint::default_target(tp, &self.transfer_ui.snapshot.peers)
    }

    fn quick_drop_selection(&mut self, drag: &FileDrag, cx: &mut Context<Self>) {
        let target = self.quick_drop_target(cx);
        self.prepare_transfer(Ok(Some(TransferSource::drag(drag))), cx, move |s, paths, cx| {
            s.quick_drop(paths, target, cx);
        });
    }

    fn quick_drop_paths_to_default_or_hub(&mut self, sources: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.quick_drop(sources, self.quick_drop_target(cx), cx);
    }

    fn quick_drop(&mut self, sources: Vec<PathBuf>, target: Option<Endpoint>, cx: &mut Context<Self>) {
        if sources.is_empty() {
            return;
        }
        // Auto-send is safe only to the explicit, unchanged default. Missing
        // or offline destinations keep the files staged for a manual choice.
        if let Some(target) = target
            && self.quick_drop_target(cx).is_some_and(|now| now.key() == target.key())
            && self.endpoint_current(&target, cx)
        {
            self.drop_to_endpoint(target, sources, cx);
        } else {
            self.open_quick_send(sources, cx);
        }
    }

    fn drop_files_to_endpoint(&mut self, drag: &FileDrag, target: Endpoint, cx: &mut Context<Self>) {
        self.prepare_transfer(Ok(Some(TransferSource::drag(drag))), cx, move |s, paths, cx| {
            s.drop_to_endpoint(target, paths, cx);
        });
    }

    pub(crate) fn bind_transfer_inputs(&self, cx: &mut Context<Self>) {
        let addr = self.transfer_ui.remote_drawer.address_input.clone();
        cx.subscribe(&addr, |s, _, _: &input::Submitted, cx| {
            s.commit_remote_address_edit(cx);
        })
        .detach();
        cx.subscribe(&addr, |s, _, _: &input::Cancelled, cx| {
            s.cancel_remote_address_edit(cx);
        })
        .detach();
        cx.subscribe(&addr, |s, _, _: &input::Blurred, cx| {
            s.cancel_remote_address_edit(cx);
        })
        .detach();
        cx.observe(&addr, |_, _, cx| cx.notify()).detach();
        // Input consumes Enter before the parent drawer sees it. Listen to
        // Submitted so IME confirmation never commits a half-composed name.
        let inline = self.transfer_ui.remote_drawer.inline_input.clone();
        cx.subscribe(&inline, |s, _, _: &input::Submitted, cx| {
            s.remote_drawer_commit_inline(cx);
        }).detach();
    }

    pub(crate) fn tab_supports_remote_pane(&self) -> bool {
        if self.is_picker() {
            return false;
        }
        let kind = self.tabs.get(self.active).map(|t| t.kind);
        if crate::workspace_host::panel_mode(self) {
            kind.is_some_and(|k| k != crate::TabKind::Settings)
        } else {
            matches!(kind, Some(crate::TabKind::Home | crate::TabKind::Directory | crate::TabKind::Search))
        }
    }

    pub(crate) fn remote_drawer_visible(&self, cx: &App) -> bool {
        self.transfer_ui.remote_drawer.open
            && self.tab_supports_remote_pane()
            && self.preferences.read(cx).prefs.transfer.enabled
    }

    pub(crate) fn remote_drawer_mounted(&self, cx: &App) -> bool {
        self.tab_supports_remote_pane()
            && self.preferences.read(cx).prefs.transfer.enabled
            && (self.transfer_ui.remote_drawer.open
                || self.transfer_ui.remote_drawer.motion.value() > 0.005)
    }

    pub(crate) fn remote_drawer_reveal(&self) -> f32 {
        let v = self.transfer_ui.remote_drawer.motion.value();
        if self.transfer_ui.remote_drawer.open && v <= 0.001 && self.transfer_ui.remote_drawer.motion.last_target.is_none() {
            1.0
        } else {
            v
        }
    }

    pub(crate) fn tick_remote_drawer_motion(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let target = self.remote_drawer_visible(cx);
        let session = self.tabs.get(self.active).map_or(0, |t| t.session.id);
        let theme = self.theme.read(cx);
        let duration = if theme.reduce_motion || theme.animation_ms == 0 {
            Duration::ZERO
        } else {
            Duration::from_millis((theme.animation_ms as u64).clamp(150, 220))
        };
        let active = self
            .transfer_ui
            .remote_drawer
            .motion
            .advance(target, session, duration, Instant::now());
        if active {
            w.request_animation_frame();
            cx.notify();
        }
    }

    pub(crate) fn close_remote_drawer(&mut self, cx: &mut Context<Self>) {
        if let Some(owner) = crate::workspace_host::remote_drawer_owner(self) {
            let _ = owner.update(cx, |root, cx| root.close_remote_drawer(cx));
            return;
        }
        let rd = &mut self.transfer_ui.remote_drawer;
        if rd.open || rd.active || rd.address_editing || rd.root_picker_open {
            self.restore_list_focus |= rd.active;
            rd.browse_request = crate::next();
            rd.loading = false;
            rd.open = false;
            rd.active = false;
            rd.focus_pending = false;
            rd.address_editing = false;
            rd.root_picker_open = false;
            rd.inline_action = None;
            rd.preview = None;
            cx.notify();
        }
    }

    pub(crate) fn remote_drawer_local_capabilities(
        &self,
        cx: &App,
    ) -> Option<(RemotePermission, bool, bool, bool, bool, bool, bool)> {
        let rd = &self.transfer_ui.remote_drawer;
        if !(self.remote_drawer_visible(cx) && rd.active && rd.source.is_some() && !rd.needs_pairing) {
            return None;
        }
        Some((
            rd.permission,
            !rd.loading && rd.single_selected().is_some(),
            !rd.loading && rd.selection.len() > 0,
            rd.upload_destination().is_ok(),
            rd.history_pos > 0,
            rd.history_pos + 1 < rd.history.len(),
            !rd.current_rel_path.trim_matches('/').is_empty(),
        ))
    }

    pub(crate) fn remote_drawer_is_active(&self, cx: &App) -> bool {
        if crate::workspace_host::remote_drawer_owner(self).is_some() {
            return self.transfer_ui.remote_drawer.owner_active_caps.is_some();
        }
        self.remote_drawer_local_capabilities(cx).is_some()
    }

    pub(crate) fn remote_drawer_active_capabilities(
        &self,
        cx: &App,
    ) -> Option<(RemotePermission, bool, bool, bool, bool, bool, bool)> {
        if crate::workspace_host::remote_drawer_owner(self).is_some() {
            return self.transfer_ui.remote_drawer.owner_active_caps;
        }
        self.remote_drawer_local_capabilities(cx)
    }

    pub(crate) fn with_remote_drawer_owner(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Self, &mut Context<Self>),
    ) {
        if let Some(owner) = crate::workspace_host::remote_drawer_owner(self) {
            let _ = owner.update(cx, |root, cx| f(root, cx));
        } else {
            f(self, cx);
        }
    }

    pub(crate) fn set_remote_drawer_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if let Some(owner) = crate::workspace_host::remote_drawer_owner(self) {
            let _ = owner.update(cx, |root, cx| root.set_remote_drawer_active(active, cx));
            return;
        }
        if self.transfer_ui.remote_drawer.active != active {
            self.transfer_ui.remote_drawer.active = active;
            if !active {
                self.transfer_ui.remote_drawer.focus_pending = false;
                self.transfer_ui.remote_drawer.root_picker_open = false;
                self.transfer_ui.remote_drawer.address_editing = false;
            }
            cx.notify();
        }
    }

    pub(crate) fn remote_drawer_editable_path(&self) -> String {
        let rd = &self.transfer_ui.remote_drawer;
        let rel = rd.current_rel_path.trim_matches('/');
        let root = rd.roots.iter().find(|r| r.id == rd.current_root_id);
        match (root, root.and_then(remote_drive_letter)) {
            (_, Some(drive)) => {
                let drive = drive as char;
                if rel.is_empty() {
                    format!("{drive}:\\")
                } else {
                    format!("{drive}:\\{}", rel.replace('/', "\\"))
                }
            }
            (Some(r), None)
                if matches!(
                    r.kind,
                    fm_transfer::RemoteRootKind::WebDav | fm_transfer::RemoteRootKind::Sftp
                ) =>
            {
                if rel.is_empty() {
                    "/".to_owned()
                } else {
                    format!("/{rel}")
                }
            }
            (Some(r), None) => {
                if rel.is_empty() {
                    r.label.clone()
                } else {
                    format!("{}/{rel}", r.label)
                }
            }
            (None, None) => {
                if rel.is_empty() {
                    "/".to_owned()
                } else {
                    format!("/{rel}")
                }
            }
        }
    }

    pub(crate) fn begin_remote_address_edit(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(owner) = crate::workspace_host::remote_drawer_owner(self) {
            let _ = owner.update(cx, |root, cx| root.begin_remote_address_edit(window, cx));
            return;
        }
        self.request_remote_address_edit(cx);
        self.focus_remote_control(window, cx);
    }

    fn focus_remote_control(&mut self, window: &mut Window, cx: &App) {
        let rd = &mut self.transfer_ui.remote_drawer;
        if !std::mem::take(&mut rd.focus_pending) || !rd.open || !rd.active { return; }
        window.focus(if rd.address_editing {
            &rd.address_input.read(cx).focus
        } else if rd.inline_action.is_some() {
            &rd.inline_input.read(cx).focus
        } else {
            &rd.focus
        });
    }

    fn request_remote_address_edit(&mut self, cx: &mut Context<Self>) {
        let rd = &self.transfer_ui.remote_drawer;
        if !self.remote_drawer_visible(cx) || rd.source.is_none() || rd.needs_pairing
            || rd.inline_action.is_some() { return; }
        let text = (!rd.address_editing).then(|| self.remote_drawer_editable_path());
        let rd = &mut self.transfer_ui.remote_drawer;
        rd.cancel_address_lookup();
        rd.active = true;
        rd.address_editing = true;
        rd.focus_pending = true;
        rd.root_picker_open = false;
        rd.error = None;
        rd.address_input.update(cx, |i, cx| {
            if let Some(text) = text { i.buffer.text = text; }
            i.select_all();
            i.validation_error = None;
            cx.notify();
        });
        cx.notify();
    }

    pub(crate) fn commit_remote_address_edit(&mut self, cx: &mut Context<Self>) {
        if !self.transfer_ui.remote_drawer.address_editing {
            return;
        }
        let raw = self
            .transfer_ui
            .remote_drawer
            .address_input
            .read(cx)
            .buffer
            .text
            .clone();
        self.go_to_remote_address(&raw, cx);
    }

    fn go_to_remote_address(&mut self, raw: &str, cx: &mut Context<Self>) {
        let rd = &mut self.transfer_ui.remote_drawer;
        rd.cancel_address_lookup();
        rd.address_editing = false;
        rd.focus_pending = true;
        rd.error = None;
        cx.notify();
        if !rd.open || rd.needs_pairing || !rd.permission.can_browse() {
            return;
        }
        let Some(path) = remote_clipboard_path(raw).or_else(|| raw.trim().is_empty().then_some("/")) else {
            rd.error = Some(l10n(
                "请输入一个远端文件或文件夹的路径。", "請輸入一個遠端檔案或資料夾的路徑。",
                "Enter one remote file or folder path.", "リモートのファイルまたはフォルダーのパスを 1 つ入力してください。",
            ).into());
            return;
        };
        let (root, rel) = match resolve_remote_address_input(path, &rd.roots, &rd.current_root_id, &rd.current_rel_path) {
            Ok(resolved) => resolved,
            Err(msg) => { rd.error = Some(msg); return; }
        };
        if !rd.roots.iter().any(|r| r.id == root) { return; }
        if rel.is_empty() || matches!(path.rsplit(['/', '\\']).next(), Some("" | "." | ".."))
            || (root == rd.current_root_id && rel == rd.current_rel_path)
        {
            self.remote_drawer_navigate(root, rel, true, cx);
            return;
        }

        // A cached child already has a type. For an arbitrary pasted path ask
        // the peer for its parent, without changing the visible folder or history.
        let Some(source) = rd.source.clone() else { return };
        let parent = rel.rsplit_once('/').map_or("", |(parent, _)| parent);
        if !rd.loading && root == rd.current_root_id && parent == rd.current_rel_path
            && let Some(entry) = remote_address_entry(&rd.entries, &rel, &source)
        {
            if entry.is_dir {
                self.remote_drawer_navigate(root, rel, true, cx);
            } else {
                let file = entry.rel_path.clone();
                self.remote_drawer_download(file, cx);
            }
            return;
        }
        let Some(service) = self.transfer_ui.service.clone() else { return };
        let request = crate::next();
        rd.browse_request = request;
        rd.address_lookup = Some(request);
        rd.loading = true;
        let local = self.active_remote_destination(cx);
        let session = self.tabs[self.active].session.id;
        let rx = service.remote_list_dir(source.clone(), root.clone(), parent.to_owned());
        let lookup_source = source.clone();
        let lookup = cx.background_executor().spawn(async move {
            let list = rx.await.ok()?.ok()?;
            remote_address_entry(&list, &rel, &lookup_source).cloned()
        });
        cx.spawn(async move |this, cx| {
            let result = lookup.await;
            let _ = this.update(cx, |s, cx| {
                let rd = &mut s.transfer_ui.remote_drawer;
                if !rd.open || rd.browse_request != request || rd.source.as_ref() != Some(&source) {
                    return;
                }
                rd.address_lookup = None;
                rd.loading = false;
                cx.notify();
                if rd.address_editing || rd.needs_pairing || !rd.permission.can_browse()
                    || !rd.roots.iter().any(|r| r.id == root)
                    || s.tabs[s.active].session.id != session || !s.remote_drawer_visible(cx)
                {
                    return;
                }
                let Some(entry) = result else {
                    s.transfer_ui.remote_drawer.error = Some(l10n(
                        "找不到远端项目或没有访问权限，请检查路径和共享范围。",
                        "找不到遠端項目或沒有存取權，請檢查路徑和共用範圍。",
                        "Remote item unavailable. Check the path and sharing permissions.",
                        "リモートの項目にアクセスできません。パスと共有範囲を確認してください。",
                    ).into());
                    return;
                };
                if entry.is_dir {
                    s.remote_drawer_navigate(root, entry.rel_path, true, cx);
                    return;
                }
                let Some((target, ticket, owner)) = local else {
                    s.remote_destination_required(cx);
                    return;
                };
                if !s.active_remote_destination(cx).is_some_and(|(now, current, pane)|
                    now == target && current == ticket && pane.entity_id() == owner.entity_id())
                {
                    s.operation_error(l10n(
                        "本机目录已变化，未下载文件。", "本機資料夾已變更，未下載檔案。",
                        "The local folder changed. No file was downloaded.",
                        "ローカルフォルダーが変わったため、ダウンロードを中止しました。",
                    ).into(), cx);
                    return;
                }
                let response = service.remote_download_entries(source, root, vec![entry], target.clone());
                Self::refresh_remote_copy(response, owner, target, cx);
            });
        }).detach();
    }

    pub(crate) fn cancel_remote_address_edit(&mut self, cx: &mut Context<Self>) {
        if self.transfer_ui.remote_drawer.address_editing {
            self.transfer_ui.remote_drawer.address_editing = false;
            cx.notify();
        }
    }

    pub(crate) fn dismiss_transfer_popups(&mut self, cx: &mut Context<Self>) -> bool {
        let had = self.transfer_ui.has_any_popup()
            || self.transfer_ui.remote_drawer.root_picker_open
            || self.transfer_ui.remote_drawer.address_editing
            || self.transfer_ui.remote_drawer.inline_action.is_some()
            || self.transfer_ui.remote_drawer.preview.is_some();
        let rd = &mut self.transfer_ui.remote_drawer;
        rd.focus_pending |= rd.active && (rd.address_editing || rd.inline_action.is_some());
        self.transfer_ui.quick_send_open = false;
        self.transfer_ui.web_drop_modal_open = false;
        self.transfer_ui.server_modal = None;
        self.transfer_ui.remote_drawer.root_picker_open = false;
        self.transfer_ui.remote_drawer.address_editing = false;
        self.transfer_ui.remote_drawer.inline_action = None;
        self.transfer_ui.remote_drawer.preview = None;
        if had {
            cx.notify();
        }
        had
    }

    pub(crate) fn send_paths_to_peer(
        &mut self,
        peer_id: String,
        sources: Vec<PathBuf>,
        target_root: Option<(String, String, String)>,
        cx: &mut Context<Self>,
    ) {
        self.init_transfer_runtime(cx);
        if sources.is_empty() {
            self.record_transfer_notice(
                l10n(
                    "请先选择要发送的文件或文件夹",
                    "請先選擇要傳送的檔案或資料夾",
                    "Select files or folders to send first",
                    "送信するファイルまたはフォルダーを選択してください",
                )
                .into(),
                cx,
            );
            return;
        }
        let Some(svc) = &self.transfer_ui.service else {
            return;
        };
        let pin = {
            let p = &self.preferences.read(cx).prefs.transfer;
            if p.require_pin && !p.pin.is_empty() {
                Some(p.pin.clone())
            } else {
                None
            }
        };
        match svc.send_files(peer_id, sources, target_root, pin) {
            Ok(_) => {
                self.transfer_ui.quick_send_open = false;
                self.transfer_ui.snapshot = svc.snapshot();
                self.sync_transfer_history(cx);
                cx.notify();
            }
            Err(e) => {
                self.record_transfer_notice(fm_settings::localization::format("发送失败：{e}", &[("e", e.to_string())]), cx);
            }
        }
    }

    pub(crate) fn record_transfer_notice(&mut self, message: String, cx: &mut Context<Self>) {
        let notify = self.is_primary && self.preferences.read(cx).prefs.operations.notify;
        self.history_panel.update(cx, |panel, cx| panel.push_transfer_notice(message, notify, cx));
        cx.notify();
    }

    pub(crate) fn sync_transfer_history(&self, cx: &mut Context<Self>) {
        let snapshot = &self.transfer_ui.snapshot;
        let pending = snapshot.incoming_transfers.len() + snapshot.incoming_pairings.len();
        self.history_panel.update(cx, |panel, cx| {
            panel.sync_transfer_tasks(&snapshot.tasks, pending, self.is_primary, cx);
        });
    }

    pub(crate) fn open_transfer_record(&mut self, key: Option<&str>, cx: &mut Context<Self>) {
        if !self.show_history {
            self.operation_details_from(None, cx);
        }
        self.history_panel.update(cx, |panel, cx| {
            panel.reveal_transfer_record(key, cx);
        });
        cx.notify();
    }

    pub(crate) fn trigger_manual_peer_probe(&mut self, cx: &mut Context<Self>) {
        self.init_transfer_runtime(cx);
        let addr = self
            .transfer_ui
            .manual_ip_input
            .read(cx)
            .buffer
            .text
            .trim()
            .to_owned();
        if addr.is_empty() {
            self.transfer_ui.manual_error = Some(
                l10n(
                    "请输入 IP 或 IP:端口",
                    "請輸入 IP 或 IP:連接埠",
                    "Enter IP or IP:Port",
                    "IP または IP:ポートを入力してください",
                )
                .into(),
            );
            cx.notify();
            return;
        }
        let Some(svc) = self.transfer_ui.service.clone() else {
            return;
        };
        self.transfer_ui.manual_connecting = true;
        self.transfer_ui.manual_error = None;
        cx.notify();
        let rx = svc.probe_manual_peer(addr);
        cx.spawn(async move |this, cx| {
            let res = rx.await;
            let _ = this.update(cx, |s, cx| {
                s.transfer_ui.manual_connecting = false;
                match res {
                    Ok(Ok(peer)) => {
                        s.transfer_ui.manual_error = None;
                        s.transfer_ui.snapshot = svc.snapshot();
                        s.record_transfer_notice(fm_settings::localization::format("已发现并连接设备：{}", &[("0", (peer.alias).to_string())]), cx);
                    }
                    Ok(Err(e)) => {
                        s.transfer_ui.manual_error = Some(e);
                    }
                    Err(_) => {
                        s.transfer_ui.manual_error = Some(fm_settings::localization::tr("探测任务中断").into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn start_web_drop_with_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.open_transfer_hub_window(paths, HubTab::QrDrop, cx);
    }

    pub(crate) fn start_web_drop_for_selection(&mut self, cx: &mut Context<Self>) {
        self.prepare_transfer(self.transfer_source(cx), cx, Self::start_web_drop_with_paths);
    }

    pub(crate) fn open_remote_peer(&mut self, peer_id: String, cx: &mut Context<Self>) {
        if let Some(owner) = crate::workspace_host::remote_drawer_owner(self) {
            let _ = owner.update(cx, |root, cx| root.open_remote_peer(peer_id, cx));
            return;
        }
        self.init_transfer_runtime(cx);
        self.dismiss_transfer_popups(cx);
        if crate::workspace_host::inspector_visible(self) {
            crate::workspace_host::toggle_inspector(self, cx);
        }
        let peer = self
            .transfer_ui
            .snapshot
            .peers
            .iter()
            .find(|p| p.id == peer_id)
            .cloned();
        let Some(peer) = peer else {
            return;
        };
        if !peer.supports_fmlink() {
            // LocalSend-only peer: open Quick Send focused on it!
            self.open_quick_send_for_selection(cx);
            self.transfer_ui.expanded_peer_id = Some(peer.id);
            cx.notify();
            return;
        }
        let rd = &mut self.transfer_ui.remote_drawer;
        rd.open = true;
        rd.active = true;
        rd.focus_pending = true;
        rd.root_picker_open = false;
        rd.source = Some(RemoteSource::FmLink {
            peer_id: peer.id.clone(),
        });
        rd.title = peer.alias.clone();
        rd.protocol_badge = format!("FM-Link QUIC · {}", peer.ip);
        rd.permission = peer.permission;
        rd.error = None;
        rd.preview = None;
        rd.inline_action = None;
        rd.selection.clear();
        rd.history.clear();
        rd.history_pos = 0;
        rd.needs_pairing = false;
        rd.pairing_status = None;
        rd.roots.clear();
        rd.entries.clear();
        self.close_file_context(cx);
        self.remote_drawer_load_roots(cx);
    }

    pub(crate) fn open_remote_webdav(&mut self, server_id: String, cx: &mut Context<Self>) {
        if let Some(owner) = crate::workspace_host::remote_drawer_owner(self) {
            let _ = owner.update(cx, |root, cx| root.open_remote_webdav(server_id, cx));
            return;
        }
        self.init_transfer_runtime(cx);
        self.dismiss_transfer_popups(cx);
        if crate::workspace_host::inspector_visible(self) {
            crate::workspace_host::toggle_inspector(self, cx);
        }
        let server = self
            .preferences
            .read(cx)
            .prefs
            .transfer
            .webdav_servers
            .iter()
            .find(|s| s.id == server_id)
            .cloned();
        let Some(server) = server else {
            return;
        };
        let rd = &mut self.transfer_ui.remote_drawer;
        rd.open = true;
        rd.active = true;
        rd.focus_pending = true;
        rd.root_picker_open = false;
        rd.source = Some(RemoteSource::WebDav { server_id });
        rd.title = server.label;
        rd.protocol_badge = "WebDAV".into();
        rd.permission = RemotePermission::ReadWriteRecycle;
        rd.needs_pairing = false;
        rd.error = None;
        rd.preview = None;
        rd.inline_action = None;
        rd.history.clear();
        rd.history_pos = 0;
        self.remote_drawer_load_roots(cx);
    }

    pub(crate) fn open_remote_sftp(&mut self, server_id: String, cx: &mut Context<Self>) {
        if let Some(owner) = crate::workspace_host::remote_drawer_owner(self) {
            let _ = owner.update(cx, |root, cx| root.open_remote_sftp(server_id, cx));
            return;
        }
        self.init_transfer_runtime(cx);
        self.dismiss_transfer_popups(cx);
        if crate::workspace_host::inspector_visible(self) {
            crate::workspace_host::toggle_inspector(self, cx);
        }
        let server = self
            .preferences
            .read(cx)
            .prefs
            .transfer
            .sftp_servers
            .iter()
            .find(|s| s.id == server_id)
            .cloned();
        let Some(server) = server else {
            return;
        };
        let rd = &mut self.transfer_ui.remote_drawer;
        rd.open = true;
        rd.active = true;
        rd.focus_pending = true;
        rd.root_picker_open = false;
        rd.source = Some(RemoteSource::Sftp { server_id });
        rd.title = server.label;
        rd.protocol_badge = format!("SFTP · {}:{}", server.host, server.port);
        rd.permission = RemotePermission::ReadWriteRecycle;
        rd.needs_pairing = false;
        rd.error = None;
        rd.preview = None;
        rd.inline_action = None;
        rd.history.clear();
        rd.history_pos = 0;
        self.remote_drawer_load_roots(cx);
    }

    pub(crate) fn remote_drawer_request_pairing(&mut self, cx: &mut Context<Self>) {
        let Some(svc) = self.transfer_ui.service.clone() else {
            return;
        };
        let Some(RemoteSource::FmLink { peer_id }) = self.transfer_ui.remote_drawer.source.clone()
        else {
            return;
        };
        self.transfer_ui.remote_drawer.pairing_busy = true;
        self.transfer_ui.remote_drawer.pairing_status = Some(
            l10n(
                "已发送配对请求，等待对方在屏幕上点击「批准配对」...",
                "已傳送配對要求，等待對方在螢幕上點擊「核准配對」...",
                "Pairing request sent. Waiting for peer approval...",
                "ペアリング要求を送信しました。相手側の承認を待っています...",
            )
            .into(),
        );
        self.transfer_ui.remote_drawer.error = None;
        cx.notify();
        let rx = svc.request_pairing(peer_id, RemotePermission::ReadWriteRecycle);
        cx.spawn(async move |this, cx| {
            let res = rx.await;
            let _ = this.update(cx, |s, cx| {
                s.transfer_ui.remote_drawer.pairing_busy = false;
                match res {
                    Ok(Ok((_code, granted))) => {
                        s.transfer_ui.remote_drawer.needs_pairing = false;
                        s.transfer_ui.remote_drawer.permission = granted;
                        s.transfer_ui.remote_drawer.pairing_status = None;
                        s.transfer_ui.snapshot = svc.snapshot();
                        s.remote_drawer_load_roots(cx);
                    }
                    Ok(Err(e)) => {
                        s.transfer_ui.remote_drawer.pairing_status = None;
                        s.transfer_ui.remote_drawer.error = Some(e);
                    }
                    Err(_) => {
                        s.transfer_ui.remote_drawer.pairing_status = None;
                        s.transfer_ui.remote_drawer.error = Some(fm_settings::localization::tr("配对请求中断").into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn remote_drawer_load_roots(&mut self, cx: &mut Context<Self>) {
        self.load_remote_roots(false, cx);
    }

    fn load_remote_roots(&mut self, keep_location: bool, cx: &mut Context<Self>) {
        let Some(source) = self.transfer_ui.remote_drawer.source.clone() else {
            return;
        };
        let drawer = &mut self.transfer_ui.remote_drawer;
        let request = crate::next();
        drawer.browse_request = request;
        let service = self.transfer_ui.service.as_ref();
        drawer.loading = service.is_some();
        drawer.error = service.is_none().then(|| fm_settings::localization::tr("跨设备传输服务尚未启动").into());
        // Never present the previous source's files as the contents of a new
        // destination, including when the local service could not start.
        if !keep_location || service.is_none() {
            drawer.current_root_id.clear();
            drawer.current_rel_path.clear();
            drawer.roots.clear();
            drawer.selection.clear();
            drawer.entries.clear();
        } else {
            drawer.selection.cancel();
        }
        cx.notify();
        let Some(svc) = service else { return };
        let rx = svc.remote_list_roots(source.clone());
        cx.spawn(async move |this, cx| {
            let res = rx.await;
            let _ = this.update(cx, |s, cx| {
                let drawer = &mut s.transfer_ui.remote_drawer;
                if !drawer.open || drawer.browse_request != request || drawer.source.as_ref() != Some(&source) {
                    return;
                }
                match res {
                    Ok(Ok((roots, perm))) => {
                        drawer.needs_pairing = false;
                        drawer.permission = perm;
                        let current = roots.iter().any(|root| root.id == drawer.current_root_id);
                        let initial = roots
                            .iter()
                            .find(|r| r.kind != fm_transfer::RemoteRootKind::Inbox)
                            .or_else(|| roots.first()).map(|root| root.id.clone());
                        drawer.roots = roots;
                        if current {
                            let (root, rel) = (drawer.current_root_id.clone(), drawer.current_rel_path.clone());
                            s.remote_drawer_navigate(root, rel, false, cx);
                        } else if let Some(root) = initial {
                            s.remote_drawer_navigate(root, String::new(), true, cx);
                        } else {
                            drawer.loading = false;
                            drawer.current_root_id.clear();
                            drawer.current_rel_path.clear();
                            drawer.selection.clear();
                            drawer.entries.clear();
                        }
                    }
                    Ok(Err(e)) => {
                        drawer.loading = false;
                        if e.contains("配对") || e.contains("权限") || e.contains("信任") || e.contains("unpaired") {
                            drawer.needs_pairing = true;
                            drawer.error = None;
                            drawer.roots.clear();
                            drawer.selection.clear();
                            drawer.entries.clear();
                        } else {
                            s.transfer_ui.remote_drawer.error = Some(e);
                        }
                    }
                    Err(_) => {
                        s.transfer_ui.remote_drawer.loading = false;
                        s.transfer_ui.remote_drawer.error = Some(fm_settings::localization::tr("连接中断").into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn remote_drawer_navigate(
        &mut self,
        root_id: String,
        rel_path: String,
        push_history: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(svc) = self.transfer_ui.service.clone() else {
            return;
        };
        let Some(source) = self.transfer_ui.remote_drawer.source.clone() else {
            return;
        };
        let rd = &mut self.transfer_ui.remote_drawer;
        let request = crate::next();
        rd.browse_request = request;
        if rd.current_root_id != root_id || rd.current_rel_path != rel_path {
            rd.entries.clear();
            rd.selection.clear();
            rd.scroll.set_offset(point(px(0.), px(0.)));
        } else {
            rd.selection.cancel();
        }
        rd.current_root_id = root_id.clone();
        rd.current_rel_path = rel_path.clone();
        rd.preview = None;
        rd.inline_action = None;
        rd.root_picker_open = false;
        rd.address_editing = false;
        rd.loading = true;
        rd.error = None;
        if push_history {
            if rd.history_pos + 1 < rd.history.len() {
                rd.history.truncate(rd.history_pos + 1);
            }
            if rd.history.last() != Some(&(root_id.clone(), rel_path.clone())) {
                rd.history.push((root_id.clone(), rel_path.clone()));
                rd.history_pos = rd.history.len().saturating_sub(1);
            }
        }
        cx.notify();

        let rx = svc.remote_list_dir(source.clone(), root_id, rel_path);
        cx.spawn(async move |this, cx| {
            let res = rx.await;
            let _ = this.update(cx, |s, cx| {
                let drawer = &mut s.transfer_ui.remote_drawer;
                if !drawer.open || drawer.browse_request != request || drawer.source.as_ref() != Some(&source) {
                    return;
                }
                drawer.loading = false;
                match res {
                    Ok(Ok(entries)) => {
                        drawer.selection.retain(entries.iter().map(|entry| entry.rel_path.clone()));
                        drawer.entries = entries;
                        drawer.error = None;
                    }
                    Ok(Err(e)) => {
                        s.transfer_ui.remote_drawer.error = Some(e);
                    }
                    Err(_) => {
                        s.transfer_ui.remote_drawer.error = Some(fm_settings::localization::tr("读取远端目录超时").into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn remote_drawer_refresh(&mut self, cx: &mut Context<Self>) {
        self.load_remote_roots(true, cx);
    }

    pub(crate) fn remote_drawer_up(&mut self, cx: &mut Context<Self>) {
        let rel = self
            .transfer_ui
            .remote_drawer
            .current_rel_path
            .trim_matches('/');
        if rel.is_empty() {
            return;
        }
        let parent = rel.rsplit_once('/').map_or(String::new(), |(p, _)| p.to_owned());
        let rid = self.transfer_ui.remote_drawer.current_root_id.clone();
        self.remote_drawer_navigate(rid, parent, true, cx);
    }

    pub(crate) fn remote_drawer_history(&mut self, forward: bool, cx: &mut Context<Self>) {
        let rd = &mut self.transfer_ui.remote_drawer;
        if rd.history.is_empty() {
            return;
        }
        let next = if forward {
            if rd.history_pos + 1 < rd.history.len() {
                rd.history_pos + 1
            } else {
                return;
            }
        } else if rd.history_pos > 0 {
            rd.history_pos - 1
        } else {
            return;
        };
        rd.history_pos = next;
        let (rid, rel) = rd.history[next].clone();
        self.remote_drawer_navigate(rid, rel, false, cx);
    }

    pub(crate) fn remote_drawer_begin_new_folder(&mut self, cx: &mut Context<Self>) {
        self.begin_remote_name(RemoteInlineAction::NewFolder, cx);
    }

    pub(crate) fn remote_drawer_begin_rename(&mut self, cx: &mut Context<Self>) {
        let rd = &self.transfer_ui.remote_drawer;
        if let Some(path) = rd.single_selected()
            && let Some(entry) = rd.entries.iter().find(|e| e.rel_path == path)
        {
            self.begin_remote_name(RemoteInlineAction::Rename {
                rel_path: path, original: entry.name.clone(),
            }, cx);
        }
    }

    fn begin_remote_name(&mut self, action: RemoteInlineAction, cx: &mut Context<Self>) {
        let rd = &mut self.transfer_ui.remote_drawer;
        if let Err(reason) = rd.upload_destination() {
            self.operation_error(reason.to_owned(), cx);
            return;
        }
        let text = match &action {
            RemoteInlineAction::NewFolder => fm_settings::localization::tr("新建文件夹").to_owned(),
            RemoteInlineAction::Rename { original, .. } => original.clone(),
        };
        rd.address_editing = false;
        rd.root_picker_open = false;
        rd.active = true;
        rd.focus_pending = true;
        rd.inline_action = Some(action);
        rd.inline_input.update(cx, |i, cx| {
            i.buffer.marked = None;
            i.buffer.text = text;
            i.select_all();
            i.validation_error = None;
            cx.notify();
        });
        cx.notify();
    }

    pub(crate) fn remote_drawer_commit_inline(&mut self, cx: &mut Context<Self>) {
        let drawer = &mut self.transfer_ui.remote_drawer;
        let Some(action) = drawer.inline_action.as_ref() else { return };
        let input = drawer.inline_input.read(cx);
        if input.buffer.marked.is_some() { return; }
        let value = input.buffer.text.trim().to_owned();
        let target = match drawer.upload_destination() {
            Ok(target) => target,
            Err(reason) => { self.operation_error(reason.to_owned(), cx); return; }
        };
        let Some(svc) = self.transfer_ui.service.clone() else {
            self.operation_error(fm_settings::localization::tr("remote.disconnected").into(), cx);
            return;
        };
        let unchanged = matches!(action, RemoteInlineAction::Rename { original, .. } if *original == value);
        let Some(action) = drawer.inline_action.take() else { return };
        drawer.focus_pending = true;
        cx.notify();
        if value.is_empty() || unchanged { return; }
        let request = drawer.browse_request;
        let source = target.source.clone();
        let rx = match action {
            RemoteInlineAction::NewFolder => svc.remote_mkdir(source, target.root, target.directory, value),
            RemoteInlineAction::Rename { rel_path, .. } => svc.remote_rename(source, target.root, rel_path, value),
        };
        cx.spawn(async move |this, cx| {
            let result = rx.await;
            let _ = this.update(cx, |s, cx| {
                let drawer = &s.transfer_ui.remote_drawer;
                let current = drawer.open && drawer.browse_request == request
                    && drawer.source.as_ref() == Some(&target.source);
                match result {
                    Ok(Ok(())) if current => s.remote_drawer_refresh(cx),
                    Ok(Ok(())) => {}
                    other => {
                        let msg = other.ok().and_then(Result::err).unwrap_or_else(||
                            fm_settings::localization::tr("remote.operation_unconfirmed").into());
                        if current { s.transfer_ui.remote_drawer.error = Some(msg.clone()); }
                        s.operation_error(msg, cx);
                    }
                }
            });
        }).detach();
    }

    pub(crate) fn remote_drawer_recycle_selected(&mut self, cx: &mut Context<Self>) {
        let drawer = &self.transfer_ui.remote_drawer;
        if !drawer.open || drawer.loading || drawer.needs_pairing || !drawer.permission.can_recycle() {
            return;
        }
        let Some(source) = drawer.source.clone() else { return };
        let entries: Vec<_> = drawer
            .entries
            .iter()
            .filter(|entry| drawer.selection.contains(&entry.rel_path))
            .cloned()
            .collect();
        if entries.is_empty() {
            return;
        }
        let request = drawer.browse_request;
        let root_id = drawer.current_root_id.clone();
        let recycle = matches!(source, RemoteSource::FmLink { .. });
        if recycle {
            self.remove_remote_items(source, root_id, entries, true, cx);
            return;
        }

        let Some(owner) = self.session_window else { return };
        let browser = cx.weak_entity();
        let title = self.transfer_ui.remote_drawer.title.clone();
        let count = entries.len();
        cx.defer(move |cx| {
            let details = if count == 1 {
                format!("{title}\n{}", entries[0].rel_path)
            } else {
                let preview: String = entries
                    .iter()
                    .take(5)
                    .map(|e| e.rel_path.as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                if count > 5 {
                    let total = fm_settings::localization::format("…共 {count} 项", &[("count", count.to_string())]);
                    format!("{title}\n{preview}\n{total}")
                } else {
                    format!("{title}\n{preview}")
                }
            };
            let prompt_title = if count == 1 {
                l10n(
                    "从服务器删除此项？", "從伺服器刪除此項目？",
                    "Delete this item from the server?", "サーバーからこの項目を削除しますか？",
                )
            } else {
                l10n(
                    "从服务器删除所选项目？", "從伺服器刪除所選項目？",
                    "Delete selected items from the server?", "サーバーから選択項目を削除しますか？",
                )
            };
            let Ok(response) = owner.update(cx, |_, window, cx| window.prompt(
                PromptLevel::Warning,
                prompt_title,
                Some(&details),
                &[
                    PromptButton::cancel(fm_settings::localization::tr("取消")),
                    PromptButton::new(fm_settings::localization::tr("删除")),
                ],
                cx,
            )) else { return };
            cx.spawn(async move |cx| {
                if !matches!(response.await, Ok(1)) {
                    return;
                }
                let _ = browser.update(cx, |host, cx| {
                    let live_entries: Vec<_> = {
                        let drawer = &host.transfer_ui.remote_drawer;
                        if !drawer.open || drawer.loading || drawer.needs_pairing || drawer.browse_request != request || !drawer.permission.can_recycle()
                            || drawer.source.as_ref() != Some(&source) || drawer.current_root_id != root_id
                        {
                            return;
                        }
                        entries
                            .iter()
                            .filter(|entry| {
                                drawer.entries.iter().any(|item| item.rel_path == entry.rel_path && item.is_dir == entry.is_dir)
                            })
                            .cloned()
                            .collect()
                    };
                    host.remove_remote_items(source, root_id, live_entries, false, cx);
                });
            }).detach();
        });
    }

    fn remove_remote_items(
        &mut self,
        source: RemoteSource,
        root_id: String,
        entries: Vec<RemoteEntry>,
        recycle: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(service) = &self.transfer_ui.service else { return };
        let title = if recycle {
            l10n("移到对方回收站", "移到對方資源回收筒", "Move to the remote Recycle Bin", "リモートのごみ箱に移動")
        } else {
            l10n("从服务器删除", "從伺服器刪除", "Delete from server", "サーバーから削除")
        };
        let request = self.transfer_ui.remote_drawer.browse_request;
        // Keep an individual outcome per file. Refresh once after all replies,
        // not after the first completion while other items are still present.
        let responses: Vec<_> = entries.into_iter().map(|entry| {
            let response = service.remote_recycle_or_delete(source.clone(), root_id.clone(),
                vec![(entry.rel_path, entry.is_dir)]);
            let key = self.history_panel.update(cx, |panel, cx| {
                panel.begin_remote_activity(title, entry.name, crate::ui_catalog::Glyph::Recycle, cx)
            });
            (key, response)
        }).collect();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let mut changed = false;
            for (key, response) in responses {
                let result = response.await.unwrap_or_else(|_| Err(
                    l10n("删除结果未确认，请刷新目录核对。", "刪除結果未確認，請重新整理目錄核對。",
                        "Deletion is unconfirmed. Refresh the directory to check.",
                        "削除結果は未確認です。フォルダーを更新して確認してください。").into()));
                changed |= result.is_ok();
                let _ = this.update(cx, |host, cx| {
                    host.history_panel.update(cx, |panel, cx| panel.finish_remote_activity(&key, result, cx));
                    cx.notify();
                });
            }
            if changed {
                let _ = this.update(cx, |host, cx| {
                    let drawer = &host.transfer_ui.remote_drawer;
                    if drawer.open && drawer.browse_request == request && drawer.source.as_ref() == Some(&source) {
                        host.remote_drawer_refresh(cx);
                    }
                });
            }
        }).detach();
    }

    pub(crate) fn remote_drawer_upload_local_paths(
        &mut self,
        paths: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            return;
        }
        match self.transfer_ui.remote_drawer.upload_destination() {
            Ok(destination) => self.upload_remote_paths(destination, paths, cx),
            Err(error) => self.record_transfer_notice(error.into(), cx),
        }
    }

    fn remote_drawer_upload_drag(&mut self, drag: &FileDrag, folder: Option<String>, cx: &mut Context<Self>) {
        let request = self.transfer_ui.remote_drawer.browse_request;
        let destination = match self.transfer_ui.remote_drawer.upload_destination_for(folder.as_deref()) {
            Ok(destination) => destination,
            Err(error) => {
                self.record_transfer_notice(error.into(), cx);
                return;
            }
        };
        let target = self.endpoint_for(&destination.source, cx);
        self.remote_drawer_upload_source(
            Ok(Some(TransferSource::drag(drag))), request, folder, destination, target, cx,
        );
    }

    fn remote_drawer_upload_source(
        &mut self,
        source: TransferSelection,
        request: u64,
        folder: Option<String>,
        destination: UploadDestination,
        target: Option<Endpoint>,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = target else {
            self.transfer_destination_changed(cx);
            return;
        };
        self.prepare_transfer(source, cx, move |host, paths, cx| {
            let drawer = &host.transfer_ui.remote_drawer;
            if drawer.browse_request != request
                || drawer.upload_destination_for(folder.as_deref()).ok().as_ref() != Some(&destination)
                || !host.endpoint_current(&target, cx)
            {
                host.transfer_destination_changed(cx);
                return;
            }
            if !paths.is_empty() {
                host.upload_remote_paths(destination, paths, cx);
            }
        });
    }

    fn upload_remote_paths(&mut self, destination: UploadDestination, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let Some(svc) = self.transfer_ui.service.clone() else {
            self.record_transfer_notice(fm_settings::localization::tr("文件传输服务未连接").into(), cx);
            return;
        };
        let rx = svc.remote_upload_files(destination.source.clone(), destination.root.clone(), destination.directory.clone(), paths);
        cx.spawn(async move |this, cx| {
            let result = rx.await.unwrap_or_else(|_| Err(fm_settings::localization::tr("远端传输结果未收到").into()));
            let _ = this.update(cx, |s, cx| {
                s.transfer_ui.snapshot = svc.snapshot();
                s.sync_transfer_history(cx);
                let drawer = &s.transfer_ui.remote_drawer;
                let same_folder = drawer.open && drawer.source.as_ref() == Some(&destination.source)
                    && drawer.current_root_id == destination.root && drawer.current_rel_path == destination.directory;
                match result {
                    Ok(()) if same_folder => s.remote_drawer_navigate(destination.root, destination.directory, false, cx),
                    Err(error) if same_folder => {
                        s.transfer_ui.remote_drawer.error = Some(error);
                    }
                    Err(error) => s.record_transfer_notice(error, cx),
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn copy_remote_selection(&mut self, cx: &mut Context<Self>) {
        let Some(selection) = self.transfer_ui.remote_drawer.capture(None) else { return; };
        let Some(service) = self.transfer_ui.service.clone() else { return; };
        match fm_platform_windows::file_clipboard::write_remote_copy(self.native_handle) {
            Ok(sequence) => cx.set_global(RemoteClipboard { sequence, service, selection }),
            Err(error) => self.operation_error(error.to_string(), cx),
        }
    }

    pub(crate) fn remote_paste_request(&self) -> Option<u64> {
        let drawer = &self.transfer_ui.remote_drawer;
        drawer.upload_destination().ok().map(|_| drawer.browse_request)
    }

    pub(crate) fn paste_local_files_into_remote(&mut self, cx: &mut Context<Self>) {
        let Some(request) = self.remote_paste_request() else {
            self.operation_error(fm_settings::localization::tr("当前目录尚未就绪").into(), cx);
            return;
        };
        if !self.wait_for_file_clipboard(crate::clipboard_transfer::PasteTarget::Remote(request), cx) {
            self.paste_remote_sequence(request, None, 0, cx);
        }
    }

    pub(crate) fn paste_remote_sequence(&mut self, request: u64, expected: Option<u32>, attempt: usize, cx: &mut Context<Self>) {
        let sequence = fm_platform_windows::file_clipboard::sequence();
        match fm_platform_windows::file_clipboard::read(self.native_handle) {
            Ok(files) if expected.is_some_and(|seq| seq != files.sequence) =>
                self.operation_error(fm_settings::localization::tr("operation.clipboard_changed").into(), cx),
            Ok(files) if !files.cut => self.remote_drawer_upload_local_paths(files.paths, cx),
            Err(e) if e.raw_os_error() == Some(5) => self.retry_clipboard_read(
                crate::clipboard_transfer::PasteTarget::Remote(request), expected, sequence, attempt, e, cx),
            _ => self.operation_error(l10n(
                "请复制本地文件后再粘贴到远端。", "請複製本機檔案後再貼到遠端。",
                "Copy local files before pasting them into the remote pane.", "ローカルファイルをコピーしてから貼り付けてください。",
            ).into(), cx),
        }
    }

    pub(crate) fn paste_remote_selection(&mut self, target: &LocatedFile, cx: &mut Context<Self>) -> bool {
        if !remote_clipboard_available(cx) { return false; }
        let copy = cx.global::<RemoteClipboard>();
        let response = copy.service.remote_download_entries(
            copy.selection.source.clone(), copy.selection.root_id.clone(),
            copy.selection.entries.clone(), target.clone(),
        );
        Self::refresh_remote_copy(response, cx.weak_entity(), target.clone(), cx);
        true
    }

    pub(crate) fn remote_drawer_download_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(selection) = self.transfer_ui.remote_drawer.capture(None) {
            self.copy_remote_to_active_local(selection, cx);
        }
    }

    fn remote_drawer_download(&mut self, path: String, cx: &mut Context<Self>) {
        if let Some(selection) = self.transfer_ui.remote_drawer.capture(Some(&path)) {
            self.copy_remote_to_active_local(selection, cx);
        }
    }

    fn active_remote_destination(&self, cx: &Context<Self>) -> Option<(LocatedFile, fm_contracts::Ticket, WeakEntity<Self>)> {
        let tab = &self.tabs[self.active];
        let peer = tab.panes.model.active_index().checked_sub(1)
            .and_then(|index| tab.panes.model.peers.get(index));
        let local = peer.map_or(self, |entity| entity.read(cx));
        let (target, ticket) = local.ready_paste_target(cx)?;
        let owner = peer.map_or_else(|| cx.weak_entity(), |entity| entity.downgrade());
        Some((target, ticket, owner))
    }

    fn remote_destination_required(&mut self, cx: &mut Context<Self>) {
        self.operation_error(l10n(
            "请先在本地窗格打开一个文件夹。", "請先在本機窗格開啟一個資料夾。",
            "Open a folder in the local pane first.", "ローカルペインでフォルダーを開いてください。",
        ).into(), cx);
    }

    fn copy_remote_to_active_local(&mut self, selection: RemoteFileDrag, cx: &mut Context<Self>) {
        let Some((target, _, owner)) = self.active_remote_destination(cx) else {
            self.remote_destination_required(cx);
            return;
        };
        self.start_remote_pull(&selection, target.clone(), owner, target, cx);
    }

    fn remote_drop_root(&self, target: &LocatedFile, cx: &App) -> Option<LocatedFile> {
        let (root, _) = self.ready_paste_target(cx)?;
        if target == &root {
            return Some(root);
        }
        let relative = target.path.strip_prefix(&root.path).ok()?;
        let is_child = relative.components().next().is_some()
            && relative.components().all(|part| matches!(part, std::path::Component::Normal(_)));
        is_child.then_some(root)
    }

    pub(crate) fn can_hint_remote_drop(&self, drag: &RemoteFileDrag, target: &LocatedFile, cx: &App) -> bool {
        self.remote_drop_root(target, cx).is_some() && match crate::workspace_host::remote_drawer_owner(self) {
            Some(owner) => owner.upgrade().is_some_and(|owner| owner.read(cx).can_start_remote_pull(drag)),
            None => self.can_start_remote_pull(drag),
        }
    }

    fn can_start_remote_pull(&self, drag: &RemoteFileDrag) -> bool {
        let drawer = &self.transfer_ui.remote_drawer;
        drawer.open && !drawer.loading && drawer.browse_request == drag.request
            && drawer.source.as_ref() == Some(&drag.source) && drawer.current_root_id == drag.root_id
            && !drawer.needs_pairing && drawer.permission.can_browse()
            && self.transfer_ui.service.is_some()
    }

    pub(crate) fn remote_drop_into_local(
        &mut self,
        drag: &RemoteFileDrag,
        target: LocatedFile,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.remote_drop_root(&target, cx) else {
            self.operation_error(fm_settings::localization::tr("目录目标尚未就绪，未投放文件").into(), cx);
            return;
        };
        let owner = cx.weak_entity();
        self.with_remote_drawer_owner(cx, |browser, cx| browser.start_remote_pull(drag, target, owner, root, cx));
    }

    fn start_remote_pull(
        &mut self,
        drag: &RemoteFileDrag,
        target: LocatedFile,
        local_owner: WeakEntity<Self>,
        local_root: LocatedFile,
        cx: &mut Context<Self>,
    ) {
        if !self.can_start_remote_pull(drag) {
            return;
        }
        let Some(service) = &self.transfer_ui.service else { return; };
        let response = service.remote_download_entries(drag.source.clone(), drag.root_id.clone(), drag.entries.clone(), target);
        Self::refresh_remote_copy(response, local_owner, local_root, cx);
    }

    fn refresh_remote_copy<E: 'static>(
        response: impl std::future::Future<Output = Result<Result<Vec<PathBuf>, String>, E>> + 'static,
        local_owner: WeakEntity<Self>,
        local_root: LocatedFile,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |_, cx| {
            if matches!(response.await, Ok(Ok(_))) {
                let _ = local_owner.update(cx, |local, cx| {
                    if local.ready_paste_target(cx).is_some_and(|(root, _)| root == local_root) {
                        local.refresh_active(cx);
                    }
                });
            }
        }).detach();
    }

    pub(crate) fn remote_drawer_preview_selected(&mut self, cx: &mut Context<Self>) {
        let Some(sel) = self.transfer_ui.remote_drawer.single_selected() else {
            return;
        };
        let Some(entry) = self
            .transfer_ui
            .remote_drawer
            .entries
            .iter()
            .find(|e| e.rel_path == sel)
            .cloned()
        else {
            return;
        };
        if entry.is_dir {
            return;
        }
        let Some(svc) = self.transfer_ui.service.clone() else {
            return;
        };
        let Some(source) = self.transfer_ui.remote_drawer.source.clone() else {
            return;
        };
        let rid = self.transfer_ui.remote_drawer.current_root_id.clone();
        let drawer = &mut self.transfer_ui.remote_drawer;
        drawer.preview_request_id = drawer.preview_request_id.wrapping_add(1);
        let request_id = drawer.preview_request_id;
        drawer.preview = Some(RemotePreviewState {
            file_name: entry.name.clone(),
            rel_path: entry.rel_path.clone(),
            size: entry.size,
            content: RemotePreviewContent::Loading,
        });
        cx.notify();
        const PREVIEW_BYTES: usize = 64 * 1024;
        const PREVIEW_CHARS: usize = 6000;
        let rx = svc.remote_read_preview(source, rid, entry.rel_path, PREVIEW_BYTES);
        cx.spawn(async move |this, cx| {
            let content = match rx.await {
                Ok(Ok(bytes)) => {
                    let truncated = bytes.len() == PREVIEW_BYTES
                        && (entry.size == 0 || entry.size > bytes.len() as u64);
                    if let Some(text) = fm_preview::decode_text_sample(&entry.name, &bytes, truncated) {
                        let mut chars = text.chars();
                        let text = chars.by_ref().take(PREVIEW_CHARS).collect();
                        RemotePreviewContent::Text {
                            text,
                            truncated: truncated || chars.next().is_some(),
                        }
                    } else {
                        RemotePreviewContent::Unsupported
                    }
                }
                Ok(Err(error)) => RemotePreviewContent::Error(error),
                Err(_) => RemotePreviewContent::Error(l10n(
                    "流式预览中断", "串流預覽中斷", "Streaming preview interrupted", "プレビューの取得が中断されました"
                ).into()),
            };
            let _ = this.update(cx, |s, cx| {
                let drawer = &mut s.transfer_ui.remote_drawer;
                if drawer.preview_request_id == request_id
                    && let Some(preview) = drawer.preview.as_mut()
                {
                    preview.content = content;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn open_add_server_modal(&mut self, _kind: ServerModalKind, cx: &mut Context<Self>) {
        self.open_transfer_hub_window(Vec::new(), HubTab::Servers, cx);
    }

    #[allow(dead_code)]
    fn _legacy_open_add_server_modal(&mut self, kind: ServerModalKind, cx: &mut Context<Self>) {
        let theme = self.theme.clone();
        self.transfer_ui.quick_send_open = false;
        self.transfer_ui.server_modal = Some(ServerModalState {
            kind,
            label: cx.new(|cx| input::Input::new(fm_settings::localization::tr("我的 NAS / 云盘"), theme.clone(), cx)),
            url_or_host: cx.new(|cx| {
                input::Input::new(
                    if kind == ServerModalKind::WebDav {
                        "https://nas.example.com/dav"
                    } else {
                        "192.168.1.10"
                    },
                    theme.clone(),
                    cx,
                )
            }),
            port: cx.new(|cx| {
                let mut inp = input::Input::new("22", theme.clone(), cx);
                inp.buffer.text = "22".into();
                inp
            }),
            username: cx.new(|cx| input::Input::new("admin", theme.clone(), cx)),
            password_or_key: cx.new(|cx| {
                input::Input::new(
                    if kind == ServerModalKind::WebDav {
                        fm_settings::localization::tr("密码（DPAPI 加密保存）")
                    } else {
                        fm_settings::localization::tr("私钥路径（留空走 ssh-agent）")
                    },
                    theme.clone(),
                    cx,
                )
            }),
            remote_dir: cx.new(|cx| input::Input::new("/home", theme.clone(), cx)),
            allow_insecure_http: false,
            allow_self_signed_tls: false,
            error: None,
        });
        cx.notify();
    }

    pub(crate) fn save_server_modal(&mut self, cx: &mut Context<Self>) {
        let Some(modal) = &self.transfer_ui.server_modal else {
            return;
        };
        let kind = modal.kind;
        let label = modal.label.read(cx).buffer.text.trim().to_owned();
        let host_or_url = modal.url_or_host.read(cx).buffer.text.trim().to_owned();
        let port_txt = modal.port.read(cx).buffer.text.trim().to_owned();
        let username = modal.username.read(cx).buffer.text.trim().to_owned();
        let secret = modal.password_or_key.read(cx).buffer.text.trim().to_owned();
        let remote_dir = modal.remote_dir.read(cx).buffer.text.trim().to_owned();
        let allow_http = modal.allow_insecure_http;
        let allow_self_signed = modal.allow_self_signed_tls;

        if host_or_url.is_empty() {
            if let Some(m) = &mut self.transfer_ui.server_modal {
                m.error = Some(fm_settings::localization::tr("请输入服务器地址").into());
            }
            cx.notify();
            return;
        }
        let id = format!("srv-{}", fm_transfer::now_ms());
        let display = if label.is_empty() {
            host_or_url.clone()
        } else {
            label
        };

        match kind {
            ServerModalKind::WebDav => {
                if host_or_url.starts_with("http://") && !allow_http {
                    if let Some(m) = &mut self.transfer_ui.server_modal {
                        m.error = Some(fm_settings::localization::tr("明文 HTTP 存在密码泄露风险，请勾选「允许明文 HTTP」后再保存").into());
                    }
                    cx.notify();
                    return;
                }
                let encrypted_password = match fm_transfer::protect_secret(&secret) {
                    Ok(v) => v,
                    Err(e) => {
                        if let Some(m) = &mut self.transfer_ui.server_modal {
                            m.error = Some(e);
                        }
                        cx.notify();
                        return;
                    }
                };
                let entry = WebDavServerSetting {
                    id: id.clone(),
                    label: display,
                    url: host_or_url,
                    username,
                    encrypted_password,
                    allow_insecure_http: allow_http,
                    allow_self_signed_tls: allow_self_signed,
                };
                self.preferences.update(cx, |state, cx| {
                    state.change(|p| p.transfer.webdav_servers.push(entry), cx);
                });
                self.sync_transfer_preferences(cx);
                self.transfer_ui.server_modal = None;
                self.open_remote_webdav(id, cx);
            }
            ServerModalKind::Sftp => {
                let port = port_txt.parse::<u16>().unwrap_or(22);
                let identity_file = (!secret.is_empty()).then(|| PathBuf::from(secret));
                let entry = SftpServerSetting {
                    id: id.clone(),
                    label: display,
                    host: host_or_url,
                    port,
                    username,
                    identity_file,
                    default_remote_dir: remote_dir,
                };
                self.preferences.update(cx, |state, cx| {
                    state.change(|p| p.transfer.sftp_servers.push(entry), cx);
                });
                self.sync_transfer_preferences(cx);
                self.transfer_ui.server_modal = None;
                self.open_remote_sftp(id, cx);
            }
        }
    }

    pub(crate) fn hover_peer_for_spring_expand(&mut self, peer_id: String, cx: &mut Context<Self>) {
        let now = Instant::now();
        self.transfer_ui.hover_peer_id = Some((peer_id.clone(), now));
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(360))
                .await;
            let _ = this.update(cx, |s, cx| {
                if s.transfer_ui
                    .hover_peer_id
                    .as_ref()
                    .is_some_and(|(id, at)| *id == peer_id && *at == now)
                {
                    s.transfer_ui.expanded_peer_id = Some(peer_id);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn sync_transfer_settings_inputs(&mut self, cx: &mut Context<Self>) {
        let p = self.preferences.read(cx).prefs.transfer.clone();
        self.transfer_ui.settings_alias.update(cx, |i, cx| {
            i.buffer.text = p.device_alias;
            i.buffer.selection = i.buffer.text.len()..i.buffer.text.len();
            i.buffer.anchor = i.buffer.text.len();
            cx.notify();
        });
        self.transfer_ui.settings_pin.update(cx, |i, cx| {
            i.buffer.text = p.pin;
            i.buffer.selection = i.buffer.text.len()..i.buffer.text.len();
            i.buffer.anchor = i.buffer.text.len();
            cx.notify();
        });
        self.transfer_ui.settings_synced = true;
    }

    pub(crate) fn toggle_drive_in_share_policy(
        &mut self,
        drive_path: PathBuf,
        drive_label: String,
        cx: &mut Context<Self>,
    ) {
        let key = fm_transfer::sanitize::normalize_compare_key(&drive_path);
        self.preferences.update(cx, |state, cx| {
            state.change(
                |p| match p.transfer.access_mode {
                    SettingsAccessMode::Blacklist => {
                        if let Some(pos) = p
                            .transfer
                            .blacklist_paths
                            .iter()
                            .position(|x| fm_transfer::sanitize::normalize_compare_key(x) == key)
                        {
                            p.transfer.blacklist_paths.remove(pos);
                        } else {
                            p.transfer.blacklist_paths.push(drive_path.clone());
                        }
                    }
                    SettingsAccessMode::Whitelist => {
                        if let Some(pos) = p
                            .transfer
                            .whitelist_roots
                            .iter()
                            .position(|x| fm_transfer::sanitize::normalize_compare_key(&x.path) == key)
                        {
                            p.transfer.whitelist_roots.remove(pos);
                        } else {
                            p.transfer.whitelist_roots.push(SharedRootSetting {
                                id: format!("wl-{}", fm_transfer::now_ms()),
                                label: drive_label.clone(),
                                path: drive_path.clone(),
                            });
                        }
                    }
                },
                cx,
            );
        });
        self.sync_transfer_preferences(cx);
    }

    pub(crate) fn add_custom_share_policy_path(&mut self, cx: &mut Context<Self>) {
        let raw = self
            .transfer_ui
            .settings_custom_path
            .read(cx)
            .buffer
            .text
            .trim()
            .to_owned();
        if raw.is_empty() {
            return;
        }
        let path = PathBuf::from(&raw);
        let key = fm_transfer::sanitize::normalize_compare_key(&path);
        let label = path
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| raw.clone());
        self.preferences.update(cx, |state, cx| {
            state.change(
                |p| match p.transfer.access_mode {
                    SettingsAccessMode::Blacklist => {
                        if !p
                            .transfer
                            .blacklist_paths
                            .iter()
                            .any(|x| fm_transfer::sanitize::normalize_compare_key(x) == key)
                        {
                            p.transfer.blacklist_paths.push(path.clone());
                        }
                    }
                    SettingsAccessMode::Whitelist => {
                        if !p
                            .transfer
                            .whitelist_roots
                            .iter()
                            .any(|x| fm_transfer::sanitize::normalize_compare_key(&x.path) == key)
                        {
                            p.transfer.whitelist_roots.push(SharedRootSetting {
                                id: format!("wl-{}", fm_transfer::now_ms()),
                                label: label.clone(),
                                path: path.clone(),
                            });
                        }
                    }
                },
                cx,
            );
        });
        self.transfer_ui.settings_custom_path.update(cx, |i, cx| {
            i.buffer.text.clear();
            i.buffer.selection = 0..0;
            i.buffer.anchor = 0;
            cx.notify();
        });
        self.sync_transfer_preferences(cx);
    }
}

fn normalize_remote_rel(parts: impl Iterator<Item = impl AsRef<str>>) -> String {
    let mut stack: Vec<String> = Vec::new();
    for seg in parts {
        let s = seg.as_ref().trim();
        if s.is_empty() || s == "." {
            continue;
        }
        if s == ".." {
            stack.pop();
        } else {
            stack.push(s.to_owned());
        }
    }
    stack.join("/")
}

fn drive_path_prefix(path: &str) -> Option<u8> {
    match path.as_bytes() {
        [letter, b':'] | [letter, b':', b'/' | b'\\', ..] if letter.is_ascii_alphabetic() => {
            Some(letter.to_ascii_uppercase())
        }
        _ => None,
    }
}

fn remote_drive_letter(root: &RemoteRoot) -> Option<u8> {
    if root.kind != fm_transfer::RemoteRootKind::Drive {
        return None;
    }
    let id = root.id.to_ascii_lowercase();
    let from_id = id.strip_prefix("drive-").or_else(|| id.strip_prefix("drive:"))
        .and_then(|part| match part.as_bytes() {
            [letter] if letter.is_ascii_alphabetic() => Some(letter.to_ascii_uppercase()),
            _ => None,
        });
    let label = root.label.trim();
    from_id.or_else(|| drive_path_prefix(&id)).or_else(|| drive_path_prefix(label))
        .or_else(|| {
            let (_, suffix) = label.strip_suffix(')')?.rsplit_once('(')?;
            drive_path_prefix(suffix.trim())
        })
}

/// Clipboard paths are rooted at the peer. Keep the share-relative path used
/// by navigation and file operations untouched, including the original spelling.
fn remote_copy_path(root: &RemoteRoot, relative: &str) -> String {
    use fm_transfer::RemoteRootKind;
    let rel = relative.trim_matches('/');
    let base = root.display_path.as_deref().filter(|s| !s.is_empty());
    if let Some(base) = base {
        if root.kind == RemoteRootKind::WebDav {
            if let Some(url) = fm_transfer::webdav::display_child(base, rel) { return url; }
        } else if root.kind == RemoteRootKind::Sftp || base.starts_with('/') {
            return if rel.is_empty() { base.to_owned() } else { format!("{}/{rel}", base.trim_end_matches('/')) };
        } else if drive_path_prefix(base).is_some() || base.starts_with(r"\\") {
            let base = base.trim_end_matches(['\\', '/']).replace('/', "\\");
            return if rel.is_empty() && !base.ends_with(':') { base }
                else { format!("{base}\\{}", rel.replace('/', "\\")) };
        }
    }
    // Older peers only reported drive IDs and share aliases.
    if let Some(letter) = remote_drive_letter(root) {
        return format!("{}:\\{}", letter as char, rel.replace('/', "\\"));
    }
    let label = if root.kind == RemoteRootKind::Inbox && root.label == "默认接收目录" {
        fm_settings::localization::tr("默认接收目录")
    } else { &root.label };
    if rel.is_empty() { label.to_owned() } else { format!("{}/{rel}", label.trim_end_matches('/')) }
}

impl RemoteDrawerState {
    fn copy_path(&self, rel: &str) -> Option<String> {
        self.roots.iter().find(|root| root.id == self.current_root_id)
            .map(|root| remote_copy_path(root, rel))
    }

    fn selected_paths(&self) -> Option<String> {
        let paths = self.entries.iter().filter(|entry| self.selection.contains(&entry.rel_path))
            .map(|entry| self.copy_path(&entry.rel_path)).collect::<Option<Vec<_>>>()?;
        (!paths.is_empty() && paths.len() == self.selection.len()).then(|| paths.join("\r\n"))
    }
}

/// Compare the complete share-relative path, never the display name or extension.
/// Only a Windows peer can use a unique case-insensitive fallback.
fn remote_address_entry<'a>(entries: &'a [RemoteEntry], path: &str, source: &RemoteSource) -> Option<&'a RemoteEntry> {
    let mut exact = entries.iter().filter(|e| e.rel_path == path);
    if let Some(entry) = exact.next() {
        return exact.next().is_none().then_some(entry);
    }
    if !matches!(source, RemoteSource::FmLink { .. }) { return None; }
    let mut candidates = entries.iter().filter(|e| e.rel_path.eq_ignore_ascii_case(path));
    let entry = candidates.next()?;
    candidates.next().is_none().then_some(entry)
}

/// Accept one path, including an Explorer-style quoted path. Do not feed
/// URLs, UNC hosts or a newline-separated file list to a relative navigation.
fn remote_clipboard_path(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    let path = trimmed.strip_prefix('"').and_then(|s| s.strip_suffix('"'))
        .or_else(|| trimmed.strip_prefix('“').and_then(|s| s.strip_suffix('”')))
        .unwrap_or(trimmed);
    (!path.trim().is_empty() && !path.chars().any(|c| c.is_control() || c == '"')
        && !path.contains("://") && !path.starts_with("//") && !path.starts_with(r"\\"))
        .then_some(path)
}

/// Resolve a user-typed path in the remote dual-pane address bar into `(root_id, rel_path)`.
pub(crate) fn resolve_remote_address_input(
    raw: &str,
    roots: &[RemoteRoot],
    current_root_id: &str,
    current_rel_path: &str,
) -> Result<(String, String), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "/" || trimmed == "\\" {
        return Ok((current_root_id.to_owned(), String::new()));
    }
    let normalized = trimmed.replace('\\', "/");

    // A copied absolute path can belong to a shared folder even when
    // the parent drive isn't shared. Match on a component boundary.
    let shared = roots.iter().filter_map(|root| {
        let base = root.display_path.as_ref()?.replace('\\', "/");
        let prefix = base.trim_end_matches('/');
        if drive_path_prefix(prefix).is_none() && !prefix.starts_with("//") { return None; }
        if !normalized.get(..prefix.len())?.eq_ignore_ascii_case(prefix) { return None; }
        let suffix = &normalized[prefix.len()..];
        if !suffix.is_empty() && !suffix.starts_with('/') { return None; }
        Some((root, prefix.len(), suffix))
    }).max_by_key(|(root, len, _)| (*len, root.id == current_root_id));
    if let Some((root, _, suffix)) = shared {
        return Ok((root.id.clone(), normalize_remote_rel(suffix.split('/'))));
    }

    // 1. Windows drive letter prefix: `D:`, `D:/`, `D:/Projects/FilesMate`
    if let Some(drive) = drive_path_prefix(&normalized) {
        if let Some(root) = roots.iter().find(|r| remote_drive_letter(r) == Some(drive)) {
            let rest = normalized.get(2..).unwrap_or("").trim_start_matches('/');
            return Ok((root.id.clone(), normalize_remote_rel(rest.split('/'))));
        }
        return Err(l10n(
            "远端共享列表中没有 {drive}: 盘。若刚修改访问设置，请刷新。",
            "遠端共用清單中沒有 {drive}: 磁碟。若剛修改存取設定，請重新整理。",
            "{drive}: is missing from the remote share list. Refresh if access settings just changed.",
            "共有一覧に {drive}: がありません。アクセス設定を変更した場合は更新してください。",
        ).replace("{drive}", &(drive as char).to_string()));
    }

    // 2. Leading slash: root of current remote share (WebDAV / SFTP / active root)
    if let Some(rest) = normalized.strip_prefix('/') {
        return Ok((
            current_root_id.to_owned(),
            normalize_remote_rel(rest.split('/')),
        ));
    }

    // 3. Explicit shared root label or ID prefix (longest match wins)
    let mut best_match: Option<(&RemoteRoot, &str)> = None;
    let mut best_len = 0usize;
    for root in roots {
        for candidate in [root.label.as_str(), root.id.as_str()] {
            let cand = candidate.trim().trim_end_matches(['/', '\\']);
            if cand.is_empty() {
                continue;
            }
            let cand_norm = cand.replace('\\', "/");
            if normalized.eq_ignore_ascii_case(&cand_norm) && cand_norm.len() > best_len {
                best_match = Some((root, ""));
                best_len = cand_norm.len();
            } else if normalized.len() > cand_norm.len()
                && normalized
                    .get(..cand_norm.len())
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case(&cand_norm))
                && normalized.as_bytes().get(cand_norm.len()) == Some(&b'/')
                && cand_norm.len() > best_len
            {
                best_match = Some((root, &normalized[cand_norm.len() + 1..]));
                best_len = cand_norm.len();
            }
        }
    }
    if let Some((root, rest)) = best_match {
        return Ok((root.id.clone(), normalize_remote_rel(rest.split('/'))));
    }

    // 4. Relative path under current root + current directory
    let combined = current_rel_path
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .chain(normalized.split('/'));
    Ok((current_root_id.to_owned(), normalize_remote_rel(combined)))
}

#[cfg(test)]
mod remote_address_tests {
    use super::*;
    use fm_transfer::RemoteRootKind;

    #[::core::prelude::v1::test]
    fn remote_clipboard_carries_one_path_and_preserves_the_remote_root() {
        for text in ["", "  ", "one\r\ntwo", "https://host/dav", r"\\server\share", "a\0b", "\"abc"] {
            assert!(remote_clipboard_path(text).is_none(), "{text:?}");
        }
        for (text, root, path) in [(r#""D:\new folder\图""#, "drive:D", "new folder/图"),
            ("/日本語/123", "inbox", "日本語/123"), ("工作共享/設計", "shared-work", "設計"),
            ("../docs", "inbox", "old/docs"), ("/", "inbox", "")] {
            assert_eq!(resolve_remote_address_input(remote_clipboard_path(text).unwrap(), &sample_roots(), "inbox", "old/sub"),
                Ok((root.into(), path.into())));
        }
    }

    #[::core::prelude::v1::test]
    fn remote_address_matches_type_and_full_path_not_name_or_extension() {
        let src = RemoteSource::FmLink { peer_id: "pc".into() };
        let dav = RemoteSource::WebDav { server_id: "web".into() };
        let entry = |path: &str, is_dir| RemoteEntry {
            name: "not the path".into(), rel_path: path.into(), is_dir, size: 0, modified_ms: 0,
        };
        let entries = [entry("共享/test.exe", true), entry("共享/README", false), entry("other/README", false)];
        assert!(remote_address_entry(&entries, "共享/test.exe", &dav).unwrap().is_dir);
        assert!(!remote_address_entry(&entries, "共享/readme", &src).unwrap().is_dir);
        assert!(remote_address_entry(&entries, "共享/readme", &dav).is_none());
        assert!(remote_address_entry(&entries, "README", &src).is_none());
        assert!(remote_address_entry(&entries, "共享/test", &src).is_none());
        assert!(remote_address_entry(&[entry("A", true), entry("a", false)], "a", &src).is_some_and(|e| !e.is_dir));
        assert!(remote_address_entry(&[entry("AB", true), entry("Ab", false)], "ab", &src).is_none());
        assert!(remote_address_entry(&[entry("x", true), entry("x", false)], "x", &src).is_none());
        for raw in [r#""C:\a b\日本語.zip""#, r"“C:\a b\日本語.zip”", "C:/a b/日本語.zip"] {
            let path = remote_clipboard_path(raw).unwrap();
            assert!(resolve_remote_address_input(path, &sample_roots(), "inbox", "").is_err());
            let path = path.replacen("C:", "D:", 1);
            assert_eq!(resolve_remote_address_input(&path, &sample_roots(), "inbox", ""),
                Ok(("drive:D".into(), "a b/日本語.zip".into())));
        }
    }

    fn sample_roots() -> Vec<RemoteRoot> {
        vec![
            RemoteRoot {
                id: "inbox".into(),
                label: "默认接收目录".into(),
                kind: RemoteRootKind::Inbox,
                display_path: None,
                total_bytes: None,
                free_bytes: None,
            },
            RemoteRoot {
                id: "shared-work".into(),
                label: "工作共享".into(),
                kind: RemoteRootKind::Folder,
                display_path: None,
                total_bytes: None,
                free_bytes: None,
            },
            RemoteRoot {
                id: "drive:D".into(),
                label: "D:\\".into(),
                kind: RemoteRootKind::Drive,
                display_path: None,
                total_bytes: None,
                free_bytes: None,
            },
        ]
    }

    #[::core::prelude::v1::test]
    fn copied_paths_preserve_drive_share_and_protocol_roots() {
        let mut roots = sample_roots();
        assert_eq!(remote_copy_path(&roots[2], "/games/a b/図.zip"), r"D:\games\a b\図.zip");
        assert_eq!(remote_copy_path(&roots[2], ""), "D:\\");
        roots[0].display_path = Some(r"C:\Inbox".into());
        let path = remote_copy_path(&roots[0], "docs/文件.txt");
        assert_eq!(path, r"C:\Inbox\docs\文件.txt");
        assert_eq!(resolve_remote_address_input(&path, &roots, "drive:D", "prev"),
            Ok(("inbox".into(), "docs/文件.txt".into())));
        assert!(resolve_remote_address_input(r"C:\Inbox2\doc", &roots, "inbox", "").is_err());
        roots[1].display_path = Some(r"\\server\share".into());
        assert_eq!(remote_copy_path(&roots[1], "folder/doc"), r"\\server\share\folder\doc");
        roots[1].kind = RemoteRootKind::Sftp;
        roots[1].display_path = Some("/srv/home/".into());
        assert_eq!(remote_copy_path(&roots[1], "docs/file"), "/srv/home/docs/file");
        roots[1].kind = RemoteRootKind::WebDav;
        roots[1].display_path = Some("https://host/dav/root".into());
        assert_eq!(remote_copy_path(&roots[1], "a b#.txt"), "https://host/dav/root/a%20b%23.txt");
    }

    #[::core::prelude::v1::test]
    fn resolves_windows_drive_path_to_matching_remote_drive_root() {
        let roots = sample_roots();
        let res = resolve_remote_address_input(
            r"d:\Projects\FilesMate\src",
            &roots,
            "shared-work",
            "设计素材",
        );
        assert_eq!(res, Ok(("drive:D".into(), "Projects/FilesMate/src".into())));
    }

    #[::core::prelude::v1::test]
    fn resolves_the_drive_id_and_label_published_by_filesmate() {
        let mut root = sample_roots().pop().unwrap();
        root.id = "drive-c".into();
        root.label = "本地磁盘 (C:)".into();
        assert_eq!(resolve_remote_address_input(r"c:\学习", &[root.clone()], "inbox", ""),
            Ok(("drive-c".into(), "学习".into())));
        root.id = "wl-custom".into();
        assert_eq!(resolve_remote_address_input("C:/", &[root.clone()], "inbox", ""),
            Ok(("wl-custom".into(), String::new())));
        root.kind = RemoteRootKind::Folder;
        assert!(resolve_remote_address_input("C:/", &[root], "inbox", "").is_err());
    }

    #[::core::prelude::v1::test]
    fn rejects_unexposed_windows_drive_with_clear_message() {
        let roots = sample_roots();
        let res = resolve_remote_address_input(r"E:\Secret", &roots, "shared-work", "");
        assert!(res.is_err());
        assert!(res.unwrap_err().contains("E:"));
    }

    #[::core::prelude::v1::test]
    fn resolves_shared_root_label_prefix_and_backslashes() {
        let roots = sample_roots();
        let res = resolve_remote_address_input(
            r"工作共享\设计素材\图标库",
            &roots,
            "inbox",
            "",
        );
        assert_eq!(res, Ok(("shared-work".into(), "设计素材/图标库".into())));
    }

    #[::core::prelude::v1::test]
    fn resolves_relative_and_parent_segments_safely() {
        let roots = sample_roots();
        let res = resolve_remote_address_input(
            "../项目文档/方案",
            &roots,
            "shared-work",
            "设计素材/图标库",
        );
        assert_eq!(res, Ok(("shared-work".into(), "设计素材/项目文档/方案".into())));
    }

    #[::core::prelude::v1::test]
    fn resolves_leading_slash_for_webdav_and_sftp_roots() {
        let roots = vec![RemoteRoot {
            id: "sftp-root".into(),
            label: "云端主机".into(),
            kind: RemoteRootKind::Sftp,
            display_path: None,
            total_bytes: None,
            free_bytes: None,
        }];
        let res = resolve_remote_address_input("/home/ubuntu/docs/", &roots, "sftp-root", "old");
        assert_eq!(res, Ok(("sftp-root".into(), "home/ubuntu/docs".into())));
    }
}
