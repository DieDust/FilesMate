pub use crate::shared_preferences::{Shared, State, entity};

use crate::{Browser, TabKind, app_lifecycle, input, semantic};
use gpui::{prelude::*, *};
use crate::settings_tab::category::Category;
impl Browser {
    pub(super) fn sync_text_settings(&mut self, cx: &mut Context<Self>) {
        self.sync_font_settings(cx);
        self.sync_depth_settings(cx);
    }
    pub(crate) fn sync_font_settings(&mut self, cx: &mut Context<Self>) {
        let p = self.preferences.read(cx).prefs.clone();
        for (input, text) in [
            (&self.pref_font, p.font),
            (&self.pref_name_size, p.name_size.to_string()),
            (&self.pref_details_size, p.details_size.to_string()),
        ] {
            input.update(cx, |i, cx| {
                i.buffer.text = text;
                i.buffer.selection = i.buffer.text.len()..i.buffer.text.len();
                i.buffer.marked = None;
                i.buffer.anchor = i.buffer.text.len();
                cx.notify();
            });
        }
    }
    pub(crate) fn sync_depth_settings(&mut self, cx: &mut Context<Self>) {
        let depth = self.preferences.read(cx).prefs.recursive_depth.to_string();
        self.pref_depth.update(cx, |i, cx| {
            i.buffer.text = depth;
            i.buffer.selection = i.buffer.text.len()..i.buffer.text.len();
            i.buffer.marked = None;
            i.buffer.anchor = i.buffer.text.len();
            cx.notify();
        });
    }
    pub(super) fn save_text_settings(&mut self, cx: &mut Context<Self>) {
        let category = self.settings_category(cx);
        if category == Category::ViewPreview.index() {
            self.apply_depth_setting(cx);
        } else if category == Category::Appearance.index() {
            self.apply_font_settings(cx);
        } else if category == Category::FilterSort.index() {
            if let Some(page) = self.active_settings_presentation() {
                self.filter_sort_save(&page, cx);
            }
        }
    }
    pub(crate) fn step_preferences(&mut self, redo: bool, cx: &mut Context<Self>) {
        let result = (|| -> Result<Option<u64>, String> {
            let Some(prefs) = self.preferences.read(cx).preview_history(redo)? else { return Ok(None); };
            let binding = self.preferences.read(cx).prefs.search.global_hotkey.clone();
            let mut native = if binding != prefs.search.global_hotkey && crate::quick_hotkey::enabled(&prefs) {
                crate::quick_hotkey::prepare_history_binding(&prefs.search.global_hotkey, cx)?
            } else { None };
            match self.preferences.update(cx, |s, cx| s.apply_history(prefs, redo, cx)) {
                Ok((revision, edit)) => {
                    if let Some(native) = native {
                        crate::quick_hotkey::finish_history_binding(native, revision, binding, cx);
                    }
                    self.sync_text_settings(cx);
                    Ok(Some(edit))
                }
                Err(error) => {
                    if let Some(native) = &mut native { native.stop(); }
                    Err(error)
                }
            }
        })();
        let recorded = result.as_ref().ok().copied().flatten();
        let appearance = recorded.is_some_and(|edit| {
            self.preferences.read(cx).settings_history_step(!redo)
                .is_some_and(|step| step.id == edit && step.appearance)
        });
        let (title, detail, error) = match result {
            Ok(Some(_)) => (if redo { "已重做设置更改" } else { "已撤回设置更改" }, String::new(), false),
            Ok(None) => (if redo { "没有可重做的设置更改" } else { "没有可撤回的设置更改" }, String::new(), false),
            Err(error) => ("设置更改未应用", error, true),
        };
        self.operations.update(cx, |hub, cx| {
            if let Some(edit) = recorded {
                if !appearance {
                    if hub.settings_activity.len() == 128 { hub.settings_activity.pop_front(); }
                    hub.settings_activity.push_back(crate::operation_history::SettingsActivity::new(edit, redo));
                }
                hub.history_ui_revision = hub.history_ui_revision.wrapping_add(1);
            }
            hub.delete_feedback.settings_result(title.into(), detail, error);
            cx.notify();
        });
        cx.notify();
    }

