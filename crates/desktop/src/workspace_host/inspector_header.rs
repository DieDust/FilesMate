//! Compact file actions for the Inspector header and its reader menus.
use crate::{Browser, CommandOrigin, SystemCommand, chrome_ui::model::{Item, Model},
    preview_window::{self, PaneMode}, semantic, ui_catalog::Glyph, ui_style};
use fm_contracts::{LocatedFile, ThemeSnapshot};
use fm_platform_windows::accessibility::Role;
use fm_settings::localization::tr;
use gpui::{prelude::*, *};
use std::{cell::Cell, collections::BTreeMap, rc::Rc};

const MORE: u64 = 54_070;
const RETURN: u64 = 54_071;
const INFORMATION: u64 = 54_072;
const OPEN: u64 = 54_073;
const QUICK_PREVIEW: u64 = 54_074;
const WRAP: u64 = 54_075;

fn owns_file(host: &Browser, session: u64, file: &LocatedFile) -> bool {
    super::show(host) && host.tabs.get(host.active).is_some_and(|tab| {
        tab.session.id == session && !tab.unavailable && tab.navigation_frame.is_none()
            && tab.primary.as_ref().is_some_and(|(_, current)| current == file)
    })
}

pub(in crate::workspace_host) fn append_file_actions(
    menu: &mut Model, commands: &mut BTreeMap<u64, semantic::Command>,
    session: u64, file: &LocatedFile, mode: PaneMode, allow_standalone: bool,
) {
    if !menu.items.is_empty() { menu.items.push(Item::separator()); }
    if mode == PaneMode::Preview {
        menu.items.push(Item::command(INFORMATION, tr("信息")));
        let file = file.clone();
        commands.insert(INFORMATION, Rc::new(move |host, cx| {
            if owns_file(host, session, &file) {
                host.change_preview_mode(PaneMode::Information, cx);
            }
        }));
    }
    if allow_standalone {
        menu.items.push(Item::command(OPEN, tr("preview.unavailable.open")));
        let open = file.clone();
        commands.insert(OPEN, Rc::new(move |host, cx| {
            if owns_file(host, session, &open)
                && let Some((row, _)) = host.tabs[host.active].primary.as_ref()
            {
                host.system_command(SystemCommand::Open, CommandOrigin::Toolbar, Some(*row), cx);
            }
        }));
        menu.items.push(Item::command(QUICK_PREVIEW, tr("预览")).shortcut("Space"));
        let file = file.clone();
        commands.insert(QUICK_PREVIEW, Rc::new(move |host, cx| {
            if owns_file(host, session, &file) { host.preview_popup(cx); }
        }));
    }
}

fn button(
    id: u64, glyph: Glyph, label: &str, focus: FocusHandle, run: semantic::Command,
    anchor: Option<Rc<Cell<Option<Bounds<Pixels>>>>>, theme: &ThemeSnapshot,
    frame: &semantic::Frame, cx: &mut Context<Browser>,
) -> AnyElement {
    let edge = preview_window::common_header::metrics(theme).action_edge.clamp(26., 30.);
    let face = ui_style::button::Face::new(theme, ui_style::button::Tone::Quiet, true);
    let click = run.clone();
    let keyboard = run.clone();
    let key_focus = focus.clone();
    let mouse_focus = focus.clone();
    let hint = label.to_owned();
    let hint_theme = theme.clone();
    let element = face.feedback(div().id(("inspector-header-action", id)).relative()
        .size(px(edge)).flex_none().flex().items_center().justify_center()
        .track_focus(&focus).tab_stop(true)
        .rounded(px(ui_style::CornerRadii::new(theme).control)))
        .child(ui_style::glyph(glyph, 15., face.ink))
        .when_some(anchor, |d, anchor| d.child(canvas(
            move |bounds, _, _| anchor.set(Some(bounds)), |_, _, _, _| {},
        ).absolute().size_full()))
        .tooltip(move |_, cx| cx.new(|_| ui_style::Hint { text: hint.clone(), theme: hint_theme.clone() }).into())
        .on_mouse_down(MouseButton::Left, move |_, w, _| w.focus(&mouse_focus))
        .on_click(cx.listener(move |host, event: &ClickEvent, _, cx| {
            if !event.is_keyboard() { click(host, cx); }
            cx.stop_propagation();
        }))
        .on_key_down(cx.listener(move |host, event: &KeyDownEvent, window, cx| {
            if key_focus.is_focused(window) && !event.is_held && !event.keystroke.modifiers.modified()
                && matches!(event.keystroke.key.as_str(), "enter" | "space")
            {
                keyboard(host, cx);
                cx.stop_propagation();
            }
        }));
    semantic::element(element, id, 1, Role::Button, label,
        Some(semantic::Route::Button { key: "inspector-header-action", run }), Some(focus), frame).into_any_element()
}

pub(super) fn return_to_preview(host: &Browser, theme: &ThemeSnapshot, frame: &semantic::Frame,
    cx: &mut Context<Browser>) -> AnyElement {
    button(RETURN, Glyph::Back, tr("预览"), host.semantic_focus(RETURN, cx),
        Rc::new(|host, cx| host.change_preview_mode(PaneMode::Preview, cx)), None, theme, frame, cx)
}

pub(super) fn more(host: &Browser, session: u64, file: LocatedFile, mode: PaneMode, wrap: Option<bool>,
    theme: &ThemeSnapshot, frame: &semantic::Frame, cx: &mut Context<Browser>) -> AnyElement {
    let focus = host.semantic_focus(MORE, cx);
    let opener = focus.clone();
    let anchor = Rc::new(Cell::<Option<Bounds<Pixels>>>::new(None));
    let measured = anchor.clone();
    let run: semantic::Command = Rc::new(move |host, cx| {
        let (Some(window), Some(bounds)) = (host.session_window, measured.get()) else { return; };
        let owner = cx.weak_entity();
        let file = file.clone();
        let opener = opener.clone();
        App::defer(cx, move |cx| {
            let _ = cx.update_window(window, |_, w, cx| {
                let _ = owner.update(cx, |host, cx| {
                    if !owns_file(host, session, &file) || host.tabs[host.active].preview_mode != mode { return; }
                    let mut menu = Model::plain(Vec::new());
                    let mut commands = BTreeMap::<u64, semantic::Command>::new();
                    if let Some(wrap) = wrap {
                        menu.items.push(Item::command(WRAP, tr("换行")).selected(wrap));
                        let target = file.clone();
                        commands.insert(WRAP, Rc::new(move |host, cx| {
                            if !owns_file(host, session, &target) || host.tabs[host.active].preview_mode != PaneMode::Preview {
                                return;
                            }
                            if !preview_window::markdown_view::change_display_preferences(&target.path, cx, |prefs| prefs.wrap = !wrap) {
                                let state = super::settings(host);
                                let mut value = state.get();
                                value.wrap = !wrap;
                                state.set(value);
                            }
                            host.accessibility_epoch = host.accessibility_epoch.wrapping_add(1);
                            cx.notify();
                        }));
                    }
                    append_file_actions(&mut menu, &mut commands, session, &file, mode, true);
                    w.focus(&opener);
                    host.open_chrome_menu(menu, BTreeMap::new(), commands, bounds.bottom_left(), w, cx);
                });
            });
        });
    });
    button(MORE, Glyph::More, tr("更多"), focus, run, Some(anchor), theme, frame, cx)
}
