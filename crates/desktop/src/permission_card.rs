//! Allow browsing while a batch waits. Only an explicit click on the current
//! operation can start its helper. A new submission supersedes the old card.
use crate::{
    Browser, PendingElevation, notification_card, operation_dialog as dialog, semantic,
    ui_catalog::Glyph, ui_elided_label::Elide,
};
use fm_platform_windows::{accessibility::Role, elevation::ElevatedOp};
use fm_settings::localization::{format, tr};
use gpui::{prelude::*, *};

impl Browser {
    pub(super) fn permission_card(
        &self,
        pending: &PendingElevation,
        running: bool,
        window: &Window,
        frame: &semantic::Frame,
        cx: &mut Context<Self>,
    ) -> Div {
        let Some(files) = pending.op.batch() else {
            return div();
        };
        let id = pending.id;
        let theme = self.theme.read(cx).clone();
        let danger = matches!(pending.op.as_ref(), ElevatedOp::DeletePermanent { .. });
        let action = tr(pending.op.action_label());
        let title = format(
            if running {
                "operation.permission.running"
            } else {
                "operation.permission.title"
            },
            &[("action", action.into())],
        );
        let summary = format(
            "operation.permission.summary",
            &[
                ("done", pending.completed.to_string()),
                ("total", pending.total.to_string()),
                ("count", files.len().to_string()),
            ],
        );
        let help = match pending.op.as_ref() {
            ElevatedOp::DeletePermanent { .. } => tr("operation.permission.permanent"),
            ElevatedOp::Recycle { .. } => tr("operation.permission.recycle"),
            _ => tr("operation.permission.transfer"),
        };
        let width = dialog::width(
            window,
            (408. * (theme.font_size / 14.).clamp(1., 1.45)).max(408.),
        );
        let ink = notification_card::status_ink(&theme, danger, false);
        let head = div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(notification_card::status_badge(
                &theme,
                Glyph::Shield,
                ink,
                34.,
                running.then_some(id),
            ))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        div()
                            .whitespace_normal()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title.clone()),
                    )
                    .when(!running, |d| {
                        d.child(dialog::subtitle(summary.clone(), &theme))
                    }),
            );
        let label = if running {
            title
        } else {
            format!("{title} · {summary} · {help}")
        };
        let head = semantic::element(head, 56542, 1, Role::Label, label, None, None, frame);
        let mut card =
            notification_card::floating(&theme, ("permission-batch", id), width).child(head);
        if running {
            card = card.child(notification_card::progress_meter(id, None, &theme, ink));
        } else {
            // Keep the names available for inspection, including on irreversible requests.
            let max_h = (f32::from(window.viewport_size().height) - 284.).clamp(46., 152.);
            let height = (theme.details_font_size * 1.55 + 4.).max(23.);
            let style = theme.clone();
            let batch = pending.op.clone();
            let roster = frame.clone();
            let count = files.len();
            let list = uniform_list(("permission-sources", id), count, move |rows, _, _| {
                let files = batch.batch().unwrap_or_default();
                rows.filter_map(|i| {
                    let path = files.get(i)?.path.display().to_string();
                    let row = dialog::line(
                        ("permission-source", i),
                        path.clone(),
                        &style,
                        Elide::Middle,
                    )
                    .h(px(height))
                    .flex_none()
                    .overflow_hidden();
                    Some(
                        semantic::element(
                            row,
                            (1 << 45) + i as u64,
                            1,
                            Role::Label,
                            path,
                            None,
                            None,
                            &roster,
                        )
                        .into_any_element(),
                    )
                })
                .collect::<Vec<_>>()
            })
            .w_full()
            .h(px((height * count as f32).min(max_h)));
            let mut details = dialog::section(&theme, Some(ink)).child(list);
            if let ElevatedOp::Copy { target_dir, .. } | ElevatedOp::Move { target_dir, .. } =
                pending.op.as_ref()
            {
                let path = format!("{}  {}", tr("目标"), target_dir.path.display());
                let row = dialog::line("permission-target", path.clone(), &theme, Elide::Middle)
                    .text_color(rgb(ink))
                    .font_weight(FontWeight::MEDIUM);
                details = details.child(semantic::element(
                    row,
                    56543,
                    1,
                    Role::Label,
                    path,
                    None,
                    None,
                    frame,
                ));
            }
            let skip = dialog::button(
                self,
                dialog::CANCEL_ELEVATION,
                tr("跳过"),
                dialog::Tone::Neutral,
                true,
                move |host, cx| host.cancel_elevation_retry(id, cx),
                frame,
                cx,
            );
            let confirm = dialog::button(
                self,
                dialog::CONFIRM_ELEVATION,
                tr(if danger {
                    "operation.permission.erase"
                } else {
                    "以管理员权限重试"
                }),
                if danger {
                    dialog::Tone::Danger
                } else {
                    dialog::Tone::Primary
                },
                self.operations.read(cx).settings_delete_available(),
                move |host, cx| host.confirm_elevation_retry(id, cx),
                frame,
                cx,
            );
            card = card
                .child(details)
                .child(dialog::subtitle(help, &theme))
                .child(dialog::actions().child(skip).child(confirm));
        }
        let body = notification_card::animate(card, id, false, &theme);
        div().child(Self::anchor_operation_panel(window, &theme, body, 90))
    }
}
