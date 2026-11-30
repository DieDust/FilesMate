//! Whole-tab moves preserve actor sessions and per-tab state. No catalog/controller is copied.
use super::host;
use crate::navigation::TabDrag;
use crate::*;

pub(crate) struct Pending {
    drag: TabDrag,
    destination: WeakEntity<Browser>,
    before: Option<u64>,
    arrival_x: Option<f32>,
    new_destination: Option<host::TransferShell>,
    split: Option<super::tab_panes::SplitDestination>,
    deadline: Instant,
}
pub(crate) fn locally_idle(s: &Browser) -> bool { local_state(s).idle() }
pub(crate) fn locally_ready_to_close(s: &Browser) -> bool {
    // Session capture/commit is awaited by the owning window.
    // Window close has its own snapshot-commit handshake. Transfer still waits
    // for memory work, while file operations, edits and rebinding stay guarded.
    local_state(s).ready_for_session_close()
}
fn local_state(s:&Browser)->super::policy::DetachState {
    super::policy::DetachState {
        captures: !s.pending_operations.is_empty(),
        native_drag: s.native_drag.is_some(),
        editing: s.naming.is_some() || s.batch_rename.is_some() || s.directory_marquee.active(),
        closing: s.pending_tab_close.is_some() || s.session_closing.is_some(),
        transfer: s.pending_tab_transfer.is_some() || s.workspace_transfer.is_some(),
        memory_pending: s.tabs.iter().any(|t| t.memory_pending.is_some()),
        rebinding: s.tabs.iter().any(|t| t.relocating || directory_startup::transfer_pending(t.pending_directory_startup.as_ref())),
    }
}
/// Intercept hosted transfers and reject directory tabs dropped into the Quick shell.
pub(crate) fn drop_tab(
    s: &mut Browser,
    drag: &TabDrag,
    before: Option<u64>,
    cx: &mut Context<Browser>,
) -> bool {
    if drag.source.entity_id() == cx.entity_id() {
        return false;
    }
    if !s.is_primary {
        s.operation_error("Directory tabs require a regular file window".into(), cx);
        return true;
    }
    let source_hosted = drag
        .source
        .upgrade()
        .is_some_and(|source| source.read(cx).workspace.is_some());
    let source_search = drag.source.upgrade().is_some_and(|source| {
        source
            .read(cx)
            .tabs
            .iter()
            .any(|tab| tab.session.id == drag.session && tab.kind == TabKind::Search)
    });
    let source_has_panes=drag.source.upgrade().is_some_and(|source|source.read(cx).tabs.iter()
        .any(|tab|tab.session.id==drag.session && !tab.panes.model.peers.is_empty()));
    if source_has_panes && s.workspace.as_ref().is_some_and(|binding|binding.embedded.is_some()) {
        s.operation_error(fm_settings::localization::tr("请将分栏标签拖到窗口标签栏，或移到新窗口").into(),cx);
        return true;
    }
    if s.workspace.is_none() && !source_hosted && !source_search && !source_has_panes {
        return false;
    }
    let destination = cx.entity().downgrade();
    let drag = drag.clone();
    if drag
        .source
        .update(cx, |source, cx| {
            request(source, drag.clone(), destination, before, None, None, None, cx)
        })
        .is_err()
    {
        s.operation_error("Source window has closed; tab was retained".into(), cx);
    }
    true
}
pub(crate) fn transfer_to_file_window(s: &mut Browser, cx: &mut Context<Browser>) {
    if !matches!(s.tabs[s.active].kind, TabKind::Directory | TabKind::Search) {
        s.operation_error("Select a file or search tab before moving it".into(), cx);
        return;
    }
    // Avoid opening even an actor-free shell for a request known to be busy.
    if !locally_idle(s) {
        s.operation_error("Complete the current capture, edit or transfer before moving a tab".into(),cx);
        return;
    }
    let existing=host::regular_destination(s,cx);
    let shell=if existing.is_none() {
        match host::open_transfer(s.root.clone(),s.target.clone(),s.theme.clone(),
            s.operations.clone(),s.display,None,cx) {
            Ok(shell)=>Some(shell),Err(e)=>{s.operation_error(e,cx);return;}
        }
    } else {None};
    let destination=existing.map(|p|p.downgrade()).unwrap_or_else(||shell.as_ref().unwrap().panel.clone());
    s.stash_search_draft(cx);
    let drag = s.captured_tab_drag(s.active, cx);
    request(s, drag, destination, None, shell, None, None, cx);

}
/// Context-menu Move must create a new window, never reuse another open window.
pub(crate) fn can_move_tab_to_new_window(s: &Browser, session: u64) -> bool {
    s.is_primary && locally_ready_to_close(s) && !s.approved_chrome.batch_closing_tabs
        && s.tabs.iter().find(|tab| tab.session.id == session).is_some_and(movable)
}
pub(crate) fn move_tab_to_new_window(s: &mut Browser, session: u64, cx: &mut Context<Browser>) {
    move_tab_at(s, session, None, cx);
}

