use super::*;
use crate::ui_catalog::Glyph;
use crate::ui_style::Typography as T;
use crate::settings_tab::appearance::SettingsInput;

/// Editor-owned, transient input modality. Weak owners keep closed editors from
/// retaining state; no application-wide focus or preference policy is changed.
#[derive(Default)]
struct EditorFocus {
    owners: BTreeMap<u64, (WeakEntity<SkinEditor>, SettingsInput)>,
}
impl Global for EditorFocus {}

impl SkinEditor {
    fn input_mode(cx: &Context<Self>) -> SettingsInput {
        cx.try_global::<EditorFocus>().and_then(|registry| registry.owners.get(&cx.entity_id().as_u64()))
            .map_or(SettingsInput::Keyboard, |(_, input)| *input)
    }
    fn set_input_mode(input: SettingsInput, cx: &mut Context<Self>) {
        let owner = cx.entity_id().as_u64();
        let registry = cx.global_mut::<EditorFocus>();
        if let Some((_, previous)) = registry.owners.get_mut(&owner) {
            if *previous != input { *previous = input; cx.notify(); }
        }
    }
    /// Preview elements use this unpublished frame, never the real operation routes.
    pub fn preview_frame(&self, cx: &App) -> semantic::Frame {
        semantic::frame(self.session.unwrap_or(0), self.theme.read(cx).clone())
    }
    fn control(
        &mut self,
        id: u64,
        label: String,
        action: Action,
        body: Div,
        frame: &semantic::Frame,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let focus = self
            .focus
            .entry(id)
            .or_insert_with(|| cx.focus_handle())
            .clone();
        let click_focus = focus.clone();
        let weak = cx.entity().downgrade();
        let run: semantic::Command = Rc::new(move |_, cx| {
            let _ = weak.update(cx, |s, cx| { Self::set_input_mode(SettingsInput::Keyboard, cx); s.action(action, cx); });
        });
        let enabled = self.session.is_some() && (!self.io_busy || matches!(action, Action::Close));
        let body = body
            .id(("skin-control", id))
            .track_focus(&focus)
            .tab_stop(enabled)
            .when(enabled, |d| {
                d.cursor_pointer()
                    .on_click(cx.listener(move |s, event: &ClickEvent, w, cx| {
                        if event.is_keyboard() {
                            return;
                        }
                        click_focus.focus(w);
                        s.action(action, cx);
                        cx.stop_propagation();
                    }))
                    .on_key_down(cx.listener(move |s, event: &KeyDownEvent, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            s.action(action, cx);
                            cx.stop_propagation();
                        }
                    }))
            });
        let role = if matches!(action, Action::Mode(_)) {
            Role::RadioButton
        } else {
            Role::Button
        };
        let key = if matches!(action, Action::Toggle(_)) {
            "settings-disclosure"
        } else {
            "skin-editor"
        };
        let mut element = semantic::element(
            body,
            id,
            1,
            role,
            label,
            enabled.then(|| semantic::Route::Button { key, run }),
            Some(focus),
            frame,
        )
        .disabled(!enabled).focus_outline(Self::input_mode(cx).focus_visible());
        if let Action::Mode(mode) = action {
            element = element.checked(self.mode == mode);
        }
        if let Action::Toggle(group) = action {
            element = element.expanded(self.expanded[group]);
        }
        element.into_any_element()
    }
    fn header_button(
        &mut self,
        id: u64,
        label: &str,
        action: Action,
        width: f32,
        s: f32,
        t: &ThemeSnapshot,
        frame: &semantic::Frame,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let save = matches!(action, Action::Save);
        let face = ui_style::button::Face::new(
            t,
            if save { ui_style::button::Tone::Primary } else { ui_style::button::Tone::Neutral },
            true,
        );
        let ink = face.ink;
        let icon = match action {
            Action::Reset => Some(EditorIcon::Reset),
            Action::Import => Some(EditorIcon::Import),
            Action::Export => Some(EditorIcon::Export),
            _ => None,
        };
        let body = div()
            .w(px(width * s))
            .h(px(T::CONTROL_HEIGHT))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .text_size(px(T::BODY))
            .font_weight(FontWeight(600.))
            .rounded(px(8. * s))
            .border_1()
            .border_color(rgb(if save { face.border } else { ui_style::blend(face.border, t.panel, 0.75) }))
            .bg(ui_style::surface(t, if save { face.fill } else { t.raised }))
            .when(save, |d| d.shadow(vec![ui_style::elevation::control(t)]))
            .text_color(rgb(ink))
            .when(!save, |d| d.hover(|d| d.bg(ui_style::surface(t, t.hover))))
            .children(icon.map(|icon| (self.adapters.icon)(icon, T::ICON, ink)))
            .child(label.to_owned());
        self.control(id, label.into(), action, body, frame, cx)
    }
    fn color_field(
        &mut self,
        index: usize,
        width: f32,
        s: f32,
        t: &ThemeSnapshot,
        frame: &semantic::Frame,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let input = self.colors[index].clone();
        input.update(cx, |input, _| {
            input.role = input::InputRole::SettingsOverviewControl;
            input.settings_overview_metrics = Some((T::BODY, T::CONTROL_HEIGHT));
        });
        let focus = input.read(cx).focus.clone();
        let click_focus = focus.clone();
        let color = self.document.palette(self.mode).color(VISIBLE_ROLES[index]);
        let swatch = div()
            .w(px(24.))
            .h(px(24.))
            .flex_shrink_0()
            .rounded(px(4. * s))
            .border_1()
            .border_color(rgb(t.border))
            .bg(rgb(color.rgb()));
        let swatch = self.control(
            58300 + index as u64,
            fm_settings::localization::format("选择{}颜色", &[("0", format!("{}", fm_settings::localization::tr(LABELS[index])))]),
            Action::Pick(index),
            swatch,
            frame,
            cx,
        );
        let compound = div()
            .w(px(125. * s))
            .h(px(T::CONTROL_HEIGHT))
            .flex_shrink_0()
            .flex()
            .items_center()
            .pl(px(7. * s))
            .border_1()
            .border_color(rgb(t.border))
            .rounded(px(7. * s))
            .bg(ui_style::surface(t, t.panel))
            .on_mouse_down(MouseButton::Left, move |_, window, _| {
                click_focus.focus(window)
            })
            .child(swatch)
            .child(div().flex_1().min_w_0().child(input.clone()));
        let input_element = semantic::element(
            compound,
            58200 + index as u64,
            1,
            Role::TextInput,
            fm_settings::localization::tr(LABELS[index]),
            Some(semantic::Route::InputEntity(input.clone())),
            Some(focus),
            frame,
        )
        .value(input.read(cx).buffer.text.clone()).focus_outline(Self::input_mode(cx).focus_visible());
        let stack = width < 190. * s;
        div()
            .w(px(width))
            .min_h(px(T::CONTROL_HEIGHT))
            .flex()
            .when(stack, |d| d.flex_col())
            .when(!stack, |d| d.items_center())
            .gap(px(6. * s))
            .child(
                div()
                    .when(!stack, |d| {
                        d.w(px((width - 131. * s).max(0.))).flex_shrink_0()
                    })
                    .text_size(px(T::BODY))
                    .font_weight(FontWeight(500.))
                    .line_height(relative(1.35))
                    .child(fm_settings::localization::tr(LABELS[index])),
            )
            .child(input_element)
            .into_any_element()
    }
    /// Widths are in DIPs. The host owns page scrolling and supplies real inert preview elements.
    pub fn render_in(
        &mut self,
        viewport_width: f32,
        content_width: f32,
        frame: &semantic::Frame,
        previews: PreviewSlots,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let owner = cx.entity_id().as_u64();
        let weak = cx.entity().downgrade();
        let registry = cx.default_global::<EditorFocus>();
        registry.owners.retain(|_, (owner, _)| owner.upgrade().is_some());
        registry.owners.entry(owner).or_insert((weak, SettingsInput::Keyboard));
        let t = self.preferences.read(cx).skin_theme().read(cx).clone();
        let layout = layout::Layout::new(viewport_width, content_width, t.font_size);
        let s = layout.scale;
        let hs = layout.header_scale;
        let back = div()
            .text_size(px(T::PAGE))
            .font_weight(FontWeight(700.))
            .child(fm_settings::localization::tr("外观"));
        let back = self.control(58005, fm_settings::localization::tr("返回外观").into(), Action::Close, back, frame, cx);
        let title = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(12.))
            .h(px(T::PAGE * 1.35))
            .child(back)
            .child(ui_style::glyph(Glyph::ChevronRight, T::SECTION, t.muted))
            .child(
                div()
                    .text_size(px(T::PAGE))
                    .font_weight(FontWeight(700.))
                    .child(fm_settings::localization::tr("自定义皮肤")),
            );
        self.name.update(cx, |input, _| {
            input.role = input::InputRole::SettingsOverviewControl;
            input.settings_overview_metrics = Some((T::BODY, T::CONTROL_HEIGHT));
        });
        let name = semantic::element(
            self.name.clone(),
            58100,
            1,
            Role::TextInput,
            fm_settings::localization::tr("皮肤名称"),
            Some(semantic::Route::InputEntity(self.name.clone())),
            Some(self.name.read(cx).focus.clone()),
            frame,
        )
        .value(self.name.read(cx).buffer.text.clone()).focus_outline(Self::input_mode(cx).focus_visible());
        let names = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(14. * hs))
            .child(div().text_size(px(T::BODY)).child(fm_settings::localization::tr("我的皮肤")))
            .child(
                div()
                    .w(px(146. * hs))
                    .h(px(T::CONTROL_HEIGHT))
                    .flex()
                    .items_center()
                    .child(name),
            );
        let actions = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(10.))
            .child(names)
            .child(self.header_button(58001, fm_settings::localization::tr("重置"), Action::Reset, 80., hs, &t, frame, cx))
            .child(self.header_button(58002, fm_settings::localization::tr("导入 JSON"), Action::Import, 112., hs, &t, frame, cx))
            .child(self.header_button(58003, fm_settings::localization::tr("导出 JSON"), Action::Export, 112., hs, &t, frame, cx))
            .child(self.header_button(58004, fm_settings::localization::tr("保存为新皮肤"), Action::Save, 128., hs, &t, frame, cx));
        let prefs = self.preferences.read(cx);
        let (status, failed) = match self.submitted_revision {
            Some(revision) if prefs.saved >= revision => (fm_settings::localization::tr("皮肤已保存").into(), false),
            Some(revision) if prefs.last_save_failure.as_ref().is_some_and(|(failed, _)| *failed >= revision) =>
                (fm_settings::localization::tr("皮肤保存失败，请重试").into(), true),
            Some(_) => (fm_settings::localization::tr("正在保存…").into(), false),
            None => (self.notice.clone(), self.failed),
        };
        let header = div()
            .flex()
            .gap(px(12.))
            .when(layout.inline_header, |d| d.items_center().justify_between())
            .when(!layout.inline_header, |d| d.flex_col())
            .child(title)
            .child(actions);
        let track_width = (layout.left - 26.).max(0.);
        let mut track = div()
            .w_full()
            .h(px(T::CONTROL_HEIGHT + 8.))
            .p(px(4. * s))
            .flex()
            .gap(px(4. * s))
            .rounded(px(10. * s))
            .bg(ui_style::surface(&t, t.sidebar));
        for (i, (mode, label)) in [(Skin::Light, fm_settings::localization::tr("浅色方案")), (Skin::Dark, fm_settings::localization::tr("深色方案"))]
            .into_iter()
            .enumerate()
        {
            let selected = self.mode == mode;
            let body = div()
                .w(px(((track_width - 12. * s) / 2.).max(0.)))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(T::SECTION))
                .font_weight(FontWeight(600.))
                .rounded(px(8. * s))
                .border_1()
                .border_color(if selected {
                    rgb(t.accent).into()
                } else {
                    transparent_black()
                })
                .bg(if selected {
                    ui_style::surface(&t, t.selected)
                } else {
                    transparent_black()
                })
                .child(label);
            track = track.child(self.control(
                58010 + i as u64,
                label.into(),
                Action::Mode(mode),
                body,
                frame,
                cx,
            ));
        }
        let mut fields = div()
            .w(px(layout.left))
            .min_w_0()
            .flex_shrink_0()
            .p(px(12.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .border_1()
            .border_color(rgb(t.border))
            .rounded(px(12. * s))
            .bg(ui_style::surface(&t, t.panel))
            .child(track);
        for (group, (title, range)) in [
            (fm_settings::localization::tr("背景与表面"), 0..4),
            (fm_settings::localization::tr("文字与边框"), 4..8),
            (fm_settings::localization::tr("交互状态"), 8..13),
        ]
        .into_iter()
        .enumerate()
        {
            let heading = div()
                .flex_1()
                .min_w_0()
                .h(px(32. * s))
                .flex()
                .items_center()
                .justify_between()
                .text_size(px(T::SECTION))
                .font_weight(FontWeight(600.))
                .child(title)
                .child(ui_style::glyph(
                    if self.expanded[group] {
                        Glyph::ChevronDown
                    } else {
                        Glyph::ChevronRight
                    },
                    20. * s,
                    t.text,
                ));
            let heading = self.control(
                58020 + group as u64,
                title.into(),
                Action::Toggle(group),
                heading,
                frame,
                cx,
            );
            let mut heading_row = div().flex().items_center().gap(px(8. * s)).child(heading);
            if group == 2 {
                let auto = div()
                    .text_size(px(13. * s))
                    .text_color(rgb(t.accent))
                    .child(fm_settings::localization::tr("恢复自动"));
                heading_row = heading_row.child(self.control(
                    58006,
                    fm_settings::localization::tr("恢复自动联动").into(),
                    Action::AutoStates,
                    auto,
                    frame,
                    cx,
                ));
            }
            let mut card = div()
                .w_full()
                .min_w_0()
                .p(px(12.))
                .flex()
                .flex_col()
                .gap(px(10.))
                .border_1()
                .border_color(rgb(t.border))
                .rounded(px(12. * s))
                .child(heading_row);
            if self.expanded[group] {
                let mut rows = div()
                    .flex()
                    .flex_wrap()
                    .gap_x(px(16.))
                    .gap_y(px(10.));
                for index in range {
                    rows =
                        rows.child(self.color_field(index, layout.field_width, s, &t, frame, cx));
                }
                card = card.child(rows);
            }
            fields = fields.child(card);
        }
        // Capture input before real preview descendants; the separate unpublished frame also
        // prevents preview UIA routes from entering the host's operation dispatch table.
        let inert = |body: AnyElement| {
            div()
                .w_full()
                .min_w_0()
                .capture_any_mouse_down(|_, _, cx| cx.stop_propagation())
                .capture_any_mouse_up(|_, _, cx| cx.stop_propagation())
                .capture_key_down(|_, _, cx| cx.stop_propagation())
                .child(body)
        };
        let preview = div()
            .w(px(layout.right))
            .min_w_0()
            .p(px(12.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .border_1()
            .border_color(rgb(t.border))
            .rounded(px(12. * s))
            .bg(ui_style::surface(&t, t.panel))
            .child(
                div()
                    .text_size(px(T::SECTION))
                    .font_weight(FontWeight(600.))
                    .child(fm_settings::localization::tr("实时预览")),
            )
            .child(inert(previews.browser))
            .child(inert(previews.selection))
            .child(
                div()
                    .min_h(px(40.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(ui_style::glyph(Glyph::Check, T::ICON, t.accent))
                    .child(
                        div()
                            .text_size(px(T::BODY))
                            .text_color(rgb(t.muted))
                            .child(fm_settings::localization::tr("修改即时预览，导出包含浅色与深色方案")),
                    ),
            );
        div()
            .id("skin-editor")
            .capture_any_mouse_down(cx.listener(|_, _, _, cx| Self::set_input_mode(SettingsInput::Pointer, cx)))
            .capture_key_down(cx.listener(|_, _, _, cx| Self::set_input_mode(SettingsInput::Keyboard, cx)))
            .w_full()
            .min_w_0()
            .bg(ui_style::surface(&t, t.canvas))
            .font(ui_style::font(&t))
            .text_color(rgb(t.text))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(header)
            .when(!status.is_empty(), |body| body.child(
                div().id("skin-save-status").text_size(px(T::BODY))
                    .text_color(rgb(if failed { t.danger } else { t.muted }))
                    .child(status),
            ))
            .child(
                div()
                    .flex()
                    .when(!layout.columns, |d| d.flex_col())
                    .items_start()
                    .gap(px(layout.gap))
                    .child(fields)
                    .child(preview),
            )
            .into_any_element()
    }
}
