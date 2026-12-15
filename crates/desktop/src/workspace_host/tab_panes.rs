//! Embed the existing Browser inside its owning tab. Never creates an OS window.
use super::pane_geometry::{Axis, Grab, Layout, Rect};
use super::pane_drop_geometry::{self, DropPlan};
use crate::*;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
#[path = "pane_drop.rs"]
mod drop_zone;
pub(crate) use drop_zone::{SidebarDestination, SidebarDrag};
pub(super) use drop_zone::NativeSplit as SplitDestination;
#[cfg(windows)]
pub(crate) use drop_zone::{NativeSplit, can_split_drag, drop_native_tab, native_preview, native_split};
#[path = "pane_title.rs"]
mod title;
#[path = "folder_tabs.rs"]
mod folder_tabs;
pub(crate) use folder_tabs::{
    FolderTabDrag, Target as FolderTabTarget, clicked_folder_tab_target,
    drop_folder_tab_in_native_target, drop_folder_tab_onto_tabs, folder_tab_navigation_pin,
    open_dropped_folder_tabs, open_verified_folder_tab,
};
#[cfg(windows)]
pub(crate) use folder_tabs::{
    drop_folder_tab_to_native_folder_strip, drop_folder_tab_to_native_split, native_drop_top_tab,
    native_folder_hover, native_folder_strip,
};
pub(crate) use folder_tabs::shift_focused as shift_focused_folder_tab;

pub(crate) fn folder_strip_has_focus(s: &Browser, w: &Window, cx: &App) -> bool {
    folder_tabs::strip_has_focus(s, w, cx)
}
pub(crate) use title::{PaneDrop, PaneTitleDrag, TabNameTarget, drop_in_native_target, drop_onto_tabs, group_labels, segment_handle};

pub(crate) struct State {
    pub model: super::pane_state::State<Entity<Browser>>,
    folder_tabs: folder_tabs::Shared,
    folder_tabs_visible: Cell<bool>,
    folder_strip: folder_tabs::Strip,
    pub(super) comparison: super::comparison::Shared,
    pub restore: Option<fm_settings::SavedPanes>,
    pub saved: Option<fm_settings::SavedPanes>,
    restoring: bool,
    layout_ratios: std::collections::BTreeMap<Layout,[f32;2]>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    resize_grab: Rc<Cell<Option<Grab>>>,
    resize_start: Option<(Layout,[f32;2])>,
    owner: Rc<RefCell<Option<(WeakEntity<Browser>, u64)>>>,
    pub sidebar_width: Rc<Cell<Option<f32>>>,
    pub sidebar_motion: Rc<RefCell<crate::sidebar::motion::Motion>>,
    pub shell_width: Rc<Cell<f32>>,
    shared_layout: Rc<Cell<Layout>>,
    shared_order: Rc<Cell<[usize; 4]>>,
    drop_preview: Rc<RefCell<Option<drop_zone::Preview>>>,
    drop_request: u64,
    pub inspector: super::shared_inspector::Shared,
    pub inspector_entry: Option<Entry>,
    pub inspector_request: super::inspector_session::Request,
    pub page_chrome: Option<chrome_ui::ShellSlots>,
    pub columns: super::pane_controls::State,
    pub accessibility: super::pane_accessibility::State,
    observer: Option<EntityId>,
    subscriptions: Vec<Subscription>,
}
impl Default for State {
    fn default() -> Self {
        Self {
            model: Default::default(),
            folder_tabs: Default::default(),
            folder_tabs_visible: Cell::new(false),
            folder_strip: Default::default(),
            comparison: Default::default(),
            restore: None,
            saved: None,
            restoring: false,
            layout_ratios: Default::default(),
            bounds: Default::default(),
            resize_grab: Default::default(),
            resize_start:None,
            owner: Default::default(),
            sidebar_width: Default::default(),
            sidebar_motion: Default::default(),
            shell_width: Default::default(),
            shared_layout: Default::default(),
            shared_order: Rc::new(Cell::new(fm_settings::DEFAULT_PANE_ORDER)),
            drop_preview: Default::default(),
            drop_request: 0,
            inspector: Default::default(), inspector_entry: None, inspector_request: Default::default(),
            page_chrome: None,
            columns: Default::default(),
            accessibility: Default::default(),
            observer: None,
            subscriptions: Vec::new(),
        }
    }
}
impl State {
    fn committed_geometry(&self) -> super::pane_geometry::State {
        let mut geometry = self.model.geometry.clone();
        if let Some((layout, ratios)) = self.resize_start {
            if geometry.layout == layout {
                geometry.ratios = ratios;
            }
        }
        geometry
    }

    fn remove_peer(&mut self, slot: usize, geometry: super::pane_geometry::State) {
        self.folder_tabs.borrow_mut().physical_slots[slot..].rotate_left(1);
        self.model.peers.remove(slot - 1);
        self.install_close_geometry(geometry);
    }

    fn park_peer(&mut self, slot: usize, promoted: bool, geometry: super::pane_geometry::State) {
        self.model.park_peer(slot, promoted, &mut self.folder_tabs.borrow_mut().physical_slots);
        self.install_close_geometry(geometry);
    }

    fn install_close_geometry(&mut self, geometry: super::pane_geometry::State) {
        let previous = self.committed_geometry();
        self.layout_ratios.insert(previous.layout, previous.ratios);
        self.model.geometry = geometry;
        self.resize_grab.set(None);
        self.resize_start = None;
        self.drop_preview.borrow_mut().take();
        self.drop_request = self.drop_request.wrapping_add(1);
        self.page_chrome = None;
        self.accessibility = Default::default();
    }
}
#[derive(Clone)]
pub(crate) struct Embedded {
    pub(super) pane_index: usize,
    folder_tabs: folder_tabs::Shared,
    folder_strip: folder_tabs::Strip,
    pub(super) owner: Rc<RefCell<Option<(WeakEntity<Browser>, u64)>>>,
    pub(super) comparison: super::comparison::Shared,
    visible: Rc<Cell<bool>>,
    pub(super) is_active: Rc<Cell<bool>>,
    pub inspector: super::shared_inspector::Shared,
    pub sidebar_width: Rc<Cell<Option<f32>>>,
    pub sidebar_motion: Rc<RefCell<crate::sidebar::motion::Motion>>,
    pub shell_width: Rc<Cell<f32>>,
    content_bounds: Rc<Cell<Bounds<Pixels>>>,
    shared_layout: Rc<Cell<Layout>>,
    shared_order: Rc<Cell<[usize; 4]>>,
    composer: Rc<RefCell<Option<Compose>>>,
    session_memory: bool,
    parked_seed: Option<u64>,
}
impl Embedded {
    pub(crate) fn is_presented(&self)->bool {self.visible.get()}
}
pub(super) fn owner_session(s: &Browser) -> u64 {
    embedded(s).and_then(|b| b.owner.borrow().as_ref().map(|(_, session)| *session))
        .unwrap_or(s.tabs[s.active].session.id)
}
/// A diagnostic source may keep focus elsewhere, but must remain visible in
/// the same outer Browser/tab that opened the operation-record popup.
/// Retained hidden peers and peers rehosted into another window fail closed.
pub(crate) fn diagnostic_source_visible(s:&Browser,owner:EntityId,session:u64)->bool {
    let Some(binding)=embedded(s)else{return false;};
    if !binding.visible.get(){return false;}
    let current=binding.owner.borrow();
    current.as_ref().is_some_and(|(current,current_session)|
        current.entity_id()==owner&&*current_session==session&&current.upgrade().is_some())
}
pub(super) fn embedded(s: &Browser) -> Option<Embedded> {
    s.workspace.as_ref().and_then(|b| b.embedded.clone())
}
/// Validate a source pane group and an empty destination that has no pending restore.
pub(crate) fn can_move_layout_to_page(s: &Browser, from: usize, to: usize) -> bool {
    let (Some(source), Some(target)) = (s.tabs.get(from), s.tabs.get(to)) else {
        return false;
    };
    if from == to || from != s.active || target.panes.restore.is_some() {
        return false;
    }
    let source = &source.panes;
    let target = &target.panes;
    source.model.can_transfer_to(&target.model)
        || (source.model.geometry.layout == Layout::Single
            && source.folder_tabs_visible.get()
            && target.model.geometry.layout == Layout::Single
            && target.model.peers.is_empty()
            && target.folder_tabs.borrow().is_empty())
}

/// Move a complete pane group between top-level tabs while keeping the embedded
/// Browsers and their shared owner/layout cells alive. The caller activates the
/// destination after this handoff.
pub(crate) fn move_layout_to_page(
    s: &mut Browser,
    from: usize,
    to: usize,
    cx: &mut Context<Browser>,
) -> bool {
    if !can_move_layout_to_page(s, from, to) {
        return false;
    }
    super::pane_controls::cancel_resize(s, cx);
    close_pane_transients(s, cx);
    let target_session = s.tabs[to].session.id;
    let mut panes = std::mem::take(&mut s.tabs[from].panes);
    let layout = panes.model.geometry.layout;
    panes.model.geometry.active = 0;
    panes.restore = None;
    panes.saved = None;
    panes.restoring = false;
    panes.page_chrome = None;
    panes.columns = Default::default();
    panes.accessibility = Default::default();
    panes.resize_grab.set(None);
    panes.resize_start = None;
    panes.bounds.set(Default::default());
    *panes.owner.borrow_mut() = Some((cx.weak_entity(), target_session));
    panes.shared_layout.set(layout);
    s.tabs[to].panes = panes;
    true
}

pub(crate) fn layout(s: &Browser, _: &App) -> Layout {
    embedded(s).map_or(s.tabs[s.active].panes.model.geometry.layout, |binding| {
        binding.shared_layout.get()
    })
}
/// Shared controls can retain callbacks after their tab or pane is hidden.
pub(super) fn interaction_active(s:&Browser)->bool {
    embedded(s).map_or(s.tabs[s.active].panes.model.active_index()==0,
        |binding|binding.visible.get() && binding.is_active.get())
}
pub(crate) fn panel_mode(s: &Browser) -> bool {
    embedded(s).is_some() || s.tabs[s.active].panes.model.geometry.layout != Layout::Single
}
pub(crate) fn chrome_width(s: &Browser, w: &Window) -> f32 {
    let width = embedded(s).map_or_else(
        || {
            s.workspace
                .as_ref()
                .map_or(f32::from(w.viewport_size().width), |b| b.viewport_width)
        },
        |b| b.shell_width.get(),
    );
    s.tabs[s.active].panes.shell_width.set(width);
    width
}
pub(super) fn sidebar_cell(s: &Browser) -> Rc<Cell<Option<f32>>> {
    embedded(s).map_or_else(
        || s.tabs[s.active].panes.sidebar_width.clone(),
        |b| b.sidebar_width,
    )
}
pub(super) fn content_bounds(s: &Browser) -> Rc<Cell<Bounds<Pixels>>> {
    embedded(s).map_or_else(|| s.tabs[s.active].panes.bounds.clone(), |b| b.content_bounds)
}
pub(crate) fn sidebar_motion(s:&Browser)->Rc<RefCell<crate::sidebar::motion::Motion>> {
    embedded(s).map_or_else(||s.tabs[s.active].panes.sidebar_motion.clone(),|b|b.sidebar_motion)
}
/// Keep the analysis visible when a directory pane can show the selected item.
/// Only use a currently visible, ready, local directory. The normal navigation
/// path still checks the captured file identity and discards stale replies.
pub(crate) fn reveal_from_space(s:&mut Browser,file:LocatedFile,cx:&mut Context<Browser>){
    let session=s.tabs[s.active].session.id;
    if embedded(s).is_some(){
        route_outer_page(s,cx,move|owner,cx|reveal_on_host(owner,session,file,cx));
    }else{reveal_on_host(s,session,file,cx)}
}
fn reveal_on_host(s:&mut Browser,source:u64,file:LocatedFile,cx:&mut Context<Browser>){
    let active=&s.tabs[s.active];
    let peers=active.panes.model.visible().cloned().collect::<Vec<_>>();
    let ready=|tab:&Tab|tab.kind==TabKind::Directory&&!tab.sleeping&&!tab.relocating&&!tab.unavailable
        &&tab.root_file.is_some()&&tab.navigation_frame.is_none()&&tab.pending_tab_admission.is_none();
    let origin=|tab:&Tab|tab.kind==TabKind::Space&&tab.session.id==source;
    if !origin(active)&&!peers.iter().any(|peer|{let p=peer.read(cx);origin(&p.tabs[p.active])}){return}
    if ready(active){
        set_active(s,0,cx);s.restore_list_focus=true;
    }else if let Some((index,peer))=peers.iter().enumerate().find(|(_,peer)|{
        let b=peer.read(cx);ready(&b.tabs[b.active])
    }){
        set_active(s,index+1,cx);
        peer.update(cx,|p,cx|{p.restore_list_focus=true;p.locate_captured_file(file,cx)});
        return
    }else if !origin(active){
        // All other visible panes are tools. Keep those tabs intact.
        if let Some(peer)=peers.iter().find(|peer|{let b=peer.read(cx);origin(&b.tabs[b.active])}){
            peer.update(cx,|p,cx|p.locate_captured_file(file,cx));
        }
        return
    }
    s.locate_captured_file(file,cx);
}

