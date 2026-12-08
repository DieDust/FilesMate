//! Persistent device transfer, LocalSend v2.1, FM-Link, WebDAV/SFTP, and Blacklist/Whitelist share preferences.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const DEFAULT_LOCALSEND_PORT: u16 = 53317;
pub const DEFAULT_FMLINK_PORT: u16 = 53319;
pub const DEFAULT_MULTICAST_ADDR: &str = "224.0.0.167";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShareAccessMode {
    /// Exclude explicitly listed drives/directories; all other local drives are accessible to paired peers.
    #[default]
    Blacklist,
    /// Only explicitly listed drives/directories (plus default receive folder) are accessible to paired peers.
    Whitelist,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemotePermission {
    DropOnly,
    ReadOnly,
    #[default]
    ReadWrite,
    ReadWriteRecycle,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedRootSetting {
    pub id: String,
    pub label: String,
    pub path: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustedPeerSetting {
    pub fingerprint: String,
    pub alias: String,
    #[serde(default)]
    pub permission: RemotePermission,
    #[serde(default)]
    pub last_ip: Option<String>,
    #[serde(default = "default_localsend_port")]
    pub localsend_port: u16,
    #[serde(default)]
    pub fmlink_port: Option<u16>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebDavServerSetting {
    pub id: String,
    pub label: String,
    pub url: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub encrypted_password: String,
    #[serde(default)]
    pub allow_insecure_http: bool,
    #[serde(default)]
    pub allow_self_signed_tls: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomTargetSetting {
    pub peer_id: String,
    pub root_id: String,
    pub rel_path: String,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SftpServerSetting {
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

fn default_localsend_port() -> u16 {
    DEFAULT_LOCALSEND_PORT
}

fn default_fmlink_port() -> u16 {
    DEFAULT_FMLINK_PORT
}

fn default_sftp_port() -> u16 {
    22
}

fn default_true() -> bool {
    true
}

fn default_multicast() -> String {
    DEFAULT_MULTICAST_ADDR.to_owned()
}

fn default_alias() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "FilesMate-PC".to_owned())
}

fn default_blacklist() -> Vec<PathBuf> {
    vec![PathBuf::from(r"C:\Windows")]
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TransferPreferences {
    /// Disabled by default until the user enables Cross-Device Transfer in Settings.
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_alias")]
    pub device_alias: String,
    #[serde(default = "default_localsend_port")]
    pub localsend_port: u16,
    #[serde(default = "default_fmlink_port")]
    pub fmlink_port: u16,
    #[serde(default = "default_multicast")]
    pub multicast_addr: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_receive_dir: Option<PathBuf>,
    /// When false (default), drag/drop sends straight to the peer's default receive directory.
    /// When true, prompts/asks which target folder to send into before starting transfer.
    #[serde(default)]
    pub ask_target_on_send: bool,
    /// Optional preferred default target device ID/fingerprint when none is explicitly selected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_target_peer_id: Option<String>,
    /// Persisted manual peer addresses (`IP` or `IP:PORT`) automatically scanned alongside LAN multicast.
    #[serde(default)]
    pub saved_manual_peers: Vec<String>,
    /// Up to 2 recently picked custom remote destination folders (newest first; new picks evict oldest).
    #[serde(default)]
    pub recent_custom_targets: Vec<CustomTargetSetting>,
    #[serde(default = "default_true")]
    pub auto_accept_trusted: bool,
    #[serde(default)]
    pub require_pin: bool,
    #[serde(default)]
    pub pin: String,
    /// Cross-device drag is Copy by default; moving requires explicit opt-in.
    #[serde(default)]
    pub allow_cross_device_move: bool,
    #[serde(default = "default_true")]
    pub expose_active_folder_target: bool,
    /// Default is Blacklist mode (exclude blocked drives/dirs; other drives accessible to paired peers).
    #[serde(default)]
    pub access_mode: ShareAccessMode,
    #[serde(default = "default_blacklist")]
    pub blacklist_paths: Vec<PathBuf>,
    #[serde(default)]
    pub whitelist_roots: Vec<SharedRootSetting>,
    #[serde(default)]
    pub trusted_peers: Vec<TrustedPeerSetting>,
    #[serde(default)]
    pub webdav_servers: Vec<WebDavServerSetting>,
    #[serde(default)]
    pub sftp_servers: Vec<SftpServerSetting>,
}

impl Default for TransferPreferences {
    fn default() -> Self {
        Self {
            enabled: false,
            device_alias: default_alias(),
            localsend_port: DEFAULT_LOCALSEND_PORT,
            fmlink_port: DEFAULT_FMLINK_PORT,
            multicast_addr: DEFAULT_MULTICAST_ADDR.to_owned(),
            default_receive_dir: None,
            ask_target_on_send: false,
            default_target_peer_id: None,
            saved_manual_peers: Vec::new(),
            recent_custom_targets: Vec::new(),
            auto_accept_trusted: true,
            require_pin: false,
            pin: String::new(),
            allow_cross_device_move: false,
            expose_active_folder_target: true,
            access_mode: ShareAccessMode::Blacklist,
            blacklist_paths: default_blacklist(),
            whitelist_roots: Vec::new(),
            trusted_peers: Vec::new(),
            webdav_servers: Vec::new(),
            sftp_servers: Vec::new(),
        }
    }
}

impl TransferPreferences {
    pub fn validate(&self) -> Result<(), String> {
        if self.device_alias.trim().is_empty()
            || self.device_alias.chars().count() > 64
            || self.device_alias.chars().any(char::is_control)
        {
            return Err("设备名称不能为空且不能超过 64 个字符".into());
        }
        if self.localsend_port < 1024 || self.fmlink_port < 1024 {
            return Err("传输端口必须位于 1024–65535 之间".into());
        }
        if self.localsend_port == self.fmlink_port {
            return Err("LocalSend 端口与 FM-Link 端口不能相同".into());
        }
        if self.pin.chars().count() > 16 || self.pin.chars().any(char::is_control) {
            return Err("PIN 码长度不能超过 16 位".into());
        }
        if self.blacklist_paths.len() > 128 || self.whitelist_roots.len() > 128 {
            return Err("共享目录规则数量超出限制".into());
        }
        if self.trusted_peers.len() > 128
            || self.webdav_servers.len() > 64
            || self.sftp_servers.len() > 64
        {
            return Err("已保存的设备或远程服务器数量超出限制".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_transfer_preferences_use_blacklist_and_roundtrip() {
        let prefs = TransferPreferences::default();
        assert_eq!(prefs.access_mode, ShareAccessMode::Blacklist);
        assert!(!prefs.allow_cross_device_move);
        assert!(prefs.validate().is_ok());

        let old: crate::Preferences = serde_json::from_str("{}").unwrap();
        assert_eq!(old.transfer.access_mode, ShareAccessMode::Blacklist);
        assert!(old.validate().is_ok());
    }
}
