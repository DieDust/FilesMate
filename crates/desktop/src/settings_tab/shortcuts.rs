use super::appearance::{SettingsActionState, SettingsUi};
use crate::{
    Browser,
    shortcuts::{self, Bindings, Command, Conflict},
    ui_catalog::Glyph,
    ui_style,
};
use fm_platform_windows::accessibility::Role;
use fm_settings::localization::{format, tr};
use gpui::{prelude::*, *};

pub(super) struct Capture {
    command: Command,
    focus: FocusHandle,
    needs_focus: bool,
    error: Option<String>,
    _keys: Subscription,
}

impl SettingsUi {
    pub(crate) fn dismiss_shortcut_edit(&mut self) {
        self.shortcut_edit = None;
        self.shortcut_feedback = None;
    }
}

fn conflict_text(conflict: Conflict) -> String {
    match conflict {
        Conflict::Reserved => tr("shortcuts.reserved").into(),
        Conflict::Assigned(command) => format(
            "shortcuts.conflict",
            &[("action", tr(command.title()).into())],
        ),
    }
}

fn begin(command: Command, page: &Entity<SettingsUi>, focus: FocusHandle, cx: &mut App) {
    let owner = crate::settings::entity(cx);
    let view = page.downgrade();
    let capture_focus = focus.clone();
    let keys = cx.intercept_keystrokes(move |event, window, cx| {
        if !capture_focus.is_focused(window) {
            return;
        }
        let Some(view) = view.upgrade() else {
            return;
        };
        let stroke = &event.keystroke;
        if !stroke.modifiers.modified() && matches!(stroke.key.as_str(), "escape" | "tab") {
            view.update(cx, |ui, cx| {
                ui.dismiss_shortcut_edit();
                cx.notify();
            });
            if stroke.key == "escape" {
                cx.stop_propagation();
            }
            return;
        }
        cx.stop_propagation();
        if matches!(
            stroke.key.as_str(),
            "control" | "ctrl" | "alt" | "shift" | "win" | "super"
        ) {
            return;
        }

        let mut bindings = Bindings::read(&owner.read(cx).prefs);
        let result = command
            .chord(stroke)
            .ok_or_else(|| tr("shortcuts.invalid").to_string())
            .and_then(|key| bindings.assign(command, Some(key)).map_err(conflict_text));
        view.update(cx, |ui, cx| {
            match result {
                Ok(()) => {
                    owner.update(cx, |state, cx| {
                        state.change(|prefs| bindings.write(prefs), cx)
                    });
                    ui.dismiss_shortcut_edit();
                }
                Err(error) => {
                    if let Some(capture) = &mut ui.shortcut_edit {
                        capture.error = Some(error);
                    }
                }
            }
            cx.notify();
        });
    });
    page.update(cx, |ui, cx| {
        ui.shortcut_feedback = None;
        ui.shortcut_edit = Some(Capture {
            command,
            focus,
            needs_focus: true,
            error: None,
            _keys: keys,
        });
        cx.notify();
    });
}

impl Browser {
    pub(crate) fn render_shortcut_settings(
        &self,
        width: f32,
        page: Entity<SettingsUi>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        page.update(cx, |ui, _| {
            if let Some(edit) = &mut ui.shortcut_edit {
                if std::mem::take(&mut edit.needs_focus) {
                    window.focus(&edit.focus);
                } else if !edit.focus.is_focused(window) {
                    ui.dismiss_shortcut_edit();
                }
            }
        });

        let preferences = self.preferences.read(cx);
        let bindings = Bindings::read(&preferences.prefs);
        let writable = preferences.sidebar_writable();
        let design = self.settings_design(cx);
        let mut body = self
            .settings_sections(cx)
            .child(self.settings_note(tr("shortcuts.help"), cx));
        for (id, title, icon, commands) in [
            (
                "shortcut-navigation",
                "shortcuts.navigation",
                Glyph::Folder,
                Command::NAVIGATION,
            ),
            (
                "shortcut-files",
                "shortcuts.files",
                Glyph::Files,
                Command::FILES,
            ),
            (
                "shortcut-preview",
                "shortcuts.preview",
                Glyph::Preview,
                Command::PREVIEW,
            ),
        ] {
            let mut rows = div().w_full().min_w_0().flex().flex_col();
            for (index, &command) in commands.iter().enumerate() {
                if index > 0 {
                    rows = rows.child(self.settings_divider(cx));
                }
                rows = rows.child(self.shortcut_row(command, &bindings, writable, &page, cx));
            }
            body = body.child(self.settings_card_with_icon(
                id,
                tr(title),
                Some(icon),
                width,
                rows,
                cx,
            ));
        }
        let reset_page = page.clone();
        body.child(
            div()
                .flex()
                .justify_end()
                .pb(px(design.card_gap))
                .child(self.settings_button(
                    86799,
                    tr("shortcuts.reset_all"),
                    writable && bindings.changed(),
                    move |host, cx| {
                        reset_page.update(cx, |ui, cx| {
                            ui.dismiss_shortcut_edit();
                            cx.notify();
                        });
                        host.preferences.update(cx, |state, cx| {
                            state.change(|prefs| Bindings::default().write(prefs), cx)
                        });
                    },
                    cx,
                )),
        )
        .into_any_element()
    }

