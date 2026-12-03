use super::{embedded, layout, move_layout_to_page, owner_session, set_active};
use crate::{
    Browser, TabKind, chrome_context::Menu, chrome_ui, semantic, ui_catalog::Glyph, ui_style,
};
use fm_contracts::{LocatedFile, SavedRoot};
use fm_platform_windows::accessibility::Role;
use fm_settings::{
    NavigationPoint, SavedPaneFolderSlot, SavedPaneFolderTab, SavedPaneFolderTabs, SavedTab,
    localization::tr,
};
use gpui::{prelude::*, *};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

pub(super) type Shared = Rc<RefCell<SavedPaneFolderTabs>>;
const STRIP_FOCUS: u64 = 64854;

#[derive(Clone, Default)]
pub(super) struct Strip {
    scroll: ScrollHandle,
    revealed: Rc<Cell<Option<u64>>>,
    width: Rc<Cell<Pixels>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Target {
    pub(crate) session: u64,
    pub(crate) slot: usize,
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
    Close(u64),
    Add { input: fm_application::input_path::Target, source: Option<OpenSource> },
}

fn capture(browser: &Browser, cx: &App) -> Option<(Target, Shared)> {
    capture_at(browser, browser.active, cx)
}

fn capture_at(browser: &Browser, index: usize, cx: &App) -> Option<(Target, Shared)> {
    if !browser.preferences.read(cx).prefs.workspace.advanced_tabs {
        return None;
    }
    let tab = browser.tabs.get(index)?;
    let (is_split, physical, tabs, session) = embedded(browser).map_or_else(
        || (tab.panes.model.geometry.layout.count() > 1, 0, tab.panes.folder_tabs.clone(), tab.session.id),
        |pane| (layout(browser, cx).count() > 1, pane.pane_index, pane.folder_tabs.clone(), owner_session(browser)),
    );
    if !is_split {
        return None;
    }
    let slot = tabs.borrow().physical_slots[physical];
    Some((Target { session, slot }, tabs))
}

pub(crate) fn folder_tab_navigation_pin(browser: &Browser, index: usize, cx: &App) -> Option<(Target, bool)> {
    let (target, tabs) = capture_at(browser, index, cx)?;
    let pinned = tabs.borrow().slots[target.slot].active_tab().is_some_and(|tab| tab.pinned);
    Some((target, pinned))
}

pub(crate) fn clicked_folder_tab_target(browser: &Browser, cx: &App) -> Option<Target> {
    if embedded(browser).is_some_and(|pane| !pane.is_presented()) {
        return None;
    }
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
    route(browser, target, Action::Add { input, source: Some(source) }, cx);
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
    if panes.restoring {
        return;
    }
    let visible = panes.model.geometry.layout.count() > 1
        && browser.preferences.read(cx).prefs.workspace.advanced_tabs;
    let entering = !panes.folder_tabs_visible.replace(visible);
    if !visible {
        return;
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

// A directory opened while the folder bar was hidden belongs after its saved tabs.
fn sync_slot(slot: &mut SavedPaneFolderSlot, current: Option<SavedTab>, entering: bool) {
    let changed_while_hidden = entering
        && slot
            .active_tab()
            .zip(current.as_ref())
            .is_some_and(|(active, current)| active.point.directory != current.directory);
    if changed_while_hidden {
        if let Some(current) = current {
            if let Some(id) = slot
                .tabs
                .iter()
                .find(|tab| tab.point.directory == current.directory)
                .map(|tab| tab.id)
            {
                slot.select(id);
                slot.refresh_active(&current);
            } else {
                slot.append(&current);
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

fn apply(
    browser: &mut Browser,
    sharing: &Shared,
    target: Target,
    action: Action,
    cx: &mut Context<Browser>,
) -> bool {
    let verified_open = match &action {
        Action::Add { source: Some(source), .. } => {
            if source.session != browser.tabs[browser.active].session.id
                || source.task.is_cancelled()
                || source.selection.is_cancelled()
                || clicked_folder_tab_target(browser, cx) != Some(target)
            {
                return false;
            }
            true
        }
        _ => false,
    };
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
        Action::Pin(id, pinned) => slot.set_pinned(id, pinned),
        Action::Close(id) => {
            let was_active = slot.active == Some(id);
            let changed = slot.close(id);
            if changed && was_active {
                destination = slot.active_tab().map(SavedPaneFolderTab::to_saved);
            }
            changed
        }
        Action::Add { input, .. } => {
            let folder = &input.directory;
            let options = crate::folder_view_memory::options(
                &browser.preferences.read(cx).prefs,
                Some(folder.path.as_path()),
            );
            let saved = SavedTab::from_point(NavigationPoint {
                directory: SavedRoot {
                    id: Some(folder.id),
                    path: folder.path.clone(),
                },
                options,
                scope: fm_settings::SearchScope::Directory,
                depth: 1,
                recursive: None,
                sleeping: false,
                view: None,
                unavailable: None,
            });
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
    };
    drop(tabs);
    if let Some(saved) = destination {
        // A verified open can replace a routine viewport snapshot. Other
        // in-flight work still blocks it.
        let ready = if verified_open {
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
        || !browser.preferences.read(cx).prefs.workspace.advanced_tabs
        || tab.panes.model.geometry.layout.count() < 2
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
    let changed = if let Some(peer) = peer {
        peer.update(cx, |peer, cx| apply(peer, &sharing, target, action, cx))
    } else {
        apply(browser, &sharing, target, action, cx)
    };
    if changed {
        set_active(browser, physical, cx);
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

fn pick(browser: &mut Browser, target: Target, cx: &mut Context<Browser>) {
    let prompt = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some(tr("选择分栏文件夹").into()),
    });
    let worker = cx.background_executor().clone();
    cx.spawn(async move |actor, cx| {
        let Ok(Ok(Some(mut paths))) = prompt.await else {
            return;
        };
        let Some(path) = paths.pop() else { return };
        let folder = worker
            .spawn(async move {
                fm_platform_windows::inspect(&path)
                    .ok()
                    .filter(|entry| entry.is_dir)
                    .map(|entry| entry.file)
            })
            .await;
        let _ = actor.update(cx, |actor, cx| {
            if let Some(folder) = folder {
                let input = fm_application::input_path::Target { directory: folder, selected: None };
                route(actor, target, Action::Add { input, source: None }, cx);
            } else {
                actor.operation_error(tr("无法访问所选文件夹").into(), cx);
            }
        });
    })
    .detach();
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
    let Some(pinned) = sharing.borrow().slots[target.slot]
        .tab(id)
        .map(|tab| tab.pinned)
    else {
        return;
    };
    let mut menu = Menu::default();
    menu.add(
        64850,
        tr("复制当前文件夹标签页"),
        Glyph::Copy.into(),
        true,
        move |s, cx| route(s, target, Action::Duplicate(Some(id)), cx),
    );
    menu.add(
        64851,
        tr(if pinned {
            "取消固定标签页"
        } else {
            "固定标签页"
        }),
        Glyph::Pin.into(),
        true,
        move |s, cx| route(s, target, Action::Pin(id, !pinned), cx),
    );
    menu.add(
        64852,
        tr("关闭分栏标签页"),
        Glyph::Close.into(),
        !pinned,
        move |s, cx| route(s, target, Action::Close(id), cx),
    );
    menu.open(browser, at, w, cx);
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

fn row_tab(
    browser: &Browser,
    target: Target,
    tab: &SavedPaneFolderTab,
    selected: bool,
    maximum_width: f32,
    scroll: ScrollHandle,
    strip_focus: &FocusHandle,
    w: &Window,
    cx: &mut Context<Browser>,
) -> AnyElement {
    let theme = browser.theme.read(cx).clone();
    let id = tab.id;
    let node = row_node(target.slot, id);
    let path = &tab.point.directory.path;
    let caption = crate::known_folder_labels::caption(path);
    let hint = path.to_string_lossy().into_owned();
    let hint_theme = theme.clone();
    let text_size = theme.details_font_size;
    let run = TextRun {
        len: caption.len(),
        font: ui_style::font(&theme),
        color: rgb(theme.text).into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let width = f32::from(
        w.text_system()
            .shape_line(caption.clone().into(), px(text_size), &[run], None)
            .width,
    );
    let icon = if tab.pinned {
        Glyph::Pin.into()
    } else {
        chrome_ui::Icon::File {
            name: "",
            directory: true,
        }
    };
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
    let visual = div()
        .id(("pane-folder-tab", id))
        .w(px((width + 26.).clamp(46., maximum_width)))
        .min_w_0()
        .h_full()
        .px(px(4.))
        .flex_none()
        .flex()
        .items_center()
        .gap(px(3.))
        .rounded(px(ui_style::CornerRadii::new(&theme).control))
        .when(selected, |d| {
            d.bg(ui_style::surface(&theme, theme.selected))
        })
        .hover(|d| d.bg(rgb(tint)))
        .cursor_pointer()
        .occlude()
        .track_focus(&focus)
        .tab_stop(true)
        .border_1()
        .border_color(transparent_black())
        .when(strip_selected, |d| d.border_color(rgb(theme.focus)))
        .focus(|d| d.border_color(rgb(theme.focus)))
        .child(icon.render(
            &theme,
            13.,
            if tab.pinned || selected {
                theme.accent
            } else {
                theme.muted
            },
        ))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(crate::ui_elided_label::label(
                    caption.clone(),
                    text_size,
                    crate::ui_elided_label::Elide::Middle,
                )),
        )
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

fn new_tab_button(browser: &Browser, target: Target, cx: &mut Context<Browser>) -> AnyElement {
    let theme = browser.theme.read(cx).clone();
    let hint_theme = theme.clone();
    let title = tr("新建分栏标签页");
    let id = 64853;
    let focus = browser.semantic_focus(id, cx);
    let key_focus = focus.clone();
    let button = div()
        .id("pane-folder-add")
        .w(px(22.))
        .h_full()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(ui_style::CornerRadii::new(&theme).control))
        .occlude()
        .cursor_pointer()
        .hover(|d| d.bg(rgb(theme.hover)))
        .track_focus(&focus)
        .tab_stop(true)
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
        .child(ui_style::glyph(Glyph::Add, 13., theme.text))
        .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
        .on_click(cx.listener(move |s, e: &ClickEvent, _, cx| {
            if !e.is_keyboard() && e.standard_click() {
                pick(s, target, cx);
            }
            cx.stop_propagation();
        }))
        .on_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
            if key_focus.is_focused(w)
                && !e.is_held
                && matches!(e.keystroke.key.as_str(), "enter" | "space")
            {
                pick(s, target, cx);
                cx.stop_propagation();
            }
        }));
    if let Some(frame) = &browser.accessibility_frame {
        let route = semantic::Route::Button {
            key: "pane-folder-add",
            run: Rc::new(move |s, cx| pick(s, target, cx)),
        };
        semantic::element(
            button,
            id,
            1,
            Role::Button,
            title,
            Some(route),
            Some(focus),
            frame,
        )
        .into_any_element()
    } else {
        button.into_any_element()
    }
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
    let pane_label = fm_settings::localization::format(
        "分栏 {} 标签页",
        &[("0", (target.slot + 1).to_string())],
    );
    let theme = browser.theme.read(cx).clone();
    let strip = embedded(browser).map_or_else(
        || browser.tabs[browser.active].panes.folder_strip.clone(),
        |pane| pane.folder_strip,
    );
    let prefix = slot.tabs.is_empty() || !current_folder;
    let active = slot.active.filter(|_| current_folder);
    if strip.revealed.replace(active) != active
        && let Some(index) = slot.tabs.iter().position(|tab| Some(tab.id) == active)
    {
        strip.scroll.scroll_to_item(index + usize::from(prefix));
    }
    let slots_to_show = slot.tabs.len().clamp(1, 4) as f32;
    let available = f32::from(strip.width.get());
    let maximum_width = if available > 0. {
        ((available - 8. - 2. * slots_to_show) / slots_to_show)
            .floor()
            .clamp(46., 118.)
    } else {
        94.
    };
    let viewport_scroll = strip.scroll.clone();
    let measured = strip.width.clone();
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
        .gap(px(2.))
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
    for tab in &slot.tabs {
        tabs = tabs.child(row_tab(
            browser,
            target,
            tab,
            current_folder && slot.active == Some(tab.id),
            maximum_width,
            strip.scroll.clone(),
            &strip_focus,
            w,
            cx,
        ));
    }
    drop(record);
    tabs = tabs.child(
        div()
            .id(("pane-folder-blank", target.slot))
            .flex_1()
            .min_w(px(8.))
            .h_full()
            .on_click(cx.listener(move |s, e: &ClickEvent, _, cx| {
                if !e.is_keyboard() && e.standard_click() && e.click_count() >= 2 {
                    route(s, target, Action::Duplicate(None), cx);
                    cx.stop_propagation();
                }
            })),
    );
    tabs = tabs.child(
        canvas(
            move |bounds, _, cx| {
                if measured.replace(bounds.size.width) != bounds.size.width {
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
    let title = div()
        .flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .gap(px(2.))
        .items_center()
        .child(tabs)
        .child(new_tab_button(browser, target, cx));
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
