//! The same controls are available on first launch and later in General settings.
use super::appearance::SettingsUi;
use super::category::Category;
use crate::{Browser, TabKind, updates::{TryAction, VisualScene}, ui_style};
use fm_contracts::Skin;
use fm_settings::{
    localization::tr, skin::builtin_skins,
    bookmarks::{Command, Surface},
    workspace_policy::WorkspaceCommand,
};
use gpui::{prelude::*, *};

const CONTROL: u64 = (1 << 44) + 75200;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step { Skin, Layout, Index, System, Explore(usize) }

impl Step {
    const ALL: [Self; 5] = [Self::Skin, Self::Layout, Self::Index, Self::System, Self::Explore(0)];
    fn index(self) -> usize {
        match self { Self::Skin => 0, Self::Layout => 1, Self::Index => 2, Self::System => 3, Self::Explore(_) => 4 }
    }
    fn short_title(self) -> &'static str {
        tr(match self {
            Self::Skin => "皮肤", Self::Layout => "界面", Self::Index => "索引",
            Self::System => "Windows", Self::Explore(_) => "setup.explore",
        })
    }
    fn detail(self) -> &'static str {
        tr(match self {
            Self::Skin => "选择界面语言和配色。更改会立即生效。",
            Self::Layout => "选择常用的浏览和搜索方式。",
            Self::Index => "setup.scope_hint",
            Self::System => "设置 FilesMate 与 Windows 的集成方式。",
            Self::Explore(_) => "setup.explore_hint",
        })
    }
    fn label(self) -> &'static str {
        tr(match self {
            Self::Skin => "语言与外观",
            Self::Layout => "界面与运行",
            Self::Index => "建立磁盘索引",
            Self::System => "Windows 集成",
            Self::Explore(_) => "setup.explore_title",
        })
    }
}

impl Browser {
    pub(crate) fn open_first_use_settings(&mut self, cx: &mut Context<Self>) {
        self.open_settings_category(Category::General.index(), cx);
        if self.tabs[self.active].kind == TabKind::Settings {
            let page = self.settings_presentation(cx);
            self.begin_quick_setup(page, cx);
        }
    }

    pub(crate) fn begin_quick_setup(&mut self, page: Entity<SettingsUi>, cx: &mut Context<Self>) {
        page.update(cx, |ui, cx| {
            ui.dismiss_picker(false);
            ui.release_notes_open = false;
            ui.setup_index_details = false;
            ui.quick_setup = Some(Step::Skin);
            cx.notify();
        });
        self.accessibility_epoch += 1;
        cx.notify();
    }

    fn set_quick_setup_step(&mut self, page: &Entity<SettingsUi>, step: Option<Step>, cx: &mut Context<Self>) {
        page.update(cx, |ui, cx| {
            ui.quick_setup = step;
            cx.notify();
        });
        if matches!(step, Some(Step::System)) { self.refresh_system_toggles(cx); }
        self.accessibility_epoch += 1;
        cx.notify();
    }

    pub(crate) fn render_release_card(&self, page: Entity<SettingsUi>, window: &Window,
        cx: &mut Context<Self>) -> Option<AnyElement> {
        if !page.read(cx).release_notes_open { return None; }
        let highlights = crate::updates::current_raw_section();
        Some(self.release_notes_card(
            "release-notes-card", crate::diagnostics::VERSION, highlights, window,
            move |_, cx| page.update(cx, |ui, cx| { ui.release_notes_open = false; cx.notify(); }), cx,
        ))
    }

    pub(crate) fn release_notes_card(&self, id: &'static str, version: &str, notes: String,
        window: &Window, dismiss: impl Fn(&mut Browser, &mut Context<Browser>) + 'static,
        cx: &mut Context<Self>) -> AnyElement {
        self.render_release_showcase_modal(id, version, &notes, window, dismiss, cx)
    }

