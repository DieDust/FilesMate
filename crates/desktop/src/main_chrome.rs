//! Composition of approved chrome with live Browser controls and actor-backed state.
use crate::*;
use crate::chrome_ui::{self as chrome, Density};
#[path = "history_surface.rs"]
mod history_surface;

const PAGE_GLOBAL_SEARCH_NODE: u64 = (1 << 43) + 62502;

#[derive(Default)]
pub(crate) struct PageSearch {
    home: Option<PageSearchInput>,
    recycle: Option<PageSearchInput>,
    settings: Option<PageSearchInput>,
}

struct PageSearchInput {
    editor: Entity<input::Input>,
    owner: u64,
    _subscriptions: [Subscription; 2],
}

pub(crate) fn with_mouse_history(surface: Div, cx: &mut Context<Browser>) -> Div {
    with_mouse_history_handler(surface, cx, Browser::navigate_with_browser_button)
}

pub(crate) fn with_mouse_history_handler<E: Styled + ParentElement>(
    surface: E,
    cx: &mut Context<Browser>,
    navigate: fn(&mut Browser, bool, &mut Context<Browser>),
) -> E {
    let owner = cx.weak_entity();
    let bounds = std::rc::Rc::new(std::cell::Cell::new(Bounds::<Pixels>::default()));
    let paint_bounds = bounds.clone();
    surface
        .relative()
        .child(
            canvas(
                move |measured, _, _| bounds.set(measured),
                move |_, _, window, _| {
                    let owner = owner.clone();
                    let bounds = paint_bounds.clone();
                    // Bubble phase runs inner pane -> outer Browser -> Host. Using geometry
                    // containment instead of `hitbox.is_hovered` ensures child `.occlude()`
                    // widgets (buttons, scrollbars, tabs, preview panels) never swallow
                    // mouse back/forward side buttons.
                    window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                        if phase != DispatchPhase::Bubble {
                            return;
                        }
                        let MouseButton::Navigate(direction) = event.button else {
                            return;
                        };
                        if !bounds.get().contains(&event.position) {
                            return;
                        }
                        let _ = owner.update(cx, |host, cx| {
                            navigate(host, direction == NavigationDirection::Forward, cx);
                        });
                        cx.stop_propagation();
                    });
                },
            )
            .absolute()
            .inset_0(),
        )
}

pub(crate) fn workspace_actions(root: Div, cx: &mut Context<Browser>) -> Div {
    with_mouse_history(root, cx)
    .capture_key_down(cx.listener(|host, event: &KeyDownEvent, _, cx| {
        if !event.is_held
            && event.keystroke.modifiers.control
            && event.keystroke.modifiers.shift
            && !event.keystroke.modifiers.alt
            && event.keystroke.key.eq_ignore_ascii_case("s")
            && host.workspace_shortcuts_available(cx)
        {
            host.open_quick_send_for_selection(cx);
            cx.stop_propagation();
            return;
        }
        let forward = match event.keystroke.key.as_str() {
            "back" => false,
            "forward" => true,
            _ => return,
        };
        if !event.is_held {
            host.navigate_with_browser_button(forward, cx);
        }
        cx.stop_propagation();
    }))
    .on_action(cx.listener(|host, _: &FocusViewSearch, window, cx| {
        if host.workspace_shortcuts_available(cx) { host.focus_view_search(window, cx); }
        cx.stop_propagation();
    }))
    .on_action(cx.listener(|host, _: &TogglePreviewSidebar, _, cx| {
        if host.workspace_shortcuts_available(cx)
            && matches!(host.tabs[host.active].kind, TabKind::Directory | TabKind::Search)
        {
            workspace_host::toggle_inspector(host, cx);
        }
        cx.stop_propagation();
    }))
    .on_action(cx.listener(|host, action: &shortcuts::NumberedTab, _, cx| {
        if host.workspace_shortcuts_available(cx) && !host.command_palette.open {
            host.jump_to_top_tab(action.number, cx);
        }
        cx.stop_propagation();
    }))
    .on_action(cx.listener(|host, _: &NextTopTab, _, cx| {
        if host.workspace_shortcuts_available(cx) { host.cycle_top_tab(false, cx); }
        cx.stop_propagation();
    }))
    .on_action(cx.listener(|host, _: &PreviousTopTab, _, cx| {
        if host.workspace_shortcuts_available(cx) { host.cycle_top_tab(true, cx); }
        cx.stop_propagation();
    }))
    .on_action(cx.listener(|host, _: &UndoFiles, _, cx| {
        host.undo_recent(cx);
        cx.stop_propagation();
    }))
    .on_action(cx.listener(|host, _: &RedoFiles, _, cx| {
        if host.tabs[host.active].kind == TabKind::Settings && host.preferences.read(cx).settings_history_target(true).is_some() {
            host.step_preferences(true, cx);
        } else { host.operations.update(cx, |h, cx| h.history_command(FileCommand::Redo, cx)); }
        cx.stop_propagation();
    }))
    .on_modifiers_changed(|_, window, cx| {
        if cx.has_active_drag() { window.refresh(); }
    })
}

impl Browser {
    pub(crate) fn focused_history(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.remote_drawer_is_active(cx) {
            self.with_remote_drawer_owner(cx, |root, cx| root.remote_drawer_history(forward, cx));
        } else {
            self.history(forward, cx);
        }
    }

    pub(crate) fn navigate_with_browser_button(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.is_primary && !self.remote_drawer_is_active(cx) {
            let active_pane = self.tabs.get(self.active)
                .map(|tab| tab.panes.model.active_index())
                .unwrap_or(0);
            if active_pane > 0
                && let Some(peer) = self.tabs.get(self.active)
                    .and_then(|tab| tab.panes.model.peers.get(active_pane - 1))
                    .cloned()
            {
                peer.update(cx, |pane, cx| pane.navigate_with_browser_button_local(forward, cx));
                return;
            }
        }
        self.navigate_with_browser_button_local(forward, cx);
    }