/// Window-level tool pages belong to the outer Browser, not to a directory pane.
/// Defer the owner update so the originating pane can finish dispatching its event.
pub(crate) fn route_outer_page(
    s: &Browser,
    cx: &mut Context<Browser>,
    open: impl FnOnce(&mut Browser, &mut Context<Browser>) + 'static,
) -> bool {
    let Some(binding) = embedded(s) else { return false; };
    if let Some((owner, session)) = binding.owner.borrow().clone() {
        cx.defer(move |cx| {
            let _ = owner.update(cx, |owner, cx| {
                if owner.session_closing.is_none()
                    && owner.tabs.get(owner.active).is_some_and(|tab| tab.session.id == session)
                {
                    open(owner, cx);
                }
            });
        });
    }
    // A detached or closed owner must never open an orphan tool tab in its pane.
    true
}
pub(crate) fn cycle_layout(s:&mut Browser,cx:&mut Context<Browser>) {
    if let Some(binding)=embedded(s) {
        if let Some((owner,session))=binding.owner.borrow().clone() {
            cx.defer(move|cx|{let _=owner.update(cx,|s,cx| {
                if let Some(index)=s.tabs.iter().position(|t|t.session.id==session) {
                    let next=s.tabs[index].panes.model.geometry.layout.next_primary();set_layout(s,index,next,cx);
                }
            });});
        }
    } else {let next=s.tabs[s.active].panes.model.geometry.layout.next_primary();set_layout(s,s.active,next,cx);}
}
/// Only exact list/row focus changes the target. Shared inputs retain the last active pane.
pub(crate) fn restore_focus(s:&Browser,w:&mut Window,cx:&App) {
    let pane=&s.tabs[s.active].panes;
    let active=pane.model.active_index();
    let target=active.checked_sub(1).and_then(|index|pane.model.visible().nth(index))
        .map(|peer|peer.read(cx)).unwrap_or(s);
    let focus=target.tabs[target.active].space_page.as_ref().map(|page|page.read(cx).focus.clone())
        .unwrap_or_else(||target.focus.clone());
    w.focus(&focus);
}
pub(crate) fn activate_focused(s: &mut Browser, w: &Window, cx: &mut Context<Browser>) {
    if embedded(s).is_some() || !panel_mode(s) {
        return;
    }
    let list_focused = |b: &Browser| {
        b.focus.is_focused(w)
            || b.accessibility_focus
                .borrow()
                .iter()
                .any(|(id, f)| *id >= semantic::ROW_NODE_BASE && f.is_focused(w))
    };
    let focused = if list_focused(s) {
        Some(0)
    } else {
        s.tabs[s.active]
            .panes
            .model
            .visible()
            .position(|peer| list_focused(peer.read(cx)))
            .map(|i| i + 1)
    };
    if let Some(index) = focused {
        set_active(s, index, cx);
    }
}
/// A departing pane must not keep a window-anchored menu or a return-focus
/// callback alive. Close directly; emitting Dismiss could restore the old pane
/// after the new pane has already received its pointer/F6 focus.
fn close_pane_transients(s: &mut Browser, cx: &mut Context<Browser>) {
    s.cancel_deferred_clicked_open(cx);
    s.close_chrome_menu();
    s.close_file_context(cx);
    s.close_view_menu(cx);
    s.discard_main_filter_draft();
    s.menu = false;
    // close_file_context normally queues its own list focus. During handoff the
    // destination pane owns focus; an inactive Browser must not restore it.
    s.restore_list_focus = false;
}
/// Sidebar actions and the remote drawer can be outside the local menu's
/// dismissal layer. Reuse pane handoff instead of dismissing just one submenu.
pub(crate) fn release_pane_popups(s: &mut Browser, cx: &mut Context<Browser>) {
    if s.file_context_requested() || s.current_chrome_menu().is_some()
        || s.approved_chrome.pending_main.is_some() || s.view_menu.open || s.menu
    {
        close_pane_transients(s, cx);
    }
    s.restore_list_focus = false;
}

pub(crate) fn take_remote_focus(s: &mut Browser, cx: &mut Context<Browser>) {
    release_pane_popups(s, cx);
    let panes = &s.tabs[s.active].panes.model;
    if let Some(i) = panes.active_index().checked_sub(1)
        && let Some(peer) = panes.visible().nth(i)
    {
        peer.update(cx, release_pane_popups);
    }
    s.set_remote_drawer_active(true, cx);
}

fn set_active(s: &mut Browser, index: usize, cx: &mut Context<Browser>) {
    let tab = &mut s.tabs[s.active];
    if index >= tab.panes.model.geometry.layout.count() || tab.panes.model.geometry.active == index { return; }
    let previous = tab.panes.model.active_index();
    tab.panes.model.geometry.active = index;
    if previous == 0 { close_pane_transients(s, cx); }
    // Embedded peers close on prepare's active/visible transition below.
    super::pane_controls::cancel_resize(s,cx);
    prepare(s, cx);
    s.persist_workspace(cx);
    s.accessibility_epoch += 1;
    let path = if index == 0 { s.tabs[s.active].session.directory.clone() }
        else { let peer = s.tabs[s.active].panes.model.visible().nth(index - 1).unwrap().read(cx);
            peer.tabs[peer.active].session.directory.clone() };
    record(serde_json::json!({"event":"tab_pane_active","active":index,"path":path}));
    cx.notify();
}
pub(super) fn swap_pane_slots(
    s: &mut Browser,
    session: u64,
    from: usize,
    to: usize,
    cx: &mut Context<Browser>,
) -> bool {
    let tab = &mut s.tabs[s.active];
    if tab.session.id != session {
        return false;
    }
    let mut geometry = tab.panes.committed_geometry();
    if !geometry.swap_slots(from, to) {
        return false;
    }
    tab.panes.model.geometry = geometry;
    tab.panes.resize_grab.set(None);
    tab.panes.resize_start = None;
    close_pane_transients(s, cx);
    super::pane_controls::cancel_resize(s, cx);
    prepare(s, cx);
    s.restore_list_focus = true;
    s.persist_workspace(cx);
    s.accessibility_epoch += 1;
    record(serde_json::json!({"event":"tab_pane_reordered","session":session,"from":from,"to":to}));
    cx.notify();
    true
}
fn request_pane_close(s: &mut Browser, pane_session: u64, keyboard: bool, cx: &mut Context<Browser>) {
    if s.tabs[s.active].session.id != pane_session {
        return;
    }
    if let Some(binding) = embedded(s) {
        let Some((owner, owner_session)) = binding.owner.borrow().clone() else { return };
        if !binding.is_presented() {
            return;
        }
        let target = cx.entity_id();
        // An embedded action must leave the peer's update before removing it.
        cx.defer(move |cx| {
            let _ = owner.update(cx, |s, cx| close_pane(s, owner_session, Some((target, pane_session)), keyboard, cx));
        });
    } else {
        close_pane(s, pane_session, None, keyboard, cx);
    }
}

fn close_pane(
    s: &mut Browser,
    owner_session: u64,
    peer_target: Option<(EntityId, u64)>,
    keyboard: bool,
    cx: &mut Context<Browser>,
) {
    let index = s.active;
    let tab = &s.tabs[index];
    if tab.session.id != owner_session || s.session_closing.is_some()
        || s.approved_chrome.batch_closing_tabs
    {
        return;
    }
    let model = &tab.panes.model;
    let slot = if let Some((target, session)) = peer_target {
        let Some(index) = model.visible().position(|peer| {
            if peer.entity_id() != target {
                return false;
            }
            let peer = peer.read(cx);
            peer.tabs[peer.active].session.id == session
        }) else { return };
        index + 1
    } else {
        0
    };
    let Some(plan) = tab.panes.committed_geometry().close_plan(slot) else { return };
    if slot == 0 && s.top_tab_is_pinned(owner_session, cx) {
        s.operation_error(fm_settings::localization::tr("请先取消固定此标签页").into(), cx);
        return;
    }
    let advanced = s.preferences.read(cx).prefs.workspace.advanced_tabs;
    if let Some(promoted) = plan.promoted {
        let Some(peer) = model.peers.get(promoted - 1).cloned() else { return };
        folder_tabs::sync(s, index, cx);
        let target = peer.entity_id();
        let owner = cx.weak_entity();
        // The directory and search actors must be rebound with the outer host's
        // context. Enter the surviving peer first, then the owner, as in a merge.
        cx.defer(move |cx| {
            let following = peer.update(cx, |peer, cx| {
                let close = owner.update(cx, |s, cx| promote_after_close(s, peer, target, owner_session, cx)).ok()??;
                if close.retained {
                    seed_parked_primary(peer, close.folder, cx);
                }
                Some((close.tag_scope, close.lease_start))
            });
            let Some((tag_scope, lease_start)) = following else { return };
            // prepare() updates every retained child. Leave the peer's update
            // before rebinding the reused host to its new owner and position.
            let _ = owner.update(cx, |s, cx| {
                s.commit_tab_close(owner_session, cx);
                s.resume_tab(s.active, cx);
                s.update_path(cx);
                s.after_page_activation(cx);
                if let Some(scope) = tag_scope {
                    s.open_tag_pane(scope, cx);
                }
                finish_pane_close(s, owner_session, 0, true, cx);
                let revision = s.preferences.read(cx).revision;
                for (_, published) in &mut s.session_leases[lease_start..] {
                    *published = Some(revision);
                }
            });
        });
        return;
    }
    let peer = model.peers[slot - 1].clone();
    let restore_focus = model.active_index() == slot || keyboard;
    if !super::transfer::locally_idle(peer.read(cx)) {
        pane_close_busy(s, cx);
        return;
    }
    folder_tabs::sync(s, index, cx);
    peer.update(cx, |peer, cx| {
        if let Some(binding) = embedded(peer) {
            binding.visible.set(false);
            binding.is_active.set(false);
        }
        close_pane_transients(peer, cx);
        peer.release_hidden_view_thumbnails(cx);
        for tab in &mut peer.tabs {
            super::shared_inspector::suspend(tab, cx);
        }
    });
    super::pane_controls::cancel_resize(s, cx);
    if advanced {
        s.tabs[index].panes.park_peer(slot, false, plan.geometry);
    } else {
        s.tabs[index].panes.remove_peer(slot, plan.geometry);
    }
    finish_pane_close(s, owner_session, slot, restore_focus, cx);
}

fn pane_close_busy(s: &mut Browser, cx: &mut Context<Browser>) {
    s.operation_error(fm_settings::localization::tr("请完成分栏中的编辑或等待操作结束后关闭").into(), cx);
}

struct PrimaryClose {
    retained: bool,
    folder: Option<fm_settings::SavedTab>,
    tag_scope: Option<fm_application::tag_metadata::Scope>,
    lease_start: usize,
}

