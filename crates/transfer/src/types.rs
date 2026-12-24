use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    net::SocketAddr,
    path::PathBuf,
};

pub const LOCALSEND_MULTICAST_V4: &str = "224.0.0.167";
pub const LOCALSEND_DEFAULT_PORT: u16 = 53317;
pub const FMLINK_DEFAULT_PORT: u16 = 53319;
pub const SPARKLINE_SAMPLES: usize = 24;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShareAccessMode {
    /// Exclude explicitly listed drives/folders; all other local drives are accessible to paired peers.
    #[default]
    Blacklist,
    /// Only explicitly added drives/folders are accessible to paired peers.
    Whitelist,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemotePermission {
    /// Can only push files to default receive folder / inbox.
    DropOnly,
    /// Can browse & download from permitted roots.
    ReadOnly,
    /// Can browse, download, upload, mkdir, rename, same-machine copy/move.
    #[default]
    ReadWrite,
    /// All ReadWrite actions + safe delete to Windows Recycle Bin.
    ReadWriteRecycle,
}

impl RemotePermission {
    pub fn can_browse(self) -> bool {
        self >= Self::ReadOnly
    }
    pub fn can_write(self) -> bool {
        self >= Self::ReadWrite
    }
    pub fn can_recycle(self) -> bool {
        self >= Self::ReadWriteRecycle
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceKind {
    #[default]
    Desktop,
    Laptop,
    Mobile,
    Tablet,
    Web,
    Server,
}

impl DeviceKind {
    pub fn from_localsend(value: Option<&str>) -> Self {
        match value.unwrap_or("").to_ascii_lowercase().as_str() {
            "mobile" => Self::Mobile,
            "tablet" => Self::Tablet,
            "web" => Self::Web,
            "server" | "headless" => Self::Server,
            _ => Self::Desktop,
        }
    }

    pub fn as_localsend(self) -> &'static str {
        match self {
            Self::Mobile => "mobile",
            Self::Tablet => "tablet",
            Self::Web => "web",
            Self::Server => "server",
            Self::Desktop | Self::Laptop => "desktop",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProtocolKind {
    FilesMateLan,
    LocalSend,
    WebDrop,
    WebDav,
    Sftp,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedRootEntry {
    pub id: String,
    pub label: String,
    pub path: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustedPeerRecord {
    pub fingerprint: String,
    pub alias: String,
    #[serde(default)]
    pub permission: RemotePermission,
    #[serde(default)]
    pub last_ip: Option<String>,
    #[serde(default)]
    pub localsend_port: u16,
    #[serde(default)]
    pub fmlink_port: Option<u16>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebDavEndpoint {
    pub id: String,
    pub label: String,
    pub url: String,
    #[serde(default)]
    pub username: String,
    /// Windows DPAPI protected base64 password (or empty for anonymous).
    #[serde(default)]
    pub encrypted_password: String,
    #[serde(default)]
    pub allow_insecure_http: bool,
    #[serde(default)]
    pub allow_self_signed_tls: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SftpEndpoint {
    pub id: String,
    pub label: String,
    pub host: String,
    #[serde(default = "default_sftp_port")]
    pub port: u16,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub identity_file: Option<PathBuf>,
    #[serde(default)]
    pub default_remote_dir: String,
}

fn default_sftp_port() -> u16 {
    22
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TransferConfig {
    pub enabled: bool,
    pub device_alias: String,
    pub localsend_port: u16,
    pub fmlink_port: u16,
    pub multicast_addr: String,
    pub default_receive_dir: PathBuf,
    pub auto_accept_trusted: bool,
    pub require_pin: bool,
    pub pin: String,
    /// Cross-device drag is ALWAYS Copy by default. Only enabled if user explicitly opts in.
    pub allow_cross_device_move: bool,
    /// Whether peers can see the currently focused local folder as a quick target.
    pub expose_active_folder_target: bool,
    pub access_mode: ShareAccessMode,
    /// Paths/drives excluded in Blacklist mode.
    pub blacklist_paths: Vec<PathBuf>,
    /// Explicitly allowed roots in Whitelist mode.
    pub whitelist_roots: Vec<SharedRootEntry>,
    pub trusted_peers: Vec<TrustedPeerRecord>,
    pub webdav_servers: Vec<WebDavEndpoint>,
    pub sftp_servers: Vec<SftpEndpoint>,
    #[serde(default)]
    pub saved_manual_peers: Vec<String>,
    /// Optional active directory reported by UI for quick-send targeting.
    #[serde(skip)]
    pub active_local_dir: Option<PathBuf>,
    /// For automated tests: disable multicast bind or use explicit bind IP.
    #[serde(skip)]
    pub bind_ip: Option<std::net::IpAddr>,
    #[serde(skip)]
    pub enable_multicast: bool,
}

impl Default for TransferConfig {
    fn default() -> Self {
        let alias = std::env::var("COMPUTERNAME")
            .or_else(|_| std::env::var("HOSTNAME"))
            .unwrap_or_else(|_| "FilesMate-PC".to_owned());
        let default_receive_dir = default_receive_directory();
        Self {
            enabled: true,
            device_alias: alias,
            localsend_port: LOCALSEND_DEFAULT_PORT,
            fmlink_port: FMLINK_DEFAULT_PORT,
            multicast_addr: LOCALSEND_MULTICAST_V4.to_owned(),
            default_receive_dir,
            auto_accept_trusted: true,
            require_pin: false,
            pin: String::new(),
            allow_cross_device_move: false,
            expose_active_folder_target: true,
            access_mode: ShareAccessMode::Blacklist,
            blacklist_paths: vec![PathBuf::from(r"C:\Windows")],
            whitelist_roots: Vec::new(),
            trusted_peers: Vec::new(),
            webdav_servers: Vec::new(),
            sftp_servers: Vec::new(),
            saved_manual_peers: Vec::new(),
            active_local_dir: None,
            bind_ip: None,
            enable_multicast: true,
        }
    }
}

pub fn default_receive_directory() -> PathBuf {
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        let downloads = PathBuf::from(profile).join("Downloads");
        if downloads.is_dir() {
            return downloads.join("FilesMate Received");
        }
        return PathBuf::from(std::env::var_os("USERPROFILE").unwrap()).join("FilesMate Received");
    }
    std::env::temp_dir().join("FilesMate Received")
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteRoot {
    pub id: String,
    pub label: String,
    pub kind: RemoteRootKind,
    /// Read-only display metadata. Never sent in discovery or used to resolve I/O.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_path: Option<String>,
    #[serde(default)]
    pub total_bytes: Option<u64>,
    #[serde(default)]
    pub free_bytes: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteRootKind {
    Inbox,
    ActiveFolder,
    Drive,
    Folder,
    WebDav,
    Sftp,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteEntry {
    pub name: String,
    pub rel_path: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerDevice {
    pub id: String,
    pub fingerprint: String,
    pub alias: String,
    pub device_model: String,
    pub device_kind: DeviceKind,
    pub protocol: ProtocolKind,
    pub ip: String,
    pub localsend_port: u16,
    pub localsend_https: bool,
    pub fmlink_port: Option<u16>,
    pub trusted: bool,
    pub permission: RemotePermission,
    pub online: bool,
    pub last_seen_ms: u64,
    pub quick_targets: Vec<RemoteRoot>,
}

impl PeerDevice {
    pub fn supports_fmlink(&self) -> bool {
        self.protocol == ProtocolKind::FilesMateLan && self.fmlink_port.is_some()
    }

    pub fn localsend_socket(&self) -> Option<SocketAddr> {
        format!("{}:{}", self.ip, self.localsend_port).parse().ok()
    }

    pub fn fmlink_socket(&self) -> Option<SocketAddr> {
        let port = self.fmlink_port?;
        format!("{}:{}", self.ip, port).parse().ok()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferDirection {
    Send,
    Receive,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferStatus {
    PendingApproval,
    Running,
    Paused,
    Completed,
    Cancelled,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferTaskSnapshot {
    pub id: String,
    pub direction: TransferDirection,
    pub protocol: ProtocolKind,
    pub peer_alias: String,
    pub target_label: String,
    /// Confirmed remote folder. Never open this path on the sender's machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_destination: Option<String>,
    pub destination_dir: Option<PathBuf>,
    pub total_files: usize,
    pub completed_files: usize,
    pub current_file: String,
    pub total_bytes: u64,
    pub transferred_bytes: u64,
    pub speed_bps: u64,
    pub status: TransferStatus,
    pub error: Option<String>,
    pub started_ms: u64,
    pub finished_ms: Option<u64>,
    #[serde(default)]
    pub can_cancel: bool,
    pub can_pause: bool,
    pub can_retry: bool,
}

impl TransferTaskSnapshot {
    pub fn is_active(&self) -> bool {
        matches!(self.status, TransferStatus::PendingApproval | TransferStatus::Running | TransferStatus::Paused)
    }

    pub fn cancellation_available(&self) -> bool {
        self.can_cancel && self.is_active()
    }

    pub fn progress_ratio(&self) -> f32 {
        if self.status == TransferStatus::Completed {
            return 1.0;
        }
        if self.total_bytes > 0 {
            (self.transferred_bytes as f64 / self.total_bytes as f64).clamp(0.0, 1.0) as f32
        } else if self.total_files > 0 {
            (self.completed_files as f32 / self.total_files as f32).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncomingFilePreview {
    pub id: String,
    pub name: String,
    pub size: u64,
    pub mime: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncomingTransferPrompt {
    pub session_id: String,
    pub sender_alias: String,
    pub sender_fingerprint: String,
    pub sender_ip: String,
    pub sender_device_kind: DeviceKind,
    pub protocol: ProtocolKind,
    pub files: Vec<IncomingFilePreview>,
    pub total_bytes: u64,
    pub target_dir: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncomingPairingPrompt {
    pub request_id: String,
    pub peer_alias: String,
    pub peer_fingerprint: String,
    pub peer_ip: String,
    pub pairing_code: String,
    pub requested_permission: RemotePermission,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebDropTextItem {
    pub id: String,
    pub text: String,
    pub from_phone: bool,
    pub created_at_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebDropUploadedItem {
    pub name: String,
    pub size: u64,
    pub created_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebDropSessionSnapshot {
    pub active: bool,
    pub url: String,
    pub token: String,
    pub shared_files: std::sync::Arc<[IncomingFilePreview]>,
    #[serde(default)]
    pub shared_bytes: u64,
    #[serde(skip)]
    pub shared_sources: std::sync::Arc<[PathBuf]>,
    #[serde(default)]
    pub shared_texts: Vec<WebDropTextItem>,
    #[serde(default)]
    pub recent_uploads: Vec<WebDropUploadedItem>,
    pub upload_target_dir: PathBuf,
    pub uploaded_count: usize,
    pub downloaded_count: usize,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TransferSnapshot {
    pub running: bool,
    pub local_alias: String,
    pub local_fingerprint: String,
    pub local_ip: String,
    pub localsend_port: u16,
    pub fmlink_port: u16,
    pub peers: Vec<PeerDevice>,
    pub tasks: Vec<TransferTaskSnapshot>,
    pub speed_history_bps: VecDeque<u64>,
    pub incoming_transfers: Vec<IncomingTransferPrompt>,
    pub incoming_pairings: Vec<IncomingPairingPrompt>,
    pub web_drop: Option<WebDropSessionSnapshot>,
    pub scanning: bool,
    pub status_notice: Option<String>,
}

impl TransferSnapshot {
    pub fn nearby_peers(&self) -> impl Iterator<Item = &PeerDevice> {
        self.peers.iter().filter(|peer| peer.online)
    }

    pub fn active_speed_bps(&self) -> u64 {
        self.tasks
            .iter()
            .filter(|t| t.status == TransferStatus::Running)
            .map(|t| t.speed_bps)
            .sum()
    }

    pub fn active_count(&self) -> usize {
        self.tasks
            .iter()
            .filter(|t| {
                matches!(
                    t.status,
                    TransferStatus::Running | TransferStatus::PendingApproval | TransferStatus::Paused
                )
            })
            .count()
    }
}

#[derive(Clone, Debug)]
pub enum TransferEvent {
    SnapshotChanged,
    IncomingTransfer(IncomingTransferPrompt),
    IncomingPairing(IncomingPairingPrompt),
    TaskFinished {
        task_id: String,
        succeeded: bool,
        message: String,
    },
    Notice(String),
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut val = bytes as f64;
    let mut unit = 0;
    while val >= 1024.0 && unit + 1 < UNITS.len() {
        val /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else if val >= 100.0 {
        format!("{val:.0} {}", UNITS[unit])
    } else {
        format!("{val:.1} {}", UNITS[unit])
    }
}

pub fn format_speed(bps: u64) -> String {
    format!("{}/s", format_bytes(bps))
}
