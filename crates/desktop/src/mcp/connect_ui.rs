//! Connection state is local to an open Settings tab. No startup scan or background polling.
use super::clients::{self, Action, Status};
use crate::{
    Browser,
    settings_tab::appearance::{SettingsActionState, SettingsUi},
    ui_catalog::Glyph,
    ui_style,
};
use fm_platform_windows::accessibility::Role;
use fm_settings::localization::{self, tr};
use gpui::{prelude::*, *};

fn start(page: &Entity<SettingsUi>, action: Action, cx: &mut Context<Browser>) {
    let state = &page.read(cx).mcp_setup;
    if state.busy {
        return;
    }
    let chosen: Vec<_> = state
        .rows
        .iter()
        .filter(|row| match action {
            Action::Scan => false,
            Action::Connect => row.selected && row.status.selectable(),
            Action::Disconnect(c) => {
                state.confirm == Some(c) && row.target.client == c && row.status.removable()
            }
        })
        .cloned()
        .collect();
    if action != Action::Scan && chosen.is_empty() {
        return;
    }
    page.update(cx, |ui, _| {
        let s = &mut ui.mcp_setup;
        s.busy = true;
        s.initialized = true;
        s.confirm = None;
        s.message = Some(if action == Action::Scan {
            "mcp.client.scanning"
        } else {
            "mcp.client.saving"
        });
    });
    let lang = localization::current();
    let task = cx
        .background_executor()
        .spawn(async move { clients::run(action, chosen, lang) });
    let page = page.downgrade();
    cx.spawn(async move |_, cx| {
        let (rows, message) = task.await;
        let _ = page.update(cx, |ui, cx| {
            let s = &mut ui.mcp_setup;
            s.rows = rows;
            s.busy = false;
            s.message = message;
            cx.notify();
        });
    })
    .detach();
}

