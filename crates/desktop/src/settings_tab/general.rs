//! General page: presentation only; settings commands retain their existing owner.
mod controls;
mod app_compatibility;
mod scene;
mod runtime;
pub(super) use runtime::{KEEP_BACKGROUND_HELP, KEEP_BACKGROUND_LABEL};
pub(super) use runtime::SHOW_TRAY_ICON_CONTROL;
mod home_components;
pub(super) use controls::TabTitleLimit;
use super::appearance::{SettingsActionState, SettingsUi};
use super::settings_search::{HOME_SWITCHES_REVEAL, STARTUP_OPENING_REVEAL};
use crate::{Browser, ui_catalog::Glyph, ui_style};
use fm_platform_windows::accessibility::Role;
use fm_settings::workspace_policy::{StartupTarget, WorkspaceCommand};
use gpui::{prelude::*, *};

impl Browser {
    pub(super) fn settings_language_picker(&self, id: u64, page: Entity<SettingsUi>, cx: &mut Context<Self>) -> AnyElement {
        use fm_settings::localization::{Language, tr};
        let selected = self.preferences.read(cx).prefs.language;
        let options = std::iter::once(None).chain(Language::ALL.map(Some)).enumerate()
            .map(|(index, language)| super::components::SettingsPickerOption {
                id: id + 16 + index as u64,
                title: Language::choice_label(language).into(),
                selected: selected == language,
                enabled: true,
                run: std::rc::Rc::new(move |host, cx| {
                    host.preferences.update(cx, |state, cx| state.change(|p| p.language = language, cx));
                }),
            }).collect();
        self.settings_picker(id, tr("界面语言"), Language::choice_label(selected), options, page, cx)
    }

    pub(super) fn general_line(&self, cx: &App) -> Div {
        self.settings_divider(cx)
    }
    pub(super) fn general_row(&self, title: &str, detail: &str, width: f32, action_width: f32, action: AnyElement, cx: &App) -> Div {
        self.settings_content_row(title,detail,width,action_width,action,cx)
    }

    fn general_card(&self, id: &'static str, title: &str, icon: Glyph, width: f32, body: impl IntoElement, cx: &App) -> Stateful<Div> {
        self.settings_card_with_icon(id, title, Some(icon), width, body, cx)
            .relative().when(crate::TRACE.get().is_some(), |card| card.child(
                canvas(move|bounds,_,_|general_layout_trace(id,vec![bounds]),|_,_,_,_|{}).absolute().size_full()))
    }

    fn general_compact_hint(&self, title: &str, detail: &str, width: f32, action: AnyElement, cx: &App) -> Div {
        self.general_row(title,detail,width,self.settings_design(cx).toggle_width,action,cx)
    }

    fn general_unavailable(&self, id: u64, title: &str, detail: &str, value: &str, width: f32, dropdown: bool, window: &Window, cx: &mut Context<Self>) -> Div {
        let t = self.theme.read(cx).clone();
        let d = self.settings_design(cx);
        let body = div().min_w_0().h(px(d.control_height)).px(px(8.)).rounded(px(crate::ui_style::CornerRadii::new(&t).control))
            .border_1().border_color(rgb(t.border)).bg(ui_style::surface(&t, t.raised))
            .flex().items_center().gap(px(8.)).text_size(px(d.field)).text_color(rgb(t.disabled))
            .child(div().flex_1().min_w_0().truncate().child(value.to_owned()))
            .when(dropdown, |d| d.child(ui_style::glyph(Glyph::ChevronDown, 10., t.disabled)));
        let control = self.settings_visual_action(id, title, Role::Button, SettingsActionState::Checked(false), false, body, |_, _| {}, cx);
        self.general_row(title, detail, width, if dropdown { d.control_height * (200. / 38.) } else { (self.settings_text_width(value, d.field, FontWeight::NORMAL, window, cx) + 18.).max(d.field * 4. + d.card_padding * 2.) }, control, cx)
    }
    fn startup_row(&self, title: &str, title_column: Option<f32>, controls: impl IntoElement, cx: &App) -> Div {
        let design = self.settings_design(cx);
        div().w_full().min_w_0().flex().py(px(design.row_padding / 2.))
            .when(title_column.is_some(), |row| row.items_center().gap(px(design.column_gap)))
            .when(title_column.is_none(), |row| row.flex_col().gap(px(design.card_gap / 2.)))
            .child(self.settings_subtitle(title, cx).flex_none()
                .when_some(title_column, |label, width| label.w(px(width))))
            .child(div().min_w_0().flex_1().child(controls))
    }