fn promote_after_close(
    s: &mut Browser,
    peer: &mut Browser,
    peer_id: EntityId,
    owner_session: u64,
    cx: &mut Context<Browser>,
) -> Option<PrimaryClose> {
    let index = s.active;
    let tab = &s.tabs[index];
    if tab.session.id != owner_session || s.session_closing.is_some()
        || s.approved_chrome.batch_closing_tabs || s.top_tab_is_pinned(owner_session, cx)
    {
        return None;
    }
    let plan = tab.panes.committed_geometry().close_plan(0)?;
    let promoted = plan.promoted?;
    let model = &tab.panes.model;
    if model.peers.get(promoted - 1).is_none_or(|pane| pane.entity_id() != peer_id) {
        return None;
    }
    if !super::transfer::locally_idle(s) || !super::transfer::locally_idle(peer)
        || tab.pending_tab_admission.is_some()
    {
        pane_close_busy(s, cx);
        return None;
    }
    let retained = s.preferences.read(cx).prefs.workspace.advanced_tabs;
    let folder = retained.then(|| {
        folder_tabs::returning(s, index, 0, cx).or_else(|| s.saved_folder_tab(index))
    }).flatten();
    let surviving_peers = model.peers.iter().enumerate()
        .filter(|(i, _)| *i + 1 != promoted).map(|(_, pane)| pane);
    let mut saved = saved_layout(&plan.geometry, surviving_peers, cx);
    if retained && let Some(saved) = saved.as_mut() {
        let mut folder_tabs = tab.panes.folder_tabs.borrow().clone();
        super::pane_state::park_slot_order(
            &mut folder_tabs.physical_slots, promoted, model.geometry.layout.count(), true,
        );
        if !folder_tabs.is_empty() {
            saved.folder_tabs = Some(folder_tabs);
        }
    }
    let tag_scope = peer.tag_result_scope();
    let lease_start = s.session_leases.len();
    let merge = super::transfer::PaneMerge {
        index, keep_primary: false, promote_incoming: true, surviving_group: saved,
    };
    if let Err(error) = super::transfer::merge_tabs(peer, s, Some(merge), cx) {
        s.operation_error(error, cx);
        return None;
    }
    super::pane_controls::cancel_resize(s, cx);
    let mut panes = std::mem::take(&mut s.tabs[index].panes);
    if retained {
        panes.park_peer(promoted, true, plan.geometry);
    } else {
        panes.folder_tabs.borrow_mut().physical_slots.swap(0, promoted);
        panes.remove_peer(promoted, plan.geometry);
    }
    panes.restore = None;
    panes.saved = None;
    panes.columns = Default::default();
    s.tabs[s.active].panes = panes;
    s.tabs[index].retire_initial_navigation();
    Some(PrimaryClose { retained, folder, tag_scope, lease_start })
}

fn seed_parked_primary(peer: &mut Browser, folder: Option<fm_settings::SavedTab>, cx: &mut Context<Browser>) {
    let (kind, path) = folder.as_ref().map_or((TabKind::Home, PathBuf::new()), |folder| {
        (TabKind::Directory, folder.directory.path.clone())
    });
    peer.active = peer.insert_tab_saved_record(path, kind, folder.as_ref(), true, cx);
    let active = &mut peer.tabs[peer.active];
    if let Some(folder) = folder {
        active.sleeping = folder.directory.id.is_some();
    }
    if let Some(binding) = peer.workspace.as_mut().and_then(|b| b.embedded.as_mut()) {
        binding.visible.set(false);
        binding.is_active.set(false);
        binding.parked_seed = Some(active.session.id);
    }
    peer.close_tag_page(cx);
    close_pane_transients(peer, cx);
    peer.release_hidden_view_thumbnails(cx);
    peer.update_path(cx);
}

fn finish_pane_close(s: &mut Browser, session: u64, slot: usize, restore_focus: bool, cx: &mut Context<Browser>) {
    s.restore_list_focus |= restore_focus;
    prepare(s, cx);
    s.persist_workspace(cx);
    s.accessibility_epoch += 1;
    let model = &s.tabs[s.active].panes.model;
    record(serde_json::json!({"event":"tab_pane_closed","session":session,
        "slot":slot,"layout":format!("{:?}",model.geometry.layout),"active":model.active_index()}));
    cx.notify();
}

pub(crate) fn cycle_pane_key(s: &mut Browser, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Browser>) -> bool {
    if embedded(s).is_some() || e.keystroke.key != "f6" { return false; }
    let modifiers = e.keystroke.modifiers;
    record(serde_json::json!({"event":"tab_pane_keyboard","shift":modifiers.shift,
        "control":modifiers.control,"alt":modifiers.alt,"platform":modifiers.platform,
        "held":e.is_held,"active":s.tabs[s.active].panes.model.active_index()}));
    if e.is_held || modifiers.control || modifiers.alt || modifiers.platform { return false; }
    let tab = &s.tabs[s.active];
    let count = tab.panes.model.geometry.layout.count();
    if count < 2 { return false; }
    let order = &tab.panes.model.geometry.order[..count];
    let active = order.iter().position(|&slot| slot == tab.panes.model.active_index()).unwrap_or(0);
    let next = order[if modifiers.shift { (active + count - 1) % count } else { (active + 1) % count }];
    set_active(s, next, cx);
    restore_focus(s, w, cx);
    cx.stop_propagation();
    true
}
pub(crate) fn request_layout(s: &mut Browser, layout: Layout, cx: &mut Context<Browser>) {
    if let Some(binding) = embedded(s) {
        if let Some((owner, session)) = binding.owner.borrow().clone() {
            cx.defer(move |cx| {
                let _ = owner.update(cx, |s, cx| {
                    if let Some(index) = s.tabs.iter().position(|t| t.session.id == session) {
                        set_layout(s, index, layout, cx);
                    }
                });
            });
        }
        return;
    }
    set_layout(s, s.active, layout, cx);
}
fn set_layout(s: &mut Browser, index: usize, layout: Layout, cx: &mut Context<Browser>) {
    apply_layout(s, index, layout, None, None, cx);
}

#[derive(Clone)]
enum PaneContent {
    Folder(LocatedFile),
    Space(Entity<crate::space_map::Analyzer>),
    Home,
    RecycleBin,
    Search(Box<fm_settings::SavedTab>),
    GlobalSearch(PathBuf),
    Tag(fm_application::tag_metadata::Scope),
}

impl PaneContent {
    fn opens_tool_tab(&self) -> bool {
        matches!(self, Self::Home | Self::RecycleBin | Self::Search(_) | Self::GlobalSearch(_) | Self::Space(_))
    }
}

fn open_content(peer: &mut Browser, content: &PaneContent, cx: &mut Context<Browser>) -> bool {
    match content {
        PaneContent::Folder(file) => {
            if let Some(index) = peer.tabs.iter().position(|tab| tab.kind == TabKind::Directory) {
                let session = peer.tabs[index].session.id;
                if !peer.activate_page_host(session, cx) { return false; }
                peer.close_tag_page(cx);
                peer.navigate_expected_at(index, file.path.clone(), Some(file.id), cx);
                true
            } else {
                match peer.add_policy_directory(file.clone(), cx) {
                    Ok(index) => peer.activate_page_host(peer.tabs[index].session.id, cx),
                    Err(error) => { peer.operation_error(error, cx); false }
                }
            }
        }
        PaneContent::Home => {
            peer.open_home_page(cx);
            peer.tabs[peer.active].kind == TabKind::Home
        }
        PaneContent::RecycleBin => peer.open_recycle_page_local(cx),
        PaneContent::Space(page) => peer.attach_space_page(page.clone(),cx).is_ok(),
        PaneContent::Search(saved) => peer.open_search_pane(saved, cx),
        PaneContent::GlobalSearch(directory) => peer.open_global_search_pane(directory, cx),
        PaneContent::Tag(scope) => {
            if peer.tabs[peer.active].kind != TabKind::Directory {
                let index = match peer.tabs.iter().position(|tab| tab.kind == TabKind::Directory) {
                    Some(index) => index,
                    None => match peer.add_tab(peer.root.clone(), cx) {
                        Ok(index) => index,
                        Err(error) => { peer.operation_error(error, cx); return false; }
                    },
                };
                if !peer.activate_page_host(peer.tabs[index].session.id, cx) { return false; }
            }
            peer.open_tag_pane(*scope, cx)
        }
    }
}

fn open_initial_content(peer: &mut Browser, content: &PaneContent, cx: &mut Context<Browser>) -> bool {
    let placeholder = (content.opens_tool_tab() && peer.tabs.len() == 1).then(|| peer.tabs[0].session.id);
    if !open_content(peer, content, cx) { return false; }
    // The initial record is only a seed for the existing page factory. It
    // should not show up in the pane's tab picker or its recently closed list.
    if let Some(session) = placeholder
        && peer.active == 1 && peer.tabs.len() == 2 && peer.tabs[0].session.id == session
    {
        let unused = peer.tabs.remove(0);
        if unused.kind == TabKind::Directory {
            unused.task.cancel();
            let _ = peer.directories.client.send(fm_application::DirectoryCommand::Close(session));
        }
        peer.active = 0;
        peer.accessibility_epoch += 1;
    }
    true
}

fn make_peer(s: &Browser, index: usize, path: PathBuf, bound: Option<LocatedFile>,
    home: bool, cx: &mut Context<Browser>) -> Result<Entity<Browser>, String>
{
    let capacity = super::policy::PanelLease::acquire().map_err(String::from)?;
    let directories = DirectoryRuntime::new()?;
    let binding = super::host::Binding::embedded(
        super::model::PanelId(next()),
        Embedded {
            pane_index: 0,
            folder_tabs: s.tabs[index].panes.folder_tabs.clone(),
            folder_strip: Default::default(),
            owner: s.tabs[index].panes.owner.clone(),
            comparison: s.tabs[index].panes.comparison.clone(),
            visible: Default::default(),
            is_active: Default::default(),
            inspector: s.tabs[index].panes.inspector.clone(),
            sidebar_width: s.tabs[index].panes.sidebar_width.clone(),
            sidebar_motion: s.tabs[index].panes.sidebar_motion.clone(),
            shell_width: s.tabs[index].panes.shell_width.clone(),
            content_bounds: s.tabs[index].panes.bounds.clone(),
            shared_layout: s.tabs[index].panes.shared_layout.clone(),
            shared_order: s.tabs[index].panes.shared_order.clone(),
            composer: Default::default(),
            session_memory: s.workspace.is_none() && s.tabs[index].kind == TabKind::Directory,
            parked_seed: None,
        },
        capacity,
    );
    Ok(cx.new(|cx| {
        let mut peer = Browser::new(
            path.clone(),
            s.root.clone(),
            s.target.clone(),
            s.theme.clone(),
            s.operations.clone(),
            s.display,
            true,
            Some(binding),
            Some(directories),
            bound.clone(),
            cx,
        );
        if home {
            peer.open_home_page(cx);
        }
        peer.quick_preview = s.quick_preview.clone();
        peer.selected_file = s.selected_file.clone();
        peer.session_window = s.session_window;
        peer.native_handle = s.native_handle;
        peer
    }))
}

pub(super) struct PreparedSplit {
    pub(super) peer: Entity<Browser>,
    pub(super) seed: Option<u64>,
    index: usize,
    plan: DropPlan,
}

pub(super) fn prepare_split_transfer(s: &mut Browser, target: &SplitDestination, cx: &mut Context<Browser>)
    -> Result<PreparedSplit, String>
{
    let plan = target.validate(s).ok_or("Destination split changed; source retained")?;
    let index = s.active;
    let panes = &mut s.tabs[index].panes;
    let layout = plan.geometry.layout;
    if let Some(peer) = panes.model.peers.get(layout.count() - 2).cloned() {
        return Ok(PreparedSplit { peer, seed: None, index, plan });
    }
    panes.model.peers.try_reserve(1).map_err(|_| "Destination cannot allocate a pane; source retained")?;
    let peer = make_peer(s, index, PathBuf::new(), None, false, cx)?;
    let seed = Some(peer.read(cx).tabs[0].session.id);
    Ok(PreparedSplit { peer, seed, index, plan })
}

pub(super) fn commit_split_transfer(s: &mut Browser, split: PreparedSplit, cx: &mut Context<Browser>) {
    let PreparedSplit { peer, seed, index, plan } = split;
    let session = s.tabs[index].session.id;
    *s.tabs[index].panes.owner.borrow_mut() = Some((cx.weak_entity(), session));
    let prepared = seed.map(|_| peer).into_iter().collect();
    commit_layout(s, index, plan.geometry.layout, prepared, Some(plan), cx);
}

/// Keep the current directory intact. Reuse the last secondary pane if already split.
pub(crate) fn open_folder_beside(s: &mut Browser, file: LocatedFile, cx: &mut Context<Browser>) -> bool {
    let index = s.active;
    let layout = match s.tabs[index].panes.model.geometry.layout {
        Layout::Single => Layout::LeftRight,
        existing => existing,
    };
    apply_layout(s, index, layout, Some(PaneContent::Folder(file)), None, cx)
}

