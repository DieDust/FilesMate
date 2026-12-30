//! The picker owns its browsing mode and colors. The host keeps its window
//! preferences, and external applications still own every native choice.
use super::*;
use fm_contracts::Skin;
use fm_settings::view_preferences::{IconSize, ViewMode, ViewPreferences};

pub(super) fn selection_end(name: &str) -> usize {
    name.rfind('.')
        .filter(|&i| i > 0 && i + 1 < name.len())
        .unwrap_or(name.len())
}

fn picker_view(mut view: ViewPreferences) -> ViewPreferences {
    view.mode = ViewMode::Icons;
    view.type_cards_return = None;
    view.icon_size = IconSize::Huge;
    view
}

pub(super) fn initial_view(cx: &mut Context<Browser>) -> Entity<ViewPreferences> {
    let view = crate::settings::entity(cx).read(cx).prefs.view.clone();
    cx.new(|_| picker_view(view))
}

fn apply_picker_colors(t: &mut ThemeSnapshot) {
    if t.custom_colors || t.explorer || t.skin == Skin::Forest {
        return;
    }
    t.skin = Skin::Dark;
    t.canvas = 0x191d23;
    t.panel = 0x15181d;
    t.raised = 0x22272f;
    t.sidebar = 0x20252d;
    t.text = 0xf3f5f8;
    t.muted = 0xbcc5d1;
    t.border = 0x414854;
    t.accent = 0x76baff;
    t.selected = 0x3a4b61;
    t.hover = 0x303b4b;
    t.disabled = 0x97a1af;
    t.focus = t.accent;
    t.on_accent = 0x09182a;
    t.search_hit = 0xffd480;
    t.search_hit_text = 0x15181d;
    t.folder = 0xffc754;
    t.danger = 0xffa0a5;
    t.radius = t.radius.min(7.);
}

pub(crate) fn picker_theme(theme: &Entity<ThemeSnapshot>, cx: &mut App) -> Entity<ThemeSnapshot> {
    let mut local = theme.read(cx).clone();
    if local.custom_colors || local.explorer || local.skin == Skin::Forest {
        return theme.clone();
    }
    apply_picker_colors(&mut local);
    cx.new(|_| local)
}

pub(super) fn field_border(t: &ThemeSnapshot) -> u32 {
    ui_style::blend(t.muted, t.raised, 0.52)
}

pub(super) fn select_field(
    id: &'static str,
    value: String,
    open: bool,
    t: &ThemeSnapshot,
) -> Stateful<Div> {
    let tip = value.clone();
    let theme = t.clone();
    let hover = rgb(ui_style::blend(t.accent, t.raised, 0.10));
    div()
        .id(id)
        .h(px(32.))
        .w_full()
        .min_w_0()
        .flex()
        .items_center()
        .justify_between()
        .px(px(11.))
        .gap(px(8.))
        .rounded(px(5.))
        .border_1()
        .border_color(rgb(if open { t.accent } else { field_border(t) }))
        .bg(rgb(ui_style::blend(t.panel, t.raised, 0.20)))
        .text_size(px(13.5))
        .text_color(rgb(t.text))
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .tooltip(move |_, cx| {
            cx.new(|_| ui_style::Hint {
                text: tip.clone(),
                theme: theme.clone(),
            })
            .into()
        })
        .child(div().min_w_0().flex_1().truncate().child(value))
        .child(ui_style::glyph(Glyph::ChevronDown, 12., t.muted))
}

pub(super) fn menu(
    id: &'static str,
    t: &ThemeSnapshot,
    cx: &mut Context<Browser>,
) -> Stateful<Div> {
    div()
        .id(id)
        .occlude()
        .absolute()
        .bottom(px(37.))
        .right_0()
        .w_full()
        .max_h(px(218.))
        .overflow_y_scroll()
        .p(px(4.))
        .rounded(px(8.))
        .border_1()
        .border_color(rgb(field_border(t)))
        .bg(rgb(t.raised))
        .shadow_lg()
        .flex()
        .flex_col()
        .gap(px(2.))
        .on_mouse_down_out(cx.listener(|browser, _, _, cx| {
            browser.picker_dismiss_filter_menu(cx);
        }))
}

