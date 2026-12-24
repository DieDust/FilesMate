//! Host-owned titlebar controls and address surface. All routes stay in the current frame.
use crate::ui_catalog::{CommandId, Glyph};
use crate::*;

/// First suffix index that fits together with the root and an overflow control.
pub(crate) fn breadcrumb_suffix(widths: &[f32], gap: f32, overflow: f32, available: f32) -> usize {
    if widths.iter().sum::<f32>() + gap * widths.len().saturating_sub(1) as f32 <= available {
        return 0;
    }
    let mut used = widths.first().copied().unwrap_or(0.) + overflow + gap;
    let mut start = widths.len().saturating_sub(1);
    if let Some(last) = widths.last() { used += last + gap; }
    while start > 1 && used + widths[start - 1] + gap <= available {
        start -= 1;
        used += widths[start] + gap;
    }
    start
}

// Original TabView SizeToContent: measured header, 120..240 DIP, 12/4 padding.
pub(super) fn tab_width(label: &str, theme: &ThemeSnapshot, window: &Window) -> f32 {
    let text: SharedString = label.to_owned().into();
    let run = TextRun {
        len: text.len(), font: ui_style::font(theme), color: rgb(theme.text).into(),
        background_color: None, underline: None, strikethrough: None,
    };
    let width = window.text_system().shape_line(text, px(theme.font_size), &[run], None).width;
    (f32::from(width) + 16. + 18. + 24. + theme.gap * 2.).clamp(120., 240.)
}

