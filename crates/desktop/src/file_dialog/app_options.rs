//! Application-owned controls remain authoritative. Keep native calls off the
//! GPUI and dialog-watcher threads, including when the owner stops responding.
use super::*;
use win_companion::app_options::{self as native, Choice, Options};

#[derive(Default)]
pub(super) struct Panel {
    data: Options,
    _scan: Option<Task<()>>,
    pending: Option<Task<()>>,
    revision: u64,
    uncertain: bool,
}

impl Panel {
    pub(super) fn start(target: Option<ExternalHandoff>, cx: &mut Context<Browser>) -> Self {
        let Some(target) = target else {
            return Self::default();
        };
        let bg = cx.background_executor().clone();
        let scan = cx.spawn(async move |host, cx| {
            let mut pass = 0;
            loop {
                // The shell can publish the filename before the customization
                // tree. Normal dialogs stop probing after the last short retry.
                let delay = match pass {
                    0 => 0,
                    1 => 160,
                    2 => 450,
                    3 => 1000,
                    _ => 1200,
                };
                if delay > 0 {
                    bg.timer(Duration::from_millis(delay)).await;
                }
                let Ok(Some(revision)) = host.update(cx, |host, _| {
                    let p = &host.picker_session.as_ref()?.options;
                    if p.uncertain {
                        return None;
                    }
                    Some(p.revision)
                }) else {
                    break;
                };
                let Some(data) = bg
                    .spawn(async move { native::read(target.target_hwnd, target.target_pid) })
                    .await
                else {
                    break;
                };
                pass += 1;
                let keep = host
                    .update(cx, |host, cx| {
                        let Some(session) = host.picker_session.as_mut() else {
                            return false;
                        };
                        let panel = &mut session.options;
                        if panel.pending.is_some() || panel.revision != revision {
                            return true;
                        }
                        if panel.data != data {
                            panel.data = data;
                            cx.notify();
                        }
                        pass < 4 || !panel.data.choices.is_empty()
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        });
        Self {
            _scan: Some(scan),
            ..Self::default()
        }
    }
}

impl Browser {
    pub(super) fn picker_options_unconfirmed(&self) -> bool {
        self.picker_session
            .as_ref()
            .is_some_and(|s| s.options.pending.is_some() || s.options.uncertain)
    }

    fn change_app_option(&mut self, choice: Choice, cx: &mut Context<Self>) {
        if let Some(session) = self.picker_session.as_mut() {
            session.radio_menu_open = false;
            cx.notify();
        }
        if self.picker_options_unconfirmed() || !choice.enabled || (choice.radio && choice.checked)
        {
            return;
        }
        let Some(session) = self.picker_session.as_mut() else {
            return;
        };
        let Some(hand) = session.handoff else { return };
        if !session.options.data.choices.contains(&choice) {
            return;
        }
        session.options.revision = session.options.revision.wrapping_add(1);
        let revision = session.options.revision;
        let bg = cx.background_executor().clone();
        session.options.pending = Some(cx.spawn(async move |host, cx| {
            let observed = bg
                .spawn(async move { native::activate(hand.target_hwnd, hand.target_pid, &choice) })
                .await;
            let _ = host.update(cx, |host, cx| {
                let Some(session) = host.picker_session.as_mut() else {
                    return;
                };
                let panel = &mut session.options;
                if panel.revision != revision {
                    return;
                }
                panel.revision = panel.revision.wrapping_add(1);
                panel.pending = None;
                if let Some(next) = observed {
                    panel.data = next;
                } else {
                    panel.uncertain = true;
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn render_app_options(
        &self,
        t: &ThemeSnapshot,
        frame: &semantic::Frame,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let session = self.picker_session.as_ref()?;
        let panel = &session.options;
        let choices = &panel.data.choices;
        if choices.is_empty() && !panel.data.more && !panel.uncertain {
            return None;
        }
        let busy = panel.pending.is_some();
        let waiting = busy || panel.uncertain;
        let grouped = panel.data.single_radio_list();
        let label_width = 94.;
        let control_width = width - label_width;
        let heading = div()
            .w_full()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .gap(px(9.))
                    .items_center()
                    .child(ui_style::glyph(Glyph::Adjust, 17., t.text))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(14.))
                            .child(tr("compat.options")),
                    ),
            )
            .when(panel.data.more || panel.uncertain, |d| {
                let hint = t.clone();
                d.child(semantic::element(
                    div()
                        .id("picker-more-host-options")
                        .flex()
                        .gap(px(4.))
                        .items_center()
                        .text_size(px(12.5))
                        .text_color(rgb(t.accent))
                        .cursor_pointer()
                        .hover(|s| s.underline())
                        .tooltip(move |_, cx| {
                            cx.new(|_| ui_style::Hint {
                                text: tr("compat.more").into(),
                                theme: hint.clone(),
                            })
                            .into()
                        })
                        .on_click(cx.listener(|host, _, window, cx| {
                            host.picker_switch_to_system(window, cx)
                        }))
                        .child(tr("picker.more"))
                        .child(ui_style::glyph(Glyph::Open, 13., t.accent)),
                    9_413_000,
                    1,
                    Role::Button,
                    tr("compat.more"),
                    Some(semantic::Route::PickerUseWindows),
                    None,
                    frame,
                ))
            });
        let mut body = div()
            .w(px(width))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(5.))
            .child(heading);
        if grouped {
            let title = tr(if matches!(session.mode, DialogMode::SaveFile { .. }) {
                "picker.save_mode"
            } else {
                "picker.open_mode"
            });
            let current = choices
                .iter()
                .find(|choice| choice.radio && choice.checked)
                .map(|choice| choice.label.clone())
                .unwrap_or_else(|| tr("picker.choose").to_owned());
            let enabled = !waiting && choices.iter().any(|c| c.radio && c.enabled);
            let open = session.radio_menu_open && enabled;
            let toggle: semantic::Command = std::rc::Rc::new(|host, cx| {
                if host.picker_options_unconfirmed() {
                    return;
                }
                if let Some(session) = host.picker_session.as_mut() {
                    session.filter_menu_open = false;
                    session.radio_menu_open = !session.radio_menu_open;
                    cx.notify();
                }
            });
            let click = toggle.clone();
            let label = format!("{title} · {current}");
            let trigger = semantic::element(
                footer::select_field("picker-radio-trigger", current, open, t)
                    .when(!enabled, |d| d.opacity(0.55).cursor_default())
                    .when(enabled, |d| {
                        d.on_click(cx.listener(move |host, _, _, cx| {
                            click(host, cx);
                            cx.stop_propagation();
                        }))
                    }),
                9_413_001,
                1,
                Role::Button,
                label,
                Some(semantic::Route::Button {
                    key: "picker-radio-toggle",
                    run: toggle,
                }),
                None,
                frame,
            )
            .disabled(!enabled);
            let mut field = div().relative().w(px(control_width)).child(trigger);
            if open {
                let mut list = footer::menu("picker-radio-list", t, cx);
                for (i, choice) in choices
                    .iter()
                    .enumerate()
                    .filter(|(_, choice)| choice.radio)
                {
                    list = list.child(option_row(i, choice, t, false, true, frame, cx));
                }
                field = field.child(deferred(list).with_priority(132));
            }
            body = body.child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .child(div().w(px(label_width)).text_size(px(13.)).child(title))
                    .child(field),
            );
        }
        if choices.iter().any(|choice| !grouped || !choice.radio) {
            let mut rows = div()
                .id("picker-host-choices")
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(2.))
                .max_h(px(if grouped { 55. } else { 90. }))
                .overflow_y_scroll()
                .when(grouped, |d| d.ml(px(label_width)).w(px(control_width)))
                .when(!grouped, |d| d.w_full());
            let mut offset = 0;
            for group in choices.chunk_by(Choice::shares_row_with) {
                if !grouped || !group[0].radio {
                    let mut row = div()
                        .w_full()
                        .flex_none()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_x(px(14.))
                        .gap_y(px(1.));
                    for (i, choice) in group.iter().enumerate() {
                        row =
                            row.child(option_row(offset + i, choice, t, waiting, false, frame, cx));
                    }
                    rows = rows.child(row);
                }
                // Routes and accessibility IDs use the native choice order,
                // including any entries that moved into the drop-down.
                offset += group.len();
            }
            body = body.child(rows);
        }
        if waiting {
            body = body.child(
                div()
                    .text_size(px(12.5))
                    .text_color(rgb(if busy { t.muted } else { t.danger }))
                    .child(tr(if busy {
                        "compat.busy"
                    } else {
                        "compat.uncertain"
                    })),
            );
        }
        Some(body.into_any_element())
    }
}

fn option_row(
    index: usize,
    choice: &Choice,
    t: &ThemeSnapshot,
    waiting: bool,
    menu: bool,
    frame: &semantic::Frame,
    cx: &mut Context<Browser>,
) -> AnyElement {
    let id = 9_413_010 + index as u64;
    let enabled = choice.enabled && !waiting;
    let selected = choice.checked || choice.mixed;
    let color = if enabled { t.accent } else { t.disabled };
    let hover = rgb(ui_style::blend(t.accent, t.raised, 0.15));
    let icon = div()
        .flex_none()
        .size(px(16.))
        .border_1()
        .border_color(rgb(if selected { color } else { t.muted }))
        .rounded(px(if choice.radio { 8. } else { 3. }))
        .flex()
        .items_center()
        .justify_center()
        .when(selected, |d| d.bg(rgb(color)))
        .when(choice.radio && selected, |d| {
            d.child(div().size(px(7.)).rounded(px(4.)).bg(rgb(t.on_accent)))
        })
        .when(!choice.radio && selected && !choice.mixed, |d| {
            d.child(ui_style::glyph(Glyph::Check, 12., t.on_accent))
        })
        .when(choice.mixed, |d| {
            d.child(div().w(px(9.)).h(px(2.)).bg(rgb(t.on_accent)))
        });
    let data = choice.clone();
    let command: semantic::Command =
        std::rc::Rc::new(move |host, cx| host.change_app_option(data.clone(), cx));
    let click = command.clone();
    let body = div()
        .id(("picker-app-choice", id))
        .max_w_full()
        .min_w_0()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(9.))
        .rounded(px(5.))
        .py(px(if menu { 4. } else { 2. }))
        .when(menu, |d| {
            d.w_full()
                .px(px(8.))
                .min_h(px(31.))
                .when(selected, |d| d.bg(rgb(t.selected)))
        })
        .text_color(rgb(if enabled { t.text } else { t.disabled }))
        .text_size(px(13.))
        .child(icon)
        .child(
            div()
                .min_w_0()
                .when(menu, |d| d.flex_1())
                .child(choice.label.clone()),
        )
        .when(enabled, |d| {
            d.cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(cx.listener(move |host, _, _, cx| click(host, cx)))
        });
    semantic::element(
        body,
        id,
        1,
        if choice.radio {
            Role::RadioButton
        } else {
            Role::CheckBox
        },
        choice.label.clone(),
        Some(semantic::Route::Button {
            key: "picker-app-option",
            run: command,
        }),
        None,
        frame,
    )
    .disabled(!enabled)
    .checked(choice.checked)
    .into_any_element()
}
