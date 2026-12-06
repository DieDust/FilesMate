//! Integration adapter derived from the frozen chrome host. This keeps
//! pure components independent of main.rs and lets the Shell owner supply its
//! captured commands. Include as `#[path="chrome_ui/host.rs"] mod chrome_host;`.
use crate::chrome_ui::{
    Icon,
    menu::{MenuEvent, MenuView},
    model::{Item, Model},
};
use crate::{Browser, semantic, ui_catalog::Glyph};
use gpui::{prelude::*, *};
use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

#[path="popup_policy.rs"]
pub(crate) mod popup_policy;
#[derive(Default)]
pub(crate) struct ViewTransition {
    last_session: Option<u64>,
    last_directory: Option<std::path::PathBuf>,
    epoch: u64,
    direction: i8,
}

impl ViewTransition {
    /// Returns `(epoch, direction)` where `epoch == 0` skips initial launch flash,
    /// `direction > 0` enters deeper/forward, `< 0` returns to parent/back, `0` switches tab/page.
    pub(crate) fn observe(&mut self, session: u64, directory: &std::path::Path) -> (u64, i8) {
        match (self.last_session, self.last_directory.as_deref()) {
            (None, _) => {
                self.last_session = Some(session);
                self.last_directory = Some(directory.to_path_buf());
            }
            (Some(prev_session), _) if prev_session != session => {
                self.last_session = Some(session);
                self.last_directory = Some(directory.to_path_buf());
                self.epoch = self.epoch.wrapping_add(1).max(1);
                self.direction = 0;
            }
            (Some(_), Some(prev_dir)) if prev_dir != directory => {
                self.direction = if !prev_dir.as_os_str().is_empty() && directory.starts_with(prev_dir) {
                    1
                } else if !directory.as_os_str().is_empty() && prev_dir.starts_with(directory) {
                    -1
                } else {
                    1
                };
                self.last_directory = Some(directory.to_path_buf());
                self.epoch = self.epoch.wrapping_add(1).max(1);
            }
            _ => {}
        }
        (self.epoch, self.direction)
    }
}

#[derive(Default)]
pub struct State {
    popup: Option<Entity<MenuView>>,
    commands: Option<Rc<RefCell<BTreeMap<u64, semantic::Command>>>>,
    pub(crate) pending_breadcrumb: Option<crate::breadcrumb_navigation::Request>,
    pub(crate) current_breadcrumb: Option<crate::breadcrumb_navigation::Request>,
    pub(crate) breadcrumb_bounds: BTreeMap<usize,Bounds<Pixels>>,
    pub(crate) breadcrumb_anchors: BTreeMap<usize, Point<Pixels>>,
    pub(crate) breadcrumb_width: Option<f32>,
    pub(crate) batch_closing_tabs: bool,
    pub(crate) inactive_tab_close_target: Option<u64>,
    pub(crate) tab_strip_scroll: ScrollHandle,
    pub(crate) tab_strip_scroll_epoch: u64,
    pub(crate) tab_strip_reveal: Option<(u64, usize, usize, u32)>,
    pub(crate) tab_strip_reveal_extent: f32,
    pub(crate) tab_turn: crate::chrome_ui::tab_turn::Motion,
    pub(crate) view_transition: ViewTransition,
    subscription: Option<Subscription>,
    return_focus: Option<FocusHandle>,
    pending_tab_picker: bool,
    pub(crate) pending_main: Option<&'static str>,
    pub(crate) current_main: Option<&'static str>,
    pub(crate) continued_main: Option<&'static str>,
    pub(crate) filter: crate::main_menu::FilterState,
    pub(crate) trigger_bounds:BTreeMap<&'static str,Bounds<Pixels>>,
    pub(crate) anchors: BTreeMap<&'static str, Point<Pixels>>,
}