    pub(crate) fn render_quick_setup(&mut self, step: Step, page: Entity<SettingsUi>, frame: &crate::semantic::Frame, window: &Window,
        cx: &mut Context<Self>) -> AnyElement {
        let d = self.settings_design(cx);
        let t = self.theme.read(cx).clone();
        let available_width = self.workspace.as_ref().map(|w|w.viewport_width)
            .unwrap_or(f32::from(window.viewport_size().width));
        let width = (available_width - 3. * d.card_gap).clamp(1., 760. * d.text_scale);
        let padding = (d.card_padding * 1.6).min(width * 0.09);
        let inner = (width - padding * 2. - 2.).max(1.);
        let height = (f32::from(window.viewport_size().height) - crate::chrome_ui::metrics(&t).title_height - d.card_gap * 3.).max(d.control_height * 3.);
        let wide = inner >= 510. * d.text_scale;
        let content = match step {
            Step::Skin => {
                let language = self.settings_language_picker(CONTROL + 40, page.clone(), cx);
                div().w_full().min_w_0().flex().flex_col().gap(px(d.card_gap))
                    .child(self.settings_content_row(tr("界面语言"), "", inner, 190. * d.text_scale, language, cx))
                    .child(self.quick_setup_skin(inner, cx))
                    .into_any_element()
            }
            Step::Index => self.quick_setup_index(inner, frame, window, page.clone(), cx),
            Step::System => self.render_system_toggles(inner, cx),
            Step::Explore(feature) => self.setup_feature(feature, inner, page.clone(), cx),
            Step::Layout => {
                let menu_page = page.clone();
                let menu = self.settings_content_row(tr("自定义右键菜单"), tr("可以选择显示的操作，并调整菜单顺序。"),
                    inner, 7.*d.field, self.settings_button(CONTROL+27, tr("去调整"), true,
                        move |host,cx| {
                            host.set_quick_setup_step(&menu_page, None, cx);
                            host.open_settings_category(Category::Toolbar.index(), cx);
                        },cx), cx);
                div().w_full().flex().flex_col().gap(px(d.card_gap))
                    .child(self.quick_setup_layout(inner, window, cx)).child(menu).into_any_element()
            }
        };
        let index = step.index();
        let next = Step::ALL.get(index + 1).copied();
        let previous = Step::ALL.get(index.wrapping_sub(1)).copied();
        let close_page = page.clone();
        let back_page = page.clone();
        let next_page = page.clone();
        let close = self.settings_button(CONTROL+20, tr("关闭向导"), true, move |host,cx|
            host.set_quick_setup_step(&close_page, None, cx),cx);
        let back = previous.map(|prev| self.settings_button(CONTROL+21, tr("上一步"), true, move |host,cx|
            host.set_quick_setup_step(&back_page, Some(prev), cx),cx));
        let forward = self.settings_primary_button(CONTROL+22, tr(if next.is_some() { "下一步" } else { "完成" }),
            true, move |host,cx| host.set_quick_setup_step(&next_page, next, cx), cx);
        let segment_width = (inner - d.card_gap * 2.) / Step::ALL.len() as f32;
        let steps = div().w_full().min_w_0().flex_none().flex().items_center().gap(px(d.card_gap / 2.))
            .children(Step::ALL.into_iter().map(|item| {
                let reached = item.index() <= index;
                let active = index == item.index();
                let jump = page.clone();
                let bar = div().flex_none().w(px(segment_width)).py(px(4.)).flex().flex_col().gap(px(d.card_gap / 2.))
                    .child(div().w_full().h(px(3.)).rounded_full().bg(rgb(if reached { t.accent } else { t.border })))
                    .when(wide, |segment| segment.child(div().w(px(segment_width)).truncate()
                        .text_size(px(d.description)).text_color(rgb(if active { t.text } else { t.muted }))
                        .child(item.short_title())));
                self.settings_visual_action(CONTROL+60+item.index() as u64, item.label(),
                    fm_platform_windows::accessibility::Role::RadioButton,
                    super::appearance::SettingsActionState::Checked(active), true, bar,
                    move |host,cx| host.set_quick_setup_step(&jump, Some(item),cx),cx)
            }));
        let heading = div().w_full().min_w_0().flex_none().flex().items_center().justify_between().gap(px(d.card_gap))
            .child(div().flex_1().min_w_0().flex().items_center().gap(px(d.card_gap))
                .child(div().size(px(40.)).flex_none().rounded(px(10.))
                    .border_1().border_color(rgb(ui_style::blend(t.accent, t.raised, 0.20)))
                    .bg(ui_style::surface(&t, ui_style::blend(t.accent, t.raised, 0.10)))
                    .flex().items_center().justify_center()
                    .child(crate::ui_icons::brand(26.)))
                .child(div().flex_1().min_w_0().flex().flex_col().gap(px(d.card_gap / 3.))
                    .child(self.settings_section(step.label(), cx).pt_0().pb_0().text_size(px(d.card_title * 1.28)))
                    .child(self.settings_note(step.detail(), cx))))
            .child(div().flex_none().whitespace_nowrap().px(px(8.)).py(px(3.)).rounded_full()
                .bg(ui_style::surface(&t, ui_style::blend(t.border, t.raised, 0.35)))
                .text_size(px(d.description - 1.)).font_weight(FontWeight::MEDIUM).text_color(rgb(t.muted))
                .child(format!("{} / {}", index + 1, Step::ALL.len())));
        let section = if let Step::Explore(n) = step { index+n } else { index };
        let body = div().id(("quick-setup-step", section as u64)).w_full().min_h_0()
            .overflow_y_scroll()
            .child(ui_style::appear(("quick-setup-transition", section as u64),
                div().w_full().flex_none().pb(px(d.card_gap / 2.)).child(content), &t));
        #[cfg(all(windows, feature = "native-search-default"))]
        let indexing = matches!(step, Step::System | Step::Explore(_))
            && crate::native_search_runtime::enabled()
            && crate::native_search_runtime::status().sources.iter().any(|source| {
                use fm_index::native_filename_index::LivePhase;
                source.can_rebuild && !source.ready
                    && matches!(source.phase, LivePhase::Queued | LivePhase::Enumerating | LivePhase::Finalizing)
            });
        #[cfg(not(all(windows, feature = "native-search-default")))]
        let indexing = false;
        let footer = div().flex_none().flex().flex_wrap().justify_between().items_center().gap(px(d.card_gap))
            .pt(px(d.card_gap)).border_t_1().border_color(rgb(ui_style::blend(t.border, t.raised, 0.52)))
            .child(close).child(div().flex().gap(px(d.card_gap)).children(back).child(forward));
        div().flex_1().min_h_0().min_w_0().flex().flex_col().items_center().justify_center()
            .p(px(d.card_gap))
            .child(div().id("quick-setup-card").w(px(width)).max_w_full().max_h(px(height)).min_h_0()
                .rounded(px(ui_style::CornerRadii::new(&t).surface.max(12.)))
                .border_1().border_color(rgb(ui_style::blend(t.border, t.raised, 0.68)))
                .bg(ui_style::floating_material(&t))
                .shadow(ui_style::elevation::shadows(&t, ui_style::elevation::Elevation::Modal))
                .p(px(padding)).flex().flex_col().gap(px(d.card_gap))
                .child(steps).child(heading)
                .child(body)
                .when(indexing, |card| card.child(self.settings_note(tr("索引正在后台建立，可在「搜索与索引」查看进度。"), cx)))
                .child(footer)).into_any_element()
    }

