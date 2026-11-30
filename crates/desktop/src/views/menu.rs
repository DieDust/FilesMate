//! One transient menu for toolbar and context entry; values remain in shared preferences.
use crate::{Browser, ui_style};
use fm_settings::view_preferences::{IconSize, ViewMode};
use gpui::{prelude::*, *};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Submenu {
    Icons,
    Zoom,
}
#[derive(Default)]
pub struct MenuState {
    pub open: bool,
    animation: ui_style::PopupAnimation,
    pub submenu: Option<Submenu>,
    pub anchor: Option<Point<Pixels>>,
}
impl Browser {
    pub(crate) fn view_menu_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if key == "escape" {
            self.close_view_menu(cx);
            return;
        }
        let m = ui_style::Metrics::new(self.theme.read(cx));
        let layout = super::menu_layout::Layout::new(
            f32::from(window.viewport_size().width),
            f32::from(window.viewport_size().height),
            m.gap,
        );
        let mut items = if self.view_menu.submenu.is_none() || layout.side_by_side {
            vec![52020, 52021, 52022, 52023, 52030, 52031, 52032]
        } else {
            vec![52033]
        };
        match self.view_menu.submenu {
            Some(Submenu::Icons) => items.extend(52040..52047),
            Some(Submenu::Zoom) => items.extend(52050..52055),
            None => {}
        }
        let current = items.iter().position(|id| {
            self.accessibility_focus
                .borrow()
                .get(id)
                .is_some_and(|focus| focus.is_focused(window))
        });
        let target = match key {
            "up" => items[current.map_or(items.len() - 1, |i| (i + items.len() - 1) % items.len())],
            "down" => items[current.map_or(0, |i| (i + 1) % items.len())],
            "home" => items[0],
            "end" => *items.last().unwrap(),
            "left" if self.view_menu.submenu.is_some() => {
                let target = if self.view_menu.submenu == Some(Submenu::Icons) {
                    52030
                } else {
                    52031
                };
                self.view_menu.submenu = None;
                self.accessibility_epoch += 1;
                cx.notify();
                target
            }
            "right" if current.is_some_and(|i| matches!(items[i], 52030 | 52031)) => {
                let icons = current.is_some_and(|i| items[i] == 52030);
                self.view_menu.submenu = Some(if icons { Submenu::Icons } else { Submenu::Zoom });
                self.accessibility_epoch += 1;
                cx.notify();
                if icons { 52040 } else { 52050 }
            }
            _ => return,
        };
        window.focus(&self.semantic_focus(target, cx));
    }
    pub(crate) fn open_view_menu_at(&mut self, anchor: Point<Pixels>, cx: &mut Context<Self>) {
        self.approved_chrome.anchors.insert("view-context-menu",anchor);
        self.queue_main_menu("view-context-menu",cx);
    }
    pub(crate) fn toggle_view_menu(&mut self, cx: &mut Context<Self>) {
        self.queue_main_menu("view-menu",cx);
    }
    fn show_view_menu(&mut self, cx: &mut Context<Self>) {
        if !self.view_menu.open { self.view_menu.animation.begin(); }
        self.view_menu.open = true;
        self.view_menu.submenu = None;
        self.menu = false;
        self.accessibility_epoch += 1;
        cx.notify();
    }
    pub(crate) fn close_view_menu(&mut self, cx: &mut Context<Self>) {
        if self.view_menu.open {
            self.view_menu.open = false;
            self.view_menu.submenu = None;
            self.accessibility_epoch += 1;
            cx.notify();
        }
    }
    pub(crate) fn render_view_menu(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let m = ui_style::Metrics::new(&t);
        let view = self.active_folder_view(cx).into_owned();
        let layout = super::menu_layout::Layout::new(
            f32::from(window.viewport_size().width),
            f32::from(window.viewport_size().height),
            m.gap,
        );
        let surface = |cx: &Context<Self>| {
            div()
                // GPUI normal hitboxes also expose covered rows to mouse input.
                // Keep covered rows out of the press/release hit-test path.
                .occlude()
                .on_mouse_down(MouseButton::Left, cx.listener(|s,e:&MouseDownEvent,_,_| {
                    crate::record(serde_json::json!({"event":"view_menu_press",
                        "mouse":[f32::from(e.position.x),f32::from(e.position.y)],
                        "primary":s.tabs[s.active].primary.as_ref().map(|(id,_)|*id)}));
                }))
                .w(px(layout.width))
                .min_w_0()
                .max_h(px(layout.height))
                .p(px(m.gap / 2.))
                .flex()
                .flex_col()
                .bg(crate::ui_style::surface(&t, t.panel))
                .border_1()
                .border_color(rgb(t.border))
                .rounded(px(m.card_radius))
        };
        let main = surface(cx).child(
            div()
                .id("view-menu-scroll")
                .overflow_y_scroll()
                .min_h_0()
                .flex()
                .flex_col()
                .children(
                    [
                        ViewMode::List,
                        ViewMode::Icons,
                        ViewMode::Details,
                        ViewMode::TypeCards,
                    ]
                    .into_iter()
                    .enumerate()
                    .map(|(i, mode)| {
                        self.view_menu_choice(
                            52020 + i as u64,
                            fm_settings::localization::tr(mode.label()),
                            false,
                            Some(view.mode == mode && !self.recursive_view()),
                            move |s, cx| {
                                if !s.ordinary_view(cx) { return; }
                                let tab = &s.tabs[s.active];
                                crate::record(serde_json::json!({"event":"view_mode_committed",
                                    "mode":mode,"session":tab.session.id,
                                    "primary":tab.primary.as_ref().map(|(id,_)|*id),
                                    "selected":tab.view.as_ref().map(|v|v.selected),
                                    "revision":tab.view.as_ref().map(|v|v.revision),
                                    "primary_index":tab.view.as_ref().and_then(|v|v.primary_index)}));
                                s.change_folder_view(|view| view.mode = mode, cx);
                                s.close_view_menu(cx);
                            },
                            cx,
                        )
                    }),
                )
                .child(
                    div()
                        .h(px(1.))
                        .mx(px(m.gap))
                        .my(px(m.gap / 2.))
                        .bg(rgb(t.border)),
                )
                .children(
                    [
                        (Submenu::Icons, fm_settings::localization::tr("图标大小"), 52030),
                        (Submenu::Zoom, fm_settings::localization::tr("列表大小"), 52031),
                    ]
                    .into_iter()
                    .map(|(submenu, label, id)| {
                        self.view_menu_choice(
                            id,
                            label,
                            true,
                            None,
                            move |s, cx| {
                                s.view_menu.submenu = Some(submenu);
                                s.accessibility_epoch += 1;
                                cx.notify();
                            },
                            cx,
                        )
                    }),
                )
                .child(self.view_menu_choice(
                    52032,
                    fm_settings::localization::tr("视图与列设置"),
                    false,
                    None,
                    |s, cx| {
                        s.close_view_menu(cx);
                        s.open_settings_category(crate::settings_tab::category::Category::ViewPreview.index(),cx);
                    },
                    cx,
                )),
        );
        let mut menus = div().flex().items_start().gap(px(m.gap / 2.));
        if self.view_menu.submenu.is_none() || layout.side_by_side {
            menus = menus.child(main);
        }
        if let Some(submenu) = self.view_menu.submenu {
            let mut children = div()
                .id("view-submenu-scroll")
                .overflow_y_scroll()
                .min_h_0()
                .flex()
                .flex_col();
            if !layout.side_by_side {
                children = children.child(self.view_control(
                    52033,
                    fm_settings::localization::tr("返回查看菜单"),
                    |s, cx| {
                        s.view_menu.submenu = None;
                        s.accessibility_epoch += 1;
                        cx.notify();
                    },
                    cx,
                ));
            }
            children = match submenu {
                Submenu::Icons => {
                    children.children(IconSize::ALL.into_iter().enumerate().map(|(i, size)| {
                        self.view_menu_choice(
                            52040 + i as u64,
                            fm_settings::localization::tr(size.label()),
                            false,
                            Some(view.mode == ViewMode::Icons && !self.recursive_view() && view.icon_size == size),
                            move |s, cx| {
                                if !s.ordinary_view(cx) { return; }
                                s.change_folder_view(|view| {
                                    view.icon_size = size;
                                    view.mode = ViewMode::Icons;
                                }, cx);
                                s.close_view_menu(cx);
                            },
                            cx,
                        )
                    }))
                }
                Submenu::Zoom => {
                    children.children([80, 100, 120, 140, 160].into_iter().enumerate().map(
                        |(i, zoom)| {
                            self.view_menu_choice(
                                52050 + i as u64,
                                &format!("{zoom}%"),
                                false,
                                Some(view.mode == ViewMode::List && !self.recursive_view() && view.list_zoom == zoom),
                                move |s, cx| {
                                    if !s.ordinary_view(cx) { return; }
                                    s.change_folder_view(|view| {
                                        view.list_zoom = zoom;
                                        view.mode = ViewMode::List;
                                    }, cx);
                                    s.close_view_menu(cx);
                                },
                                cx,
                            )
                        },
                    ))
                }
            };
            menus = menus.child(surface(cx).child(children));
        }
        anchored()
            .anchor(Corner::TopRight)
            .position(self.view_menu.anchor.unwrap_or(point(px(0.), px(0.))))
            .snap_to_window_with_margin(px(m.gap))
            .child(ui_style::appear(
                self.view_menu.animation.id("view-menu-appear"),
                menus
                    .on_mouse_down_out(cx.listener(|s, event: &MouseDownEvent, _, cx| {
                        if matches!(event.button, MouseButton::Left | MouseButton::Right) {
                            s.close_view_menu(cx);
                        }
                    }))
                    .on_key_down(cx.listener(|s, e: &KeyDownEvent, window, cx| {
                        s.view_menu_key(&e.keystroke.key, window, cx);
                        cx.stop_propagation();
                    })),
                &t,
            ))
            .into_any_element()
    }
}