fn apply_layout(s: &mut Browser, index: usize, layout: Layout,
    content: Option<PaneContent>, drop: Option<DropPlan>, cx: &mut Context<Browser>) -> bool {
    if !s.is_primary || s.session_closing.is_some() || s.tabs[index].kind == TabKind::Settings {
        return false;
    }
    let session = s.tabs[index].session.id;
    let missing = s.tabs[index].panes.model.missing(layout);
    folder_tabs::seed_pins(s, index, layout.count(), cx);
    *s.tabs[index].panes.owner.borrow_mut() = Some((cx.weak_entity(), session));
    let incoming = content.as_ref();
    let folder = incoming.and_then(|content| match content { PaneContent::Folder(file) => Some(file), _ => None });
    let tool = incoming.is_some_and(PaneContent::opens_tool_tab);
    let analyzed=incoming.is_none().then(||s.tabs[index].space_page.as_ref()?.read(cx).directory()).flatten();
    let path = if tool { PathBuf::new() }
    else if let Some(file) = folder.or(analyzed.as_ref()) { file.path.clone() }
    else if s.tabs[index].kind == TabKind::Directory {
        s.tabs[index].session.directory.clone()
    } else {
        s.root.clone()
    };
    let bound = if tool { None }
    else if let Some(file) = folder.or(analyzed.as_ref()) { Some(file.clone()) }
    else if s.tabs[index].kind == TabKind::Directory {
        s.tabs[index].root_file.clone()
    } else {
        None
    };
    let home = incoming.is_none() && s.tabs[index].kind == TabKind::Home;
    let mut prepared = Vec::new();
    for _ in 0..missing {
        let physical = s.tabs[index].panes.model.peers.len() + prepared.len() + 1;
        let returning = incoming.is_none().then(|| folder_tabs::returning(s, index, physical, cx)).flatten();
        let (initial_path, initial_bound, initial_home) = if returning.is_some() {
            (PathBuf::new(), None, false)
        } else {
            (path.clone(), bound.clone(), home)
        };
        let peer = match make_peer(s, index, initial_path, initial_bound, initial_home, cx) {
            Ok(peer) => peer,
            Err(error) => { s.operation_error(error, cx); return false; }
        };
        if let Some(saved) = returning {
            peer.update(cx, |peer, cx| restore_initial_folder(peer, &saved, cx));
        }
        if let Some(content) = incoming.filter(|_| folder.is_none())
            && !peer.update(cx, |peer, cx| open_initial_content(peer, content, cx)) { return false; }
        if folder.is_some() {
            folder_tabs::remember_opened(s, index, physical, peer.read(cx), cx);
        }
        prepared.push(peer);
    }
    if let Some(content) = incoming.filter(|_| missing == 0) {
        let peer = s.tabs[index].panes.model.peers[layout.count() - 2].clone();
        if !peer.update(cx, |peer, cx| open_content(peer, content, cx)) { return false; }
        if folder.is_some() {
            folder_tabs::remember_opened(s, index, layout.count() - 1, peer.read(cx), cx);
        }
    }
    commit_layout(s, index, layout, prepared, drop, cx);
    true
}

fn restore_initial_folder(peer: &mut Browser, saved: &fm_settings::SavedTab, cx: &mut Context<Browser>) {
    // An empty-path Browser is constructed with a Home placeholder. Restore
    // a Directory tab with its navigation history before issuing the first read.
    debug_assert!(peer.tabs.len() == 1 && peer.tabs[0].kind == TabKind::Home);
    peer.tabs.clear();
    let index = peer.insert_tab_saved_record(saved.directory.path.clone(), TabKind::Directory, Some(saved), true, cx);
    peer.active = index;
    peer.start_inserted_tab_io(index, Some(saved), cx);
    if saved.directory.id.is_some() {
        peer.resume_tab(index, cx);
    }
    peer.update_path(cx);
}

fn commit_layout(s: &mut Browser, index: usize, layout: Layout, prepared: Vec<Entity<Browser>>,
    drop: Option<DropPlan>, cx: &mut Context<Browser>)
{
    let session = s.tabs[index].session.id;
    if s.tabs[index].panes.model.geometry.layout!=layout {super::pane_controls::cancel_resize(s,cx);}
    let advanced = s.preferences.read(cx).prefs.workspace.advanced_tabs;
    let panes=&mut s.tabs[index].panes;
    let current=panes.model.geometry.layout;
    if current!=layout && !panes.restoring {
        panes.layout_ratios.insert(current,panes.model.geometry.ratios);
        if let Some(ratios)=panes.layout_ratios.get(&layout).copied() {panes.model.geometry.ratios=ratios;}
        else if matches!(layout, Layout::ThreeColumns | Layout::ThreeRows) {panes.model.geometry.ratios=[1./3.,2./3.];}
        else if layout == Layout::FourGrid {panes.model.geometry.ratios=[0.5; 2];}
    }
    let committed = panes.model.commit(layout, prepared);
    debug_assert!(committed.is_ok(), "pane count changed after preparation");
    if advanced && drop.is_none() && !panes.restoring && layout.count() > current.count() {
        panes.model.order_by_folder_slot(&panes.folder_tabs.borrow().physical_slots);
    }
    if let Some(plan) = drop {
        panes.model.geometry = plan.geometry;
        let visible_peers: Vec<_> = panes.model.visible().cloned().collect();
        for peer in visible_peers {
            peer.update(cx, close_pane_transients);
        }
        close_pane_transients(s, cx);
        s.restore_list_focus = true;
    }
    prepare(s, cx);
    if !s.tabs[index].panes.restoring {s.persist_workspace(cx);}
    s.accessibility_epoch += 1;
    record(
        serde_json::json!({"event":"tab_pane_layout","session":session,"layout":format!("{layout:?}"),
        "visible":layout.count(),"retained":s.tabs[index].panes.model.peers.len()+1,"hwnd":s.native_handle}),
    );
    cx.notify();
}
pub(crate) fn prepare(s: &mut Browser, cx: &mut Context<Browser>) {
    super::pane_controls::tick(s,cx);
    // Restore peers through the ordinary verified directory actors and capacity
    // admission. The snapshot only stores navigation points, never nested hosts.
    if embedded(s).is_none() && s.tabs[s.active].pending_tab_admission.is_none() {
        if let Some(saved)=s.tabs[s.active].panes.restore.take() {
            let index=s.active;
            *s.tabs[index].panes.folder_tabs.borrow_mut() = saved.folder_tabs.clone().unwrap_or_default();
            let layout=match saved.layout {
                fm_settings::SavedPaneLayout::Single=>Layout::Single,
                fm_settings::SavedPaneLayout::LeftRight=>Layout::LeftRight,
                fm_settings::SavedPaneLayout::TopBottom=>Layout::TopBottom,
                fm_settings::SavedPaneLayout::LeftOneRightTwo=>Layout::LeftOneRightTwo,
                fm_settings::SavedPaneLayout::TopOneBottomTwo=>Layout::TopOneBottomTwo,
                fm_settings::SavedPaneLayout::ThreeColumns=>Layout::ThreeColumns,
                fm_settings::SavedPaneLayout::LeftTwoRightOne=>Layout::LeftTwoRightOne,
                fm_settings::SavedPaneLayout::TopTwoBottomOne=>Layout::TopTwoBottomOne,
                fm_settings::SavedPaneLayout::ThreeRows=>Layout::ThreeRows,
                fm_settings::SavedPaneLayout::FourGrid=>Layout::FourGrid,
            };
            s.tabs[index].panes.restoring=true;
            s.tabs[index].panes.model.geometry.ratios=saved.ratios;
            set_layout(s,index,layout,cx);
            if s.tabs[index].panes.model.geometry.layout==layout {
                let peers=s.tabs[index].panes.model.peers.clone();
                let mut kinds = saved.peer_kinds.into_iter();
                for (index, (peer,point)) in peers.iter().zip(saved.peers).enumerate() {
                    let kind = kinds.next().unwrap_or_default();
                    let tag = saved.peer_tags.get(&index).copied();
                    let title = saved.peer_titles.get(&index).cloned();
                    peer.update(cx,|peer,cx| {
                        let saved=fm_settings::SavedTab::from_point(point);
                        // Installation alone does not change the actor's path or
                        // reopen an already-awake tab. Reuse the verified history
                        // navigation path so old tickets and cached rows are reset.
                        match kind {
                            fm_settings::SavedPeerKind::Directory => {
                                let restored = folder_tabs::restore_history(peer, &saved, cx);
                                folder_tabs::navigate(peer, peer.active, restored, cx);
                                if let Some(tag) = tag {
                                    use fm_application::tag_metadata::Scope;
                                    let scope = match tag {
                                        fm_settings::SavedTagScope::Tag(id) => Scope::Tag(id),
                                        fm_settings::SavedTagScope::Type { id, color } => Scope::Type { id, color },
                                    };
                                    peer.open_tag_pane(scope, cx);
                                }
                            }
                            fm_settings::SavedPeerKind::RecycleBin => { open_initial_content(peer, &PaneContent::RecycleBin, cx); }
                            fm_settings::SavedPeerKind::Home => { open_initial_content(peer, &PaneContent::Home, cx); }
                            fm_settings::SavedPeerKind::Search => { open_initial_content(peer, &PaneContent::Search(Box::new(saved)), cx); }
                        }
                        peer.tabs[peer.active].custom_title = title;
                    });
                }
                s.tabs[index].panes.model.geometry.order=saved.order;
                s.tabs[index].panes.model.geometry.active=saved.active;
                s.restore_list_focus=true;
                record(serde_json::json!({"event":"tab_pane_restored","layout":format!("{layout:?}"),"ratios":saved.ratios,"active":saved.active}));
            }
            s.tabs[index].panes.restoring=false;
        }
    }
    let owner = cx.weak_entity();
    let owner_persistent = s.workspace.is_none();
    for (index, tab) in s.tabs.iter_mut().enumerate() {
        if tab.panes.observer != Some(cx.entity_id())
            || tab.panes.subscriptions.len() != tab.panes.model.peers.len()
        {
            tab.panes.subscriptions = tab
                .panes
                .model
                .peers
                .iter()
                .map(|peer| cx.observe(peer, |_, _, cx| cx.notify()))
                .collect();
            tab.panes.observer = Some(cx.entity_id());
        }
        *tab.panes.owner.borrow_mut() = Some((owner.clone(), tab.session.id));
        tab.panes.shared_layout.set(tab.panes.model.geometry.layout);
        tab.panes.shared_order.set(tab.panes.model.geometry.order);
        for (peer_index, peer) in tab.panes.model.peers.iter().enumerate() {
            let visible = index == s.active
                && !tab.sleeping
                && peer_index + 1 < tab.panes.model.geometry.layout.count();
            let active=visible && peer_index+1==tab.panes.model.active_index();
            let persistent = owner_persistent && tab.kind == TabKind::Directory;
            peer.update(cx, |peer, cx| {
                let mut parked = None;
                let deactivated=if let Some(binding)=peer.workspace.as_mut().and_then(|b|b.embedded.as_mut()) {
                    binding.pane_index=peer_index+1;
                    binding.session_memory=persistent;
                    if visible {
                        parked = binding.parked_seed.take();
                    }
                    binding.is_active.replace(active) && !active
                }else{false};
                if deactivated || !visible {super::pane_controls::cancel_resize(peer,cx);}
                let rehosted = peer.native_handle != s.native_handle;
                let hidden = peer
                    .workspace
                    .as_ref()
                    .and_then(|binding| binding.embedded.as_ref())
                    .is_some_and(|binding| binding.visible.replace(visible) && !visible);
                if deactivated || hidden || rehosted {
                    close_pane_transients(peer, cx);
                }
                if rehosted {
                    for tab in &mut peer.tabs {
                        super::transfer::deactivate_preview(tab, cx);
                    }
                } else if hidden {
                    for tab in &mut peer.tabs {super::shared_inspector::suspend(tab,cx);}
                }
                if hidden || rehosted {
                    peer.release_hidden_view_thumbnails(cx);
                }
                if parked == Some(peer.tabs[peer.active].session.id) {
                    if peer.tabs[peer.active].kind == TabKind::Home {
                        peer.refresh_home(cx);
                    } else {
                        peer.resume_tab(peer.active, cx);
                    }
                }
                peer.sync_directory_presentation();
                peer.quick_preview = s.quick_preview.clone();
            peer.selected_file = s.selected_file.clone();
            peer.session_window = s.session_window;
                peer.native_handle = s.native_handle;
            });
        }
    }
    snapshot_panes(s, cx);
}
pub(crate) fn snapshot_panes(s: &mut Browser, cx: &App) {
    for i in 0..s.tabs.len() {
        let panes = &s.tabs[i].panes;
        if panes.restoring || panes.restore.is_some() {
            continue;
        }
        folder_tabs::sync(s, i, cx);
        let tab = &mut s.tabs[i];
        let model = &tab.panes.model;
        if let Some(mut saved) = saved_layout(&model.geometry, model.visible(), cx) {
            let tabs = tab.panes.folder_tabs.borrow();
            if !tabs.is_empty() {
                saved.folder_tabs = Some(tabs.clone());
            }
            tab.panes.saved = Some(saved);
        }
    }
}
fn saved_layout<'a>(
    geometry: &super::pane_geometry::State,
    peers: impl Iterator<Item = &'a Entity<Browser>>,
    cx: &App,
) -> Option<fm_settings::SavedPanes> {
        let layout=match geometry.layout {
            Layout::Single=>fm_settings::SavedPaneLayout::Single,
            Layout::LeftRight=>fm_settings::SavedPaneLayout::LeftRight,
            Layout::TopBottom=>fm_settings::SavedPaneLayout::TopBottom,
            Layout::LeftOneRightTwo=>fm_settings::SavedPaneLayout::LeftOneRightTwo,
            Layout::TopOneBottomTwo=>fm_settings::SavedPaneLayout::TopOneBottomTwo,
            Layout::ThreeColumns=>fm_settings::SavedPaneLayout::ThreeColumns,
            Layout::LeftTwoRightOne=>fm_settings::SavedPaneLayout::LeftTwoRightOne,
            Layout::TopTwoBottomOne=>fm_settings::SavedPaneLayout::TopTwoBottomOne,
            Layout::ThreeRows=>fm_settings::SavedPaneLayout::ThreeRows,
            Layout::FourGrid=>fm_settings::SavedPaneLayout::FourGrid,
        };
        let mut points = Vec::new();
        let mut peer_kinds = Vec::new();
        let mut peer_tags = std::collections::BTreeMap::new();
        let mut peer_titles = std::collections::BTreeMap::new();
        for (index, peer) in peers.take(layout.count()-1).enumerate() {
            use fm_settings::{SavedPeerKind, SavedTagScope};
            let peer = peer.read(cx);
            if let Some(title) = &peer.tabs[peer.active].custom_title {
                peer_titles.insert(index, title.clone());
            }
            let kind = match peer.tabs[peer.active].kind {
                TabKind::Search => SavedPeerKind::Search,
                TabKind::Recycle => SavedPeerKind::RecycleBin,
                TabKind::Home if peer.preferences.read(cx).prefs.workspace.advanced_tabs => SavedPeerKind::Home,
                _ => SavedPeerKind::Directory,
            };
            let saved = peer.saved_tab(peer.active).or_else(|| {
                peer.tabs.iter().position(|tab| tab.kind == TabKind::Directory).and_then(|i| peer.saved_tab(i))
            });
            let point = match saved {
                Some(saved) => saved.point(),
                // Virtual panes need a filesystem context for the ordinary peer restore shape.
                None if matches!(kind, SavedPeerKind::RecycleBin | SavedPeerKind::Home) => fm_settings::NavigationPoint {
                    directory: fm_contracts::SavedRoot { id: None, path: peer.root.clone() },
                    options: Default::default(), scope: fm_settings::SearchScope::Directory, depth: 1,
                    recursive: Some(false), sleeping: false, view: None,
                    unavailable: Some(fm_settings::localization::tr(match kind {
                        SavedPeerKind::RecycleBin => "回收站",
                        _ => "主页",
                    }).into()),
                },
                None => return None,
            };
            if kind == SavedPeerKind::Directory && let Some(scope) = peer.tag_result_scope() {
                use fm_application::tag_metadata::Scope;
                let tag = match scope {
                    Scope::Tag(id) => SavedTagScope::Tag(id),
                    Scope::Type { id, color } => SavedTagScope::Type { id, color },
                };
                peer_tags.insert(index, tag);
            }
            points.push(point);
            peer_kinds.push(kind);
        }
        if points.len()==layout.count()-1 {
            if peer_kinds.iter().all(|kind| *kind == fm_settings::SavedPeerKind::Directory) { peer_kinds.clear(); }
            Some(fm_settings::SavedPanes {layout,ratios:geometry.ratios,
                active:geometry.active.min(layout.count()-1),peers:points,order:geometry.order,peer_kinds,peer_tags,peer_titles,folder_tabs:None})
        } else {
            None
        }
}

