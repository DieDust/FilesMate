//! Same-name operation choices and the effects of replacing the existing item.
use super::*;
use crate::operation_dialog::{self as dialog, Tone};
use crate::ui_catalog::Glyph;
use fm_platform_windows::accessibility::Role;
use fm_settings::localization::tr;
use std::sync::Arc;

#[derive(Default)]
pub(crate) struct State {
    shown: Option<(u64, usize)>,
    selected: usize,
    remaining: usize,
    apply_to_remaining: bool,
    cancel: Cancel,
    roster_scroll: UniformListScrollHandle,
    comparison: Option<Arc<ConflictComparison>>,
    loading: bool,
    pictures: [Option<Arc<RenderImage>>; 2],
    directory_dates: [Option<u64>; 2],
    text_diff: Option<Arc<crate::conflict_text::Diff>>,
}

impl State {
    pub(crate) fn can_apply_remaining(&self, operation: u64, item: usize) -> bool {
        self.shown == Some((operation, item)) && self.selected == item && self.remaining > 0
    }

    pub(crate) fn viewing_current(&self, item: usize) -> bool {
        self.shown.is_none_or(|(_, current)| current != item) || self.selected == item
    }

    pub(crate) fn clear(&mut self) {
        if self.shown.is_some() {
            *self = Self::default();
        }
    }

    fn details(&self, side: usize, object: Option<ConflictObject>) -> Option<ConflictObject> {
        object.map(|mut object| {
            if let Some(date) = self.directory_dates[side] {
                object.modified_ms = date;
            }
            object
        })
    }
}

