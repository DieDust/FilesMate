use crate::{Browser, TabKind, record};
use fm_contracts::*;
use fm_settings::SavedTab;
use gpui::*;

const CLOSED_BYTES: usize = 1024 * 1024;
fn directory_title(path: &std::path::Path) -> String {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}

pub(super) struct ClosedTab {
    pub id: u64,
    pub title: String,
    pub at_ms: Option<u64>,
    pub restored: bool,
    // Reopen data survives a restart. An imported entry is not a new user
    // action in the current window and must not take over Ctrl+Z.
    pub(super) session_action: bool,
    kind: TabKind,
    analysis_root: Option<std::path::PathBuf>,
    settings_category: usize,
    pub saved: Option<SavedTab>,
    pub back: Vec<SavedTab>,
    pub forward: Vec<SavedTab>,
    pub bytes: usize,
}

impl ClosedTab {
    pub(super) fn display_title(&self) -> String {
        use fm_settings::localization::tr;
        if let Some(custom) = self.saved.as_ref().and_then(|tab| tab.custom_title.as_ref()) {
            return custom.clone();
        }
        match self.kind {
            TabKind::Home => tr("主页").into(),
            TabKind::Settings => tr("设置").into(),
            TabKind::Recycle => tr("回收站").into(),
            TabKind::Search => tr("全局搜索").into(),
            TabKind::Space => self.analysis_root.as_deref().map(crate::space_map::title).unwrap_or_else(||self.title.clone()),
            TabKind::Directory => self.title.clone(),
        }
    }

    pub fn from_saved(record: &fm_settings::SavedClosedTab) -> Self {
        let saved = &record.tab;
        Self {
            id: crate::next(),
            title: if saved.page_kind == fm_settings::SavedPageKind::Search {
                fm_settings::localization::tr("全局搜索").into()
            } else { directory_title(&saved.directory.path) },
            at_ms: record.closed_at_ms,
            session_action: false,
            restored: false,
            kind: if saved.page_kind == fm_settings::SavedPageKind::Search { TabKind::Search } else { TabKind::Directory },
            settings_category: 0,
            analysis_root: None,
            saved: Some(saved.clone()),
            // insert_tab_saved_record expands these points only on reopen.
            back: Vec::new(),
            forward: Vec::new(),
            bytes: serde_json::to_vec(saved).map_or(0, |bytes| bytes.len()),
        }
    }
}

impl Browser {
    pub(super) fn persist_closed_history_removal(&self, cx: &mut Context<Self>) {
        if self.workspace.is_some() { return; }
        let closed = self.saved_closed_tabs();
        self.preferences.update(cx, |prefs, cx| prefs.change(|p| {
            let nav = if self.is_primary { &mut p.navigation } else { &mut p.search_navigation };
            nav.closed = closed;
        }, cx));
    }

    fn persistent_closed_tabs(&self) -> impl Iterator<Item = (&SavedTab, Option<u64>)> {
        self.closed_tabs.iter().filter_map(|closed| {
            let tab = closed.saved.as_ref().filter(|tab| tab.options.index_directory.is_none())?;
            Some((tab, closed.at_ms))
        })
    }

    pub(super) fn closed_history_matches(&self, previous: &[fm_settings::SavedClosedTab]) -> bool {
        self.persistent_closed_tabs().eq(previous.iter().map(|entry| (&entry.tab, entry.closed_at_ms)))
    }

    pub(super) fn saved_closed_tabs(&self) -> Vec<fm_settings::SavedClosedTab> {
        self.persistent_closed_tabs().map(|(tab, closed_at_ms)|
            fm_settings::SavedClosedTab { tab: tab.clone(), closed_at_ms }).collect()
    }

