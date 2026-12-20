//! A drop is bound to its source and the destination visible when it began.
//! Opening the hub to review files never sends them, even on a second open.
use super::super::{endpoint::Endpoint, selection};
use super::*;
use fm_settings::{localization::tr, transfer::TransferPreferences};
use std::collections::HashSet;

pub(super) struct Intent {
    tab: HubTab,
    targets: Vec<Endpoint>,
    folder: Option<(String, String, String, String)>,
    auto: bool,
}

pub(super) fn qr_selection(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut batch = Vec::new();
    append_unique(&mut batch, paths);
    batch
}

pub(super) fn append_unique(items: &mut Vec<PathBuf>, paths: Vec<PathBuf>) -> usize {
    if items.is_empty() && paths.len() <= 1 {
        *items = paths;
        return items.len();
    }
    let mut seen: HashSet<_> = items.iter().map(|p| p.as_path()).collect();
    let keep: Vec<_> = paths.iter().map(|p| seen.insert(p.as_path())).collect();
    let before = items.len();
    items.extend(
        paths
            .into_iter()
            .zip(keep)
            .filter_map(|(path, unique)| unique.then_some(path)),
    );
    items.len() - before
}

impl UnifiedTarget {
    pub(super) fn endpoint(&self) -> Endpoint {
        match self {
            Self::Lan(p) => Endpoint::device(p),
            Self::WebDav(s) => Endpoint::dav(s),
            Self::Sftp(s) => Endpoint::Sftp(s.clone()),
        }
    }
}

// A stale member invalidates the entire checked set. The default is only used
// when the set was empty to begin with.
fn resolve(
    all: Vec<UnifiedTarget>,
    selected: &[Endpoint],
    tp: &TransferPreferences,
    peers: &[PeerDevice],
) -> Vec<UnifiedTarget> {
    let default;
    let requested = if selected.is_empty() {
        let Some(value) = Endpoint::default_target(tp, peers) else {
            return Vec::new();
        };
        default = [value];
        &default[..]
    } else {
        selected
    };
    let mut result = Vec::with_capacity(requested.len());
    let mut keys = HashSet::new();
    for endpoint in requested {
        let key = endpoint.key();
        if !endpoint.available(tp, peers) || !keys.insert(key.clone()) {
            return Vec::new();
        }
        let mut candidates = all.iter().filter(|t| t.key() == key);
        let Some(target) = candidates.next() else {
            return Vec::new();
        };
        if candidates.next().is_some() {
            return Vec::new();
        }
        result.push(target.clone());
    }
    result
}

impl TransferHubView {
    pub(super) fn effective_targets(&self, cx: &App) -> Vec<UnifiedTarget> {
        resolve(
            self.all_available_targets(cx),
            &self.selected_targets,
            &self.preferences.read(cx).prefs.transfer,
            &self.snapshot.peers,
        )
    }

    pub(super) fn toggle_select_target(&mut self, target: Endpoint, cx: &mut Context<Self>) {
        if !self.selected_targets.is_empty() && self.effective_targets(cx).is_empty() {
            self.selected_targets.clear();
        }
        if let Some(i) = self
            .selected_targets
            .iter()
            .position(|t| t.key() == target.key())
        {
            self.selected_targets.remove(i);
        } else {
            self.selected_targets.push(target);
        }
        self.chosen_target = None;
        self.folder_picker = None;
        cx.notify()
    }

    pub(super) fn send_intent(&self, cx: &App) -> Intent {
        let targets = if self.tab == HubTab::Send {
            self.effective_targets(cx)
                .iter()
                .map(UnifiedTarget::endpoint)
                .collect()
        } else {
            Vec::new()
        };
        Intent {
            tab: self.tab,
            targets,
            folder: self.chosen_target.clone(),
            auto: !self.preferences.read(cx).prefs.transfer.ask_target_on_send,
        }
    }

    pub(super) fn still_current(&self, intent: &Intent, cx: &App) -> bool {
        let tp = &self.preferences.read(cx).prefs.transfer;
        self.tab == intent.tab
            && intent.folder == self.chosen_target
            && !intent.targets.is_empty()
            && intent
                .targets
                .iter()
                .all(|t| t.available(tp, &self.snapshot.peers))
            && self
                .effective_targets(cx)
                .iter()
                .map(UnifiedTarget::key)
                .eq(intent.targets.iter().map(Endpoint::key))
    }

    pub(super) fn stage_for_review(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        append_unique(&mut self.staged_paths, paths);
        let key = if self.effective_targets(cx).is_empty() {
            "transfer.selection.staged"
        } else {
            "请确认目标目录后点击「立即发送」"
        };
        self.set_notice(tr(key).to_owned(), false, cx);
        cx.notify();
    }