impl Browser {
    /// Keep the still-open logical popup beside its measured trigger after reflow.
    /// A deferred measurement must not retarget a replacement popup entity.
    pub(crate) fn update_main_popup_trigger(&mut self, key: &'static str,
        bounds: Bounds<Pixels>, anchor: Point<Pixels>, expected: Option<EntityId>, cx: &mut Context<Self>) {
        self.approved_chrome.trigger_bounds.insert(key,bounds);
        self.approved_chrome.anchors.insert(key,anchor);
        if self.approved_chrome.current_main!=Some(key)
            || self.approved_chrome.pending_main.is_some_and(|pending|pending!=key) {return;}
        let Some(popup)=self.current_chrome_menu().filter(|popup|expected==Some(popup.entity_id())) else {return;};
        let popup_id=popup.entity_id();
        popup.update(cx,|menu,cx| {
            let anchor=if menu.center_anchor {point(bounds.center().x,bounds.bottom())} else {anchor};
            if menu.anchor!=anchor || menu.opener_bounds!=Some(bounds) {
                menu.anchor=anchor;menu.opener_bounds=Some(bounds);cx.notify();
                crate::record(serde_json::json!({"event":"main_popup_trigger_geometry","key":key,
                    "popup":popup_id.as_u64(),"center_anchor":menu.center_anchor,
                    "trigger_x":f32::from(bounds.origin.x),"trigger_y":f32::from(bounds.origin.y),
                    "trigger_width":f32::from(bounds.size.width),"trigger_height":f32::from(bounds.size.height),
                    "anchor_x":f32::from(anchor.x),"anchor_y":f32::from(anchor.y)}));
            }
        });
    }
    pub(crate) fn update_breadcrumb_trigger(&mut self,index:usize,bounds:Bounds<Pixels>,expected:Option<EntityId>,cx:&mut Context<Self>){
        self.approved_chrome.breadcrumb_anchors.insert(index,bounds.bottom_left());
        self.approved_chrome.breadcrumb_bounds.insert(index,bounds);
        if !self.approved_chrome.current_breadcrumb.as_ref().is_some_and(|r|r.index()==index){return;}
        if let Some(popup)=self.current_chrome_menu().filter(|p|Some(p.entity_id())==expected){popup.update(cx,|menu,cx|{if menu.opener_bounds!=Some(bounds){menu.opener_bounds=Some(bounds);menu.anchor=bounds.bottom_left();cx.notify();}});}
    }
    pub(crate) fn current_chrome_menu(&self) -> Option<Entity<MenuView>> { self.approved_chrome.popup.clone() }
    pub(crate) fn extend_chrome_menu_commands(&self, actions: BTreeMap<u64, semantic::Command>) {
        if let Some(commands) = &self.approved_chrome.commands { commands.borrow_mut().extend(actions); }
    }
    /// Browser Escape bindings must not cancel a directory behind an active menu.
    pub(crate) fn dismiss_context_popup(&mut self,cx:&mut Context<Self>)->bool {
        let popup=self.approved_chrome.popup.clone().or_else(||self.file_context.menu.clone());
        if let Some(popup)=popup {popup.update(cx,|menu,cx|menu.escape(cx));true}else{false}
    }
    pub(crate) fn set_chrome_menu_layout(&mut self, layout: crate::chrome_ui::model::RootLayout, cx: &mut Context<Self>) {
        if let Some(popup) = &self.approved_chrome.popup {
            popup.update(cx, |menu, cx| {
                if let Err(error) = menu.set_root_layout(layout) {
                    crate::record(serde_json::json!({"event":"chrome_layout_rejected","error":error}));
                }
                cx.notify();
            });
        }
    }