    fn shortcut_row(
        &self,
        command: Command,
        bindings: &Bindings,
        writable: bool,
        page: &Entity<SettingsUi>,
        cx: &mut Context<Self>,
    ) -> Div {
        let node = 86700 + 4 * command as u64;
        let theme = self.theme.read(cx).clone();
        let design = self.settings_design(cx);
        let title = tr(command.title());
        let page_state = page.read(cx);
        let edit = page_state
            .shortcut_edit
            .as_ref()
            .filter(|edit| edit.command == command);
        let capturing = edit.is_some();
        let feedback = edit.and_then(|edit| edit.error.clone()).or_else(|| {
            page_state
                .shortcut_feedback
                .filter(|(action, _)| *action == command)
                .map(|(_, conflict)| conflict_text(conflict))
        });
        let keys = shortcuts::label(bindings, command)
            .unwrap_or_else(|| tr("shortcuts.unassigned").into());
        let label = if capturing {
            tr("shortcuts.capture").into()
        } else {
            keys
        };
        let action_label = format(
            "shortcuts.edit_action",
            &[("action", title.into()), ("keys", label.clone())],
        );
        let focus = self.semantic_focus(node, cx);
        let edit_page = page.clone();
        let button = self.settings_visual_action(
            node,
            &action_label,
            Role::Button,
            SettingsActionState::Checked(false),
            writable,
            div()
                .min_w(px(design.control_height * 2.2))
                .max_w_full()
                .min_h(px(design.control_height - 2.))
                .px(px(11.))
                .py(px(3.))
                .flex()
                .items_center()
                .justify_center()
                .when(!capturing, |d| d.font_family("Consolas").font_weight(FontWeight::MEDIUM))
                .when(capturing, |d| d.font_weight(FontWeight::SEMIBOLD))
                .text_size(px((design.field - 0.5).max(12.)))
                .rounded(px(ui_style::CornerRadii::new(&theme).control))
                .border_1()
                .border_color(rgb(if capturing {
                    theme.accent
                } else {
                    ui_style::blend(theme.border, theme.panel, 0.72)
                }))
                .bg(ui_style::surface(
                    &theme,
                    if capturing {
                        ui_style::blend(theme.accent, theme.panel, 0.14)
                    } else {
                        theme.raised
                    },
                ))
                .when(writable && !capturing, |d| d.shadow(vec![ui_style::elevation::control(&theme)]))
                .text_color(rgb(if !writable {
                    theme.disabled
                } else if capturing {
                    theme.accent
                } else {
                    theme.text
                }))
                .child(label),
            move |_, cx| begin(command, &edit_page, focus.clone(), cx),
            cx,
        );
        let mut actions = div()
            .min_w_0()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(design.card_gap / 2.))
            .child(button);
        if capturing {
            let clear_page = page.clone();
            actions = actions.child(self.settings_button(
                node + 1,
                tr("shortcuts.clear"),
                writable && bindings.keys(command).next().is_some(),
                move |host, cx| {
                    clear_page.update(cx, |ui, cx| {
                        ui.dismiss_shortcut_edit();
                        cx.notify();
                    });
                    host.preferences.update(cx, |state, cx| {
                        state.change(
                            |prefs| {
                                let mut bindings = Bindings::read(prefs);
                                if bindings.assign(command, None).is_ok() {
                                    bindings.write(prefs);
                                }
                            },
                            cx,
                        )
                    });
                },
                cx,
            ));
            let cancel = page.clone();
            actions = actions.child(self.settings_button(
                node + 2,
                tr("取消"),
                true,
                move |_, cx| {
                    cancel.update(cx, |ui, cx| {
                        ui.dismiss_shortcut_edit();
                        cx.notify();
                    })
                },
                cx,
            ));
        } else if bindings.customized(command) {
            let reset = page.clone();
            actions = actions.child(self.settings_button(
                node + 3,
                tr("shortcuts.reset_one"),
                writable,
                move |host, cx| {
                    let mut bindings = Bindings::read(&host.preferences.read(cx).prefs);
                    let failure = bindings.reset(command).err();
                    if failure.is_none() {
                        host.preferences.update(cx, |state, cx| {
                            state.change(|prefs| bindings.write(prefs), cx)
                        });
                    }
                    reset.update(cx, |ui, cx| {
                        ui.shortcut_feedback = failure.map(|failure| (command, failure));
                        cx.notify();
                    });
                },
                cx,
            ));
        }
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .py(px(design.row_padding))
            .gap(px(4.))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(design.column_gap))
                    .child(self.settings_subtitle(title, cx))
                    .child(actions),
            )
            .when_some(feedback, |row, error| {
                row.child(
                    div()
                        .text_size(px(design.description))
                        .text_color(rgb(theme.danger))
                        .child(error),
                )
            })
    }
}