pub(super) fn move_tab_at(s: &mut Browser, session: u64, position: Option<crate::tab_detach::ScreenPoint>,
    cx: &mut Context<Browser>) {
    if !can_move_tab_to_new_window(s, session) { return; }
    let Some(index) = s.tabs.iter().position(|tab| tab.session.id == session) else { return; };
    let drag = s.captured_tab_drag(index, cx);
    tear_off_dragged_tab(s, drag, position, cx);
}

pub(crate) fn tear_off_dragged_tab(s: &mut Browser, drag: TabDrag, position: Option<crate::tab_detach::ScreenPoint>,
    cx: &mut Context<Browser>) {
    if !can_move_tab_to_new_window(s, drag.session)
        || !s.tabs.iter().any(|t| t.session.id == drag.session && matches_drag(t, &drag))
    {
        s.operation_error(fm_settings::localization::tr("来源标签已关闭或改变，未转移").into(), cx);
        return;
    }
    let Some(index) = s.tabs.iter().position(|tab| tab.session.id == drag.session) else { return; };
    if !super::tab_panes::can_close_tab(s, index, cx) {
        s.operation_error(fm_settings::localization::tr("请完成分栏中的编辑或等待操作结束后重试").into(), cx);
        return;
    }
    // Validate the captured target before creating a destination. Right-clicking
    // an inactive tab must not activate it or start a save for another tab.
    if let Some(binding) = s.tabs[index].search_page.as_ref() {
        if let Err(error) = binding.prepare_rehost(cx) {
            s.operation_error(error, cx); return;
        }
    }
    s.stash_search_draft(cx);
    let shell=match host::open_transfer(s.root.clone(),s.target.clone(),s.theme.clone(),
        s.operations.clone(),s.display,position,cx) {
        Ok(shell)=>shell,Err(error)=>{s.operation_error(error,cx);return;}
    };
    request(s, drag, shell.panel.clone(), None, Some(shell), None, None, cx);
}

pub(crate) fn join_dragged_tab(
    s: &mut Browser, drag: TabDrag, destination: WeakEntity<Browser>, before: Option<u64>,
    arrival_x: Option<f32>,
    cx: &mut Context<Browser>,
) {
    request(s, drag, destination, before, None, arrival_x, None, cx);
}
pub(crate) fn request_to(
    s: &mut Browser,
    destination: WeakEntity<Browser>,
    cx: &mut Context<Browser>,
) {
    s.stash_search_draft(cx);
    let drag = s.captured_tab_drag(s.active, cx);
    request(s, drag, destination, None, None, None, None, cx);
}
pub(super) fn can_move_to_split(s: &Browser, drag: &TabDrag) -> bool {
    s.tabs.iter().any(|tab| tab.session.id == drag.session && matches_drag(tab, drag)
        && !tab.sleeping && tab.kind != TabKind::Settings && tab.panes.model.peers.is_empty())
}

#[cfg(windows)]
pub(super) fn move_to_split(s: &mut Browser, drag: TabDrag, owner: WeakEntity<Browser>,
    target: super::tab_panes::SplitDestination, cx: &mut Context<Browser>)
{
    if can_move_to_split(s, &drag) {
        request(s, drag, owner, None, None, None, Some(target), cx);
    }
}

