use super::*;
use crate::{columns::format_size, ui_elided_label};
use codec::Failed;

impl CompressionView {
    fn choose_file(&mut self, index: usize, cx: &mut Context<Self>) {
        self.selected = index;
        self.mode_open = false;
        cx.notify();
    }

    fn action(
        &self,
        id: &'static str,
        label: &'static str,
        tone: dialog::Tone,
        enabled: bool,
        focus: &FocusHandle,
        theme: &ThemeSnapshot,
        run: impl Fn(&mut Self, &mut Context<Self>) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let pointer_focus = focus.clone();
        let pointer = run.clone();
        dialog::button_face(id, label, tone, enabled, theme)
            .track_focus(focus)
            .focus(|style| style.border_color(rgb(theme.focus)))
            .when(enabled, |button| {
                button
                    .on_click(cx.listener(move |view, event: &ClickEvent, window, cx| {
                        if !event.is_keyboard() {
                            window.focus(&pointer_focus);
                            pointer(view, cx);
                        }
                    }))
                    .on_key_down(cx.listener(move |view, event: &KeyDownEvent, _, cx| {
                        if !event.keystroke.modifiers.modified()
                            && matches!(event.keystroke.key.as_str(), "space" | "enter")
                        {
                            if !event.is_held {
                                run(view, cx);
                            }
                            cx.stop_propagation();
                        }
                    }))
            })
    }

