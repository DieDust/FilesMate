//! A menu command names the destination the user actually saw. Discovery
//! and settings can change while the popup (or its search view) is open.
use super::*;
use crate::chrome_ui::{Icon, model::Kind};
use crate::transfer_ui::{l10n,endpoint::Endpoint};
use fm_settings::transfer::{CustomTargetSetting, TransferPreferences};
use fm_transfer::PeerDevice;

pub(super) struct TransferMenu {
    root: Item,
    pub(super) icons: Vec<(u64, Icon)>,
    groups: BTreeMap<u64, Group>,
}

struct Group {
    endpoint: Endpoint,
    recent: Vec<CustomTargetSetting>,
    picker: bool,
}

enum Route<'a> {
    Hub,
    Qr,
    Picker(&'a Endpoint),
    Direct(&'a Endpoint, Option<&'a CustomTargetSetting>),
}

impl TransferMenu {
    pub(super) fn new(prefs: &TransferPreferences, peers: &[PeerDevice]) -> Self {
        let mut children = Vec::new();
        let mut icons = Vec::new();
        let mut groups = BTreeMap::new();
        let mut add = |base, sub_id, endpoint: Endpoint, title: String, icon: Icon| {
            let peer = matches!(endpoint, Endpoint::Peer(_));
            let local_send = matches!(&endpoint, Endpoint::Peer(device) if !device.supports_fmlink());
            let key = endpoint.key();
            let recent = prefs.recent_custom_targets.iter().filter(|t| t.peer_id == key)
                .take(if local_send { 0 } else { 2 }).cloned().collect::<Vec<_>>();
            let picker = !local_send && (peer || !recent.is_empty());
            if picker {
                let label = if peer {
                    l10n("默认接收目录", "預設接收資料夾", "Default Receive Folder", "既定の受信フォルダー")
                } else {
                    l10n("默认目录", "預設目錄", "Default Folder", "既定フォルダー")
                };
                let mut folders = vec![Item::command(base, label)];
                icons.push((base, Glyph::Download.into()));
                for (index, target) in recent.iter().enumerate() {
                    let id = base + 1 + index as u64;
                    folders.push(Item::command(id, target.label.clone()));
                    icons.push((id, Glyph::Folder.into()));
                }
                folders.push(Item::separator());
                folders.push(Item::command(base + 3, l10n("选择其他目录…", "選擇其他目錄…", "Choose Another Folder…", "別のフォルダーを選択…")));
                icons.push((base + 3, Glyph::Open.into()));
                children.push(Item::submenu(sub_id, title, folders));
                icons.push((sub_id, icon));
            } else {
                let title = if local_send { format!("{title} (LocalSend)") } else { title };
                children.push(Item::command(base, title));
                icons.push((base, icon));
            }
            groups.insert(base, Group { endpoint, recent, picker });
        };
        for (i, peer) in peers.iter().take(SEND_TARGET_MAX as usize).enumerate() {
            if !peer.online && !peer.trusted { continue; }
            let title = if prefs.default_target_peer_id.as_deref() == Some(&peer.id) {
                fm_settings::localization::format("{}（默认）", &[("0", peer.alias.clone())])
            } else { peer.alias.clone() };
                add(SEND_PEER_BASE_ID + i as u64 * SEND_TARGET_SLOTS, SEND_PEER_SUB_BASE_ID + i as u64,
                Endpoint::device(peer), title, crate::transfer_ui::device_glyph(peer.device_kind, peer.protocol).into());
        }
        for (i, server) in prefs.webdav_servers.iter().take(SEND_TARGET_MAX as usize).enumerate() {
            let endpoint = Endpoint::dav(server);
            add(SEND_WEBDAV_BASE_ID + i as u64 * SEND_TARGET_SLOTS, SEND_WEBDAV_SUB_BASE_ID + i as u64,
                endpoint, format!("{} (WebDAV)", server.label), Glyph::WebDav.into());
        }
        for (i, server) in prefs.sftp_servers.iter().take(SEND_TARGET_MAX as usize).enumerate() {
            add(SEND_SFTP_BASE_ID + i as u64 * SEND_TARGET_SLOTS, SEND_SFTP_SUB_BASE_ID + i as u64,
                Endpoint::Sftp(server.clone()), format!("{} (SFTP)", server.label), Glyph::Sftp.into());
        }
        if !children.is_empty() { children.push(Item::separator()); }
        children.push(Item::command(SEND_QR_WEB_ID, l10n("手机扫码收发…", "手機掃碼收發…", "QR Phone Drop…", "スマホ QR 送受信…")));
        children.push(Item::command(SEND_QUICK_PANEL_ID, l10n("打开快传窗口…", "開啟快傳視窗…", "Open Transfer Hub…", "転送ウィンドウを開く…")));
        let root = Item::submenu(SEND_TO_DEVICE_MENU_ID, l10n("快速传送", "快速傳送", "Quick Transfer", "クイック転送"), children);
        Self { root, icons, groups }
    }

