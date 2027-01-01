//! Settings-only presentation and transient disclosure/drag state.
//! Committed values always live in shared_preferences, including numeric input.
use crate::{Browser, input, semantic, ui_catalog::Glyph, ui_style};
use fm_contracts::{Skin, ThemeSnapshot};
use fm_platform_windows::accessibility::Role;
use gpui::{prelude::*, *};

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct RevealRequest {
    id: u64,
    generation: u64,
    offset: Point<Pixels>,
}

pub(crate) enum SettingsActionState {
    Checked(bool),
    MenuChoice(bool),
    Expanded(bool),
    Primary,
}

/// Input modality belongs to this settings presentation, never to saved preferences.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SettingsInput {
    #[default]
    Keyboard,
    Pointer,
}
impl SettingsInput {
    pub(crate) fn focus_visible(self) -> bool { self == Self::Keyboard }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum MenuScrollArea { Branch(Option<u64>), Library, Hidden }

pub(crate) struct SettingsUi {
    pub menu_scrolls: std::collections::BTreeMap<MenuScrollArea,ScrollHandle>,
    pub menu_rail_grabs: std::collections::BTreeMap<MenuScrollArea,std::rc::Rc<std::cell::Cell<Option<f32>>>>,
    pub menu_path: Vec<u64>,
    pub menu_selected: Option<u64>,
    pub menu_drag_placement: Option<crate::shell_ui::context_menu::editor::MenuPlacement>,
    pub menu_label: Entity<input::Input>,
    pub menu_filter: Entity<input::Input>,
    pub menu_feedback: Option<String>,
    pub menu_edit: Option<crate::shell_ui::context_menu::editor::editing::Edit>,
    pub menu_popup: Option<(crate::shell_ui::context_menu::editor::editing::Target, Point<Pixels>)>,
    pub release_notes_open: bool,
    pub diagnostic_feedback: Option<String>,
    pub diagnostic_logs_open: bool,
    pub mcp_setup: crate::mcp::clients::Setup,
    pub quick_setup: Option<super::quick_setup::Step>,
    pub setup_index_details: bool,
    pub advanced_integration_open: bool,
    pub live_write_budget: Entity<input::Input>,
    pub live_free_reserve: Entity<input::Input>,
    pub input: SettingsInput,
    pub page_category: Option<usize>,
    pub page_entry: ui_style::PopupAnimation,
    pub settings_search: super::settings_search::State,
    pub list_shortcut: Option<std::rc::Rc<dyn Fn(&KeyDownEvent, &mut App)>>,
    pub(super) shortcut_edit: Option<super::shortcuts::Capture>,
    pub(super) shortcut_feedback: Option<(crate::shortcuts::Command, crate::shortcuts::Conflict)>,
    pub filter_sort: Option<super::filter_sort_page::State>,
    pub bookmark_picker: bool,
    pub bookmark_folder_edit: Option<super::bookmarks::FolderEdit>,
    pub bookmark_collapsed: std::collections::BTreeSet<u64>,
    pub bookmark_group: super::bookmarks::Group,
    pub bookmark_selection: std::collections::BTreeSet<super::bookmarks::BookmarkKey>,
    pub(super) bookmark_marquee: super::list_selection::State<super::bookmarks::BookmarkKey>,
    pub bookmark_drag_key: Option<super::bookmarks::BookmarkKey>,
    pub bookmark_tree_scroll: ScrollHandle,
    pub bookmark_filter: Entity<input::Input>,
    pub history_filter: Entity<input::Input>,
    pub history_range: super::history::HistoryRange,
    pub history_scope: super::history::SearchScope,
    pub history_expanded: std::collections::BTreeSet<u32>,
    pub history_period: Option<(u32, Option<u16>)>,
    pub history_selection: std::collections::BTreeSet<super::history::VisitKey>,
    pub(super) history_marquee: super::list_selection::State<super::history::VisitKey>,
    pub history_period_scroll: ScrollHandle,
    pub unsaved_skin: Option<fm_settings::skin::SkinDocument>,
    pub startup_picker: Option<Task<()>>,
    pub(super) tools: super::external_tools::State,
    pub compat_picker: Option<Task<()>>,
    pub compat_selected: Option<String>,
    pub compat_notice: Option<&'static str>,
    pub default_pin_locations: Option<[Option<fm_contracts::LocatedFile>; fm_settings::DefaultPinnedFolder::ALL.len()]>,
    pub default_pin_lookup: Option<Task<()>>,
    pub picker_open: Option<u64>,
    pub picker_focus: Option<u64>,
    pub picker_generation: u64,
    pub picker_anchor: Option<Bounds<Pixels>>,
    pub picker_scroll: ScrollHandle,
    pub search_index: super::search_page::SearchIndexPageState,
    pub backup_open: bool,
    pub backup_task: Option<Task<()>>,
    pub backup_status: Option<Result<fm_operations::coordinator::backup::BudgetUsage, String>>,
    pub(super) operation_history_limit: super::operation_bindings::OperationHistoryLimit,
    top_tab_title_limit: super::general::TabTitleLimit,
    pane_tab_title_limit: super::general::TabTitleLimit,
    pub new_type_extension: Entity<input::Input>,
    pub new_type_error: Option<(String, String)>,
    pub(super) search_rank_extension: Entity<input::Input>,
    pub(super) search_rank_error: Option<(String, String)>,
    pub color_picker_open: bool,
    pub(crate) wallpaper_editor: Option<super::wallpaper_editor::WallpaperEditor>,
    pub preview_viewport: Size<Pixels>,
    pub shared_preview: super::preview::PreviewState,
    pub skin_preview: Option<super::preview::PreviewState>,
    pub skin_refresh_subscriptions: Vec<Subscription>,
    pub skin_editor: Option<Entity<crate::shared_preferences::skin_editor::SkinEditor>>,
    pub skin_editor_subscription: Option<Subscription>,
    pub effects_open: bool,
    pub columns_open: bool,
    pub pending_reveal: Option<RevealRequest>,
    reveal_generation: u64,
    opacity_input: Entity<input::Input>,
    opacity_bounds: Option<Bounds<Pixels>>,
    opacity_drag: Option<u8>,
    applied_opacity: u8,
    pub(super) material_sliders: std::collections::BTreeMap<
        &'static str,
        (
            std::rc::Rc<std::cell::RefCell<Option<Bounds<Pixels>>>>,
            std::rc::Rc<std::cell::Cell<bool>>,
        ),
    >,
    _input_subscription: Subscription,
    _preference_subscription: Subscription,
}

impl SettingsUi {
    pub(super) fn tab_title_limit(&self, pane: bool) -> &super::general::TabTitleLimit {
        if pane { &self.pane_tab_title_limit } else { &self.top_tab_title_limit }
    }

