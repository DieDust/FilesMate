use super::*;
use crate::workspace_host::transfer::{self, PaneMerge};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Pane {
    actor: EntityId,
    session: u64,
}

#[derive(Clone)]
pub(crate) struct PaneTitleDrag {
    owner: WeakEntity<Browser>,
    group: u64,
    pane: Pane,
    handled: Rc<Cell<bool>>,
}

struct Preview {
    #[cfg(windows)]
    _overlay: Rc<RefCell<crate::tab_drag_overlay::Overlay>>,
}

impl Render for Preview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // The split grid paints the moving pane with its actual content.
        div().size(px(0.))
    }
}

struct LiveDrag {
    drag: PaneTitleDrag,
    preview: WeakEntity<Preview>,
    start: Point<Pixels>,
}

impl Global for LiveDrag {}

pub(super) struct Placement {
    pub from: usize,
    pub to: Option<usize>,
    pub delta: Point<Pixels>,
}

pub(super) fn title_handle(
    s: &Browser,
    title: Stateful<Div>,
    label: String,
    theme: ThemeSnapshot,
    cx: &mut Context<Browser>,
) -> Stateful<Div> {
    if layout(s, cx) == Layout::Single {
        return title;
    }
    let session = s.tabs[s.active].session.id;
    let (owner, group) = match embedded(s) {
        Some(binding) if binding.is_presented() => {
            let Some(owner) = binding.owner.borrow().clone() else { return title };
            owner
        }
        Some(_) => return title,
        None => (cx.weak_entity(), session),
    };
    let pane = Pane { actor: cx.entity_id(), session };
    let target = TabNameTarget { group, pane: Some(pane), folder: None };
    let menu_owner = owner.clone();
    let title = title.on_mouse_down(MouseButton::Right, cx.listener(move |_, event: &MouseDownEvent, w, cx| {
        let owner = menu_owner.clone();
        let position = event.position;
        // The menu resolves the target by reading its pane after this input callback releases it.
        w.defer(cx, move |w, cx| {
            let _ = owner.update(cx, |host, cx| host.tab_context_for_target(Some(target), position, w, cx));
        });
        cx.stop_propagation();
    }));
    let drag = PaneTitleDrag { owner, group, pane, handled: Rc::new(Cell::new(false)) };
    drag_handle(title, drag, label, s.tabs[s.active].kind, theme)
}

fn drag_handle(title: Stateful<Div>, drag: PaneTitleDrag, label: String, kind: TabKind,
    theme: ThemeSnapshot) -> Stateful<Div>
{
    title.cursor_grab().on_drag(drag, move |drag, pick, w, cx| {
        #[cfg(windows)]
        let overlay = Rc::new(RefCell::new(crate::tab_drag_overlay::Overlay::default()));
        let preview = cx.new(|_| Preview {
            #[cfg(windows)]
            _overlay: overlay.clone(),
        });
        cx.set_global(LiveDrag {
            drag: drag.clone(), preview: preview.downgrade(), start: w.mouse_position(),
        });
        #[cfg(windows)]
        crate::tab_detach::arm_pane(drag.clone(), label.clone(), kind, theme.clone(), pick, &overlay, w, cx);
        let _ = drag.owner.update(cx, |_, cx| cx.notify());
        preview
    })
}

impl PaneTitleDrag {
    pub(crate) fn belongs_to(&self, owner: EntityId, group: u64) -> bool {
        self.owner.entity_id() == owner && self.group == group
    }

    pub(crate) fn owner(&self) -> &WeakEntity<Browser> { &self.owner }

    pub(crate) fn over_grid(&self, position: Point<Pixels>, cx: &App) -> bool {
        self.owner.upgrade().is_some_and(|owner| {
            let host = owner.read(cx);
            host.tabs.get(host.active).is_some_and(|tab|
                tab.session.id == self.group && tab.panes.bounds.get().contains(&position))
        })
    }
}

fn slot(host: &Browser, group: u64, pane: Pane, cx: &Context<Browser>) -> Option<(usize, usize)> {
    let index = host.tabs.iter().position(|tab| tab.session.id == group)?;
    let tab = &host.tabs[index];
    if tab.panes.model.geometry.layout == Layout::Single
        || host.session_closing.is_some() || host.approved_chrome.batch_closing_tabs
        || tab.pending_tab_admission.is_some()
    {
        return None;
    }
    if pane.actor == cx.entity_id() {
        return (pane.session == group).then_some((index, 0));
    }
    let slot = tab.panes.model.visible().position(|peer| {
        if peer.entity_id() != pane.actor { return false; }
        let peer = peer.read(cx);
        peer.tabs[peer.active].session.id == pane.session
    })? + 1;
    Some((index, slot))
}