fn request(
    s: &mut Browser,
    drag: TabDrag,
    destination: WeakEntity<Browser>,
    before: Option<u64>,
    new_destination: Option<host::TransferShell>,
    arrival_x: Option<f32>,
    split: Option<super::tab_panes::SplitDestination>,
    cx: &mut Context<Browser>,
) {
    if !locally_ready_to_close(s) || s.approved_chrome.batch_closing_tabs {
        s.operation_error(
            "Complete the current capture, edit or transfer before moving a tab".into(),
            cx,
        );
        return;
    }
    // Drop handlers already borrow the destination. Validate its role in tick, after that callback ends.
    if destination.upgrade().is_none() {
        s.operation_error("Destination file window has closed".into(), cx);
        return;
    }
    let Some(index) = s.tabs.iter().position(|tab| tab.session.id == drag.session) else {
        s.operation_error("Source tab has closed".into(), cx);
        return;
    };
    let tab = &s.tabs[index];
    if !matches_drag(tab, &drag) {
        s.operation_error(fm_settings::localization::tr("来源标签已关闭或改变，未转移").into(), cx);
        return;
    }
    // A tab cannot be reparented into a Browser that it already owns.
    if tab.panes.model.peers.iter().any(|peer|peer.entity_id()==destination.entity_id()) {
        s.operation_error(fm_settings::localization::tr("无法将标签移入它自己的分栏").into(),cx);
        return;
    }
    // The destination is borrowed by its drop callback; the cycle gate above
    // must run before reading any child entity.
    if !super::tab_panes::can_close_tab(s,index,cx) {
        s.operation_error(fm_settings::localization::tr("请完成分栏中的编辑或等待操作结束后重试").into(),cx);
        return;
    }
    let tab=&s.tabs[index];
    let ready = match tab.kind {
        TabKind::Directory => {
            super::policy::movable_tab(drag.bound.is_some(), drag.sleeping, drag.ticket.is_some())
                .map_err(String::from)
        }
        TabKind::Search => tab
            .search_page
            .as_ref()
            .ok_or_else(|| "Search editor is unavailable".to_owned())
            .and_then(|binding| binding.prepare_rehost(cx).map(|_| ())),
        TabKind::Home | TabKind::Settings | TabKind::Recycle => Ok(()),
    };
    if let Err(e) = ready {
        s.operation_error(e, cx);
        return;
    }
    s.stash_search_draft(cx);
    let ready=locally_ready_to_close(s);
    // The closure owns ONLY this request's shell. Rejection drops that closure;
    // it never attaches a new lease to, or drops the lease of, an older Pending.
    if !accept_pending(&mut s.workspace_transfer,ready,move || Pending {
        drag,
        destination,
        before,
        arrival_x,
        new_destination,
        split,
        deadline: Instant::now() + Duration::from_secs(4),
    }) {
        s.operation_error("Tab transfer admission changed; source retained".into(),cx);
        return;
    }
    cx.notify();
}
// Production admission seam: absence + readiness are checked before building
// a new transaction. The owned factory (and only its lease) drops on rejection.
fn accept_pending<T>(slot:&mut Option<T>,ready:bool,make:impl FnOnce()->T)->bool {
    if !ready || slot.is_some() {return false;}
    *slot=Some(make());
    true
}
fn movable(t: &Tab) -> bool {
    t.pending_tab_admission.is_none() && !t.unavailable && !t.relocating && match t.kind {
        TabKind::Directory => t.root_file.is_some() && t.directory_ticket.is_some(),
        TabKind::Search => t.search_page.is_some(),
        TabKind::Home | TabKind::Settings | TabKind::Recycle => true,
    }
}