    pub(super) fn open_settings(&mut self, cx: &mut Context<Self>) {
        if crate::workspace_host::route_outer_page(self, cx, |owner, cx| owner.open_settings(cx)) {
            return;
        }
        if self.is_primary {
            self.ensure_settings_tab(cx);
        } else {
            if app_lifecycle::primary_window(cx).is_none_or(|handle| {
                handle.update(cx, |s, w, cx| {
                    s.ensure_settings_tab(cx);
                    w.activate_window();
                }).is_err()
            }) {
                self.operation_error(fm_settings::localization::tr("主窗口已关闭，无法定位设置标签").into(), cx);
            }
        }
    }
    /// Keep navigation and its destination category in the same Browser callback.
    pub(crate) fn open_settings_category(&mut self, category: usize, cx: &mut Context<Self>) {
        if crate::workspace_host::route_outer_page(self, cx, move |owner, cx| {
            owner.open_settings_category(category, cx);
        }) { return; }
        if self.is_primary {
            self.ensure_settings_tab(cx);
            if self.tabs[self.active].kind == TabKind::Settings {
                self.set_settings_category(category, cx);
            }
        } else {
            if app_lifecycle::primary_window(cx).is_none_or(|handle| {
                handle.update(cx, |owner, window, cx| {
                    owner.open_settings_category(category, cx);
                    window.activate_window();
                }).is_err()
            }) {
                self.operation_error(fm_settings::localization::tr("\u{4e3b}\u{7a97}\u{53e3}\u{5df2}\u{5173}\u{95ed}\u{ff0c}\u{65e0}\u{6cd5}\u{5b9a}\u{4f4d}\u{8bbe}\u{7f6e}\u{6807}\u{7b7e}").into(), cx);
            }
        }
    }
    fn ensure_settings_tab(&mut self, cx: &mut Context<Self>) {
        if self.tabs[self.active].kind != TabKind::Settings {
            self.settings_return_session = Some(self.tabs[self.active].session.id);
        }
        let existing = self.tabs.iter().position(|t| t.kind == TabKind::Settings);
        if existing.is_none() && self.tabs.len() >= fm_settings::TAB_LIMIT {
            self.operation_error(fm_settings::localization::tr("标签最多32个，请先关闭一个目录标签").into(), cx);
            return;
        }
        let i = if let Some(i) = existing {
            i
        } else {
            match self.add_tab_content(std::path::PathBuf::new(),TabKind::Settings,cx){Ok(i)=>i,Err(e)=>{self.operation_error(e,cx);return;}}
        };
        self.activate_page_host(self.tabs[i].session.id, cx);
        self.ensure_workspace_settings(cx);
        self.refresh_system_toggles(cx);
        if self.settings_category(cx) == Category::General.index() {
            self.prefetch_default_pin_locations(cx);
        }
        self.restore_list_focus = true;
        self.accessibility_epoch += 1;
        crate::record(
            serde_json::json!({"event":"settings_tab","session":self.tabs[i].session.id,"tabs":self.tabs.len(),"count":self.tabs.iter().filter(|t|t.kind==TabKind::Settings).count(),"category":self.settings_category(cx),"scroll":(0..Category::COUNT).map(|c|f32::from(self.settings_scroll(c,cx).offset().y)).collect::<Vec<_>>()}),
        );
        cx.notify();
    }
    pub(super) fn close_active_tab(&mut self, cx: &mut Context<Self>) {
        if self.approved_chrome.batch_closing_tabs { return; }
        if let Some(session) = self.tabs.get(self.active).map(|tab| tab.session.id) {
            self.request_tab_close(session, cx);
        }
    }
    pub(super) fn close_tab_at(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(session) = self.tabs.get(index).map(|tab| tab.session.id) {
            self.commit_tab_close(session, cx);
        }
    }
    // A hidden settings page must retain its entity beyond consecutive render frames.
    pub(crate) fn settings_presentation(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Entity<crate::settings_tab::appearance::SettingsUi> {
        if let Some(page) = &self.tabs[self.active].workspace_settings {
            return page.presentation.clone();
        }
        let preferences = self.preferences.clone();
        let theme = self.theme.clone();
        self.tabs[self.active].legacy_settings_presentation.get_or_insert_with(|| {
            let presentation = cx.new(|cx| {
                crate::settings_tab::appearance::SettingsUi::new(preferences, theme, cx)
            });
            cx.observe(&presentation, |_, _, cx| cx.notify()).detach();
            presentation
        }).clone()
    }
    pub(super) fn render_settings(
        &mut self,
        viewport_width: f32,
        window: &mut Window,
        frame: &semantic::Frame,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let design = crate::settings_tab::design::Design::for_width(viewport_width);
        self.ensure_workspace_settings(cx);
        self.settings_query.update(cx, |input, _| { input.chrome = false; input.role = input::InputRole::SettingsQuery; input.set_placeholder("\u{641c}\u{7d22}\u{8bbe}\u{7f6e}"); });
        self.pref_depth.update(cx, |input, _| input.role = input::InputRole::SettingsControl);
        let settings_ui = self.settings_presentation(cx);
        if settings_ui.read(cx).wallpaper_editor.is_some() {
            return self.render_wallpaper_editor(settings_ui, window, cx);
        }
        let guide = settings_ui.read(cx).quick_setup;
        if let Some(step) = guide {
            let guide = self.render_quick_setup(step, settings_ui, frame, window, cx);
            return div().flex_1().min_h_0().min_w_0().flex().flex_col()
                .child(guide).into_any_element();
        }
        let preview_viewport = size(px(viewport_width), window.viewport_size().height);
        settings_ui.update(cx, |ui, _| {
            ui.preview_viewport = preview_viewport;
            ui.list_shortcut = None;
        });
        let (category, scroll) = self.settings_category_scroll(cx);
        let category = Category::from_index(category).destination();
        let entry = settings_ui.update(cx, |ui, _| {
            if ui.page_category != Some(category.index()) {
                ui.page_category = Some(category.index());
                ui.dismiss_shortcut_edit();
                ui.page_entry.begin();
            }
            ui.page_entry.id("settings-page-entry")
        });
        let collection = matches!(category, Category::Bookmarks | Category::History);
        let measured = if collection {
            design.page_with_content_limit(viewport_width, viewport_width)
        } else {
            design.page(viewport_width)
        };
        let layout = crate::settings_tab::layout::Layout {
            navigation_width: measured.rail,
            compact_navigation: measured.compact,
            content_width: measured.content,
            padding: measured.padding,
            font_columns: crate::settings_tab::layout::Layout::font_columns(measured.content, design.card_padding, t.font_size),
        };
        let navigation_category = category.navigation_destination();
        let panel_corner = if crate::workspace_host::panel_mode(self) {
            0.
        } else {
            crate::ui_style::inset_radius(crate::ui_style::Metrics::new(&t).card_radius, 1.)
        };
        let navigation_choices = crate::ui_style::ChoiceGroup::new("settings-navigation-choice", Some(navigation_category.navigation_id()), &t).navigation_surface();
        let brand_header = div()
            .w_full()
            .min_w_0()
            .flex_none()
            .pb(px(12.))
            .mb(px(8.))
            .px(px(if measured.compact { 0. } else { 8. }))
            .border_b_1()
            .border_color(rgb(crate::ui_style::blend(t.border, t.sidebar, 0.45)))
            .flex()
            .items_center()
            .when(measured.compact, |d| d.justify_center())
            .gap(px(9.))
            .child(
                div()
                    .size(px(28.))
                    .flex_none()
                    .rounded(px(7.))
                    .bg(crate::ui_style::surface(&t, crate::ui_style::blend(t.accent, t.sidebar, 0.10)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(crate::ui_icons::brand(20.)),
            )
            .when(!measured.compact, |d| {
                d.child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_size(px(13.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(t.text))
                                .truncate()
                                .child("FilesMate"),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(rgb(t.muted))
                                .truncate()
                                .child(fm_settings::localization::tr("设置")),
                        ),
                )
            });
        let mut navigation = div()
            .id("settings-navigation")
            .w(px(layout.navigation_width))
            .min_w_0()
            .flex_shrink_0()
            .h_full()
            .flex()
            .flex_col()
            .bg(crate::ui_style::surface(&t, t.sidebar))
            .rounded_tl(px(panel_corner))
            .border_r_1()
            .border_color(rgb(crate::ui_style::blend(t.border, t.panel, 0.57)))
            .px(px(if measured.compact { 3. } else { 8. }))
            .pt(px(layout.padding))
            .child(brand_header);
        navigation = navigation.child(self.settings_keyboard_choices(Category::NAVIGATION.into_iter().map(|c| c.navigation_id()).collect(), navigation_choices.finish(
            div()
                .flex_1()
                .min_h_0()
                .id("settings-navigation-scroll")
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(design.card_gap / 3.))
                .pb(px(layout.padding))
                .children(
                    Category::NAVIGATION
                    .into_iter()
                    .map(|destination| {
                        let icon = match destination {
                            Category::General => crate::ui_catalog::Glyph::Settings,
                            Category::Appearance | Category::Skins => crate::ui_catalog::Glyph::Theme,
                            Category::Files => crate::ui_catalog::Glyph::Folder,
                            Category::ViewPreview => crate::ui_catalog::Glyph::View,
                            Category::SearchIndex => crate::ui_catalog::Glyph::Search,
                            Category::Shortcuts => crate::ui_catalog::Glyph::Keyboard,
                            Category::Devices => crate::ui_catalog::Glyph::Devices,
                            Category::Mcp => crate::ui_catalog::Glyph::Share,
                            Category::FilterSort => crate::ui_catalog::Glyph::Filter,
                            Category::Toolbar => crate::ui_catalog::Glyph::More,
                            Category::Bookmarks => crate::ui_catalog::Glyph::Pin,
                            Category::Tags => crate::ui_catalog::Glyph::Tag,
                            Category::History => crate::ui_catalog::Glyph::History,
                            Category::Diagnostics => crate::ui_catalog::Glyph::Info,
                        };
                        let settings_ui = settings_ui.clone();
                        navigation_choices.item(destination.navigation_id(), self.settings_navigation_choice(
                            destination.navigation_id(),
                            destination.title(),
                            icon,
                            navigation_category == destination,
                            layout.compact_navigation,
                            (layout.navigation_width - if measured.compact { 6. } else { 16. } - 1.).max(0.),
                            move |s, cx| {
                                settings_ui.update(cx, |ui, _| {
                                    ui.pending_reveal = None;
                                    ui.settings_search.cancel_reveal();
                                    ui.dismiss_picker(false);
                                    ui.search_index.maintenance_action = None;
                                });
                                s.close_settings_skin_editors(cx);
                                s.set_settings_category(destination.index(), cx);
                            },
                            cx,
                        ))
                    }),
                ),
        ), cx).flex_1().min_h_0().flex().flex_col());
        let title = category.title();
        let title_width = self.settings_text_width(title, design.heading, FontWeight::SEMIBOLD, window, cx) + 12.;
        let search_width = (layout.content_width * 0.42).clamp(224., 312.).min(layout.content_width);
        let inline_header = title_width + search_width + design.column_gap <= layout.content_width;
        let title_id = crate::settings_tab::settings_search::PAGE_HEADING;
        let heading = self.settings_heading(title, "", cx)
            .relative()
            .min_h(px(design.control_height)).justify_center().px(px(6.))
            .w(px(if inline_header { title_width } else { layout.content_width }))
            .id(title_id);
        let heading = crate::ui_style::appear_header(
            ("settings-header-entry", category.index()),
            self.settings_search_reveal(title_id, heading, cx),
            &t,
        );
        let header_content = div().w(px(layout.content_width)).max_w_full().min_w_0()
            .flex().flex_col().gap(px(design.card_gap / 2.))
            .when(category == Category::FilterSort, |body| {
                let back = self.settings_button(74780, Category::Files.title(), true,
                    |host, cx| host.set_settings_category(Category::Files.index(), cx), cx);
                body.child(div().flex().items_center().gap(px(design.card_gap / 2.))
                    .child(crate::ui_style::glyph(crate::ui_catalog::Glyph::Back, design.field, t.muted))
                    .child(back))
            })
            .child(div().w_full().min_w_0().flex().gap(px(design.column_gap))
                .when(inline_header, |header| header.items_center().justify_between())
                .when(!inline_header, |header| header.flex_col().gap(px(design.card_gap)))
                .child(heading)
                .child(self.render_settings_search(
                    if inline_header { search_width } else { layout.content_width },
                    settings_ui.clone(), frame, window, cx,
                )));
        let mut header = Some(div().id("settings-page-header").min_w_0().w_full().flex_none()
            .flex().justify_center().px(px(layout.padding)).pt(px(layout.padding)).pb(px(14.))
            .border_b_1().border_color(rgb(crate::ui_style::blend(t.border, t.canvas, 0.50)))
            .bg(crate::ui_style::surface(&t, t.canvas))
            .child(header_content));
        let mut content = div()
            .w(px(layout.content_width))
            .max_w(px(layout.content_width))
            .flex_shrink_0()
            .min_w_0()
            .flex()
            .flex_col();
        if let Some(editor) = self.render_settings_skin_editor(settings_ui.clone(), viewport_width,
            layout.content_width, frame, cx) {
            header = None;
            content = div().w(px(layout.content_width)).max_w_full().min_w_0().child(editor);
        } else {
            content = match category {
                Category::General => content.child(self.render_settings_general(layout.content_width, settings_ui.clone(), window, cx)),
                Category::Appearance => content.child(self.render_settings_appearance_page(layout.content_width, settings_ui.clone(), frame, window, cx)),
                Category::Files => content.child(self.render_settings_files_page(layout.content_width, settings_ui.clone(), window, cx)),
                Category::ViewPreview => content.child(self.render_settings_view_preferences(layout.content_width, settings_ui.clone(), window, cx)),
                Category::SearchIndex => content.child(self.render_settings_search_page(layout.content_width, frame, window, cx)),
                Category::Shortcuts => content.child(self.render_shortcut_settings(layout.content_width, settings_ui.clone(), window, cx)),
                Category::Devices => content.child(self.render_settings_transfer_page(layout.content_width, window, cx)),
                Category::Mcp => content.child(self.render_mcp_settings_page(layout.content_width, settings_ui.clone(), cx)),
                Category::FilterSort => content.child(self.render_settings_filter_sort_page(layout.content_width, settings_ui.clone(), window, cx)),
                Category::Bookmarks => content.child(self.render_settings_bookmarks(layout.content_width, settings_ui.clone(), &scroll, frame, window, cx)),
                Category::Tags => content.child(self.render_tag_settings(layout.content_width, frame, window, cx)),
                Category::History => content.child(self.render_settings_history(layout.content_width, settings_ui.clone(), &scroll, frame, window, cx)),
                Category::Diagnostics => content.child(self.render_diagnostics(layout.content_width, settings_ui.clone(), frame, cx)),
                Category::Skins => content.child(self.render_settings_appearance_page(layout.content_width, settings_ui.clone(), frame, window, cx)),
                Category::Toolbar => content.child(self.render_toolbar_settings(layout.content_width, window, cx)).child(div().mt(px(design.card_gap)).child(self.settings_card("toolbar-context-menu",fm_settings::localization::tr("右键菜单"),layout.content_width,self.render_shell_menu_preference((layout.content_width - 2. * design.card_padding - 2.).max(1.), settings_ui.clone(), frame, window, cx),cx))),
            };
        }
        let notice = self.preferences.read(cx).notice.clone();
        // Loading happens before the saved language is published. Render this
        // known application status in the active locale, including after a switch.
        // Preserve detailed errors and any interpolated paths verbatim.
        let notice = if fm_settings::localization::is_text("已加载独立设置（旧版原件保留）", &notice) {
            fm_settings::localization::tr("已加载独立设置（旧版原件保留）").to_owned()
        } else { notice };
        if !notice.is_empty() && !fm_settings::localization::is_text("独立设置已保存", &notice) && !fm_settings::localization::is_text("正在保存独立设置", &notice) && !fm_settings::localization::is_text("Collection references are saving", &notice) {
            let note = semantic::element(
                div().min_w_0().px(px(8.)).py(px(10.)).text_size(px(design.description))
                    .text_color(rgb(t.muted)).child(notice.clone()),
                540, 1, fm_platform_windows::accessibility::Role::Label,
                fm_settings::localization::tr("\u{8bbe}\u{7f6e}\u{63d0}\u{793a}"), None, None, frame,
            ).value(notice);
            if layout.compact_navigation {
                content=content.child(div().w_full().min_w_0().mt(px(design.card_gap)).child(note));
            } else {navigation=navigation.child(note);}
        }
        let actions = if category == Category::FilterSort
            && self.filter_sort_footer_available(&settings_ui, cx) {
            Some(div().w_full().min_w_0().flex_none().flex().justify_center()
                .px(px(layout.padding)).py(px(design.card_gap))
                .border_t_1().border_color(rgb(t.border))
                .bg(crate::ui_style::surface(&t, t.canvas))
                .child(div().w(px(layout.content_width)).max_w_full().min_w_0()
                    .child(self.filter_sort_footer(settings_ui.clone(), cx))))
        } else { None };
        // At high zoom a short window can scroll the page chrome. Scrollable
        // collection panes still consume their own wheel input.
        let content = if collection {
            let stacked = layout.content_width
                < crate::settings_tab::management::COLLECTION_SIDE_BY_SIDE_MIN_WIDTH * design.text_scale;
            content.flex_1().min_h(px(if stacked { 472. } else { 304. }))
        } else {
            content.flex_none()
        };
        let content = div()
            .id(("settings-category", category.index()))
            .flex().flex_col().items_center().flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_y_scroll()
            .when(!collection, |region| region.track_scroll(&scroll))
            .px(px(layout.padding))
            .pt(px(layout.padding))
            .pb(px(layout.padding))
            .child(crate::ui_style::appear_page(entry, content, &t));
        div().id("settings-surface")
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .rounded_tl(px(panel_corner))
            .bg(crate::ui_style::surface(&t, t.canvas))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .flex()
                    .child(navigation)
                    .child(div().flex_1().min_w_0().min_h_0().flex().flex_col()
                        .children(header).child(content).children(actions)),
            )
            .children(self.render_release_card(settings_ui, window, cx))
            .into_any_element()
    }
    pub(super) fn preference_input(
        &self,
        label: &str,
        id: u64,
        input: Entity<input::Input>,
        _kind: semantic::InputKind,
        frame: &semantic::Frame,
        cx: &App,
    ) -> AnyElement {
        div()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(self.theme.read(cx).gap))
            .when(id != 920, |d| {
                d.child(
                    div()
                        .w_full()
                        .line_height(relative(1.4))
                        .child(label.to_string()),
                )
            })
            .child(
                div().w_full().min_w_0().max_w_full().child(
                    semantic::element(
                        input.clone(),
                        id,
                        1,
                        fm_platform_windows::accessibility::Role::TextInput,
                        label,
                        Some(semantic::Route::InputEntity(input.clone())),
                        Some(input.read(cx).focus.clone()),
                        frame,
                    )
                    .value(input.read(cx).buffer.text.clone()),
                ),
            )
            .into_any_element()
    }
}