    fn file_list(
        &self,
        max_rows: usize,
        theme: &ThemeSnapshot,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let count = self.sources.len();
        let row_height = (theme.font_size + theme.details_font_size + 18.).max(44.);
        let theme_for_rows = theme.clone();
        let list_focus = self.files_focus.clone();
        let rows = uniform_list(
            "compression-files",
            count,
            cx.processor(move |view, range: std::ops::Range<usize>, _, cx| {
                range
                    .map(|index| {
                        let theme = &theme_for_rows;
                        let source = &view.sources[index];
                        let result = &view.results[index];
                        let name = source
                            .path
                            .file_name()
                            .unwrap_or(source.path.as_os_str())
                            .to_string_lossy()
                            .into_owned();
                        let (status, color) = result_label(result, theme);
                        let subtitle = match result.sizes() {
                            Some((before, after)) if after < before => {
                                format!(
                                    "{status} · {} → {}",
                                    format_size(before),
                                    format_size(after)
                                )
                            }
                            _ if index == view.preview_row.unwrap_or(usize::MAX) => {
                                tr("compression.calculating").to_owned()
                            }
                            _ => view.sizes[index].map_or_else(
                                || status.to_owned(),
                                |size| format!("{status} · {}", format_size(size)),
                            ),
                        };
                        let full_path = source.path.display().to_string();
                        let tip_theme = theme.clone();
                        let focus = list_focus.clone();
                        div()
                            .id(("compression-source-row", index))
                            .w_full()
                            .h(px(row_height))
                            .p(px(2.))
                            .child(
                                ui_style::choice_card(
                                    theme,
                                    ui_style::ChoiceCardState {
                                        selected: view.selected == index,
                                        enabled: true,
                                    },
                                )
                                .id(("compression-source-select", index))
                                .w_full()
                                .h_full()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .justify_center()
                                .px(px(7.))
                                .cursor_pointer()
                                .tooltip(move |_, cx| {
                                    cx.new(|_| ui_style::Hint {
                                        text: full_path.clone(),
                                        theme: tip_theme.clone(),
                                    })
                                    .into()
                                })
                                .on_click(cx.listener(move |view, _, window, cx| {
                                    window.focus(&focus);
                                    view.choose_file(index, cx);
                                }))
                                .child(ui_elided_label::label(
                                    name,
                                    theme.font_size,
                                    ui_elided_label::Elide::Middle,
                                ))
                                .child(
                                    div()
                                        .text_size(px(theme.details_font_size))
                                        .text_color(rgb(color))
                                        .truncate()
                                        .child(subtitle),
                                ),
                            )
                    })
                    .collect()
            }),
        )
        .track_scroll(self.list_scroll.clone())
        .flex_none()
        .w_full()
        .h(px(row_height * count.min(max_rows) as f32));
        dialog::section(theme, None)
            .id("compression-files-panel")
            .track_focus(&self.files_focus)
            .on_key_down(cx.listener(|view, event: &KeyDownEvent, _, cx| {
                let count = view.sources.len();
                let next = match event.keystroke.key.as_str() {
                    "up" => view.selected.saturating_sub(1),
                    "down" => (view.selected + 1).min(count - 1),
                    "home" => 0,
                    "end" => count - 1,
                    _ => return,
                };
                view.list_scroll.scroll_to_item(next, ScrollStrategy::Top);
                view.choose_file(next, cx);
                cx.stop_propagation();
            }))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(theme.gap))
                    .child(
                        dialog::section_title(tr("compression.files"), theme.text, theme)
                            .flex_none()
                            .whitespace_nowrap(),
                    )
                    .child(
                        div()
                            .flex_none()
                            .px(px(8.))
                            .py(px(1.5))
                            .rounded_full()
                            .bg(rgba((theme.accent << 8) | 0x16))
                            .font_family("Consolas")
                            .text_size(px(theme.details_font_size))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme.accent))
                            .child(count.to_string()),
                    ),
            )
            .child(rows)
    }

    fn field(
        &self,
        label: &'static str,
        field: &Entity<input::Input>,
        theme: &ThemeSnapshot,
        cx: &App,
    ) -> Div {
        div()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(dialog::subtitle(tr(label), theme))
            .when_else(
                matches!(self.phase, Phase::Editing),
                |row| row.child(field.clone()),
                |row| {
                    row.child(
                        div()
                            .min_h(px(30.))
                            .flex()
                            .items_center()
                            .px(px(7.))
                            .text_color(rgb(theme.muted))
                            .truncate()
                            .child(field.read(cx).buffer.text.clone()),
                    )
                },
            )
    }

    fn choose_mode(&mut self, kind: Kind, value: usize, cx: &mut Context<Self>) {
        self.mode_open = false;
        match kind {
            Kind::Pdf => {
                if let Some(mode) = [
                    PdfMode::Preserve,
                    PdfMode::Profile(PdfProfile::Balanced),
                    PdfMode::Profile(PdfProfile::Small),
                    PdfMode::Custom,
                ]
                .get(value)
                {
                    self.pdf_mode = *mode;
                    self.edited(Kind::Pdf, cx);
                }
            }
            Kind::Png => {
                let previous_effort = self.png_effort;
                if let Some(effort) = [
                    PngEffort::Fast,
                    PngEffort::Balanced,
                    PngEffort::Small,
                    PngEffort::Indexed,
                ]
                .get(value)
                {
                    self.png_effort = *effort;
                }
                if previous_effort != self.png_effort {
                    self.invalidate(Kind::Png, cx);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    fn modes(&self, kind: Kind) -> Option<(&'static str, &'static [&'static str], usize)> {
        match kind {
            Kind::Pdf => Some((
                "compression.mode",
                &[
                    "compression.lossless",
                    "compression.balanced",
                    "compression.small",
                    "compression.custom",
                ],
                match self.pdf_mode {
                    PdfMode::Preserve => 0,
                    PdfMode::Profile(PdfProfile::Balanced) => 1,
                    PdfMode::Profile(PdfProfile::Small) => 2,
                    PdfMode::Custom => 3,
                },
            )),
            Kind::Png => Some((
                "compression.effort",
                &[
                    "compression.fast",
                    "compression.balanced",
                    "compression.small",
                    "compression.png_indexed",
                ],
                match self.png_effort {
                    PngEffort::Fast => 0,
                    PngEffort::Balanced => 1,
                    PngEffort::Small => 2,
                    PngEffort::Indexed => 3,
                },
            )),
            _ => None,
        }
    }

    fn picker(&self, kind: Kind, theme: &ThemeSnapshot, cx: &mut Context<Self>) -> Div {
        let Some((label, items, selected)) = self.modes(kind) else {
            return div();
        };
        let count = items.len();
        let height = ui_style::Metrics::new(theme).control_height.max(32.);
        let corner = ui_style::CornerRadii::new(theme).control;
        let focus_border = ui_style::blend(theme.focus, theme.border, 0.38);
        let editable = matches!(self.phase, Phase::Editing);
        let focus = self.mode_focus.clone();
        let bounds = self.mode_anchor.clone();
        let trigger = div()
            .id("compression-mode-trigger")
            .w_full()
            .h(px(height))
            .px(px(8.))
            .rounded(px(corner))
            .border_1()
            .border_color(rgb(if self.mode_open {
                focus_border
            } else {
                theme.border
            }))
            .bg(rgb(theme.panel))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.))
            .track_focus(&self.mode_focus)
            .focus(|style| style.border_color(rgb(focus_border)))
            .child(div().min_w_0().truncate().child(tr(items[selected])))
            .child(ui_style::glyph(
                Glyph::ChevronDown,
                theme.details_font_size,
                theme.muted,
            ))
            .when(editable, |control| {
                control
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(theme.hover)))
                    .on_click(cx.listener(move |view, event: &ClickEvent, window, cx| {
                        if !event.is_keyboard() {
                            window.focus(&focus);
                            view.mode_open = !view.mode_open;
                            view.mode_selection = selected;
                            cx.notify();
                        }
                    }))
                    .on_key_down(cx.listener(move |view, event: &KeyDownEvent, _, cx| {
                        if event.keystroke.modifiers.modified() {
                            return;
                        }
                        match event.keystroke.key.as_str() {
                            "space" | "enter" if view.mode_open => {
                                view.choose_mode(kind, view.mode_selection, cx)
                            }
                            "space" | "enter" | "down" | "up" if !view.mode_open => {
                                view.mode_open = true;
                                view.mode_selection = selected;
                            }
                            "up" => view.mode_selection = (view.mode_selection + count - 1) % count,
                            "down" => view.mode_selection = (view.mode_selection + 1) % count,
                            _ => return,
                        }
                        cx.stop_propagation();
                        cx.notify();
                    }))
            });
        div()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(dialog::subtitle(tr(label), theme))
            .child(
                div().relative().w_full().child(trigger).child(
                    canvas(
                        move |position, _, _| bounds.set(Some(position)),
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .w_full()
                    .h(px(height)),
                ),
            )
    }

    fn picker_popup(
        &self,
        window: &Window,
        theme: &ThemeSnapshot,
        cx: &mut Context<Self>,
    ) -> Option<Anchored> {
        if !self.mode_open {
            return None;
        }
        let anchor = self.mode_anchor.get()?;
        let kind = self.sources[self.selected].kind?;
        let (_, items, selected) = self.modes(kind)?;
        let bounds = self.mode_anchor.clone();
        let height = ui_style::Metrics::new(theme).control_height.max(32.);
        let corner = ui_style::CornerRadii::new(theme).control;
        let options = div()
            .id("compression-mode-options")
            .w(anchor.size.width)
            .p(px(4.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .rounded(px(corner))
            .border_1()
            .border_color(rgb(theme.border))
            .bg(rgb(theme.panel))
            .shadow(ui_style::elevation::shadows(theme, ui_style::elevation::Elevation::Popover))
            .occlude()
            .on_mouse_down_out(cx.listener({
                let bounds = bounds.clone();
                move |view, event: &MouseDownEvent, _, cx| {
                    if !bounds
                        .get()
                        .is_some_and(|bounds| bounds.contains(&event.position))
                    {
                        view.mode_open = false;
                        cx.notify();
                    }
                }
            }))
            .children(items.iter().enumerate().map(|(index, label)| {
                div()
                    .id(("compression-mode-option", index))
                    .h(px(height))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .rounded(px((corner - 4.).max(3.)))
                    .cursor_pointer()
                    .when(index == self.mode_selection, |row| {
                        row.bg(rgb(theme.selected))
                    })
                    .hover(|style| style.bg(rgb(theme.hover)))
                    .child(tr(label))
                    .when(index == selected, |row| {
                        row.child(ui_style::glyph(Glyph::Check, 13., theme.accent))
                    })
                    .on_click(cx.listener(move |view, _, _, cx| view.choose_mode(kind, index, cx)))
            }));
        let above = window.viewport_size().height - anchor.bottom()
            < px((height + 2.) * items.len() as f32 + 16.)
            && anchor.top() > window.viewport_size().height - anchor.bottom();
        let (corner, position) = if above {
            (
                Corner::BottomLeft,
                point(anchor.left(), anchor.top() - px(4.)),
            )
        } else {
            (
                Corner::TopLeft,
                point(anchor.left(), anchor.bottom() + px(4.)),
            )
        };
        // Window prompts are painted after the main window's deferred layers.
        // Paint the picker after the prompt card, in the prompt's own root.
        Some(
            anchored()
                .anchor(corner)
                .position(position)
                .snap_to_window_with_margin(px(8.))
                .child(options),
        )
    }

    fn parameters(&self, theme: &ThemeSnapshot, cx: &mut Context<Self>) -> Div {
        let Some(kind) = self.sources[self.selected].kind else {
            return dialog::section(theme, None)
                .child(dialog::subtitle(tr("compression.unsupported"), theme));
        };
        let title = format(
            "compression.format_parameters",
            &[("format", kind.label().to_owned())],
        );
        let heading =
            dialog::section(theme, None).child(dialog::section_title(title, theme.text, theme));
        let options = heading.when(self.modes(kind).is_some(), |panel| {
            panel.child(self.picker(kind, theme, cx))
        });
        let fields = match kind {
            Kind::Pdf if self.pdf_mode == PdfMode::Custom => Some(&self.pdf),
            Kind::Jpeg => Some(&self.jpeg),
            Kind::Webp => Some(&self.webp),
            _ => None,
        };
        let note = match kind {
            Kind::Pdf => match self.pdf_mode {
                PdfMode::Preserve => "compression.pdf_keep",
                PdfMode::Profile(PdfProfile::Balanced) => "compression.pdf_screen_balanced",
                PdfMode::Profile(PdfProfile::Small) => "compression.pdf_screen_small",
                PdfMode::Custom => "compression.pdf_images",
            },
            Kind::Png if self.png_effort == PngEffort::Indexed => "compression.png_indexed_detail",
            Kind::Png => "compression.png_detail",
            Kind::Jpeg => "compression.jpeg_dimensions",
            Kind::Webp => "compression.webp_detail",
        };
        options
            .when_some(fields, |panel, fields| {
                panel
                    .child(self.field("compression.quality", &fields.quality, theme, cx))
                    .child(self.field("compression.edge", &fields.edge, theme, cx))
            })
            .child(dialog::subtitle(tr(note), theme))
            .when(self.settings(kind, cx).is_none(), |panel| {
                panel.child(
                    dialog::subtitle(tr("compression.parameter_error"), theme)
                        .text_color(rgb(theme.danger)),
                )
            })
    }

    fn preview_size(&self, theme: &ThemeSnapshot) -> Div {
        let finished = matches!(self.phase, Phase::Finished);
        let mut before = 0u64;
        let mut after = 0u64;
        let mut counted = false;
        let mut saved = 0;
        let mut failed = 0;
        let mut skipped = 0;
        let mut pending = 0;
        let mut supported = 0;
        for (index, result) in self.results.iter().enumerate() {
            match result {
                FileResult::Saved { .. } => saved += 1,
                FileResult::Unchanged { .. }
                | FileResult::Unsupported
                | FileResult::Error(Failed::UnsupportedVariant) => skipped += 1,
                FileResult::Error(_) => failed += 1,
                FileResult::Pending => pending += 1,
                FileResult::Preview(_) if finished => pending += 1,
                FileResult::Preview(_) => {}
            }
            if self.sources[index].kind.is_none() {
                continue;
            }
            supported += 1;
            let sizes = if finished {
                matches!(result, FileResult::Saved { .. })
                    .then(|| result.sizes())
                    .flatten()
            } else {
                // Treat pending and failed items as their original size in the batch projection.
                result
                    .sizes()
                    .or_else(|| self.sizes[index].map(|size| (size, size)))
            };
            if let Some((original, output)) = sizes {
                counted = true;
                before = before.saturating_add(original);
                after = after.saturating_add(output);
            }
        }
        let done = supported - pending;
        let savings = before.saturating_sub(after);
        let summary = dialog::section(theme, Some(theme.accent))
            .child(dialog::section_title(
                tr(if finished {
                    "compression.results"
                } else {
                    "compression.preview"
                }),
                theme.accent,
                theme,
            ))
            .child(size_line(
                "compression.before",
                counted.then_some(before),
                theme.text,
                theme,
            ))
            .child(div().border_t_1().border_color(rgb(ui_style::blend(
                theme.accent,
                theme.border,
                0.2,
            ))))
            .child(size_line(
                if finished {
                    "compression.after"
                } else {
                    "compression.estimated"
                },
                (counted && (finished || done > 0)).then_some(after),
                theme.accent,
                theme,
            ))
            .when(savings > 0 && before > 0, |panel| {
                let ratio = (after as f32 / before as f32).clamp(0., 1.);
                panel
                    .child(
                        div()
                            .w_full()
                            .h(px(6.))
                            .rounded_full()
                            .overflow_hidden()
                            .bg(rgba((theme.border << 8) | 0x70))
                            .child(
                                div()
                                    .h_full()
                                    .w(relative(ratio))
                                    .rounded_full()
                                    .bg(rgb(theme.accent)),
                            ),
                    )
                    .child(
                        div()
                            .px(px(9.))
                            .py(px(3.))
                            .rounded_full()
                            .bg(rgba((theme.accent << 8) | 0x14))
                            .border_1()
                            .border_color(rgba((theme.accent << 8) | 0x2a))
                            .font_family("Consolas")
                            .text_size(px(theme.details_font_size))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme.accent))
                            .child(format(
                                "compression.savings",
                                &[
                                    ("bytes", format_size(savings)),
                                    (
                                        "percent",
                                        format!("{:.1}", 100. * savings as f64 / before as f64),
                                    ),
                                ],
                            )),
                    )
            })
            .when_some(self.results[self.selected].pdf(), |panel, stats| {
                let note = if stats.ghostscript {
                    tr("compression.pdf_ghostscript").to_owned()
                } else if stats.images == 0 {
                    tr("compression.pdf_no_images").to_owned()
                } else {
                    format(
                        "compression.pdf_image_count",
                        &[
                            ("changed", stats.changed.to_string()),
                            ("total", stats.images.to_string()),
                        ],
                    )
                };
                panel.child(dialog::subtitle(note, theme))
            });
        match self.phase {
            Phase::Editing => summary.child(dialog::subtitle(
                format(
                    "compression.preview_progress",
                    &[("done", done.to_string()), ("total", supported.to_string())],
                ),
                theme,
            )),
            Phase::Working { done, total } => summary.child(dialog::subtitle(
                format(
                    "compression.saving_progress",
                    &[("done", done.to_string()), ("total", total.to_string())],
                ),
                theme,
            )),
            Phase::Finished => summary
                .child(dialog::subtitle(
                    format(
                        "compression.summary",
                        &[
                            ("saved", saved.to_string()),
                            ("skipped", skipped.to_string()),
                            ("failed", failed.to_string()),
                        ],
                    ),
                    theme,
                ))
                .when(pending > 0, |pane| {
                    pane.child(dialog::subtitle(
                        format("compression.remaining", &[("count", pending.to_string())]),
                        theme,
                    ))
                }),
        }
    }

    fn destination_panel(&self, theme: &ThemeSnapshot, cx: &mut Context<Self>) -> Div {
        let result = &self.results[self.selected];
        if let Phase::Finished = self.phase {
            let section = dialog::section(theme, None);
            return match result {
                FileResult::Saved { path, .. } => section
                    .child(dialog::section_title(
                        tr("compression.destination"),
                        theme.text,
                        theme,
                    ))
                    .child(dialog::line(
                        "compression-saved-path",
                        path.display().to_string(),
                        theme,
                        ui_elided_label::Elide::Middle,
                    )),
                FileResult::Error(error) => section.child(
                    dialog::subtitle(tr(error_label(*error)), theme).text_color(rgb(theme.danger)),
                ),
                _ => {
                    let (label, _) = result_label(result, theme);
                    section.child(dialog::subtitle(label, theme))
                }
            };
        }
        let label = if self.sources.len() > 1 {
            "compression.destination_folder"
        } else {
            "compression.destination"
        };
        let destination = if matches!(self.phase, Phase::Editing) {
            div()
                .child(div().flex_1().min_w_0().child(self.destination.clone()))
                .child(div().flex_none().child(self.action(
                    "compression-directory",
                    tr("compression.choose_folder"),
                    dialog::Tone::Neutral,
                    !self.choosing_directory,
                    &self.directory_focus,
                    theme,
                    Self::choose_directory,
                    cx,
                )))
        } else {
            div().child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(theme.muted))
                    .child(self.destination.read(cx).buffer.text.clone()),
            )
        };
        dialog::section(theme, None)
            .child(dialog::subtitle(tr(label), theme))
            .child(
                destination
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(theme.gap)),
            )
            .when(self.destination_error, |panel| {
                panel.child(
                    dialog::subtitle(
                        tr(if self.sources.len() > 1 {
                            "compression.folder_error"
                        } else {
                            "compression.destination_error"
                        }),
                        theme,
                    )
                    .text_color(rgb(theme.danger)),
                )
            })
            .when(matches!(result, FileResult::Error(_)), |panel| {
                let FileResult::Error(error) = result else {
                    return panel;
                };
                let color = if *error == Failed::UnsupportedVariant {
                    theme.muted
                } else {
                    theme.danger
                };
                panel.child(dialog::subtitle(tr(error_label(*error)), theme).text_color(rgb(color)))
            })
    }

    fn cycle_focus(&mut self, reverse: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.mode_open = false;
        let mut order = vec![self.files_focus.clone()];
        if matches!(self.phase, Phase::Editing) {
            let kind = self.sources[self.selected].kind;
            if let Some(kind) = kind {
                if self.modes(kind).is_some() {
                    order.push(self.mode_focus.clone());
                }
                let fields = match kind {
                    Kind::Pdf if self.pdf_mode == PdfMode::Custom => Some(&self.pdf),
                    Kind::Jpeg => Some(&self.jpeg),
                    Kind::Webp => Some(&self.webp),
                    _ => None,
                };
                if let Some(fields) = fields {
                    order.extend([
                        fields.quality.read(cx).focus.clone(),
                        fields.edge.read(cx).focus.clone(),
                    ]);
                }
            }
            order.push(self.destination.read(cx).focus.clone());
            order.push(self.directory_focus.clone());
        }
        if !matches!(self.phase, Phase::Finished) || self.can_resume() {
            order.push(self.secondary_focus.clone());
        }
        if matches!(self.phase, Phase::Finished) && self.has_saved_copies() {
            order.push(self.copy_focus.clone());
        }
        if self.can_save(cx) || matches!(self.phase, Phase::Finished) {
            order.push(self.primary_focus.clone());
        }
        let active = order.iter().position(|handle| handle.is_focused(window));
        let next = active.map_or(if reverse { order.len() - 1 } else { 0 }, |index| {
            if reverse {
                (index + order.len() - 1) % order.len()
            } else {
                (index + 1) % order.len()
            }
        });
        window.focus(&order[next]);
        cx.notify();
    }

    fn copy_saved(&mut self, cx: &mut Context<Self>) {
        let paths = self
            .results
            .iter()
            .filter_map(|result| match result {
                FileResult::Saved { path, .. } => Some(path.to_string_lossy()),
                _ => None,
            })
            .collect::<Vec<_>>();
        if !paths.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(paths.join("\r\n")));
        }
    }
}