    pub(super) fn item(&self, ready: bool, pending: bool) -> Item {
        fn disable(item: &mut Item, reason: &str) {
            match &mut item.kind {
                Kind::Submenu(kids) => kids.iter_mut().for_each(|i| disable(i, reason)),
                Kind::Command => {
                    item.enabled = false;
                    item.disabled_reason = Some(reason.to_owned());
                }
                _ => {}
            }
        }
        let mut item = self.root.clone();
        if !ready {
            // Keep the submenu browsable but never allow a pending command
            // to execute, even through the flattened menu search.
            disable(&mut item, fm_settings::localization::tr(
                if pending { "context.reason.pending" } else { "context.reason.unavailable" }));
        }
        item
    }

    fn resolve<'a>(&'a self, id: u64, prefs: &TransferPreferences, peers: &[PeerDevice]) -> Option<Route<'a>> {
        if !prefs.enabled { return None; }
        match id {
            SEND_QUICK_PANEL_ID => return Some(Route::Hub),
            SEND_QR_WEB_ID => return Some(Route::Qr),
            _ => {}
        }
        let offset = id.checked_sub(SEND_PEER_BASE_ID)? % SEND_TARGET_SLOTS;
        let group = self.groups.get(&(id - offset))?;
        if !group.endpoint.current(prefs, peers) { return None; }
        match offset {
            0 => Some(Route::Direct(&group.endpoint, None)),
            1 | 2 => {
                let target = group.recent.get(offset as usize - 1)?;
                prefs.recent_custom_targets.contains(target).then_some(Route::Direct(&group.endpoint, Some(target)))
            }
            3 if group.picker => Some(Route::Picker(&group.endpoint)),
            _ => None,
        }
    }
}

impl Browser {
    pub(super) fn file_transfer_ready(&self, current: MenuContext, cx: &Context<Self>) -> bool {
        !current.selected_unavailable && lifecycle::can_use_capture(
            current.selected, self.file_context.files.len(), current.selection_pending,
            self.file_context_selection_matches(cx))
    }