    fn navigate_with_browser_button_local(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.workspace_shortcuts_available(cx)
            && !self.command_palette.open
            && self.tags.mode != host_tags::Mode::Selection
            && !self.tags.inline_definition
        {
            self.focused_history(forward, cx);
        }
    }

    fn workspace_shortcuts_available(&self, cx: &App) -> bool {
        self.session_closing.is_none() && !self.operation_decision_open(cx) && !cx.has_active_drag()
            && self.properties.is_none() && self.naming.is_none() && self.batch_rename.is_none()
            && !self.file_context_requested() && !self.approved_chrome.has_popup()
            && self.path_input.read(cx).buffer.marked.is_none()
            && self.query_input.read(cx).buffer.marked.is_none()
    }

    fn focus_view_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.tabs[self.active].kind {
            TabKind::Directory => window.focus(&self.query_input.read(cx).focus),
            TabKind::Search => self.focus_address(window, cx),
            TabKind::Settings => self.focus_settings_search(window, cx),
            TabKind::Home | TabKind::Recycle | TabKind::Space => self.focus_page_global_search(window, cx),
        }
    }

    pub(crate) fn workspace_split_enabled(&self)->bool {
        self.is_primary && self.session_closing.is_none() && (workspace_host::panel_mode(self)
            || self.workspace_tools_enabled()
            || matches!(self.tabs[self.active].kind, TabKind::Home | TabKind::Search | TabKind::Recycle | TabKind::Space))
    }
    pub(crate) fn workspace_tools_enabled(&self)->bool {
        self.session_closing.is_none() && self.tabs.get(self.active).is_some_and(|tab|
            tab.kind==TabKind::Directory&&tab.navigation_frame.is_none()&&!tab.unavailable&&!tab.sleeping&&!tab.relocating)
    }

    pub(crate) fn render_main_navigation(
        &self, width: f32, frame: &semantic::Frame, w: &mut Window, cx: &mut Context<Self>,
    ) -> AnyElement {
        self.render_main_navigation_mode(width, frame, w, cx, true)
    }

    pub(crate) fn render_main_location_navigation(
        &self, width: f32, frame: &semantic::Frame, w: &mut Window, cx: &mut Context<Self>,
    ) -> AnyElement {
        self.render_main_navigation_mode(width, frame, w, cx, false)
    }

    pub(crate) fn render_global_page_navigation(
        &mut self, width: f32, frame: &semantic::Frame, w: &Window, cx: &mut Context<Self>,
    ) -> AnyElement {
        use fm_settings::localization::tr;
        let tab = &self.tabs[self.active];
        let owner = tab.session.id;
        let slot = match tab.kind {
            TabKind::Home | TabKind::Space => &mut self.workspace_policy.page_search.home,
            TabKind::Recycle => &mut self.workspace_policy.page_search.recycle,
            TabKind::Settings => &mut self.workspace_policy.page_search.settings,
            _ => unreachable!("global page navigation requires a tool page"),
        };
        let title = tr("全局搜索");
        let search = slot.get_or_insert_with(|| {
            let editor = cx.new(|cx| {
                let mut editor = input::Input::new("全局搜索", self.theme.clone(), cx);
                editor.chrome = false;
                editor.role = input::InputRole::ChromeField;
                editor
            });
            let submit = cx.subscribe(&editor, |host, editor, _: &input::Submitted, cx| {
                host.submit_page_global_search(&editor, cx);
            });
            let observe = cx.observe(&editor, |_, _, cx| cx.notify());
            PageSearchInput { editor, owner, _subscriptions: [submit, observe] }
        });
        search.owner = owner;
        let editor = search.editor.clone();
        let theme = self.theme.read(cx).clone();
        let m = chrome::metrics(&theme);
        let address = self.render_path_surface(frame, w, cx);
        let label = tr("search.chrome.all_disks");
        let hint = theme.clone();
        let scope = semantic::element(
            div().id("global-page-search-scope").h(px(m.input_height - 2.)).w(px(m.control_height))
                .flex().items_center().justify_center()
                .child(chrome::Icon::Drive.render(&theme, m.command_icon_size, theme.muted))
                .tooltip(move |_, cx| cx.new(|_| ui_style::Hint { text: label.to_owned(), theme: hint.clone() }).into()),
            68710, 1, fm_platform_windows::accessibility::Role::Label, label, None, None, frame,
        ).into_any_element();
        let field = editor.read(cx);
        let query = semantic::element(editor.clone(), PAGE_GLOBAL_SEARCH_NODE, 1,
            fm_platform_windows::accessibility::Role::TextInput, title,
            Some(semantic::Route::InputEntity(editor.clone())), Some(field.focus.clone()), frame)
            .value(field.buffer.text.clone()).into_any_element();
        let query = self.with_search_clear(query, editor.clone(), frame, &theme, cx);
        let submit = (!editor.read(cx).focus.is_focused(w)).then(|| {
            self.icon_button("search", tr("查询"), move |host, cx| {
                if host.tabs[host.active].session.id == owner {
                    host.submit_page_global_search(&editor, cx);
                }
            }, cx)
        });
        chrome::navigation_with_sidebar(self.main_navigation_controls(cx), address, scope, query, submit,
            width, self.main_sidebar_width(width, Density::for_width(width), cx), &theme).into_any_element()
    }

    fn active_page_search(&self) -> Option<&Entity<input::Input>> {
        let tab = self.tabs.get(self.active)?;
        let search = match tab.kind {
            TabKind::Home | TabKind::Space => self.workspace_policy.page_search.home.as_ref(),
            TabKind::Recycle => self.workspace_policy.page_search.recycle.as_ref(),
            TabKind::Settings => self.workspace_policy.page_search.settings.as_ref(),
            _ => None,
        }?;
        (tab.session.id == search.owner).then_some(&search.editor)
    }

    pub(crate) fn focus_page_global_search(&self, w: &mut Window, cx: &App) {
        if let Some(editor) = self.active_page_search() {
            w.focus(&editor.read(cx).focus);
        }
    }

    pub(crate) fn page_global_search_focused(&self, w: &Window, cx: &App) -> bool {
        self.active_page_search().is_some_and(|editor| editor.read(cx).focus.is_focused(w))
    }

    fn submit_page_global_search(&mut self, editor: &Entity<input::Input>, cx: &mut Context<Self>) {
        if self.active_page_search() != Some(editor) { return; }
        let buffer = &editor.read(cx).buffer;
        if buffer.marked.is_some() || buffer.text.trim().is_empty() { return; }
        let mut saved = fm_query::suggestions::SavedSearch::default();
        saved.scope_id = "global".into();
        saved.directory = self.root.to_string_lossy().into_owned();
        saved.query.text = buffer.text.trim().to_owned();
        saved.sort = match self.preferences.read(cx).prefs.search.sort_value() {
            Ok(sort) => sort,
            Err(error) => { self.operation_error(error, cx); return; }
        };
        self.open_search_page(search_ui::PageOpenRequest::Query(saved), cx);
    }

    fn main_navigation_controls(&self,cx:&mut Context<Self>)->Vec<AnyElement>{
        vec![
            self.configurable_toolbar_command("back", "", |s, cx| s.focused_history(false, cx), cx),
            self.configurable_toolbar_command("forward", "", |s, cx| s.focused_history(true, cx), cx),
            self.configurable_toolbar_command("up", "", |s, cx| {
                s.toolbar_command(fm_settings::ToolbarAction::Parent, false, cx);
            }, cx),
            self.configurable_toolbar_command("refresh", "", |s, cx| {
                s.toolbar_command(fm_settings::ToolbarAction::Refresh, false, cx);
            }, cx),
        ]
    }

    fn render_main_navigation_mode(
        &self, width: f32, frame: &semantic::Frame, w: &mut Window, cx: &mut Context<Self>, include_search: bool,
    ) -> AnyElement {
        let theme = self.theme.read(cx).clone();
        self.path_input.update(cx, |input, _| input.role = input::InputRole::ChromeField);
        let controls=self.main_navigation_controls(cx);
        if !include_search {
            return chrome::location_navigation_with_sidebar(controls, self.render_path_surface(frame,w,cx),
                self.main_sidebar_width(width,Density::for_width(width),cx),&theme).into_any_element();
        }
        // Scope is an editor draft until submission; the hint follows that
        // draft without changing the directory actor's current search scope.
        let scope = self.effective_search_scope(cx);
        let path = &self.tabs[self.active].session.directory;
        let target = if scope == SearchScope::Global {
            fm_settings::localization::tr("search.chrome.all_disks").to_owned()
        } else if let Some(label) = crate::known_folder_labels::alias(path) {
            label.to_owned()
        } else if let Some(leaf) = path.file_name() {
            leaf.to_string_lossy().into_owned()
        } else {
            crate::ui_elided_label::directory_label::display(&path.to_string_lossy())
        };
        let template = fm_settings::localization::tr("search.chrome.in_folder");
        let (before, after) = template.split_once("{name}").unwrap_or(("", ""));
        let placeholder = format!("{before}{target}{after}");
        self.query_input.update(cx, |input, _| {
            input.role = input::InputRole::ChromeField;
            input.set_query_placeholder(&placeholder, before.len()..before.len() + target.len());
        });
        let query = semantic::element(self.query_input.clone(),4,1,
            fm_platform_windows::accessibility::Role::TextInput,placeholder,
            Some(semantic::Route::Input(semantic::InputKind::Query)),
            Some(self.query_input.read(cx).focus.clone()),frame)
            .value(self.query_input.read(cx).buffer.text.clone()).into_any_element();
        let query = self.with_search_clear(query, self.query_input.clone(), frame, &theme, cx);
        let submit = Some(self.icon_button("search",fm_settings::localization::tr("查询"),|s,cx|s.submit_search_panel(cx),cx));
        chrome::navigation_with_sidebar(controls, self.render_path_surface(frame,w,cx),
            self.render_main_search_scope(frame,cx),
            query,submit,width,self.main_sidebar_width(width,Density::for_width(width),cx),&theme)
            .into_any_element()
    }

    fn render_main_search_scope(&self, frame: &semantic::Frame, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme.read(cx).clone();
        let node = 68710;
        let focus = self.semantic_focus(node,cx);
        let keyboard_focus = focus.clone();
        let scope = self.effective_search_scope(cx);
        let scope_label = match scope {
            SearchScope::Directory => fm_settings::localization::tr("当前文件夹"),
            SearchScope::Subtree => fm_settings::localization::tr("当前文件夹及子文件夹"),
            SearchScope::Global => fm_settings::localization::tr("全局"),
        };
        let filtered = self.tabs[self.active].options.query.is_some() || self.tabs[self.active].options.search.is_some();
        let pending_scope = scope != self.tabs[self.active].search_scope;
        let pending_query = self.query_input.read(cx).buffer.text
            != self.tabs[self.active].options.query.as_deref().unwrap_or("");
        let scope_label = if pending_scope || pending_query {
            let accepted = if !filtered { fm_settings::localization::tr("当前文件夹") } else {
                match self.tabs[self.active].search_scope {
                    SearchScope::Directory => fm_settings::localization::tr("当前文件夹"),
                    SearchScope::Subtree => fm_settings::localization::tr("当前文件夹及子文件夹"),
                    SearchScope::Global => fm_settings::localization::tr("全局"),
                }
            };
            format!("{scope_label} · {} · {}：{accepted}",
                fm_settings::localization::tr("待提交"),fm_settings::localization::tr("当前结果"))
        } else if filtered {
            format!("{scope_label} \u{b7} {}", fm_settings::localization::tr("\u{7b5b}\u{9009}"))
        } else { scope_label.to_owned() };
        let label = format!("{}: {scope_label}", fm_settings::localization::tr("搜索范围"));
        // Scope identity stays stable after submission; the label reports applied conditions.
        let icon = match scope {
            SearchScope::Directory => chrome::Icon::SearchFolder { filled: false },
            SearchScope::Subtree => chrome::Icon::SearchFolder { filled: true },
            SearchScope::Global => chrome::Icon::Drive,
        };
        let trigger = chrome::action("main-search-scope",label.clone(),
            icon,false,true,self.approved_chrome.current_main==Some("search-scope-menu")&&self.current_chrome_menu().is_some(),&theme)
            .h(px((chrome::metrics(&theme).input_height-2.).max(0.)))
            .child(ui_style::glyph(ui_catalog::Glyph::ChevronDown,chrome::ChromeRoles::CHEVRON,theme.text))
            .track_focus(&focus)
            .on_click(cx.listener(|s,event:&ClickEvent,_,cx| {
                if !event.is_keyboard() { s.queue_main_menu("search-scope-menu",cx); }
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(move |s,event:&KeyDownEvent,w,cx| {
                if keyboard_focus.is_focused(w) && !event.is_held
                    && matches!(event.keystroke.key.as_str(),"enter"|"space"|"down") {
                    s.queue_main_menu("search-scope-menu",cx);
                    cx.stop_propagation();
                }
            }));
        let weak = cx.entity().downgrade();
        let measured_popup=self.current_chrome_menu().map(|popup|popup.entity_id());
        let trigger = div().relative().flex().items_center().child(trigger).child(
            canvas(move |bounds,_,cx| {
                let anchor=bounds.bottom_left();
                let weak=weak.clone();
                cx.defer(move |cx| {
                    let _=weak.update(cx,|s,cx| { s.update_main_popup_trigger("search-scope-menu",bounds,anchor,measured_popup,cx); });
                });
            },|_,_,_,_| {}).absolute().size_full()
        );
        semantic::element(trigger,node,1,fm_platform_windows::accessibility::Role::Button,label,
            Some(semantic::Route::Button {key:"search-scope-menu",
                run:std::rc::Rc::new(|s,cx|s.queue_main_menu("search-scope-menu",cx))}),Some(focus),frame)
            .checked(self.approved_chrome.current_main==Some("search-scope-menu")&&self.current_chrome_menu().is_some())
            .into_any_element()
    }
    /// The address star toggles this eligible directory; browse/reorder through the strip.
    pub(crate) fn navigation_with_bookmark_toggle(&self, field: AnyElement, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let theme=self.theme.read(cx).clone();
        if !self.is_primary || self.tabs[self.active].kind!=TabKind::Directory
            || !chrome::address_bookmark_fits(width,chrome::metrics(&theme).gap,true) {return field;}
        let checked=self.current_bookmark_id(cx).is_some();
        let git=self.git_indicator(width,cx);
        let enabled=self.current_bookmark_directory().is_some() && self.preferences.read(cx).sidebar_writable();
        let label=fm_settings::localization::tr(if checked {"移除当前目录书签"}else{"为当前目录添加书签"});
        let node=68717;
        let focus=self.semantic_focus(node,cx); let key_focus=focus.clone();
        let frame=self.accessibility_frame.as_ref().expect("current frame");
        let run:semantic::Command=std::rc::Rc::new(|s,cx|s.toggle_current_bookmark(cx));
        let trigger=chrome::action("bookmark-current-toggle",label,
            if checked {chrome::Icon::FavoriteStarFill}else{chrome::Icon::FavoriteStar},false,enabled,checked,&theme)
            .track_focus(&focus).tab_stop(enabled)
            .on_click(cx.listener(move|s,e:&ClickEvent,_,cx|if enabled && !e.is_keyboard(){s.toggle_current_bookmark(cx);cx.stop_propagation();}))
            .on_key_down(cx.listener(move|s,e:&KeyDownEvent,w,cx|{
                if enabled && key_focus.is_focused(w)&&matches!(e.keystroke.key.as_str(),"enter"|"space") {
                    if !e.is_held{s.toggle_current_bookmark(cx);}cx.stop_propagation();
                }
            }));
        let button=semantic::element(trigger,node,1,fm_platform_windows::accessibility::Role::Button,label,
            Some(semantic::Route::Button{key:"bookmark-current-toggle",run}),Some(focus),frame)
            .checked(checked).disabled(!enabled).into_any_element();
        div().w_full().min_w_0().flex().items_center().gap(px(chrome::metrics(&theme).gap*0.5))
            .child(div().flex_1().min_w_0().child(field)).children(git).child(div().flex_none().child(button)).into_any_element()
    }
    pub(crate) fn render_main_popup_button(&self,key:&'static str,node:u64,label:&'static str,
        icon:chrome::Icon,cx:&mut Context<Self>)->AnyElement {
        self.render_main_popup_button_sized(key,node,label,icon,false,cx)
    }
    pub(crate) fn render_pin_tools_button(&self,compact:bool,cx:&mut Context<Self>)->AnyElement {
        self.render_main_popup_button_sized("pin-tools-menu",68712,fm_settings::localization::tr("固定目录操作"),
            crate::ui_catalog::Glyph::More.into(),compact,cx)
    }
    fn render_main_popup_button_sized(&self,key:&'static str,node:u64,label:&'static str,
        icon:chrome::Icon,compact_action:bool,cx:&mut Context<Self>)->AnyElement {
        let frame=self.accessibility_frame.as_ref().expect("current frame");
        let t=self.theme.read(cx).clone();
        let focus=self.semantic_focus(node,cx);let key_focus=focus.clone();
        let bookmark_open = key == "bookmark-menu" &&
            (self.approved_chrome.pending_main == Some(key) ||
             (self.approved_chrome.current_main == Some(key) && self.current_chrome_menu().is_some()));
        let trigger=chrome::action_with_pending_tooltip(key,label,icon,matches!(key,"filter-menu"|"page-search-mode"),true,
            bookmark_open,false,false,!bookmark_open,&t)
            .when(compact_action,|d|d.w(px(12.)).min_w(px(12.)).px(px(0.)))
            .when(matches!(key,"filter-menu"|"page-search-mode"),|d|d.child(ui_style::glyph(ui_catalog::Glyph::ChevronDown,chrome::ChromeRoles::CHEVRON,t.muted)))
            .track_focus(&focus).tab_stop(true)
            .on_click(cx.listener(move|s,e:&ClickEvent,_,cx|{if !e.is_keyboard(){if key=="filter-menu" {s.begin_main_filter(cx);} else {s.queue_main_menu(key,cx);}}cx.stop_propagation();}))
            .on_key_down(cx.listener(move|s,e:&KeyDownEvent,w,cx|{
                if key_focus.is_focused(w)&&matches!(e.keystroke.key.as_str(),"enter"|"space"|"down"){
                    if !e.is_held{if key=="filter-menu" {s.begin_main_filter(cx);} else {s.queue_main_menu(key,cx);}}cx.stop_propagation();
                }
            }));
        let weak=cx.entity().downgrade();
        let measured_popup=self.current_chrome_menu().map(|popup|popup.entity_id());
        let trigger=div().relative().flex().items_center().child(trigger).child(
            canvas(move|bounds,_,cx|{let anchor=bounds.bottom_left();let weak=weak.clone();
                cx.defer(move|cx|{let _=weak.update(cx,|s,cx|{s.update_main_popup_trigger(key,bounds,anchor,measured_popup,cx);});});
            },|_,_,_,_|{}).absolute().size_full());
        let button=semantic::element(trigger,node,1,fm_platform_windows::accessibility::Role::Button,label,
            Some(semantic::Route::Button{key,run:std::rc::Rc::new(move|s,cx|{if key=="filter-menu" {s.begin_main_filter(cx);} else {s.queue_main_menu(key,cx);}})}),Some(focus),frame).into_any_element();
        button
    }

    pub(crate) fn render_search_page_navigation(&self,width:f32,frame:&semantic::Frame,w:&mut Window,cx:&mut Context<Self>)->AnyElement {
        use fm_settings::search_preferences::GlobalSearchMode as Mode;
        let theme=self.theme.read(cx).clone();let panel=self.active_search_panel(cx);
        let tab = &self.tabs[self.active];
        let page = tab.search_page.as_ref().map(|binding| &binding.editor);
        let body = page.and_then(|page| page.read(cx).body_view());
        let query = if let Some(body) = &body {
            body.update(cx, |view,cx| view.navigation_query(frame,w,cx))
        } else {
            search_ui::SearchPanel::page_header_query(&panel,frame,w,cx)
        };
        let query = if let Some(page) = page {
            self.with_search_clear(query, page.read(cx).visible_query(cx), frame, &theme, cx)
        } else {query};
        let query_focused = page.is_some_and(|page| page.read(cx).visible_query(cx).read(cx).focus.is_focused(w));
        let mode = page.map(|page| {
            let current = page.read(cx).content_mode(cx);
            let label = match current {
                Mode::Files => "文件名",
                Mode::Text => "正文",
                Mode::Both => "文件名与正文",
            };
            self.render_main_popup_button("page-search-mode",55006,
                fm_settings::localization::tr(label), chrome::Icon::SearchContent(current), cx)
        });
        let stop = body.is_none() && tab.session.state == LoadState::Loading;
        let session = tab.session.id;
        let command = if stop { ui_catalog::CommandId::SearchCancel } else { ui_catalog::CommandId::SearchSubmit };
        let spec = command.spec();
        let submit = self.search_page_action("search", spec.label, spec.icon.expect("query action glyph"),
            frame, &theme, std::rc::Rc::new(move |host, cx| {
            let tab = &host.tabs[host.active];
            if tab.session.id != session { return; }
            if stop {
                if tab.session.state == LoadState::Loading {
                    panel.update(cx, |panel, cx| panel.cancel_query(cx));
                }
            } else if let Some(body) = &body {
                body.update(cx, |view, cx| view.submit_visible(cx));
            } else if let Some(binding) = &tab.search_page {
                binding.editor.update(cx, |page, cx| page.submit(cx));
            }
        }), cx);
        let prefix = self.tabs[self.active].options.index_directory.as_ref().map(|scope| {
            let path = &scope.directory.path;
            let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned();
            let full_path = path.display().to_string();
            let hint_theme = theme.clone();
            let name_width = crate::ui_elided_label::tab_title_width(
                &name, theme.font_size, ui_style::font(&theme), rgb(theme.muted).into(), w,
            ).ceil().min(116.);
            div().id("search-index-directory").max_w(px(180.)).min_w_0().flex().items_center()
                .gap(px(theme.gap * 0.5)).pl(px(4.)).text_color(rgb(theme.muted))
                .tooltip(move |_,cx| cx.new(|_| ui_style::Hint{text:full_path.clone(),theme:hint_theme.clone()}).into())
                .child(ui_style::glyph(ui_catalog::Glyph::Folder, 14., theme.accent))
                .child(div().w(px(name_width)).min_w_0().overflow_hidden().child(crate::ui_elided_label::label(
                    name, theme.font_size, crate::ui_elided_label::Elide::Middle)))
                .child(self.search_page_action("page-clear-folder", fm_settings::localization::tr("清除目录范围"),
                    ui_catalog::Glyph::Close, frame, &theme, std::rc::Rc::new(Self::clear_search_index_directory), cx))
                .into_any_element()
        });
        let editor = self.address_field(&theme, &chrome::metrics(&theme), cx)
            .when(query_focused, |field| field.border_color(rgb(theme.accent)));
        self.render_query_navigation(self.main_navigation_controls(cx),
            self.main_sidebar_width(width,Density::for_width(width),cx), editor, prefix, query, mode, submit, &theme)
    }
    fn with_search_clear(&self, field: AnyElement, editor: Entity<input::Input>,
        frame: &semantic::Frame, theme: &ThemeSnapshot, cx: &mut Context<Self>) -> AnyElement {
        let tab = &self.tabs[self.active];
        let session = tab.session.id;
        let folder = tab.kind == TabKind::Directory;
        let input = editor.read(cx);
        if input.buffer.marked.is_some() || (input.buffer.text.is_empty()
            && !(folder && tab.options.query.as_ref().is_some_and(|query| !query.is_empty()))) {
            return field;
        }
        let clear = self.search_page_action("clear-search", fm_settings::localization::tr("清除搜索"),
            ui_catalog::Glyph::Close, frame, theme, std::rc::Rc::new(move |host, cx| {
                if host.tabs[host.active].session.id != session || editor.read(cx).buffer.marked.is_some() { return; }
                let focus = editor.read(cx).focus.clone();
                let filtered = host.search_filter_applied();
                if record_enabled() {
                    record(serde_json::json!({"event":"search_clear","session":session,
                        "scope":format!("{:?}",host.tabs[host.active].search_scope),"keep_filters":filtered}));
                }
                if folder && !filtered && (host.tabs[host.active].options.query.is_some()
                    || host.search_panel.read(cx).owns_folder_filter(session)) {
                    host.clear_search(cx);
                } else {
                    // Dedicated global and text search inputs own cancellation and debounce.
                    editor.update(cx, |input, cx| {
                        input.buffer = TextBuffer::default();
                        cx.notify();
                    });
                    // Folder editors can be Enter-only. Submit the remaining
                    // conditions now, using the same validation as typing Enter.
                    if folder && filtered { host.submit_search_panel(cx); }
                }
                // The button disappears during this update. Return focus on the next
                // frame for pointer, keyboard and accessibility invocation alike.
                host.restore_list_focus = false;
                if let Some(handle) = host.session_window {
                    let owner = cx.weak_entity();
                    cx.defer(move |cx| {
                        let _ = cx.update_window(handle, |_, window, _| {
                            window.on_next_frame(move |window, cx| {
                                if let Some(host) = owner.upgrade() {
                                    let host = host.read(cx);
                                    if host.tabs[host.active].session.id == session {
                                        window.focus(&focus);
                                    }
                                }
                            });
                        });
                    });
                }
            }), cx);
        div().size_full().min_w_0().flex().items_center()
            .child(div().flex_1().min_w_0().h_full().child(field))
            .child(div().flex_none().child(clear)).into_any_element()
    }
    fn search_page_action(&self, id: &'static str, label: &'static str, icon: ui_catalog::Glyph,
        frame: &semantic::Frame, theme: &ThemeSnapshot, run: semantic::Command, cx: &mut Context<Self>) -> AnyElement {
        let node = button_ids::node(id);
        let focus = self.semantic_focus(node, cx);
        let key_focus = focus.clone();
        let click = run.clone();
        let keyboard = run.clone();
        let action = chrome::action(id, label, icon.into(), false, true, false, theme)
            .track_focus(&focus).tab_stop(true)
            .on_click(cx.listener(move |host, event: &ClickEvent, _, cx| {
                if !event.is_keyboard() { click(host, cx); }
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(move |host, event: &KeyDownEvent, window, cx| {
                if key_focus.is_focused(window) && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    if !event.is_held { keyboard(host, cx); }
                    cx.stop_propagation();
                }
            }));
        semantic::element(action, node, 1, fm_platform_windows::accessibility::Role::Button,
            label, Some(semantic::Route::Button { key: id, run }), Some(focus), frame).into_any_element()
    }
    pub(crate) fn render_query_navigation(&self, controls: Vec<AnyElement>, sidebar_width: f32, editor: Div,
        prefix: Option<AnyElement>, query: AnyElement, mode: Option<AnyElement>, submit: AnyElement,
        theme: &ThemeSnapshot) -> AnyElement {
        let m = chrome::metrics(theme);
        let editor = editor.gap(px(m.gap * 0.5)).pr(px(m.gap * 0.5)).children(prefix)
            .child(div().flex_1().min_w_0().h(px(m.input_height - 2.)).flex().items_center().child(query))
            .children(mode.map(|control| div().flex_none().child(control)))
            .child(div().flex_none().child(submit)).into_any_element();
        chrome::location_navigation_with_sidebar(controls, editor, sidebar_width, theme).into_any_element()
    }
    pub(crate) fn render_main_sidebar(
        &mut self,density:Density,viewport_width:f32,frame:&semantic::Frame,cx:&mut Context<Self>,
    )->AnyElement {
        let theme=self.theme.read(cx).clone();
        let compact=!density.sidebar_labels();
        let toggle=self.sidebar_retract_button(62410,frame,cx);
        let displayed=self.main_sidebar_width(viewport_width,density,cx);
        if self.main_sidebar_retracted(cx) && displayed<=crate::sidebar::motion::COLLAPSED+0.5 {
            return chrome::sidebar(vec![toggle],Density::Rail,&theme).w(px(28.)).into_any_element();
        }
        let home=self.main_sidebar_link(62000,fm_settings::localization::tr("主页"),chrome::Icon::Home,self.tabs[self.active].kind==TabKind::Home,compact,None,
            None,std::rc::Rc::new(|s,cx|s.open_home_page(cx)),frame,cx);
        let home = if compact {
            div().w_full().flex().flex_col().items_center().child(toggle).child(home)
        } else {
            div().w_full().flex().items_center().gap(px(3.))
                .child(div().flex_1().min_w_0().child(home)).child(toggle)
        }.into_any_element();
        let expanded=self.main_sidebar_expanded_width(viewport_width,density,cx);
        let mut groups=vec![home];
        for group in self.sidebar_group_order(cx) {
            use fm_settings::sidebar::Group;
            let body=match group {
                Group::Pins=>div().mt(px(if compact {0.}else{6.})).flex_shrink_0().child(self.render_pins(compact,expanded,frame,cx)).into_any_element(),
                Group::Drives=>self.render_main_drives(density,frame,cx),
                Group::Tags=>self.render_tag_sidebar(density,frame,cx),
                Group::Cloud=>self.render_cloud_sidebar(density,frame,cx),
                Group::Devices=>self.render_devices_sidebar(density,frame,cx),
                Group::Tools=>chrome::sidebar_group(self.sidebar_group_heading(Group::Tools,fm_settings::localization::tr("系统工具"),chrome::Icon::Tools,None,density,frame,cx),
                    if self.sidebar_collapsed(Group::Tools,cx){Vec::new()}else{vec![
                        self.main_sidebar_link(935,fm_settings::localization::tr("回收站"),chrome::Icon::RecycleBin,self.tabs[self.active].kind==TabKind::Recycle,compact,Some(Group::Tools),
                            Some(workspace_host::SidebarDestination::RecycleBin),
                            std::rc::Rc::new(|s,cx|s.open_recycle_page(cx)),frame,cx),
                        self.main_sidebar_link(55004,fm_settings::localization::tr("全局搜索"),ui_catalog::Glyph::Search.into(),self.tags.mode == crate::host_tags::Mode::Closed && self.tabs[self.active].kind==TabKind::Search,compact,Some(Group::Tools),
                            Some(workspace_host::SidebarDestination::GlobalSearch),
                            std::rc::Rc::new(|s,cx|s.open_global_search_page(cx)),frame,cx),
                        self.main_sidebar_link(55005,fm_settings::localization::tr("磁盘空间分析"),ui_catalog::Glyph::SpaceMap.into(),self.tabs[self.active].kind==TabKind::Space,compact,Some(Group::Tools),
                            None,
                            std::rc::Rc::new(|s,cx|s.open_space_picker(cx)),frame,cx),
                        div().w_full().flex().items_center().gap(px(3.))
                            .child(div().flex_1().min_w_0().child(self.sidebar_command("settings",
                                fm_settings::localization::tr("设置"), |s,cx|s.open_settings(cx), compact, cx)))
                            .when(!compact, |row| row.child(self.sidebar_retract_button(62411, frame, cx)))
                            .into_any_element(),
                    ]},false,&theme).into_any_element(),
            };
            groups.push(self.sidebar_group_section(group,body,cx));
        }
        // Every group is a nonshrinking child in one vertical scroll container.
        let body=chrome::sidebar(groups,density,&theme).w_full().h_auto().flex_1()
            // The shell owns the continuous frame beneath expanded, moving and collapsed rows.
            .on_drag_move(cx.listener(|s,e:&DragMoveEvent<crate::sidebar::GroupDrag>,_,cx| {
                let drag=e.drag(cx).clone();s.preview_sidebar_group(&drag,f32::from(e.event.position.y),cx);
            }))
            .on_drop(cx.listener(|s,drag:&crate::sidebar::GroupDrag,w,cx| {
                s.preview_sidebar_group(drag,f32::from(w.mouse_position().y),cx);
                s.move_sidebar_group(drag,cx);cx.stop_propagation();
            }))
            .on_mouse_down(MouseButton::Right,cx.listener(|s,e:&MouseDownEvent,w,cx|{s.sidebar_context(None,e.position,w,cx);cx.stop_propagation();}));
        div().w(px(displayed)).h_full().min_h_0().flex_none().overflow_hidden().relative()
            .child(div().w(px(expanded)).h_full().flex().flex_col().child(body))
            .into_any_element()
    }

    pub(crate) fn main_sidebar_link(&self,node:u64,label:&str,icon:chrome::Icon,selected:bool,
        compact:bool,group:Option<fm_settings::sidebar::Group>,destination:Option<workspace_host::SidebarDestination>,
        run:semantic::Command,frame:&semantic::Frame,cx:&mut Context<Self>)->AnyElement {
        let theme=self.theme.read(cx).clone();
        let t=&theme;
        let focus=self.semantic_focus(node,cx);
        let keyboard_focus=focus.clone();
        let mouse=run.clone();let keyboard=run.clone();let context=run.clone();let context_label=label.to_owned();
        let recycle_target = matches!(&destination, Some(workspace_host::SidebarDestination::RecycleBin));
        let drag=destination.map(|destination| workspace_host::SidebarDrag::new(self, destination, label, icon, cx));
        semantic::element(chrome::sidebar_item(("main-sidebar",node),label.to_owned(),
            icon.render(t, crate::sidebar::presentation::metrics(t).icon,
                if selected || t.explorer && matches!(icon, chrome::Icon::Shared(ui_catalog::Glyph::Search | ui_catalog::Glyph::SpaceMap)) {
                    t.accent
                } else { t.text }).into_any_element(),selected,
            if compact {Density::Rail} else {Density::Full},t)
            .when(group == Some(fm_settings::sidebar::Group::Tools),|d|d.h(px(chrome::sidebar_tool_height(t))))
            .when(recycle_target, |row| self.recycle_file_drop_target(row, CommandOrigin::Sidebar, 3, cx))
            .when_some(drag, |row, drag| row.on_drag(drag, workspace_host::SidebarDrag::preview))
            .on_mouse_down(MouseButton::Right,cx.listener(move|s,e:&MouseDownEvent,w,cx|{
                s.sidebar_item_context(group,&context_label,context.clone(),e.position,w,cx);cx.stop_propagation();
            }))
            .track_focus(&focus).tab_stop(true)
            .on_click(cx.listener(move|s,event:&ClickEvent,_,cx|{
                if !event.is_keyboard(){mouse(s,cx);}cx.stop_propagation();
            }))
            .on_key_down(cx.listener(move|s,event:&KeyDownEvent,w,cx|{
                if keyboard_focus.is_focused(w)&&matches!(event.keystroke.key.as_str(),"enter"|"space"){
                    if !event.is_held{keyboard(s,cx);}cx.stop_propagation();
                }
            })),node,1,fm_platform_windows::accessibility::Role::Button,label.to_owned(),
            Some(semantic::Route::Button{key:"main-sidebar",run}),Some(focus),frame).sidebar_row_focus().description(selected.then(||fm_settings::localization::tr("当前标签").to_owned())).into_any_element()
    }
    pub(crate) fn file_history_visible(&self,cx:&App)->bool {
        let tab=&self.tabs[self.active];
        let directory=tab.kind==TabKind::Directory;
        history_surface::visible(self.is_primary, tab.kind==TabKind::Search,
            tab.kind==TabKind::Settings && self.preferences.read(cx).category==2,
            directory && (self.advanced_search || self.search_panel.read(cx).folder_popup_open()),
            directory && (tab.options.query.is_some() || tab.options.search.is_some()
                || !self.query_input.read(cx).buffer.text.is_empty()))
    }
    pub(crate) fn render_main_recent(&self,frame:&semantic::Frame,cx:&mut Context<Self>)->AnyElement {
        if !self.file_history_visible(cx) { return div().into_any_element(); }
        let theme=self.theme.read(cx).clone();
        let t=&theme;
        let feedback=self.compact_operation_feedback(cx);
        let summary=feedback.details.unwrap_or_else(||feedback.label.clone());
        let visible_feedback=(!feedback.label.is_empty() && feedback.kind!=crate::operation_feedback_model::Kind::Idle).then_some(feedback.label);
        let ink = match feedback.kind {
            crate::operation_feedback_model::Kind::Active => crate::notification_card::status_ink(t, false, false),
            _ => t.muted,
        };
        
        let count=self.history_panel.read(cx).record_count();
        let tooltip_theme=theme.clone();
        let node=button_ids::node("operation-history");
        let focus=self.semantic_focus(node,cx);let keyboard_focus=focus.clone();
        let run:semantic::Command=std::rc::Rc::new(|s,cx|{
            s.toggle_operation_details(cx);
        });
        let mouse=run.clone();let keyboard=run.clone();
        let recent=semantic::element(div().id("main-recent-operation").h(px((crate::chrome_ui::status_height(t) - 3.).max(22.))).max_w(px((t.details_font_size * 16.).max(190.)))
            .min_w_0().flex().items_center().gap(px(t.gap)).px(px(t.gap))
            .rounded(px(ui_style::CornerRadii::new(t).control)).when(self.show_history,|d|d.bg(ui_style::surface(t,t.selected))).cursor_pointer().hover(|d|d.bg(ui_style::surface(t,t.hover)))
            .child(ui_style::glyph(ui_catalog::Glyph::History,11.,t.muted)
                .size(px(11.)).line_height(px(11.)))
            .child(div().min_w_0().truncate().child(fm_settings::localization::tr("操作记录")))
            .child(div().px(px(t.gap*0.5)).rounded(px(ui_style::CornerRadii::new(t).control))
                .when(!t.explorer, |d| d.bg(ui_style::surface(t,t.selected)).text_color(rgb(t.accent)))
                .child(count.to_string()))
            .child(ui_style::glyph(if self.show_history{ui_catalog::Glyph::Up}else{ui_catalog::Glyph::ChevronDown},10.,t.muted))
            .tooltip(move|_,cx|cx.new(|_|ui_style::Hint{
                text:summary.clone(),theme:tooltip_theme.clone(),
            }).into())
            .track_focus(&focus).tab_stop(true)
            .on_click(cx.listener(move|s,e:&ClickEvent,_,cx|{if !e.is_keyboard(){mouse(s,cx);}cx.stop_propagation();}))
            .on_key_down(cx.listener(move|s,e:&KeyDownEvent,w,cx|{
                if keyboard_focus.is_focused(w)&&matches!(e.keystroke.key.as_str(),"enter"|"space"){
                    if !e.is_held{keyboard(s,cx);}cx.stop_propagation();
                }
            })),node,1,fm_platform_windows::accessibility::Role::Button,
            fm_settings::localization::tr("操作记录").to_owned(),Some(semantic::Route::Button{key:"operation-history",run}),Some(focus),frame)
            .expanded(self.show_history).into_any_element();
        div().min_w_0().flex().items_center().gap(px(t.gap * 0.5))
            .when_some(visible_feedback,|d,label|d.child(semantic::element(
                div().min_w_0().max_w(px(360.)).truncate().text_size(px(t.details_font_size)).text_color(rgb(ink)).child(label.clone()),
                54011,1,fm_platform_windows::accessibility::Role::Label,label,None,None,frame)))
            .child(recent)
            .into_any_element()
    }

}