impl Browser {
    pub(super) fn mcp_clients_card(
        &self,
        width: f32,
        page: Entity<SettingsUi>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !page.read(cx).mcp_setup.initialized {
            start(&page, Action::Scan, cx);
        }
        let s = &page.read(cx).mcp_setup;
        let rows = s.rows.clone();
        let (busy, confirm, message) = (s.busy, s.confirm, s.message);
        let count = rows.iter().filter(|r| r.selected).count();
        let t = self.theme.read(cx).clone();
        let d = self.settings_design(cx);
        let mut body = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(self.settings_note(tr("mcp.client.hint"), cx));
        for (kind, hint) in [
            (clients::Client::Kivio, "mcp.client.kivio"),
            (clients::Client::DeepSeek, "mcp.client.dsh"),
        ] {
            if rows.iter().any(|row| row.target.client == kind) {
                body = body.child(self.settings_note(tr(hint), cx));
            }
        }
        if !busy && rows.is_empty() {
            body = body.child(self.settings_note(tr("mcp.client.empty"), cx))
        }
        let mut list = div().w_full().min_w_0().flex().flex_col().gap(px(5.));
        for row in rows {
            let client = row.target.client;
            let id = 897710 + (client as u64) * 4;
            let selected = row.selected;
            let removable = row.status.removable();
            let color = if selected || removable {
                t.accent
            } else {
                t.muted
            };
            let name = client.name();
            let detail = tr(if let Some(e) = row.failure {
                e.key()
            } else {
                match row.status {
                    Status::Available => "mcp.client.ready",
                    Status::Linked => "mcp.client.linked",
                    Status::Manual => "mcp.client.manual",
                    Status::AddSkill => "mcp.client.add_skill",
                    Status::Repair => "mcp.client.repair",
                    Status::Blocked(e) => e.key(),
                }
            });
            let info = format!(
                "{}\n{}",
                row.target.config.display(),
                row.target.skill.display()
            );
            let tip_theme = t.clone();
            let mut line = div()
                .w_full()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(8.))
                .min_h(px(d.control_height + 4.))
                .px(px(10.))
                .py(px(5.))
                .rounded(px(ui_style::CornerRadii::new(&t).control))
                .bg(ui_style::surface(
                    &t,
                    if selected {
                        ui_style::blend(t.accent, t.canvas, 0.10)
                    } else {
                        t.canvas
                    },
                ))
                .border_1()
                .border_color(rgb(if selected {
                    t.accent
                } else {
                    ui_style::blend(t.border, t.panel, 0.45)
                }));
            if row.status.selectable() {
                let checkbox = div()
                    .size(px(16.))
                    .flex_none()
                    .flex()
                    .justify_center()
                    .items_center()
                    .rounded(px(4.))
                    .border_1()
                    .border_color(rgb(if selected { t.accent } else { t.muted }))
                    .when(selected, |v| {
                        v.bg(rgb(t.accent))
                            .child(ui_style::glyph(Glyph::Check, 12., t.on_accent))
                    });
                line = line.child(checkbox).when(!busy, |l| {
                    l.hover(|v| {
                        v.bg(ui_style::surface(
                            &t,
                            ui_style::blend(t.accent, t.canvas, 0.12),
                        ))
                    })
                });
            } else {
                line = line.child(ui_style::glyph(
                    if removable { Glyph::Check } else { Glyph::Info },
                    16.,
                    color,
                ));
            }
            let label = div()
                .id(("mcp-client-label", id))
                .flex_1()
                .min_w_0()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x(px(10.))
                .gap_y(px(2.))
                .line_height(relative(1.35))
                .tooltip(move |_, cx| {
                    cx.new(|_| ui_style::Hint {
                        text: info.clone(),
                        theme: tip_theme.clone(),
                    })
                    .into()
                })
                .child(
                    div()
                        .min_w_0()
                        .font_weight(FontWeight::MEDIUM)
                        .text_size(px(d.field))
                        .child(name),
                )
                .child(
                    div()
                        .min_w_0()
                        .text_color(rgb(color))
                        .text_size(px(d.description))
                        .child(detail),
                );
            line = line.child(label);
            let p = page.clone();
            if row.status.selectable() {
                list = list.child(self.settings_visual_action(
                    id,
                    &format!("{name} · {detail}"),
                    Role::CheckBox,
                    SettingsActionState::Checked(selected),
                    !busy,
                    line,
                    move |_, cx| {
                        p.update(cx, |ui, cx| {
                            let state = &mut ui.mcp_setup;
                            if state.busy {
                                return;
                            }
                            if let Some(entry) = state
                                .rows
                                .iter_mut()
                                .find(|r| r.target.client == client && r.status.selectable())
                            {
                                entry.selected = !entry.selected;
                                state.confirm = None;
                                state.message = None;
                                cx.notify();
                            }
                        })
                    },
                    cx,
                ));
            } else {
                if removable {
                    let ask = confirm == Some(client);
                    let b = self.settings_button(
                        id + 1,
                        tr(if ask {
                            "mcp.client.cancel"
                        } else {
                            "mcp.client.disconnect"
                        }),
                        !busy,
                        move |_, cx| {
                            p.update(cx, |ui, cx| {
                                ui.mcp_setup.confirm = if ask { None } else { Some(client) };
                                cx.notify();
                            })
                        },
                        cx,
                    );
                    line = line.child(b);
                }
                list = list.child(line);
                if confirm == Some(client) {
                    let p = page.clone();
                    list = list.child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                self.settings_note(tr("mcp.client.remove_hint"), cx)
                                    .flex_1(),
                            )
                            .child(self.settings_button(
                                id + 2,
                                tr("mcp.client.confirm"),
                                !busy,
                                move |_, cx| start(&p, Action::Disconnect(client), cx),
                                cx,
                            )),
                    );
                }
            }
        }
        let p = page.clone();
        let refresh = self.settings_button(
            897690,
            tr("mcp.client.refresh"),
            !busy,
            move |_, cx| start(&p, Action::Scan, cx),
            cx,
        );
        let caption = if count == 0 {
            tr("mcp.client.connect").to_owned()
        } else {
            localization::format("mcp.client.selected", &[("count", count.to_string())])
        };
        let connect = self.settings_primary_button(
            897691,
            &caption,
            !busy && count > 0 && confirm.is_none(),
            move |_, cx| start(&page, Action::Connect, cx),
            cx,
        );
        body = body.child(list).child(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_wrap()
                .gap(px(8.))
                .items_center()
                .child(connect)
                .child(refresh)
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .child(ui_style::glyph(Glyph::Shield, 14., t.accent))
                        .child(self.settings_note(tr("mcp.client.readonly"), cx)),
                ),
        );
        if let Some(key) = message {
            body = body.child(self.settings_note(tr(key), cx).text_color(rgb(t.accent)));
        }
        self.settings_card_with_icon(
            "settings-mcp-clients",
            tr("mcp.client.title"),
            Some(Glyph::Link),
            width,
            body,
            cx,
        )
        .into_any_element()
    }
}