/// Embedded directory panes use their owning tab's existing navigation namespace.
/// Separate Host windows keep their prior in-memory persistence boundary.
pub(crate) fn session_memory_enabled(s: &Browser) -> bool {
    s.workspace.as_ref().is_none_or(|b| b.embedded.as_ref().is_some_and(|e| e.session_memory))
}
pub(crate) fn persist_owner(s: &Browser, cx: &mut Context<Browser>) -> bool {
    let Some(binding) = embedded(s) else { return false };
    // The owner already polls and snapshots ordinary pane navigation. Defer
    // only a newly pinned view reference, which needs its publication receipt.
    if !binding.session_memory || (!s.session_leases.iter().any(|(_,commit)|commit.is_none())
        && !s.navigation_close_publication_pending()) { return true; }
    let parent = binding.owner.borrow().clone();
    let peer = cx.weak_entity();
    cx.defer(move |cx| {
        let Some((owner, session)) = parent else { return };
        let revision = owner.update(cx, |owner, cx| {
            if !owner.tabs.iter().any(|t| t.session.id == session && t.kind == TabKind::Directory) { return None; }
            owner.persist_workspace(cx);
            Some(owner.preferences.read(cx).revision)
        }).ok().flatten();
        if let Some(revision) = revision {
            let _ = peer.update(cx, |peer, cx| {
                let mut changed=false;
                for (_, commit) in &mut peer.session_leases { if commit.is_none() { *commit = Some(revision); changed=true; } }
                if changed {
                    record(serde_json::json!({"event":"pane_memory_reference_committed","session":peer.tabs[peer.active].session.id,"settings_revision":revision}));
                    cx.notify();
                }
            });
        }
    });
    true
}
pub(crate) fn memory_ready(s: &Browser, cx: &App) -> bool {
    s.tabs.iter().flat_map(|t|t.panes.model.peers.iter()).all(|peer| {
        let peer = peer.read(cx);
        !session_memory_enabled(peer) || peer.tabs.iter().enumerate()
            .all(|(i,t)| t.kind != TabKind::Directory || peer.tab_close_ready(i,cx))
    })
}

pub(crate) fn viewport_width(s: &Browser, w: &Window, cx: &App) -> f32 {
    let tab = &s.tabs[s.active];
    if tab.panes.model.geometry.layout == Layout::Single {
        let width = s
            .workspace
            .as_ref()
            .map_or(f32::from(w.viewport_size().width), |b| b.viewport_width);
        return super::pane_geometry::content_width(width, embedded(s).is_some());
    }
    let b = tab.panes.bounds.get();
    let width = if b.size.width > px(0.) {
        f32::from(b.size.width)
    } else {
        let width = chrome_width(s, w);
        (width - s.main_sidebar_width(width, chrome_ui::Density::for_width(width), cx)
            - super::shared_inspector::footprint(s,w,cx)).max(0.)
    };
    let height = if b.size.height > px(0.) {
        f32::from(b.size.height)
    } else {
        (f32::from(w.viewport_size().height) - chrome_ui::metrics(s.theme.read(cx)).title_height)
            .max(1.)
    };
    super::pane_geometry::content_width(
        tab.panes.model.geometry.geometry(width, height).panels[0].width, true)
}

/// Body inside the shared shell, after the sidebar, inspector and remote drawer.
pub(crate) fn page_body_width(s: &Browser, w: &Window, cx: &App) -> f32 {
    if !panel_mode(s) {
        let measured = f32::from(content_bounds(s).get().size.width);
        if measured > 0. { return measured; }
        let width = chrome_width(s, w);
        return (width - s.main_sidebar_width(width, chrome_ui::Density::for_width(width), cx)).max(1.);
    }
    viewport_width(s, w, cx)
}
#[derive(Clone)]
struct Resize {
    owner: WeakEntity<Browser>,
    session: u64,
    index: usize,
    layout: Layout,
    grab: Rc<Cell<Option<Grab>>>,
}
impl Render for Resize {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size(px(0.))
    }
}
fn position(element: Div, rect: Rect, width: f32, height: f32) -> Div {
    element
        .absolute()
        .left(relative(rect.x / width.max(1.)))
        .top(relative(rect.y / height.max(1.)))
        .w(relative(rect.width / width.max(1.)))
        .h(relative(rect.height / height.max(1.)))
}
fn resize_to(
    s: &mut Browser,
    drag: &Resize,
    position: Point<Pixels>,
    w: &mut Window,
    cx: &mut Context<Browser>,
) -> bool {
    if drag.owner.entity_id() != cx.entity_id() {
        return false;
    }
    if s.tabs[s.active].session.id != drag.session
        || s.tabs[s.active].panes.model.geometry.layout != drag.layout
    {
        drag.grab.set(None);
        cx.stop_active_drag(w);
        return false;
    }
    let Some(grab) = drag.grab.get() else {
        cx.stop_active_drag(w);
        return false;
    };
    let tab = &mut s.tabs[s.active];
    let bounds = tab.panes.bounds.get();
    let g = tab
        .panes
        .model
        .geometry
        .geometry(f32::from(bounds.size.width), f32::from(bounds.size.height));
    if let Some(divider) = g.dividers.get(drag.index) {
        let coordinate = if divider.axis == Axis::X {
            position.x - bounds.origin.x
        } else {
            position.y - bounds.origin.y
        };
        tab.panes
            .model
            .geometry
            .drag_grab(*divider, f32::from(coordinate), grab);
        cx.notify();
        return true;
    }
    false
}
fn release_resize(s: &mut Browser, session: u64, cx: &mut Context<Browser>) {
    let changed=s.tabs.iter_mut().find(|tab|tab.session.id==session)
        .is_some_and(|tab|{tab.panes.resize_start=None;tab.panes.resize_grab.take().is_some()});
    if changed {
        prepare(s,cx);
        s.persist_workspace(cx);
        cx.notify();
    }
}
type Compose = Box<dyn FnOnce(chrome_ui::ShellSlots, AnyElement) -> AnyElement>;
pub(crate) fn fit_content_geometry(s: &Browser, g: &mut views::Geometry, width: f32) {
    if panel_mode(s) && g.kind == views::LayoutKind::Icons {
        let fit = super::pane_content_geometry::icon_grid(width, g.item_width, g.name_size, g.gap);
        g.band_height += fit.gap - g.gap;
        g.item_width = fit.cell;
        g.gap = fit.gap;
        g.columns = fit.columns;
    }
}
pub(crate) fn pane_breadcrumb_width(
    s: &Browser,
    w: &Window,
    t: &ThemeSnapshot,
    total: usize,
) -> Option<f32> {
    if !panel_mode(s) {
        return None;
    }
    let width = chrome_width(s, w);
    let shown = if width < 780. { 1 } else { total.min(4) };
    Some(super::pane_content_geometry::breadcrumb_width(
        width,
        chrome_ui::navigation_content_left(0., t),
        t.gap,
        shown,
    ))
}
/// Eager composition retains a stable element scope for each Browser. Its callbacks
/// still come from that Browser's Context, and the owner observes every peer.
fn render_peer(s: &mut Browser, w: &mut Window, cx: &mut Context<Browser>) -> AnyElement {
    let content = s.render(w, cx).into_any_element();
    // This action wrapper moves outside the grid when its pane becomes active.
    // It must not add an ID ancestor: that would discard each row's GPUI
    // pending mouse-down state between the activation press and its release.
    // The Browser identity belongs to the fixed panel below instead.
    div()
        .size_full()
        .min_w_0()
        .min_h_0()
        .child(content)
        .into_any_element()
}
fn panel_content(mut slots: chrome_ui::ShellSlots) -> (chrome_ui::ShellSlots, AnyElement) {
    let content = div()
        .size_full()
        .min_w_0()
        .min_h_0()
        .flex()
        .flex_col()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .flex()
                .child(slots.content),
        )
        .into_any_element();
    slots.content = div().into_any_element();
    (slots, content)
}
pub(crate) fn remote_drawer_owner(s: &Browser) -> Option<WeakEntity<Browser>> {
    embedded(s).and_then(|b| b.owner.borrow().as_ref().map(|(owner, _)| owner.clone()))
}