    pub(crate) fn close_chrome_menu(&mut self) {
        self.approved_chrome.popup=None;
        self.approved_chrome.commands=None;
        self.approved_chrome.pending_breadcrumb=None;
        self.approved_chrome.current_breadcrumb=None;
        self.approved_chrome.subscription=None;
        self.approved_chrome.return_focus=None;
        self.approved_chrome.pending_tab_picker=false;
        self.approved_chrome.pending_main=None;
        self.approved_chrome.current_main=None;
        self.approved_chrome.continued_main=None;
    }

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
        self.close_file_context(cx);
        self.close_view_menu(cx);
        self.approved_chrome.current_main = None;
        self.approved_chrome.current_breadcrumb = None;
        self.approved_chrome.return_focus = w.focused(cx);
        let theme = self.theme.read(cx).clone();
        let popup = cx.new(|cx| {
            let mut popup = MenuView::new(theme, model, anchor, cx);
            popup.icons = icons;
            popup
        });
        // Closing a previous file menu queues list focus restoration. The new
        // popup owns keyboard navigation, so do not restore list focus on paint.
        self.restore_list_focus = false;
        w.focus(&popup.focus_handle(cx));
        let commands = Rc::new(RefCell::new(commands));
        self.approved_chrome.commands = Some(commands.clone());
        self.approved_chrome.subscription =
            Some(cx.subscribe_in(&popup, w, move |s, entity, event, w, cx| {
                if let MenuEvent::TextSubmit{owner,value}=event{s.main_filter_text(*owner,value,cx);return;}
                if let MenuEvent::Invoke(id)=event {
                    if let Some(key)=s.approved_chrome.current_main.filter(|_|entity.read(cx).keeps_open(*id)) {
                        let tab=&s.tabs[s.active];let owner=(tab.session.id,tab.session.directory.clone(),tab.kind);
                        let run=commands.borrow().get(id).cloned();
                        if let Some(run)=run {run(s,cx);}
                        let tab=&s.tabs[s.active];
                        if owner!=(tab.session.id,tab.session.directory.clone(),tab.kind) {
                            s.close_chrome_menu();
                        } else if s.approved_chrome.current_main==Some(key)
                            && s.approved_chrome.popup.as_ref().is_some_and(|p|p.entity_id()==entity.entity_id())
                            && s.approved_chrome.pending_main.is_none_or(|pending|pending==key) {
                            s.approved_chrome.continued_main=Some(key);
                            s.refresh_main_menu(key,cx);
                        }
                        s.accessibility_epoch+=1;cx.notify();return;
                    }
                }
                // Dismiss is delivered after the pointer event. Keep focus that
                // the clicked pane/input has already acquired in Capture/Bubble.
                let restore_focus=!matches!(event,MenuEvent::Dismissed)||entity.read(cx).owns_focus(w,cx);
                let current_main = s.approved_chrome.current_main.take();
                s.approved_chrome.current_breadcrumb = None;
                s.approved_chrome.popup = None;
                s.approved_chrome.commands = None;
                if let Some(focus) = s.approved_chrome.return_focus.take().filter(|_|restore_focus) {
                    w.focus(&focus);
                }
                if let MenuEvent::Invoke(id) = event {
                    let run = { let commands = commands.borrow(); commands.get(id).cloned() };
                    if let Some(run) = run { run(s, cx); }
                    // A command may republish the same logical menu (filter
                    // chips/reset). It is a content update, not another opening.
                    if current_main.is_some() && s.approved_chrome.pending_main == current_main {
                        s.approved_chrome.continued_main = current_main;
                    }
                }
                s.accessibility_epoch += 1;
                cx.notify();
            }));
        self.approved_chrome.popup = Some(popup);
        self.menu = false;
        self.accessibility_epoch += 1;
        cx.notify();
        // A queued toolbar menu can be created during Browser::render after its
        // semantic frame was captured. Publish one fresh frame after this render;
        // keep the host's epoch rejection gate intact for genuinely stale actions.
        cx.defer_in(w, |_, _, cx| cx.notify());
    }

    /// Retain the entity, measurements, focus and submenu chain for a radio change.
    pub(crate) fn refresh_open_main_menu(&mut self,key:&'static str,model:Model,icons:BTreeMap<u64,Icon>,
        commands:BTreeMap<u64,semantic::Command>,anchor:Point<Pixels>,cx:&mut Context<Self>)->bool {
        if self.approved_chrome.current_main!=Some(key){return false;}
        let Some(popup)=self.approved_chrome.popup.clone() else{return false;};
        let Some(current)=&self.approved_chrome.commands else{return false;};
        *current.borrow_mut()=commands;
        let theme=self.theme.read(cx).clone();
        popup.update(cx,|menu,cx|{
            menu.theme = theme;
            menu.anchor = anchor;
            menu.open = true;
            if matches!(key, "bookmark-menu" | "bookmark-folder-menu") {
                menu.replace_context_commands(model, icons, cx);
            } else {
                menu.update_commands(model, icons, cx);
            }
        });
        self.restore_list_focus=false;true
    }

    /// Replace only the still-open captured popup after an asynchronous read.
    pub(crate) fn replace_chrome_menu_data(&mut self, expected: &Entity<MenuView>, model: Model,
        icons: BTreeMap<u64, Icon>, commands: BTreeMap<u64, semantic::Command>, cx: &mut Context<Self>) {
        let Some(popup) = self.approved_chrome.popup.clone().filter(|p| p.entity_id() == expected.entity_id()) else { return; };
        let Some(current_commands) = &self.approved_chrome.commands else { return; };
        *current_commands.borrow_mut() = commands;
        popup.update(cx, |menu, cx| menu.replace_commands(model, icons, cx));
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
    ) -> Option<AnyElement> {
        self.consume_main_menu(w,cx);
        if let Some(request) = self.approved_chrome.pending_breadcrumb.take() {
            self.open_breadcrumb_request(request, w, cx);
        }
        if std::mem::take(&mut self.approved_chrome.pending_tab_picker) {
            let anchor=self.approved_chrome.anchors.get("tab-picker").copied()
                .unwrap_or(point(px(8.),px(crate::chrome_ui::metrics(self.theme.read(cx)).title_height)));
            self.open_tab_picker(anchor,w,cx);
        }
        let popup = self.approved_chrome.popup.clone()?;
        let weak = popup.downgrade();
        let frame = frame.clone();
        let filter_theme=self.theme.read(cx).clone();
        let decorator = Rc::new(move |row: Stateful<Div>, item: crate::chrome_ui::menu::Accessibility| {
            let row=match item.id {
                69201..=69203=>row,
                69204=>row.border_1().border_color(rgb(filter_theme.border))
                    .rounded(px(crate::ui_style::CornerRadii::new(&filter_theme).control)).bg(crate::ui_style::surface(&filter_theme,filter_theme.panel)),
                69205=>row.border_1().border_color(rgb(filter_theme.accent)).rounded(px(crate::ui_style::CornerRadii::new(&filter_theme).control))
                    .bg(rgb(filter_theme.accent)).text_color(rgb(filter_theme.on_accent)),
                _=>row,
            };
            let id = item.id;
            let target = weak.clone();
            let run: semantic::Command = Rc::new(move |_, cx| {
                let _ = target.update(cx, |menu, cx| menu.activate_id(id, cx));
            });
            let mut node = semantic::element(
                row,
                id,
                1,
                if item.heading { fm_platform_windows::accessibility::Role::Label } else { fm_platform_windows::accessibility::Role::MenuItem },
                item.label,
                item.enabled.then_some(semantic::Route::Button {
                    key: "approved-chrome-menu",
                    run,
                }),
                (!item.heading).then_some(item.focus),
                &frame,
            )
            .disabled(!item.enabled && !item.heading).description(item.description);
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
        Some(anchored().position_mode(AnchoredPositionMode::Window)
            .position(point(px(0.),px(0.)))
            .child(div().w(w.viewport_size().width).h(w.viewport_size().height).child(popup))
            .into_any_element())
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
            self.approved_chrome.current_main==Some("tab-picker")&&self.current_chrome_menu().is_some(),
            &t,
        )
        .occlude()
        .w(px(33.))
        .cursor_pointer()
        .hover(|control| control.bg(rgb(crate::ui_style::blend(t.accent, t.canvas, 0.16))))
        .track_focus(&focus)
        .on_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
            if key_focus.is_focused(w) && !e.is_held
                && matches!(e.keystroke.key.as_str(), "enter" | "space" | "down")
            {
                s.toggle_tab_picker(cx);
                cx.stop_propagation();
            }
        }))
        .on_click(cx.listener(|s, e: &ClickEvent, _, cx| {
            if !e.is_keyboard() {s.toggle_tab_picker(cx);}
            cx.stop_propagation();
        }));
        let weak=cx.entity().downgrade();
        let measured_popup=self.current_chrome_menu().map(|popup|popup.entity_id());
        let trigger=div().relative().flex().items_center().child(trigger).child(
            canvas(move|bounds,_,cx| {
                let weak=weak.clone();
                cx.defer(move|cx| {let _=weak.update(cx,|s,cx| {
                    s.update_main_popup_trigger("tab-picker",bounds,bounds.bottom_left(),measured_popup,cx);
                });});
            },|_,_,_,_|{}).absolute().size_full());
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
                        s.toggle_tab_picker(cx);
                    }),
                }),
                Some(focus),
                frame,
            )
            .checked(self.approved_chrome.current_main==Some("tab-picker")&&self.current_chrome_menu().is_some())
            .into_any_element()
        } else {
            trigger.into_any_element()
        }
    }

    fn toggle_tab_picker(&mut self,cx:&mut Context<Self>) {
        if cx.has_active_drag()
            || (self.workspace.as_ref().is_some_and(|binding| binding.embedded.is_some())
                && self.tabs.len() < 2)
        {
            return;
        }
        self.sync_navigation_popups(cx);
        let pending=self.approved_chrome.pending_tab_picker.then_some("tab-picker");
        if popup_policy::should_close("tab-picker",pending,self.approved_chrome.current_main,self.current_chrome_menu().is_some()) {
            self.close_chrome_menu();self.restore_list_focus=true;
        } else {
            self.approved_chrome.pending_main=None;
            self.approved_chrome.pending_breadcrumb=None;
            self.approved_chrome.pending_tab_picker=true;
        }
        self.accessibility_epoch+=1;cx.notify();
    }

    fn open_tab_picker(&mut self, anchor: Point<Pixels>, w: &mut Window, cx: &mut Context<Self>) {
        let s = self;
        let mut commands = BTreeMap::<u64, semantic::Command>::new();
        let mut icons = BTreeMap::new();
        let mut items = vec![Item::heading(fm_settings::localization::tr("已打开"))];
        for (index, tab) in s.tabs.iter().enumerate() {
            let session = tab.session.id;
            let id = 68000 + index as u64;
            let label = if tab.kind == crate::TabKind::Home { fm_settings::localization::tr("主页").to_owned() }
            else if tab.kind == crate::TabKind::Recycle { fm_settings::localization::tr("回收站").to_owned() }
            else if let Some(binding) = tab.search_page.as_ref() {binding.editor.read(cx).title(cx)}
            else if tab.kind == crate::TabKind::Settings {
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
                    s.activate_page_host(session,cx);
                }),
            );
        }
        items.extend([
            Item::separator(),
            Item::heading(fm_settings::localization::tr("最近关闭")),
            Item::command(68100, fm_settings::localization::tr("重新打开关闭的标签页")).shortcut("Ctrl+Shift+T").enabled(s.can_reopen_closed_tab()),
        ]);
        icons.insert(68100, Glyph::History.into());
        commands.insert(68100, Rc::new(|s, cx| s.reopen_closed_tab(cx)));
        s.open_chrome_menu(Model::plain(items), icons, commands, anchor, w, cx);
        s.approved_chrome.current_main=Some("tab-picker");
        let bounds=s.approved_chrome.trigger_bounds.get("tab-picker").copied();
        if let Some(popup) = &s.approved_chrome.popup {
            let theme = s.theme.clone();
            popup.update(cx, |menu, cx| {menu.opener_bounds=bounds;menu.enable_filter(theme, cx);});
            w.focus(&popup.focus_handle(cx));
        }
    }
}

impl State { pub(crate) fn has_popup(&self)->bool{self.popup.is_some()} }