fn target(s: &Browser, position: Point<Pixels>) -> Option<usize> {
    let panes = &s.tabs[s.active].panes;
    let bounds = panes.bounds.get();
    if !bounds.contains(&position) { return None; }
    let local = position - bounds.origin;
    let geometry = panes.model.geometry.geometry(
        f32::from(bounds.size.width), f32::from(bounds.size.height),
    );
    geometry.panels.iter().position(|rect| rect.contains(
        f32::from(local.x), f32::from(local.y),
    ))
}

pub(super) fn placement(s: &Browser, w: &Window, cx: &Context<Browser>) -> Option<Placement> {
    let live = cx.try_global::<LiveDrag>()?;
    if !cx.has_active_drag() || live.preview.upgrade().is_none() || live.drag.handled.get()
        || live.drag.owner.entity_id() != cx.entity_id()
    {
        return None;
    }
    let position = w.mouse_position();
    let (index, from) = slot(s, live.drag.group, live.drag.pane, cx)?;
    if index != s.active { return None; }
    let to = target(s, position)?;
    Some(Placement {
        from,
        to: (to != from).then_some(to),
        delta: position - live.start,
    })
}

pub(super) fn release(owner: &WeakEntity<Browser>, position: Point<Pixels>, cx: &mut App) {
    let Some(live) = cx.try_global::<LiveDrag>() else { return; };
    if !cx.has_active_drag() || live.preview.upgrade().is_none() || live.drag.handled.get()
        || live.drag.owner.entity_id() != owner.entity_id() { return; }
    let drag = live.drag.clone();
    let _ = owner.update(cx, |s, cx| reorder(s, &drag, position, cx));
}

fn reorder(s: &mut Browser, drag: &PaneTitleDrag, position: Point<Pixels>, cx: &mut Context<Browser>) {
    let Some((index, from)) = slot(s, drag.group, drag.pane, cx) else { return };
    if index != s.active { return; }
    let Some(to) = target(s, position) else { return };
    cx.stop_propagation();
    let panes = &mut s.tabs[s.active].panes;
    let mut geometry = panes.committed_geometry();
    if !geometry.swap_slots(from, to) { return; }
    panes.model.geometry = geometry;
    panes.resize_grab.set(None);
    panes.resize_start = None;
    close_pane_transients(s, cx);
    super::super::pane_controls::cancel_resize(s, cx);
    prepare(s, cx);
    s.restore_list_focus = true;
    s.persist_workspace(cx);
    s.accessibility_epoch += 1;
    record(serde_json::json!({"event":"tab_pane_reordered","session":drag.group,"from":from,"to":to}));
    cx.notify();
}

/// Identifies the grouped caption and, when present, the particular pane and folder tab that was clicked.
#[derive(Clone, Copy)]
pub(crate) struct TabNameTarget {
    pub(crate) group: u64,
    pane: Option<Pane>,
    folder: Option<(usize, u64)>,
}

fn current_folder_title(tabs: &Tab, slot: usize, page: &Tab, advanced: bool)
    -> Option<(usize, u64, Option<String>)>
{
    if !advanced || page.kind != TabKind::Directory { return None; }
    let folders = tabs.panes.folder_tabs.borrow();
    let logical = folders.physical_slots[slot];
    let folder = folders.slots[logical].active_tab()?;
    (folder.point.directory.path == page.session.directory)
        .then(|| (logical, folder.id, folder.custom_title.clone()))
}

impl TabNameTarget {
    pub(crate) fn single(group: u64) -> Self { Self { group, pane: None, folder: None } }

    fn locate(self, host: &Browser, cx: &Context<Browser>) -> Option<(usize, usize)> {
        match self.pane {
            Some(pane) => slot(host, self.group, pane, cx),
            None => host.tabs.iter().position(|tab| tab.session.id == self.group).map(|index| (index, 0)),
        }
    }

    pub(crate) fn caption_position(self, host: &Browser, cx: &Context<Browser>) -> Option<usize> {
        let (group, slot) = self.locate(host, cx)?;
        let geometry = &host.tabs[group].panes.model.geometry;
        geometry.order[..geometry.layout.count()].iter().position(|&pane| pane == slot)
    }