    pub(crate) fn render_settings_general(&self, width: f32, page: Entity<SettingsUi>, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let d = self.settings_design(cx);
        let scale = d.text_scale;
        let inner = (width - d.card_padding * 2. - 2.).max(0.);
        let prefs = &self.preferences.read(cx).prefs;
        let launcher_enabled = crate::quick_hotkey::launcher_enabled(prefs);
        let pinned_grid = prefs.workspace.pinned_grid;
        let notify_enabled = prefs.operations.notify;
        let hardware_rendering = prefs.runtime.hardware_rendering;
        let companion_enabled = prefs.dialog_companion_enabled_with_default(self.default_folders_active());
        let companion_auto = prefs.dialog_companion_auto_handoff();
        let git_enabled = crate::git_integration::enabled(prefs);
        let selected = match &prefs.workspace.startup {
            Some(StartupTarget::Home) => Some(0), Some(StartupTarget::Restore) => Some(1), Some(StartupTarget::Directory(_)) => Some(2),
            None if prefs.navigation.restore && prefs.navigation.initialized && !prefs.navigation.tabs.is_empty() => Some(1), None => None,
        };
        let picking = page.read(cx).startup_picker.is_some();
        let startup_labels = ["主页", "恢复上次会话", "指定文件夹"]
            .map(fm_settings::localization::tr);
        let startup_width = self.settings_choice_row_width(&startup_labels, window, cx);
        let [opening_title, home_title, pin_title] =
            ["启动时打开", "主页", "侧栏固定文件夹"].map(fm_settings::localization::tr);
        let title_width = [opening_title, home_title, pin_title].into_iter()
            .map(|title| self.settings_text_width(title, d.field, FontWeight::SEMIBOLD, window, cx))
            .fold(0., f32::max);
        let title_column = (inner >= title_width + d.column_gap + startup_width).then_some(title_width);
        let group = ui_style::ChoiceGroup::new("settings-startup-target", selected.map(|i| 53400 + i), &t).segmented_track();
        let mut choices = div().flex().flex_wrap().items_center().p(px(3.)).gap(px(2.));
        for (index, label) in startup_labels.into_iter().enumerate() {
            let active = selected == Some(index as u64);
            let enabled = !(index == 2 && picking);
            let state = page.clone();
            choices = choices.child(group.item(53400 + index as u64, self.settings_segment_radio_choice(
                53400 + index as u64, label, active, enabled,
                move |host, cx| {
                    state.update(cx, |ui, _| { ui.dismiss_picker(false); if index != 2 { ui.startup_picker = None; } });
                    match index {
                        0 => host.settings_workspace_command(WorkspaceCommand::SetStartup(StartupTarget::Home), cx),
                        1 => host.settings_workspace_command(WorkspaceCommand::SetStartup(StartupTarget::Restore), cx),
                        _ => host.settings_pick_startup_directory(state.clone(), cx),
                    }
                }, cx)));
        }
        let actions = self.settings_keyboard_choices(
            vec![53400, 53401, 53402],
            div().flex().items_center().child(group.finish(choices)),
            cx,
        );
        let mut opening_controls = div().w_full().min_w_0().flex().flex_col().gap(px(d.card_gap * 0.65))
            .child(actions);
        if let Some(StartupTarget::Directory(path)) = &self.preferences.read(cx).prefs.workspace.startup {
            let detail = fm_settings::localization::format("启动文件夹：{}", &[("0", format!("{}", path.display()))]);
            let hint = detail.clone();
            let hint_theme = t.clone();
            opening_controls = opening_controls.child(
                div()
                    .id("settings-startup-directory-note")
                    .w_full()
                    .min_w_0()
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(ui_style::CornerRadii::new(&t).control))
                    .border_1()
                    .border_color(rgb(ui_style::blend(t.border, t.panel, 0.56)))
                    .bg(ui_style::surface(&t, t.canvas))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_color(rgb(t.muted))
                    .tooltip(move |_, cx| {
                        cx.new(|_| ui_style::Hint { text: hint.clone(), theme: hint_theme.clone() }).into()
                    })
                    .child(
                        div()
                            .size(px(22.))
                            .flex_none()
                            .rounded(px(ui_style::CornerRadii::new(&t).row))
                            .bg(rgba((t.accent << 8) | 0x16))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(ui_style::glyph(Glyph::Folder, 12., t.accent)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_family("Consolas")
                            .child(crate::ui_elided_label::label(
                                detail,
                                d.description,
                                crate::ui_elided_label::Elide::Middle,
                            )),
                    ),
            );
        }
        let startup_opening = self.startup_row(opening_title, title_column, opening_controls, cx)
            .id(STARTUP_OPENING_REVEAL);
        // HOME_COMPONENT_CONTROLS_ATTACH_POINT: one adapter, real Home keys and writer.
        let controls_width = title_column.map_or(inner, |title| inner - title - d.column_gap);
        let item_width = self.settings_home_item_width(controls_width, window, cx);
        let home_controls = self.settings_home_switches(item_width, cx);
        let home = self.startup_row(home_title, title_column, home_controls, cx).id(HOME_SWITCHES_REVEAL);
        let pin_controls = self.settings_default_pin_switches(item_width, &page, cx);
        use crate::quick_hotkey::{LAUNCHER_CONTROL, LAUNCHER_LABEL, LAUNCHER_SETTING};
        let launcher = self.settings_toggle_available(
            LAUNCHER_CONTROL, tr(LAUNCHER_LABEL), launcher_enabled,
            self.preferences.read(cx).sidebar_writable(), Self::toggle_search_launcher, cx,
        );
        let launcher = self.settings_content_row(tr(LAUNCHER_LABEL), "",
            inner, d.toggle_width, launcher, cx).id(LAUNCHER_SETTING);
        let grid_label = tr("workspace.sidebar.pinned_grid");
        let grid = self.settings_toggle(53421, grid_label, pinned_grid, |host, cx| {
            let enabled = host.preferences.read(cx).prefs.workspace.pinned_grid;
            host.settings_workspace_command(WorkspaceCommand::SetPinnedGrid(!enabled), cx);
        }, cx);
        let grid_row = self.general_row(grid_label, "",
            inner, d.toggle_width, grid, cx).id("settings-pinned-grid");
        let startup = div().w(px(inner)).min_w_0().flex_none().flex().flex_col()
            .gap(px(d.card_gap / 2.))
            .child(self.settings_search_reveal(STARTUP_OPENING_REVEAL, startup_opening, cx))
            .child(self.general_line(cx))
            .child(self.settings_search_reveal(HOME_SWITCHES_REVEAL, home, cx))
            .child(self.general_line(cx))
            .child(self.startup_row(pin_title, title_column, pin_controls, cx))
            .child(self.general_line(cx))
            .child(self.settings_search_reveal("settings-pinned-grid", grid_row, cx))
            .child(self.general_line(cx))
            .child(self.settings_search_reveal(LAUNCHER_SETTING, launcher, cx));
        let (background, tray_visibility, tray_action) = self.general_runtime_controls(inner,page.clone(),window,cx);
        let tray = div().w(px(inner)).min_w_0().flex_none().flex().flex_col().gap(px(d.card_gap / 3.))
            .child(background).child(self.general_line(cx))
            .child(tray_visibility).child(self.general_line(cx)).child(tray_action);
        let window_controls = self.general_navigation_rows(inner,page.clone(),cx)
            .w(px(inner)).min_w_0().flex_none();
        let notify_page = page.clone();
        let notify = self.settings_toggle(53410, fm_settings::localization::tr("任务完成提醒"), notify_enabled, move |host, cx| {
            notify_page.update(cx, |ui, _| ui.dismiss_picker(false));
            host.preferences.update(cx, |state, cx| state.change(|p| p.operations.notify = !p.operations.notify, cx));
            if !host.preferences.read(cx).prefs.operations.notify {
                host.operations.update(cx, |hub, cx| { hub.take_operation_notification(); cx.notify(); });
            }
        }, cx);
        let notes_page=page.clone();
        let release_notes=self.settings_button(53512,fm_settings::localization::tr("查看"),true,move|_,cx|{
            crate::updates::reset_showcase(cx);
            notes_page.update(cx,|ui,cx|{ui.release_notes_open=true;cx.notify();});
        },cx);
        let setup_page=page.clone();
        let setup=self.settings_button(53514,fm_settings::localization::tr("打开"),true,move|host,cx|
            host.begin_quick_setup(setup_page.clone(),cx),cx);
        let language_control = self.settings_language_picker(53411, page.clone(), cx);
        let hints = div().w(px(inner)).min_w_0().flex_none().flex().flex_col().gap(px(d.card_gap / 2.))
            .child(self.general_row(fm_settings::localization::tr("界面语言"), "", inner, 200. * scale, language_control, cx))
            .child(self.general_line(cx))
            .child(self.general_compact_hint(fm_settings::localization::tr("任务完成提醒"), "", inner, notify, cx))
            .child(self.general_line(cx))
            .child(self.general_row(fm_settings::localization::tr("新版功能介绍"), "", inner, d.control_height * 2.2, release_notes, cx))
            .child(self.general_line(cx))
            .child(self.general_row(fm_settings::localization::tr("快速设置"), "", inner, d.control_height * 2.2, setup, cx));
        let reset_page = page.clone();
        let reset = self.settings_button(53412, fm_settings::localization::tr("恢复本页默认设置"), true, move |host, cx| {
            reset_page.update(cx, |ui, _| { ui.startup_picker = None; ui.compat_picker = None; ui.compat_notice = None; ui.compat_selected = None; ui.dismiss_picker(false); });
            host.settings_workspace_command(WorkspaceCommand::Reset, cx);
            host.preferences.update(cx, |state, cx| state.change(|p| {
                p.operations.notify = fm_contracts::operation_preferences::OperationPreferences::default().notify;
                p.runtime = Default::default();
                p.runtime.keep_background_after_close = Some(true);
                p.extensions.remove(crate::git_integration::KEY);
                p.extensions.remove(fm_settings::runtime_preferences::SEARCH_LAUNCHER_ENABLED);
                p.extensions.remove(fm_settings::runtime_preferences::DIALOG_COMPANION_ENABLED);
                p.extensions.remove(fm_settings::runtime_preferences::DIALOG_COMPANION_AUTO_HANDOFF);
            }, cx));
            let folders_on = host.default_folders_active();
            crate::dialog_companion::configure(folders_on, true, cx);
        }, cx);
        use fm_settings::localization::tr;
        let gpu = window.graphics_rendering_status();
        let rendering = if hardware_rendering != gpui::hardware_rendering_enabled() {
            tr("重启后切换").to_owned()
        } else {
            match gpu {
                Some(status) if status.kind == gpui::GraphicsRenderingKind::Hardware => status.adapter_name.unwrap_or_default(),
                Some(_) => tr("settings.graphics.software").into(),
                None => String::new(),
            }
        };
        let hardware=self.settings_toggle_available(53513,tr("硬件渲染"),hardware_rendering,
            self.preferences.read(cx).sidebar_writable(),|host,cx|{
                host.preferences.update(cx,|state,cx|
                    state.change(|p|p.runtime.hardware_rendering=!p.runtime.hardware_rendering,cx));
            },cx);
        let dialog_companion = self.settings_toggle_available(
            crate::dialog_companion::SETTING_CONTROL,
            tr(crate::dialog_companion::SETTING_LABEL),
            companion_enabled,
            self.preferences.read(cx).sidebar_writable(),
            |host, cx| {
                let folders_on = host.default_folders_active();
                let (next, auto) = {
                    let p = &host.preferences.read(cx).prefs;
                    (!p.dialog_companion_enabled_with_default(folders_on), p.dialog_companion_auto_handoff())
                };
                host.preferences.update(cx, |state, cx| {
                    state.change(|p| {
                        p.extensions.insert(
                            fm_settings::runtime_preferences::DIALOG_COMPANION_ENABLED.into(),
                            serde_json::Value::Bool(next),
                        );
                    }, cx);
                });
                crate::dialog_companion::configure(next, auto, cx);
            },
            cx,
        );
        let dialog_companion_row = self.settings_content_row(
            tr(crate::dialog_companion::SETTING_LABEL),
            "",
            inner,
            d.toggle_width,
            dialog_companion,
            cx,
        ).id(crate::dialog_companion::SETTING_ID);
        let dialog_companion_auto = self.settings_toggle_available(
            crate::dialog_companion::AUTO_HANDOFF_SETTING_CONTROL,
            tr(crate::dialog_companion::AUTO_HANDOFF_LABEL),
            companion_enabled && companion_auto,
            companion_enabled && self.preferences.read(cx).sidebar_writable(),
            |host, cx| {
                let folders_on = host.default_folders_active();
                let (enabled, next_auto) = {
                    let p = &host.preferences.read(cx).prefs;
                    (p.dialog_companion_enabled_with_default(folders_on), !p.dialog_companion_auto_handoff())
                };
                host.preferences.update(cx, |state, cx| {
                    state.change(|p| {
                        p.extensions.insert(
                            fm_settings::runtime_preferences::DIALOG_COMPANION_AUTO_HANDOFF.into(),
                            serde_json::Value::Bool(next_auto),
                        );
                    }, cx);
                });
                crate::dialog_companion::configure(enabled, next_auto, cx);
            },
            cx,
        );
        let dialog_companion_auto_row = self.settings_content_row(
            tr(crate::dialog_companion::AUTO_HANDOFF_LABEL),
            tr("settings.dialog.mode"),
            inner,
            d.toggle_width,
            dialog_companion_auto,
            cx,
        ).id(crate::dialog_companion::AUTO_HANDOFF_SETTING_ID);
        let git = self.settings_toggle_available(crate::git_integration::TOGGLE, tr("git.enabled"),
            git_enabled, self.preferences.read(cx).sidebar_writable(),
            |host, cx| host.preferences.update(cx, |state, cx| {
                state.change(|prefs| {
                    let next = !crate::git_integration::enabled(prefs);
                    prefs.extensions.insert(crate::git_integration::KEY.into(), next.into());
                }, cx);
            }), cx);
        let git_row = self.settings_content_row(tr("git.enabled"), tr("git.description"),
            inner, d.toggle_width, git, cx).id(crate::git_integration::SETTING);
        let system = div().w_full().min_w_0().flex().flex_col()
            .child(self.settings_search_reveal(crate::git_integration::SETTING, git_row, cx))
            .child(self.general_line(cx))
            .child(self.render_system_toggles(inner,cx))
            .child(self.general_line(cx))
            .child(self.settings_search_reveal(crate::dialog_companion::SETTING_ID, dialog_companion_row, cx))
            .child(self.general_line(cx))
            .child(self.settings_search_reveal(crate::dialog_companion::AUTO_HANDOFF_SETTING_ID, dialog_companion_auto_row, cx))
            .child(self.general_line(cx))
            .child(self.settings_content_row(tr("硬件渲染"),&rendering,inner,d.toggle_width,hardware,cx));
        let dismiss_page = page.clone();
        self.settings_sections(cx).when(crate::TRACE.get().is_some(), |body| body.on_children_prepainted(
                |bounds, _, _| general_layout_trace("body", bounds)))
            .id("settings-general-body")
            .child(self.general_card("settings-startup", fm_settings::localization::tr("启动与主页"), Glyph::Home, width, startup, cx))
            .child(self.settings_sections(cx).when(crate::TRACE.get().is_some(), |body| body.on_children_prepainted(
                    |bounds, _, _| general_layout_trace("middle-cards", bounds)))
                .child(self.general_card("settings-window", fm_settings::localization::tr("窗口与标签页"), Glyph::Tabs, width, window_controls, cx))
                .child(self.general_card("settings-tray", fm_settings::localization::tr("托盘与后台"), Glyph::Tray, width, tray, cx)))
            .child(self.render_update_settings(width, cx))
            .child(self.general_card("settings-system-toggles",tr("系统"), Glyph::Settings, width,system,cx))
            .child(self.compatibility_card(width, inner, page.clone(), companion_enabled, cx))
            .child(self.general_card("settings-language", fm_settings::localization::tr("提醒与语言"), Glyph::Bell, width, hints, cx))
            .child(div().when(crate::TRACE.get().is_some(), |body| body.on_children_prepainted(
                    |bounds, _, _| general_layout_trace("footer", bounds)))
                .w_full().min_w_0().flex_none().flex().justify_end().child(reset))
            .on_click(cx.listener(move |_, _, _, cx| dismiss_page.update(cx, |ui, cx| { ui.dismiss_picker(false); cx.notify(); })))
            .on_key_down(cx.listener(move |host, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && host.close_general_picker(cx) {
                    cx.stop_propagation();
                }
            })).into_any_element()
    }
}

// Read-only layout evidence for the central native capture. No trace callbacks
// are attached during normal application use.
fn general_layout_trace(target: &'static str, bounds: Vec<Bounds<Pixels>>) {
    crate::record(serde_json::json!({"event":"settings_general_layout","target":target,
        "children":bounds.into_iter().map(|b| [f32::from(b.left()),f32::from(b.top()),
            f32::from(b.size.width),f32::from(b.size.height)]).collect::<Vec<_>>() }));
}
