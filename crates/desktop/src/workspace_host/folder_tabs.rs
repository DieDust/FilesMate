use super::{embedded, move_layout_to_page, owner_session, set_active};
use crate::{
    Browser, TabKind, chrome_context::Menu, chrome_ui, input, semantic, ui_catalog::Glyph, ui_style,
};
use fm_contracts::{LocatedFile, SavedRoot};
use fm_platform_windows::accessibility::Role;
use fm_settings::{
    NavigationPoint, SavedPaneFolderSlot, SavedPaneFolderTab, SavedPaneFolderTabs, SavedTab,
    localization::tr, pane_tab_title,
    same_pane_folder,
};
use gpui::{prelude::*, *};
use std::{cell::{Cell, RefCell}, rc::Rc};

#[path = "folder_tab_drag.rs"]
mod drag;

pub(super) type Shared = Rc<RefCell<SavedPaneFolderTabs>>;
const STRIP_FOCUS: u64 = 64854;
const NAME_INPUT: u64 = 64859;
const TAB_MIN_WIDTH: f32 = 46.;
const TAB_GAP: f32 = 2.;

#[derive(Clone, Default)]
pub(super) struct Strip {
    scroll: ScrollHandle,
    revealed: Rc<Cell<Option<(u64, usize)>>>,
    width: Rc<Cell<Pixels>>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    motion: crate::insertion_motion::Motion,
    rename: Rc<RefCell<Option<Rename>>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Target {
    pub(crate) session: u64,
    pub(crate) slot: usize,
}

#[derive(Clone)]
struct Rename {
    target: Target,
    id: u64,
    input: Entity<input::Input>,
}

#[derive(Clone)]
struct OpenSource {
    session: u64,
    task: fm_contracts::Cancel,
    selection: fm_contracts::Cancel,
}

#[derive(Clone)]
enum Action {
    Select(u64),
    Duplicate(Option<u64>),
    Pin(u64, bool),
    BeginRename(u64),
    Rename(u64, Option<String>),
    Close(u64),
    Reorder(u64, Option<u64>),
    Add { input: fm_application::input_path::Target, source: OpenSource },
    OpenDropped(Vec<LocatedFile>),
}

fn capture(browser: &Browser, cx: &App) -> Option<(Target, Shared)> {
    capture_at(browser, browser.active, cx)
}

pub(super) fn available(browser: &Browser, index: usize, cx: &App) -> bool {
    browser.is_primary && browser.preferences.read(cx).prefs.workspace.advanced_tabs
        && browser.tabs.get(index).is_some_and(|tab|
            tab.kind != TabKind::Settings && tab.pending_tab_admission.is_none())
}

fn capture_at(browser: &Browser, index: usize, cx: &App) -> Option<(Target, Shared)> {
    if !available(browser, index, cx) {
        return None;
    }
    let tab = browser.tabs.get(index)?;
    let (physical, tabs, session) = match embedded(browser) {
        Some(pane) if pane.is_presented() => (pane.pane_index, pane.folder_tabs, owner_session(browser)),
        Some(_) => return None,
        None => (0, tab.panes.folder_tabs.clone(), tab.session.id),
    };
    let slot = tabs.borrow().physical_slots[physical];
    Some((Target { session, slot }, tabs))
}

pub(crate) fn folder_tab_navigation_pin(browser: &Browser, index: usize, cx: &App) -> Option<(Target, bool)> {
    let (target, tabs) = capture_at(browser, index, cx)?;
    let pinned = tabs.borrow().slots[target.slot].active_tab().is_some_and(|tab| tab.pinned);
    Some((target, pinned))
}

pub(crate) fn clicked_folder_tab_target(browser: &Browser, cx: &App) -> Option<Target> {
    capture(browser, cx).map(|(target, _)| target)
}

pub(crate) fn open_verified_folder_tab(
    browser: &mut Browser,
    target: Target,
    input: fm_application::input_path::Target,
    cx: &mut Context<Browser>,
) {
    if clicked_folder_tab_target(browser, cx) != Some(target) {
        return;
    }
    let tab = &browser.tabs[browser.active];
    let source = OpenSource {
        session: tab.session.id,
        task: tab.task.clone(),
        selection: tab.source_intent.clone(),
    };
    route(browser, target, Action::Add { input, source }, cx);
}

pub(crate) fn open_dropped_folder_tabs(
    browser: &mut Browser, pane: Target, folders: Vec<LocatedFile>, cx: &mut Context<Browser>,
) {
    if clicked_folder_tab_target(browser, cx) == Some(pane) {
        route(browser, pane, Action::OpenDropped(folders), cx);
    }
}

fn strip(browser: &Browser) -> Strip {
    embedded(browser).map_or_else(
        || browser.tabs[browser.active].panes.folder_strip.clone(),
        |pane| pane.folder_strip,
    )
}

pub(super) fn at_position(browser: &Browser, position: Point<Pixels>, cx: &App) -> Option<Target> {
    let covered = |pane: &Browser| {
        let (target, _) = capture(pane, cx)?;
        let bounds = strip(pane).bounds.get();
        (bounds.size.width > px(0.) && bounds.size.height > px(0.) && bounds.contains(&position)).then_some(target)
    };
    covered(browser).or_else(|| browser.tabs[browser.active].panes.model.visible()
        .find_map(|peer| covered(peer.read(cx))))
}

pub(super) fn accept_reference(
    browser: &mut Browser, target: Target, drag: &crate::navigation::PinDrag, cx: &mut Context<Browser>,
) {
    use crate::host_collection::drag::DropDestination;
    let tab = &browser.tabs[browser.active];
    if tab.session.id != target.session { return; }
    let peer = {
        let tabs = tab.panes.folder_tabs.borrow();
        tabs.physical_slots.iter().take(tab.panes.model.geometry.layout.count())
            .position(|&slot| slot == target.slot)
            .and_then(|physical| physical.checked_sub(1))
            .and_then(|index| tab.panes.model.peers.get(index).cloned())
    };
    let receive = |pane: &mut Browser, cx: &mut Context<Browser>| {
        if clicked_folder_tab_target(pane, cx) == Some(target) {
            pane.receive_tab_reference(drag, DropDestination::PaneTabs(target), cx);
        }
    };
    if let Some(peer) = peer {
        peer.update(cx, receive);
    } else {
        receive(browser, cx);
    }
}

pub(super) fn strip_has_focus(browser: &Browser, w: &Window, cx: &App) -> bool {
    browser
        .accessibility_focus
        .borrow()
        .get(&STRIP_FOCUS)
        .is_some_and(|focus| focus.is_focused(w))
        && capture(browser, cx).is_some()
}

pub(super) fn sync(browser: &Browser, index: usize, cx: &App) {
    let panes = &browser.tabs[index].panes;
    if panes.restoring || embedded(browser).is_some() {
        return;
    }
    let count = panes.model.geometry.layout.count();
    // Leave dormant single-pane workspaces uninitialized until their first visit.
    let visible = available(browser, index, cx) && (index == browser.active || count > 1);
    let was_visible = panes.folder_tabs_visible.replace(visible);
    if !visible {
        return;
    }
    let entering = !was_visible;
    if entering {
        seed_pins(browser, index, count, cx);
    }
    let mut tabs = panes.folder_tabs.borrow_mut();
    let slots = tabs.physical_slots;
    sync_slot(
        &mut tabs.slots[slots[0]],
        browser.saved_folder_tab(index),
        entering,
    );
    for (physical, peer) in panes.model.visible().enumerate() {
        let peer = peer.read(cx);
        sync_slot(
            &mut tabs.slots[slots[physical + 1]],
            peer.saved_folder_tab(peer.active),
            entering,
        );
    }
}

pub(super) fn seed_pins(browser: &Browser, index: usize, visible: usize, cx: &App) {
    let panes = &browser.tabs[index].panes;
    let prefs = &browser.preferences.read(cx).prefs;
    if panes.restoring || !available(browser, index, cx) {
        return;
    }
    let mut tabs = panes.folder_tabs.borrow_mut();
    let physical_slots = tabs.physical_slots;
    if physical_slots[..visible].iter().all(|&logical| tabs.slots[logical].was_initialized()) {
        return;
    }
    let pins = prefs.navigation.pane_folder_pins();
    for &logical in &physical_slots[..visible] {
        let slot = &mut tabs.slots[logical];
        if slot.was_initialized() {
            continue;
        }
        for pin in pins.slot(logical) {
            let directory = &pin.directory;
            let saved = SavedTab::from_point(NavigationPoint {
                directory: directory.clone(),
                options: crate::folder_view_memory::options(prefs, Some(&directory.path)),
                scope: fm_settings::SearchScope::Directory,
                depth: 1,
                recursive: None,
                sleeping: false,
                view: None,
                unavailable: directory.id.is_none().then(|| tr("目录身份尚未确认，待重试").into()),
            });
            if let Some(id) = slot.append(&saved) {
                slot.set_pinned(id, true);
                slot.rename(id, pin.custom_title.clone());
            }
        }
        if let Some(id) = slot.tabs.first().map(|tab| tab.id) {
            slot.select(id);
        }
    }
}

// A directory opened while the folder bar was hidden belongs after its saved tabs.
fn sync_slot(slot: &mut SavedPaneFolderSlot, current: Option<SavedTab>, entering: bool) {
    let changed_while_hidden = entering
        && slot
            .active_tab()
            .zip(current.as_ref())
            .is_some_and(|(active, current)| !same_pane_folder(&active.point.directory, &current.directory));
    if changed_while_hidden {
        if let Some(current) = current {
            if let Some(id) = slot
                .tabs
                .iter()
                .find(|tab| same_pane_folder(&tab.point.directory, &current.directory))
                .map(|tab| tab.id)
            {
                slot.select(id);
                slot.refresh_active(&current);
            } else if slot.append(&current).is_none() {
                slot.active = None;
            }
        }
    } else {
        refresh(slot, current);
    }
}

fn refresh(slot: &mut SavedPaneFolderSlot, current: Option<SavedTab>) {
    let Some(current) = current else { return };
    if slot.was_initialized() {
        slot.refresh_active(&current);
    } else {
        slot.append(&current);
    }
}

pub(super) fn returning(
    browser: &Browser,
    index: usize,
    physical: usize,
    cx: &App,
) -> Option<SavedTab> {
    let panes = &browser.tabs[index].panes;
    if panes.restoring || !browser.preferences.read(cx).prefs.workspace.advanced_tabs {
        return None;
    }
    let tabs = panes.folder_tabs.borrow();
    tabs.slots[tabs.physical_slots[physical]]
        .active_tab()
        .map(SavedPaneFolderTab::to_saved)
}

pub(super) fn remember_opened(
    browser: &Browser,
    index: usize,
    physical: usize,
    actor: &Browser,
    cx: &App,
) {
    if !browser.preferences.read(cx).prefs.workspace.advanced_tabs {
        return;
    }
    let Some(current) = actor.saved_folder_tab(actor.active) else {
        return;
    };
    let mut tabs = browser.tabs[index].panes.folder_tabs.borrow_mut();
    let logical = tabs.physical_slots[physical];
    tabs.slots[logical].append(&current);
}

pub(super) fn restore_history(browser: &Browser, ordinary: &SavedTab, cx: &App) -> SavedTab {
    if !browser.preferences.read(cx).prefs.workspace.advanced_tabs {
        return ordinary.clone();
    }
    let Some(pane) = embedded(browser) else {
        return ordinary.clone();
    };
    let tabs = pane.folder_tabs.borrow();
    let active = tabs.slots[tabs.physical_slots[pane.pane_index]].active_tab();
    active
        .filter(|tab| tab.point.directory == ordinary.directory)
        .map(SavedPaneFolderTab::to_saved)
        .unwrap_or_else(|| ordinary.clone())
}

pub(super) fn navigate(
    browser: &mut Browser,
    index: usize,
    saved: SavedTab,
    cx: &mut Context<Browser>,
) {
    browser.tabs[index].back = saved
        .back
        .iter()
        .cloned()
        .map(SavedTab::from_point)
        .collect();
    browser.tabs[index].forward = saved
        .forward
        .iter()
        .cloned()
        .map(SavedTab::from_point)
        .collect();
    browser.navigate_configured(index, saved.directory.path.clone(), Some(saved), false, cx);
}

fn switch_folder(browser: &mut Browser, saved: SavedTab, cx: &mut Context<Browser>) -> bool {
    if browser.tabs[browser.active].kind != TabKind::Directory {
        if embedded(browser).is_some() {
            let index = browser
                .tabs
                .iter()
                .position(|tab| tab.kind == TabKind::Directory);
            let index = match index.or_else(|| {
                browser.open_address_directory(saved.directory.path.clone(), saved.directory.id, cx)
            }) {
                Some(index) => index,
                None => return false,
            };
            if !browser.activate_page_host(browser.tabs[index].session.id, cx) {
                return false;
            }
        } else {
            let from = browser.active;
            let returning = browser.tabs[from]
                .home_pane_return_session
                .and_then(|session| {
                    browser
                        .tabs
                        .iter()
                        .position(|tab| tab.session.id == session && tab.kind == TabKind::Directory)
                        .filter(|&to| super::can_move_layout_to_page(browser, from, to))
                });
            if let Some(to) = returning {
                if !browser.activate_page_host(browser.tabs[to].session.id, cx) {
                    return false;
                }
            } else {
                let index = match browser.add_tab_saved_expected(
                    saved.directory.path.clone(),
                    TabKind::Directory,
                    Some(&saved),
                    saved.directory.id,
                    cx,
                ) {
                    Ok(index) => index,
                    Err(error) => {
                        browser.operation_error(error, cx);
                        return false;
                    }
                };
                if !move_layout_to_page(browser, from, index, cx)
                    || !browser.activate_page_host(browser.tabs[index].session.id, cx)
                {
                    return false;
                }
            }
        }
    }
    browser.close_tag_page(cx);
    navigate(browser, browser.active, saved, cx);
    true
}

fn new_folder_tab(browser: &Browser, folder: &LocatedFile, cx: &App) -> SavedTab {
    let options = crate::folder_view_memory::options(
        &browser.preferences.read(cx).prefs,
        Some(folder.path.as_path()),
    );
    SavedTab::from_point(NavigationPoint {
        directory: SavedRoot { id: Some(folder.id), path: folder.path.clone() },
        options,
        scope: fm_settings::SearchScope::Directory,
        depth: 1,
        recursive: None,
        sleeping: false,
        view: None,
        unavailable: None,
    })
}

fn dropped_tabs(browser: &Browser, slot: &SavedPaneFolderSlot, folders: &[LocatedFile], cx: &App)
    -> Result<SavedPaneFolderSlot, String> {
    use crate::navigation_drop::{TabTarget, tab_plan};
    let existing: Vec<_> = slot.tabs.iter().map(|tab| (tab.id, tab.point.directory.located())).collect();
    let mut candidate = slot.clone();
    for item in tab_plan(folders, &existing)? {
        match item {
            TabTarget::Existing(id) => { candidate.select(id); }
            TabTarget::New(folder) => {
                candidate.append(&new_folder_tab(browser, &folder, cx))
                    .ok_or_else(|| tr("暂时无法修改设置").to_owned())?;
            }
        }
    }
    Ok(candidate)
}

fn apply(
    browser: &mut Browser,
    sharing: &Shared,
    target: Target,
    action: Action,
    cx: &mut Context<Browser>,
) -> bool {
    let verified_open = match &action {
        Action::Add { source, .. } => {
            if source.session != browser.tabs[browser.active].session.id
                || source.task.is_cancelled()
                || source.selection.is_cancelled()
                || clicked_folder_tab_target(browser, cx) != Some(target)
            {
                return false;
            }
            true
        }
        Action::OpenDropped(_) => {
            if clicked_folder_tab_target(browser, cx) != Some(target) {
                return false;
            }
            true
        }
        _ => false,
    };
    let replace_view_capture = verified_open || matches!(&action, Action::Select(_));
    let current = browser.saved_folder_tab(browser.active);
    let mut tabs = sharing.borrow_mut();
    let slot = &mut tabs.slots[target.slot];
    refresh(slot, current.clone());
    let previous = slot.clone();
    let mut destination = None;
    let mut reveal = None;
    let changed = match action {
        Action::Select(id) => {
            let select = slot.select(id);
            if select || current.is_none() {
                destination = slot.tab(id).map(SavedPaneFolderTab::to_saved);
            }
            select || destination.is_some()
        }
        Action::Duplicate(id) => {
            let source = match id {
                Some(id) if slot.active != Some(id) => {
                    slot.tab(id).map(SavedPaneFolderTab::to_saved)
                }
                _ => current.clone(),
            };
            if let Some(source) = source.filter(|source| slot.append(source).is_some()) {
                if current
                    .as_ref()
                    .is_none_or(|live| live.directory != source.directory)
                    || id.is_some()
                {
                    destination = Some(source);
                }
                true
            } else {
                false
            }
        }
        Action::Pin(id, pinned) => {
            let Some(tab) = slot.tab(id).filter(|tab| tab.pinned != pinned) else {
                return false;
            };
            let directory = tab.point.directory.clone();
            let other_pin = slot.tabs.iter().find(|other| {
                other.id != id && other.pinned && same_pane_folder(&other.point.directory, &directory)
            });
            let keep_pin = pinned || other_pin.is_some();
            let title = if pinned { tab.custom_title.clone() }
                else { other_pin.and_then(|other| other.custom_title.clone()) };
            let result = browser.preferences.update(cx, |state, cx| {
                let mut pins = state.prefs.navigation.pane_folder_pins();
                pins.set(target.slot, directory.clone(), keep_pin)?;
                if keep_pin {
                    pins.rename(target.slot, &directory, title)?;
                }
                state.change(|prefs| prefs.navigation.pane_folder_pins = Some(pins.clone()), cx);
                (state.prefs.navigation.pane_folder_pins.as_ref() == Some(&pins))
                    .then_some(())
                    .ok_or_else(|| tr("暂时无法修改设置").to_owned())
            });
            if let Err(error) = result {
                drop(tabs);
                browser.operation_error(error, cx);
                return false;
            }
            slot.set_pinned(id, pinned)
        }
        Action::BeginRename(id) => {
            if let Some(tab) = slot.tab(id).filter(|_| browser.preferences.read(cx).sidebar_writable()) {
                let caption = caption(tab);
                drop(tabs);
                begin_rename(browser, target, id, caption, cx);
            }
            return false;
        }
        Action::Rename(id, title) => {
            let Some(tab) = slot.tab(id).filter(|tab| tab.custom_title != title) else {
                return false;
            };
            if !browser.preferences.read(cx).sidebar_writable() {
                return false;
            }
            if tab.pinned {
                let directory = &tab.point.directory;
                let result = browser.preferences.update(cx, |state, cx| {
                    let mut pins = state.prefs.navigation.pane_folder_pins();
                    pins.set(target.slot, directory.clone(), true)?;
                    pins.rename(target.slot, directory, title.clone())?;
                    state.change(|prefs| prefs.navigation.pane_folder_pins = Some(pins.clone()), cx);
                    (state.prefs.navigation.pane_folder_pins.as_ref() == Some(&pins))
                        .then_some(())
                        .ok_or_else(|| tr("暂时无法修改设置").to_owned())
                });
                if let Err(error) = result {
                    drop(tabs);
                    browser.operation_error(error, cx);
                    return false;
                }
            }
            slot.rename(id, title)
        }
        Action::Close(id) => {
            let was_active = slot.active == Some(id);
            let changed = slot.close(id);
            if changed && was_active {
                destination = slot.active_tab().map(SavedPaneFolderTab::to_saved);
            }
            changed
        }
        Action::Reorder(id, destination) => {
            if !slot.reorder(id, destination) {
                return false;
            }
            if slot.tab(id).is_some_and(|tab| tab.pinned) {
                let mut pins = browser.preferences.read(cx).prefs.navigation.pane_folder_pins();
                let before = pins.clone();
                let ordered = slot.tabs.iter().take_while(|tab| tab.pinned)
                    .map(|tab| tab.point.directory.clone());
                pins.reorder_visible(target.slot, ordered);
                if pins != before {
                    let saved = browser.preferences.update(cx, |state, cx| {
                        state.change(|prefs| prefs.navigation.pane_folder_pins = Some(pins.clone()), cx);
                        state.prefs.navigation.pane_folder_pins.as_ref() == Some(&pins)
                    });
                    if !saved {
                        *slot = previous;
                        drop(tabs);
                        browser.operation_error(tr("暂时无法修改设置").into(), cx);
                        return false;
                    }
                }
            }
            true
        }
        Action::Add { input, .. } => {
            let saved = new_folder_tab(browser, &input.directory, cx);
            if slot.append(&saved).is_some() {
                destination = Some(saved);
                if input.selected.is_some() {
                    reveal = Some(input);
                }
                true
            } else {
                false
            }
        }
        Action::OpenDropped(folders) => match dropped_tabs(browser, slot, &folders, cx) {
            Ok(candidate) if candidate != *slot || current.is_none() => {
                destination = candidate.active_tab().map(SavedPaneFolderTab::to_saved);
                *slot = candidate;
                destination.is_some()
            }
            Ok(_) => false,
            Err(error) => {
                drop(tabs);
                browser.navigation_drop_notice(error, cx);
                return false;
            }
        },
    };
    drop(tabs);
    if let Some(saved) = destination {
        // Selecting a saved folder can supersede pending viewport readback.
        // The slot already retains the last completed snapshot for that folder.
        let ready = if replace_view_capture {
            super::super::transfer::locally_ready_to_close(browser)
        } else {
            super::super::transfer::locally_idle(browser)
        };
        if !ready || !switch_folder(browser, saved, cx) {
            sharing.borrow_mut().slots[target.slot] = previous;
            return false;
        }
        if let Some(input) = reveal {
            browser.restore_admitted_input(browser.active, input);
        }
    }
    if changed {
        browser.accessibility_epoch += 1;
        cx.notify();
    }
    changed
}

fn run_owner(browser: &mut Browser, target: Target, action: Action, cx: &mut Context<Browser>) {
    let tab = &browser.tabs[browser.active];
    if tab.session.id != target.session
        || browser.session_closing.is_some()
        || browser.approved_chrome.batch_closing_tabs
        || !available(browser, browser.active, cx)
    {
        return;
    }
    let sharing = tab.panes.folder_tabs.clone();
    let physical = sharing
        .borrow()
        .physical_slots
        .iter()
        .position(|slot| *slot == target.slot);
    let Some(physical) = physical.filter(|&i| i < tab.panes.model.geometry.layout.count()) else {
        return;
    };
    let peer = physical
        .checked_sub(1)
        .and_then(|i| tab.panes.model.peers.get(i).cloned());
    let stays_in_pane = matches!(&action, Action::Reorder(..) | Action::Rename(..));
    let changed = if let Some(peer) = peer {
        peer.update(cx, |peer, cx| apply(peer, &sharing, target, action, cx))
    } else {
        apply(browser, &sharing, target, action, cx)
    };
    if changed {
        if stays_in_pane {
            browser.accessibility_epoch += 1;
            cx.notify();
        } else {
            set_active(browser, physical, cx);
        }
        browser.persist_workspace(cx);
    }
}

fn route(browser: &mut Browser, target: Target, action: Action, cx: &mut Context<Browser>) {
    if let Some(pane) = embedded(browser) {
        let owner = pane.owner.borrow().as_ref().map(|(owner, _)| owner.clone());
        if let Some(owner) = owner {
            cx.defer(move |cx| {
                let _ = owner.update(cx, |s, cx| run_owner(s, target, action, cx));
            });
        }
    } else {
        run_owner(browser, target, action, cx);
    }
}

fn focus_after_render(browser: &mut Browser, focus: FocusHandle, cx: &mut Context<Browser>) {
    browser.restore_list_focus = false;
    if let Some(handle) = browser.session_window {
        cx.defer(move |cx| {
            let _ = cx.update_window(handle, |_, window, _| {
                window.on_next_frame(move |window, _| window.focus(&focus));
            });
        });
    }
}

fn begin_rename(browser: &mut Browser, target: Target, id: u64, caption: String, cx: &mut Context<Browser>) {
    let input = cx.new(|cx| {
        let mut field = input::Input::new(tr("workspace.pane_tab.title"), browser.theme.clone(), cx);
        field.role = input::InputRole::InlineName;
        field.inline_name_size = Some(browser.theme.read(cx).details_font_size);
        field.buffer.text = caption;
        field.select_all();
        field
    });
    cx.subscribe(&input, |s, input, _: &input::Submitted, cx| finish_rename(s, input.entity_id(), true, cx)).detach();
    cx.subscribe(&input, |s, input, _: &input::Cancelled, cx| finish_rename(s, input.entity_id(), false, cx)).detach();
    cx.observe(&input, |_, _, cx| cx.notify()).detach();
    let focus = input.read(cx).focus.clone();
    strip(browser).rename.replace(Some(Rename { target, id, input }));
    focus_after_render(browser, focus, cx);
    cx.notify();
}

fn finish_rename(browser: &mut Browser, input_id: EntityId, save: bool, cx: &mut Context<Browser>) {
    let Some((target, sharing)) = capture(browser, cx) else { return };
    let strip = strip(browser);
    let Some(edit) = strip.rename.borrow().clone()
        .filter(|edit| edit.target == target && edit.input.entity_id() == input_id)
    else { return };
    let title = if save {
        let original = sharing.borrow().slots[target.slot].tab(edit.id)
            .map(|tab| crate::known_folder_labels::caption(&tab.point.directory.path));
        let name = edit.input.read(cx).buffer.text.clone();
        match pane_tab_title(&name) {
            Ok(title) => title.filter(|title| Some(title) != original.as_ref()),
            Err(error) => {
                edit.input.update(cx, |field, cx| {
                    field.validation_error = Some((name, error.into()));
                    cx.notify();
                });
                focus_after_render(browser, edit.input.read(cx).focus.clone(), cx);
                return;
            }
        }
    } else {
        None
    };
    strip.rename.take();
    if save {
        route(browser, target, Action::Rename(edit.id, title), cx);
    }
    let focus = browser.semantic_focus(STRIP_FOCUS, cx);
    focus_after_render(browser, focus, cx);
    cx.notify();
}

fn tab_context(
    browser: &mut Browser,
    target: Target,
    id: u64,
    at: Point<Pixels>,
    w: &mut Window,
    cx: &mut Context<Browser>,
) {
    let Some((_, sharing)) = capture(browser, cx) else {
        return;
    };
    let record = sharing.borrow();
    let slot = &record.slots[target.slot];
    let Some(pinned) = slot.tab(id).map(|tab| tab.pinned) else { return; };
    let left = shift_target(slot, id, -1);
    let right = shift_target(slot, id, 1);
    drop(record);
    let mut menu = Menu::default();
    menu.add(
        64850,
        tr("复制当前文件夹标签页"),
        Glyph::Copy.into(),
        true,
        move |s, cx| route(s, target, Action::Duplicate(Some(id)), cx),
    );
    menu.add(
        64858,
        tr("workspace.pane_tab.rename"),
        Glyph::Rename.into(),
        browser.preferences.read(cx).sidebar_writable(),
        move |s, cx| route(s, target, Action::BeginRename(id), cx),
    );
    menu.add(
        64851,
        tr(if pinned {
            "取消固定标签页"
        } else {
            "固定标签页"
        }),
        Glyph::Pin.into(),
        browser.preferences.read(cx).sidebar_writable(),
        move |s, cx| route(s, target, Action::Pin(id, !pinned), cx),
    );
    menu.add(
        64852,
        tr("关闭分栏标签页"),
        Glyph::Close.into(),
        !pinned,
        move |s, cx| route(s, target, Action::Close(id), cx),
    );
    menu.separator();
    for (node, label, glyph, destination) in [
        (64856, "标签左移", Glyph::Back, left),
        (64857, "标签右移", Glyph::Forward, right),
    ] {
        menu.add(node, tr(label), glyph.into(), destination.is_some(), move |s, cx| {
            if let Some(destination) = destination {
                route(s, target, Action::Reorder(id, Some(destination)), cx);
            }
        });
    }
    menu.open(browser, at, w, cx);
}

fn shift_target(slot: &SavedPaneFolderSlot, id: u64, step: isize) -> Option<u64> {
    let index = slot.tabs.iter().position(|tab| tab.id == id)?;
    let next = slot.tabs.get(index.checked_add_signed(step)?)?.id;
    slot.reorder_indices(id, Some(next)).map(|_| next)
}

fn focused_shift(browser: &Browser, step: isize, window: &Window, cx: &App)
    -> Option<(Target, Option<(u64, u64)>)> {
    let (target, sharing) = capture(browser, cx)?;
    let sharing = sharing.borrow();
    let slot = &sharing.slots[target.slot];
    let focus = browser.accessibility_focus.borrow();
    let focused = |node| focus.get(&node).is_some_and(|focus| focus.is_focused(window));
    let tab = slot.tabs.iter().find(|tab| focused(row_node(target.slot, tab.id)));
    if tab.is_none() && !focused(STRIP_FOCUS) {
        return None;
    }
    let shift = tab.map(|tab| tab.id).or(slot.active)
        .and_then(|id| shift_target(slot, id, step).map(|next| (id, next)));
    Some((target, shift))
}

pub(crate) fn shift_focused(browser: &mut Browser, right: bool, window: &Window, cx: &mut Context<Browser>) -> bool {
    let step = if right { 1 } else { -1 };
    let request = focused_shift(browser, step, window, cx).or_else(|| {
        browser.tabs[browser.active].panes.model.visible()
            .find_map(|peer| focused_shift(peer.read(cx), step, window, cx))
    });
    let Some((target, shift)) = request else { return false; };
    if let Some((id, destination)) = shift {
        route(browser, target, Action::Reorder(id, Some(destination)), cx);
    }
    true
}

fn row_node(slot: usize, id: u64) -> u64 {
    1u64 << 45 | (id & 0xfffffff) << 4 | slot as u64
}

fn focus_neighbour(
    browser: &mut Browser,
    target: Target,
    id: u64,
    step: isize,
    strip_focus: &FocusHandle,
    w: &mut Window,
    cx: &mut Context<Browser>,
) {
    let Some((_, sharing)) = capture(browser, cx) else {
        return;
    };
    let tabs = sharing.borrow();
    let records = &tabs.slots[target.slot].tabs;
    let Some(index) = records.iter().position(|tab| tab.id == id) else {
        return;
    };
    let Some(next) = index
        .checked_add_signed(step)
        .and_then(|index| records.get(index))
    else {
        return;
    };
    let next = next.id;
    drop(tabs);
    if next != id {
        route(browser, target, Action::Select(next), cx);
        browser.restore_list_focus = false;
        // The next tab can be clipped in the current frame. Keep focus on the
        // strip while layout brings that tab into view.
        w.focus(strip_focus);
    }
}

fn scroll_folder_tabs(
    scroll: &ScrollHandle,
    event: &ScrollWheelEvent,
    w: &mut Window,
    cx: &mut App,
) {
    let max = scroll.max_offset().width;
    if max <= px(0.) {
        return;
    }
    let delta = event.delta.pixel_delta(px(30.));
    let horizontal = if delta.x != px(0.) { delta.x } else { delta.y };
    if horizontal == px(0.) {
        return;
    }
    let offset = scroll.offset();
    let next = (offset.x + horizontal).clamp(-max, px(0.));
    if next != offset.x {
        scroll.set_offset(point(next, offset.y));
        w.refresh();
    }
    cx.stop_propagation();
}

fn maximum_tab_width(available: f32, count: usize) -> f32 {
    if available <= 0. {
        return 168.;
    }
    let available = (available - 8.).max(TAB_MIN_WIDTH);
    let visible = count.clamp(1, 3) as f32;
    let share = (available - TAB_GAP * (visible - 1.)) / visible;
    available.min(share.floor().max(104.))
}

struct TabTitle {
    caption: String,
    display: String,
    width: f32,
}

fn caption(tab: &SavedPaneFolderTab) -> String {
    tab.custom_title.clone()
        .unwrap_or_else(|| crate::known_folder_labels::caption(&tab.point.directory.path))
}

fn tab_title(tab: &SavedPaneFolderTab, maximum_width: f32, limit: Option<u8>,
    theme: &fm_contracts::ThemeSnapshot, window: &Window) -> TabTitle
{
    let caption = caption(tab);
    let display = crate::ui_elided_label::limit_tab_title(&caption, limit).into_owned();
    let width = crate::ui_elided_label::tab_title_width(
        &display, theme.details_font_size, ui_style::font(theme), rgb(theme.text).into(), window,
    );
    let width = (width.ceil() + 31.).clamp(TAB_MIN_WIDTH, maximum_width);
    TabTitle { caption, display, width }
}

fn tab_face(theme: &fm_contracts::ThemeSnapshot, pinned: bool, selected: bool, title: String) -> Div {
    let icon: chrome_ui::Icon = if pinned { Glyph::Pin.into() }
        else { chrome_ui::Icon::File { name: "", directory: true } };
    div().min_w_0().px(px(5.)).flex_none().flex().items_center().gap(px(3.))
        .font(ui_style::font(theme))
        .rounded(px(ui_style::CornerRadii::new(theme).control.max(5.)))
        .border_1().border_color(transparent_black())
        .when(selected, |d| d.bg(ui_style::surface(theme, theme.selected)))
        .child(icon.render(theme, 14., if pinned || selected { theme.accent } else { theme.muted }).flex_none())
        .child(div().flex_1().min_w_0().child(crate::ui_elided_label::label(
            title, theme.details_font_size, crate::ui_elided_label::Elide::Tail,
        )))
}

fn row_tab(
    browser: &Browser,
    target: Target,
    tab: &SavedPaneFolderTab,
    selected: bool,
    title: TabTitle,
    strip: &Strip,
    draggable: bool,
    strip_focus: &FocusHandle,
    w: &Window,
    cx: &mut Context<Browser>,
) -> AnyElement {
    let theme = browser.theme.read(cx).clone();
    let id = tab.id;
    let node = row_node(target.slot, id);
    let path = &tab.point.directory.path;
    let TabTitle { caption, display, width } = title;
    let hint = if tab.custom_title.is_some() {
        format!("{}\n{}", caption, path.display())
    } else {
        path.to_string_lossy().into_owned()
    };
    let hint_theme = theme.clone();
    let focus = browser.semantic_focus(node, cx);
    let row_focus = focus.clone();
    let pointer_focus = strip_focus.clone();
    let keyboard_focus = strip_focus.clone();
    let strip_selected = selected && strip_focus.is_focused(w);
    let tint = if selected {
        theme.selected
    } else {
        theme.hover
    };
    let lifted = strip.motion.borrow().source_lifted(2, id);
    let scroll = strip.scroll.clone();
    let preview = drag::Preview { title: display.clone(), pinned: tab.pinned, width, theme: theme.clone() };
    let visual = tab_face(&theme, tab.pinned, selected, display)
        .id(("pane-folder-tab", id))
        .w(px(width))
        .h_full()
        .when(lifted, |d| d.opacity(0.))
        .hover(|d| d.bg(rgb(tint)))
        .cursor_pointer()
        .track_focus(&focus)
        .tab_stop(true)
        .when(strip_selected, |d| d.border_color(rgb(theme.focus)))
        .focus(|d| d.border_color(rgb(theme.focus)))
        .when(draggable, |face| drag::source(face, cx.entity_id(), target, id, preview))
        .tooltip(move |_, cx| {
            cx.new(|_| ui_style::Hint {
                text: hint.clone(),
                theme: hint_theme.clone(),
            })
            .into()
        })
        .on_scroll_wheel(move |event, w, cx| scroll_folder_tabs(&scroll, event, w, cx))
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .on_mouse_down(
            MouseButton::Middle,
            cx.listener(move |s, _, _, cx| {
                route(s, target, Action::Close(id), cx);
                cx.stop_propagation();
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |s, event: &MouseDownEvent, w, cx| {
                tab_context(s, target, id, event.position, w, cx);
                cx.stop_propagation();
            }),
        )
        .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
            if !e.is_keyboard() && e.standard_click() {
                if e.click_count() >= 2 {
                    route(s, target, Action::Close(id), cx);
                } else {
                    route(s, target, Action::Select(id), cx);
                    s.restore_list_focus = false;
                    w.focus(&pointer_focus);
                }
            }
            cx.stop_propagation();
        }))
        .on_key_down(cx.listener(move |s, event: &KeyDownEvent, w, cx| {
            if !row_focus.is_focused(w) || event.keystroke.modifiers.modified() {
                return;
            }
            let key = event.keystroke.key.as_str();
            if let Some(step) = crate::tab_interaction::policy::keyboard_tab_direction(key) {
                focus_neighbour(s, target, id, step, &keyboard_focus, w, cx);
                cx.stop_propagation();
            } else if !event.is_held && matches!(key, "enter" | "space") {
                route(s, target, Action::Select(id), cx);
                cx.stop_propagation();
            }
        }));
    if let Some(frame) = &browser.accessibility_frame {
        semantic::element(
            visual,
            node,
            1,
            Role::Tab,
            caption,
            Some(semantic::Route::Button {
                key: "pane-folder-tab",
                run: Rc::new(move |s, cx| route(s, target, Action::Select(id), cx)),
            }),
            Some(focus),
            frame,
        )
        .selected(selected)
        .into_any_element()
    } else {
        visual.into_any_element()
    }
}