    pub(crate) fn names(self, host: &Browser, cx: &Context<Browser>) -> Option<(String, Option<String>)> {
        let (index, physical) = self.locate(host, cx)?;
        let group = &host.tabs[index];
        let peer = physical.checked_sub(1).map(|slot| group.panes.model.peers[slot].read(cx));
        let page = peer.map_or(group, |peer| &peer.tabs[peer.active]);
        if let Some((logical, id)) = self.folder {
            let (current_slot, current_id, title) = current_folder_title(group, physical, page,
                host.preferences.read(cx).prefs.workspace.advanced_tabs)?;
            return ((current_slot, current_id) == (logical, id))
                .then(|| (page.default_page_label(cx), title.or_else(|| page.custom_title.clone())));
        }
        Some((page.default_page_label(cx), page.custom_title.clone()))
    }

    pub(crate) fn set(self, host: &mut Browser, title: Option<String>, cx: &mut Context<Browser>) {
        let Some((index, physical)) = self.locate(host, cx) else { return };
        if let Some((logical, id)) = self.folder {
            if self.names(host, cx).is_none() { return; }
            let sharing = host.tabs[index].panes.folder_tabs.clone();
            let changed = folder_tabs::rename_folder_tab(host, &mut sharing.borrow_mut().slots[logical], logical, id, title.clone(), cx);
            if let Err(error) = changed {
                host.operation_error(error, cx);
                return;
            }
        }
        // A named folder tab owns its caption. Clear any older page alias on this pane.
        let page_title = if self.folder.is_some() { None } else { title };
        if let Some(slot) = physical.checked_sub(1) {
            let peer = host.tabs[index].panes.model.peers[slot].clone();
            peer.update(cx, |peer, cx| {
                let active = peer.active;
                peer.tabs[active].custom_title = page_title;
                cx.notify();
            });
        } else {
            host.tabs[index].custom_title = page_title;
        }
        if self.folder.is_some() {
            host.persist_workspace(cx);
        }
        cx.notify();
    }
}

pub(crate) fn group_labels(tab: &Tab, advanced: bool, cx: &App) -> Vec<(String, bool)> {
    let model = &tab.panes.model;
    let count = model.geometry.layout.count();
    if count == 1 || model.peers.len() + 1 < count { return Vec::new(); }
    model.geometry.order[..count].iter().map(|&slot| {
        let peer = slot.checked_sub(1).map(|index| model.peers[index].read(cx));
        let page = peer.map_or(tab, |peer| &peer.tabs[peer.active]);
        let label = if let Some(peer) = peer.filter(|peer| peer.tag_result_scope().is_some()) {
            peer.tag_page_title()
        } else if let Some((_, _, custom)) = current_folder_title(tab, slot, page, advanced) {
            custom.unwrap_or_else(|| page.page_label(cx))
        } else {
            page.page_label(cx)
        };
        (label, model.active_index() == slot)
    }).collect()
}

pub(crate) fn segment_handle(tab: &Tab, position: usize, label: String, segment: Stateful<Div>,
    pinned: bool, advanced: bool, theme: ThemeSnapshot, frame: &semantic::Frame, cx: &Context<Browser>) -> Stateful<Div>
{
    let model = &tab.panes.model;
    let slot = model.geometry.order[position];
    let group = tab.session.id;
    let (pane, page) = if slot == 0 {
        (Pane { actor: cx.entity_id(), session: group }, tab)
    } else {
        let entity = &model.peers[slot - 1];
        let peer = entity.read(cx);
        let active = &peer.tabs[peer.active];
        (Pane { actor: entity.entity_id(), session: active.session.id }, active)
    };
    let kind = page.kind;
    let target = TabNameTarget { group, pane: Some(pane),
        folder: current_folder_title(tab, slot, page, advanced).map(|(logical, id, _)| (logical, id)) };
    // Click selects the pane on release. Activating it on press would rebuild the drag handle.
    let hint = label.clone();
    let hint_theme = theme.clone();
    let base = segment
        .on_mouse_down(MouseButton::Right, cx.listener(move |browser, event: &MouseDownEvent, w, cx| {
            browser.tab_context_for_target(Some(target), event.position, w, cx);
            cx.stop_propagation();
        }))
        .tooltip(move |_, cx| cx.new(|_| ui_style::Hint {
            text: hint.clone(), theme: hint_theme.clone(),
        }).into())
        .on_click(cx.listener(move |browser, event: &ClickEvent, _, cx| {
            if event.standard_click() && browser.activate_page_host(group, cx) {
                if let Some((_, slot)) = self::slot(browser, group, pane, cx) {
                    set_active(browser, slot, cx);
                }
            }
            cx.stop_propagation();
        }));
    // When the split-pane top tab is pinned, lock all sub-pane segments into a single unit:
    // keep clicking to switch sub-pane, omit per-segment close and per-segment drag so dragging
    // anywhere on the pinned split tab bubbles to the outer TabDrag and moves the whole tab.
    if pinned {
        return base;
    }
    let drag = PaneTitleDrag { owner: cx.weak_entity(), group, pane, handled: Rc::new(Cell::new(false)) };
    let tooltip = fm_settings::localization::format("关闭分栏 {name}", &[("name", label.clone())]);
    let close_action: semantic::Command = Rc::new(move |s, cx| close_segment(s, group, pane, cx));
    let click = close_action.clone();
    let hover_theme = theme.clone();
    let hover_title = tooltip.clone();
    let close = semantic::element(
        div().id(("close-pane-segment", pane.session)).size(px(16.)).flex_none()
            .flex().items_center().justify_center().rounded_sm().cursor_pointer().opacity(0.)
            .group_hover("pane-segment", |d| d.opacity(1.))
            .hover(|d| d.bg(ui_style::command_hover_surface(&theme, false)))
            .child(ui_style::glyph(crate::ui_catalog::Glyph::Close, 9., theme.muted))
            .tooltip(move |_, cx| cx.new(|_| ui_style::Hint { text: hover_title.clone(), theme: hover_theme.clone() }).into())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |s, event: &ClickEvent, _, cx| {
                if event.standard_click() { click(s, cx); }
                cx.stop_propagation();
            })),
        (1u64 << 58) | pane.session, 1, fm_platform_windows::accessibility::Role::Button, tooltip,
        Some(semantic::Route::Button { key: "close-pane-segment", run: close_action }), None, frame,
    );
    let segment = base.relative().group("pane-segment")
        .child(div().absolute().right(px(3.)).top(px(3.5)).size(px(16.)).child(close))
        .on_mouse_down(MouseButton::Middle, cx.listener(move |s, _, _, cx| {
            close_segment(s, group, pane, cx);
            cx.stop_propagation();
        }));
    drag_handle(segment, drag, label, kind, theme)
}

