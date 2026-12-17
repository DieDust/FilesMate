//! Hold the destination the user saw, without copying any saved passwords.
use fm_settings::transfer::{SftpServerSetting, TransferPreferences, WebDavServerSetting};
use fm_transfer::{PeerDevice, RemoteSource};

#[derive(Clone)]
pub(crate) enum Endpoint {
    Peer(PeerDevice),
    WebDav {
        id: String,
        label: String,
        url: String,
        username: String,
        http: bool,
        self_signed: bool,
    },
    Sftp(SftpServerSetting),
}

fn unique<T>(mut items: impl Iterator<Item = T>) -> Option<T> {
    let value = items.next()?;
    items.next().is_none().then_some(value)
}

impl Endpoint {
    pub(crate) fn key(&self) -> String {
        match self {
            Self::Peer(device) => device.id.clone(),
            Self::WebDav { id, .. } => format!("webdav:{id}"),
            Self::Sftp(server) => format!("sftp:{}", server.id),
        }
    }

    pub(crate) fn current(&self, prefs: &TransferPreferences, peers: &[PeerDevice]) -> bool {
        match self {
            Self::Peer(expected) => unique(peers.iter().filter(|other| {
                other.id == expected.id || other.fingerprint.eq_ignore_ascii_case(&expected.id)
            }))
            .is_some_and(|other| {
                // last_seen and quick target capacity change on every discovery.
                !expected.id.is_empty()
                    && other.id == expected.id
                    && other.fingerprint == expected.fingerprint
                    && other.alias == expected.alias
                    && other.ip == expected.ip
                    && other.protocol == expected.protocol
                    && other.localsend_port == expected.localsend_port
                    && other.localsend_https == expected.localsend_https
                    && other.fmlink_port == expected.fmlink_port
                    && other.trusted == expected.trusted
                    && other.permission == expected.permission
                    && (other.online || other.trusted)
            }),
            Self::WebDav {
                id,
                label,
                url,
                username,
                http,
                self_signed,
            } => unique(prefs.webdav_servers.iter().filter(|s| s.id == *id)).is_some_and(|s| {
                !id.is_empty()
                    && s.label == *label
                    && s.url == *url
                    && s.username == *username
                    && s.allow_insecure_http == *http
                    && s.allow_self_signed_tls == *self_signed
            }),
            Self::Sftp(expected) => {
                !expected.id.is_empty()
                    && unique(prefs.sftp_servers.iter().filter(|s| s.id == expected.id))
                        == Some(expected)
            }
        }
    }
}

impl Endpoint {
    pub(crate) fn device(p: &PeerDevice) -> Self {
        Self::Peer(PeerDevice {
            quick_targets: Vec::new(),
            ..p.clone()
        })
    }
    pub(crate) fn dav(s: &WebDavServerSetting) -> Self {
        Self::WebDav {
            id: s.id.clone(),
            label: s.label.clone(),
            url: s.url.clone(),
            username: s.username.clone(),
            http: s.allow_insecure_http,
            self_signed: s.allow_self_signed_tls,
        }
    }
    pub(super) fn for_source(
        source: &RemoteSource,
        prefs: &TransferPreferences,
        peers: &[PeerDevice],
    ) -> Option<Self> {
        match source {
            RemoteSource::WebDav { server_id } => {
                unique(prefs.webdav_servers.iter().filter(|s| s.id == *server_id)).map(Self::dav)
            }
            RemoteSource::Sftp { server_id } => {
                unique(prefs.sftp_servers.iter().filter(|s| s.id == *server_id))
                    .cloned()
                    .map(Self::Sftp)
            }
            RemoteSource::FmLink { peer_id } => {
                unique(peers.iter().filter(|p| p.id == *peer_id)).map(Self::device)
            }
        }
        .filter(|dest| dest.current(prefs, peers))
    }