fn duplicate_tab_button(
    browser: &Browser,
    target: Target,
    enabled: bool,
    cx: &mut Context<Browser>,
) -> AnyElement {
    let theme = browser.theme.read(cx).clone();
    let hint_theme = theme.clone();
    let title = tr("复制当前文件夹标签页");
    let id = 64853;
    let focus = browser.semantic_focus(id, cx);
    let key_focus = focus.clone();
    let button = browser.tab_folder_drop_target(div()
        .id("pane-folder-add")
        .w(px(22.))
        .h_full()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(ui_style::CornerRadii::new(&theme).control))
        .occlude()
        .when(enabled, |d| d.cursor_pointer().hover(|d| d.bg(rgb(theme.hover))))
        .track_focus(&focus)
        .tab_stop(enabled)
        .border_1()
        .border_color(transparent_black())
        .focus(|d| d.border_color(rgb(theme.focus)))
        .tooltip(move |_, cx| {
            cx.new(|_| ui_style::Hint {
                text: title.to_owned(),
                theme: hint_theme.clone(),
            })
            .into()
        })
        .child(ui_style::glyph(Glyph::Add, 13., if enabled { theme.text } else { theme.muted }))
        .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
        .on_click(cx.listener(move |s, e: &ClickEvent, _, cx| {
            if enabled && !e.is_keyboard() && e.standard_click() {
                route(s, target, Action::Duplicate(None), cx);
            }
            cx.stop_propagation();
        }))
        .on_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
            if enabled && key_focus.is_focused(w)
                && !e.is_held
                && matches!(e.keystroke.key.as_str(), "enter" | "space")
            {
                route(s, target, Action::Duplicate(None), cx);
                cx.stop_propagation();
            }
        })), Some(target), cx);
    if let Some(frame) = &browser.accessibility_frame {
        let command = enabled.then(|| semantic::Route::Button {
            key: "pane-folder-add",
            run: Rc::new(move |s, cx| route(s, target, Action::Duplicate(None), cx)),
        });
        semantic::element(
            button,
            id,
            1,
            Role::Button,
            title,
            command,
            Some(focus),
            frame,
        )
        .disabled(!enabled)
        .into_any_element()
    } else {
        button.into_any_element()
    }
}