    fn setup_feature(&self, selected: usize, width: f32, page: Entity<SettingsUi>, cx: &mut Context<Self>) -> AnyElement {
        let features = [
            ("空间分析", "setup.space_title", "setup.space_body", VisualScene::SpaceMap, TryAction::SpaceAnalyzer),
            ("mcp.nav_title", "setup.ai_title", "setup.ai_body", VisualScene::AiMcp, TryAction::SettingsMcp),
            ("git.studio_title", "setup.git_title", "setup.git_body", VisualScene::Git, TryAction::SettingsGit),
        ];
        let d = self.settings_design(cx);
        let t = self.theme.read(cx).clone();
        let (_, title, detail, scene, action) = features[selected];
        let tabs = div().w_full().flex().flex_wrap().gap(px(d.card_gap / 2.))
            .children(features.iter().enumerate().map(|(n, &(label, ..))| {
                let page = page.clone();
                self.settings_radio_choice(CONTROL+70+n as u64, tr(label), n==selected,
                    move |host,cx| host.set_quick_setup_step(&page, Some(Step::Explore(n)), cx), cx)
            }));
        let side_by_side = width >= 610. * d.text_scale.max(1.);
        let visual = div().flex_none().min_w_0()
            .when(side_by_side, |s| s.w(px(width * 0.52)))
            .when(!side_by_side, |s| s.w_full())
            .child(crate::updates::render_visual_scene(scene,&t));
        let caption = div().min_w_0().flex().flex_col().items_start().justify_center().gap(px(d.card_gap))
            .when(side_by_side, |s| s.flex_1())
            .when(!side_by_side, |s| s.w_full())
            .child(self.settings_subtitle(tr(title),cx))
            .child(self.settings_note(tr(detail),cx))
            .child(self.settings_button(CONTROL+74, action.label(), true, move |host,cx| {
                host.set_quick_setup_step(&page,None,cx);
                action.execute(host,cx);
            },cx));
        div().w_full().flex().flex_col().gap(px(d.card_gap)).child(tabs)
            .child(div().w_full().min_w_0().flex().gap(px(d.card_gap * 1.5))
                .when(!side_by_side, |s| s.flex_col()).child(visual).child(caption))
            .into_any_element()
    }