fn close_segment(s: &mut Browser, group: u64, pane: Pane, cx: &mut Context<Browser>) {
    let Some((index, selected)) = slot(s, group, pane, cx) else { return; };
    if index != s.active && !s.activate_page_host(group, cx) { return; }
    close_pane(s, group, (selected != 0).then_some((pane.actor, pane.session)), false, cx);
}

pub(crate) enum PaneDrop {
    Local(Option<u64>),
    OtherWindow(WeakEntity<Browser>, Option<u64>, Option<f32>),
    Desktop(Option<crate::tab_detach::ScreenPoint>),
}

pub(crate) fn drop_in_native_target(drag: &PaneTitleDrag, target: PaneDrop, cx: &mut App) {
    let _ = drag.owner.update(cx, |s, cx| begin_detach(s, drag, target, cx));
}

pub(crate) fn drop_onto_tabs(
    s: &mut Browser, drag: &PaneTitleDrag, before: Option<u64>, cx: &mut Context<Browser>,
) {
    if drag.owner.entity_id() == cx.entity_id() {
        if begin_detach(s, drag, PaneDrop::Local(before), cx) { cx.stop_propagation(); }
        return;
    }
    if drag.handled.get() || !s.is_primary || s.session_closing.is_some()
        || s.approved_chrome.batch_closing_tabs || s.tabs.len() >= fm_settings::TAB_LIMIT
        || s.workspace.as_ref().is_some_and(|binding| binding.embedded.is_some() || !binding.ordinary_chrome)
    { return; }
    let drag = drag.clone();
    let destination = cx.weak_entity();
    cx.stop_propagation();
    cx.defer(move |cx| drop_in_native_target(&drag, PaneDrop::OtherWindow(destination, before, None), cx));
}

fn begin_detach(s: &Browser, drag: &PaneTitleDrag, target: PaneDrop, cx: &mut Context<Browser>) -> bool {
    if drag.handled.get() { return false; }
    let Some((index, slot)) = slot(s, drag.group, drag.pane, cx) else { return false };
    let panes = &s.tabs[index].panes;
    let Some(plan) = panes.committed_geometry().close_plan(slot) else { return false };
    let peer_slot = plan.promoted.unwrap_or(slot);
    let peer = panes.model.peers[peer_slot - 1].clone();
    let peer_id = peer.entity_id();
    let drag = drag.clone();
    drag.handled.set(true);
    cx.defer(move |cx| peer.update(cx, |peer, cx| {
        let _ = drag.owner.update(cx, |s, cx| detach(s, peer, peer_id, &drag, slot, target, cx));
    }));
    true
}

