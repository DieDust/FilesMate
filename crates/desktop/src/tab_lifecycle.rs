use crate::{Browser, TabKind, record};
use fm_contracts::*;
use fm_settings::SavedTab;
use gpui::*;

const CLOSED_BYTES: usize = 1024 * 1024;
pub(super) struct ClosedTab {
    pub saved: SavedTab,
    pub back: Vec<SavedTab>,
    pub forward: Vec<SavedTab>,
    pub bytes: usize,
}
impl Browser {
    pub(super) fn remember_closed_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        let policy = self.preferences.read(cx).prefs.workspace.navigation;
        if policy.recent_closed_limit == 0 { self.closed_tabs.clear(); return; }
        let Some(mut saved) = self.saved_tab(index) else {
            return;
        };
        saved.sleeping = false;
        saved.pinned = false;
        let mut closed = ClosedTab {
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
        if self.tabs.len() >= fm_settings::TAB_LIMIT {
            self.operation_error(fm_settings::localization::tr("标签最多32个，关闭历史仍保留").into(), cx);
            return;
        }
        let Some(closed) = self.closed_tabs.pop_back() else {
            self.operation_error(fm_settings::localization::tr("没有可重开的目录标签").into(), cx);
            return;
        };
        let mut saved=closed.saved.clone();
        saved.back=closed.back.iter().map(SavedTab::point).collect();
        saved.forward=closed.forward.iter().map(SavedTab::point).collect();
        let index=match self.add_tab_saved(saved.directory.path.clone(),
            if saved.page_kind==fm_settings::SavedPageKind::Search{TabKind::Search}else{TabKind::Directory},Some(&saved),cx){
            Ok(i)=>i,Err(e)=>{self.closed_tabs.push_back(closed);self.operation_error(e,cx);return;}
        };
        self.tabs[index].back = closed.back;
        self.tabs[index].forward = closed.forward;
        self.activate_page_host(self.tabs[index].session.id, cx);
        record(
            serde_json::json!({"event":"closed_tab_reopened","session":self.tabs[index].session.id,"saved":closed.saved,"remaining":self.closed_tabs.len()}),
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