fn filter_control(
    session: &PickerSession,
    t: &ThemeSnapshot,
    frame: &semantic::Frame,
    cx: &mut Context<Browser>,
) -> AnyElement {
    let open = session.filter_menu_open;
    let current = session
        .filters
        .get(session.active_filter)
        .map(|f| f.label.clone())
        .unwrap_or_else(|| tr("所有文件 (*.*)").to_owned());
    let toggle: semantic::Command = std::rc::Rc::new(|host, cx| {
        if let Some(session) = host.picker_session.as_mut() {
            session.radio_menu_open = false;
            session.filter_menu_open = !session.filter_menu_open;
            cx.notify();
        }
    });
    let click = toggle.clone();
    let trigger = semantic::element(
        select_field("picker-filter-trigger", current.clone(), open, t).on_click(cx.listener(
            move |host, _, _, cx| {
                click(host, cx);
                cx.stop_propagation();
            },
        )),
        9_410_004,
        1,
        Role::Button,
        current,
        Some(semantic::Route::Button {
            key: "picker-type-toggle",
            run: toggle,
        }),
        None,
        frame,
    );
    let mut root = div().flex_1().min_w_0().relative().child(trigger);
    if open {
        let mut list = menu("picker-filter-menu", t, cx);
        for (idx, item) in session.filters.iter().enumerate() {
            let selected = idx == session.active_filter;
            let hover = rgb(ui_style::blend(t.accent, t.raised, 0.14));
            let run: semantic::Command =
                std::rc::Rc::new(move |host, cx| host.picker_select_filter(idx, cx));
            let click = run.clone();
            let body = div()
                .id(("picker-filter-option", idx))
                .w_full()
                .min_h(px(31.))
                .flex_none()
                .px(px(9.))
                .py(px(5.))
                .rounded(px(5.))
                .when(selected, |d| d.bg(rgb(t.selected)))
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(px(8.))
                .text_color(rgb(t.text))
                .text_size(px(13.))
                .hover(move |s| s.bg(hover))
                .on_click(cx.listener(move |host, _, _, cx| {
                    click(host, cx);
                    cx.stop_propagation();
                }))
                .child(div().flex_1().min_w_0().child(item.label.clone()))
                .when(selected, |d| {
                    d.child(ui_style::glyph(Glyph::Check, 13., t.accent))
                });
            list = list.child(
                semantic::element(
                    body,
                    9_414_000 + idx as u64,
                    1,
                    Role::Button,
                    item.label.clone(),
                    Some(semantic::Route::Button {
                        key: "picker-type-option",
                        run,
                    }),
                    None,
                    frame,
                )
                .checked(selected),
            );
        }
        root = root.child(deferred(list).with_priority(130));
    }
    root.into_any_element()
}

fn field(title: &'static str, control: impl IntoElement) -> Div {
    use fm_settings::localization::{Language, current};
    let label_width = match current() {
        Language::Ja => 102.,
        Language::ZhCn | Language::ZhTw | Language::En => 83.,
    };
    div()
        .w_full()
        .min_w_0()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(
            div()
                .w(px(label_width))
                .flex_none()
                .text_size(px(13.5))
                .child(title),
        )
        .child(control)
}