fn matches_drag(t: &Tab, drag: &TabDrag) -> bool {
    // Scrolling, loading rows and changing sort can refresh the same actor
    // between picking up the tab and transferring it.
    movable(t)
        && t.root_file == drag.bound
        && t.directory_ticket == drag.ticket
        && t.sleeping == drag.sleeping
}
pub(super) fn deactivate_preview(tab: &mut Tab, cx: &mut App) {
    tab.session.begin(Lane::Preview);
    if let Some(media) = tab.media.take() {
        media.update(cx, |m, cx| m.deactivate(cx));
    }
    // Existing text/image remains usable; an explicit selection refreshes it in the destination.
    tab.defer_restored_media = tab
        .primary
        .as_ref()
        .is_some_and(|(_, f)| fm_application::is_media(&f.path));
}
pub(crate) fn tick(s: &mut Browser, cx: &mut Context<Browser>) {
    super::tab_panes::prepare(s,cx);
    super::pane_controls::tick(s,cx);
    let Some(pending) = s.workspace_transfer.take() else {
        return;
    };
    let fail = |s: &mut Browser, e: String, cx: &mut Context<Browser>| {
        record(
            serde_json::json!({"event":"workspace_tab_transfer_rejected","session":pending.drag.session,"reason":e}),
        );
        s.operation_error(e, cx);
    };
    let Some(index) = s
        .tabs
        .iter()
        .position(|t| t.session.id == pending.drag.session)
    else {
        fail(s, "Source tab has closed".into(), cx);
        return;
    };
    if !matches_drag(&s.tabs[index], &pending.drag)
        || pending.split.is_some() && !can_move_to_split(s, &pending.drag)
        || !super::tab_panes::can_close_tab(s,index,cx)
        || !s.pending_operations.is_empty()
        || s.native_drag.is_some()
        || s.naming.is_some()
        || s.batch_rename.is_some()
        || s.session_closing.is_some()
        || s.pending_tab_close.is_some()
    {
        fail(
            s,
            "Source tab changed or is closing; no tab moved".into(),
            cx,
        );
        return;
    }
    if Instant::now() >= pending.deadline {
        fail(s, "Tab transfer timed out; source retained".into(), cx);
        return;
    }
    if s.tabs.iter().any(|t| t.memory_pending.is_some())
        || !s.tab_close_ready(index, cx)
        || s.seen_revision != s.operations.read(cx).revision
    {
        s.workspace_transfer = Some(pending);
        return;
    }
    let Some(destination) = pending.destination.upgrade() else {
        fail(
            s,
            "Destination window has closed; source retained".into(),
            cx,
        );
        return;
    };
    let search_snapshot = match s.tabs[index]
        .search_page
        .as_ref()
        .map(|binding| binding.prepare_rehost(cx))
        .transpose()
    {
        Ok(snapshot) => snapshot,
        Err(e) => {
            fail(s, e, cx);
            return;
        }
    };
    let old_active = s.tabs[s.active].session.id;
    let moving_active = old_active == pending.drag.session;
    let tag_scope = moving_active.then(|| s.tag_result_scope()).flatten();
    let mut move_into = |d: &mut Browser, seed: Option<u64>, dcx: &mut Context<Browser>| -> Result<bool, String> {
        if !d.is_primary || !locally_ready_to_close(d) || d.approved_chrome.batch_closing_tabs {
            return Err("Destination is busy or closing; source retained".into());
        }
        if d.tabs.len() >= fm_settings::TAB_LIMIT {
            return Err("Destination tab limit reached; source retained".into());
        }
        if d.seen_revision != d.operations.read(dcx).revision
            || d.tabs.iter().any(|t| t.memory_pending.is_some())
        {
            return Ok(false);
        }
        // Only the exact Home seed of our unpublished shell is disposable.
        let initial_home=seed.or_else(|| pending.new_destination.as_ref().filter(|shell|
            d.tabs.len()==1 && d.tabs[0].session.id==shell.home
                && d.tabs[0].kind==TabKind::Home && d.tabs[0].back.is_empty()
                && d.tabs[0].forward.is_empty() && d.tabs[0].panes.model.peers.is_empty()
        ).map(|shell|shell.home));
        let insert = match pending.before {
            Some(id) => d
                .tabs
                .iter()
                .position(|t| t.session.id == id)
                .ok_or("Destination insertion tab has closed")?,
            None => d.tabs.len(),
        };
        let kind = s.tabs[index].kind;
        if matches!(kind, TabKind::Directory | TabKind::Search) {
            let source_record=s.saved_tab(index).ok_or("Source record is not yet admitted")?;
            d.preflight_tab_record(&source_record.directory.path,kind,Some(&source_record),dcx)?;
        } else if d.tabs.iter().any(|tab| tab.kind == kind && Some(tab.session.id) != initial_home) {
            return Err(fm_settings::localization::tr("目标窗口已打开此页面").into());
        }
        d.tabs.try_reserve(1).map_err(|_|"Destination cannot allocate tab; source retained")?;
        s.tabs.try_reserve(1).map_err(|_|"Source cannot allocate recovery Home; source retained")?;
        let search_binding = search_snapshot
            .clone()
            .map(|snapshot| d.prepare_search_rehost_host(snapshot, dcx))
            .transpose()?;
        #[cfg(feature="experimental-compact-index")]
        let scoped=s.tabs[index].experimental.as_ref().map(|p|p.pane);
        #[cfg(not(feature="experimental-compact-index"))]
        let scoped_done=false;
        #[cfg(feature="experimental-compact-index")]
        let scoped_done=if let Some(pane)=scoped{crate::pane_dispatch::transfer(pane,dcx.entity().downgrade(),dcx)?;true}else{false};
        if scoped_done {
            // The complete Tab below carries its pending intent and lifetime.
        } else if s.tabs[index].directory_ticket.is_some() {
            if let Some(shell)=&pending.new_destination {shell.begin_handoff();}
            if let Err(error)=s.directories.client.handoff_to(pending.drag.session, &d.directories.client) {
                // Mailbox transfer is synchronous under one lock and changes no route on Err.
                if let Some(shell)=&pending.new_destination {shell.reject_handoff();}
                return Err(error);
            }
        } else if !s.tabs[index].sleeping && kind == TabKind::Directory {
            return Err("Source directory is not ready".into());
        }
        if let Some(shell)=&pending.new_destination {shell.begin_handoff();}
        // Preserve both editors before update_path restores the moved tab draft.
        s.stash_search_draft(dcx);
        d.stash_search_draft(dcx);
        // All fallible validation precedes handoff and removal.
        d.before_page_activation(dcx);
        let mut tab = s.tabs.remove(index);
        if let Some(mut old) = tab.search_page.take() {
            old.editor.update(dcx, |page, cx| page.set_active(false, cx));
            old.detach_owner();
        }
        tab.search_page = search_binding;
        deactivate_preview(&mut tab, dcx);
        if kind == TabKind::Settings {
            let query = s.settings_query.read(dcx).buffer.clone();
            d.settings_query.update(dcx, |input, cx| {
                input.buffer = query;
                cx.notify();
            });
            if let Some(page) = &tab.workspace_settings {
                dcx.observe(&page.presentation, |_, _, cx| cx.notify()).detach();
            } else if let Some(presentation) = &tab.legacy_settings_presentation {
                dcx.observe(presentation, |_, _, cx| cx.notify()).detach();
            }
        }
        // Hosted tabs remain in memory; avoid importing references into the legacy two-slot GC.
        tab.view_reference = None;
        tab.memory_seen = None;
        tab.memory_loaded = true;
        let sleeping = tab.sleeping;
        let old_destination_active = d.tabs[d.active].session.id;
        if let Some(left) = pending.arrival_x {
            d.functionality.insertion.borrow_mut().prepare_tab_drop(pending.drag.session, left);
        }
        d.tabs.insert(insert, tab);
        let active =
            super::policy::merged_active(pending.drag.session, old_destination_active, sleeping);
        d.active = d.tabs.iter().position(|t| t.session.id == active).unwrap();
        if let Some(seed) = seed {
            let initial = d.tabs.iter().position(|tab| tab.session.id == seed)
                .expect("prepared pane still has its seed tab");
            d.tabs.remove(initial).task.cancel();
            d.active -= usize::from(initial < d.active);
        } else if let Some(initial) = initial_home.filter(|_| !sleeping) {
            if let Some(index) = d.tabs.iter().position(|tab| tab.session.id == initial) {
                // Handoff has succeeded and a directory remains. Use normal
                // teardown so actor sessions, tasks, and media are closed.
                d.close_tab_at(index, dcx);
                record(serde_json::json!({"event":"workspace_initial_directory_replaced",
                    "initial_session":initial,"moved_session":pending.drag.session,"tabs":d.tabs.len()}));
            }
        }
        d.accessibility_epoch += 1;
        d.restore_list_focus = d.tabs[d.active].kind == TabKind::Directory;
        d.update_path(dcx);
        d.after_page_activation(dcx);
        if let Some(scope) = tag_scope { d.open_tag_pane(scope, dcx); }
        d.confirm_search_page_view(pending.drag.session, dcx);
        d.persist_workspace(dcx);
        dcx.notify();
        Ok(true)
    };
    let moved = destination.update(cx, |owner, cx| {
        let Some(target) = &pending.split else { return move_into(owner, None, cx) };
        if !locally_ready_to_close(owner) || owner.approved_chrome.batch_closing_tabs {
            return Err("Destination is busy or closing; source retained".into());
        }
        let split = super::tab_panes::prepare_split_transfer(owner, target, cx)?;
        if !split.peer.update(cx, |peer, cx| move_into(peer, split.seed, cx))? {
            return Ok(false);
        }
        super::tab_panes::commit_split_transfer(owner, split, cx);
        Ok(true)
    });
    match moved {
        Ok(false) => {
            s.workspace_transfer = Some(pending);
        }
        Ok(true) => {
            if let Some(shell)=&pending.new_destination {shell.commit(cx);}
            let empty_host = s.tabs.is_empty() && pending.new_destination.is_none();
            if !s.tabs.iter().any(|t| matches!(t.kind,TabKind::Directory|TabKind::Home)) {
                s.ensure_recovery_home(cx).expect("pre-reserved recovery Home");
            }
            if empty_host {
                host::close_merged_window(s, s.tabs[0].session.id, cx);
            }
            s.active = s
                .tabs
                .iter()
                .position(|t| t.session.id == old_active)
                .unwrap_or(index.min(s.tabs.len() - 1));
            if s.settings_return_session == Some(pending.drag.session) {
                s.settings_return_session = s
                    .tabs
                    .iter()
                    .find(|t| t.kind == TabKind::Directory)
                    .map(|t| t.session.id);
            }
            s.accessibility_epoch += 1;
            if moving_active { s.close_tag_page(cx); s.close_chrome_menu(); }
            s.restore_list_focus = s.tabs[s.active].kind == TabKind::Directory;
            s.update_path(cx);
            s.resume_search_editor_host(false, cx);
            s.persist_workspace(cx);
            record(
                serde_json::json!({"event":"workspace_tab_transfer_committed","session":pending.drag.session,"from_panel":s.workspace.as_ref().map(|b|b.panel.0)}),
            );
            cx.notify();
        }
        Err(e) => fail(s, e, cx),
    }
}