impl Drop for State {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

pub(crate) fn isolate_navigation(root: gpui::Div) -> gpui::Div {
    root.capture_action(|_: &NewTab, _, cx| cx.stop_propagation())
        .capture_action(|_: &NewFileWindow, _, cx| cx.stop_propagation())
        .capture_action(|_: &SplitWorkspace, _, cx| cx.stop_propagation())
        .capture_action(|_: &ReopenClosedTab, _, cx| cx.stop_propagation())
        .capture_action(|_: &SleepTab, _, cx| cx.stop_propagation())
        .capture_action(|_: &BackDirectory, _, cx| cx.stop_propagation())
        .capture_action(|_: &ForwardDirectory, _, cx| cx.stop_propagation())
        .capture_action(|_: &ParentDirectory, _, cx| cx.stop_propagation())
        .capture_action(|_: &FocusAddress, _, cx| cx.stop_propagation())
        .capture_action(|_: &PinCurrent, _, cx| cx.stop_propagation())
        .capture_action(|_: &ShiftTabLeft, _, cx| cx.stop_propagation())
        .capture_action(|_: &ShiftTabRight, _, cx| cx.stop_propagation())
        .capture_action(|_: &OpenSettings, _, cx| cx.stop_propagation())
        .capture_action(|_: &CloseTab, _, cx| cx.stop_propagation())
        .capture_action(|_: &NewSearch, _, cx| cx.stop_propagation())
}

impl Browser {
    fn load_conflict_details(
        &mut self,
        conflict: &FileConflict,
        selected: usize,
        cx: &mut Context<Self>,
    ) {
        let expected = (conflict.operation, conflict.item);
        let pair = if selected == conflict.item {
            conflict.candidate()
        } else {
            let Some(candidate) = conflict.roster.iter().find(|pair| pair.item == selected) else {
                return;
            };
            candidate.clone()
        };
        let cached = (selected == conflict.item)
            .then(|| conflict.comparison.clone())
            .flatten();
        // Browsing the comparison list must not reset a choice or carry it to a new prompt.
        let (roster_scroll, remaining, apply_to_remaining) = if self.conflict_card.shown == Some(expected) {
            (
                self.conflict_card.roster_scroll.clone(),
                self.conflict_card.remaining,
                self.conflict_card.apply_to_remaining,
            )
        } else {
            (
                UniformListScrollHandle::new(),
                fm_application::operation_policy::remaining_conflicts(conflict).count(),
                false,
            )
        };
        if let Some(index) = conflict
            .roster
            .iter()
            .position(|pair| pair.item == selected)
        {
            roster_scroll.scroll_to_item(index, ScrollStrategy::Center);
        }
        let cancel = Cancel::default();
        self.conflict_card = State {
            shown: Some(expected),
            selected,
            remaining,
            apply_to_remaining,
            cancel: cancel.clone(),
            roster_scroll,
            comparison: cached.clone(),
            loading: selected != conflict.item,
            pictures: [None, None],
            directory_dates: [None, None],
            text_diff: None,
        };
        let task_cancel = cancel.clone();
        let task = cx.background_executor().spawn(async move {
            let proof = cached.or_else(|| {
                (selected != expected.1)
                    .then(|| {
                        fm_operations::coordinator::preview_conflict(&pair, &task_cancel)
                            .ok()
                            .map(Arc::new)
                    })
                    .flatten()
            });
            let diff = proof.as_deref().and_then(|proof| {
                crate::conflict_text::preview(&pair, proof, &task_cancel).map(Arc::new)
            });
            let extras = proof
                .as_deref()
                .map(|proof| {
                    [(proof.existing, pair.existing), (proof.source, pair.source)].map(
                        |(facts, file)| {
                            if task_cancel.is_cancelled() {
                                return (None, None);
                            }
                            if facts.directory {
                                let modified = fm_platform_windows::resolve(&file, &task_cancel)
                                    .ok()
                                    .filter(|entry| entry.is_dir && entry.modified_ms != 0)
                                    .map(|entry| entry.modified_ms);
                                (modified, None)
                            } else if facts.bytes <= 8 * 1024 * 1024
                                && fm_preview::thumbnails::is_image(&file.path)
                            {
                                (
                                    None,
                                    fm_preview::thumbnails::read(&file, 80, &task_cancel).ok(),
                                )
                            } else {
                                (None, None)
                            }
                        },
                    )
                })
                .unwrap_or_default();
            (proof, diff, extras)
        });
        cx.spawn(async move |browser, cx| {
            let (proof, diff, extras) = task.await;
            if cancel.is_cancelled() {
                return;
            }
            let _ = browser.update(cx, |host, cx| {
                let card = &mut host.conflict_card;
                if card.shown == Some(expected) && card.selected == selected {
                    card.loading = false;
                    card.comparison = proof;
                    card.text_diff = diff;
                    for (index, (date, picture)) in extras.into_iter().enumerate() {
                        card.directory_dates[index] = date;
                        card.pictures[index] = picture.map(preview_window::render_image);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn inspect_conflict(&mut self, expected: (u64, usize), item: usize, cx: &mut Context<Self>) {
        let conflict = self
            .operations
            .read(cx)
            .conflict
            .as_ref()
            .filter(|active| expected == (active.operation, active.item))
            .cloned();
        if let Some(conflict) = conflict
            && self.conflict_card.selected != item
        {
            self.load_conflict_details(&conflict, item, cx);
            cx.notify();
        }
    }

    pub(crate) fn browse_conflict(&mut self, forward: bool, cx: &mut Context<Self>) {
        let conflict = self.operations.read(cx).conflict.as_ref().cloned();
        let Some(conflict) = conflict else { return };
        let Some(index) = conflict
            .roster
            .iter()
            .position(|pair| pair.item == self.conflict_card.selected)
        else {
            return;
        };
        let next = if forward {
            index + 1
        } else {
            index.saturating_sub(1)
        };
        if let Some(pair) = conflict.roster.get(next) {
            self.inspect_conflict((conflict.operation, conflict.item), pair.item, cx);
        }
    }

    pub(crate) fn decide_conflict_card(
        &mut self,
        operation: u64,
        item: usize,
        choice: ConflictChoice,
        cx: &mut Context<Self>,
    ) {
        if choice != ConflictChoice::Cancel && !self.conflict_card.viewing_current(item) {
            return;
        }
        let apply_to_remaining = choice != ConflictChoice::Cancel
            && self.conflict_card.can_apply_remaining(operation, item)
            && self.conflict_card.apply_to_remaining;
        let completed = self.operations.update(cx, |hub, cx| {
            if hub
                .conflict
                .as_ref()
                .is_some_and(|pending| (pending.operation, pending.item) == (operation, item))
            {
                hub.decide(choice, apply_to_remaining, cx);
                hub.conflict.is_none()
            } else {
                false
            }
        });
        if completed {
            self.restore_list_focus = true;
            self.conflict_card.clear();
            cx.notify();
        }
    }

    pub(crate) fn render_conflict_card(
        &mut self,
        window: &Window,
        frame: &semantic::Frame,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (conflict, progress) = {
            let hub = self.operations.read(cx);
            let conflict = hub.conflict.clone()?;
            let progress = hub
                .file_progress
                .as_ref()
                .filter(|progress| {
                    progress.operation == conflict.operation && progress.counters_reliable
                })
                .map(|progress| progress.items);
            (conflict, progress)
        };
        if self.conflict_card.shown != Some((conflict.operation, conflict.item)) {
            self.load_conflict_details(&conflict, conflict.item, cx);
        }
        let theme = self.theme.read(cx).clone();
        let selected = self.conflict_card.selected;
        let viewing_current = selected == conflict.item;
        let pair = conflict
            .roster
            .iter()
            .find(|pair| pair.item == selected)
            .cloned()
            .unwrap_or_else(|| conflict.candidate());
        let comparison = self.conflict_card.comparison.clone();
        let proof = comparison.as_deref();
        let is_directory = proof
            .is_some_and(|view| view.source.directory || view.existing.directory)
            || pair.source_directory
            || pair.existing_directory;
        let width = dialog::width(
            window,
            if is_directory && conflict.roster.len() < 2 {
                670.
            } else {
                755.
            },
        );
        let name = pair
            .existing
            .path
            .file_name()
            .unwrap_or(pair.existing.path.as_os_str())
            .to_string_lossy()
            .into_owned();
        let title = if conflict.roster.len() > 1 {
            fm_settings::localization::format(
                "conflict.count_title",
                &[("count", conflict.roster.len().to_string())],
            )
        } else {
            tr("conflict.single_title").to_owned()
        };
        let heading = div()
            .flex()
            .flex_col()
            .gap(px(7.))
            .child(semantic::element(
                dialog::heading(title.clone(), Glyph::Copy, &theme),
                69729,
                1,
                Role::Label,
                title,
                None,
                None,
                frame,
            ))
            .child(semantic::element(
                div().min_w_0().pl(px(42.)).child({
                    let mut name = dialog::line(
                        "conflicting-name",
                        name.clone(),
                        &theme,
                        ui_elided_label::Elide::Middle,
                    );
                    name = name
                        .text_color(rgb(theme.text))
                        .font_weight(FontWeight::SEMIBOLD);
                    name
                }),
                69730,
                1,
                Role::Label,
                name.clone(),
                None,
                None,
                frame,
            ));
        let generated = proof.is_some_and(|comparison| comparison.generated_source);
        let source_label = if generated {
            tr(if pair.source_directory {
                "新建文件夹"
            } else {
                "新建文件"
            })
        } else {
            tr("conflict.from")
        };
        let source_path = if generated {
            name.clone()
        } else {
            pair.source.path.display().to_string()
        };
        let source = compared_side(
            0,
            source_label,
            source_path,
            self.conflict_card.details(1, proof.map(|c| c.source)),
            pair.source_directory,
            self.conflict_card.pictures[1].clone(),
            &theme,
            frame,
        );
        let existing = compared_side(
            1,
            tr("conflict.at_destination"),
            pair.existing.path.display().to_string(),
            self.conflict_card.details(0, proof.map(|c| c.existing)),
            pair.existing_directory,
            self.conflict_card.pictures[0].clone(),
            &theme,
            frame,
        );
        let compare = div()
            .flex()
            .gap(px(8.))
            .w_full()
            .min_w_0()
            .when(width < 460., |d| d.flex_col())
            .child(existing)
            .child(source);
        let impact = match comparison {
            Some(preview) => replacement_impact(
                name,
                is_directory,
                preview,
                self.conflict_card.text_diff.clone(),
                &theme,
                frame,
            ),
            None => dialog::subtitle(
                tr(if self.conflict_card.loading {
                    "conflict.preparing_comparison"
                } else {
                    "conflict.preview_unavailable"
                }),
                &theme,
            )
            .into_any_element(),
        };
        let body = div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap(px(12.))
            .children(
                progress.and_then(|items| batch_progress(items, conflict.item, &theme, frame)),
            )
            .when(conflict.roster.len() > 1, |body| {
                body.child(conflict_roster(
                    &conflict,
                    selected,
                    self.conflict_card.roster_scroll.clone(),
                    &theme,
                    frame,
                    cx,
                ))
            })
            .child(compare)
            .child(impact);
        let (operation, item) = (conflict.operation, conflict.item);
        let show_batch = self.conflict_card.can_apply_remaining(operation, item);
        let batch = show_batch && self.conflict_card.apply_to_remaining;
        let controls = [
            (
                dialog::CANCEL_CONFLICT,
                tr("取消剩余操作"),
                Tone::Quiet,
                ConflictChoice::Cancel,
            ),
            (
                dialog::SKIP,
                tr(if batch { "conflict.skip_all" } else { "跳过" }),
                Tone::Neutral,
                ConflictChoice::Skip,
            ),
            (
                dialog::KEEP,
                tr(if batch { "conflict.keep_all" } else { "保留两者" }),
                Tone::Neutral,
                ConflictChoice::KeepBoth,
            ),
            (
                dialog::REPLACE,
                tr(if batch { "conflict.replace_all" } else { "conflict.replace" }),
                Tone::Danger,
                ConflictChoice::Replace,
            ),
        ];
        let action_row = if viewing_current {
            dialog::actions().children(controls.into_iter().map(|(action, text, tone, choice)| {
                dialog::button(
                    self,
                    action,
                    text,
                    tone,
                    true,
                    move |host, cx| host.decide_conflict_card(operation, item, choice, cx),
                    frame,
                    cx,
                )
            }))
        } else {
            let active = (conflict.operation, conflict.item);
            dialog::actions()
                .child(dialog::button(
                    self,
                    dialog::CANCEL_CONFLICT,
                    tr("取消剩余操作"),
                    Tone::Quiet,
                    true,
                    move |host, cx| {
                        host.decide_conflict_card(active.0, active.1, ConflictChoice::Cancel, cx)
                    },
                    frame,
                    cx,
                ))
                .child(dialog::button(
                    self,
                    dialog::RETURN_CURRENT,
                    tr("conflict.return_current"),
                    Tone::Neutral,
                    true,
                    move |host, cx| host.inspect_conflict(active, active.1, cx),
                    frame,
                    cx,
                ))
        };
        let options = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(7.))
            .when(show_batch, |row| {
                let label = fm_settings::localization::format(
                    if is_directory { "conflict.all_folders" } else { "conflict.all_files" },
                    &[("count", (self.conflict_card.remaining + 1).to_string())],
                );
                row.child(dialog::checkbox(
                    self,
                    dialog::APPLY_REMAINING,
                    label,
                    batch,
                    move |host, cx| {
                        let card = &mut host.conflict_card;
                        if card.can_apply_remaining(operation, item) {
                            card.apply_to_remaining = !card.apply_to_remaining;
                            cx.notify();
                        }
                    },
                    frame,
                    cx,
                ))
            })
            .child(dialog::subtitle(
                tr(if !viewing_current {
                    "conflict.review_mode"
                } else if is_directory {
                    "conflict.replace_tree_hint"
                } else {
                    "conflict.replace_file_hint"
                }),
                &theme,
            ));
        let footer = div()
            .flex()
            .flex_col()
            .gap(px(7.))
            .child(options)
            .child(action_row);
        Some(dialog::panel(
            "same-name-conflict-card",
            window,
            width,
            &theme,
            heading,
            body,
            footer,
        ))
    }
}

fn conflict_roster(
    conflict: &FileConflict,
    selected: usize,
    scroll: UniformListScrollHandle,
    theme: &ThemeSnapshot,
    frame: &semantic::Frame,
    cx: &mut Context<Browser>,
) -> Div {
    let group = conflict.roster.clone();
    let active = (conflict.operation, conflict.item);
    let total = group.len();
    let row_height = (theme.details_font_size * 1.25 + 11.).ceil().max(26.);
    let visible_height = if total > 3 {
        row_height * 3.3
    } else {
        row_height * total as f32
    };
    let style = theme.clone();
    let frame = frame.clone();
    let host = cx.entity().downgrade();
    let list = uniform_list("operation-conflict-roster", total, move |rows, _, _| {
        rows.map(|index| {
            let pair = &group[index];
            let item = pair.item;
            let highlighted = selected == item;
            let name = pair
                .existing
                .path
                .file_name()
                .unwrap_or(pair.existing.path.as_os_str())
                .to_string_lossy()
                .into_owned();
            let (state_key, state_color) = if active.1 == item {
                ("conflict.current_item", style.accent)
            } else if active.1 > item {
                ("conflict.settled_item", if style.canvas < 0x808080 { 0x8fd6ab } else { 0x0e855c })
            } else {
                ("conflict.pending_item", style.muted)
            };
            let state = tr(state_key);
            let object = tr(if pair.source_directory {
                "文件夹"
            } else {
                "文件"
            });
            let label = format!("{name} · {object} · {state}");
            let browser = host.clone();
            let row = div()
                .id(("operation-conflict-item", item))
                .relative()
                .w_full()
                .min_w_0()
                .h(px(row_height))
                .px(px(9.))
                .flex()
                .items_center()
                .gap(px(7.))
                .cursor_pointer()
                .when(highlighted, |row| {
                    row.bg(rgb(style.selected))
                        .child(
                            div()
                                .absolute()
                                .left(px(0.))
                                .top(px(4.))
                                .bottom(px(4.))
                                .w(px(2.5))
                                .rounded_full()
                                .bg(rgb(style.accent)),
                        )
                })
                .hover(|row| row.bg(rgb(style.hover)))
                .child(div().flex_none().child(crate::ui_icons::bundled_file_icon(
                    &name,
                    pair.source_directory,
                    17.,
                )))
                .child(div().flex_1().min_w_0().child(ui_elided_label::label(
                    name,
                    style.details_font_size,
                    ui_elided_label::Elide::Middle,
                )))
                .child(
                    div()
                        .flex_none()
                        .px(px(6.))
                        .py(px(1.5))
                        .rounded_full()
                        .bg(rgba((state_color << 8) | 0x16))
                        .text_size(px((style.details_font_size - 0.5).max(10.5)))
                        .text_color(rgb(state_color))
                        .child(state),
                )
                .on_click(move |event: &ClickEvent, _, cx| {
                    if !event.is_keyboard() {
                        let _ =
                            browser.update(cx, |host, cx| host.inspect_conflict(active, item, cx));
                    }
                    cx.stop_propagation();
                });
            semantic::element(
                row,
                0x7000_0020_0000 + item as u64,
                1,
                Role::Button,
                label,
                Some(semantic::Route::Button {
                    key: dialog::INSPECT_CANDIDATE,
                    run: std::rc::Rc::new(move |host, cx| host.inspect_conflict(active, item, cx)),
                }),
                None,
                &frame,
            )
            .into_any_element()
        })
        .collect::<Vec<_>>()
    })
    .w_full()
    .h(px(visible_height))
    .track_scroll(scroll);
    div()
        .w_full()
        .h(px(visible_height + 2.))
        .flex_none()
        .min_w_0()
        .overflow_hidden()
        .border_1()
        .border_color(rgb(theme.border))
        .rounded(px(ui_style::Metrics::new(theme).control_radius))
        .child(list)
}

fn compared_side(
    index: u64,
    label: &'static str,
    path: String,
    facts: Option<ConflictObject>,
    directory: bool,
    thumbnail: Option<Arc<RenderImage>>,
    theme: &ThemeSnapshot,
    frame: &semantic::Frame,
) -> Div {
    let is_directory = facts.map_or(directory, |facts| facts.directory);
    let icon = crate::ui_icons::bundled_file_icon(&path, is_directory, 21.);
    let details = facts.map(|facts| {
        let kind = if facts.directory {
            tr("文件夹").to_owned()
        } else {
            columns::format_size(facts.bytes)
        };
        if facts.modified_ms == 0 {
            kind
        } else {
            format!(
                "{kind} · {}",
                columns::format_local_timestamp(facts.modified_ms)
            )
        }
    });
    let is_incoming = index == 0;
    let role_bg = if is_incoming {
        rgba((theme.accent << 8) | 0x18)
    } else {
        rgba((theme.muted << 8) | 0x1a)
    };
    let role_ink = if is_incoming { theme.accent } else { theme.muted };
    let summary = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .size(px(23.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon),
                )
                .child(
                    div()
                        .px(px(7.))
                        .py(px(1.5))
                        .rounded_full()
                        .bg(role_bg)
                        .text_size(px(theme.details_font_size))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(role_ink))
                        .child(label),
                ),
        )
        .child(semantic::element(
            dialog::line(
                ("decision-side-path", index),
                path.clone(),
                theme,
                ui_elided_label::Elide::Directory,
            ),
            69731 + index * 2,
            1,
            Role::Label,
            path,
            None,
            None,
            frame,
        ))
        .when_some(details, |d, details| {
            d.child(semantic::element(
                dialog::line(
                    ("decision-side-facts", index),
                    details.clone(),
                    theme,
                    ui_elided_label::Elide::Tail,
                )
                .font_family("Consolas")
                .text_color(rgb(theme.muted)),
                69732 + index * 2,
                1,
                Role::Label,
                details,
                None,
                None,
                frame,
            ))
        });
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(9.))
        .px(px(11.))
        .py(px(9.))
        .border_1()
        .border_color(rgb(ui_style::blend(theme.border, theme.panel, 0.58)))
        .rounded(px(ui_style::Metrics::new(theme).control_radius.max(8.)))
        .bg(ui_style::surface(theme, theme.canvas))
        .shadow(vec![ui_style::elevation::control(theme)])
        .child(summary)
        .when_some(thumbnail, |side, picture| {
            side.child(
                div()
                    .flex_none()
                    .w(px(68.))
                    .h(px(53.))
                    .overflow_hidden()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(rgb(ui_style::blend(theme.border, theme.panel, 0.62)))
                    .bg(rgb(theme.panel))
                    .child(img(picture).size_full().object_fit(ObjectFit::Contain)),
            )
        })
}

fn batch_progress(
    items: ProgressItems,
    item: usize,
    theme: &ThemeSnapshot,
    frame: &semantic::Frame,
) -> Option<Div> {
    let total = items.total.filter(|total| *total > 1)?;
    let done =
        (items.completed + items.skipped + items.failed + items.cancelled + items.outcome_unknown)
            .min(total);
    let caption = fm_settings::localization::format(
        "conflict.batch_item",
        &[
            ("current", (item + 1).to_string()),
            ("total", total.to_string()),
        ],
    );
    let status = dialog::batch_status(items);
    let row = div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(3.))
        .child(
            div()
                .w_full()
                .whitespace_normal()
                .font_weight(FontWeight::SEMIBOLD)
                .child(caption.clone()),
        )
        .child(dialog::subtitle(status.clone(), theme).w_full());
    let label = format!("{caption} · {status}");
    let bar = div()
        .w_full()
        .h(px(4.))
        .rounded_full()
        .overflow_hidden()
        .bg(rgb(ui_style::blend(theme.border, theme.panel, 0.68)))
        .child(
            div()
                .h_full()
                .w(relative(done as f32 / total as f32))
                .rounded_full()
                .bg(rgb(theme.accent)),
        );
    Some(
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(5.))
            .p(px(8.))
            .rounded(px(ui_style::Metrics::new(theme).control_radius))
            .bg(rgb(theme.canvas))
            .child(semantic::element(
                row,
                69738,
                1,
                Role::Label,
                label,
                None,
                None,
                frame,
            ))
            .child(bar),
    )
}

fn text_changes(
    diff: Arc<crate::conflict_text::Diff>,
    theme: &ThemeSnapshot,
    frame: &semantic::Frame,
) -> Div {
    let summary = fm_settings::localization::format(
        "conflict.text_summary",
        &[
            ("removed", diff.removed.to_string()),
            ("added", diff.added.to_string()),
        ],
    );
    let row_height = (theme.details_font_size * 1.25 + 8.).ceil().max(24.);
    let total_rows = diff.rows.len();
    let height = total_rows.min(8) as f32 * row_height;
    let diff_radius = ui_style::CornerRadii::new(theme).control;
    let inner_diff_radius = (diff_radius - 1.).max(0.);
    let row_theme = theme.clone();
    let row_frame = frame.clone();
    let lines = uniform_list(
        "conflict-aligned-lines",
        total_rows,
        move |visible, _, _| {
            visible
                .map(|index| {
                    let row = &diff.rows[index];
                    let bottom_r = (index + 1 == total_rows && total_rows <= 8)
                        .then_some(inner_diff_radius);
                    div()
                        .w_full()
                        .min_w_0()
                        .h(px(row_height))
                        .flex()
                        .child(diff_cell(
                            &diff,
                            true,
                            index,
                            row.old,
                            row.changed,
                            bottom_r,
                            &row_theme,
                            &row_frame,
                        ))
                        .child(diff_cell(
                            &diff,
                            false,
                            index,
                            row.new,
                            row.changed,
                            bottom_r,
                            &row_theme,
                            &row_frame,
                        ))
                })
                .collect::<Vec<_>>()
        },
    )
    .w_full()
    .h(px(height));
    let header = comparison_header(theme, inner_diff_radius);
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(5.))
        .child(semantic::element(
            dialog::subtitle(summary.clone(), theme),
            69739,
            1,
            Role::Label,
            summary,
            None,
            None,
            frame,
        ))
        .child(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .flex_none()
                .overflow_hidden()
                .border_1()
                .border_color(rgb(theme.border))
                .rounded(px(diff_radius))
                .child(header)
                .child(lines),
        )
}

fn comparison_header(theme: &ThemeSnapshot, top_radius: f32) -> Div {
    div()
        .w_full()
        .min_w_0()
        .flex()
        .rounded_t(px(top_radius))
        .bg(rgb(theme.canvas))
        .border_b_1()
        .border_color(rgb(theme.border))
        .children(
            [
                (true, "conflict.old_version"),
                (false, "conflict.new_version"),
            ]
            .into_iter()
            .map(|(old, label)| {
                div()
                    .flex_1()
                    .min_w_0()
                    .px(px(8.))
                    .py(px(5.))
                    .when(old, |cell| {
                        cell.border_r_1().border_color(rgb(theme.border))
                    })
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr(label))
            }),
        )
}

