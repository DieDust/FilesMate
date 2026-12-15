use super::*;
use crate::{semantic, ui_catalog::Glyph, ui_icons, ui_style};
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};
use repository::{Change, Status};
use std::path::Path;

const MAX_DIFF_LINES: usize = 600;

fn status_meta(
    status: Status,
    t: &ThemeSnapshot,
) -> (&'static str, &'static str, u32, &'static str) {
    let light = ui_style::color_math::light_surface(t.panel);
    match status {
        Status::New => (
            "+",
            "U",
            if light { 0x0284c7 } else { 0x38bdf8 },
            tr("git.new"),
        ),
        Status::Modified => (
            "M",
            "M",
            if light { 0xd97706 } else { 0xf59e0b },
            tr("git.modified"),
        ),
        Status::Deleted => (
            "−",
            "D",
            if light { 0xdc2626 } else { 0xf87171 },
            tr("git.deleted"),
        ),
        Status::Conflict => (
            "!",
            "!",
            if light { 0xb91c1c } else { 0xef4444 },
            tr("git.conflict"),
        ),
        Status::Renamed => (
            "R",
            "R",
            if light { 0x7c3aed } else { 0xa78bfa },
            tr("git.renamed"),
        ),
        Status::Staged => (
            "✓",
            "A",
            if light { 0x15803d } else { 0x22c55e },
            tr("git.staged"),
        ),
    }
}

fn accent_fg(bg: u32) -> u32 {
    if ui_style::color_math::contrast(0xffffff, bg) >= ui_style::color_math::contrast(0x111111, bg)
    {
        0xffffff
    } else {
        0x111111
    }
}

fn split_rel_path(rel: &str) -> (&str, Option<&str>) {
    match rel.rsplit_once('/') {
        Some((dir, name)) if !name.is_empty() => (name, Some(dir)),
        _ => (rel, None),
    }
}

enum DiffLine {
    FileHeader(String),
    Hunk(String),
    Add {
        new_no: u32,
        text: String,
    },
    Del {
        old_no: u32,
        text: String,
    },
    Context {
        old_no: u32,
        new_no: u32,
        text: String,
    },
    Meta(String),
    Binary,
    NoNewline,
}

pub(super) struct ParsedDiff {
    lines: Vec<DiffLine>,
    adds: usize,
    dels: usize,
    truncated: bool,
}

fn parse_hunk_starts(header: &str) -> Option<(u32, u32)> {
    // Format: @@ -old_start[,old_count] +new_start[,new_count] @@ ...
    let rest = header.strip_prefix("@@ ")?;
    let mut parts = rest.split_whitespace();
    let old_part = parts.next()?.strip_prefix('-')?;
    let new_part = parts.next()?.strip_prefix('+')?;
    let old_start = old_part.split(',').next()?.parse().ok()?;
    let new_start = new_part.split(',').next()?.parse().ok()?;
    Some((old_start, new_start))
}

pub(super) fn parse_diff(raw: &str, multi_file: bool) -> ParsedDiff {
    let mut lines = Vec::new();
    let mut adds = 0usize;
    let mut dels = 0usize;
    let mut truncated = false;
    let mut old_no = 0u32;
    let mut new_no = 0u32;
    let mut in_hunk = false;

    for line in raw.lines() {
        let is_add = in_hunk && line.starts_with('+');
        let is_del = in_hunk && line.starts_with('-');
        if is_add {
            adds += 1;
        } else if is_del {
            dels += 1;
        }
        if line.starts_with("diff --git ") {
            in_hunk = false;
        }
        if line.starts_with("@@ ") {
            in_hunk = true;
        }
        if lines.len() >= MAX_DIFF_LINES {
            truncated = true;
            continue;
        }
        if let Some(rest) = line.strip_prefix("diff --git ") {
            if multi_file {
                let label = rest.split(" b/").nth(1).unwrap_or(rest).to_owned();
                lines.push(DiffLine::FileHeader(label));
            }
            continue;
        }
        if line.starts_with("index ")
            || (!in_hunk && (line.starts_with("--- ") || line.starts_with("+++ ")))
            || line.starts_with("new file mode")
            || line.starts_with("deleted file mode")
            || line.starts_with("old mode")
            || line.starts_with("new mode")
            || line.starts_with("similarity index")
        {
            continue;
        }
        if line.starts_with("@@ ") {
            in_hunk = true;
            if let Some((o, n)) = parse_hunk_starts(line) {
                old_no = o;
                new_no = n;
            }
            lines.push(DiffLine::Hunk(line.to_owned()));
        } else if is_add {
            let text = line[1..].to_owned();
            lines.push(DiffLine::Add { new_no, text });
            new_no = new_no.saturating_add(1);
        } else if is_del {
            let text = line[1..].to_owned();
            lines.push(DiffLine::Del { old_no, text });
            old_no = old_no.saturating_add(1);
        } else if in_hunk && let Some(text) = line.strip_prefix(' ') {
            lines.push(DiffLine::Context {
                old_no,
                new_no,
                text: text.to_owned(),
            });
            old_no = old_no.saturating_add(1);
            new_no = new_no.saturating_add(1);
        } else if line.starts_with("Binary files ") {
            lines.push(DiffLine::Binary);
        } else if line.starts_with('\\') {
            lines.push(DiffLine::NoNewline);
        } else if let Some(from) = line.strip_prefix("rename from ") {
            lines.push(DiffLine::Meta(format!("− {from}")));
        } else if let Some(to) = line.strip_prefix("rename to ") {
            lines.push(DiffLine::Meta(format!("+ {to}")));
        } else if multi_file && !in_hunk && !line.trim().is_empty() {
            lines.push(DiffLine::Meta(line.to_owned()));
        }
    }

    ParsedDiff {
        lines,
        adds,
        dels,
        truncated,
    }
}

fn render_diff_lines(parsed: &ParsedDiff, t: &ThemeSnapshot) -> Div {
    let light = ui_style::color_math::light_surface(t.panel);
    let add_row_bg = if light { 0x16a34a1a } else { 0x22c55e24 };
    let add_gutter_bg = if light { 0x16a34a2c } else { 0x22c55e34 };
    let add_ink =
        ui_style::color_math::readable(if light { 0x166534 } else { 0x86efac }, t.panel, 4.5);
    let del_row_bg = if light { 0xdc262618 } else { 0xef444426 };
    let del_gutter_bg = if light { 0xdc26262a } else { 0xef444438 };
    let del_ink =
        ui_style::color_math::readable(if light { 0x991b1b } else { 0xfca5a5 }, t.panel, 4.5);
    let hunk_bg = ui_style::blend(t.accent, t.panel, if light { 0.08 } else { 0.16 });
    let hunk_ink = ui_style::color_math::readable(t.accent, hunk_bg, 4.2);
    let gutter_ink = ui_style::blend(t.muted, t.panel, 0.78);
    let code_sz = (t.details_font_size + 0.5).max(11.5);

    let mut body = div()
        .w_full()
        .flex()
        .flex_col()
        .font_family("Consolas")
        .text_size(px(code_sz));

    for line in &parsed.lines {
        match line {
            DiffLine::FileHeader(path) => {
                let (fname, _) = split_rel_path(path);
                body = body.child(
                    div()
                        .w_full()
                        .px(px(12.))
                        .py(px(6.))
                        .mt(px(4.))
                        .bg(ui_style::surface(t, t.raised))
                        .border_t_1()
                        .border_b_1()
                        .border_color(rgba((t.border << 8) | 0x66))
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .font(ui_style::font(t))
                        .text_size(px(t.details_font_size.max(12.)))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(ui_icons::file_icon(fname, false, 15.))
                        .child(div().flex_1().min_w_0().truncate().child(path.clone())),
                );
            }
            DiffLine::Hunk(header) => {
                body = body.child(
                    div()
                        .w_full()
                        .px(px(12.))
                        .py(px(4.))
                        .bg(rgb(hunk_bg))
                        .border_t_1()
                        .border_b_1()
                        .border_color(rgba((t.accent << 8) | 0x26))
                        .text_color(rgb(hunk_ink))
                        .text_size(px((code_sz - 0.5).max(11.)))
                        .truncate()
                        .child(header.clone()),
                );
            }
            DiffLine::Add { new_no, text } => {
                body = body.child(
                    div()
                        .w_full()
                        .flex()
                        .items_start()
                        .bg(rgba(add_row_bg))
                        .child(
                            div()
                                .flex_none()
                                .w(px(38.))
                                .px(px(5.))
                                .py(px(1.5))
                                .text_right()
                                .bg(rgba(add_gutter_bg))
                                .text_color(rgb(gutter_ink))
                                .text_size(px((code_sz - 1.).max(10.5)))
                                .child(""),
                        )
                        .child(
                            div()
                                .flex_none()
                                .w(px(38.))
                                .px(px(5.))
                                .py(px(1.5))
                                .text_right()
                                .bg(rgba(add_gutter_bg))
                                .text_color(rgb(add_ink))
                                .text_size(px((code_sz - 1.).max(10.5)))
                                .child(new_no.to_string()),
                        )
                        .child(
                            div()
                                .flex_none()
                                .w(px(18.))
                                .py(px(1.5))
                                .text_center()
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(add_ink))
                                .child("+"),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .pr(px(10.))
                                .py(px(1.5))
                                .text_color(rgb(add_ink))
                                .whitespace_normal()
                                .child(if text.is_empty() {
                                    " ".to_owned()
                                } else {
                                    text.clone()
                                }),
                        ),
                );
            }
            DiffLine::Del { old_no, text } => {
                body = body.child(
                    div()
                        .w_full()
                        .flex()
                        .items_start()
                        .bg(rgba(del_row_bg))
                        .child(
                            div()
                                .flex_none()
                                .w(px(38.))
                                .px(px(5.))
                                .py(px(1.5))
                                .text_right()
                                .bg(rgba(del_gutter_bg))
                                .text_color(rgb(del_ink))
                                .text_size(px((code_sz - 1.).max(10.5)))
                                .child(old_no.to_string()),
                        )
                        .child(
                            div()
                                .flex_none()
                                .w(px(38.))
                                .px(px(5.))
                                .py(px(1.5))
                                .text_right()
                                .bg(rgba(del_gutter_bg))
                                .text_color(rgb(gutter_ink))
                                .text_size(px((code_sz - 1.).max(10.5)))
                                .child(""),
                        )
                        .child(
                            div()
                                .flex_none()
                                .w(px(18.))
                                .py(px(1.5))
                                .text_center()
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(del_ink))
                                .child("−"),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .pr(px(10.))
                                .py(px(1.5))
                                .text_color(rgb(del_ink))
                                .whitespace_normal()
                                .child(if text.is_empty() {
                                    " ".to_owned()
                                } else {
                                    text.clone()
                                }),
                        ),
                );
            }
            DiffLine::Context {
                old_no,
                new_no,
                text,
            } => {
                body = body.child(
                    div()
                        .w_full()
                        .flex()
                        .items_start()
                        .child(
                            div()
                                .flex_none()
                                .w(px(38.))
                                .px(px(5.))
                                .py(px(1.5))
                                .text_right()
                                .text_color(rgb(gutter_ink))
                                .text_size(px((code_sz - 1.).max(10.5)))
                                .child(old_no.to_string()),
                        )
                        .child(
                            div()
                                .flex_none()
                                .w(px(38.))
                                .px(px(5.))
                                .py(px(1.5))
                                .text_right()
                                .text_color(rgb(gutter_ink))
                                .text_size(px((code_sz - 1.).max(10.5)))
                                .child(new_no.to_string()),
                        )
                        .child(div().flex_none().w(px(18.)).py(px(1.5)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .pr(px(10.))
                                .py(px(1.5))
                                .text_color(rgb(t.text))
                                .whitespace_normal()
                                .child(if text.is_empty() {
                                    " ".to_owned()
                                } else {
                                    text.clone()
                                }),
                        ),
                );
            }
            DiffLine::Binary | DiffLine::NoNewline => {
                body = body.child(
                    div()
                        .px(px(12.))
                        .py(px(5.))
                        .font(ui_style::font(t))
                        .text_color(rgb(t.muted))
                        .child(if matches!(line, DiffLine::Binary) {
                            tr("git.binary")
                        } else {
                            tr("git.no_newline")
                        }),
                );
            }
            DiffLine::Meta(text) => {
                body = body.child(
                    div()
                        .w_full()
                        .px(px(12.))
                        .py(px(3.))
                        .text_color(rgb(t.muted))
                        .text_size(px((code_sz - 0.5).max(11.)))
                        .whitespace_normal()
                        .child(text.clone()),
                );
            }
        }
    }

    if parsed.truncated {
        body = body.child(
            div()
                .w_full()
                .px(px(12.))
                .py(px(8.))
                .font(ui_style::font(t))
                .text_size(px(t.details_font_size))
                .text_color(rgb(t.muted))
                .child(tr("git.diff_truncated")),
        );
    }

    body
}

