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
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let panel = &self.picker_session.as_ref()?.options;
        if panel.data.choices.is_empty() && !panel.data.more && !panel.uncertain {
            return None;
        }
        let busy = panel.pending.is_some();
        let waiting = busy || panel.uncertain;
        let mut heading = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap(px(10.))
            .text_size(px(12.))
            .text_color(rgb(t.muted))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("compat.options")),
            );
        if waiting {
            heading = heading.child(div().text_color(rgb(t.text)).child(tr(if busy {
                "compat.busy"
            } else {
                "compat.uncertain"
            })));
        }
        if panel.data.more || panel.uncertain {
            let label = tr("compat.more");
            heading = heading.child(semantic::element(
                div()
                    .id("picker-more-host-options")
                    .cursor_pointer()
                    .text_color(rgb(t.accent))
                    .hover(|s| s.underline())
                    .on_click(
                        cx.listener(|host, _, window, cx| host.picker_switch_to_system(window, cx)),
                    )
                    .child(label),
                9_413_000,
                1,
                Role::Button,
                label,
                Some(semantic::Route::PickerUseWindows),
                None,
                frame,
            ));
        }
        let mut controls = div()
            .id("picker-host-choices")
            .w_full()
            .min_w_0()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .max_h(px(112.))
            .overflow_y_scroll();
        for (index, choice) in panel.data.choices.iter().enumerate() {
            let id = 9_413_010 + index as u64;
            let enabled = choice.enabled && !waiting;
            let selected = choice.checked || choice.mixed;
            let color = if !enabled {
                t.disabled
            } else if selected {
                t.accent
            } else {
                t.text
            };
            let fill = if selected {
                ui_style::blend(t.accent, t.raised, 0.11)
            } else {
                t.raised
            };
            let hover = rgb(ui_style::blend(t.accent, t.raised, 0.15));
            let icon = div()
                .flex_none()
                .size(px(14.))
                .border_1()
                .border_color(rgb(if selected { color } else { t.muted }))
                .rounded(px(if choice.radio { 7. } else { 3. }))
                .flex()
                .items_center()
                .justify_center()
                .when(selected && !choice.radio, |d| {
                    d.bg(rgb(color)).child(
                        div()
                            .text_size(px(11.))
                            .line_height(px(12.))
                            .text_color(rgb(t.on_accent))
                            .child(if choice.mixed { "−" } else { "✓" }),
                    )
                })
                .when(choice.radio && selected, |d| {
                    d.child(div().size(px(8.)).rounded(px(4.)).bg(rgb(color)))
                });
            let data = choice.clone();
            let command: semantic::Command =
                std::rc::Rc::new(move |host, cx| host.change_app_option(data.clone(), cx));
            let click = command.clone();
            let body = div()
                .id(("picker-app-choice", id))
                .min_w_0()
                .max_w_full()
                .flex_none()
                .flex()
                .gap(px(6.))
                .items_center()
                .rounded(px(6.))
                .px(px(8.))
                .py(px(5.))
                .border_1()
                .border_color(rgb(if selected {
                    ui_style::blend(color, t.raised, 0.5)
                } else {
                    t.border
                }))
                .bg(rgb(fill))
                .text_color(rgb(color))
                .text_size(px(12.5))
                .child(icon)
                .child(div().min_w_0().child(choice.label.clone()))
                .when(enabled, |d| {
                    d.cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .on_click(cx.listener(move |host, _, _, cx| click(host, cx)))
                });
            let role = if choice.radio {
                Role::RadioButton
            } else {
                Role::CheckBox
            };
            let node = semantic::element(
                body,
                id,
                1,
                role,
                choice.label.clone(),
                Some(semantic::Route::Button {
                    key: "picker-app-option",
                    run: command,
                }),
                None,
                frame,
            )
            .disabled(!enabled)
            .checked(choice.checked);
            controls = controls.child(node);
        }
        Some(
            div()
                .w_full()
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(5.))
                .bg(ui_style::surface(t, t.raised))
                .border_t_1()
                .border_color(rgb(t.border))
                .px(px(14.))
                .py(px(7.))
                .child(heading)
                .when(!panel.data.choices.is_empty(), |d| d.child(controls))
                .into_any_element(),
        )
    }
}