pub(crate) fn remote_pane_header_insets(s: &Browser, cx: &App) -> (f32, f32) {
    let has_folder_tabs = folder_tabs::available(s, s.active, cx);
    if panel_mode(s) {
        if has_folder_tabs {
            (4., 3.)
        } else {
            (1., 0.)
        }
    } else if has_folder_tabs {
        (3., 3.)
    } else {
        (0., 4.)
    }
}

fn measured_single_content(s: &Browser, content: AnyElement, w: &Window, cx: &mut Context<Browser>) -> AnyElement {
    let measured = content_bounds(s);
    let owner = cx.weak_entity();
    let content = div().relative().size_full().min_w_0().min_h_0().flex().flex_col()
        .capture_any_mouse_down(cx.listener(|s, _, _, cx| {
            s.set_remote_drawer_active(false, cx);
        }))
        .child(canvas(move |bounds, _, cx| {
            if measured.replace(bounds) != bounds {
                let owner = owner.clone();
                cx.defer(move |cx| { let _ = owner.update(cx, |_, cx| cx.notify()); });
            }
        }, |_, _, _, _| {}).absolute().top_0().left_0().size_full())
        .child(content).children(drop_zone::zone(s, cx));
    if folder_tabs::available(s, s.active, cx)
        && let Some(strip) = folder_tabs::controls(s, &pane_caption(s), w, cx)
    {
        let theme = s.theme.read(cx);
        return div().size_full().min_w_0().min_h_0().flex().flex_col()
            .child(pane_title_bar(theme, true, true).child(strip))
            .child(div().flex_1().min_w_0().min_h_0().overflow_hidden().child(content))
            .into_any_element();
    }
    if s.remote_drawer_mounted(cx) {
        let t = s.theme.read(cx).clone();
        let m = chrome_ui::metrics(&t);
        let reveal = s.remote_drawer_reveal();
        let anim_h = (m.control_height * reveal).round();
        let anim_mb = (4. * reveal).round();
        let local_active = !s.transfer_ui.remote_drawer.active;
        let label = pane_caption(s);
        let tab = &s.tabs[s.active];
        let hint = tab.session.directory.to_string_lossy().into_owned();
        let icon = match tab.kind {
            TabKind::Recycle => chrome_ui::Icon::RecycleBin,
            TabKind::Space => ui_catalog::Glyph::View.into(),
            TabKind::Search => ui_catalog::Glyph::Search.into(),
            _ => chrome_ui::Icon::File { name: "", directory: true },
        };
        let surface = if local_active {
            ui_style::blend(t.selected, t.panel, 0.64)
        } else {
            t.panel
        };
        let border_col = if local_active {
            rgba((t.accent << 8) | 0x45)
        } else {
            rgba((t.border << 8) | 0x40)
        };
        let hint_theme = t.clone();
        let header_face = div()
            .id("local-dual-pane-header")
            .h(px(m.control_height))
            .w_full()
            .flex_shrink_0()
            .px(px(t.gap))
            .rounded(px(m.control_radius))
            .border_1()
            .border_color(border_col)
            .bg(ui_style::surface(&t, surface))
            .cursor_pointer()
            .flex()
            .items_center()
            .gap(px(t.gap * 0.75))
            .text_size(px(t.font_size))
            .font_weight(if local_active { FontWeight::MEDIUM } else { FontWeight::NORMAL })
            .text_color(rgb(if local_active { t.text } else { t.muted }))
            .tooltip(move |_, cx| {
                cx.new(|_| ui_style::Hint {
                    text: hint.clone(),
                    theme: hint_theme.clone(),
                })
                .into()
            })
            .on_click(cx.listener(|s, _, w, cx| {
                s.set_remote_drawer_active(false, cx);
                w.focus(&s.focus);
                cx.stop_propagation();
            }))
            .child(div().flex_shrink_0().opacity(if local_active { 1. } else { 0.7 }).child(
                icon.render(&t, 14., if local_active { t.accent } else { t.muted }),
            ))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .overflow_hidden()
                    .child(crate::ui_elided_label::label(
                        label,
                        t.font_size,
                        crate::ui_elided_label::Elide::Middle,
                    )),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(px(chrome_ui::ChromeRoles::LABEL))
                    .text_color(rgb(t.muted))
                    .child(fm_settings::localization::tr("此电脑")),
            );
        let header = div()
            .h(px(anim_h))
            .mx(px(t.gap))
            .mb(px(anim_mb))
            .flex_shrink_0()
            .overflow_hidden()
            .opacity(reveal)
            .child(header_face);
        return div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .child(header)
            .child(div().flex_1().min_w_0().min_h_0().overflow_hidden().child(content))
            .into_any_element();
    }
    content.into_any_element()
}

/// The page keeps its native keyboard/actions wrapper; only its outer chrome is lifted.
pub(crate) fn page_shell(
    s: &mut Browser,
    mut slots: chrome_ui::ShellSlots,
    theme: &ThemeSnapshot,
    w: &Window,
    cx: &mut Context<Browser>,
) -> AnyElement {
    if !panel_mode(s) {
        slots.content = measured_single_content(s, slots.content, w, cx);
        return chrome_ui::shell_contents(slots, theme).into_any_element();
    }
    let width = s.tabs[s.active].panes.shell_width.get();
    let sidebar_width = s.main_sidebar_width(width, chrome_ui::Density::for_width(width), cx);
    slots.sidebar = super::pane_controls::sidebar(
        s,
        slots.sidebar,
        sidebar_width,
        s.accessibility_frame.as_ref().unwrap(),
        cx,
    );
    let (slots, content) = panel_content(slots);
    s.tabs[s.active].panes.page_chrome = Some(slots);
    content
}
pub(crate) fn shell(
    s: &mut Browser,
    tabs: AnyElement,
    mut slots: chrome_ui::ShellSlots,
    w: &mut Window,
    cx: &mut Context<Browser>,
) -> AnyElement {
    if !panel_mode(s) {
        slots.content = measured_single_content(s, slots.content, w, cx);
        slots.tabs = tabs;
        return chrome_ui::shell(slots, s.theme.read(cx)).into_any_element();
    }
    let (slots, content) = panel_content(slots);
    assemble(s, tabs, slots, content, w, cx)
}
pub(crate) fn mount(
    s: &mut Browser,
    tabs: AnyElement,
    primary: AnyElement,
    w: &mut Window,
    cx: &mut Context<Browser>,
) -> AnyElement {
    if !panel_mode(s) {
        // The caption and tool page share the frame over the material backdrop.
        let theme = s.theme.read(cx).clone();
        let (window_material, window_opacity) = {
            let prefs = &s.preferences.read(cx).prefs;
            (prefs.window_material(), prefs.background_opacity)
        };
        let uses_backdrop = s.is_primary && !s.is_picker();
        let wallpaper_active = uses_backdrop
            && window_material.has_background_image()
            && window_material.image_opacity > 0;
        let backdrop = if uses_backdrop && s.workspace.is_none() {
            crate::window_material::render_backdrop_layers(&window_material, window_opacity, &theme, cx)
        } else {
            None
        };
        let canvas = if s.is_picker() {
            ui_style::picker_canvas(&theme)
        } else if backdrop.is_some() {
            transparent_black()
        } else {
            ui_style::layered_canvas(&theme, theme.canvas, wallpaper_active)
        };
        return div()
            .relative()
            .size_full()
            .min_w_0()
            .min_h_0()
            .bg(canvas)
            .children(backdrop)
            .child(div().size_full().min_w_0().min_h_0().flex().flex_col()
                .bg(ui_style::browser_frame(&theme))
                .child(tabs)
                .child(div().flex_1().min_h_0().min_w_0().child(primary)))
            .into_any_element();
    }
    let mut slots = if let Some(slots) = s.tabs[s.active].panes.page_chrome.take() {
        slots
    } else {
        let width = chrome_width(s, w);
        let density = chrome_ui::Density::for_width(width);
        let frame = s.accessibility_frame.clone().expect("current page frame");
        let sidebar = s.render_main_sidebar(density, width, &frame, cx);
        let sidebar_width = s.main_sidebar_width(width, density, cx);
        let sidebar = super::pane_controls::sidebar(s, sidebar, sidebar_width, &frame, cx);
        chrome_ui::ShellSlots {
            tabs: div().into_any_element(),
            navigation: s.render_main_navigation(width, &frame, w, cx),
            sidebar,
            bookmarks: s.render_bookmark_bar(width,sidebar_width,w,cx),
            // Tool pages must retain the same reachable layout/overflow controls.
            // They can also be retained in a pane from an older session snapshot.
            toolbar: s.render_toolbar(density != chrome_ui::Density::Full,
                (width - sidebar_width).max(0.), w, cx),
            collection: None,
            content: div().into_any_element(),
            preview: None,
            status: chrome_ui::status("", s.render_main_recent(&frame, cx), s.theme.read(cx))
                .into_any_element(),
        }
    };
    let frame = s.accessibility_frame.clone().expect("current page frame");
    let inspector = super::shared_inspector::render(s,w,&frame,cx);
    slots.preview = s.render_remote_drawer_or_inspector(inspector, w, cx);
    let element = assemble(s, tabs, slots, primary, w, cx);
    // Tool pages also keep shared navigation inside the active actor's action scope.
    crate::main_chrome::workspace_actions(div(), cx)
        .size_full()
        .min_w_0()
        .min_h_0()
        .track_focus(&s.focus)
        .key_context("Browser")
        .on_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| { cycle_pane_key(s, e, w, cx); }))
        .on_action(cx.listener(|s, _: &BackDirectory, _, cx| s.history(false, cx)))
        .on_action(cx.listener(|s, _: &ForwardDirectory, _, cx| s.history(true, cx)))
        .on_action(cx.listener(|s, _: &ParentDirectory, w, cx| {
            if let Some(page) = s.space_content(cx)
                && !page.read(cx).filter_focused(w,cx)
            {
                s.navigate_parent(cx)
            }
        }))
        .on_action(cx.listener(|s, _: &OpenSettings, _, cx| s.open_settings(cx)))
        .on_action(
            cx.listener(|s, _: &NewFileWindow, _, cx| super::open_from_browser(s, false, cx)),
        )
        .on_action(cx.listener(|s, _: &SplitWorkspace, _, cx| super::request_split(s, cx)))
        .on_action(cx.listener(|s, _: &PinCurrent, _, cx| s.pin_current(cx)))
        .on_action(cx.listener(|s, _: &NewSearch, w, cx| {
            if s.tabs[s.active].kind == TabKind::Space
                && let Some(page) = s.space_content(cx)
            {
                page.update(cx, |p, cx| p.toggle_filter(true, w, cx));
                return;
            }
            s.open_search(cx)
        }))
        .on_action(cx.listener(|s, _: &Refresh, _, cx| {
            if s.tags.mode != host_tags::Mode::Closed {
                s.retry_tags(cx);
            } else if s.tabs[s.active].kind == TabKind::Home {
                s.refresh_home(cx);
            } else {
                s.refresh_active(cx);
            }
        }))
        .child(element)
        .into_any_element()
}
fn pane_close_button(s: &Browser, cx: &mut Context<Browser>) -> AnyElement {
    const NODE: u64 = 64145;
    let session = s.tabs[s.active].session.id;
    let theme = s.theme.read(cx).clone();
    let label = fm_settings::localization::tr("关闭分栏");
    let focus = s.semantic_focus(NODE, cx);
    let key_focus = focus.clone();
    let hint_theme = theme.clone();
    let visual = chrome_ui::tab_close_face(&theme)
        .id("pane-close")
        // The pane's underlying hitbox activates it on a press. Occluding that
        // hitbox lets closing an unfocused pane preserve the current focus.
        .occlude()
        .cursor_pointer()
        .hover(move |d| d.bg(ui_style::role_surface(&theme, ui_style::SurfaceRole::ControlHover)))
        .track_focus(&focus)
        .tab_stop(true)
        .tooltip(move |_, cx| cx.new(|_| ui_style::Hint {
            text: label.to_owned(),
            theme: hint_theme.clone(),
        }).into())
        .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
        .on_click(cx.listener(move |s, e: &ClickEvent, _, cx| {
            if !e.is_keyboard() {
                request_pane_close(s, session, false, cx);
            }
            cx.stop_propagation();
        }))
        .on_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
            if key_focus.is_focused(w) && matches!(e.keystroke.key.as_str(), "enter" | "space") {
                if !e.is_held {
                    request_pane_close(s, session, true, cx);
                }
                cx.stop_propagation();
            }
        }));
    if let Some(frame) = &s.accessibility_frame {
        semantic::element(visual, NODE, 1, fm_platform_windows::accessibility::Role::Button, label,
            Some(semantic::Route::Button {
                key: "close-pane",
                run: Rc::new(move |s, cx| request_pane_close(s, session, true, cx)),
            }), Some(focus), frame).into_any_element()
    } else {
        visual.into_any_element()
    }
}
fn pane_caption(s: &Browser) -> String {
    let tab = &s.tabs[s.active];
    if let Some(title) = &tab.custom_title {
        return title.clone();
    }
    if s.tag_result_scope().is_some() {
        return s.tag_page_title();
    }
    match tab.kind {
        TabKind::Directory => crate::known_folder_labels::caption(&tab.session.directory),
        TabKind::Home => fm_settings::localization::tr("主页").into(),
        TabKind::Settings => fm_settings::localization::tr("设置").into(),
        TabKind::Recycle => fm_settings::localization::tr("回收站").into(),
        TabKind::Space => crate::space_map::title(&tab.session.directory),
        TabKind::Search => fm_settings::localization::tr("搜索").into(),
    }
}

