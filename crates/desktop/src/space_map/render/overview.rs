//! A file-by-file treemap is unreadable when each file gets only a pixel
//! or two. Offer type drill-downs while keeping the original list intact.
use super::*;

impl Analyzer {
    pub(super) fn show_list_row(&mut self, i: usize, cx: &mut Context<Self>) {
        let cw = self
            .region
            .map(|sz| (f32::from(sz.width) - layout::HORIZONTAL_PADDING).max(60.))
            .unwrap_or(600.);
        let (_, narrow) = layout::effective_arrangement(
            self.layout.kind,
            cw,
            self.theme.read(cx).font_size,
            self.compact_list,
        );
        if narrow {
            self.compact_list = true;
        } else if self.layout.kind == Arrangement::Map {
            self.use_layout(
                Layout {
                    kind: Arrangement::Side,
                    ..self.layout
                },
                cx,
            );
        }
        self.scroll.scroll_to_item_strict(i, ScrollStrategy::Top);
        cx.notify();
    }

    pub(super) fn open_slice(&mut self, i: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some(part) = self.rows.as_ref().and_then(|rows| rows.overview.get(i)) else {
            return;
        };
        w.focus(&self.focus);
        let extension = part.kind.clone();
        if self.scope.mode == Mode::Types && self.scope.extension == extension {
            // The drill-down already shows this type. Never interpret a
            // chart index as the ID of a file to open or recycle.
            self.hovered = None;
            self.peek = None;
            self.nested = None;
            let row = self
                .selected
                .filter(|&row| {
                    self.rows
                        .as_ref()
                        .is_some_and(|rows| rows.id(row).is_some())
                })
                .unwrap_or(0);
            self.selected = Some(row);
            self.show_list_row(row, cx);
        } else {
            self.query(
                Scope {
                    mode: Mode::Types,
                    extension,
                    ..self.scope.clone()
                },
                cx,
            );
        }
    }