fn rename_controls(browser: &Browser, edit: &Rename, cx: &mut Context<Browser>) -> AnyElement {
    let field = edit.input.read(cx);
    let field_view = if let Some(frame) = &browser.accessibility_frame {
        semantic::element(edit.input.clone(), NAME_INPUT, 1, Role::TextInput,
            tr("workspace.pane_tab.title"), Some(semantic::Route::InputEntity(edit.input.clone())),
            Some(field.focus.clone()), frame)
            .value(field.buffer.text.clone())
            .into_any_element()
    } else { edit.input.clone().into_any_element() };
    let mut row = div().size_full().min_w_0().flex().items_center().gap(px(4.))
        .child(div().flex_1().min_w_0().child(field_view));
    let theme = browser.theme.read(cx);
    let (radius, text, hover) = (ui_style::CornerRadii::new(theme).control, theme.text, theme.hover);
    let input_id = edit.input.entity_id();
    for (node, key, label, glyph, save) in [
        (64860, "pane-folder-name-save", tr("保存名称"), Glyph::Check, true),
        (64861, "pane-folder-name-cancel", tr("取消"), Glyph::Close, false),
    ] {
        let focus = browser.semantic_focus(node, cx);
        let key_focus = focus.clone();
        let button = div().id(key).w(px(24.)).h_full().flex_none().flex().items_center()
            .justify_center().rounded(px(radius)).hover(|d| d.bg(rgb(hover)))
            .cursor_pointer().track_focus(&focus).tab_stop(true)
            .child(ui_style::glyph(glyph, 13., text))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click(cx.listener(move |s, e: &ClickEvent, _, cx| {
                if !e.is_keyboard() && e.standard_click() { finish_rename(s, input_id, save, cx); }
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
                if key_focus.is_focused(w) && !e.is_held && matches!(e.keystroke.key.as_str(), "enter" | "space") {
                    finish_rename(s, input_id, save, cx);
                    cx.stop_propagation();
                }
            }));
        row = if let Some(frame) = &browser.accessibility_frame {
            row.child(semantic::element(button, node, 1, Role::Button, label,
                Some(semantic::Route::Button { key, run: Rc::new(move |s, cx| finish_rename(s, input_id, save, cx)) }),
                Some(focus), frame))
        } else { row.child(button) };
    }
    row.into_any_element()
}