    pub(super) fn invoke_transfer_command(&mut self, id: u64, cx: &mut Context<Self>) {
        let ready = !self.is_picker() && self.file_context(cx).is_some_and(|current| self.file_transfer_ready(current, cx));
        let targets = self.file_context.transfer_menu.take();
        let peers = if (SEND_PEER_BASE_ID..SEND_PEER_SUB_BASE_ID).contains(&id) {
            self.transfer_ui.service.clone().or_else(crate::transfer_ui::shared_transfer_handle)
                .map(|s| s.snapshot().peers).unwrap_or_default()
        } else {
            Vec::new()
        };
        let route = targets.as_ref().and_then(|t| t.resolve(id, &self.preferences.read(cx).prefs.transfer, &peers));
        let Some(route) = route.filter(|_| ready) else {
            self.close_file_context(cx);
            self.operation_error(fm_settings::localization::tr(
                if ready { "context.reason.transfer_changed" } else { "context.reason.stale" }).into(), cx);
            return;
        };
        let paths = self.file_context.files.iter().map(|file| file.path.clone()).collect();
        self.close_file_context(cx);
        if !self.is_primary { self.quick_dismiss(false, cx); }
        match route {
            Route::Hub => self.open_quick_send(paths, cx),
            Route::Qr => self.start_web_drop_with_paths(paths, cx),
            Route::Picker(dest) => self.open_quick_send_for_target(paths, dest.clone(), true, cx),
            Route::Direct(Endpoint::Peer(device), folder) => {
                let dest = folder.map(|f| (f.root_id.clone(), f.rel_path.clone(), f.label.clone()));
                self.send_paths_to_peer(device.id.clone(), paths, dest, cx);
            }
            Route::Direct(Endpoint::WebDav { id, .. }, folder) => {
                self.upload_paths_to_webdav(id.clone(), paths, folder.map(|f| f.rel_path.clone()), cx);
            }
            Route::Direct(Endpoint::Sftp(server), folder) => {
                self.upload_paths_to_sftp(server.id.clone(), paths, folder.map(|f| f.rel_path.clone()), cx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_settings::transfer::{SftpServerSetting, WebDavServerSetting};
    use fm_transfer::{DeviceKind, ProtocolKind, RemotePermission};

    fn device(id: &str) -> PeerDevice {
        PeerDevice {
            id: id.into(), alias: "Office".into(), fingerprint: format!("fp-{id}"),
            device_model: String::new(), device_kind: DeviceKind::Desktop, protocol: ProtocolKind::FilesMateLan,
            ip: "127.0.0.1".into(), localsend_port: 53317, localsend_https: true, fmlink_port: Some(53318),
            online: true, trusted: false, permission: RemotePermission::DropOnly, last_seen_ms: 0, quick_targets: vec![],
        }
    }

    fn recent(peer_id: &str, rel: &str) -> CustomTargetSetting {
        CustomTargetSetting { peer_id: peer_id.into(), root_id: "inbox".into(), rel_path: rel.into(), label: "报表".into() }
    }

    fn prefs() -> TransferPreferences {
        TransferPreferences { enabled: true, ..Default::default() }
    }

    #[test]
    fn identical_names_and_reordered_discovery_cannot_redirect_a_command() {
        let mut peers = vec![device("alpha"), device("beta")];
        let mut tp = prefs();
        tp.recent_custom_targets = vec![recent("alpha", "one"), recent("alpha", "two")];
        let menu = TransferMenu::new(&tp, &peers);
        peers.reverse();
        peers[1].last_seen_ms += 10;
        tp.recent_custom_targets.reverse();
        let Some(Route::Direct(Endpoint::Peer(peer), Some(folder))) =
            menu.resolve(SEND_PEER_BASE_ID + 1, &tp, &peers) else { panic!("expected bound route") };
        assert_eq!(peer.id, "alpha");
        assert_eq!(folder.rel_path, "one");
        assert!(matches!(menu.resolve(SEND_PEER_BASE_ID + 3, &tp, &peers),
            Some(Route::Picker(id)) if id.key() == "alpha"));
        tp.recent_custom_targets.pop();
        assert!(menu.resolve(SEND_PEER_BASE_ID + 1, &tp, &peers).is_none());
        assert!(menu.resolve(SEND_PEER_BASE_ID, &tp, &peers).is_some());
        peers.pop();
        assert!(menu.resolve(SEND_PEER_BASE_ID, &tp, &peers).is_none());
    }

    #[test]
    fn changed_device_endpoint_or_unavailable_command_is_rejected() {
        let mut list = vec![device("a")];
        let mut tp = prefs();
        let menu = TransferMenu::new(&tp, &list);
        let base = SEND_PEER_BASE_ID;
        for id in [base + 1, base + 2, base + 4, SEND_PEER_SUB_BASE_ID, SEND_SFTP_BASE_ID, u64::MAX, 0] {
            assert!(menu.resolve(id, &tp, &list).is_none());
        }
        list[0].fmlink_port = Some(2222);
        assert!(menu.resolve(base, &tp, &list).is_none());
        list[0] = device("a");
        list[0].fingerprint = "replacement".into();
        assert!(menu.resolve(base, &tp, &list).is_none());
        list[0] = device("a");
        list.push(device("a"));
        assert!(menu.resolve(base, &tp, &list).is_none());
        list.pop();
        tp.enabled = false;
        for id in [base, SEND_QUICK_PANEL_ID, SEND_QR_WEB_ID] { assert!(menu.resolve(id, &tp, &list).is_none()); }
    }

    #[test]
    fn saved_servers_require_the_original_endpoint_and_folder() {
        let mut tp = prefs();
        for id in ["A", "B"] {
            tp.webdav_servers.push(WebDavServerSetting {
                id: id.into(), label: "storage".into(), url: format!("https://example.invalid/{id}/"),
                username: "user".into(), encrypted_password: String::new(), allow_insecure_http: false, allow_self_signed_tls: false,
            });
            tp.sftp_servers.push(SftpServerSetting { id: id.into(), label: "storage".into(), host: "example.invalid".into(),
                port: 22, username: "user".into(), identity_file: None, default_remote_dir: "/".into() });
        }
        tp.recent_custom_targets = vec![recent("sftp:A", "dir"), recent("webdav:A", "tmp")];
        let menu = TransferMenu::new(&tp, &[]);
        tp.webdav_servers.reverse();
        tp.sftp_servers.reverse();
        for (base, expected) in [(SEND_WEBDAV_BASE_ID, "webdav:A"), (SEND_SFTP_BASE_ID, "sftp:A")] {
            assert!(matches!(menu.resolve(base + 1, &tp, &[]), Some(Route::Direct(d, Some(_))) if d.key() == expected));
            assert!(menu.resolve(base + SEND_TARGET_SLOTS + 3, &tp, &[]).is_none());
        }
        tp.webdav_servers[1].url.push_str("new");
        tp.sftp_servers[1].default_remote_dir = "/other".into();
        assert!(menu.resolve(SEND_WEBDAV_BASE_ID, &tp, &[]).is_none());
        assert!(menu.resolve(SEND_SFTP_BASE_ID, &tp, &[]).is_none());
    }

    #[test]
    fn pending_transfer_does_not_leave_a_live_command_in_the_nested_menu() {
        fn count(item: &Item, expect: bool) -> usize {
            match &item.kind {
                Kind::Command => {
                    assert_eq!(item.enabled, expect);
                    assert_eq!(item.disabled_reason.is_none(), expect);
                    1
                }
                Kind::Submenu(children) => children.iter().map(|c| count(c, expect)).sum(),
                _ => 0,
            }
        }
        let menu = TransferMenu::new(&prefs(), &[device("b")]);
        assert_eq!(count(&menu.item(false, true), false), 4);
        assert_eq!(count(&menu.item(true, false), true), 4);
        assert_eq!(count(&menu.item(false, false), false), 4);
    }
}