/// Collapse is all-or-nothing: rejected capacities/edits leave both panels unchanged.
pub(crate) fn merge_panel(
    source: &Entity<Browser>,
    destination: &Entity<Browser>,
    cx: &mut App,
) -> Result<(), String> {
    source.update(cx, |s, scx| {
        destination.update(scx, |d, dcx| merge_tabs(s, d, None, dcx))
    })
}

pub(super) struct PaneMerge {
    pub index: usize,
    pub keep_primary: bool,
    pub promote_incoming: bool,
    pub surviving_group: Option<fm_settings::SavedPanes>,
}

pub(super) fn merge_tabs(
    s: &mut Browser,
    d: &mut Browser,
    pane: Option<PaneMerge>,
    dcx: &mut Context<Browser>,
) -> Result<(), String> {
            let replaced = pane.as_ref().filter(|pane| !pane.keep_primary).map(|pane| pane.index);
            if !locally_idle(s) || !locally_idle(d) || !super::tab_panes::idle(s,dcx)
                || (pane.is_none() && !super::tab_panes::idle(d,dcx))
            {
                return Err("A panel has a pending capture, edit, rebind or transfer".into());
            }
            if s.tabs.iter().any(|t| t.kind == TabKind::Settings)
                && d.tabs.iter().any(|t| t.kind == TabKind::Settings)
            {
                return Err(
                    "Both panels have a Settings tab; close one Settings tab before merging".into(),
                );
            }
            if s.tabs.len() + d.tabs.len() - usize::from(replaced.is_some()) > fm_settings::TAB_LIMIT {
                return Err("Merged tabs exceed the tab limit; both panels retained".into());
            }
            let mut records=Vec::new();
            records.try_reserve(s.tabs.len()+d.tabs.len()).map_err(|_|"Not enough memory to preflight merged tabs")?;
            for (i, tab) in d.tabs.iter().enumerate() {
                if Some(i) != replaced && matches!(tab.kind, TabKind::Directory | TabKind::Search) {
                    let mut saved = d.saved_tab(i).ok_or("An unconfirmed tab cannot be merged")?;
                    if let Some(pane) = pane.as_ref().filter(|pane| pane.index == i) {
                        saved.panes = if pane.promote_incoming { None } else { pane.surviving_group.clone() };
                    }
                    records.push(saved);
                }
            }
            for (i, tab) in s.tabs.iter().enumerate() {
                if matches!(tab.kind, TabKind::Directory | TabKind::Search) {
                    let mut saved = s.saved_tab(i).ok_or("An unconfirmed tab cannot be merged")?;
                    if i == s.active && tab.kind == TabKind::Directory {
                        if let Some(pane) = pane.as_ref().filter(|pane| pane.promote_incoming) {
                            saved.panes = pane.surviving_group.clone();
                        }
                    }
                    records.push(saved);
                }
            }
            d.preflight_tab_snapshot(records,dcx)?;
            d.tabs.try_reserve(s.tabs.len()).map_err(|_|"Destination cannot allocate merged tabs; sources retained")?;
            if pane.is_some() {
                d.session_leases.try_reserve(s.session_leases.len()).map_err(|_|"Not enough memory to retain pane view leases")?;
            }
            let search_bindings = s
                .tabs
                .iter()
                .filter_map(|tab| tab.search_page.as_ref())
                .map(|binding| {
                    let snapshot = binding.prepare_rehost(dcx)?;
                    let owner = snapshot.session;
                    d.prepare_search_rehost_host(snapshot, dcx)
                        .map(|binding| (owner, binding))
                })
                .collect::<Result<std::collections::HashMap<_, _>, String>>()?;
            let mut search_bindings = search_bindings;
            let ids: Vec<_> = s
                .tabs
                .iter()
                .filter(|t| t.directory_ticket.is_some())
                .map(|t| t.session.id)
                .collect();
            #[cfg(feature="experimental-compact-index")]
            let scoped=s.tabs.iter().filter_map(|t|t.experimental.as_ref().map(|p|p.pane)).collect::<Vec<_>>();
            #[cfg(not(feature="experimental-compact-index"))]
            let scoped_done=false;
            #[cfg(feature="experimental-compact-index")]
            let scoped_done=if crate::compact_owner::is_present(dcx){
                if s.tabs.iter().any(|t|t.directory_ticket.is_some()&&t.experimental.is_none()){return Err("mixed legacy/experimental transfer is not atomic; sources retained".into())}
                if !scoped.is_empty(){crate::pane_dispatch::transfer_many(&scoped,dcx.entity().downgrade(),dcx)?;}true
            }else{false};
            if !scoped_done && ids.iter().any(|id| !s.directories.client.owns_session(*id)) {
                return Err("Source session ownership changed".into());
            }
            if !scoped_done {
            s.directories
                .client
                .handoff_many_to(&ids, &d.directories.client)?;
            }
            s.stash_search_draft(dcx);
            d.stash_search_draft(dcx);
            if s.tabs.iter().any(|t| t.kind == TabKind::Settings) {
                let query = s.settings_query.read(dcx).buffer.clone();
                d.settings_query.update(dcx, |input, cx| {
                    input.buffer = query;
                    cx.notify();
                });
            }
            let active = s.tabs[s.active].session.id;
            let sleeping = s.tabs[s.active].sleeping;
            if s.tabs[s.active].kind == TabKind::Settings {
                d.settings_return_session = s.settings_return_session;
            }
            let old_destination_active = d.tabs[d.active].session.id;
            d.before_page_activation(dcx);
            let insertion = pane.as_ref().map_or(d.tabs.len(), |pane| pane.index + 1);
            for (offset, mut tab) in s.tabs.drain(..).enumerate() {
                if let Some(mut old) = tab.search_page.take() {
                    old.editor.update(dcx, |page, cx| page.set_active(false, cx));
                    old.detach_owner();
                }
                tab.search_page = search_bindings.remove(&tab.session.id);
                deactivate_preview(&mut tab, dcx);
                if let Some(page) = &tab.workspace_settings {
                    dcx.observe(&page.presentation, |_, _, cx| cx.notify()).detach();
                }
                d.tabs.insert(insertion + offset, tab);
            }
            // Both callers remove the empty source before it can render again.
            if pane.is_some() {
                d.session_leases.append(&mut s.session_leases);
            }
            let active = if pane.is_some() {
                active
            } else {
                super::policy::merged_active(active, old_destination_active, sleeping)
            };
            d.active = d
                .tabs
                .iter()
                .position(|t| t.session.id == active)
                .unwrap_or(d.active);
            d.closed_tabs.extend(s.closed_tabs.drain(..));
            while d.closed_tabs.len() > 16
                || d.closed_tabs.iter().map(|t| t.bytes).sum::<usize>() > 1024 * 1024
            {
                d.closed_tabs.pop_front();
            }
            if pane.is_none() {
                d.accessibility_epoch += 1;
                d.restore_list_focus = d.tabs[d.active].kind == TabKind::Directory;
                d.update_path(dcx);
                d.after_page_activation(dcx);
                dcx.notify();
            }
            Ok(())
}