impl Browser {
    pub(super) fn window_control(
        &mut self,
        area: WindowControlArea,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match area {
            WindowControlArea::Min => w.minimize_window(),
            WindowControlArea::Max => w.zoom_window(),
            WindowControlArea::Close => {
                if let Some(host)=self.workspace.as_ref().and_then(|b|b.host.clone()) {
                    // Defer so Host can read its Browser after this callback ends.
                    w.defer(cx, move |w,cx| {
                        let close=host.update(cx,|h,cx|h.request_window_close(w,cx)).unwrap_or(false);
                        if close {w.remove_window();}
                    });
                    return;
                }
                if self.request_window_close(w,cx) {
                    w.remove_window();
                }
            }
            WindowControlArea::Drag => w.start_window_move(),
        }
    }
    pub(super) fn render_window_controls(
        &self,
        frame: &semantic::Frame,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let metrics = chrome_ui::metrics(&t);
        div()
            .id("window-controls-hit-area")
            .occlude()
            .flex()
            .flex_shrink_0()
            .h_full()
            .children(
                [
                    (950, WindowControlArea::Min, CommandId::Minimize),
                    (951, WindowControlArea::Max, CommandId::Maximize),
                    (952, WindowControlArea::Close, CommandId::CloseWindow),
                ]
                .into_iter()
                .map(|(node, area, command)| {
                    let focus = self.semantic_focus(node, cx);
                    let label = command.spec().label;
                    semantic::element(
                        div()
                            .id(("window-control", node))
                            .track_focus(&focus)
                            .w(px(36.))
                            .h(px(metrics.title_height))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|d| {
                                d.bg(crate::ui_style::surface(&t, if area == WindowControlArea::Close {
                                    t.danger
                                } else {
                                    t.selected
                                }))
                            })
                            .child(chrome_ui::caption_icon(command.spec().icon.unwrap(), t.text))
                            .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                                if e.is_keyboard() { cx.stop_propagation(); return; }
                                s.window_control(area, w, cx)
                            }))
                            .on_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
                                if focus.is_focused(w)
                                    && matches!(e.keystroke.key.as_str(), "enter" | "space")
                                {
                                    s.window_control(area, w, cx);
                                    cx.stop_propagation();
                                }
                            })),
                        node,
                        1,
                        fm_platform_windows::accessibility::Role::Button,
                        label,
                        Some(semantic::Route::WindowControl(area)),
                        Some(self.semantic_focus(node, cx)),
                        frame,
                    )
                    .into_any_element()
                }),
            )
            .into_any_element()
    }
    pub(super) fn close_named_tab(&mut self, session: u64, cx: &mut Context<Self>) {
        if !self.approved_chrome.batch_closing_tabs { self.request_tab_close(session, cx); }
    }

    fn render_breadcrumb_dropdown(&self, index: usize, path: PathBuf, label: &str, path_metrics: &ui_style::Metrics,
        frame: &semantic::Frame, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let node = 57100 + index as u64;
        let focus = self.semantic_focus(node, cx); let key_focus = focus.clone();
        let run: semantic::Command = std::rc::Rc::new(move |s, cx| s.queue_breadcrumb_children(path.clone(), index, cx));
        let click = run.clone(); let key = run.clone(); let weak = cx.entity().downgrade();
        let measured_popup=self.current_chrome_menu().map(|p|p.entity_id());
        let label = fm_settings::localization::format("navigation.breadcrumb.children", &[("folder", label.to_owned())]);
        let height = ui_style::Metrics::new(&t).input_height - 4.;
        let radius = ui_style::inset_radius(path_metrics.address_radius, ((path_metrics.input_height - height) * 0.5).max(0.)).min(7.);
        let control = div().id(("breadcrumb-children", index)).relative().w(px(14.)).h(px(height))
            .flex_shrink_0().flex().items_center().justify_center().cursor_pointer().rounded(px(radius))
            .hover(|d| d.bg(ui_style::command_hover_surface(&t, false))).track_focus(&focus).tab_stop(true)
            .child(ui_style::glyph(Glyph::ChevronRight, if self.is_primary {chrome_ui::ChromeRoles::CHEVRON} else {12.}, t.muted))
            .child(canvas(move |bounds, _, cx| {
                let weak = weak.clone();
           cx.defer(move |cx| { let _ = weak.update(cx, |s, cx|s.update_breadcrumb_trigger(index,bounds,measured_popup,cx)); });
            }, |_, _, _, _| {}).absolute().size_full())
            .on_click(cx.listener(move |s, e: &ClickEvent, _, cx| {
                if !e.is_keyboard() { click(s, cx); } cx.stop_propagation();
            }))
            .on_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
                if key_focus.is_focused(w) && !e.is_held && matches!(e.keystroke.key.as_str(), "enter"|"space"|"down") {
                    key(s, cx); cx.stop_propagation();
                }
            }));
        semantic::element(control, node, 3, fm_platform_windows::accessibility::Role::Button, label,
            Some(semantic::Route::Button { key: "breadcrumb-children", run }), Some(focus), frame).into_any_element()
    }

    pub(super) fn address_field(
        &self, t: &ThemeSnapshot, metrics: &ui_style::Metrics, _cx: &App,
    ) -> Div {
        let address_fill = ui_style::explorer::field(t);
        div()
                .text_size(px(if self.is_primary {chrome_ui::ChromeRoles::NAVIGATION} else {t.font_size}))
                .w_full()
                .min_w_0()
                .h(px(metrics.input_height))
                .px(px(t.gap))
                .flex()
                .items_center()
                .rounded(px(metrics.address_radius))
                .bg(crate::ui_style::surface(t, address_fill))
                .border_1()
                .border_color(if t.explorer { transparent_black() } else { rgb(t.border).into() })
    }

    pub(super) fn render_path_surface(
        &self,
        frame: &semantic::Frame,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let metrics = if self.is_primary { chrome_ui::metrics(&t) } else { ui_style::Metrics::new(&t) };
        let input = self.path_input.read(cx);
        let focus = input.focus.clone();
        let value = input.buffer.text.clone();
        let editing = focus.is_focused(w);
        let error = input.validation_error.as_ref().filter(|(submitted,_)|editing && submitted==&value)
            .map(|(_,message)| fm_settings::localization::render(message));
        let tab = &self.tabs[self.active];
        let scope = tab.space_page.as_ref().and_then(|p| p.read(cx).directory());
        let path = scope.as_ref().map_or(&tab.session.directory, |dir| &dir.path);
        let font_size = if self.is_primary { chrome_ui::ChromeRoles::NAVIGATION } else { t.font_size };
        let content = if editing {
            self.path_input.clone().into_any_element()
        } else if let Some(page) = crate::typed_navigation::AddressPage::of(tab.kind) {
            div().min_w_0().truncate().child(page.caption()).into_any_element()
        } else {
            let mut current = PathBuf::new();
            let mut crumbs: Vec<(String, PathBuf)> = Vec::new();
            for component in path.components() {
                current.push(component.as_os_str());
                if matches!(component, std::path::Component::RootDir) {
                    if let Some(last) = crumbs.last_mut() {
                        last.1 = current.clone();
                    }
                    continue;
                }
                let label = match component {
                    std::path::Component::Prefix(prefix) => match prefix.kind() {
                        std::path::Prefix::VerbatimDisk(letter) => format!("{}:", char::from(letter)),
                        std::path::Prefix::VerbatimUNC(server, share) => {
                            format!(r"\\{}\{}", server.to_string_lossy(), share.to_string_lossy())
                        }
                        _ => component.as_os_str().to_string_lossy().into_owned(),
                    },
                    _ => crate::known_folder_labels::alias(&current)
                        .map(str::to_owned).unwrap_or_else(|| component.as_os_str().to_string_lossy().into_owned()),
                };
                crumbs.push((label, current.clone()));
            }
            let gap = t.gap * 0.5;
            let overflow = metrics.control_height;
            let available = self.approved_chrome.breadcrumb_width
                .unwrap_or_else(|| workspace_host::pane_chrome_width(self, w) * 0.55);
            let computer = crate::ui_icons::locations::enabled(&t) && available > 260.;
            let available = if computer { available - 18. - gap } else { available };
            let widths: Vec<_> = crumbs.iter().map(|(label, _)| {
                let label: SharedString = label.clone().into();
                let run = TextRun { len: label.len(), font: ui_style::font(&t), color: rgb(t.text).into(),
                    background_color: None, underline: None, strikethrough: None };
                let natural = f32::from(w.text_system().shape_line(label, px(font_size), &[run], None).width);
                (natural.ceil() + t.gap + 2.).min(210.) + 14.
            }).collect();
            let suffix = breadcrumb_suffix(&widths, gap, overflow, available);
            let single = suffix > 0 && widths.first().is_some_and(|root| root + overflow + 2. * gap + 46. > available);
            let total = crumbs.len();
            let open_label = fm_settings::localization::tr("breadcrumb.hidden");
            div()
                .w_full()
                .flex_1()
                .flex()
                .items_center()
                .gap(px(gap))
                .min_w_0()
                .overflow_hidden()
                .when(computer, |row| row.child(crate::ui_icons::locations::icon(
                    crate::ui_icons::locations::ShellLocation::Computer, Glyph::Drive, 18., t.muted)))
                .children(
                    crumbs
                        .into_iter()
                        .enumerate()
                        .filter(|(index, _)| {
                            if single {
                                *index + 1 == total
                            } else {
                                *index == 0 || *index >= suffix
                            }
                        })
                        .map(|(index, (label, target))| {
                            let arrow_slot = 14.;
                            let crumb_width = widths[index] - arrow_slot;
                            let dropdown_parent = if single { target.parent().unwrap_or(&target).to_path_buf() } else { target.clone() };
                            let dropdown_label = if single { crate::known_folder_labels::caption(&dropdown_parent) } else { label.clone() };
                            let dropdown = self.render_breadcrumb_dropdown(index, dropdown_parent, &dropdown_label, &metrics, frame, cx);
                            let run: semantic::Command = std::rc::Rc::new({
                                let target = target.clone();
                                move |s, cx| {
                                    if let Some(page) = s.space_content(cx)
                                        && page.update(cx, |p, cx| p.breadcrumb(&target, cx))
                                    {
                                        return;
                                    }
                                    s.navigate(target.clone(), cx)
                                }
                            });
                            let face = div()
                                    .id(("breadcrumb", index))
                                    .h(px(metrics.input_height - 4.))
                                    .line_height(px(metrics.input_height - 4.))
                                    .flex().items_center()
                                    .min_w_0()
                                    .flex_1()
                                    .max_w(px(crumb_width))
                                    .overflow_hidden()
                                    .px(px(t.gap * 0.5))
                                    .rounded(px(ui_style::inset_radius(metrics.address_radius, 2.)))
                                    .cursor_pointer()
                                    .hover(|d| d.bg(ui_style::command_hover_surface(&t, false)))
                                    .child(div().flex_1().min_w_0().overflow_hidden()
                                        .child(crate::ui_elided_label::label(label.clone(),font_size,crate::ui_elided_label::Elide::Middle)));
                            let face = face.when(tab.kind == TabKind::Directory, |face| {
                                crate::drag_destination::bind_breadcrumb(face, target, &t, cx)
                            });
                            let crumb = semantic::element(
                                crate::navigation::folder_navigation_button(face, run.clone(), None, cx),
                                57000 + index as u64,
                                3,
                                fm_platform_windows::accessibility::Role::Button,
                                label,
                                Some(semantic::Route::Button {
                                    key: "breadcrumb",
                                    run,
                                }),
                                None,
                                frame,
                            )
                            .into_any_element();
                            let crumb = div()
                                .flex()
                                .items_center()
                                .w(px(crumb_width + arrow_slot))
                                .flex_shrink()
                                .min_w(px((crumb_width + arrow_slot).min(46.)))
                                .max_w(px(crumb_width + arrow_slot))
                                .overflow_hidden()
                                .child(crumb)
                                .child(dropdown);
                            div().flex().items_center().min_w_0().flex_shrink()
                                .when(suffix > 1 && !single && index == suffix, |d| {
                                    let hint_theme = t.clone();
                                    d.gap(px(gap)).child(div().id("breadcrumb-overflow")
                                        .w(px(overflow)).h(px(metrics.input_height - 4.)).flex_none()
                                        .flex().items_center().justify_center().cursor_pointer()
                                        .rounded(px(metrics.control_radius))
                                        .hover(|d|d.bg(ui_style::command_hover_surface(&t, false)))
                                        .on_click(cx.listener(|s, _, w, cx| {
                                            s.focus_address(w, cx); cx.stop_propagation();
                                        }))
                                        .tooltip(move |_,cx| cx.new(|_| ui_style::Hint {
                                            text: open_label.to_owned(), theme: hint_theme.clone(),
                                        }).into())
                                        .child("…"))
                                })
                                .child(crumb)
                                .into_any_element()
                        }),
                )
                .into_any_element()
        };
        let weak = cx.weak_entity();
        let measured_width = self.approved_chrome.breadcrumb_width;
        let path = semantic::element(
            self.address_field(&t, &metrics, cx)
                .id("path-surface").relative()
                .when(t.explorer && editing, |field| field.border_color(rgb(t.accent)).bg(ui_style::surface(&t, t.panel)))
                .on_mouse_down(MouseButton::Right,cx.listener(|s,e:&MouseDownEvent,w,cx|{
                    s.address_context(e.position,w,cx);cx.stop_propagation();
                }))
                .cursor_text()
                .on_click(cx.listener(|s, _, w, cx| {
                    if !s.path_input.read(cx).focus.is_focused(w) {
                        s.focus_address(w, cx);
                    }
                }))
                .child(content)
                .child(canvas(move |bounds, _, cx| {
                    let width = (f32::from(bounds.size.width) - 2. * t.gap - 4.).max(0.);
                    if measured_width.is_some_and(|old| (old - width).abs() <= 0.5) { return; }
                    let weak = weak.clone();
                    cx.defer(move |cx| {
                        let _ = weak.update(cx, |s, cx| {
                            if s.approved_chrome.breadcrumb_width.is_none_or(|old| (old - width).abs() > 0.5) {
                                s.approved_chrome.breadcrumb_width = Some(width);
                                cx.notify();
                            }
                        });
                    });
                }, |_, _, _, _| {}).absolute().top(px(0.)).left(px(0.)).size_full())
                .when_some(error, |d,message| d.child(deferred(
                    div().absolute().top(px(metrics.input_height+3.)).left(px(0.)).w_full()
                        .p(px(8.)).rounded(px(metrics.card_radius)).border_1().border_color(rgb(t.accent))
                        .bg(crate::ui_style::surface(&t,t.panel)).text_color(rgb(t.text))
                        .text_size(px(12.)).child(message)
                ).with_priority(120))),
            3,
            1,
            fm_platform_windows::accessibility::Role::TextInput,
            fm_settings::localization::tr("地址栏"),
            Some(semantic::Route::Input(semantic::InputKind::Path)),
            Some(focus),
            frame,
        )
        .value(value)
        .into_any_element();
        self.navigation_with_bookmark_toggle(path, workspace_host::pane_chrome_width(self, w), cx)
    }
}