fn diff_cell(
    diff: &crate::conflict_text::Diff,
    old: bool,
    row: usize,
    line: Option<usize>,
    changed: bool,
    bottom_radius: Option<f32>,
    theme: &ThemeSnapshot,
    frame: &semantic::Frame,
) -> AnyElement {
    let ink = if old { theme.danger } else { theme.accent };
    let cell = div()
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .items_center()
        .gap(px(5.))
        .px(px(6.))
        .overflow_hidden()
        .when_some(bottom_radius, |cell, r| {
            if old { cell.rounded_bl(px(r)) } else { cell.rounded_br(px(r)) }
        })
        .when(old, |cell| {
            cell.border_r_1().border_color(rgb(theme.border))
        });
    let Some(line) = line else {
        return cell.bg(rgb(theme.canvas)).into_any_element();
    };
    let text = diff.line(old, line);
    let number = line + 1;
    let side = tr(if old {
        "conflict.old_version"
    } else {
        "conflict.new_version"
    });
    let label = format!(
        "{side} · {number} · {}",
        text.chars().take(384).collect::<String>()
    );
    let visual = cell
        .when(changed, |cell| {
            cell.bg(rgb(ui_style::blend(ink, theme.panel, 0.065)))
        })
        .child(
            div()
                .w(px(12.))
                .flex_none()
                .text_color(rgb(ink))
                .child(if !changed {
                    ""
                } else if old {
                    "−"
                } else {
                    "+"
                }),
        )
        .child(
            div()
                .w(px(40.))
                .flex_none()
                .text_right()
                .font_family("Consolas")
                .text_color(rgb(theme.muted))
                .text_size(px(theme.details_font_size))
                .child(number.to_string()),
        )
        .child(div().flex_1().min_w_0().child(dialog::line(
            ("conflict-aligned-cell", row * 2 + usize::from(!old)),
            text.to_owned(),
            theme,
            ui_elided_label::Elide::Tail,
        )));
    semantic::element(
        visual,
        0x7000_0010_0000 + (row * 2 + usize::from(!old)) as u64,
        1,
        Role::Label,
        label,
        None,
        None,
        frame,
    )
    .into_any_element()
}