    fn quick_setup_skin(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        use crate::shared_preferences::skin_editor::theme_policy::ThemePolicy;
        let d = self.settings_design(cx);
        let preferences = self.preferences.read(cx);
        let current = builtin_skins::active(&preferences.prefs);
        let mode = preferences.theme_policy();
        let t = self.theme.read(cx).clone();
        // Grid tracks share fractional pixels without wrapping the third swatch to a new row.
        let columns = if width >= 480. * d.text_scale { 3 } else if width >= 300. * d.text_scale { 2 } else { 1 };
        let skins = div().w_full().min_w_0().grid().grid_cols(columns).gap(px(d.card_gap / 1.5)).children(
            builtin_skins::list().iter().enumerate().map(|(index, skin)| {
                use super::appearance::SettingsActionState;
                let id = skin.id;
                let palette = builtin_skins::document(id);
                let palette = palette.palette(t.skin);
                let selected = current == Some(id);
                let preview = super::skins_entry::skin_preview_thumbnail(palette, 48.);
                let title = tr(skin.name);
                let body = ui_style::choice_card(&t, ui_style::ChoiceCardState { selected, enabled: true })
                    .w_full().min_w_0().p(px(d.card_gap * 0.65)).rounded(px(9.))
                    .flex().flex_col().gap(px(5.)).child(preview)
                    .child(div().min_w_0().text_size(px(d.description))
                        .font_weight(if selected { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                        .child(title.to_owned()));
                self.settings_visual_action(CONTROL + index as u64, title, fm_platform_windows::accessibility::Role::RadioButton,
                    SettingsActionState::Checked(selected), true, body, move |host, cx|
                        host.preferences.update(cx, |state, cx| {
                            if let Err(error) = state.select_builtin_skin(id, cx) { state.notice = error; cx.notify(); }
                        }), cx)
            }));
        let modes = div().flex_none().flex().flex_wrap().gap(px(d.card_gap/2.)).children(
            [(ThemePolicy::System,"跟随系统"),(ThemePolicy::Fixed(Skin::Light),"浅色"),
             (ThemePolicy::Fixed(Skin::Dark),"深色")].into_iter().enumerate().map(|(index,(p,label))|
                self.settings_radio_choice(CONTROL+7+index as u64,tr(label),mode==p,
                    move |host,cx|host.preferences.update(cx, |state,cx| state.set_theme_policy(p,cx)),cx)));
        div().flex().flex_col().gap(px(d.card_gap)).child(skins).child(modes).into_any_element()
    }

    fn setup_pinned_layout(&self, width: f32, window: &Window, cx: &mut Context<Self>) -> Div {
        use super::appearance::SettingsActionState;
        use crate::sidebar::presentation::{PIN_GRID_GAP, PIN_TILE_ICON};
        use fm_platform_windows::accessibility::Role;

        let d = self.settings_design(cx);
        let t = self.theme.read(cx).clone();
        let state = self.preferences.read(cx);
        let writable = state.sidebar_writable();
        let current = state.prefs.workspace.pinned_grid;
        let choices = [(false, tr("setup.pins_list")), (true, tr("setup.pins_grid"))]
            .map(|(grid, label)| (grid, label, self.settings_text_width(label, d.field, FontWeight::MEDIUM, window, cx)));
        // The same localized examples in both layouts keep the comparison independent of
        // how many pins a new profile has, without reading directories or exposing paths.
        let examples = [tr("图片"), tr("音乐"), tr("视频")];
        let size = t.details_font_size.clamp(12., 14.);
        let name_width = examples.iter().map(|name|
            self.settings_text_width(name, size, FontWeight::NORMAL, window, cx)
        ).fold(0_f32, f32::max);
        let column = (name_width + 4.).max(56.);
        let sample_width = 3. * column + 2. * PIN_GRID_GAP;
        let tile_width = sample_width.max(choices[0].2).max(choices[1].2) + 2. * d.card_gap + 2.;
        let desired = (476. * d.text_scale).max(2. * tile_width + d.card_gap);
        let available = d.content_row(width, desired).action;
        let options = div().w(px(available)).min_w_0().grid().gap(px(d.card_gap))
            .grid_cols(if available >= 2. * tile_width + d.card_gap { 2 } else { 1 })
            .children(choices.map(|(grid, label, text_width)| {
                let selected = current == grid;
                let preview = div().flex_none().w_full().h(px(74.)).flex().items_center()
                    .justify_center().gap(px(PIN_GRID_GAP)).text_size(px(size))
                    .line_height(px((size * 1.3).ceil()))
                    .when(!grid, |p| p.flex_col())
                    .children(examples.map(|name| {
                        let side = if grid { PIN_TILE_ICON } else { 18. };
                        div().flex_none().flex().items_center().gap(px(if grid { 3. } else { 8. }))
                            .when(grid, |p| p.flex_col().w(px(column)))
                            .when(!grid, |p| p.w(px(name_width + side + 8.)))
                            .child(crate::ui_icons::navigation_directory(None, side, &t))
                            .child(div().w(px(name_width)).flex_none().whitespace_nowrap()
                                .when(grid, |p| p.text_center()).child(name))
                    }));
                let body = ui_style::choice_card(&t, ui_style::ChoiceCardState { selected, enabled: writable })
                    .w_full().min_w_0().p(px(d.card_gap)).flex().flex_col().items_center()
                    .gap(px(8.)).when(available >= tile_width, |card| card.child(preview))
                    .child(div().w(px(text_width)).max_w_full().flex_none().text_center()
                        .text_size(px(d.field)).font_weight(FontWeight::MEDIUM)
                        .when(selected && writable, |title| title.text_color(rgb(t.accent))).child(label));
                self.settings_visual_action(CONTROL + 16 + u64::from(grid), label, Role::RadioButton,
                    SettingsActionState::Checked(selected), writable, body, move |host, cx| {
                        if host.preferences.read(cx).prefs.workspace.pinned_grid != grid {
                            host.settings_workspace_command(WorkspaceCommand::SetPinnedGrid(grid), cx);
                        }
                    }, cx)
            }));
        self.settings_content_row(tr("侧栏固定文件夹"), "", width, desired, options.into_any_element(), cx)
    }

    fn quick_setup_layout(&self, width: f32, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let d = self.settings_design(cx);
        let state = self.preferences.read(cx);
        let writable = state.sidebar_writable();
        let bar = state.prefs.bookmark_bar_visible;
        let stripes = state.prefs.view.alternating_rows;
        let launcher = crate::quick_hotkey::launcher_enabled(&state.prefs);
        let hotkey = crate::quick_hotkey::enabled(&state.prefs);
        let resident = state.prefs.keep_background_after_close();
        let checks: [(&str, &str, bool, fn(&mut Self, &mut Context<Self>)); 6] = [
            ("书签栏","在目录上方显示常用文件夹。",bar,|host,cx| {
                let shown=host.preferences.read(cx).prefs.bookmark_bar_visible;
                host.apply_reference(Surface::Bar,Command::SetBarVisible(!shown),cx);
            }),
            ("交替行底色","让文件列表的相邻行更容易区分。",stripes,|host,cx|
                host.preferences.update(cx,|s,cx|s.change(|p|p.view.alternating_rows=!p.view.alternating_rows,cx))),
            (crate::quick_hotkey::LAUNCHER_LABEL, crate::quick_hotkey::LAUNCHER_DETAIL, launcher,
                Browser::toggle_search_launcher),
            ("全局搜索快捷键","在其他窗口中也能呼出启动器。",hotkey,|host,cx|
                host.toggle_global_hotkey(cx)),
            (super::general::KEEP_BACKGROUND_LABEL, super::general::KEEP_BACKGROUND_HELP,
                resident, Browser::toggle_background_after_close),
            ("opening.blank_parent", "opening.blank_parent_hint", state.prefs.opening.double_click_blank_parent,
                Browser::toggle_blank_parent),
        ];
        let gap = d.card_gap;
        let columns = if width >= 600. * d.text_scale { 2. } else { 1. };
        let row_width = ((width - (columns - 1.) * gap) / columns).floor();
        let controls = div().w_full().min_w_0().flex().flex_wrap().gap(px(gap))
            .children(checks.into_iter().enumerate().map(
                |(index, (label, detail, value, apply))| {
                    let active = writable && (label != "全局搜索快捷键" || launcher);
                    let toggle = self.settings_toggle_available(
                        CONTROL + 10 + index as u64, tr(label), value, active, apply, cx);
                    self.settings_content_row(tr(label), tr(detail), row_width, d.toggle_width, toggle, cx)
                },
            ));
        div().w_full().flex().flex_col().gap(px(gap))
            .child(self.setup_pinned_layout(width, window, cx))
            .child(controls)
            .child(self.folder_view_scope_row(width, cx))
            .into_any_element()
    }

    fn quick_setup_index(&mut self, _width: f32, _frame: &crate::semantic::Frame,
        _window: &Window, _page: Entity<SettingsUi>, cx: &mut Context<Self>) -> AnyElement {
        #[cfg(all(windows, feature = "native-search-default"))]
        if crate::native_search_runtime::enabled() {
            return self.index_location_controls(_width, _frame, _window, Some(_page), cx);
        }
        self.settings_note(tr("此运行环境没有磁盘索引组件。"),cx).into_any_element()
    }
}