pub(super) fn preview_command_renderer(
    theme: Entity<ThemeSnapshot>,
) -> preview_window::CommandRenderer {
    std::rc::Rc::new(move |key, fallback, checked, enabled, cx| {
        use ui_catalog::CommandId::*;
        let id = match key {
            "previous-file" => PreviousFile,
            "next-file" => NextFile,
            "close-preview" => ClosePreview,
            "pin-preview" => PinPreview,
            "refresh-preview" => RefreshPreview,
            "preview-content" => PreviewContent,
            "preview-information" => PreviewInformation,
            "document-previous-page" => PreviousPage,
            "document-next-page" => NextPage,
            "media-toggle-play" => {
                if checked {
                    Pause
                } else {
                    Play
                }
            }
            "media-seek-back" => SeekBackward,
            "media-seek-forward" => SeekForward,
            "media-volume-down" => VolumeDown,
            "media-volume-up" => VolumeUp,
            "media-mute" => {
                if checked {
                    Unmute
                } else {
                    Mute
                }
            }
            "media-stop" => Stop,
            _ => {
                return (
                    fallback.to_owned(),
                    div().child(fallback.to_owned()).into_any_element(),
                );
            }
        };
        let t = theme.read(cx).clone();
        let presentation = ui_catalog::resolve(
            id,
            ui_catalog::CommandState::enabled(enabled).checked(checked),
        );
        let body = if matches!(id, PreviousFile | NextFile | ClosePreview) {
            if let Some(icon) = presentation.spec.icon {
                ui_style::glyph(icon, 12., if enabled { t.text } else { t.muted })
                    .into_any_element()
            } else {
                div().child(presentation.spec.label).into_any_element()
            }
        } else {
            ui_style::command_content(&presentation, true, &t).into_any_element()
        };
        (presentation.spec.label.to_owned(), body)
    })
}
impl Browser {
    pub(crate) fn icon_button_with_glyph(
        &self, id: &'static str, label: &str, glyph: ui_catalog::Glyph,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.command_button_layout_with_glyph(id, label, action, false, false, Some(glyph), cx)
    }
    pub(super) fn change_preview_mode(
        &mut self,
        mode: preview_window::PaneMode,
        cx: &mut Context<Self>,
    ) {
        workspace_host::set_inspector_mode(self, mode, cx);
        let tab = &mut self.tabs[self.active];
        if tab.preview_mode == mode {
            return;
        }
        tab.preview_mode = mode;
        if mode == preview_window::PaneMode::Information {
            if let Some(media) = &tab.media {
                media.update(cx, |media, cx| media.pause_for_information(cx));
            }
        }
        self.accessibility_epoch += 1;
        cx.notify();
    }
}