    /// No default, a stale default, or multiple devices with the same identifier
    /// require a decision. Never divert a drop to the first discovered peer.
    pub(super) fn default_target(
        prefs: &TransferPreferences,
        peers: &[PeerDevice],
    ) -> Option<Self> {
        let key = prefs
            .default_target_peer_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())?;
        let endpoint = if let Some(id) = key.strip_prefix("webdav:") {
            Self::dav(unique(prefs.webdav_servers.iter().filter(|s| s.id == id))?)
        } else if let Some(id) = key.strip_prefix("sftp:") {
            Self::Sftp(unique(prefs.sftp_servers.iter().filter(|s| s.id == id))?.clone())
        } else {
            let device = unique(
                peers
                    .iter()
                    .filter(|p| p.id == key || p.fingerprint.eq_ignore_ascii_case(key)),
            )?;
            if !device.online {
                return None;
            }
            Self::device(device)
        };
        endpoint.current(prefs, peers).then_some(endpoint)
    }
    pub(super) fn available(&self, prefs: &TransferPreferences, peers: &[PeerDevice]) -> bool {
        prefs.enabled
            && self.current(prefs, peers)
            && match self {
                Self::Peer(peer) => peers.iter().any(|p| p.online && p.id == peer.id),
                _ => true,
            }
    }
}
impl super::Browser {
    pub(super) fn endpoint_for(&self, source: &RemoteSource, cx: &gpui::App) -> Option<Endpoint> {
        Endpoint::for_source(
            source,
            &self.preferences.read(cx).prefs.transfer,
            &self.transfer_ui.snapshot.peers,
        )
    }
    pub(super) fn endpoint_current(&self, endpoint: &Endpoint, cx: &gpui::App) -> bool {
        let prefs = &self.preferences.read(cx).prefs.transfer;
        if let Endpoint::Peer(_) = endpoint {
            self.transfer_ui
                .service
                .clone()
                .or_else(super::shared_transfer_handle)
                .is_some_and(|svc| endpoint.available(prefs, &svc.snapshot().peers))
        } else {
            endpoint.available(prefs, &[])
        }
    }
    pub(super) fn transfer_destination_changed(&mut self, cx: &mut gpui::Context<Self>) {
        let message = fm_settings::localization::tr("context.reason.transfer_changed").to_owned();
        self.operation_notice(message.clone(), cx);
        self.record_transfer_notice(message, cx);
    }
    pub(super) fn drop_to_endpoint(
        &mut self,
        target: Endpoint,
        paths: Vec<std::path::PathBuf>,
        cx: &mut gpui::Context<Self>,
    ) {
        if paths.is_empty() {
            return;
        }
        if !self.endpoint_current(&target, cx) {
            self.transfer_destination_changed(cx);
            return;
        }
        match target {
            Endpoint::Peer(p) => self.send_paths_to_peer(p.id, paths, None, cx),
            Endpoint::WebDav { id, .. } => self.upload_paths_to_webdav(id, paths, None, cx),
            Endpoint::Sftp(s) => self.upload_paths_to_sftp(s.id, paths, None, cx),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use fm_transfer::{DeviceKind, ProtocolKind, RemotePermission};
    fn device(id: &str) -> PeerDevice {
        PeerDevice {
            id: id.into(),
            alias: "Office".into(),
            fingerprint: format!("fp-{id}"),
            device_model: String::new(),
            device_kind: DeviceKind::Desktop,
            protocol: ProtocolKind::FilesMateLan,
            ip: "127.0.0.1".into(),
            localsend_port: 53317,
            localsend_https: true,
            fmlink_port: Some(53318),
            online: true,
            trusted: false,
            permission: RemotePermission::DropOnly,
            last_seen_ms: 0,
            quick_targets: vec![],
        }
    }

    #[test]
    fn explicit_default_never_falls_back_to_a_bystander() {
        let mut p = TransferPreferences {
            enabled: true,
            ..Default::default()
        };
        let mut peers = [device("other"), device("target")];
        assert!(Endpoint::default_target(&p, &peers).is_none());
        p.default_target_peer_id = Some("FP-TARGET".into());
        let target = Endpoint::default_target(&p, &peers).unwrap();
        assert_eq!(target.key(), "target");
        peers.swap(0, 1);
        assert!(target.available(&p, &peers));
        peers[0].online = false;
        assert!(Endpoint::default_target(&p, &peers).is_none());
        assert!(!target.available(&p, &peers));
        peers[0].online = true;
        peers[1].fingerprint = "fp-target".into();
        assert!(Endpoint::default_target(&p, &peers).is_none());
        peers[0].ip = "127.0.0.2".into();
        assert!(!target.available(&p, &peers));
    }
    #[test]
    fn stale_remote_account_and_disabled_transfers_are_never_available() {
        let server = WebDavServerSetting {
            id: "one".into(),
            label: "files".into(),
            url: "https://example.invalid".into(),
            username: "a".into(),
            encrypted_password: String::new(),
            allow_insecure_http: false,
            allow_self_signed_tls: false,
        };
        let mut p = TransferPreferences {
            enabled: true,
            webdav_servers: vec![server],
            default_target_peer_id: Some("webdav:one".into()),
            ..Default::default()
        };
        let target = Endpoint::default_target(&p, &[]).unwrap();
        assert!(target.available(&p, &[]));
        p.enabled = false;
        assert!(!target.available(&p, &[]));
        p.enabled = true;
        p.webdav_servers[0].username = "new".into();
        assert!(!target.available(&p, &[]));
        p.webdav_servers.clear();
        assert!(Endpoint::default_target(&p, &[device("other")]).is_none());
    }
}