    pub(crate) fn dismiss_picker(&mut self, restore: bool) {
        self.picker_focus = if restore { self.picker_open } else { None };
        self.picker_open = None; self.picker_anchor = None;
        self.picker_generation = self.picker_generation.wrapping_add(1);
    }
    pub fn new(
        preferences: Entity<crate::shared_preferences::State>,
        theme: Entity<ThemeSnapshot>,
        cx: &mut Context<Self>,
    ) -> Self {
        let menu_label=cx.new(|cx|input::Input::new("分组名称",theme.clone(),cx));
        let menu_filter = cx.new(|cx| {
            let mut field = input::Input::new("搜索操作或软件", theme.clone(), cx);
            field.role = input::InputRole::SettingsControl;
            field.search_context_menu = true;
            field.chrome = false;
            field
        });
        cx.observe(&menu_filter, |ui, _, cx| {
            if let Some(scroll) = ui.menu_scrolls.get(&MenuScrollArea::Library) {
                scroll.set_offset(point(px(0.), px(0.)));
            }
            cx.notify();
        }).detach();
        let applied_opacity = preferences.read(cx).prefs.background_opacity;
        let opacity_input = cx.new(|cx| {
            let mut input = input::Input::new("15–100", theme.clone(), cx);
            input.buffer.text = applied_opacity.to_string();
            input.role = input::InputRole::SettingsOverviewControl;
            input
        });
        let prefs = preferences.clone();
        let input_subscription = cx.observe(&opacity_input, move |_, input, cx| {
            let input = input.read(cx);
            if input.buffer.marked.is_none() {
                if let Some(value) = super::layout::opacity_value(&input.buffer.text) {
                    if prefs.read(cx).prefs.background_opacity != value {
                        prefs.update(cx, |state, cx| {
                            state.change(|p| p.background_opacity = value, cx)
                        });
                    }
                }
            }
            cx.notify();
        });
        let preference_subscription = cx.observe(&preferences, |s, prefs, cx| {
            if s.filter_sort.as_mut().is_some_and(|page| page.refresh(prefs.read(cx))) { cx.notify(); }
            s.operation_history_limit.sync(prefs.read(cx).prefs.operations.history_limit, cx);
            s.top_tab_title_limit.sync(prefs.read(cx).prefs.workspace.tab_title_limit, cx);
            s.pane_tab_title_limit.sync(prefs.read(cx).prefs.workspace.pane_tab_title_limit, cx);
            let value = prefs.read(cx).prefs.background_opacity;
            if s.applied_opacity != value {
                s.applied_opacity = value;
                s.opacity_input.update(cx, |input, cx| {
                    input.buffer = fm_contracts::TextBuffer::default();
                    input.buffer.text = value.to_string();
                    let end = input.buffer.text.len();
                    input.buffer.selection = end..end;
                    input.buffer.anchor = end;
                    cx.notify();
                });
                cx.notify();
            }
        });
        let bookmark_filter=cx.new(|cx| {
            let mut input=input::Input::new("搜索名称或路径",theme.clone(),cx);
            input.role=input::InputRole::SettingsControl;
            input
        });
        let history_filter = cx.new(|cx| {
            let mut field = input::Input::new("搜索名称", theme.clone(), cx);
            field.role = input::InputRole::SettingsControl;
            field
        });
        cx.observe(&bookmark_filter, |ui, _, cx| { ui.bookmark_selection.clear(); cx.notify(); }).detach();
        cx.observe(&history_filter, |ui, _, cx| { ui.history_selection.clear(); cx.notify(); }).detach();
        let live_write_budget=cx.new(|cx|{let mut i=input::Input::new("累计快照写入预算（GiB）",theme.clone(),cx);i.buffer.text="8".into();i});
        let live_free_reserve=cx.new(|cx|{let mut i=input::Input::new("索引所在卷最小空闲余量（GiB）",theme.clone(),cx);i.buffer.text="20".into();i});
        cx.observe(&live_write_budget,|_,_,cx|cx.notify()).detach();
        cx.observe(&live_free_reserve,|_,_,cx|cx.notify()).detach();
        let operation_history_limit = super::operation_bindings::OperationHistoryLimit::new(
            preferences.read(cx).prefs.operations.history_limit, theme.clone(), cx,
        );
        let history_preferences = preferences.clone();
        cx.observe(&operation_history_limit.input, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&operation_history_limit.input, move |ui, _, _: &input::Submitted, cx| {
            ui.operation_history_limit.submit(&history_preferences, cx);
        }).detach();
        use fm_settings::workspace_policy::WorkspaceCommand;
        let top_tab_title_limit = super::general::TabTitleLimit::new(
            preferences.read(cx).prefs.workspace.tab_title_limit,
            WorkspaceCommand::SetTabTitleLimit, theme.clone(), cx,
        );
        let pane_tab_title_limit = super::general::TabTitleLimit::new(
            preferences.read(cx).prefs.workspace.pane_tab_title_limit,
            WorkspaceCommand::SetPaneTabTitleLimit, theme.clone(), cx,
        );
        for (pane, control) in [(false, &top_tab_title_limit), (true, &pane_tab_title_limit)] {
            let title_preferences = preferences.clone();
            cx.observe(&control.input, |_, _, cx| cx.notify()).detach();
            cx.subscribe(&control.input, move |ui, _, _: &input::Submitted, cx| {
                ui.tab_title_limit(pane).submit(&title_preferences, cx);
            }).detach();
        }
        let new_type_extension = cx.new(|cx| {
            let mut field = input::Input::new("", theme.clone(), cx);
            field.role = input::InputRole::SettingsControl;
            field
        });
        cx.observe(&new_type_extension, |_, _, cx| cx.notify()).detach();
        let new_file_preferences = preferences.clone();
        cx.subscribe(&new_type_extension, move |ui, _, _: &input::Submitted, cx| {
            ui.add_new_file_extension(&new_file_preferences, cx);
        }).detach();
        let search_rank_extension = cx.new(|cx| {
            let mut field = input::Input::new("", theme.clone(), cx);
            field.role = input::InputRole::SettingsControl;
            field
        });
        cx.observe(&search_rank_extension, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&search_rank_extension, move |ui, _, _: &input::Submitted, cx| {
            ui.add_search_extension(&preferences, cx);
        }).detach();
        cx.on_release(|ui, cx| {
            if let Some(editor) = ui.wallpaper_editor.take() {
                editor.release(cx);
            }
        }).detach();
        Self {
            wallpaper_editor: None,
            menu_scrolls:Default::default(),menu_rail_grabs:Default::default(),menu_path:Vec::new(),menu_selected:None,menu_drag_placement:None,menu_label,menu_filter,menu_feedback:None,menu_edit:None,menu_popup:None,release_notes_open:false,diagnostic_feedback:None,diagnostic_logs_open:false,mcp_setup:Default::default(),quick_setup:None,setup_index_details:false,advanced_integration_open:false,
            live_write_budget,live_free_reserve,
            input: SettingsInput::Keyboard,
            page_category: None,
            page_entry: Default::default(),
            settings_search: Default::default(),
            list_shortcut: None,
            shortcut_edit: None,
            shortcut_feedback: None,
            filter_sort: None,
            bookmark_picker: false,
            bookmark_folder_edit: None,bookmark_collapsed:Default::default(),
            bookmark_group: Default::default(),
            bookmark_selection: Default::default(),
            bookmark_marquee: Default::default(),
            bookmark_drag_key: None,
            bookmark_tree_scroll: ScrollHandle::new(),
            bookmark_filter, history_filter, history_range: Default::default(),
            history_scope: Default::default(), history_expanded: Default::default(),
            history_period: None, history_selection: Default::default(), history_marquee: Default::default(), history_period_scroll: ScrollHandle::new(),
            unsaved_skin: None,
            startup_picker: None,
            tools: Default::default(),
            compat_picker: None,
            compat_selected: None,
            compat_notice: None,
            default_pin_locations: None,
            default_pin_lookup: None,
            picker_open: None,
            picker_focus: None,
            picker_generation: 0,
            picker_anchor: None, picker_scroll: ScrollHandle::new(),
            search_index: Default::default(),
            backup_open: false,
            backup_task: None,
            backup_status: None,
            preview_viewport: size(px(1120.), px(700.)),
            shared_preview: super::preview::PreviewState::new(theme, cx),
            skin_preview: None,
            skin_refresh_subscriptions: Vec::new(),
            operation_history_limit,
            top_tab_title_limit,
            pane_tab_title_limit,
            new_type_extension,
            new_type_error: None,
            search_rank_extension,
            search_rank_error: None,
            color_picker_open: false,
            skin_editor: None,
            skin_editor_subscription: None,
            effects_open: false,
            columns_open: false,
            pending_reveal: None,
            reveal_generation: 0,
            opacity_input,
            opacity_bounds: None,
            opacity_drag: None,
            applied_opacity,
            material_sliders: Default::default(),
            _input_subscription: input_subscription,
            _preference_subscription: preference_subscription,
        }
    }
    fn opacity_at(&self, x: Pixels) -> Option<u8> {
        let bounds = self.opacity_bounds?;
        super::layout::opacity_at(f32::from(x - bounds.left()), f32::from(bounds.size.width))
    }
    pub(crate) fn request_reveal(&mut self, id: u64, open: bool, offset: Point<Pixels>) {
        self.reveal_generation = self.reveal_generation.wrapping_add(1);
        self.pending_reveal = open.then_some(RevealRequest {
            id,
            generation: self.reveal_generation,
            offset,
        });
    }
}

impl Browser {
    pub(crate) fn settings_focus_events(&self, body: Stateful<Div>, cx: &App) -> Stateful<Div> {
        let Some(page) = self.active_settings_presentation() else { return body; };
        let keyboard = page.clone();
        let pointer = page;
        body.capture_any_mouse_down(move |_, _, cx| pointer.update(cx, |ui, cx| {
            if ui.input != SettingsInput::Pointer { ui.input = SettingsInput::Pointer; cx.notify(); }
        })).capture_key_down(move |_, _, cx| keyboard.update(cx, |ui, cx| {
            if ui.input != SettingsInput::Keyboard { ui.input = SettingsInput::Keyboard; cx.notify(); }
        }))
    }
    pub(super) fn settings_keyboard_focus(&self, cx: &App) -> bool {
        self.active_settings_presentation().is_none_or(|page| page.read(cx).input.focus_visible())
    }
    pub(crate) fn settings_visual_action(
        &self,
        id: u64,
        label: &str,
        role: Role,
        state: SettingsActionState,
        enabled: bool,
        body: Div,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.settings_action_with_modifiers(id, label, role, state, enabled, body, move |host, _, cx| action(host, cx), cx)
    }
    pub(crate) fn settings_action_with_modifiers(
        &self,
        id: u64,
        label: &str,
        role: Role,
        state: SettingsActionState,
        enabled: bool,
        body: Div,
        action: impl Fn(&mut Self, Modifiers, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let focus = self.semantic_focus(id, cx);
        let click_focus = focus.clone();
        let key_focus = focus.clone();
        let action = std::rc::Rc::new(action);
        let click = action.clone();
        let key = action.clone();
        let run: semantic::Command = std::rc::Rc::new(move |host, cx| {
            if let Some(page) = host.active_settings_presentation() {
                page.update(cx, |ui, cx| { ui.input = SettingsInput::Keyboard; cx.notify(); });
            }
            action(host, Modifiers::default(), cx);
        });
        // Radio cards merge keyboard focus into their existing edge. Selection
        // keeps the shared one-point border; focus strengthens that same border.
        // Menu rows have their own keyboard marker inside the leading inset.
        let merged_focus = matches!(role, Role::RadioButton);
        let menu_choice = matches!(state, SettingsActionState::MenuChoice(_));
        let keyboard_focus = self.settings_keyboard_focus(cx);
        let route_key = match state {
            SettingsActionState::Expanded(_) => "settings-disclosure",
            SettingsActionState::Checked(_) | SettingsActionState::MenuChoice(_) | SettingsActionState::Primary => "settings-control",
        };
        let primary = matches!(state, SettingsActionState::Primary);
        let tone = if primary { ui_style::button::Tone::Primary } else { ui_style::button::Tone::Quiet };
        let face = ui_style::button::Face::new(&t, tone, enabled);
        let control = body
            .id(("settings-action", id))
            .track_focus(&focus)
            .tab_stop(enabled)
            .when(enabled && merged_focus && keyboard_focus && !menu_choice, |d| {
                d.focus(|style| style.border_color(rgb(t.focus)))
            })
            .when(enabled, |d| d.cursor_pointer())
            // Choice-card colors and focus belong to the shared API.
            .when(enabled && !matches!(role, Role::RadioButton | Role::CheckBox), |d| {
                face.feedback(d)
            })
            .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                // GPUI synthesizes keyboard clicks too; on_key_down is the sole keyboard path.
                if enabled && e.standard_click() && !e.is_keyboard() {
                    if let Some(page) = s.active_settings_presentation() {
                        page.update(cx, |ui, cx| { ui.input = SettingsInput::Pointer; cx.notify(); });
                    }
                    w.focus(&click_focus);
                    click(s, e.modifiers(), cx);
                }
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
                if enabled && !e.is_held && key_focus.is_focused(w) && matches!(e.keystroke.key.as_str(), "enter" | "space")
                {
                    key(s, e.keystroke.modifiers, cx);
                    cx.stop_propagation();
                }
            }));
        let control = self.settings_focus_events(control, cx);
        let element = semantic::element(
            control,
            id,
            1,
            role,
            label,
            enabled.then_some(semantic::Route::Button {
                key: route_key,
                run,
            }),
            Some(focus),
            self.accessibility_frame.as_ref().expect("settings frame"),
        ).disabled(!enabled).focus_outline(keyboard_focus && !merged_focus);
        match state {
            SettingsActionState::Checked(value) | SettingsActionState::MenuChoice(value) => element.checked(value),
            SettingsActionState::Expanded(value) => element.expanded(value),
            SettingsActionState::Primary => element,
        }
        .into_any_element()
    }

    pub(crate) fn settings_disclosure(
        &self,
        id: u64,
        label: &str,
        summary: &str,
        open: bool,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let d = self.settings_design(cx);
        self.settings_visual_action(
            id,
            label,
            Role::Button,
            SettingsActionState::Expanded(open),
            true,
            div()
                .w_full()
                .min_w_0()
                .min_h(px(d.control_height))
                .flex()
                .items_center()
                .gap(px(d.card_gap))
                .px(px(d.card_gap))
                .py(px(d.card_gap / 3.))
                .rounded(px(ui_style::control_corner_radius(&t)))
                .border_1()
                .border_color(rgb(ui_style::blend(t.border, t.panel, 0.72)))
                .bg(ui_style::surface(&t, t.raised))
                .text_size(px(d.field))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(px(d.card_gap / 2.))
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(label.to_owned()),
                        )
                        .when(!summary.is_empty(), |body| {
                            body.child(self.settings_note(summary, cx))
                        }),
                )
                .child(ui_style::glyph(
                    if open { Glyph::ChevronDown } else { Glyph::ChevronRight },
                    d.field,
                    t.muted,
                )),
            action,
            cx,
        )
    }

    pub(crate) fn settings_toggle(
        &self,
        id: u64,
        label: &str,
        checked: bool,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.settings_toggle_available(id, label, checked, true, action, cx)
    }
    pub(crate) fn settings_toggle_available(
        &self, id: u64, label: &str, checked: bool, enabled: bool,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static, cx: &mut Context<Self>,
    ) -> AnyElement {
        self.settings_visual_action(
            id, label, Role::CheckBox, SettingsActionState::Checked(checked), enabled,
            self.settings_toggle_track(id, checked, enabled, cx), action, cx,
        )
    }

    pub(crate) fn settings_labeled_toggle(
        &self, id: u64, label: &str, checked: bool, enabled: bool,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static, cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = self.theme.read(cx);
        let design = self.settings_design(cx);
        let dark = !ui_style::color_math::light_surface(theme.panel);
        let chip_bg = if checked && enabled {
            ui_style::blend(theme.accent, theme.panel, if dark { 0.16 } else { 0.08 })
        } else {
            theme.canvas
        };
        let chip_border = if checked && enabled {
            ui_style::blend(theme.accent, theme.border, if dark { 0.45 } else { 0.36 })
        } else {
            ui_style::blend(theme.border, theme.panel, 0.58)
        };
        let body = div().min_w_0().max_w_full().min_h(px(design.control_height + 2.))
            .rounded(px(ui_style::CornerRadii::new(theme).control))
            .border_1().border_color(rgb(chip_border))
            .bg(ui_style::surface(theme, chip_bg))
            .px(px(10.)).py(px(4.)).flex().items_center().gap(px(8.))
            .child(div().min_w_0().truncate().text_size(px(design.description))
                .font_weight(if checked && enabled { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                .text_color(rgb(if enabled { theme.text } else { theme.disabled })).child(label.to_owned()))
            .child(self.settings_toggle_track(id, checked, enabled, cx).flex_none());
        self.settings_visual_action(
            id, label, Role::CheckBox, SettingsActionState::Checked(checked), enabled, body, action, cx,
        )
    }

    fn settings_toggle_track(&self, id: u64, checked: bool, enabled: bool, cx: &App) -> Div {
        let theme = self.theme.read(cx);
        let design = self.settings_design(cx);
        ui_style::toggle::track(id, checked, enabled,
            [design.toggle_width, design.toggle_height, design.toggle_thumb, 1. + 3. * design.text_scale], theme)
    }

    pub(crate) fn settings_theme_tiles(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let m = ui_style::Metrics::new(&t);
        let tiles = super::layout::ThemeTiles::new(
            super::layout::Layout::action_width(width, m.settings_row_padding_x, m.gap),
            m.gap,
            t.font_size,
        );
        let selected_key = match t.skin { Skin::Light => 52360, Skin::Dark => 52361, Skin::Forest => 52362 };
        let choices = ui_style::ChoiceGroup::new("settings-theme-choice", Some(selected_key), &t);
        choices.finish(div()
            .min_w_0()
            .flex()
            .when(!tiles.horizontal, |d| d.flex_col())
            .gap(px(m.gap))
            .children(
                [
                    (Skin::Light, fm_settings::localization::tr("浅色")),
                    (Skin::Dark, fm_settings::localization::tr("深色")),
                    (Skin::Forest, fm_settings::localization::tr("森林")),
                ]
                .into_iter()
                .enumerate()
                .map(|(index, (skin, label))| {
                    // Palette previews use the same shared colors as the window they select.
                    let preview = ThemeSnapshot::new(skin, t.revision);
                    let selected = t.skin == skin;
                    choices.item(52360 + index as u64, self.settings_visual_action(
                        52360 + index as u64,
                        label,
                        Role::RadioButton,
                        SettingsActionState::Checked(selected),
                        true,
                        ui_style::choice_group_card(
                            &t,
                            ui_style::ChoiceCardState {
                                selected,
                                enabled: true,
                            },
                        )
                        .w(px(tiles.tile_width))
                        .flex_shrink_0()
                        .flex()
                        .when(tiles.horizontal, |d| d.flex_col())
                        .items_center()
                        .gap(px(m.gap * 0.75))
                        .p(px(m.gap * 0.5))
                        .child(
                            div()
                                .w(px(tiles.preview_width))
                                .h(px(tiles.preview_height))
                                .flex_shrink_0()
                                .flex()
                                .flex_col()
                                .overflow_hidden()
                                .rounded(px(m.address_radius))
                                .border_1()
                                .border_color(rgb(preview.border))
                                .bg(rgb(preview.panel))
                                .child(
                                    div()
                                        .h(px(tiles.preview_height / 4.))
                                        .w_full()
                                        .bg(rgb(preview.raised)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .w_full()
                                        .flex()
                                        .child(
                                            div()
                                                .w(px(tiles.preview_width * 5. / 24.))
                                                .h_full()
                                                .bg(rgb(preview.canvas)),
                                        )
                                        .child(
                                            div().flex_1().p(px(tiles.preview_width / 16.)).child(
                                                div()
                                                    .h(px(tiles.preview_height / 7.))
                                                    .rounded(px(m.gap / 4.))
                                                    .bg(rgb(preview.selected)),
                                            ),
                                        ),
                                ),
                        )
                        .child(div().min_w_0().child(label)),
                        move |s, cx| {
                            s.preferences.update(cx, |state, cx| {
                                state.set_theme_policy(crate::shared_preferences::skin_editor::theme_policy::ThemePolicy::Fixed(skin), cx);
                            });
                        },
                        cx,
                    ))
                }),
            )
        )
    }

    pub(crate) fn settings_reveal_on_expand(
        &self,
        id: u64,
        category: usize,
        state: Entity<SettingsUi>,
        body: impl IntoElement,
        cx: &mut Context<Self>,
    ) -> Div {
        let scroll = self.settings_scroll(category, cx);
        let session = self.tabs[self.active].session.id;
        let browser = cx.entity().downgrade();
        let gap = ui_style::Metrics::new(self.theme.read(cx)).gap;
        div().w_full().min_w_0().relative().child(body).child(
            canvas(
                move |bounds, _, cx| {
                    let Some(request) = state.read(cx).pending_reveal.filter(|r| r.id == id) else {
                        return;
                    };
                    let viewport = scroll.bounds();
                    let old = scroll.offset();
                    let next = super::layout::reveal_offset(
                        f32::from(old.y),
                        f32::from(viewport.top()) + gap,
                        f32::from(viewport.bottom()) - gap,
                        f32::from(bounds.top()),
                        f32::from(bounds.bottom()),
                    );
                    let state = state.clone();
                    let scroll = scroll.clone();
                    let browser = browser.clone();
                    cx.defer(move |cx| {
                        if state.read(cx).pending_reveal != Some(request) {
                            return;
                        }
                        state.update(cx, |state, _| state.pending_reveal = None);
                        // Do not override a wheel/key scroll or a category change.
                        if scroll.offset() == request.offset && old == request.offset
                            && next != f32::from(old.y) {
                            let _ = browser.update(cx, |s, cx| {
                                if s.settings_category(cx) == category
                                    && s.tabs[s.active].session.id == session
                                    && s.tabs[s.active].kind == crate::TabKind::Settings {
                                    scroll.set_offset(point(old.x, px(next)));
                                    crate::record(serde_json::json!({
                                        "event": "settings_disclosure_revealed",
                                        "id": id, "category": category,
                                        "from": f32::from(old.y), "to": next,
                                        "viewport": [f32::from(viewport.top()), f32::from(viewport.bottom())],
                                        "group": [f32::from(bounds.top()), f32::from(bounds.bottom())],
                                    }));
                                    cx.notify();
                                }
                            });
                        }
                    });
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full(),
        )
    }

    pub(crate) fn settings_opacity(
        &self,
        state: Entity<SettingsUi>,
        frame: &semantic::Frame,
        width: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let mut m = ui_style::Metrics::new(&t);
        let d = self.settings_design(cx);
        if d.is_overview() { m.control_height = d.control_height; }
        let label_width = d.field * 4.;
        let measure = |text: String| {
            let text: SharedString = text.into();
            let run = TextRun { len: text.len(), font: ui_style::font(&t), color: rgb(t.text).into(),
                background_color: None, underline: None, strikethrough: None };
            f32::from(window.text_system().shape_line(text, px(d.field), &[run], None).width).ceil()
        };
        let widest_digit = ('0'..='9').map(|digit| measure(digit.to_string())).fold(0., f32::max);
        // Match the production Input's padding, border and caret scroll reserve.
        // Fit valid values without adding a long empty field.
        let input_width = measure("100".into()).max(widest_digit * 2.) + 8. * 2. + 2. + 5.;
        let percent_width = measure("%".into());
        let inline = width >= label_width + input_width + percent_width + d.card_gap * 4. + d.control_height * 4.;
        let p = self.preferences.read(cx).prefs.background_opacity;
        let value = state.read(cx).opacity_drag.unwrap_or(p);
        let input = state.read(cx).opacity_input.clone();
        let metrics = (d.field, d.control_height);
        if input.read(cx).settings_overview_metrics != Some(metrics) {
            input.update(cx, |input, cx| { input.settings_overview_metrics = Some(metrics); cx.notify(); });
        }
        let focus = input.read(cx).focus.clone();
        let invalid = super::layout::opacity_value(&input.read(cx).buffer.text).is_none();
        let bounds_state = state.clone();
        let down_state = state.clone();
        let move_state = state.clone();
        let up_state = state.clone();
        let outside_state = state.clone();
        let track_theme = t.clone();
        let track = div()
            .id("settings-opacity-track")
            .flex_1()
            .min_w_0()
            .h(px(m.control_height))
            .cursor_pointer()
            .child(
                canvas(
                    move |bounds, _, cx| {
                        bounds_state.update(cx, |s, _| {
                            s.opacity_bounds = Some(Bounds::new(
                                point(bounds.left() + px(m.gap), bounds.top()),
                                size(
                                    (bounds.size.width - px(m.gap * 2.)).max(px(0.)),
                                    bounds.size.height,
                                ),
                            ))
                        });
                    },
                    move |bounds, _, w, _| {
                        let t = &track_theme;
                        let thumb = px(m.gap * 2.);
                        let width = (bounds.size.width - thumb).max(px(0.));
                        let min_o = fm_settings::runtime_preferences::MIN_BACKGROUND_OPACITY;
                        let span_o = (fm_settings::runtime_preferences::MAX_BACKGROUND_OPACITY - min_o) as f32;
                        let ratio = (value.saturating_sub(min_o)) as f32 / span_o;
                        let origin = point(
                            bounds.left() + thumb / 2.,
                            bounds.top() + bounds.size.height / 2. - px(2.),
                        );
                        w.paint_quad(
                            fill(
                                Bounds::new(origin, size(width, px(4.))),
                                rgb(ui_style::blend(t.border, t.panel, 0.72)),
                            )
                            .corner_radii(px(2.)),
                        );
                        w.paint_quad(
                            fill(
                                Bounds::new(origin, size(width * ratio, px(4.))),
                                rgb(t.accent),
                            )
                            .corner_radii(px(2.)),
                        );
                        let center = point(
                            bounds.left() + width * ratio,
                            bounds.top() + (bounds.size.height - thumb) / 2.,
                        );
                        let thumb_bounds = Bounds::new(center, size(thumb, thumb));
                        w.paint_quad(
                            fill(thumb_bounds, rgb(t.raised))
                                .corner_radii(thumb / 2.),
                        );
                        w.paint_quad(
                            outline(thumb_bounds, rgb(ui_style::blend(t.border, t.accent, 0.45)), BorderStyle::default())
                                .border_widths(px(1.5))
                                .corner_radii(thumb / 2.),
                        );
                        let inner_inset = px(3.5);
                        let inner_size = (thumb - inner_inset * 2.).max(px(6.));
                        w.paint_quad(
                            fill(
                                Bounds::new(
                                    point(center.x + inner_inset, center.y + inner_inset),
                                    size(inner_size, inner_size),
                                ),
                                rgb(t.accent),
                            )
                            .corner_radii(inner_size / 2.),
                        );
                    },
                )
                .size_full(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |_, e: &MouseDownEvent, w, cx| {
                    w.focus(&focus);
                    down_state.update(cx, |s, cx| {
                        s.opacity_drag = s.opacity_at(e.position.x);
                        cx.notify();
                    });
                    cx.stop_propagation();
                }),
            )
            .on_mouse_move(cx.listener(move |_, e: &MouseMoveEvent, _, cx| {
                if e.pressed_button == Some(MouseButton::Left)
                    && move_state.read(cx).opacity_drag.is_some()
                {
                    move_state.update(cx, |s, cx| {
                        s.opacity_drag = s.opacity_at(e.position.x);
                        cx.notify();
                    });
                    cx.stop_propagation();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |s, e: &MouseUpEvent, _, cx| {
                    s.commit_settings_opacity(&up_state, e.position.x, cx);
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(move |s, e: &MouseUpEvent, _, cx| {
                    s.commit_settings_opacity(&outside_state, e.position.x, cx);
                }),
            );
        div()
            .w_full()
            .max_w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(d.card_gap / 2.))
            .text_size(px(d.field))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(d.card_gap))
                    .when(!inline, |row| row.flex_col().items_start())
                    .child(self.settings_subtitle(fm_settings::localization::tr("不透明度"), cx).w(px(label_width)).flex_none())
                    .child(
                        div().min_w_0().flex().items_center().gap(px(d.card_gap / 2.))
                            .when(inline, |row| row.flex_1()).when(!inline, |row| row.w_full())
                            .child(track)
                            .child(div().flex_none().flex().items_center().gap(px(d.card_gap / 4.))
                            .child(div().w(px(input_width)).flex_none().child(
                            semantic::element(
                                input.clone(),
                                52368,
                                1,
                                fm_platform_windows::accessibility::Role::TextInput,
                                format!("{} (15–100%)", fm_settings::localization::tr("不透明度")),
                                Some(semantic::Route::InputEntity(input.clone())),
                                Some(input.read(cx).focus.clone()),
                                frame,
                            )
                            .value(input.read(cx).buffer.text.clone()),
                            ))
                            .child(div().w(px(percent_width)).flex_none().text_size(px(d.field)).child("%"))),
                    ),
            )
            .when(invalid, |body| {
                body.child(
                    div()
                        .text_size(px(d.description))
                        .text_color(rgb(t.danger))
                        .child(match fm_settings::localization::current() {
                            fm_settings::localization::Language::ZhCn => "请输入 15–100 之间的整数",
                            fm_settings::localization::Language::ZhTw => "請輸入 15–100 之間的整數",
                            fm_settings::localization::Language::En => "Enter an integer between 15 and 100",
                            fm_settings::localization::Language::Ja => "15〜100 の整数を入力してください",
                        }),
                )
            })
            .into_any_element()
    }

    fn commit_settings_opacity(
        &mut self,
        state: &Entity<SettingsUi>,
        x: Pixels,
        cx: &mut Context<Self>,
    ) {
        let value = state.update(cx, |s, cx| {
            // Mouse-up outside the track must use the release position, clamped to the range.
            let value = s.opacity_drag.take().and_then(|_| s.opacity_at(x));
            cx.notify();
            value
        });
        if let Some(value) = value {
            self.set_settings_opacity(state, value, cx);
            cx.stop_propagation();
        }
    }
    fn set_settings_opacity(
        &mut self,
        state: &Entity<SettingsUi>,
        value: u8,
        cx: &mut Context<Self>,
    ) {
        let input = state.read(cx).opacity_input.clone();
        input.update(cx, |input, cx| {
            input.buffer = fm_contracts::TextBuffer::default();
            input.buffer.text = value.to_string();
            let end = input.buffer.text.len();
            input.buffer.selection = end..end;
            input.buffer.anchor = end;
            cx.notify();
        });
        if self.preferences.read(cx).prefs.background_opacity != value {
            self.preferences
                .update(cx, |s, cx| s.change(|p| p.background_opacity = value, cx));
        }
    }
}