fn replacement_impact(
    root: String,
    directory: bool,
    preview: Arc<ConflictComparison>,
    text_diff: Option<Arc<crate::conflict_text::Diff>>,
    theme: &ThemeSnapshot,
    frame: &semantic::Frame,
) -> AnyElement {
    let caption = div()
        .font_weight(FontWeight::SEMIBOLD)
        .child(tr("conflict.impact"));
    if !directory {
        if let Some(diff) = text_diff {
            return div()
                .flex()
                .flex_col()
                .min_w_0()
                .gap(px(6.))
                .child(caption)
                .child(text_changes(diff, theme, frame))
                .into_any_element();
        }
        let label = match preview.changes.first().map(|change| change.effect) {
            Some(ConflictEffect::Content) => "conflict.file_content_changed",
            Some(ConflictEffect::Timestamp) => "conflict.file_time_changed",
            _ => "conflict.no_differences",
        };
        return div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(caption)
            .child(dialog::subtitle(tr(label), theme))
            .into_any_element();
    }
    let counts = div().flex().flex_wrap().gap(px(6.)).children(
        [
            (tr("conflict.added"), preview.added, theme.accent),
            (tr("conflict.modified"), preview.modified, theme.folder),
            (tr("conflict.removed"), preview.removed, theme.danger),
        ]
        .into_iter()
        .map(|(label, count, color)| {
            div()
                .flex()
                .items_center()
                .gap(px(5.))
                .px(px(7.))
                .py(px(2.))
                .rounded(px(ui_style::Metrics::new(theme).badge_radius))
                .bg(rgb(ui_style::blend(color, theme.panel, 0.11)))
                .text_color(rgb(color))
                .text_size(px(theme.details_font_size))
                .child(label)
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(count.to_string()),
                )
        }),
    );
    let effect = div()
        .flex()
        .flex_col()
        .min_w_0()
        .gap(px(6.))
        .child(caption)
        .child(counts);
    if preview.changes.is_empty() {
        return effect
            .child(dialog::subtitle(tr("conflict.no_differences"), theme))
            .into_any_element();
    }
    let row_height = (theme.details_font_size * 1.25 + 9.).ceil().max(26.);
    let total = preview.changes.len();
    let list_height = (total.min(6) as f32 * row_height + 2.).min(216.);
    let row_theme = theme.clone();
    let row_frame = frame.clone();
    let changes = uniform_list("conflict-replacement-list", total, move |visible, _, _| {
        visible
            .map(|index| {
                let change = &preview.changes[index];
                let (kind, color) = match change.effect {
                    ConflictEffect::Added => (tr("conflict.added"), row_theme.accent),
                    ConflictEffect::Removed => (tr("conflict.removed"), row_theme.danger),
                    ConflictEffect::KindChanged => (tr("conflict.kind_changed"), row_theme.folder),
                    ConflictEffect::Timestamp => (tr("conflict.time_changed"), row_theme.folder),
                    ConflictEffect::Content => (tr("conflict.modified"), row_theme.folder),
                };
                let path = if change.path.as_os_str().is_empty() {
                    root.clone()
                } else {
                    change.path.display().to_string()
                };
                let object = tr(if change.directory {
                    "文件夹"
                } else {
                    "文件"
                });
                let label = format!("{kind} · {object} · {path}");
                let side = |old: bool| {
                    let absent = match change.effect {
                        ConflictEffect::Added => old,
                        ConflictEffect::Removed => !old,
                        _ => false,
                    };
                    let directory = if old && change.effect == ConflictEffect::KindChanged {
                        !change.directory
                    } else {
                        change.directory
                    };
                    let cell = div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .px(px(8.))
                        .when(old, |cell| {
                            cell.border_r_1().border_color(rgb(row_theme.border))
                        });
                    if absent {
                        cell
                    } else {
                        cell.child(
                            div()
                                .flex_none()
                                .child(crate::ui_icons::bundled_file_icon(&path, directory, 15.)),
                        )
                        .child(div().flex_1().min_w_0().child(dialog::line(
                            ("conflict-change-path", index * 2 + usize::from(!old)),
                            path.clone(),
                            &row_theme,
                            ui_elided_label::Elide::Middle,
                        )))
                    }
                };
                let row = div()
                    .w_full()
                    .min_w_0()
                    .h(px(row_height))
                    .flex()
                    .items_center()
                    .when(index % 2 != 0, |d| d.bg(rgb(row_theme.canvas)))
                    .child(side(true))
                    .child(side(false))
                    .child(
                        div()
                            .flex_none()
                            .w(px(80.))
                            .px(px(7.))
                            .text_right()
                            .text_color(rgb(color))
                            .text_size(px(row_theme.details_font_size))
                            .child(kind),
                    );
                semantic::element(
                    row,
                    0x7000_0000_0000 + index as u64,
                    1,
                    Role::Label,
                    label,
                    None,
                    None,
                    &row_frame,
                )
            })
            .collect::<Vec<_>>()
    })
    .w_full()
    .h(px(list_height - 2.));
    let dir_radius = ui_style::CornerRadii::new(theme).control;
    effect
        .child(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .flex_none()
                .overflow_hidden()
                .border_1()
                .border_color(rgb(theme.border))
                .rounded(px(dir_radius))
                .child(comparison_header(theme, (dir_radius - 1.).max(0.)).child(div().w(px(80.)).flex_none()))
                .child(changes),
        )
        .into_any_element()
}