fn stat_pills(adds: usize, dels: usize, t: &ThemeSnapshot) -> Div {
    let light = ui_style::color_math::light_surface(t.panel);
    let add_color = if light { 0x15803d } else { 0x4ade80 };
    let del_color = if light { 0xdc2626 } else { 0xf87171 };
    let add_bg = ui_style::blend(add_color, t.panel, if light { 0.12 } else { 0.20 });
    let del_bg = ui_style::blend(del_color, t.panel, if light { 0.12 } else { 0.20 });
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(4.))
        .font_family("Consolas")
        .text_size(px((t.details_font_size - 0.5).max(11.)))
        .font_weight(FontWeight::SEMIBOLD)
        .when(adds > 0, |d| {
            d.child(
                div()
                    .px(px(6.))
                    .py(px(1.5))
                    .rounded_full()
                    .bg(rgb(add_bg))
                    .text_color(rgb(ui_style::color_math::readable(add_color, add_bg, 4.5)))
                    .child(format!("+{adds}")),
            )
        })
        .when(dels > 0, |d| {
            d.child(
                div()
                    .px(px(6.))
                    .py(px(1.5))
                    .rounded_full()
                    .bg(rgb(del_bg))
                    .text_color(rgb(ui_style::color_math::readable(del_color, del_bg, 4.5)))
                    .child(format!("-{dels}")),
            )
        })
}

fn compact_toolbar_btn(
    host: &Browser,
    node: u64,
    id: &'static str,
    icon: Glyph,
    label: Option<&str>,
    tip: String,
    enabled: bool,
    t: &ThemeSnapshot,
    on_click: impl Fn(&mut Browser, &mut Context<Browser>) + 'static,
    cx: &mut Context<Browser>,
) -> AnyElement {
    let radii = ui_style::CornerRadii::new(t);
    let ink = if enabled { t.text } else { t.disabled };
    let theme = t.clone();
    let title = tip.clone();
    let button = div()
        .id(id)
        .flex_none()
        .h(px(28.))
        .px(px(if label.is_some() { 9. } else { 6. }))
        .rounded(px(radii.control))
        .border_1()
        .border_color(rgba((t.border << 8) | if enabled { 0x80 } else { 0x40 }))
        .bg(ui_style::surface(t, t.raised))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(5.))
        .text_size(px(t.details_font_size.max(12.)))
        .text_color(rgb(ink))
        .when(enabled, |d| {
            d.cursor_pointer()
                .hover(|h| {
                    h.bg(ui_style::role_surface(
                        t,
                        ui_style::SurfaceRole::ControlHover,
                    ))
                })
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        })
        .when(!enabled, |d| d.opacity(0.55))
        .child(ui_style::glyph(icon, 13., ink))
        .when_some(label, |d, text| {
            d.child(div().whitespace_nowrap().child(text.to_owned()))
        })
        .tooltip(move |_, cx| {
            cx.new(|_| ui_style::Hint {
                text: tip.clone(),
                theme: theme.clone(),
            })
            .into()
        });
    host.git_control(button, node, title, enabled, on_click, cx)
}

fn row_icon_btn(
    id: impl Into<ElementId>,
    text_glyph: &'static str,
    icon: Option<Glyph>,
    tip: String,
    danger: bool,
    enabled: bool,
    t: &ThemeSnapshot,
    on_click: impl Fn(&mut Browser, &mut Context<Browser>) + 'static,
    cx: &mut Context<Browser>,
) -> Stateful<Div> {
    let radii = ui_style::CornerRadii::new(t);
    let fg = if !enabled {
        t.disabled
    } else if danger {
        ui_style::status::danger(t, t.panel)
    } else {
        t.text
    };
    let hover_bg = if danger {
        rgb(ui_style::blend(
            ui_style::status::danger(t, t.panel),
            t.panel,
            0.16,
        ))
        .into()
    } else {
        ui_style::role_surface(t, ui_style::SurfaceRole::ControlHover)
    };
    let theme = t.clone();
    let mut btn = div()
        .id(id)
        .flex_none()
        .size(px(22.))
        .rounded(px(radii.row))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(13.))
        .font_weight(FontWeight::BOLD)
        .text_color(rgb(fg))
        .when(enabled, |d| {
            d.cursor_pointer()
                .hover(move |h| h.bg(hover_bg))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |s, _, _, cx| {
                    cx.stop_propagation();
                    on_click(s, cx);
                }))
        })
        .tooltip(move |_, cx| {
            cx.new(|_| ui_style::Hint {
                text: tip.clone(),
                theme: theme.clone(),
            })
            .into()
        });
    btn = if let Some(g) = icon {
        btn.child(ui_style::glyph(g, 11.5, fg))
    } else {
        btn.child(text_glyph)
    };
    btn
}

fn confirm_summary(write: &Write, repo: &Snapshot) -> (String, bool) {
    match write {
        Write::Commit(msg) => {
            let staged = repo.staged.len();
            let first = msg.lines().next().unwrap_or("").trim();
            let short: String = first.chars().take(40).collect();
            let ellipsis = if first.chars().count() > 40 {
                "…"
            } else {
                ""
            };
            (
                format!(
                    "{} · {} ({staged}) · \"{short}{ellipsis}\"",
                    tr("git.confirm_title"),
                    repo.branch_label()
                ),
                false,
            )
        }
        Write::Discard { file, .. } => (format!("{} {file}", tr("git.confirm_discard")), true),
        Write::Switch(branch) => (format!("{} {branch}", tr("git.confirm_switch")), false),
        Write::CreateBranch(branch) => (
            format!("{} {}", tr("git.confirm_create_branch"), branch.trim()),
            false,
        ),
        Write::Pull => (
            format!(
                "{} · {} → {} · {}",
                tr("git.pull"),
                repo.upstream,
                repo.branch_label(),
                tr("git.pull_confirm")
            ),
            false,
        ),
        Write::Push => (
            format!(
                "{} · {} → {}",
                tr("git.push"),
                repo.branch_label(),
                repo.upstream
            ),
            false,
        ),
        Write::Stage(file) => (format!("{} {file}", tr("git.stage")), false),
        Write::Unstage(file) => (format!("{} {file}", tr("git.unstage")), false),
        Write::StageAll => (tr("git.stage_all").to_owned(), false),
        Write::UnstageAll => (tr("git.unstage_all").to_owned(), false),
    }
}