pub(super) fn controls(
    browser: &Browser,
    fallback: &str,
    w: &Window,
    cx: &mut Context<Browser>,
) -> Option<AnyElement> {
    let (target, sharing) = capture(browser, cx)?;
    let record = sharing.borrow();
    let slot = &record.slots[target.slot];
    let current_folder = browser.tabs[browser.active].kind == TabKind::Directory;
    let can_duplicate = current_folder && slot.tabs.len() < fm_settings::TAB_LIMIT;
    let pane_label = fm_settings::localization::format(
        "分栏 {} 标签页",
        &[("0", (target.slot + 1).to_string())],
    );
    let theme = browser.theme.read(cx).clone();
    let strip = strip(browser);
    if let Some(edit) = strip.rename.borrow().as_ref()
        .filter(|edit| edit.target == target && slot.tab(edit.id).is_some())
    {
        strip.bounds.set(Bounds::default());
        return Some(rename_controls(browser, edit, cx));
    }
    let prefix = slot.active.is_none() || !current_folder;
    let active = slot.active.filter(|_| current_folder);
    let reveal = active.and_then(|id| slot.tabs.iter().position(|tab| tab.id == id)
        .map(|index| (id, index + usize::from(prefix))));
    if strip.revealed.replace(reveal) != reveal && let Some((_, index)) = reveal {
        strip.scroll.scroll_to_item(index);
    }
    let maximum_width = maximum_tab_width(f32::from(strip.width.get()), slot.tabs.len());
    let title_limit = browser.preferences.read(cx).prefs.workspace.pane_tab_title_limit;
    let titles: Vec<_> = slot.tabs.iter().map(|tab| tab_title(tab, maximum_width, title_limit, &theme, w)).collect();
    let pitches: Vec<_> = slot.tabs.iter().zip(&titles).map(|(tab, title)| (tab.id, title.width + TAB_GAP))
        .chain([(0, 0.)]).collect();
    {
        let mut motion = strip.motion.borrow_mut();
        let now = std::time::Instant::now();
        if !cx.has_active_drag() || !w.is_window_active() {
            motion.cancel(now);
        }
        motion.begin_tabs_with_widths(&pitches, now);
    }
    let pinned = slot.tabs.iter().take_while(|tab| tab.pinned).count();
    let ordinary = slot.tabs.len() - pinned;
    let viewport_scroll = strip.scroll.clone();
    let measured = strip.width.clone();
    let revealed = strip.revealed.clone();
    let owner = cx.weak_entity();
    let strip_focus = browser.semantic_focus(STRIP_FOCUS, cx);
    let keyboard_focus = strip_focus.clone();
    let mut tabs = div()
        .id(("pane-folder-tabs", target.slot))
        .relative()
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .items_center()
        .gap(px(TAB_GAP))
        .overflow_x_scroll()
        .track_scroll(&strip.scroll)
        .track_focus(&strip_focus)
        .on_scroll_wheel(move |event, w, cx| scroll_folder_tabs(&viewport_scroll, event, w, cx))
        .on_key_down(cx.listener(move |s, event: &KeyDownEvent, w, cx| {
            if !keyboard_focus.is_focused(w) || event.keystroke.modifiers.modified() {
                return;
            }
            if let (Some(id), Some(step)) = (
                active,
                crate::tab_interaction::policy::keyboard_tab_direction(&event.keystroke.key),
            ) {
                focus_neighbour(s, target, id, step, &keyboard_focus, w, cx);
                cx.stop_propagation();
            }
        }));
    if prefix {
        tabs = tabs.child(
            div()
                .max_w(px(105.))
                .px(px(3.))
                .truncate()
                .text_size(px(theme.details_font_size))
                .text_color(rgb(theme.muted))
                .child(fallback.to_owned()),
        );
    }
    for (tab, title) in slot.tabs.iter().zip(titles) {
        let item = row_tab(
            browser,
            target,
            tab,
            current_folder && slot.active == Some(tab.id),
            title,
            &strip,
            if tab.pinned { pinned > 1 } else { ordinary > 1 },
            &strip_focus,
            w,
            cx,
        );
        tabs = tabs.child(drag::destination(item, Some(tab.id), target, &sharing, &strip, &theme, w, cx));
    }
    drop(record);
    let blank = browser.tab_folder_drop_target(div().id(("pane-folder-blank", target.slot)).w_full().h_full()
        .on_click(cx.listener(move |s, e: &ClickEvent, _, cx| {
            if !e.is_keyboard() && e.standard_click() && e.click_count() >= 2 {
                route(s, target, Action::Duplicate(None), cx);
                cx.stop_propagation();
            }
        })), Some(target), cx).into_any_element();
    tabs = tabs.child(drag::destination(blank, None, target, &sharing, &strip, &theme, w, cx).min_w(px(8.)));
    tabs = tabs.child(
        canvas(
            move |bounds, _, cx| {
                if measured.replace(bounds.size.width) != bounds.size.width {
                    revealed.set(None);
                    let owner = owner.clone();
                    cx.defer(move |cx| {
                        let _ = owner.update(cx, |_, cx| cx.notify());
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full(),
    );
    let drop_bounds = strip.bounds.clone();
    let title = div()
        .relative()
        .flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .gap(px(2.))
        .items_center()
        .child(tabs)
        .child(duplicate_tab_button(browser, target, can_duplicate, cx))
        .child(canvas(move |bounds, _, _| drop_bounds.set(bounds),
            |_, _, _, _| {}).absolute().top_0().left_0().size_full());
    if let Some(frame) = &browser.accessibility_frame {
        Some(
            semantic::element(
                title,
                64855,
                1,
                Role::Group,
                pane_label,
                None,
                Some(strip_focus),
                frame,
            )
            .into_any_element(),
        )
    } else {
        Some(title.into_any_element())
    }
}