#[cfg(test)]
mod request_admission_tests {
    use super::accept_pending;
    use std::{cell::RefCell,rc::Rc};
    // Test the actual production slot/factory function, using inert RAII leases.
    // These tests do not instantiate GPUI windows or claim native lifecycle proof.
    struct Lease {id:u64,dropped:Rc<RefCell<Vec<u64>>>}
    impl Drop for Lease {fn drop(&mut self){self.dropped.borrow_mut().push(self.id);}}
    struct Request {session:u64,destination:u64,lease:Option<Lease>}
    fn factory(session:u64,destination:u64,lease:Option<Lease>,built:Rc<RefCell<Vec<u64>>>)->impl FnOnce()->Request {
        move || {built.borrow_mut().push(session);Request{session,destination,lease}}
    }
    #[test]
    fn admission_moves_exact_new_shell_into_exact_request() {
        let drops=Rc::new(RefCell::new(vec![]));let built=Rc::new(RefCell::new(vec![]));let mut slot=None;
        assert!(accept_pending(&mut slot,true,factory(10,20,Some(Lease{id:30,dropped:drops.clone()}),built.clone())));
        let p=slot.as_ref().unwrap();assert_eq!((p.session,p.destination,p.lease.as_ref().unwrap().id),(10,20,30));
        assert_eq!(*built.borrow(),vec![10]);assert!(drops.borrow().is_empty());
        drop(slot);assert_eq!(*drops.borrow(),vec![30]);
    }
    #[test]
    fn rejected_busy_request_drops_only_its_unaccepted_shell_without_building() {
        let drops=Rc::new(RefCell::new(vec![]));let built=Rc::new(RefCell::new(vec![]));let mut slot=None;
        assert!(!accept_pending(&mut slot,false,factory(10,20,Some(Lease{id:30,dropped:drops.clone()}),built.clone())));
        assert!(slot.is_none());assert!(built.borrow().is_empty());assert_eq!(*drops.borrow(),vec![30]);
    }
    #[test]
    fn repeated_request_cannot_replace_old_pending_or_old_shell() {
        let drops=Rc::new(RefCell::new(vec![]));let built=Rc::new(RefCell::new(vec![]));let mut slot=None;
        assert!(accept_pending(&mut slot,true,factory(1,2,Some(Lease{id:3,dropped:drops.clone()}),built.clone())));
        for (ready,id) in [(false,4),(true,5)] {
            assert!(!accept_pending(&mut slot,ready,factory(id,99,Some(Lease{id,dropped:drops.clone()}),built.clone())));
            let old=slot.as_ref().unwrap();assert_eq!((old.session,old.destination,old.lease.as_ref().unwrap().id),(1,2,3));
        }
        assert_eq!(*built.borrow(),vec![1]);assert_eq!(*drops.borrow(),vec![4,5]);
        drop(slot.take());assert_eq!(*drops.borrow(),vec![4,5,3]);
        assert!(accept_pending(&mut slot,true,factory(6,7,None,built.clone())));
        assert_eq!(slot.as_ref().unwrap().session,6);assert!(slot.as_ref().unwrap().lease.is_none());
    }
    #[test]
    fn existing_destination_request_has_no_cleanup_capability_and_cannot_steal_old_one() {
        let drops=Rc::new(RefCell::new(vec![]));let built=Rc::new(RefCell::new(vec![]));let mut slot=None;
        assert!(accept_pending(&mut slot,true,factory(1,2,Some(Lease{id:3,dropped:drops.clone()}),built.clone())));
        assert!(!accept_pending(&mut slot,true,factory(4,5,None,built.clone())));
        assert_eq!(slot.as_ref().unwrap().lease.as_ref().unwrap().id,3);assert!(drops.borrow().is_empty());
        drop(slot.take());assert_eq!(*drops.borrow(),vec![3]);
        assert!(accept_pending(&mut slot,true,factory(4,5,None,built)));
        drop(slot);assert_eq!(*drops.borrow(),vec![3]);
    }
}