impl Browser {
    fn git_control(
        &self,
        button: Stateful<Div>,
        id: u64,
        label: impl Into<String>,
        enabled: bool,
        action: impl Fn(&mut Browser, &mut Context<Browser>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let focus = self.semantic_focus(id, cx);
        let key_focus = focus.clone();
        let run: semantic::Command = std::rc::Rc::new(move |s, cx| {
            if s.git_open() {
                action(s, cx);
            }
        });
        let click = run.clone();
        let key = run.clone();
        let body = button
            .track_focus(&focus)
            .tab_stop(enabled)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |s, e: &ClickEvent, _, cx| {
                if enabled && !e.is_keyboard() {
                    click(s, cx);
                }
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
                if enabled
                    && key_focus.is_focused(w)
                    && matches!(e.keystroke.key.as_str(), "space" | "enter")
                {
                    if !e.is_held {
                        key(s, cx);
                    }
                    cx.stop_propagation();
                }
            }));
        if let Some(frame) = self.accessibility_frame.as_ref() {
            semantic::element(
                body,
                id,
                1,
                fm_platform_windows::accessibility::Role::Button,
                label,
                enabled.then_some(semantic::Route::Button {
                    key: "git-panel",
                    run,
                }),
                Some(focus),
                frame,
            )
            .disabled(!enabled)
            .into_any_element()
        } else {
            body.into_any_element()
        }
    }

    pub(crate) fn git_badge(&self, path: &Path, edge: f32, t: &ThemeSnapshot) -> Option<Div> {
        let status = *self.git.as_ref()?.snapshot.as_ref()?.marks.get(path)?;
        let (symbol, _, color, _) = status_meta(status, t);
        let size = (edge * 0.56).clamp(11., 18.);
        Some(
            div()
                .absolute()
                .bottom(px(-1.5))
                .right(px(-2.))
                .size(px(size))
                .rounded_full()
                .border_1()
                .border_color(rgb(t.panel))
                .flex()
                .items_center()
                .justify_center()
                .bg(rgb(color))
                .text_color(rgb(accent_fg(color)))
                .font_weight(FontWeight::BOLD)
                .text_size(px((size * 0.72).clamp(8., 12.)))
                .line_height(px(size))
                .child(symbol),
        )
    }

    pub(crate) fn git_indicator(&self, width: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = self.git.as_ref()?;
        let t = self.theme.read(cx).clone();
        let light = ui_style::color_math::light_surface(t.panel);
        let radii = ui_style::CornerRadii::new(&t);

        let (dot_color, branch_text, dirty_count, ab_text, accessible, tip_text) =
            if let Some(repo) = &state.snapshot {
                let mut name = repo.branch_label().chars().take(18).collect::<String>();
                if name.len() != repo.branch_label().len() {
                    name.push('…');
                }
                let dirty = repo.changes.len();
                let dot = if repo.conflicts {
                    ui_style::status::danger(&t, t.panel)
                } else if dirty > 0 {
                    if light { 0xd97706 } else { 0xf59e0b }
                } else {
                    ui_style::status::success(&t, t.panel)
                };
                let ab = if repo.ahead + repo.behind > 0 {
                    format!("↑{} ↓{}", repo.ahead, repo.behind)
                } else {
                    String::new()
                };
                let full_label = if dirty > 0 {
                    format!("Git · {} ({dirty})", repo.branch_label())
                } else {
                    format!("Git · {}", repo.branch_label())
                };
                let tip = format!(
                    "{} · {} · {} {dirty}",
                    tr("git.studio_title"),
                    repo.branch_label(),
                    tr("git.changes")
                );
                (dot, name, dirty, ab, full_label, tip)
            } else if state.error.is_some() {
                let err_color = ui_style::status::danger(&t, t.panel);
                (
                    err_color,
                    "Git !".to_owned(),
                    0,
                    String::new(),
                    "Git !".to_owned(),
                    tr("git.failed").to_owned(),
                )
            } else {
                return None;
            };

        let compact = width < 880.;
        let pill_bg = ui_style::blend(dot_color, t.panel, if light { 0.08 } else { 0.14 });
        let dirty_bg = ui_style::blend(dot_color, t.panel, if light { 0.18 } else { 0.28 });
        let dirty_ink = ui_style::color_math::readable(dot_color, dirty_bg, 4.5);

        let focus = self.semantic_focus(BASE, cx);
        let key_focus = focus.clone();
        let tip_theme = t.clone();

        let mut pill = div()
            .id("git-address-pill")
            .flex_none()
            .h(px(26.))
            .px(px(8.))
            .rounded(px(radii.control))
            .bg(rgb(pill_bg))
            .border_1()
            .border_color(rgba((dot_color << 8) | if light { 0x55 } else { 0x66 }))
            .flex()
            .items_center()
            .gap(px(5.))
            .cursor_pointer()
            .text_size(px(t.details_font_size.max(12.)))
            .text_color(rgb(t.text))
            .font_weight(FontWeight::MEDIUM)
            .hover(|h| {
                h.bg(ui_style::role_surface(
                    &t,
                    ui_style::SurfaceRole::ControlHover,
                ))
            })
            .track_focus(&focus)
            .tab_stop(true)
            .child(
                div()
                    .flex_none()
                    .size(px(7.))
                    .rounded_full()
                    .bg(rgb(dot_color)),
            )
            .child(div().whitespace_nowrap().child(if compact {
                "Git".to_owned()
            } else {
                branch_text
            }));

        if !compact && dirty_count > 0 {
            pill = pill.child(
                div()
                    .flex_none()
                    .px(px(5.))
                    .py(px(0.5))
                    .rounded_full()
                    .bg(rgb(dirty_bg))
                    .text_size(px((t.details_font_size - 1.).max(10.5)))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(dirty_ink))
                    .child(dirty_count.to_string()),
            );
        }
        if !compact && !ab_text.is_empty() && width >= 1020. {
            pill = pill.child(
                div()
                    .flex_none()
                    .whitespace_nowrap()
                    .text_size(px((t.details_font_size - 1.).max(10.5)))
                    .text_color(rgb(t.muted))
                    .child(ab_text),
            );
        }

        let pill = pill
            .tooltip(move |_, cx| {
                cx.new(|_| ui_style::Hint {
                    text: tip_text.clone(),
                    theme: tip_theme.clone(),
                })
                .into()
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|s, e: &ClickEvent, _, cx| {
                if !e.is_keyboard() {
                    s.open_git(cx);
                    cx.stop_propagation();
                }
            }))
            .on_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
                if key_focus.is_focused(w) && matches!(e.keystroke.key.as_str(), "enter" | "space")
                {
                    if !e.is_held {
                        s.open_git(cx);
                    }
                    cx.stop_propagation();
                }
            }));

        if let Some(frame) = self.accessibility_frame.as_ref() {
            let run: semantic::Command = std::rc::Rc::new(|s, cx| s.open_git(cx));
            Some(
                semantic::element(
                    pill,
                    BASE,
                    1,
                    fm_platform_windows::accessibility::Role::Button,
                    accessible,
                    Some(semantic::Route::Button {
                        key: "git-indicator",
                        run,
                    }),
                    Some(focus),
                    frame,
                )
                .into_any_element(),
            )
        } else {
            Some(pill.into_any_element())
        }
    }

    fn render_git_header(
        &self,
        repo: Option<&Snapshot>,
        p: &Panel,
        busy: bool,
        width: f32,
        t: &ThemeSnapshot,
        cx: &mut Context<Self>,
    ) -> Div {
        let light = ui_style::color_math::light_surface(t.panel);
        let radii = ui_style::CornerRadii::new(t);
        let accent_bg = ui_style::blend(t.accent, t.panel, if light { 0.12 } else { 0.22 });
        let accent_ink = ui_style::color_math::readable(t.accent, accent_bg, 4.5);

        let repo_name = repo
            .and_then(|s| s.root.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Git".to_owned());

        let mut left = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(9.))
            .child(
                div()
                    .flex_none()
                    .size(px(28.))
                    .rounded(px(radii.control))
                    .bg(rgb(accent_bg))
                    .border_1()
                    .border_color(rgba((t.accent << 8) | 0x44))
                    .flex()
                    .items_center()
                    .justify_center()
                    .font_family("Consolas")
                    .font_weight(FontWeight::BOLD)
                    .text_size(px(11.5))
                    .text_color(rgb(accent_ink))
                    .child("Git"),
            )
            .child(
                div()
                    .min_w_0()
                    .max_w(px(170.))
                    .truncate()
                    .font_weight(FontWeight::BOLD)
                    .text_size(px(t.font_size + 1.))
                    .child(repo_name),
            );

        if let Some(s) = repo {
            let branch_bg = ui_style::surface(t, t.raised);
            let branch_text = if s.detached() {
                format!("{} {}", tr("git.detached"), s.branch_label())
            } else {
                s.branch_label().to_owned()
            };
            let branch_pill = div()
                .id("git-header-branch-pill")
                .flex_none()
                .max_w(px(160.))
                .h(px(24.))
                .px(px(8.))
                .rounded_full()
                .bg(branch_bg)
                .border_1()
                .border_color(rgba((t.border << 8) | 0x99))
                .flex()
                .items_center()
                .gap(px(5.))
                .cursor_pointer()
                .hover(|h| {
                    h.bg(ui_style::role_surface(
                        t,
                        ui_style::SurfaceRole::ControlHover,
                    ))
                })
                .text_size(px(t.details_font_size))
                .font_weight(FontWeight::MEDIUM)
                .child(div().size(px(6.)).rounded_full().bg(rgb(t.accent)))
                .child(div().min_w_0().truncate().child(branch_text))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|s, _, _, cx| s.git_set_tab(Tab::Branches, cx)));
            left = left.child(branch_pill);

            if width >= 820. && !s.upstream.is_empty() {
                let ab = if s.ahead + s.behind > 0 {
                    format!("{} · ↑{} ↓{}", s.upstream, s.ahead, s.behind)
                } else {
                    s.upstream.clone()
                };
                left = left.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px((t.details_font_size - 0.5).max(11.)))
                        .text_color(rgb(t.muted))
                        .child(ab),
                );
            }
        }

        // Center segmented tabs
        let change_count = repo.map_or(0, |s| s.changes.len());
        let active_key = match p.tab {
            Tab::Changes => 1u64,
            Tab::History => 2u64,
            Tab::Branches => 3u64,
        };
        let group =
            ui_style::ChoiceGroup::new("git-studio-tabs", Some(active_key), t).segmented_track();
        let tab_specs = [
            (
                Tab::Changes,
                1u64,
                tr("git.tab.changes"),
                Some(change_count),
            ),
            (Tab::History, 2u64, tr("git.tab.history"), None),
            (Tab::Branches, 3u64, tr("git.tab.branches"), None),
        ];
        let tab_items = tab_specs.into_iter().map(|(tab, key, label, count)| {
            let selected = p.tab == tab;
            let pill = ui_style::choice_segment_item(
                t,
                ui_style::ChoiceCardState {
                    selected,
                    enabled: true,
                },
            )
            .id(("git-tab-btn", key))
            .h(px(26.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(5.))
            .text_size(px(t.details_font_size.max(12.)))
            .whitespace_nowrap()
            .child(label)
            .when_some(count.filter(|&n| n > 0), |d, n| {
                d.child(
                    div()
                        .px(px(5.))
                        .rounded_full()
                        .bg(rgb(ui_style::blend(
                            if selected { t.accent } else { t.muted },
                            t.panel,
                            0.18,
                        )))
                        .text_size(px((t.details_font_size - 1.5).max(10.)))
                        .font_weight(FontWeight::BOLD)
                        .child(n.to_string()),
                )
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
            group.item(
                key,
                self.git_control(
                    pill,
                    BASE + key,
                    label,
                    true,
                    move |s, cx| s.git_set_tab(tab, cx),
                    cx,
                ),
            )
        });
        let tabs = group.finish(
            div()
                .flex_none()
                .flex()
                .items_center()
                .p(px(2.5))
                .gap(px(2.))
                .children(tab_items),
        );

        // Right toolbar
        let remote_ok = repo.is_some_and(|s| !busy && !s.upstream.is_empty() && !s.detached());
        let stacked = width < 740. || width < t.details_font_size * 48.;
        let show_remote_text = width >= 765. && !stacked;
        let close_tip = tr("git.close").to_owned();
        let close_theme = t.clone();
        let close_btn = div()
            .id("git-studio-close")
            .flex_none()
            .size(px(28.))
            .rounded(px(radii.control))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|h| {
                h.bg(ui_style::role_surface(
                    t,
                    ui_style::SurfaceRole::ControlHover,
                ))
            })
            .child(ui_style::glyph(Glyph::Close, 13., t.muted))
            .tooltip(move |_, cx| {
                cx.new(|_| ui_style::Hint {
                    text: close_tip.clone(),
                    theme: close_theme.clone(),
                })
                .into()
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        let close_btn = self.git_control(
            close_btn,
            BASE + 4,
            tr("git.close"),
            true,
            |s, cx| {
                s.dismiss_git(cx);
            },
            cx,
        );

        let right = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(5.))
            .child(compact_toolbar_btn(
                self,
                BASE + 20,
                "git-btn-pull",
                Glyph::Download,
                show_remote_text.then_some(tr("git.pull")),
                tr("git.pull").to_owned(),
                remote_ok,
                t,
                |s, cx| s.git_request(Write::Pull, cx),
                cx,
            ))
            .child(compact_toolbar_btn(
                self,
                BASE + 21,
                "git-btn-push",
                Glyph::Upload,
                show_remote_text.then_some(tr("git.push")),
                tr("git.push").to_owned(),
                remote_ok,
                t,
                |s, cx| s.git_request(Write::Push, cx),
                cx,
            ))
            .child(compact_toolbar_btn(
                self,
                BASE + 22,
                "git-btn-refresh",
                Glyph::Refresh,
                None,
                tr("git.refresh").to_owned(),
                !busy,
                t,
                |s, cx| s.git_job(GitAction::Refresh, cx),
                cx,
            ))
            .child(close_btn);

        div()
            .w_full()
            .flex_none()
            .px(px(14.))
            .py(px(10.))
            .border_b_1()
            .border_color(rgba((t.border << 8) | 0x80))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.))
            .map(|header| {
                if stacked {
                    header
                        .flex_col()
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(left)
                                .child(right),
                        )
                        .child(tabs)
                } else {
                    header.child(left).child(tabs).child(right)
                }
            })
    }

    fn render_git_banners(
        &self,
        repo: Option<&Snapshot>,
        p: &Panel,
        error: Option<&str>,
        busy: bool,
        t: &ThemeSnapshot,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let light = ui_style::color_math::light_surface(t.panel);
        let radii = ui_style::CornerRadii::new(t);

        if let (Some(write), Some(s)) = (&p.confirm, repo) {
            let (summary, destructive) = confirm_summary(write, s);
            let tone = if destructive {
                ui_style::status::danger(t, t.panel)
            } else {
                t.accent
            };
            let bg = ui_style::blend(tone, t.panel, if light { 0.10 } else { 0.20 });
            let ink = ui_style::color_math::readable(tone, bg, 4.5);
            let op = write.clone();
            let confirm_fg = if destructive {
                accent_fg(tone)
            } else {
                t.on_accent
            };
            let hint = ui_style::Hint {
                text: summary.clone(),
                theme: t.clone(),
            };

            return Some(
                div()
                    .id("git-inline-confirm")
                    .w_full()
                    .flex_none()
                    .px(px(14.))
                    .py(px(8.))
                    .bg(rgb(bg))
                    .border_b_1()
                    .border_color(rgba((tone << 8) | 0x55))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(ui_style::glyph(Glyph::Shield, 15., ink))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_size(px(t.details_font_size.max(12.5)))
                                    .text_color(rgb(ink))
                                    .child(crate::ui_elided_label::label(
                                        summary,
                                        t.details_font_size.max(12.5),
                                        crate::ui_elided_label::Elide::Middle,
                                    ))
                                    .id("git-confirm-summary")
                                    .tooltip(move |_, cx| {
                                        cx.new(|_| ui_style::Hint {
                                            text: hint.text.clone(),
                                            theme: hint.theme.clone(),
                                        })
                                        .into()
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .id("git-confirm-cancel")
                                    .h(px(26.))
                                    .px(px(10.))
                                    .rounded(px(radii.control))
                                    .border_1()
                                    .border_color(rgba((t.border << 8) | 0x99))
                                    .bg(ui_style::surface(t, t.panel))
                                    .flex()
                                    .items_center()
                                    .text_size(px(t.details_font_size.max(12.)))
                                    .cursor_pointer()
                                    .hover(|h| {
                                        h.bg(ui_style::role_surface(
                                            t,
                                            ui_style::SurfaceRole::ControlHover,
                                        ))
                                    })
                                    .child(tr("git.cancel"))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .map(|d| {
                                        self.git_control(
                                            d,
                                            BASE + 5,
                                            tr("git.cancel"),
                                            true,
                                            |s, cx| {
                                                s.escape_git(cx);
                                            },
                                            cx,
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .id("git-confirm-exec")
                                    .h(px(26.))
                                    .px(px(12.))
                                    .rounded(px(radii.control))
                                    .bg(rgb(tone))
                                    .text_color(rgb(confirm_fg))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_size(px(t.details_font_size.max(12.)))
                                    .flex()
                                    .items_center()
                                    .when(!busy, |d| {
                                        d.cursor_pointer()
                                            .hover(|h| {
                                                h.bg(rgb(ui_style::blend(0xffffff, tone, 0.12)))
                                            })
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                    })
                                    .when(busy, |d| d.opacity(0.6))
                                    .child(tr("git.confirm"))
                                    .map(|d| {
                                        self.git_control(
                                            d,
                                            BASE + 6,
                                            tr("git.confirm"),
                                            !busy,
                                            move |s, cx| s.git_apply_direct(op.clone(), cx),
                                            cx,
                                        )
                                    }),
                            ),
                    )
                    .into_any_element(),
            );
        }

        if let Some(err) = error {
            let tone = ui_style::status::danger(t, t.panel);
            let bg = ui_style::blend(tone, t.panel, if light { 0.10 } else { 0.20 });
            let ink = ui_style::color_math::readable(tone, bg, 4.5);
            return Some(
                div()
                    .w_full()
                    .flex_none()
                    .px(px(14.))
                    .py(px(7.))
                    .bg(rgb(bg))
                    .border_b_1()
                    .border_color(rgba((tone << 8) | 0x44))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .child(ui_style::glyph(Glyph::Info, 14., ink))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(t.details_font_size.max(12.)))
                                    .text_color(rgb(ink))
                                    .child(error_text(err)),
                            ),
                    )
                    .child(
                        div()
                            .id("git-dismiss-error")
                            .size(px(22.))
                            .rounded(px(radii.row))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .child(ui_style::glyph(Glyph::Close, 11., ink))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|s, _, _, cx| {
                                if let Some(g) = s.git.as_mut() {
                                    g.error = None;
                                    cx.notify();
                                }
                            })),
                    )
                    .into_any_element(),
            );
        }

        if let Some(key) = p.notice {
            let tone = ui_style::status::success(t, t.panel);
            let bg = ui_style::blend(tone, t.panel, if light { 0.10 } else { 0.20 });
            let ink = ui_style::color_math::readable(tone, bg, 4.5);
            return Some(
                div()
                    .w_full()
                    .flex_none()
                    .px(px(14.))
                    .py(px(6.))
                    .bg(rgb(bg))
                    .border_b_1()
                    .border_color(rgba((tone << 8) | 0x44))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .child(ui_style::glyph(Glyph::Check, 13., ink))
                            .child(
                                div()
                                    .text_size(px(t.details_font_size.max(12.)))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(ink))
                                    .child(tr(key)),
                            ),
                    )
                    .child(
                        div()
                            .id("git-dismiss-notice")
                            .size(px(20.))
                            .rounded(px(radii.row))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .child(ui_style::glyph(Glyph::Close, 10., ink))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|s, _, _, cx| {
                                if let Some(p) = s.git_panel() {
                                    p.notice = None;
                                    cx.notify();
                                }
                            })),
                    )
                    .into_any_element(),
            );
        }

        None
    }

    fn render_change_row(
        &self,
        item: &Change,
        for_staged: bool,
        row_idx: usize,
        selected: bool,
        busy: bool,
        t: &ThemeSnapshot,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let light = ui_style::color_math::light_surface(t.panel);
        let radii = ui_style::CornerRadii::new(t);
        let (fname, dir) = split_rel_path(&item.name);
        let (_, letter, color, status_tip) = match item.xy[usize::from(!for_staged)] {
            _ if item.status == Status::Conflict => status_meta(Status::Conflict, t),
            b'A' => ("+", "A", status_meta(Status::Staged, t).2, tr("git.new")),
            b'?' => ("+", "U", status_meta(Status::New, t).2, tr("git.untracked")),
            b'M' | b'T' => status_meta(Status::Modified, t),
            b'D' => status_meta(Status::Deleted, t),
            _ => status_meta(item.status, t),
        };
        let badge_bg = ui_style::blend(color, t.panel, if light { 0.14 } else { 0.24 });
        let badge_ink = ui_style::color_math::readable(color, badge_bg, 4.5);

        let name_for_select = item.name.clone();
        let name_for_stage = item.name.clone();
        let name_for_discard = item.name.clone();
        let can_discard = !for_staged && !item.untracked && item.status != Status::Conflict;

        let mut row = div()
            .id((
                if for_staged {
                    "git-staged-row"
                } else {
                    "git-change-row"
                },
                row_idx,
            ))
            .w_full()
            .h_full()
            .px(px(8.))
            .py(px(6.))
            .rounded(px(radii.row))
            .border_1()
            .border_color(if selected {
                rgba((t.accent << 8) | 0x66)
            } else {
                rgba(0)
            })
            .when(selected, |d| {
                d.bg(ui_style::role_surface(
                    t,
                    ui_style::SurfaceRole::FileSelected,
                ))
            })
            .when(!selected, |d| {
                d.hover(|h| {
                    h.bg(ui_style::role_surface(
                        t,
                        ui_style::SurfaceRole::ControlHover,
                    ))
                })
            })
            .flex()
            .items_center()
            .gap(px(7.))
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |s, _, _, cx| {
                s.git_select_file(name_for_select.clone(), for_staged, cx);
            }))
            .child(
                div()
                    .flex_none()
                    .child(ui_icons::file_icon(fname, false, 18.)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .truncate()
                            .text_size(px(t.details_font_size.max(12.5)))
                            .font_weight(if selected {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .child(fname.to_owned()),
                    )
                    .when_some(dir, |d, parent| {
                        d.child(
                            div()
                                .truncate()
                                .text_size(px((t.details_font_size - 1.5).max(10.5)))
                                .text_color(rgb(t.muted))
                                .child(parent.to_owned()),
                        )
                    }),
            );

        // Compact inline row action buttons
        if can_discard {
            row = row.child(row_icon_btn(
                ("git-row-discard", row_idx),
                "",
                Some(Glyph::Undo),
                tr("git.discard").to_owned(),
                true,
                !busy,
                t,
                move |s, cx| s.git_prepare_discard(name_for_discard.clone(), cx),
                cx,
            ));
        }

        if for_staged {
            row = row.child(row_icon_btn(
                ("git-row-unstage", row_idx),
                "−",
                None,
                tr("git.unstage").to_owned(),
                false,
                !busy,
                t,
                move |s, cx| s.git_apply_direct(Write::Unstage(name_for_stage.clone()), cx),
                cx,
            ));
        } else if item.status != Status::Conflict {
            row = row.child(row_icon_btn(
                ("git-row-stage", row_idx),
                "+",
                None,
                tr("git.stage").to_owned(),
                false,
                !busy,
                t,
                move |s, cx| s.git_apply_direct(Write::Stage(name_for_stage.clone()), cx),
                cx,
            ));
        }

        // Semantic status pill
        let tip_str = status_tip.to_owned();
        let tip_theme = t.clone();
        row.child(
            div()
                .id((if for_staged { "git-st-s" } else { "git-st-u" }, row_idx))
                .flex_none()
                .w(px(19.))
                .h(px(19.))
                .rounded(px(5.))
                .bg(rgb(badge_bg))
                .flex()
                .items_center()
                .justify_center()
                .font_family("Consolas")
                .font_weight(FontWeight::BOLD)
                .text_size(px(11.))
                .text_color(rgb(badge_ink))
                .child(letter)
                .tooltip(move |_, cx| {
                    cx.new(|_| ui_style::Hint {
                        text: tip_str.clone(),
                        theme: tip_theme.clone(),
                    })
                    .into()
                }),
        )
    }

    fn render_changes_tab(
        &self,
        repo: &Snapshot,
        p: &Panel,
        busy: bool,
        width: f32,
        t: &ThemeSnapshot,
        cx: &mut Context<Self>,
    ) -> Div {
        let light = ui_style::color_math::light_surface(t.panel);
        let radii = ui_style::CornerRadii::new(t);

        if repo.changes.is_empty() {
            let ok = ui_style::status::success(t, t.panel);
            let ok_bg = ui_style::blend(ok, t.panel, if light { 0.12 } else { 0.20 });
            let ok_ink = ui_style::color_math::readable(ok, ok_bg, 4.5);
            return div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(12.))
                .p(px(28.))
                .child(
                    div()
                        .size(px(54.))
                        .rounded_full()
                        .bg(rgb(ok_bg))
                        .border_1()
                        .border_color(rgba((ok << 8) | 0x44))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(ui_style::glyph(Glyph::Check, 24., ok_ink)),
                )
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(t.font_size + 2.))
                        .child(tr("git.clean")),
                )
                .child(
                    div()
                        .text_size(px(t.details_font_size))
                        .text_color(rgb(t.muted))
                        .child(if repo.upstream.is_empty() {
                            format!("{} · {}", repo.branch_label(), tr("git.no_upstream"))
                        } else {
                            format!(
                                "{} · {} · ↑{} ↓{}",
                                repo.branch_label(),
                                repo.upstream,
                                repo.ahead,
                                repo.behind
                            )
                        }),
                )
                .child(
                    div()
                        .pt(px(6.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(compact_toolbar_btn(
                            self,
                            BASE + 23,
                            "git-clean-history",
                            Glyph::History,
                            Some(tr("git.tab.history")),
                            tr("git.tab.history").to_owned(),
                            true,
                            t,
                            |s, cx| s.git_set_tab(Tab::History, cx),
                            cx,
                        ))
                        .child(compact_toolbar_btn(
                            self,
                            BASE + 24,
                            "git-clean-branches",
                            Glyph::Tag,
                            Some(tr("git.tab.branches")),
                            tr("git.tab.branches").to_owned(),
                            true,
                            t,
                            |s, cx| s.git_set_tab(Tab::Branches, cx),
                            cx,
                        )),
                );
        }

        let staged_count = repo.staged.len();
        let left_w = (width * 0.36).clamp(235., 345.);
        let staged_rows = staged_count + usize::from(staged_count > 0);
        let count = staged_rows + repo.unstaged.len() + usize::from(!repo.unstaged.is_empty());
        let theme = t.clone();
        let list_col = uniform_list(
            "git-changes-list",
            count,
            cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                let t = &theme;
                let radii = ui_style::CornerRadii::new(t);
                let Some(g) = s.git.as_ref() else {
                    return Vec::new();
                };
                let (Some(repo), Some(panel)) = (g.snapshot.as_ref(), g.panel.as_ref()) else {
                    return Vec::new();
                };
                let group_header = |title: &str,
                                    count: usize,
                                    action_id: &'static str,
                                    action_label: &'static str,
                                    enabled: bool,
                                    on_click: Box<dyn Fn(&mut Browser, &mut Context<Browser>)>,
                                    cx: &mut Context<Self>| {
                    div()
                        .w_full()
                        .px(px(6.))
                        .py(px(3.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .text_size(px((t.details_font_size - 0.5).max(11.)))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(t.muted))
                                .child(title.to_owned())
                                .child(
                                    div()
                                        .px(px(5.5))
                                        .rounded_full()
                                        .bg(rgb(ui_style::blend(t.muted, t.panel, 0.16)))
                                        .text_size(px((t.details_font_size - 1.5).max(10.)))
                                        .child(count.to_string()),
                                ),
                        )
                        .child(
                            div()
                                .id(action_id)
                                .px(px(6.))
                                .py(px(2.))
                                .rounded(px(radii.row))
                                .text_size(px((t.details_font_size - 0.5).max(11.)))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(if enabled {
                                    ui_style::color_math::readable(t.accent, t.canvas, 4.2)
                                } else {
                                    t.disabled
                                }))
                                .when(enabled, |d| {
                                    d.cursor_pointer()
                                        .hover(|h| {
                                            h.bg(ui_style::role_surface(
                                                t,
                                                ui_style::SurfaceRole::ControlHover,
                                            ))
                                        })
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                })
                                .child(tr(action_label))
                                .map(|d| {
                                    s.git_control(
                                        d,
                                        BASE + if action_id == "git-unstage-all" {
                                            13
                                        } else {
                                            14
                                        },
                                        tr(action_label),
                                        enabled,
                                        on_click,
                                        cx,
                                    )
                                }),
                        )
                };

                let row_height = (t.details_font_size * 2.6 + 12.).max(44.);
                range
                    .filter_map(|index| {
                        let staged = index < staged_rows;
                        let offset = if staged { index } else { index - staged_rows };
                        let indices = if staged { &repo.staged } else { &repo.unstaged };
                        let row = div()
                            .w_full()
                            .h(px(row_height))
                            .px(px(8.))
                            .flex()
                            .items_center();
                        if offset == 0 {
                            let header = if staged {
                                group_header(
                                    tr("git.group.staged"),
                                    indices.len(),
                                    "git-unstage-all",
                                    "git.unstage_all",
                                    !busy,
                                    Box::new(|b, cx| b.git_apply_direct(Write::UnstageAll, cx)),
                                    cx,
                                )
                            } else {
                                group_header(
                                    tr("git.group.unstaged"),
                                    indices.len(),
                                    "git-stage-all",
                                    "git.stage_all",
                                    !busy && repo.can_stage,
                                    Box::new(|b, cx| b.git_apply_direct(Write::StageAll, cx)),
                                    cx,
                                )
                            };
                            return Some(row.child(header));
                        }
                        let item = repo.changes.get(*indices.get(offset - 1)?)?;
                        let selected = panel
                            .selected
                            .as_ref()
                            .is_some_and(|(name, st)| *st == staged && name == &item.name);
                        Some(
                            row.child(
                                s.render_change_row(item, staged, index, selected, busy, t, cx),
                            ),
                        )
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .flex_1()
        .min_h_0()
        .w_full()
        .track_scroll(p.changes_scroll.clone());

        // Sticky Commit Composer at bottom of Left Pane
        let mut composer = div()
            .w_full()
            .flex_none()
            .p(px(10.))
            .border_t_1()
            .border_color(rgba((t.border << 8) | 0x80))
            .bg(ui_style::surface(t, t.panel))
            .flex()
            .flex_col()
            .gap(px(8.));

        if let Some(editor) = p.message.clone() {
            let can_commit = staged_count > 0 && !busy && !repo.conflicts;
            let commit_fg = t.on_accent;
            let commit_label = if staged_count > 0 {
                format!("{} ({staged_count})", tr("git.commit"))
            } else {
                tr("git.commit").to_owned()
            };
            let editor_submit = editor.clone();
            composer = composer
                .child(div().w_full().min_w_0().child(editor))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px((t.details_font_size - 0.5).max(11.)))
                                .text_color(rgb(t.muted))
                                .child(if staged_count > 0 {
                                    fm_settings::localization::format(
                                        "git.staged_summary",
                                        &[("count", staged_count.to_string())],
                                    )
                                } else {
                                    tr("git.stage_hint").to_owned()
                                }),
                        )
                        .child(
                            div()
                                .id("git-commit-submit")
                                .flex_none()
                                .h(px(30.))
                                .px(px(14.))
                                .rounded(px(radii.control))
                                .bg(rgb(if can_commit {
                                    t.accent
                                } else {
                                    ui_style::blend(t.muted, t.panel, 0.25)
                                }))
                                .text_color(rgb(if can_commit { commit_fg } else { t.muted }))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(px(t.details_font_size.max(12.)))
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(can_commit, |d| {
                                    d.cursor_pointer()
                                        .hover(|h| {
                                            h.bg(rgb(ui_style::blend(0xffffff, t.accent, 0.10)))
                                        })
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                })
                                .child(commit_label)
                                .map(|d| {
                                    self.git_control(
                                        d,
                                        BASE + 7,
                                        tr("git.commit"),
                                        can_commit,
                                        move |s, cx| {
                                            let msg = editor_submit.read(cx).buffer.text.clone();
                                            s.git_request(Write::Commit(msg), cx);
                                        },
                                        cx,
                                    )
                                }),
                        ),
                );
        }

        let left_pane = div()
            .w(px(left_w))
            .flex_none()
            .h_full()
            .min_h_0()
            .border_r_1()
            .border_color(rgba((t.border << 8) | 0x80))
            .bg(ui_style::surface(t, t.canvas))
            .flex()
            .flex_col()
            .child(list_col)
            .child(composer);

        // Right Pane: Instant Live Structured Diff Viewer
        let mut right_pane = self.render_file_diff_pane(repo, p, busy, t, cx);
        // Follow the order of the two visible groups, including both sides
        // of a file with staged and unstaged hunks. No extra Git requests
        // are needed to derive neighbours.
        let total = staged_count + repo.unstaged.len();
        if total > 1 && let Some((name, staged)) = &p.selected {
            let group = if *staged { &repo.staged } else { &repo.unstaged };
            if let Some(index) = group.iter().position(|&i| repo.changes[i].name == *name) {
                let at = index + if *staged { 0 } else { staged_count };
                let mut nav = div().w_full().flex_none().flex().items_center().gap(px(6.))
                    .border_t_1().border_color(rgba((t.border << 8) | 0x80))
                    .px(px(10.)).py(px(6.)).text_size(px(t.details_font_size))
                    .text_color(rgb(t.muted))
                    .child(div().flex_1().min_w_0().truncate().child(tr(if *staged {
                        "git.diff_staged"
                    } else { "git.diff_working" })));
                let wide = width - left_w > t.font_size * 35.;
                for (previous, id, glyph, key, target) in [
                    (true, "git-prev-file", Glyph::Up, "上一个文件", at.checked_sub(1)),
                    (false, "git-next-file", Glyph::Down, "下一个文件", (at + 1 < total).then_some(at + 1)),
                ] {
                    if !previous {
                        nav = nav.child(div().flex_none().whitespace_nowrap()
                            .child(format!("{} / {total}", at + 1)));
                    }
                    let destination = target.map(|next| {
                        let is_staged = next < staged_count;
                        let i = if is_staged { repo.staged[next] } else { repo.unstaged[next - staged_count] };
                        let row = next + 1 + usize::from(!is_staged && staged_count > 0);
                        (repo.changes[i].name.clone(), is_staged, row)
                    });
                    let hint = tr(key);
                    nav = nav.child(compact_toolbar_btn(
                        self, BASE + if previous { 28 } else { 29 }, id, glyph,
                        wide.then_some(hint), hint.to_owned(),
                        !busy && destination.is_some() && p.confirm.is_none(), t,
                        move |s, cx| {
                            let Some((path, staged, row)) = destination.as_ref() else { return };
                            if let Some(panel) = s.git_panel() {
                                panel.changes_scroll.scroll_to_item(*row, ScrollStrategy::Center);
                            }
                            s.git_select_file(path.clone(), *staged, cx);
                        }, cx,
                    ));
                }
                right_pane = right_pane.child(nav);
            }
        }

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .overflow_hidden()
            .child(left_pane)
            .child(right_pane)
    }

    fn render_file_diff_pane(
        &self,
        repo: &Snapshot,
        p: &Panel,
        busy: bool,
        t: &ThemeSnapshot,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut pane = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .min_h_0()
            .bg(ui_style::surface(t, t.panel))
            .flex()
            .flex_col()
            .overflow_hidden();

        let Some((sel_name, sel_staged)) = p.selected.as_ref() else {
            return pane
                .items_center()
                .justify_center()
                .gap(px(8.))
                .text_color(rgb(t.muted))
                .child(ui_style::glyph(Glyph::Document, 26., t.muted))
                .child(tr("git.select_file_hint"));
        };

        let change = repo.changes.iter().find(|c| c.name == *sel_name);
        let (fname, _) = split_rel_path(sel_name);
        let parsed = p.diff_text.as_ref();

        // Diff Header
        let mut header = div()
            .w_full()
            .flex_none()
            .px(px(14.))
            .py(px(9.))
            .border_b_1()
            .border_color(rgba((t.border << 8) | 0x70))
            .bg(ui_style::surface(t, t.raised))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .child(
                        div()
                            .flex_none()
                            .child(ui_icons::file_icon(fname, false, 18.)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(crate::ui_elided_label::label(
                                sel_name.clone(),
                                t.details_font_size.max(12.5),
                                crate::ui_elided_label::Elide::Middle,
                            )),
                    )
                    .when_some(parsed, |d, pd| d.child(stat_pills(pd.adds, pd.dels, t))),
            );

        let mut right_actions = div().flex_none().flex().items_center().gap(px(6.));
        if let Some(c) = change {
            if c.staged && c.unstaged {
                let active_key = if *sel_staged { 2u64 } else { 1u64 };
                let grp = ui_style::ChoiceGroup::new("git-diff-mode", Some(active_key), t)
                    .segmented_track();
                let n1 = sel_name.clone();
                let n2 = sel_name.clone();
                let mk = |key: u64, st: bool, lbl: &str, name: String, cx: &mut Context<Self>| {
                    let item = ui_style::choice_segment_item(
                        t,
                        ui_style::ChoiceCardState {
                            selected: *sel_staged == st,
                            enabled: true,
                        },
                    )
                    .id(("git-diff-toggle", key))
                    .h(px(22.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .text_size(px((t.details_font_size - 0.5).max(11.)))
                    .child(lbl.to_owned())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
                    grp.item(
                        key,
                        self.git_control(
                            item,
                            BASE + 10 + key,
                            lbl,
                            !busy,
                            move |s, cx| s.git_select_file(name.clone(), st, cx),
                            cx,
                        ),
                    )
                };
                right_actions = right_actions.child(
                    grp.finish(
                        div()
                            .flex()
                            .items_center()
                            .p(px(2.))
                            .gap(px(2.))
                            .child(mk(1, false, tr("git.diff_working"), n1, cx))
                            .child(mk(2, true, tr("git.diff_staged"), n2, cx)),
                    ),
                );
            }
            if *sel_staged && c.staged {
                let n = sel_name.clone();
                right_actions = right_actions.child(compact_toolbar_btn(
                    self,
                    BASE + 25,
                    "git-diff-unstage",
                    Glyph::Undo,
                    Some(tr("git.unstage")),
                    tr("git.unstage").to_owned(),
                    !busy,
                    t,
                    move |s, cx| s.git_apply_direct(Write::Unstage(n.clone()), cx),
                    cx,
                ));
            } else if !*sel_staged && c.unstaged && c.status != Status::Conflict {
                let n = sel_name.clone();
                right_actions = right_actions.child(compact_toolbar_btn(
                    self,
                    BASE + 26,
                    "git-diff-stage",
                    Glyph::Add,
                    Some(tr("git.stage")),
                    tr("git.stage").to_owned(),
                    !busy,
                    t,
                    move |s, cx| s.git_apply_direct(Write::Stage(n.clone()), cx),
                    cx,
                ));
            }
        }
        header = header.child(right_actions);
        pane = pane.child(header);

        // Diff Body
        let body = div()
            .id(SharedString::from(format!(
                "git-diff-{sel_staged}-{sel_name}"
            )))
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll();

        if p.diff_loading {
            pane.child(
                body.flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(t.muted))
                    .child(tr("git.busy")),
            )
        } else if let Some(err) = &p.diff_error {
            pane.child(
                body.flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .p(px(24.))
                    .text_color(rgb(t.muted))
                    .child(ui_style::glyph(Glyph::Info, 24., t.muted))
                    .child(error_text(err)),
            )
        } else if let Some(pd) = parsed {
            if pd.lines.is_empty() {
                pane.child(
                    body.flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(6.))
                        .p(px(24.))
                        .text_color(rgb(t.muted))
                        .child(ui_style::glyph(Glyph::Document, 22., t.muted))
                        .child(tr("git.empty_diff")),
                )
            } else {
                pane.child(body.py(px(6.)).child(render_diff_lines(pd, t)))
            }
        } else {
            pane.child(
                body.flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(t.muted))
                    .child(tr("git.empty_diff")),
            )
        }
    }

    fn render_history_tab(
        &self,
        p: &Panel,
        width: f32,
        t: &ThemeSnapshot,
        cx: &mut Context<Self>,
    ) -> Div {
        let light = ui_style::color_math::light_surface(t.panel);
        let radii = ui_style::CornerRadii::new(t);

        if p.commits_loading && p.commits.is_none() {
            return div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(rgb(t.muted))
                .child(tr("git.busy"));
        }

        let commits = p.commits.as_deref().unwrap_or(&[]);
        if commits.is_empty() {
            return div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .text_color(rgb(t.muted))
                .child(ui_style::glyph(Glyph::History, 28., t.muted))
                .child(tr("git.no_commits"));
        }

        let left_w = (width * 0.39).clamp(255., 365.);
        let hash_bg = ui_style::blend(t.accent, t.panel, if light { 0.10 } else { 0.18 });
        let hash_ink = ui_style::color_math::readable(t.accent, hash_bg, 4.5);

        let mut list = div()
            .id("git-history-list")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .p(px(8.))
            .flex()
            .flex_col()
            .gap(px(4.));

        for (idx, commit) in commits.iter().enumerate() {
            let selected = p.selected_commit.as_deref() == Some(commit.oid.as_str());
            let oid = commit.oid.clone();
            let dot_color = if idx == 0 {
                t.accent
            } else {
                ui_style::blend(t.muted, t.panel, 0.55)
            };

            list = list.child(
                div()
                    .id(("git-commit-row", idx))
                    .w_full()
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(radii.row))
                    .border_1()
                    .border_color(if selected {
                        rgba((t.accent << 8) | 0x66)
                    } else {
                        rgba(0)
                    })
                    .when(selected, |d| {
                        d.bg(ui_style::role_surface(
                            t,
                            ui_style::SurfaceRole::FileSelected,
                        ))
                    })
                    .when(!selected, |d| {
                        d.hover(|h| {
                            h.bg(ui_style::role_surface(
                                t,
                                ui_style::SurfaceRole::ControlHover,
                            ))
                        })
                    })
                    .flex()
                    .items_start()
                    .gap(px(9.))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |s, _, _, cx| s.git_select_commit(oid.clone(), cx)))
                    .child(
                        div()
                            .flex_none()
                            .pt(px(5.))
                            .child(div().size(px(8.)).rounded_full().bg(rgb(dot_color))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(t.details_font_size.max(12.5)))
                                    .font_weight(if selected || idx == 0 {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .child(commit.subject.clone()),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .text_size(px((t.details_font_size - 1.).max(10.5)))
                                    .text_color(rgb(t.muted))
                                    .child(
                                        div()
                                            .flex_none()
                                            .px(px(5.))
                                            .py(px(0.5))
                                            .rounded(px(4.))
                                            .bg(rgb(hash_bg))
                                            .font_family("Consolas")
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(hash_ink))
                                            .child(commit.short_oid.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .child(commit.author.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .whitespace_nowrap()
                                            .child(commit.when.clone()),
                                    ),
                            ),
                    ),
            );
        }

        let left_pane = div()
            .w(px(left_w))
            .flex_none()
            .h_full()
            .min_h_0()
            .border_r_1()
            .border_color(rgba((t.border << 8) | 0x80))
            .bg(ui_style::surface(t, t.canvas))
            .flex()
            .flex_col()
            .child(list);

        // Right Pane: Commit Diff
        let selected_meta = p
            .selected_commit
            .as_deref()
            .and_then(|oid| commits.iter().find(|c| c.oid == oid));
        let parsed = p.commit_diff.as_ref();

        let mut right_pane = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .min_h_0()
            .bg(ui_style::surface(t, t.panel))
            .flex()
            .flex_col()
            .overflow_hidden();

        if let Some(c) = selected_meta {
            right_pane = right_pane.child(
                div()
                    .w_full()
                    .flex_none()
                    .px(px(14.))
                    .py(px(10.))
                    .border_b_1()
                    .border_color(rgba((t.border << 8) | 0x70))
                    .bg(ui_style::surface(t, t.raised))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_size(px(t.font_size))
                                    .child(c.subject.clone()),
                            )
                            .when_some(parsed, |d, pd| d.child(stat_pills(pd.adds, pd.dels, t))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_size(px((t.details_font_size - 0.5).max(11.)))
                            .text_color(rgb(t.muted))
                            .child(
                                div()
                                    .font_family("Consolas")
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(hash_ink))
                                    .child(c.short_oid.clone()),
                            )
                            .child(c.author.clone())
                            .child("·")
                            .child(c.when.clone()),
                    ),
            );
        }

        let diff_scroll = div()
            .id(SharedString::from(format!(
                "git-log-{}",
                p.selected_commit.as_deref().unwrap_or_default()
            )))
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll();

        right_pane = if p.commit_diff_loading {
            right_pane.child(
                diff_scroll
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(t.muted))
                    .child(tr("git.busy")),
            )
        } else if let Some(err) = &p.commit_diff_error {
            right_pane.child(
                diff_scroll
                    .flex()
                    .items_center()
                    .justify_center()
                    .p(px(24.))
                    .text_color(rgb(t.muted))
                    .child(error_text(err)),
            )
        } else if let Some(pd) = parsed {
            right_pane.child(diff_scroll.py(px(6.)).child(render_diff_lines(pd, t)))
        } else {
            right_pane.child(
                diff_scroll
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(t.muted))
                    .child(tr("git.empty_diff")),
            )
        };

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .overflow_hidden()
            .child(left_pane)
            .child(right_pane)
    }

    fn render_branches_tab(
        &self,
        repo: &Snapshot,
        p: &Panel,
        busy: bool,
        t: &ThemeSnapshot,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let light = ui_style::color_math::light_surface(t.panel);
        let radii = ui_style::CornerRadii::new(t);
        let ok = ui_style::status::success(t, t.panel);
        let ok_bg = ui_style::blend(ok, t.panel, if light { 0.12 } else { 0.22 });
        let ok_ink = ui_style::color_math::readable(ok, ok_bg, 4.5);

        let mut content = div()
            .w_full()
            .max_w(px(660.))
            .flex()
            .flex_col()
            .gap(px(14.));

        // Create new branch card
        if let Some(editor) = p.new_branch.clone() {
            let editor_submit = editor.clone();
            let create_fg = t.on_accent;
            content = content.child(
                div()
                    .w_full()
                    .p(px(14.))
                    .rounded(px(radii.surface))
                    .bg(ui_style::card_surface(t, t.panel))
                    .border_1()
                    .border_color(rgba((t.border << 8) | 0x80))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(t.details_font_size.max(12.5)))
                            .child(tr("git.new_branch")),
                    )
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(div().flex_1().min_w_0().child(editor))
                            .child(
                                div()
                                    .id("git-create-branch-btn")
                                    .flex_none()
                                    .h(px(32.))
                                    .px(px(14.))
                                    .rounded(px(radii.control))
                                    .bg(rgb(t.accent))
                                    .text_color(rgb(create_fg))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_size(px(t.details_font_size.max(12.)))
                                    .flex()
                                    .items_center()
                                    .gap(px(5.))
                                    .when(!busy, |d| {
                                        d.cursor_pointer()
                                            .hover(|h| {
                                                h.bg(rgb(ui_style::blend(0xffffff, t.accent, 0.10)))
                                            })
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                    })
                                    .child(ui_style::glyph(Glyph::Add, 13., create_fg))
                                    .child(tr("git.create_and_switch"))
                                    .map(|d| {
                                        self.git_control(
                                            d,
                                            BASE + 8,
                                            tr("git.create_and_switch"),
                                            !busy,
                                            move |s, cx| {
                                                let name =
                                                    editor_submit.read(cx).buffer.text.clone();
                                                s.git_request(Write::CreateBranch(name), cx);
                                            },
                                            cx,
                                        )
                                    }),
                            ),
                    ),
            );
        }

        // Local branches card
        let branches = p.branches.as_deref().unwrap_or(&[]);
        let mut branch_card = div()
            .w_full()
            .p(px(14.))
            .rounded(px(radii.surface))
            .bg(ui_style::card_surface(t, t.panel))
            .border_1()
            .border_color(rgba((t.border << 8) | 0x80))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .pb(px(4.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(t.details_font_size.max(12.)))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(t.muted))
                    .child(tr("git.local_branches"))
                    .child(
                        div()
                            .px(px(6.))
                            .rounded_full()
                            .bg(rgb(ui_style::blend(t.muted, t.panel, 0.16)))
                            .text_size(px((t.details_font_size - 1.5).max(10.5)))
                            .child(branches.len().to_string()),
                    ),
            );

        if p.branches_loading && p.branches.is_none() {
            branch_card = branch_card.child(
                div()
                    .py(px(16.))
                    .text_center()
                    .text_color(rgb(t.muted))
                    .child(tr("git.busy")),
            );
        } else if branches.is_empty() {
            branch_card = branch_card.child(
                div()
                    .py(px(16.))
                    .text_center()
                    .text_color(rgb(t.muted))
                    .child(tr("git.no_branches")),
            );
        } else {
            for (idx, branch) in branches.iter().enumerate() {
                let current = !repo.detached() && branch == &repo.branch;
                let target = branch.clone();
                let mut row = div()
                    .id(("git-branch-item", idx))
                    .w_full()
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(radii.row))
                    .border_1()
                    .border_color(if current {
                        rgba((ok << 8) | 0x55)
                    } else {
                        rgba((t.border << 8) | 0x44)
                    })
                    .when(current, |d| d.bg(rgb(ok_bg)))
                    .when(!current, |d| {
                        d.bg(ui_style::surface(t, t.canvas)).hover(|h| {
                            h.bg(ui_style::role_surface(
                                t,
                                ui_style::SurfaceRole::ControlHover,
                            ))
                        })
                    })
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(div().size(px(8.)).rounded_full().bg(rgb(if current {
                                ok
                            } else {
                                t.muted
                            })))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(if current {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .child(branch.clone()),
                            ),
                    );

                row = if current {
                    row.child(
                        div()
                            .flex_none()
                            .px(px(8.))
                            .py(px(2.))
                            .rounded_full()
                            .bg(rgb(ok_bg))
                            .border_1()
                            .border_color(rgba((ok << 8) | 0x55))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .text_size(px((t.details_font_size - 0.5).max(11.)))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(ok_ink))
                            .child(ui_style::glyph(Glyph::Check, 11., ok_ink))
                            .child(tr("git.current_branch")),
                    )
                } else {
                    row.child(
                        div()
                            .id(("git-switch-branch-btn", idx))
                            .flex_none()
                            .h(px(26.))
                            .px(px(10.))
                            .rounded(px(radii.control))
                            .border_1()
                            .border_color(rgba((t.border << 8) | 0x99))
                            .bg(ui_style::surface(t, t.panel))
                            .flex()
                            .items_center()
                            .text_size(px(t.details_font_size.max(12.)))
                            .font_weight(FontWeight::MEDIUM)
                            .when(!busy, |d| {
                                d.cursor_pointer()
                                    .hover(|h| {
                                        h.bg(ui_style::role_surface(
                                            t,
                                            ui_style::SurfaceRole::ControlHover,
                                        ))
                                    })
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                            })
                            .child(tr("git.switch"))
                            .map(|d| {
                                self.git_control(
                                    d,
                                    (1 << 44) + idx as u64,
                                    format!("{} {}", tr("git.switch"), target),
                                    !busy,
                                    move |s, cx| s.git_request(Write::Switch(target.clone()), cx),
                                    cx,
                                )
                            }),
                    )
                };
                branch_card = branch_card.child(row);
            }
        }

        content = content.child(branch_card);

        div()
            .id("git-branches-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .p(px(20.))
            .flex()
            .flex_col()
            .items_center()
            .child(content)
    }

    pub(crate) fn render_git(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.git_open() {
            return None;
        }
        self.prepare_git_editors(cx);
        let t = self.theme.read(cx).clone();
        let g = self.git.as_ref()?;
        let p = g.panel.as_ref()?;
        let busy = g.pending.is_some();
        let repo = g.snapshot.as_deref();
        let error = g.error.as_deref();
        let radii = ui_style::CornerRadii::new(&t);

        let viewport = window.viewport_size();
        let width = (f32::from(viewport.width) - 44.).clamp(320., 1320.);
        let height = (f32::from(viewport.height) - 44.).clamp(320., 900.);

        let header = self.render_git_header(repo, p, busy, width, &t, cx);
        let banner = self.render_git_banners(repo, p, error, busy, &t, cx);

        let body: AnyElement = if let Some(s) = repo {
            match p.tab {
                Tab::Changes => self
                    .render_changes_tab(s, p, busy, width, &t, cx)
                    .into_any_element(),
                Tab::History => self.render_history_tab(p, width, &t, cx).into_any_element(),
                Tab::Branches => self
                    .render_branches_tab(s, p, busy, &t, cx)
                    .into_any_element(),
            }
        } else {
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.))
                .text_color(rgb(t.muted))
                .child(ui_style::glyph(Glyph::Info, 26., t.muted))
                .child(if busy {
                    tr("git.busy").to_owned()
                } else {
                    tr("git.failed").to_owned()
                })
                .child(compact_toolbar_btn(
                    self,
                    BASE + 27,
                    "git-empty-refresh",
                    Glyph::Refresh,
                    Some(tr("git.refresh")),
                    tr("git.refresh").to_owned(),
                    !busy,
                    &t,
                    |s, cx| s.git_job(GitAction::Refresh, cx),
                    cx,
                ))
                .into_any_element()
        };

        let panel = div()
            .id("git-studio-modal")
            .w(px(width))
            .h(px(height))
            .overflow_hidden()
            .flex()
            .flex_col()
            .rounded(px(radii.surface + 2.))
            .bg(ui_style::surface(&t, t.panel))
            .border_1()
            .border_color(rgba((t.border << 8) | 0xcc))
            .shadow(ui_style::elevation::shadows(
                &t,
                ui_style::elevation::Elevation::Modal,
            ))
            .font(ui_style::font(&t))
            .text_size(px(t.font_size))
            .text_color(rgb(t.text))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(header)
            .children(banner)
            .child(body);

        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x00000052))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|s, _, _, cx| {
                        s.dismiss_git(cx);
                        cx.stop_propagation();
                    }),
                )
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .child(panel)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{DiffLine, MAX_DIFF_LINES, parse_diff};
    #[test]
    fn handles_markers_inside_hunks_and_stats_beyond_the_preview() {
        let raw = format!(
            "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -8,1 +9,1 @@\n--- old\n+++ new\n{}diff --git a/y b/y\n--- a/y\n+++ b/y\n@@ -0,0 +1 @@\n+last\n",
            " context\n".repeat(610)
        );
        let d = parse_diff(&raw, false);
        assert_eq!((d.adds, d.dels), (2, 1));
        assert!(d.truncated && d.lines.len() == MAX_DIFF_LINES);
        assert!(matches!(&d.lines[1], DiffLine::Del { old_no:8, text } if text == "-- old"));
        assert!(matches!(&d.lines[2], DiffLine::Add { new_no:9, text } if text == "++ new"));
    }
}