    pub(super) fn remember_closed_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.session_closing.is_some() || self.session_close_hidden || crate::app_lifecycle::exiting() { return; }
        let policy = self.preferences.read(cx).prefs.workspace.navigation;
        if policy.recent_closed_limit == 0 { self.closed_tabs.clear(); return; }
        use fm_settings::localization::tr;
        let tab = &self.tabs[index];
        let kind = tab.kind;
        let mut saved = self.saved_tab(index);
        if matches!(kind, TabKind::Directory | TabKind::Search) && saved.is_none() { return; }
        if let Some(saved) = &mut saved {
            saved.sleeping = false;
            saved.pinned = false;
        }
        let title = match kind {
            TabKind::Home => tr("主页").into(),
            TabKind::Settings => tr("设置").into(),
            TabKind::Recycle => tr("回收站").into(),
            TabKind::Search => tr("全局搜索").into(),
            TabKind::Space => crate::space_map::title(&tab.session.directory),
            TabKind::Directory => directory_title(&tab.session.directory),
        };
        let mut closed = ClosedTab {
            analysis_root:(kind==TabKind::Space).then(||tab.session.directory.clone()),
            id: crate::next(),
            title,
            at_ms: Some(crate::operation_history::recorded_now()),
            session_action: true,
            restored: false,
            kind,
            settings_category: if kind == TabKind::Settings && self.active == index {
                self.settings_category(cx)
            } else { crate::settings_tab::category::Category::General.index() },
            saved,
            back: self.tabs[index].back.clone(),
            forward: self.tabs[index].forward.clone(),
            bytes: 0,
        };
        let Ok(bytes) = serde_json::to_vec(&(&closed.saved, &closed.back, &closed.forward)) else {
            return;
        };
        if bytes.len() > CLOSED_BYTES {
            self.operation_error(
                fm_settings::localization::tr("标签已关闭；导航快照超过关闭历史1MiB预算，未记录重开").into(),
                cx,
            );
            return;
        }
        closed.bytes = bytes.len();
        self.closed_tabs.push_back(closed);
        let evicted = policy.trim_closed(&mut self.closed_tabs, |entry| entry.bytes);
        record(
            serde_json::json!({"event":"closed_tab_saved","count":self.closed_tabs.len(),"bytes":self.closed_tabs.iter().map(|x|x.bytes).sum::<usize>(),"evicted":evicted}),
        );

    }
    pub(super) fn reopen_closed_tab(&mut self, cx: &mut Context<Self>) {
        self.enforce_navigation_policy(cx);
        if let Some(id) = self.closed_tabs.iter().rev().find(|tab| !tab.restored).map(|tab| tab.id) {
            self.reopen_history_tab(id, cx);
        }
    }

    pub(super) fn can_reopen_closed_tab(&self) -> bool {
        self.closed_tabs.iter().any(|tab| !tab.restored)
    }

    pub(super) fn reopen_history_tab(&mut self, id: u64, cx: &mut Context<Self>) {
        self.enforce_navigation_policy(cx);
        let Some(position) = self.closed_tabs.iter().position(|tab| tab.id == id && !tab.restored) else { return; };
        if self.tabs.len() >= fm_settings::TAB_LIMIT {
            self.operation_error(fm_settings::localization::tr("标签最多32个，关闭历史仍保留").into(), cx);
            return;
        }
        let mut closed = self.closed_tabs.remove(position).expect("located closed tab");
        let reopened = if let Some(saved) = &closed.saved {
            self.add_tab_saved(saved.directory.path.clone(), closed.kind, Some(saved), cx).map(|index| {
                // Live tabs may carry richer state than the persisted navigation points.
                if !closed.back.is_empty() { self.tabs[index].back = std::mem::take(&mut closed.back); }
                if !closed.forward.is_empty() { self.tabs[index].forward = std::mem::take(&mut closed.forward); }
                index
            })
        } else {
            match closed.kind {
                TabKind::Home => self.add_tab_content(std::path::PathBuf::new(), TabKind::Home, cx),
                TabKind::Settings => {
                    self.open_settings_category(closed.settings_category, cx);
                    (self.tabs[self.active].kind == TabKind::Settings).then_some(self.active)
                        .ok_or_else(|| fm_settings::localization::tr("history.workspace.restore_failed").into())
                }
                TabKind::Space => closed.analysis_root.clone()
                    .ok_or_else(|| fm_settings::localization::tr("history.workspace.restore_failed").to_owned())
                    .and_then(|root|self.open_space_page(root,cx)),
                TabKind::Recycle => self.open_recycle_page_local(cx).then_some(self.active)
                    .ok_or_else(|| fm_settings::localization::tr("history.workspace.restore_failed").into()),
                TabKind::Directory | TabKind::Search => unreachable!("closed navigation tab has a snapshot"),
            }
        };
        let index = match reopened {
            Ok(index) => index,
            Err(e) => {
                self.closed_tabs.insert(position, closed);
                self.operation_error(e, cx);
                return;
            }
        };
        closed.title = closed.display_title();
        closed.restored = true;
        closed.saved = None;
        closed.back = Vec::new();
        closed.forward = Vec::new();
        closed.bytes = closed.title.len();
        self.closed_tabs.insert(position, closed);
        self.activate_page_host(self.tabs[index].session.id, cx);
        self.persist_workspace(cx);
        record(
            serde_json::json!({"event":"closed_tab_reopened","session":self.tabs[index].session.id,"history_id":id,"remaining":self.closed_tabs.iter().filter(|tab| !tab.restored).count()}),
        );
        cx.notify();
    }
    pub(super) fn sleep_active_tab(&mut self, cx: &mut Context<Self>) {
        self.stash_search_draft(cx);
        if self.tabs[self.active].kind != TabKind::Directory {
            self.operation_error(fm_settings::localization::tr("设置标签无需休眠").into(), cx);
            return;
        }
        let Some(next) = self
            .tabs
            .iter()
            .enumerate()
            .find(|(i, t)| *i != self.active && t.kind == TabKind::Directory && !t.sleeping)
            .map(|(i, _)| i)
        else {
            self.operation_error(fm_settings::localization::tr("请先打开另一个非休眠目录标签").into(), cx);
            return;
        };
        if self.tabs[self.active].root_file.is_none() {
            self.operation_error(fm_settings::localization::tr("目录身份尚未确认，稍后再休眠").into(), cx);
            return;
        }
        self.flush_memory_anchors(cx);
        self.memory_tick(cx);
        if self.tabs[self.active].anchor_retry.is_some() || !self.tab_close_ready(self.active, cx) {
            if self.tabs[self.active].memory_notice.is_empty() {
                self.tabs[self.active].memory_notice =
                    fm_settings::localization::tr("\u{6b63}\u{5728}\u{4fdd}\u{5b58}\u{4f1a}\u{8bdd}\u{89c6}\u{56fe}").into();
            }
            record(serde_json::json!({"event":"tab_sleep_deferred_unsaved",
                "session":self.tabs[self.active].session.id,"ticket":self.tabs[self.active].directory_ticket,
                "anchor_pending":self.tabs[self.active].anchor_retry.is_some()}));
            cx.notify();
            return;
        }
        self.suspend_view_thumbnails(cx);
        let t = &mut self.tabs[self.active];
        t.sleeping = true;
        t.task.cancel();
        for lane in [Lane::Directory, Lane::Query, Lane::Preview] {
            t.session.cancel(lane);
        }
        if let Some(media) = t.media.take() {
            media.update(cx, |m, cx| m.deactivate(cx));
        }
        crate::preview_images::replace(&mut t.image, None, cx);
        crate::workspace_host::inspector_pdf::suspend(t, cx);
        t.preview.clear();
        t.cache.clear();
        t.pending_pages.clear();
        t.session.state = LoadState::Cancelled;
        record(
            serde_json::json!({"event":"tab_sleeping","session":t.session.id,"root":t.root_file,"query":t.options.query,"anchor":t.top_row,"selected":t.view.as_ref().map(|v|v.selected),"ui_cached_rows":t.cache.len(),"directory_panel_retained":t.directory_ticket.is_some()}),
        );
        self.active = next;
        self.accessibility_epoch += 1;
        self.restore_list_focus = true;
        self.update_path(cx);
        cx.notify();
    }
    pub(super) fn resume_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        if !self.tabs[index].sleeping {
            return;
        }
        self.tabs[index].sleeping = false;
        self.tabs[index].navigation_expected = self.tabs[index].root_file.as_ref().map(|f| f.id);
        self.tabs[index].keep_anchor = true;
        record(
            serde_json::json!({"event":"tab_waking","session":self.tabs[index].session.id,"root":self.tabs[index].root_file}),
        );
        // Runtime rebind validates the captured root before any resumed read.
        if self.tabs[index].root_file.is_some() {
            self.rebind_roots_for(Vec::new(),Some(index),cx);
        } else {
            self.reload(index,cx);
        }
    }
}