impl Render for CompressionView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.focus_pending) {
            window.focus(&self.focus);
        }
        let theme = self.theme.read(cx).clone();
        let width = dialog::width(window, 940.);
        let gap = px(theme.gap);
        let wide = width >= 770.;
        let side_by_side = width >= 510.;
        let finished = matches!(self.phase, Phase::Finished);
        let working = matches!(self.phase, Phase::Working { .. });
        let files = self.file_list(if wide { 7 } else { 4 }, &theme, cx);
        let settings_width = if side_by_side { 234. } else { width - 32. };
        let parameters = self.parameters(&theme, cx);
        let settings_and_files = div()
            .flex()
            .min_w_0()
            .gap(gap)
            .when(!side_by_side, |row| row.flex_col())
            .when(side_by_side, |row| row.items_start())
            .child(files.when(side_by_side, |list| list.flex_1()))
            .when(!finished, |row| {
                row.child(
                    parameters.when(side_by_side, |pane| pane.w(px(settings_width)).flex_none()),
                )
            });
        let summary = self.preview_size(&theme);
        let output = self.destination_panel(&theme, cx);
        let columns = div()
            .w_full()
            .min_w_0()
            .flex()
            .gap(gap)
            .when(!wide, |body| body.flex_col())
            .when(wide, |body| body.items_start())
            .child(settings_and_files.when(wide, |left| left.flex_1()))
            .child(summary.when(wide, |right| right.w(px(230.)).flex_none()));
        let body = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(gap)
            .child(columns)
            .child(output);
        let mut actions = dialog::actions();
        if finished {
            if self.can_resume() {
                actions = actions.child(self.action(
                    "compression-return",
                    tr("compression.back"),
                    dialog::Tone::Neutral,
                    true,
                    &self.secondary_focus,
                    &theme,
                    Self::resume,
                    cx,
                ));
            }
            if self.has_saved_copies() {
                actions = actions.child(self.action(
                    "compression-copy",
                    tr(if self.sources.len() > 1 {
                        "compression.copy_paths"
                    } else {
                        "compression.copy_path"
                    }),
                    dialog::Tone::Neutral,
                    true,
                    &self.copy_focus,
                    &theme,
                    Self::copy_saved,
                    cx,
                ));
            }
            actions = actions.child(self.action(
                "compression-close",
                tr("compression.done"),
                dialog::Tone::Primary,
                true,
                &self.primary_focus,
                &theme,
                Self::cancel_or_close,
                cx,
            ));
        } else {
            actions = actions
                .child(self.action(
                    "compression-cancel",
                    tr(if working {
                        "compression.stop"
                    } else {
                        "compression.cancel"
                    }),
                    dialog::Tone::Neutral,
                    !working || !self.cancel.is_cancelled(),
                    &self.secondary_focus,
                    &theme,
                    Self::cancel_or_close,
                    cx,
                ))
                .child(self.action(
                    "compression-save",
                    tr("compression.save_copy"),
                    dialog::Tone::Primary,
                    self.can_save(cx),
                    &self.primary_focus,
                    &theme,
                    Self::submit,
                    cx,
                ));
        }
        let popup = self.picker_popup(window, &theme, cx);
        let panel = dialog::panel(
            "compression-panel",
            window,
            width,
            &theme,
            dialog::heading(
                tr(if finished {
                    "compression.results"
                } else {
                    "compression.title"
                }),
                Glyph::Files,
                &theme,
            ),
            body,
            actions,
        );
        div()
            .id("compression-overlay")
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .bg(rgba(0x0000005c))
            .track_focus(&self.focus)
            .key_context(KEY_CONTEXT)
            .on_action(cx.listener(|view, _: &DismissCompression, _, cx| {
                view.cancel_or_close(cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|view, _: &NextCompressionField, window, cx| {
                view.cycle_focus(false, window, cx);
                cx.stop_propagation();
            }))
            .on_action(
                cx.listener(|view, _: &PreviousCompressionField, window, cx| {
                    view.cycle_focus(true, window, cx);
                    cx.stop_propagation();
                }),
            )
            .child(panel)
            .when_some(popup, |overlay, popup| overlay.child(popup))
    }
}