    pub(super) fn type_map(
        &self,
        tree: &Tree,
        rows: &Rows,
        size: [f32; 2],
        t: &ThemeSnapshot,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let epoch = self.epoch;
        let [width, height] = size;
        let font = t.font_size;
        let small = t.details_font_size;
        let heading_h = (small * 1.6 + 12.).ceil();
        let with_header = height >= heading_h + font * 5. && width >= small * 12.;
        let map_w = (width - 12.).max(1.);
        let map_h = (height - 12. - if with_header { heading_h } else { 0. }).max(1.);
        let light = ui_style::color_math::light_surface(t.panel);
        let mut card = edge(t).size_full().flex().flex_col().p(px(5.));
        if with_header {
            let header_ink = ui_style::color_math::readable(t.accent, t.panel, 4.5);
            let label = tr("space.type_overview");
            let tip_theme = t.clone();
            card = card.child(
                strip()
                    .id("space-types-overview")
                    .w_full()
                    .h(px(heading_h))
                    .flex_none()
                    .px(px(7.))
                    .rounded(px(5.))
                    .cursor_pointer()
                    .text_size(px(small))
                    .text_color(rgb(t.muted))
                    .hover(|d| d.bg(rgba((t.accent << 8) | 0x15)))
                    .child(ui_style::glyph(Glyph::Tag, small + 2., header_ink))
                    .child(elided(label.into(), t, small, false).flex_1())
                    .when(map_w >= small * 25., |d| {
                        d.child(
                            div()
                                .flex_none()
                                .whitespace_nowrap()
                                .text_color(rgb(header_ink))
                                .font_weight(FontWeight::MEDIUM)
                                .child(tr("space.all_types")),
                        )
                    })
                    .child(ui_style::glyph(Glyph::ChevronRight, 11., header_ink))
                    .tooltip(move |_, cx| {
                        cx.new(|_| ui_style::Hint {
                            text: tr("space.type_overview_tip").into(),
                            theme: tip_theme.clone(),
                        })
                        .into()
                    })
                    .on_click(cx.listener(move |s, _, w, cx| {
                        if s.epoch == epoch && s.drag.is_none() {
                            w.focus(&s.focus);
                            s.act(Act::Mode(Mode::Types), w, cx);
                        }
                    })),
            );
        }
        let mut stage = div()
            .relative()
            .min_w_0()
            .min_h_0()
            .flex_1()
            .w_full()
            .overflow_hidden();
        let weights = rows
            .overview
            .iter()
            .map(|part| part.bytes)
            .collect::<Vec<_>>();
        let boxes = view::partition(&weights, (map_w / map_h).clamp(0.05, 20.));
        let selected = self.selected.and_then(|i| rows.slice_for(tree, i));
        let hovered = self.hovered.and_then(|i| rows.slice_for(tree, i));
        let scale = self.layout.scale as f32 / 100.;
        let small = (small * scale).max(9.);
        let title = (font * scale + 1.).max(11.);
        for (i, (part, rect)) in rows.overview.iter().zip(boxes).enumerate() {
            let ink = part
                .kind
                .as_deref()
                .map_or(t.muted, |kind| tint(view::extension_color(kind), t));
            let picked = selected == Some(i);
            let single = rows.overview.len() == 1;
            let strength = if single {
                if picked { 0.085 } else { 0.055 }
            } else if picked {
                0.30
            } else if hovered == Some(i) {
                0.22
            } else {
                0.16
            };
            let bg = ui_style::blend(ink, t.panel, strength + if light { 0. } else { 0.065 });
            let over_bg = ui_style::blend(ink, bg, if single { 0.025 } else { 0.075 });
            let fg = ui_style::color_math::readable(t.text, bg, 5.2);
            let secondary = ui_style::color_math::readable(t.muted, bg, 4.6);
            let gap = (self.layout.gap as f32 * 0.55)
                .min(rect.w * map_w * 0.1)
                .min(rect.h * map_h * 0.1);
            let cell_w = rect.w * map_w - 2. * gap;
            let cell_h = rect.h * map_h - 2. * gap;
            let pad = (cell_w * 0.076).min(15.);
            let room = cell_w - 2. * pad - 4.;
            let label = part.label();
            let count = format!(
                "{} {}",
                tr("文件数"),
                format_count_commas(part.files.into())
            );
            let share = percent(part.bytes, rows.total);
            let amount = format_size(part.bytes);
            let action = if part.kind.is_none() {
                tr("space.all_types")
            } else if self.scope.extension.is_some() && picked {
                tr("space.show_selection")
            } else if self.scope.extension.is_some() {
                tr("space.show_largest")
            } else {
                tr("space.show_files")
            };
            let example = if single && room >= title * 11. && cell_h >= title.max(small) * 20. {
                let row = self.selected.filter(|_| picked).unwrap_or(0);
                rows.id(row).map(|node| (row, node, tree.path(node)))
            } else {
                None
            };
            let tip = if let Some((_, _, path)) = &example {
                format!(
                    "{label}\n{amount} · {share} · {count}\n{}\n{action}",
                    path.display()
                )
            } else {
                format!("{label}\n{amount} · {share} · {count}\n{action}")
            };
            let tip_theme = t.clone();
            let cell_id = if single {
                self.selected.map_or(0, |x| x + 1)
            } else {
                i
            };
            let mut cell = div()
                .id(("space-type-slice", cell_id))
                .size_full()
                .overflow_hidden()
                .rounded(px(map_radius(t, self.layout.gap, cell_w, cell_h)))
                .bg(ui_style::card_surface(t, bg))
                .border_color(if picked {
                    rgb(t.accent).into()
                } else {
                    rgba((ink << 8) | 0x4a)
                })
                .when(picked, |d| d.border_2())
                .when(!picked, |d| d.border_1())
                .cursor_pointer()
                .flex()
                .flex_col()
                .justify_center()
                .px(px(pad))
                .text_color(rgb(fg))
                .whitespace_nowrap()
                .hover(|d| {
                    d.bg(ui_style::card_surface(t, over_bg))
                        .border_color(rgb(ink))
                })
                .when(
                    self.drag.is_none() && !self.settings_open && !self.switcher_open,
                    |d| {
                        d.tooltip(move |_, cx| {
                            cx.new(|_| ui_style::Hint {
                                text: tip.clone(),
                                theme: tip_theme.clone(),
                            })
                            .into()
                        })
                    },
                )
                .on_click(cx.listener(move |s, _, w, cx| {
                    cx.stop_propagation();
                    if s.epoch == epoch && s.drag.is_none() {
                        s.open_slice(i, w, cx);
                    }
                }));
            let want_detail = cell_h >= title * 1.65 + small * 1.7 + 8.;
            let roomy = cell_h >= title * 1.65 + small * 3.4 + 12.;
            if room >= small * 2.5 && cell_h >= title * 1.6 + 4. {
                let metrics =
                    single && room >= title.max(small) * 30. && cell_h >= title.max(small) * 22.;
                let header_size = if metrics { title * 1.30 } else { title };
                let mut row = strip()
                    .w_full()
                    .overflow_hidden()
                    .text_size(px(header_size))
                    .font_weight(FontWeight::SEMIBOLD);
                if room >= title * 7.5 {
                    row = row.child(item_icon(
                        tree,
                        None,
                        part.kind.as_deref(),
                        header_size + 3.,
                        ink,
                        bg,
                    ));
                }
                cell =
                    cell.child(row.child(elided(label.to_owned(), t, header_size, false).flex_1()));
                if metrics {
                    let average = format_size(part.bytes / u64::from(part.files.max(1)));
                    let metric = if self.scope.disk && tree.physical {
                        "磁盘占用"
                    } else {
                        "文件大小"
                    };
                    let mut band = strip().w_full().mt(px(10.)).gap(px(12.));
                    for (key, value) in [
                        (metric, amount),
                        ("文件数", format_count_commas(part.files.into())),
                        ("space.average_size", average),
                    ] {
                        band = band.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(3.))
                                .child(
                                    elided(tr(key).into(), t, small, true)
                                        .w_full()
                                        .text_color(rgb(secondary)),
                                )
                                .child(
                                    elided(value, t, title * 1.10, true)
                                        .w_full()
                                        .font_weight(FontWeight::SEMIBOLD),
                                ),
                        );
                    }
                    cell = cell.child(band);
                }
                if !metrics
                    && want_detail
                    && let Some(detail) = tile_detail(part.bytes, rows.total, room, small)
                {
                    cell = cell.child(
                        div()
                            .text_size(px(small))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(fg))
                            .overflow_hidden()
                            .child(detail),
                    );
                }
                if !metrics && roomy && approx_text_width(&count, small) + 4. <= room {
                    cell = cell.child(
                        div()
                            .text_size(px(small))
                            .text_color(rgb(secondary))
                            .overflow_hidden()
                            .child(count),
                    );
                }
                if single && cell_h >= title.max(small) * 9. && room >= title * 11. {
                    let avg = format!(
                        "{} {}",
                        tr("space.average_size"),
                        format_size(part.bytes / u64::from(part.files.max(1)))
                    );
                    if !metrics {
                        cell = cell.child(elided(avg, t, small, false).text_color(rgb(secondary)));
                    }
                    if let Some((row, id, path)) = example {
                        let caption = if picked {
                            tr("space.current_file")
                        } else {
                            tr("space.sample_file")
                        };
                        let parent = path.parent().unwrap_or(&path).display().to_string();
                        let badge = format!(
                            "{} / {}",
                            format_count_commas((row + 1) as u64),
                            format_count_commas(rows.len() as u64)
                        );
                        let show_badge = approx_text_width(caption, small)
                            + approx_text_width(&badge, small)
                            + 36.
                            <= room;
                        let sample_bg =
                            ui_style::blend(t.panel, bg, if light { 0.86 } else { 0.81 });
                        let sample_ink = ui_style::color_math::readable(t.text, sample_bg, 5.2);
                        let subtle = ui_style::color_math::readable(t.muted, sample_bg, 4.6);
                        let panel = div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .mt(px(12.))
                            .p(px(10.))
                            .gap(px(3.))
                            .rounded(px(7.))
                            .bg(rgb(sample_bg))
                            .child(
                                strip()
                                    .w_full()
                                    .text_size(px(small))
                                    .text_color(rgb(subtle))
                                    .child(elided(caption.to_owned(), t, small, false).flex_1())
                                    .when(show_badge, |d| d.child(div().flex_none().child(badge))),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .w_full()
                                    .text_size(px(title))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(sample_ink))
                                    .child(elided(tree.label(id), t, title, false).w_full()),
                            )
                            .child(
                                elided(parent, t, small, false)
                                    .w_full()
                                    .text_color(rgb(subtle)),
                            )
                            .child(
                                div()
                                    .text_size(px(small))
                                    .text_color(rgb(sample_ink))
                                    .child(format_size(rows.bytes(tree, &self.scope, row))),
                            );
                        cell = cell.child(panel);
                    }
                    let link = ui_style::color_math::readable(ink, bg, 4.5);
                    let action = if approx_text_width(action, small) + 36. <= room {
                        action
                    } else if self.scope.extension.is_some() {
                        tr("定位")
                    } else {
                        tr("文件列表")
                    };
                    cell = cell.child(
                        strip()
                            .w_full()
                            .mt(px(8.))
                            .text_color(rgb(link))
                            .text_size(px(small))
                            .font_weight(FontWeight::MEDIUM)
                            .child(ui_style::glyph(Glyph::ChevronRight, 10., link))
                            .child(elided(action.into(), t, small, false).flex_1()),
                    );
                }
            }
            stage = stage.child(pos(rect).p(px(gap)).child(cell));
        }
        if self.drag.is_none()
            && !t.reduce_motion
            && t.animation_ms != 0
            && let Some(frame) = self
                .motion
                .borrow_mut()
                .sample_scope(Instant::now(), ui_style::content_duration(t))
        {
            stage = stage.opacity(frame.opacity).left(px(frame.slide_x));
            w.request_animation_frame();
        }
        // A new query can put a different file type in the same rectangle.
        // Do not carry a pending or visible tooltip into that new result.
        card.child(stage.id(("space-type-map", epoch)))
    }
}