    pub(super) fn accept_paths(
        &mut self,
        paths: Vec<PathBuf>,
        intent: Intent,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            return;
        }
        if self.tab != intent.tab {
            self.set_notice(tr("transfer.target.changed").into(), true, cx);
            return;
        }
        if intent.tab == HubTab::QrDrop {
            self.add_qr_share_files(paths, cx);
            return;
        }
        self.refresh_service_handle(cx);
        if intent.auto
            && !self.preferences.read(cx).prefs.transfer.ask_target_on_send
            && self.still_current(&intent, cx)
        {
            self.dispatch_send(paths, self.effective_targets(cx), cx);
        } else {
            self.stage_for_review(paths, cx);
        }
    }

    pub(super) fn stage_paths_for_send(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.accept_paths(paths, self.send_intent(cx), cx);
    }

    pub(super) fn receive_drag(&mut self, drag: &FileDrag, cx: &mut Context<Self>) {
        if self.preparing_selection {
            self.set_notice(selection::Error::Busy.message(), true, cx);
            return;
        }
        let intent = self.send_intent(cx);
        let source = selection::Source::drag(drag);
        let task = match source.capture(cx) {
            Err(e) => {
                self.set_notice(e.message(), true, cx);
                return;
            }
            Ok(task) => task,
        };
        self.preparing_selection = true;
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |view, cx| {
                view.preparing_selection = false;
                match source.finish(None, result, cx) {
                    Ok(paths) => view.accept_paths(paths, intent, cx),
                    Err(error) => view.set_notice(error.message(), true, cx),
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn a_fresh_qr_selection_replaces_previous_files_but_explicit_adds_accumulate() {
        let a = PathBuf::from(r"C:\下载\one.apk");
        let b = PathBuf::from(r"C:\下载\two.apk");
        let mut current = qr_selection(vec![a.clone()]);
        assert_eq!(append_unique(&mut current, vec![b.clone()]), 1);
        assert_eq!(current, [a.clone(), b.clone()]);
        current = qr_selection(vec![b.clone(), b.clone()]);
        assert_eq!(current, [b]);
        assert_eq!(append_unique(&mut current, vec![a]), 1);
        assert!(qr_selection(vec![]).is_empty());
    }

    #[::core::prelude::v1::test]
    fn duplicate_free_staging_preserves_exact_order_and_different_folders() {
        let mut v = vec![PathBuf::from(r"C:\一\a.zip")];
        let input = [
            r"C:\一\a.zip",
            r"C:\二\a.zip",
            r"C:\二\a.zip",
            r"C:\三\my notes.md",
        ]
        .map(PathBuf::from);
        assert_eq!(append_unique(&mut v, input.to_vec()), 2);
        assert_eq!(v, [input[0].clone(), input[1].clone(), input[3].clone()]);
        let mut other = vec![];
        assert_eq!(append_unique(&mut other, v.clone()), 3);
        assert_eq!(append_unique(&mut other, v), 0);
    }
    #[::core::prelude::v1::test]
    fn missing_default_or_partial_target_never_silently_falls_back() {
        let server = |id: &str| SftpServerSetting {
            id: id.into(),
            label: id.into(),
            host: "localhost".into(),
            port: 22,
            username: "test".into(),
            identity_file: None,
            default_remote_dir: "/".into(),
        };
        let mut tp = TransferPreferences {
            enabled: true,
            sftp_servers: vec![server("1"), server("2")],
            ..Default::default()
        };
        let list = || {
            vec![
                UnifiedTarget::Sftp(server("1")),
                UnifiedTarget::Sftp(server("2")),
            ]
        };
        let mut selected = vec![Endpoint::Sftp(server("2")), Endpoint::Sftp(server("1"))];
        assert!(resolve(list(), &[], &tp, &[]).is_empty());
        tp.default_target_peer_id = Some("sftp:3".into());
        assert!(resolve(list(), &[], &tp, &[]).is_empty());
        tp.default_target_peer_id = Some("sftp:1".into());
        assert_eq!(resolve(list(), &[], &tp, &[])[0].key(), "sftp:1");
        let found = resolve(list(), &selected, &tp, &[]);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].key(), "sftp:2");
        assert!(resolve(vec![list()[0].clone()], &selected, &tp, &[]).is_empty());
        tp.sftp_servers[1].host = "changed".to_owned();
        assert!(resolve(list(), &selected, &tp, &[]).is_empty());
        selected.remove(0);
        tp.enabled = false;
        assert!(resolve(list(), &selected, &tp, &[]).is_empty());
    }
}