fn detach(
    s: &mut Browser, peer: &mut Browser, peer_id: EntityId, drag: &PaneTitleDrag, slot: usize,
    destination: PaneDrop, cx: &mut Context<Browser>,
) {
    let Some(index) = s.tabs.iter().position(|tab| tab.session.id == drag.group) else { return };
    let before = match &destination {
        PaneDrop::Local(before) => *before,
        PaneDrop::OtherWindow(window, before, _) => {
            let Some(target) = window.upgrade() else { return };
            if !transfer::locally_ready_to_close(target.read(cx))
                || before.is_some_and(|id| !target.read(cx).tabs.iter().any(|tab| tab.session.id == id))
            { return; }
            Some(drag.group)
        }
        PaneDrop::Desktop(_) => Some(drag.group),
    };
    let tab = &s.tabs[index];
    if tab.session.id != drag.group || s.session_closing.is_some()
        || s.approved_chrome.batch_closing_tabs || tab.pending_tab_admission.is_some()
        || before.is_some_and(|id| !s.tabs.iter().any(|tab| tab.session.id == id))
    {
        return;
    }
    let Some(plan) = tab.panes.committed_geometry().close_plan(slot) else { return };
    let peer_slot = plan.promoted.unwrap_or(slot);
    let peers = &tab.panes.model.peers;
    if peers.get(peer_slot - 1).is_none_or(|entity| entity.entity_id() != peer_id)
        || (slot != 0 && peer.tabs[peer.active].session.id != drag.pane.session)
    {
        return;
    }
    let promote = slot == 0;
    let surviving_group = saved_layout(&plan.geometry, peers.iter().enumerate()
        .filter(|(i, _)| *i + 1 != peer_slot).map(|(_, pane)| pane), cx);
    let former_tag = s.tag_result_scope();
    let incoming_tag = peer.tag_result_scope();
    let peer_count = peer.tabs.len();
    let peer_active = peer.tabs[peer.active].session.id;
    let lease_start = s.session_leases.len();
    let merge = PaneMerge { index, keep_primary: true, promote_incoming: promote, surviving_group };
    if let Err(error) = transfer::merge_tabs(peer, s, Some(merge), cx) {
        s.operation_error(error, cx);
        return;
    }
    super::super::pane_controls::cancel_resize(s, cx);
    let promoted = if promote {
        let mut panes = std::mem::take(&mut s.tabs[index].panes);
        panes.remove_peer(peer_slot, plan.geometry);
        panes.restore = None;
        panes.saved = None;
        panes.columns = Default::default();
        s.tabs[s.active].panes = panes;
        Some(peer_active)
    } else {
        s.tabs[index].panes.remove_peer(peer_slot, plan.geometry);
        None
    };

    let moved_tabs = if promote { index..index + 1 } else { index + 1..index + 1 + peer_count };
    let moved: Vec<_> = s.tabs.drain(moved_tabs).collect();
    // A drop on the source group places the extracted tab next to its group.
    let insert = if before == Some(drag.group) {
        index + if promote { peer_count } else { 1 }
    } else {
        before.and_then(|id| s.tabs.iter().position(|tab| tab.session.id == id)).unwrap_or(s.tabs.len())
    };
    s.tabs.splice(insert..insert, moved);

    // Keep a promoted tag view in its existing context. Other extractions select the moved tab.
    let active = promoted.filter(|_| incoming_tag.is_some()).unwrap_or(drag.pane.session);
    s.active = s.tabs.iter().position(|tab| tab.session.id == active).unwrap();
    s.resume_tab(s.active, cx);
    s.update_path(cx);
    s.sync_navigation_popups(cx);
    s.after_page_activation(cx);
    let tag_scope = if active == peer_active { incoming_tag } else { former_tag };
    if let Some(scope) = tag_scope { s.open_tag_pane(scope, cx); }
    s.restore_list_focus = s.tabs[s.active].kind.has_address();
    prepare(s, cx);
    s.persist_workspace(cx);
    let revision = s.preferences.read(cx).revision;
    for (_, published) in &mut s.session_leases[lease_start..] { *published = Some(revision); }
    s.accessibility_epoch += 1;
    record(serde_json::json!({"event":"tab_pane_detached","session":drag.pane.session,"group":drag.group,
        "slot":slot,"tab_count":s.tabs.len()}));
    cx.notify();
    if let Some(moved) = s.tabs.iter().position(|tab| tab.session.id == drag.pane.session) {
        match destination {
            PaneDrop::Local(_) => {}
            PaneDrop::OtherWindow(window, before, left) => {
                let captured = s.captured_tab_drag(moved, cx);
                transfer::join_dragged_tab(s, captured, window, before, left, cx);
            }
            PaneDrop::Desktop(point) => transfer::move_tab_at(s, drag.pane.session, point, cx),
        }
    }
}