fn pane_title_bar(theme: &ThemeSnapshot, active: bool, has_advanced: bool) -> Stateful<Div> {
    let surface = if active { ui_style::blend(theme.selected, theme.panel, 0.64) } else { theme.panel };
    let radii = ui_style::CornerRadii::new(theme);
    div().id("pane-directory-title")
        .h(px(chrome_ui::metrics(theme).control_height))
        .flex_shrink_0()
        .px(px(if has_advanced { (theme.gap * 0.55).max(3.) } else { theme.gap }))
        .flex().items_center().gap(px(theme.gap * 0.75))
        .when(has_advanced, |bar| bar
            .mx(px((theme.gap * 0.65).max(4.)))
            .my(px(3.))
            .py(px(2.))
            .rounded(px(radii.control.max(6.)))
            .border_1()
            .border_color(rgb(ui_style::blend(theme.border, surface, 0.62))))
        .bg(ui_style::surface(theme, surface))
        .cursor_pointer()
        .text_size(px(theme.font_size))
        .font_weight(if active { FontWeight::MEDIUM } else { FontWeight::NORMAL })
        .text_color(rgb(if active { theme.text } else { theme.muted }))
}

fn panel(s: &Browser, content: AnyElement, w: &Window, cx: &mut Context<Browser>) -> AnyElement {
    let (slot, order) = embedded(s).map_or_else(
        || (0, s.tabs[s.active].panes.shared_order.get()),
        |b| (b.pane_index, b.shared_order.get()),
    );
    let spatial = order.iter().position(|&pane| pane == slot).unwrap_or(slot);
    let corners = super::pane_geometry::top_corners(layout(s, cx), spatial);
    let t = s.theme.read(cx).clone();
    let metrics=chrome_ui::metrics(&t);
    let tab = &s.tabs[s.active];
    let remote_owns_focus = s.remote_drawer_is_active(cx);
    let active = !remote_owns_focus
        && embedded(s).map_or(tab.panes.model.active_index() == 0, |binding| binding.is_active.get());
    let tag_view = s.tag_result_scope().is_some();
    let label = pane_caption(s);
    let hint = if tag_view { label.clone() } else { tab.session.directory.to_string_lossy().into_owned() };
    let icon = if tag_view { chrome_ui::Icon::Tag }
        else { match tab.kind {
            TabKind::Recycle => chrome_ui::Icon::RecycleBin,
            TabKind::Space => ui_catalog::Glyph::View.into(),
            TabKind::Search => ui_catalog::Glyph::Search.into(),
            _ => chrome_ui::Icon::File { name: "", directory: true },
        }};
    let advanced = folder_tabs::controls(s, &label, w, cx);
    let has_advanced = advanced.is_some();
    let hint_theme = t.clone();
    let title_body = div().id("pane-title-handle").h_full().flex_1().min_w_0()
        .flex().items_center().gap(px(t.gap * 0.75))
        .child(div().flex_shrink_0().opacity(if active { 1. } else { 0.68 })
            .child(icon.render(&t, 14., if active { t.accent } else { t.muted })))
        .child(div().min_w_0().flex_1().overflow_hidden()
            .child(crate::ui_elided_label::label(label.clone(), t.font_size,
                crate::ui_elided_label::Elide::Middle)));
    crate::main_chrome::with_mouse_history(div(), cx)
        // Stable for every pane, whether its action wrapper currently owns
        // shared chrome or is embedded in a non-active grid slot.
        .id(("pane-browser", cx.entity_id()))
        .size_full()
        .min_w_0()
        .min_h_0()
        .flex()
        .flex_col()
        .rounded_tl(px(if corners.0 { metrics.control_radius } else { 0. }))
        .rounded_tr(px(if corners.1 { metrics.control_radius } else { 0. }))
        .border_1()
        .border_color(rgb(if active { t.accent } else { t.border }))
        .bg(ui_style::surface(&t, t.panel))
        .overflow_hidden()
        .child(
            pane_title_bar(&t, active, has_advanced)
                .when(!has_advanced, |d| d.child(title::title_handle(s, title_body, label, t.clone(), cx)))
                .when(!has_advanced && embedded(s).is_some() && s.tabs.len() > 1, |d| {
                    d.child(s.render_tab_picker_trigger(cx))
                })
                .children(advanced)
                .children(super::comparison::control(s, cx))
                .when(layout(s, cx) != Layout::Single, |d| d.child(pane_close_button(s, cx)))
                .tooltip(move |_, cx| {
                    cx.new(|_| ui_style::Hint {
                        text: hint.clone(),
                        theme: hint_theme.clone(),
                    })
                    .into()
                }),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .child(content),
        )
        .into_any_element()
}
fn assemble(
    s: &mut Browser,
    tabs: AnyElement,
    slots: chrome_ui::ShellSlots,
    primary: AnyElement,
    w: &mut Window,
    cx: &mut Context<Browser>,
) -> AnyElement {
    if let Some(binding) = embedded(s) {
        let composer = binding.composer.borrow_mut().take();
        let primary = panel(s, primary, w, cx);
        return if let Some(compose) = composer {
            compose(slots, primary)
        } else {
            primary
        };
    }
    super::comparison::refresh(s, cx);
    let t = s.theme.read(cx).clone();
    let session = s.tabs[s.active].session.id;
    let bounds = s.tabs[s.active].panes.bounds.clone();
    let previous = bounds.get();
    let width = if previous.size.width > px(0.) {
        f32::from(previous.size.width)
    } else {
        let width = chrome_width(s, w);
        (width - s.main_sidebar_width(width, chrome_ui::Density::for_width(width), cx)
            - super::shared_inspector::footprint(s,w,cx)).max(0.)
    };
    let height = if previous.size.height > px(0.) {
        f32::from(previous.size.height)
    } else {
        (f32::from(w.viewport_size().height) - chrome_ui::metrics(&t).title_height).max(1.)
    };
    let mut geometry = s.tabs[s.active]
        .panes
        .model
        .geometry
        .geometry(width, height);
    let placement = title::placement(s, w, cx);
    let floating = placement.as_ref().map(|drag| drag.from);
    let mut order = s.tabs[s.active].panes.model.geometry.order;
    let landing = placement.and_then(|drag| {
        let source = geometry.panels[drag.from];
        let landing = drag.to.map_or(source, |to| {
            let from = order.iter().position(|&slot| slot == drag.from).unwrap();
            let to_spatial = order.iter().position(|&slot| slot == to).unwrap();
            order.swap(from, to_spatial);
            std::mem::replace(&mut geometry.panels[to], source)
        });
        geometry.panels[drag.from] = Rect::new(
            source.x + f32::from(drag.delta.x), source.y + f32::from(drag.delta.y),
            source.width, source.height,
        );
        Some(landing)
    });
    s.tabs[s.active].panes.shared_order.set(order);
    let primary = panel(s, primary, w, cx);
    let active = s.tabs[s.active].panes.model.active_index();
    let peers: Vec<_> = s.tabs[s.active].panes.model.visible().cloned().collect();
    let owner_remote_caps = s.remote_drawer_local_capabilities(cx);
    let mut panels: Vec<Option<AnyElement>> = std::iter::repeat_with(|| None)
        .take(geometry.panels.len())
        .collect();
    let mut primary = Some(primary);
    if active != 0 {
        panels[0] = primary.take();
    }
    for (index, (peer, rect)) in peers.iter().zip(geometry.panels.iter().skip(1)).enumerate() {
        peer.update(cx, |peer, cx| {
            peer.transfer_ui.remote_drawer.owner_active_caps = owner_remote_caps;
            if let Some(binding) = embedded(peer) { binding.is_active.set(index + 1 == active); }
            if let Some(binding) = peer.workspace.as_mut() {
                binding.viewport_width = rect.width.max(0.);
            }
            if index + 1 != active {
                panels[index + 1] = Some(render_peer(peer, w, cx));
            }
        });
    }
    let owner = cx.weak_entity();
    let measure_owner = owner.clone();
    let frame = s.accessibility_frame.clone();
    let publish_owner = owner.clone();
    let wrappers: Vec<_> = geometry
        .panels
        .iter()
        .copied()
        .enumerate()
        .map(|(index, rect)| {
            let pane_focus = if index == 0 { s.focus.clone() }
                else { peers[index - 1].read(cx).focus.clone() };
            let press_focus = pane_focus.clone();
            position(
                div().relative().min_w_0().min_h_0().overflow_hidden(),
                rect,
                width,
                height,
            )
            .id(("tab-pane", index))
            .when(floating == Some(index), |d| d.opacity(0.9))
            // The active actor's root wraps the whole grid. Without this nearer
            // focus scope its default Bubble focus steals title/blank presses
            // back after Capture selected a different pane. Rows and inputs
            // remain free to take focus before this fallback in Bubble.
            .track_focus(&pane_focus)
            .capture_any_mouse_down(cx.listener(move |s, _, w, cx| {
                s.set_remote_drawer_active(false, cx);
                if s.tabs[s.active].session.id != session
                    || index >= s.tabs[s.active].panes.model.geometry.layout.count()
                { return; }
                w.focus(&press_focus);
                if s.tabs[s.active].panes.model.geometry.active != index {
                    set_active(s, index, cx);
                }
            }))
        })
        .collect();
    let dividers: Vec<_> = geometry
        .dividers
        .into_iter()
        .filter(|_| floating.is_none())
        .rev()
        .map(|divider| {
            let index = divider.index;
            let resize = Resize {
                owner: owner.clone(),
                session,
                index,
                layout: s.tabs[s.active].panes.model.geometry.layout,
                grab: s.tabs[s.active].panes.resize_grab.clone(),
            };
            let focus = s.semantic_focus(7_100_000 + index as u64, cx);
            let key_focus = focus.clone();
            let mouse_focus = focus.clone();

            let handle = divider.handle(width, height);
            let hit = handle.hit;
            semantic::element(
                position(
                    div().child(crate::sidebar::splitter::pane_hit(s,7_100_000+index as u64,handle,
                        s.tabs[s.active].panes.resize_grab.get().is_some_and(|g|g.index==index),focus.is_focused(w),&t,cx).size_full()),
                    hit,
                    width,
                    height,
                )
                .id(("tab-pane-divider", index))
                .occlude()
                .group("resize-grip")
                .track_focus(&focus)
                .cursor(if divider.axis == Axis::X {
                    CursorStyle::ResizeLeftRight
                } else {
                    CursorStyle::ResizeUpDown
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                        let tab = &mut s.tabs[s.active];
                        if tab.session.id != session {
                            return;
                        }
                        let bounds = tab.panes.bounds.get();
                        let g = tab
                            .panes
                            .model
                            .geometry
                            .geometry(f32::from(bounds.size.width), f32::from(bounds.size.height));
                        let point = (f32::from(e.position.x - bounds.origin.x), f32::from(e.position.y - bounds.origin.y));
                        if g.hit_test(f32::from(bounds.size.width), f32::from(bounds.size.height), point.0, point.1)
                            .map(|d| d.index) != Some(index) { return; }
                        tab.panes.resize_start=Some((tab.panes.model.geometry.layout,tab.panes.model.geometry.ratios));
                        if let Some(divider) = g.dividers.get(index) {
                            let coordinate = if divider.axis == Axis::X {
                                e.position.x - bounds.origin.x
                            } else {
                                e.position.y - bounds.origin.y
                            };
                            tab.panes
                                .resize_grab
                                .set(divider.grab(f32::from(coordinate)));
                            w.focus(&mouse_focus);
                            cx.notify();
                        }
                    }),
                )
                .on_drag(resize, |drag, _, w, cx| {
                    // Apply the threshold-crossing move too, even when release is the next event.
                    let position = w.mouse_position();
                    let _ = drag
                        .owner
                        .update(cx, |s, cx| resize_to(s, drag, position, w, cx));
                    cx.new(|_| drag.clone())
                })
                .on_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
                    if !key_focus.is_focused(w) {
                        return;
                    }
                    let delta = match (divider.axis, e.keystroke.key.as_str()) {
                        (Axis::X, "left") | (Axis::Y, "up") => -20.,
                        (Axis::X, "right") | (Axis::Y, "down") => 20.,
                        _ => return,
                    };
                    if s.tabs[s.active].session.id != session {
                        return;
                    }
                    let state = &mut s.tabs[s.active].panes.model.geometry;
                    let geometry = state.geometry(width, height);
                    let divider = geometry.dividers[index];
                    let coordinate = if divider.axis == Axis::X {
                        divider.rect.x + divider.rect.width / 2.
                    } else {
                        divider.rect.y + divider.rect.height / 2.
                    };
                    state.drag(divider, coordinate + delta);
                    cx.notify();
                    cx.stop_propagation();
                })),
                7_100_000 + index as u64,
                1,
                fm_platform_windows::accessibility::Role::Splitter,
                fm_settings::localization::tr("调整分栏大小"),
                None,
                Some(focus),
                s.accessibility_frame.as_ref().unwrap(),
            )
            .into_any_element()
        })
        .collect();
    let split_drop = drop_zone::zone(s, cx);
    let content = div()
        .id(("tab-pane-content", session))
        .relative()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .overflow_hidden()
        .on_drag_move(cx.listener(move |s, event: &DragMoveEvent<Resize>, w, cx| {
            let drag = event.drag(cx).clone();
            if resize_to(s, &drag, event.event.position, w, cx) {
                cx.stop_propagation();
            }
        }))
        .on_drag_move(cx.listener(move |_, event: &DragMoveEvent<PaneTitleDrag>, _, cx| {
            if event.drag(cx).belongs_to(cx.entity_id(), session) {
                cx.notify();
            }
        }))
        .capture_any_mouse_up(cx.listener(move |s, e: &MouseUpEvent, _, cx| {
            if e.button == MouseButton::Left {
                release_resize(s, session, cx);
            }
        }))
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(move |s, _, _, cx| release_resize(s, session, cx)),
        )
        .child(
            canvas(
                move |measured, _, cx| {
                    if bounds.replace(measured) != measured {
                        let owner = measure_owner.clone();
                        cx.defer(move |cx| {
                            let _ = owner.update(cx, |_, cx| cx.notify());
                        });
                    }
                },
                move |_, _, w, cx| {
                    let gesture_owner = publish_owner.clone();
                    w.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                            title::release(&gesture_owner, event.position, cx);
                        }
                    });
                    if let Some(frame) = frame.clone() {
                        let owner = publish_owner.clone();
                        w.defer(cx, move |_, cx| {
                            let events = owner
                                .update(cx, |s, cx| {
                                    super::pane_accessibility::publish(s, session, &frame, cx)
                                })
                                .ok()
                                .flatten();
                            if let Some(raise) = events {
                                raise();
                            }
                        });
                    }
                },
            )
            .absolute()
            .size_full(),
        );
    let delete_notice=s.render_operation_notifications(s.accessibility_frame.as_ref().unwrap(), w, cx);
    let popup = s.render_operation_history_popup(s.accessibility_frame.as_ref().unwrap(), w, cx);
    let hotkey = s.render_quick_hotkey_details(s.accessibility_frame.as_ref().unwrap(), w, cx);
    let update = s.render_update_popup(w, cx);
    let owner_remote_pane = s.render_remote_drawer_or_inspector(None, w, cx);
    let landing = landing.map(|rect| position(
        div().border_1().border_color(rgb(t.accent))
            .bg(ui_style::surface(&t, ui_style::blend(t.selected, t.panel, 0.54))),
        rect, width, height,
    ));
    let compose: Compose = Box::new(move |mut chrome, active_panel| {
        panels[active] = Some(active_panel);
        let mut moving = None;
        let positioned = wrappers.into_iter().zip(panels).enumerate().filter_map(
            |(index, (wrapper, panel))| {
                let pane = wrapper.child(panel.expect("visible pane"));
                if floating == Some(index) {
                    moving = Some(pane);
                    None
                } else {
                    Some(pane)
                }
            },
        ).collect::<Vec<_>>();
        let grid = content
            .children(landing)
            .children(positioned)
            .children(moving)
            .children(dividers.into_iter().map(|divider|deferred(divider).with_priority(5)))
            .children(split_drop);
        chrome.tabs = tabs;
        chrome.content = grid.into_any_element();
        if let Some(remote) = owner_remote_pane {
            chrome.preview = Some(remote);
        }
        // The active actor contributes the only Inspector, outside the pane grid.
        div()
            .relative()
            .size_full()
            .min_w_0()
            .min_h_0()
            .child(chrome_ui::shell(chrome, &t))
            .child(delete_notice)
            .child(popup)
            .child(hotkey)
            .child(update)
            .into_any_element()
    });
    // Retain the active Browser's original keyboard/action wrapper around shared chrome.
    let element = if active == 0 {
        compose(slots, primary.take().unwrap())
    } else {
        peers[active - 1].update(cx, |peer, cx| {
            *embedded(peer).expect("pane binding").composer.borrow_mut() = Some(compose);
            render_peer(peer, w, cx)
        })
    };
    div()
        .size_full()
        .min_w_0()
        .min_h_0()
        .capture_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
            cycle_pane_key(s, e, w, cx);
        }))
        .capture_action(cx.listener(|s, _: &NewTab, _, cx| {
            s.new_navigation_tab(cx);
            cx.stop_propagation();
        }))
        .capture_action(cx.listener(|s, _: &CloseTab, _, cx| {
            s.close_active_tab(cx);
            cx.stop_propagation();
        }))
        .capture_action(cx.listener(|s, _: &ReopenClosedTab, _, cx| {
            s.reopen_closed_tab(cx);
            cx.stop_propagation();
        }))
        .capture_action(cx.listener(|s, _: &SleepTab, _, cx| {
            s.sleep_active_tab(cx);
            cx.stop_propagation();
        }))
        .capture_action(cx.listener(|s, _: &ShiftTabLeft, window, cx| {
            s.shift_tab_from_focus(false, window, cx);
            cx.stop_propagation();
        }))
        .capture_action(cx.listener(|s, _: &ShiftTabRight, window, cx| {
            s.shift_tab_from_focus(true, window, cx);
            cx.stop_propagation();
        }))
        .child(element)
        .into_any_element()
}
pub(crate) fn native_bridge(s: &Browser) -> Option<semantic::NativeBridge> {
    (s.tabs[s.active].panes.model.geometry.layout == Layout::Single)
        .then(|| s.accessibility.clone())
        .flatten()
}
pub(crate) fn idle(s: &Browser, cx: &App) -> bool {
    s.tabs.iter().all(|tab| {
        tab.panes.model.peers.iter().all(|peer| {
            let peer = peer.read(cx);
            super::transfer::locally_idle(peer) && idle(peer, cx)
        })
    })
}
pub(crate) fn close_idle(s:&Browser,cx:&App)->bool {
    s.tabs.iter().flat_map(|tab|tab.panes.model.peers.iter()).all(|peer| {
        let peer=peer.read(cx);
        super::transfer::locally_ready_to_close(peer) && close_idle(peer,cx)
    })
}
pub(crate) fn can_close_tab(s: &Browser, index: usize, cx: &App) -> bool {
    s.tabs[index]
        .panes
        .model
        .peers
        .iter()
        .all(|peer| super::transfer::locally_idle(peer.read(cx)))
}
pub(crate) fn destination(s: &Browser, cx: &App) -> Option<Entity<Browser>> {
    if let Some(binding) = embedded(s) {
        let (owner, session) = binding.owner.borrow().clone()?;
        let owner = owner.upgrade()?;
        if owner.read(cx).tabs.iter().any(|t| t.session.id == session) {
            return Some(owner);
        }
        return None;
    }
    let tab = &s.tabs[s.active];
    let index = tab.panes.model.geometry.active.saturating_sub(1);
    tab.panes.model.visible().nth(index).cloned()
}
pub(crate) fn cancel(s: &mut Browser, cx: &mut Context<Browser>) {
    for peer in s.tabs.iter().flat_map(|tab| tab.panes.model.peers.iter()) {
        peer.update(cx, |s, cx| s.cancel_for_app_exit(cx));
    }
}