fn action_buttons(
    t: &ThemeSnapshot,
    frame: &semantic::Frame,
    label: String,
    enabled: bool,
    cx: &mut Context<Browser>,
) -> Div {
    let hover = rgb(ui_style::blend(t.accent, t.raised, 0.14));
    let button = || {
        div()
            .flex_none()
            .h(px(36.))
            .min_w(px(105.))
            .px(px(15.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(5.))
            .text_size(px(13.5))
            .font_weight(FontWeight::MEDIUM)
    };
    div()
        .flex_none()
        .flex()
        .gap(px(14.))
        .items_center()
        .child(semantic::element(
            button()
                .id("picker-cancel-btn")
                .cursor_pointer()
                .border_1()
                .border_color(rgb(field_border(t)))
                .bg(rgb(ui_style::blend(t.text, t.raised, 0.055)))
                .text_color(rgb(t.text))
                .hover(move |s| s.bg(hover))
                .on_click(
                    cx.listener(|browser, _, window, cx| browser.picker_cancel(Some(window), cx)),
                )
                .child(tr("取消")),
            9_410_001,
            1,
            Role::Button,
            tr("取消"),
            Some(semantic::Route::PickerCancel),
            None,
            frame,
        ))
        .child(
            semantic::element(
                button()
                    .id("picker-confirm-btn")
                    .text_color(rgb(t.on_accent))
                    .font_weight(FontWeight::SEMIBOLD)
                    .bg(rgb(if enabled {
                        t.accent
                    } else {
                        ui_style::blend(t.accent, t.raised, 0.50)
                    }))
                    .when(enabled, |d| {
                        d.cursor_pointer()
                            .hover(|s| s.opacity(0.91))
                            .on_click(cx.listener(|browser, _, window, cx| {
                                browser.picker_trigger_confirm(window, cx)
                            }))
                    })
                    .child(label.clone()),
                9_410_002,
                1,
                Role::Button,
                label,
                Some(semantic::Route::PickerConfirm),
                None,
                frame,
            )
            .disabled(!enabled),
        )
}

fn destination(path: &Path, save: bool, t: &ThemeSnapshot) -> AnyElement {
    let full = path.display().to_string();
    let name = path
        .file_name()
        .unwrap_or_else(|| path.as_os_str())
        .to_string_lossy()
        .into_owned();
    let theme = t.clone();
    div()
        .id("picker-destination")
        .flex()
        .min_w_0()
        .items_center()
        .gap(px(10.))
        .tooltip(move |_, cx| {
            cx.new(|_| ui_style::Hint {
                text: full.clone(),
                theme: theme.clone(),
            })
            .into()
        })
        .child(ui_style::glyph(Glyph::Folder, 18., t.text))
        .child(div().flex_none().child(tr(if save {
            "picker.save_to"
        } else {
            "picker.location"
        })))
        .child(div().min_w_0().truncate().child(name))
        .into_any_element()
}

fn options_layout(width: f32) -> (bool, f32) {
    let stacked = width < 670.;
    let available = (width - 44.).max(260.);
    (
        stacked,
        if stacked {
            available
        } else {
            (available * 0.43 - 19.).clamp(278., 550.).floor()
        },
    )
}

impl Browser {
    pub(crate) fn render_picker_footer(
        &mut self,
        t: &ThemeSnapshot,
        frame: &semantic::Frame,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(session) = self.picker_session.as_mut() else {
            return div().into_any_element();
        };
        if std::mem::take(&mut session.pending_save_focus) {
            w.focus(&session.save_input.read(cx).focus);
        }
        let save = matches!(session.mode, DialogMode::SaveFile { .. });
        let mut notice = session.notice.clone();
        let scroll = session.tabs_scroll.clone();
        let filter = (!session.filters.is_empty()
            && !matches!(session.mode, DialogMode::PickFolder))
        .then(|| filter_control(session, t, frame, cx));
        let directory = self.picker_current_dir().map(Path::to_owned);
        let path = directory.as_deref().unwrap_or_else(|| Path::new(""));
        let view = self.tabs.get(self.active).and_then(|tab| tab.view.as_ref());
        let revision = view.map_or(0, |v| v.revision);
        let tags = matches!(self.tags.mode, crate::host_tags::Mode::Results(_));
        let count = if tags {
            self.tags.selected_result_count()
        } else {
            view.map_or(0, |v| v.selected)
        };
        let name = view
            .and_then(|v| v.primary.as_ref())
            .map(|(_, entry)| entry.name.clone());
        let mut fields = div()
            .min_w_0()
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(11.));
        let mut has_fields = filter.is_some();
        let session = self.picker_session.as_ref().unwrap();
        let (label, enabled) = match &session.mode {
            DialogMode::SaveFile { .. } => {
                has_fields = true;
                let input = session.save_input.clone();
                let focused = input.read(cx).focus.is_focused(w);
                let clean = save_filename(&input.read(cx).buffer.text);
                let extension = session
                    .filters
                    .get(session.active_filter)
                    .and_then(DialogFileFilter::preferred_extension);
                let target = if !clean.contains('.')
                    && let Some(ext) = extension
                {
                    path.join(format!("{clean}.{ext}"))
                } else {
                    path.join(&clean)
                };
                let moving = win_companion::picker_move_size_active(self.native_handle);
                let exists = !clean.is_empty()
                    && self
                        .picker_session
                        .as_mut()
                        .is_some_and(|s| s.overwrite_exists(target, revision, moving, cx));
                if exists && notice.is_none() {
                    notice = Some(tr("将覆盖同名文件").to_owned());
                }
                fields = fields.child(field(
                    tr("文件名"),
                    div()
                        .flex_1()
                        .min_w_0()
                        .h(px(33.))
                        .pr(px(9.))
                        .rounded(px(5.))
                        .when(focused, |d| d.border_2().border_color(rgb(t.accent)))
                        .when(!focused, |d| {
                            d.border_1().border_color(rgb(field_border(t))).pl(px(1.))
                        })
                        .bg(rgb(ui_style::blend(t.panel, t.raised, 0.20)))
                        .flex()
                        .items_center()
                        .child(input),
                ));
                (
                    tr("保存").to_owned(),
                    directory.is_some() && !clean.is_empty(),
                )
            }
            DialogMode::OpenFiles { multiple, .. } => {
                let open = tr("打开");
                let label = if *multiple && count > 1 {
                    format!("{open} ({count})")
                } else {
                    open.to_owned()
                };
                if !tags && let Some(name) = name {
                    has_fields = true;
                    fields = fields.child(field(
                        tr("文件名"),
                        div().flex_1().min_w_0().truncate().child(name),
                    ));
                }
                (label, count > 0)
            }
            DialogMode::PickFolder => {
                let enabled = match count {
                    0 => directory.is_some() && !self.selection_intent_pending(),
                    1 if tags => true,
                    1 => {
                        view.is_some_and(|v| {
                            v.primary.as_ref().is_none_or(|(_, entry)| entry.is_dir)
                        }) && self.directory_projection_current()
                    }
                    _ => false,
                };
                if count > 1 && notice.is_none() {
                    notice = Some(tr("请选择一个文件夹").to_owned());
                }
                if count == 1
                    && !tags
                    && let Some(name) = name
                {
                    fields = fields.child(
                        div()
                            .w_full()
                            .truncate()
                            .child(localize("已选目录：{name}", &[("name", name)])),
                    );
                    has_fields = true;
                }
                (tr("选择此文件夹").to_owned(), enabled)
            }
        };
        if let Some(ctrl) = filter {
            fields = fields.child(field(tr(if save { "保存类型" } else { "文件筛选" }), ctrl));
        }
        let viewport = w.viewport_size();
        let (stacked, options_width) = options_layout(viewport.width.into());
        let short = viewport.height < px(560.);
        // Keep the destination and both actions outside this scroll region.
        // Tall third-party panels must leave part of the file list reachable.
        let form_limit = (f32::from(viewport.height) - 300.).clamp(88., 328.);
        let options = self.render_app_options(t, frame, options_width, w, cx);
        let buttons = action_buttons(
            t,
            frame,
            label,
            enabled && !self.picker_options_unconfirmed(),
            cx,
        );
        let tabs = open_tab_directories(cx);
        let has_tabs = !tabs.is_empty();
        let strip = self.render_picker_tab_strip(
            t,
            scroll,
            tabs,
            &path.to_string_lossy().to_ascii_lowercase(),
            cx,
        );
        div()
            .id("filesmate-picker-footer")
            .w_full()
            .flex_none()
            .flex()
            .flex_col()
            .text_color(rgb(t.text))
            .text_size(px(13.))
            .bg(rgb(t.raised))
            .border_t_1()
            .border_color(rgb(t.border))
            .when(has_fields || options.is_some(), |d| {
                d.child(
                    div()
                        .id("picker-fields")
                        .w_full()
                        .flex_none()
                        .flex()
                        .px(px(22.))
                        .py(px(if short { 6. } else { 10. }))
                        // Use the whole form as the only scroll surface. Wrapping
                        // normal groups must not clip the first or last control.
                        .max_h(px(form_limit))
                        .overflow_y_scroll()
                        .when(stacked, |d| d.flex_col().gap(px(9.)))
                        .when(!stacked, |d| {
                            d.gap(px(if viewport.width < px(920.) { 13. } else { 25. }))
                        })
                        .when(has_fields, |d| {
                            d.child(
                                fields
                                    .when(stacked, |d| d.w_full().flex_none())
                                    .when(!stacked, |d| d.flex_1()),
                            )
                        })
                        .when_some(options, |d, options| {
                            d.when(has_fields, |d| {
                                d.child(
                                    div()
                                        .flex_none()
                                        .bg(rgb(field_border(t)))
                                        .when(stacked, |d| d.h(px(1.)))
                                        .when(!stacked, |d| d.w(px(1.))),
                                )
                            })
                            .child(options)
                        }),
                )
            })
            .when_some(notice, |d, text| {
                d.child(
                    div()
                        .flex_none()
                        .px(px(22.))
                        .py(px(4.))
                        .text_size(px(12.5))
                        .text_color(rgb(t.danger))
                        .child(text),
                )
            })
            .child(
                div()
                    .w_full()
                    .h(px(if short { 45. } else { 58. }))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .border_t_1()
                    .border_color(rgb(t.border))
                    .gap(px(16.))
                    .px(px(20.))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .items_center()
                            .gap(px(18.))
                            .when(directory.is_some(), |d| {
                                d.child(
                                    div()
                                        .min_w_0()
                                        .when(has_tabs, |d| d.max_w(relative(0.40)))
                                        .child(destination(path, save, t)),
                                )
                            })
                            .when(has_tabs, |d| d.child(strip)),
                    )
                    .child(buttons),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn picker_labels_and_host_feedback_are_available_in_all_languages() {
        use fm_settings::localization::{Language, lookup};
        for language in Language::ALL {
            for key in [
                "picker.save_to",
                "picker.location",
                "picker.system",
                "picker.save_mode",
                "picker.open_mode",
                "picker.more",
                "picker.choose",
                "picker.extra_text",
                "picker.enter_text",
                "picker.text_limit",
                "compat.options",
                "compat.busy",
                "compat.uncertain",
                "compat.more",
            ] {
                let value = lookup(language, key).unwrap_or_default();
                assert!(
                    !value.trim().is_empty() && value != key,
                    "{} {key}",
                    language.tag()
                );
            }
        }
    }
    #[::core::prelude::v1::test]
    fn picker_preserves_a_utf8_extension_and_a_dotfile() {
        for (name, stem) in [
            ("75KW 总装.SLDASM", "75KW 总装"),
            ("résumé.tar.gz", "résumé.tar"),
            (".gitignore", ".gitignore"),
            ("設計図", "設計図"),
            ("a.", "a."),
            ("", ""),
        ] {
            assert_eq!(&name[..selection_end(name)], stem);
        }
    }

    #[::core::prelude::v1::test]
    fn picker_view_uses_large_icons_without_changing_main_preferences() {
        let original = ViewPreferences::default();
        let local = picker_view(original.clone());
        assert_eq!(local.mode, ViewMode::Icons);
        assert_eq!(local.icon_size, IconSize::Huge);
        assert_eq!(original.mode, ViewMode::Details);
        assert_eq!(local.show_hidden, original.show_hidden);
    }
    #[::core::prelude::v1::test]
    fn picker_keeps_custom_palettes() {
        for (custom, explorer) in [(true, false), (false, true), (false, false)] {
            let mut t = ThemeSnapshot::new(Skin::Light, 1);
            t.custom_colors = custom;
            t.explorer = explorer;
            apply_picker_colors(&mut t);
            assert_eq!(
                t.skin,
                if custom || explorer {
                    Skin::Light
                } else {
                    Skin::Dark
                }
            );
        }
    }

    #[::core::prelude::v1::test]
    fn picker_footer_keeps_editable_fields_when_narrow() {
        assert!(!options_layout(738.).0);
        for width in 355..=2400 {
            let (stacked, right) = options_layout(width as f32);
            assert!(right >= 278.);
            if stacked {
                assert_eq!(right, width as f32 - 44.)
            } else {
                let divider = if width < 920 { 27. } else { 51. };
                assert!(width as f32 - 44. - divider - right >= 320.)
            }
        }
    }
}