fn size_line(label: &'static str, bytes: Option<u64>, color: u32, theme: &ThemeSnapshot) -> Div {
    div()
        .w_full()
        .min_w_0()
        .flex()
        .justify_between()
        .items_center()
        .gap(px(6.))
        .child(
            div()
                .flex_none()
                .whitespace_nowrap()
                .text_size(px(theme.details_font_size))
                .text_color(rgb(theme.muted))
                .child(tr(label)),
        )
        .child(
            div()
                .flex_none()
                .whitespace_nowrap()
                .font_family("Consolas")
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(color))
                .child(bytes.map_or_else(|| "—".into(), format_size)),
        )
}

fn result_label(result: &FileResult, theme: &ThemeSnapshot) -> (&'static str, u32) {
    match result {
        FileResult::Pending => (tr("compression.pending"), theme.muted),
        FileResult::Unsupported => (tr("compression.unsupported"), theme.muted),
        FileResult::Preview(_) => (tr("compression.measured"), theme.accent),
        FileResult::Unchanged { .. } => (tr("compression.no_savings"), theme.muted),
        FileResult::Saved { .. } => (tr("compression.saved_item"), theme.accent),
        FileResult::Error(Failed::UnsupportedVariant) => {
            (tr("compression.skipped_item"), theme.muted)
        }
        FileResult::Error(_) => (tr("compression.failed_item"), theme.danger),
    }
}

fn error_label(error: Failed) -> &'static str {
    match error {
        Failed::Size => "compression.budget",
        Failed::DecodeBudget => "compression.image_budget",
        Failed::UnsupportedVariant => "compression.variant",
        Failed::Invalid => "compression.failed",
        Failed::Destination => "compression.destination_error",
        Failed::Exists => "compression.file_exists",
        Failed::SourceChanged => "compression.source_changed",
        Failed::Temporary => "compression.temporary",
        Failed::Cancelled => "compression.cancel",
    }
}
