//! Optional Browser adapter, enabled only by the integration patch. This keeps
//! pure components independent of main.rs and lets the Shell owner supply its
//! captured commands. Include as `#[path="chrome_ui/host.rs"] mod chrome_host;`.
use crate::chrome_ui::{
    Icon,
    menu::{MenuEvent, MenuView},
    model::{Item, Model},
};
use crate::{Browser, semantic, ui_catalog::Glyph};
use gpui::{prelude::*, *};
use std::{collections::BTreeMap, rc::Rc};

#[derive(Default)]
pub struct State {
    popup: Option<Entity<MenuView>>,
    subscription: Option<Subscription>,
    return_focus: Option<FocusHandle>,
    pending_tab_picker: bool,
}

impl Browser {
    /// Call after capturing operation targets. Supply enabled state from the
    /// same capture, and map IDs to the existing host command closures.
    pub(crate) fn open_chrome_menu(
        &mut self,
        model: Model,
        icons: BTreeMap<u64, Icon>,
        commands: BTreeMap<u64, semantic::Command>,
        anchor: Point<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.approved_chrome.return_focus = w.focused(cx);
        let theme = self.theme.read(cx).clone();
        let popup = cx.new(|cx| {
            let mut popup = MenuView::new(theme, model, anchor, cx);
            popup.icons = icons;
            popup
        });
        w.focus(&popup.focus_handle(cx));
        self.approved_chrome.subscription =
            Some(cx.subscribe_in(&popup, w, move |s, _, event, w, cx| {
                s.approved_chrome.popup = None;
                if let Some(focus) = s.approved_chrome.return_focus.take() {
                    w.focus(&focus);
                }
                if let MenuEvent::Invoke(id) = event {
                    if let Some(run) = commands.get(id) {
                        run(s, cx);
                    }
                }
                s.accessibility_epoch += 1;
                cx.notify();
            }));
        self.approved_chrome.popup = Some(popup);
        self.menu = false;
        self.accessibility_epoch += 1;
        cx.notify();
    }

    /// Refresh the frame on every parent render. UIA Invoke uses the menu's
    /// enabled gate and submenu transition, then the captured host callback.
    pub(crate) fn render_chrome_overlay(
        &mut self,
        frame: &semantic::Frame,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<MenuView>> {
        if std::mem::take(&mut self.approved_chrome.pending_tab_picker) {
            self.open_tab_picker(
                point(
                    px(0.),
                    px(crate::chrome_ui::metrics(self.theme.read(cx)).title_height),
                ),
                w,
                cx,
            );
        }
        let popup = self.approved_chrome.popup.clone()?;
        let weak = popup.downgrade();
        let frame = frame.clone();
        let decorator = Rc::new(move |row, item: crate::chrome_ui::menu::Accessibility| {
            let id = item.id;
            let target = weak.clone();
            let run: semantic::Command = Rc::new(move |_, cx| {
                let _ = target.update(cx, |menu, cx| menu.activate_id(id, cx));
            });
            let mut node = semantic::element(
                row,
                id,
                1,
                fm_platform_windows::accessibility::Role::MenuItem,
                item.label,
                item.enabled.then_some(semantic::Route::Button {
                    key: "approved-chrome-menu",
                    run,
                }),
                None,
                &frame,
            )
            .disabled(!item.enabled);
            if item.choice {
                node = node.checked(item.selected);
            }
            node.into_any_element()
        });
        let theme = self.theme.read(cx).clone();
        popup.update(cx, |menu, _| {
            menu.theme = theme;
            menu.decorator = Some(decorator);
        });
        Some(popup)
    }

    pub(crate) fn render_tab_picker_trigger(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let focus = self.semantic_focus(67999, cx);
        let key_focus = focus.clone();
        let trigger = crate::chrome_ui::action(
            "approved-tab-picker",
            fm_settings::localization::tr("搜索标签页"),
            Glyph::ChevronDown.into(),
            false,
            true,
            false,
            &t,
        )
        .occlude()
        .w(px(44.))
        .track_focus(&focus)
        .on_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
            if key_focus.is_focused(w)
                && matches!(e.keystroke.key.as_str(), "enter" | "space" | "down")
            {
                s.open_tab_picker(
                    point(
                        px(0.),
                        px(crate::chrome_ui::metrics(s.theme.read(cx)).title_height),
                    ),
                    w,
                    cx,
                );
                cx.stop_propagation();
            }
        }))
        .on_click(cx.listener(|s, e: &ClickEvent, w, cx| {
            s.open_tab_picker(
                point(
                    px(8.),
                    px(crate::chrome_ui::metrics(s.theme.read(cx)).title_height + 6.),
                ),
                w,
                cx,
            );
            cx.stop_propagation();
        }));
        if let Some(frame) = &self.accessibility_frame {
            semantic::element(
                trigger,
                67999,
                1,
                fm_platform_windows::accessibility::Role::Button,
                fm_settings::localization::tr("搜索标签页"),
                Some(semantic::Route::Button {
                    key: "approved-tab-picker",
                    run: Rc::new(|s, cx| {
                        s.approved_chrome.pending_tab_picker = true;
                        cx.notify();
                    }),
                }),
                Some(focus),
                frame,
            )
            .into_any_element()
        } else {
            trigger.into_any_element()
        }
    }

    fn open_tab_picker(&mut self, anchor: Point<Pixels>, w: &mut Window, cx: &mut Context<Self>) {
        let s = self;
        let mut commands = BTreeMap::<u64, semantic::Command>::new();
        let mut icons = BTreeMap::new();
        let mut items = vec![Item::heading(fm_settings::localization::tr("已打开"))];
        for (index, tab) in s.tabs.iter().enumerate() {
            let session = tab.session.id;
            let id = 68000 + index as u64;
            let label = if tab.kind == crate::TabKind::Settings {
                fm_settings::localization::tr("设置").to_owned()
            } else {
                tab.session
                    .directory
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| tab.session.directory.display().to_string())
            };
            icons.insert(id, Glyph::Folder.into());
            items.push(Item::command(id, label).selected(index == s.active));
            commands.insert(
                id,
                Rc::new(move |s, cx| {
                    if let Some(index) = s.tabs.iter().position(|tab| tab.session.id == session) {
                        s.stash_search_draft(cx);
                        s.active = index;
                        s.resume_tab(index, cx);
                        s.update_path(cx);
                        cx.notify();
                    }
                }),
            );
        }
        items.extend([
            Item::separator(),
            Item::heading(fm_settings::localization::tr("最近关闭")),
            Item::command(68100, fm_settings::localization::tr("重新打开关闭的标签页")).shortcut("Ctrl+Shift+T"),
        ]);
        icons.insert(68100, Glyph::History.into());
        commands.insert(68100, Rc::new(|s, cx| s.reopen_closed_tab(cx)));
        s.open_chrome_menu(Model::plain(items), icons, commands, anchor, w, cx);
        if let Some(popup) = &s.approved_chrome.popup {
            let theme = s.theme.clone();
            popup.update(cx, |menu, cx| menu.enable_filter(theme, cx));
            w.focus(&popup.focus_handle(cx));
        }
    }
}