/// History belongs to the shared outer window, including actions from an embedded pane.
pub(crate) fn route_operation_details(s: &mut Browser, operation: Option<u64>, cx: &mut Context<Browser>) -> bool {
    let Some(binding) = embedded(s) else {
        // The ordinary toggle can always close its own popup.
        if s.show_history && operation.is_none() { return false; }
        let tab = &s.tabs[s.active];
        let active = tab.panes.model.active_index();
        if active == 0 { return false; }
        let Some(source) = tab.panes.model.visible().nth(active - 1).cloned() else {
            return true;
        };
        // A stale/detached peer must never silently fall back to the primary pane.
        if !diagnostic_source_visible(source.read(cx), cx.entity_id(), tab.session.id) {
            return true;
        }
        s.operation_details_from(operation, cx);
        return true;
    };
    let source=cx.entity().downgrade();let source_binding=s.history_diagnostic_context();
    if let Some((owner, session)) = binding.owner.borrow().clone() {
        cx.defer(move |cx| {
            let _ = owner.update(cx, |s, cx| {
                if s.tabs
                    .get(s.active)
                    .is_some_and(|t| t.session.id == session)
                {
                    if source.upgrade().is_some_and(|source|{
                        let source=source.read(cx);
                        diagnostic_source_visible(source,cx.entity_id(),session)
                            &&source.history_diagnostic_context()==source_binding
                    }){
                        s.operation_details_from(operation, cx);
                    }
                }
            });
        });
    }
    true
}

/// A peer handles Escape before the outer History panel's Browser sees it.
pub(crate) fn close_owner_operation_details(source: &Browser, cx: &mut Context<Browser>) -> bool {
    let Some(binding) = embedded(source) else { return false; };
    let Some((owner, session)) = binding.owner.borrow().clone() else { return false; };
    let Some(owner) = owner.upgrade() else { return false; };
    let host = owner.read(cx);
    if !host.show_history || host.tabs[host.active].session.id != session
        || !diagnostic_source_visible(source, owner.entity_id(), session)
    {
        return false;
    }
    let source = cx.weak_entity();
    cx.defer(move |cx| {
        owner.update(cx, |host, cx| {
            if host.show_history && host.tabs[host.active].session.id == session
                && source.upgrade().is_some_and(|source|
                    diagnostic_source_visible(source.read(cx), cx.entity_id(), session))
            {
                host.close_operation_details(None, cx);
            }
        });
    });
    true
}

pub(crate) fn cancel_resize(s:&mut Browser,cx:&mut Context<Browser>)->bool {
    let mut changed=false;
    for tab in &mut s.tabs {
        if let Some((layout,ratios))=tab.panes.resize_start.take() {
            if tab.panes.model.geometry.layout==layout {tab.panes.model.geometry.ratios=ratios;}
            tab.panes.resize_grab.set(None);changed=true;
        }
    }
    if changed{prepare(s,cx);cx.notify();}changed
}
