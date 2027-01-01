//! View and preview settings. Examples use production directory presenters and
//! explicit read-only data; they do not request files or change preferences.
use super::{appearance::SettingsUi, components::SettingsPickerOption};
use crate::{Browser, columns, semantic, ui_style, views};
use fm_contracts::{DirectoryRow, Entry, EntryDetails, FileId, LoadState, LocatedFile, RowId, TreeLines};
use fm_settings::{
    Column,
    localization::tr,
    view_preferences::{AlphabetDisplay, IconSize, ViewMode},
};
use gpui::{prelude::*, *};

const EXAMPLE_INSET: f32 = 4.;
const EXAMPLE_ROWS: usize = 3;
const DETAIL_EXAMPLES: [usize; 2] = [0, 2];
pub(super) const ALPHABET_SPLIT: &str = "settings-alphabet-split";

impl Browser {
    pub(crate) fn toggle_alternating_rows(&mut self, cx: &mut Context<Self>) {
        self.preferences.update(cx, |state, cx| {
            state.change(|p| p.view.alternating_rows = !p.view.alternating_rows, cx);
        });
    }

    // Preview the selected layout with the file list's typography.
    fn settings_view_example_theme(&self, cx: &App) -> fm_contracts::ThemeSnapshot {
        views::presentation::main_details_theme(self.theme.read(cx))
    }

    pub(crate) fn render_settings_view_page(
        &self,
        width: f32,
        page: Entity<SettingsUi>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let d = self.settings_design(cx);
        let p = self.preferences.read(cx).prefs.clone();
        let defaults = fm_settings::Preferences::default();
        let inner = d.panel(width).content;
        let current_mode = if p.view.default_recursive { ViewMode::List } else { p.view.mode }; let theme = self.theme.read(cx).clone(); let selected_mode_id = if p.view.default_recursive { 53904 } else { match current_mode { ViewMode::Details => 53900, ViewMode::List => 53901, ViewMode::Icons => 53902, ViewMode::TypeCards => 53903 } }; let mode_group = ui_style::ChoiceGroup::new("settings-default-view-mode", Some(selected_mode_id), &theme).segmented_track();
        let modes = div().flex().flex_row().flex_wrap().items_center().p(px(3.)).gap(px(2.))
            .min_w_0()
            .children([
                (53900, ViewMode::Details, false, tr("详细列表")),
                (53901, ViewMode::List, false, tr("列表视图")),
                (53902, ViewMode::Icons, false, tr("大图标")),
                (53903, ViewMode::TypeCards, false, tr("类型卡片")),
                (53904, ViewMode::List, true, tr("递归视图")),
            ].into_iter().map(|(id, mode, tree, label)| {
                let choice = self.settings_segment_radio_choice(id, label, tree == p.view.default_recursive && mode == current_mode, true,
                    move |host, cx| host.preferences.update(cx, |state, cx| state.change(|p| {
                        p.view.mode = if tree { ViewMode::Details } else { mode };
                        p.view.default_recursive = tree;
                    }, cx)), cx);
                mode_group.item(id, choice)
            }));
        let preview = self.settings_view_page_example(
            current_mode, p.view.default_recursive, inner, window, cx,
        );
        let default_view = div().w_full().min_w_0().flex().flex_col().gap(px(d.card_gap))
            .child(self.settings_keyboard_choices((53900..=53904).collect(), div().w(px(inner)).max_w_full().min_w_0().flex_none().flex().items_center().child(mode_group.finish(modes)), cx))
            .child(preview)
            .child(self.settings_divider(cx))
            .child(self.folder_view_scope_row(inner, cx));

        let stripe_label = fm_settings::localization::tr("view.alternating_rows");
        let stripes = self.settings_toggle(53985, stripe_label, p.view.alternating_rows,
            Self::toggle_alternating_rows, cx);
        let alphabet_title = fm_settings::localization::tr("字母定位");
        let current_alphabet = p.view.alphabet_enabled.then_some(p.view.alphabet);
        let mode_label = |mode: Option<AlphabetDisplay>| {
            mode.map_or_else(|| tr("alphabet.display.off"), AlphabetDisplay::label)
        };
        let alphabet_modes = AlphabetDisplay::ALL.into_iter().map(Some).chain(std::iter::once(None))
            .enumerate().map(|(index, mode)| SettingsPickerOption {
                id: 717_120 + index as u64,
                title: mode_label(mode).into(),
                selected: mode == current_alphabet,
                enabled: true,
                run: std::rc::Rc::new(move |host, cx| host.preferences.update(cx, |state, cx| {
                    state.change(|p| {
                        p.view.alphabet_enabled = mode.is_some();
                        if let Some(mode) = mode {
                            p.view.alphabet = mode;
                        }
                    }, cx);
                })),
            }).collect();
        let alphabet_picker = self.settings_picker(717_119, alphabet_title, mode_label(current_alphabet),
            alphabet_modes, page.clone(), cx);
        let alphabet = self.settings_inline_row_sized(alphabet_title, tr("按名称排序时可用"),
            inner, 158., alphabet_picker, cx).id(super::settings_search::ALPHABET);
        let split_title = tr("alphabet.hide_in_split");
        let split_toggle = self.settings_toggle(717_124, split_title, p.view.alphabet_hide_in_split,
            |host, cx| host.preferences.update(cx, |state, cx| {
                state.change(|p| p.view.alphabet_hide_in_split = !p.view.alphabet_hide_in_split, cx);
            }), cx);
        let alphabet_split = self.settings_inline_row_sized(split_title, "", inner, d.toggle_width,
            split_toggle, cx).id(ALPHABET_SPLIT);
        let other_view = div().w_full().min_w_0().flex().flex_col().gap(px(d.card_gap / 2.))
            .child(self.settings_inline_row_sized(stripe_label, "", inner, d.toggle_width, stripes, cx))
            .child(self.settings_divider(cx))
            .child(self.settings_search_reveal(super::settings_search::ALPHABET, alphabet, cx))
            .child(self.settings_divider(cx))
            .child(self.settings_search_reveal(ALPHABET_SPLIT, alphabet_split, cx));
        let tree_guide_label = tr("view.tree_guides");
        let tree_guides = self.settings_toggle(53988, tree_guide_label, p.view.tree_guides, |host, cx| {
            host.preferences.update(cx, |state, cx| {
                state.change(|p| p.view.tree_guides = !p.view.tree_guides, cx);
            });
        }, cx);
        let recursive = self.render_recursive_depth_controls(inner, page.clone(), window, cx)
            .child(self.settings_divider(cx))
            .child(self.settings_inline_row_sized(tree_guide_label, "", inner, d.toggle_width, tree_guides, cx));
        let thumbnails = self.render_thumbnail_preferences(inner, page.clone(), window, cx);
        let external = self.external_tools_card(width,page.clone(),cx);
        let file_list = self.render_view_preferences_inner(width, Some(page), cx);
        let autoplay_label = tr("preview.media.autoplay");
        let autoplay = self.settings_toggle(53989, autoplay_label, p.preview_media_autoplay, |host, cx| {
            host.preferences.update(cx, |state, cx| {
                state.change(|prefs| prefs.preview_media_autoplay = !prefs.preview_media_autoplay, cx);
            });
        }, cx);
        let quick_preview = self.settings_inline_row_sized(autoplay_label, tr("preview.media.autoplay.description"),
            inner, d.toggle_width, autoplay, cx);
        let reset_enabled = p.view.default_recursive != defaults.view.default_recursive
            || p.view.tree_guides != defaults.view.tree_guides
            || p.view.mode != defaults.view.mode
            || p.view.icon_size != defaults.view.icon_size
            || p.view.thumbnails != defaults.view.thumbnails
            || p.view.thumbnail_fit != defaults.view.thumbnail_fit
            || p.view.list_zoom != defaults.view.list_zoom
            || p.view.alternating_rows != defaults.view.alternating_rows
            || p.view.alphabet != defaults.view.alphabet
            || p.view.alphabet_enabled != defaults.view.alphabet_enabled
            || p.view.alphabet_hide_in_split != defaults.view.alphabet_hide_in_split
            || p.view.auto_name_width != defaults.view.auto_name_width
            || p.view.column_widths != defaults.view.column_widths
            || p.view.column_order_customized != defaults.view.column_order_customized
            || p.columns != defaults.columns
            || p.recursive_depth != defaults.recursive_depth
            || p.recursive_click != defaults.recursive_click
            || p.preview_media_autoplay != defaults.preview_media_autoplay
            || self.pref_depth.read(cx).buffer.text.trim() != p.recursive_depth.to_string()
            || self.modified_depth_input(cx).read(cx).buffer.text.trim() != p.recursive_click.depth.to_string();
        let reset = self.settings_button(
            53921,
            fm_settings::localization::tr("恢复本页默认设置"),
            reset_enabled,
            |s, cx| {
                let defaults = fm_settings::Preferences::default();
                s.preferences.update(cx, |state, cx| {
                    state.change(
                        |p| {
                            p.view.default_recursive = defaults.view.default_recursive;
                            p.view.tree_guides = defaults.view.tree_guides;
                            p.view.mode = defaults.view.mode;
                            p.view.icon_size = defaults.view.icon_size;
                            p.view.thumbnails = defaults.view.thumbnails;
                            p.view.thumbnail_fit = defaults.view.thumbnail_fit;
                            p.view.list_zoom = defaults.view.list_zoom;
                            p.view.alternating_rows = defaults.view.alternating_rows;
                            p.view.alphabet = defaults.view.alphabet;
                            p.view.alphabet_enabled = defaults.view.alphabet_enabled;
                            p.view.alphabet_hide_in_split = defaults.view.alphabet_hide_in_split;
                            p.view.auto_name_width = defaults.view.auto_name_width;
                            p.view.column_widths = defaults.view.column_widths;
                            p.view.column_order_customized = defaults.view.column_order_customized;
                            p.columns = defaults.columns;
                            p.recursive_depth = defaults.recursive_depth;
                            p.recursive_click = defaults.recursive_click;
                            p.preview_media_autoplay = defaults.preview_media_autoplay;
                        },
                        cx,
                    )
                });
                s.functionality.modified_depth_seen.set(None);
                s.sync_depth_settings(cx);
                s.accessibility_epoch += 1;
                cx.notify();
            },
            cx,
        );
        div().when(crate::TRACE.get().is_some(), |body| body.on_children_prepainted(
                |bounds, _, _| view_layout_trace("view-page-body", bounds)))
            .w(px(width))
            .min_w_0()
            // Block flow accounts for the full measured height of each stacked
            // card. The former outer flex height could omit the narrow footer.
            .block()
            .child(self.settings_card_with_icon("settings-default-view", fm_settings::localization::tr("默认视图"), Some(crate::ui_catalog::Glyph::View), width, default_view, cx)
                .when(crate::TRACE.get().is_some(), |d| d.child(canvas(
                    |bounds, _, _| view_layout_trace("reference-default-card", vec![bounds]), |_, _, _, _| {},
                ).absolute().left(px(0.)).top(px(0.)).size_full())))
            .child(
                self.settings_sections(cx).mt(px(d.section_gap))
                    .child(self.settings_card_with_icon(
                        "settings-recursive",
                        fm_settings::localization::tr("递归视图"),
                        Some(crate::ui_catalog::Glyph::Tree),
                        width,
                        recursive,
                        cx,
                    // Native text and both control rows retain their natural height.
                    ).min_h_0()
                        .when(crate::TRACE.get().is_some(), |d| d.child(canvas(
                            |bounds, _, _| view_layout_trace("card", vec![bounds]), |_, _, _, _| {},
                        ).absolute().top(px(0.)).left(px(0.)).size_full())))
                    .child(self.settings_card_with_icon(
                        "settings-thumbnails",
                        fm_settings::localization::tr("缩略图"), Some(crate::ui_catalog::Glyph::Picture),
                        width,
                        thumbnails,
                        cx,
                    )),
            )
            .child(self.settings_card_with_icon("settings-other-view", fm_settings::localization::tr("其他显示方式"), Some(crate::ui_catalog::Glyph::List), width, other_view, cx)
                .mt(px(d.section_gap)))
            .child(self.settings_card_with_icon("settings-quick-preview", tr("快速预览"), Some(crate::ui_catalog::Glyph::Preview), width, quick_preview, cx)
                .mt(px(d.section_gap)))
            .child(external.mt(px(d.section_gap)))
            .child(div().w(px(width)).min_w_0().mt(px(d.section_gap)).child(file_list))
            // The footer must retain its natural control height in the
            // stacked layout; otherwise its shrinking flex box can disappear
            // from the scroll extent while the control still paints below it.
            .child(div().when(crate::TRACE.get().is_some(), |footer| footer.on_children_prepainted(
                    |bounds, _, _| view_layout_trace("view-page-footer", bounds)))
                .w(px(width)).min_w_0().flex_none().mt(px(d.card_gap))
                .flex().justify_end().child(reset))
            .into_any_element()
    }

    /// Page-local layout adapter over the production header, geometry, row frame,
    /// highlight and read-only row content. This is not a preview engine.
    fn settings_view_page_example(
        &self,
        mode: ViewMode,
        tree: bool,
        width: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let design = self.settings_design(cx);
        let mut t = self.settings_view_example_theme(cx);
        if mode == ViewMode::Details {
            t.gap = design.card_gap / 2.;
        }
        let mut prefs = self.preferences.read(cx).prefs.clone();
        // Demonstration presets affect this cloned model only.
        prefs.view.mode = mode;
        prefs.view.icon_size = IconSize::Large;
        prefs.view.list_zoom = 100;
        prefs.view.auto_name_width = true;
        prefs.view.column_widths.clear();
        prefs.columns = if mode == ViewMode::Details {
            vec![Column::Name, Column::Type, Column::Size, Column::Modified]
        } else if width >= 276. {
            vec![Column::Name, Column::Type, Column::Size]
        } else {
            vec![Column::Name, Column::Size]
        };
        prefs.view.set_width(Column::Type, 80.);
        prefs.view.set_width(Column::Size, 72.);
        let content_width = (width - 2. - EXAMPLE_INSET * 2.).max(0.);
        let mut layout = columns::Layout::new(&prefs.columns, &prefs.view, content_width, t.gap);
        let examples = view_page_examples(tree);
        let details = views::presentation::DetailsMetrics::new(&t);
        let name_inset = views::presentation::name_leading(&layout, &t);
        if mode == ViewMode::Details {
            // The same measured tracks are used by the headings and data. On
            // narrow settings pages, keep complete values in the visible tracks.
            layout.gap = design.card_gap;
            let measure = |text: &str, size|
                self.settings_text_width(text, size, FontWeight(t.font_weight as f32), window, cx);
            let heading = |column| measure(views::presentation::column_heading(column), t.details_font_size);
            let name_text = DETAIL_EXAMPLES.into_iter().map(|index|
                measure(&examples[index].entry.name, t.font_size)).fold(heading(Column::Name), f32::max);
            let name = name_inset + name_text + details.cell_padding;
            let cell = |column| details.cell_padding * 2. + DETAIL_EXAMPLES.into_iter().map(|index| {
                let value = columns::details_text(&examples[index].entry, column);
                measure(if value.is_empty() { "—" } else { &value }, t.details_font_size)
            }).fold(heading(column), f32::max) + 1.;
            let badge_width = DETAIL_EXAMPLES.into_iter().fold(details.badge_width, |width, index| {
                let entry = &examples[index].entry;
                if entry.is_dir {
                    width.max(views::presentation::table_parts::folder_badge_width(
                        &columns::type_badge(entry), &details,
                    ))
                } else {
                    width
                }
            });
            let kind = details.cell_padding * 2. + badge_width.max(heading(Column::Type)) + 1.;
            let span = (content_width - layout.left - layout.right).max(0.);
            layout.cells = view_example_columns(span, layout.gap, name, kind, cell(Column::Size), cell(Column::Modified));
            layout.content_width = content_width;
        }
        let frame = semantic::frame(self.accessibility_epoch, t.clone());
        let mut g = views::geometry_for(&prefs, &t, content_width);
        if !matches!(mode, ViewMode::Icons | ViewMode::TypeCards) {
            // These read-only rows keep the actual file typography and paint;
            // only interactive directory hit targets are omitted.
            g.band_height = t.row_height;
            g.highlight_height = (t.row_height - 2.).max(1.);
            g.name_height = t.row_height;
            g.icon_size = g.icon_size.min(t.row_height);
        }
        if mode == ViewMode::List && !tree {
            let list_width = examples.iter().take(EXAMPLE_ROWS).map(|row|
                self.settings_text_width(&row.entry.name, t.font_size, FontWeight(t.font_weight as f32), window, cx))
                .fold(0., f32::max) + ui_style::Metrics::new(&t).command_icon_size + t.gap * 3. + 16.;
            let columns = if content_width >= list_width * 2. + g.gap { 2 } else { 1 };
            g.list_rows = EXAMPLE_ROWS.div_ceil(columns);
            g.item_width = (content_width - g.gap * (columns - 1) as f32) / columns as f32;
        } else {
            g.item_width = content_width;
        }
        let mut body = div()
            .w(px(width))
            .max_w_full()
            .min_w_0()
            .font(ui_style::font(&t))
            .flex_none()
            .p(px(EXAMPLE_INSET)).overflow_hidden()
            .border_1().border_color(rgb(ui_style::blend(t.border, t.panel, 0.7)))
            .rounded(px(ui_style::Metrics::new(&t).control_radius))
            .bg(ui_style::surface(&t, t.panel))
            .flex()
            .flex_col();
        if mode == ViewMode::Icons && !tree {
            let gap = design.card_gap;
            let edge = ((content_width - gap * 5.) / 4.).clamp(0., design.control_height);
            return body.child(
                div().min_w_0().flex().items_center().gap(px(gap)).p(px(gap)).children(
                    [0, 3, 5, 2].into_iter().map(|index| {
                        let entry = &examples[index].entry;
                        crate::ui_icons::file_icon(&entry.name, entry.is_dir, edge)
                    }),
                ),
            );
        }
        if mode == ViewMode::Details {
            body = body.child(views::presentation::header_frame(&layout, &t)
                .children(layout.cells.iter().map(|(column, width)| {
                    let inset = if *column == Column::Name { name_inset.min(*width) } else { details.cell_padding };
                    let label = crate::ui_elided_label::label(
                        views::presentation::column_heading(*column), t.details_font_size,
                        crate::ui_elided_label::Elide::Tail,
                    );
                    let label = if *column == Column::Size { label.align_right() } else { label };
                    div().w(px(*width)).flex_none().min_w_0().overflow_hidden().pl(px(inset)).pr(px(details.cell_padding))
                        .child(label)
                })));
        }
        // The tree's root expander is at x=0 in the real presenter. Include its
        // gutter in the sample selection instead of starting the pill after it.
        let mut highlight_layout = layout.clone();
        if tree { highlight_layout.left = 0.; }
        let paint_row = |index: usize, cx: &mut Context<Self>| {
            let row = &examples[index];
            let content = self.view_settings_demo_row(index, row, g, &layout, &t, &frame, cx);
            views::presentation::row_frame(g, &layout)
                .child(views::presentation::row_highlight(
                    index,
                    row.selected,
                    prefs.view.alternating_rows,
                    g,
                    &highlight_layout,
                    &t,
                ))
                .child(content)
        };
        let mut rows = div().w_full().min_w_0().flex_none().flex().flex_col();
        if mode == ViewMode::List && !tree {
            // Use the production column-major source mapping, not a vertical list
            // that looks the same as details without a header.
            for band in 0..g.bands(EXAMPLE_ROWS) {
                rows = rows.child(
                    div().w_full().min_w_0().flex().gap(px(g.gap)).children(
                        g.sources_in_band(band, EXAMPLE_ROWS, 0..g.column_count(EXAMPLE_ROWS))
                            .into_iter()
                            .map(|index| paint_row(index, cx)),
                    ),
                );
            }
        } else if mode == ViewMode::Details {
            rows = rows.children(DETAIL_EXAMPLES.into_iter().map(|index| paint_row(index, cx)));
        } else if mode == ViewMode::TypeCards {
            rows = rows.child(paint_row(2, cx));
        } else {
            rows = rows.children((0..EXAMPLE_ROWS).map(|index| paint_row(index, cx)));
        }
        body.child(rows)
    }
}

/// Widths include the real cell insets. Omit metadata before squeezing a badge.
fn view_example_columns(available: f32, gap: f32, name: f32, kind: f32,
    size: f32, modified: f32) -> Vec<(Column, f32)> {
    let show_type = available >= name + kind + gap;
    let show_size = show_type && available >= name + kind + size + gap * 2.;
    let show_modified = show_size && available >= name + kind + size + modified + gap * 3.;
    let reserved = if show_modified { kind + size + modified + gap * 3. }
        else if show_size { kind + size + gap * 2. }
        else if show_type { kind + gap } else { 0. };
    let mut cells = vec![(Column::Name, (available - reserved).max(0.))];
    if show_type { cells.push((Column::Type, kind)); }
    if show_size { cells.push((Column::Size, size)); }
    if show_modified { cells.push((Column::Modified, modified)); }
    cells
}

/// Synthetic entries are confined to examples and never supplied to file commands.
fn view_page_examples(tree: bool) -> Vec<DirectoryRow> {
    [
        (fm_settings::localization::tr("资料"), true, 0, 0, 0, true),
        (fm_settings::localization::tr("项目"), true, 0, 1, 1, true),
        (fm_settings::localization::tr("方案.docx"), false, 24576, 2, 3, false),
        (fm_settings::localization::tr("设计.png"), false, 1835008, 2, 1, false),
        (fm_settings::localization::tr("记录.txt"), false, 2048, 1, 0, false),
        (fm_settings::localization::tr("手册.pdf"), false, 65536, 0, 0, false),
        (fm_settings::localization::tr("计划.xlsx"), false, 4096, 0, 0, false),
        (fm_settings::localization::tr("归档"), true, 0, 0, 0, false),
    ]
    .into_iter()
    .enumerate()
    .map(|(index, (name, directory, bytes, depth, continues, children))| DirectoryRow {
        tree_lines: (tree && (depth > 0 || children)).then(|| TreeLines::new(continues, children)),
        id: RowId(index as i64 + 1),
        entry: Entry {
            details: EntryDetails::default(),
            file: LocatedFile {
                id: FileId {
                    volume: 0,
                    object: index as u64 + 1,
                },
                path: std::path::PathBuf::from(fm_settings::localization::tr("示例资料")).join(name),
            },
            name: name.into(),
            is_dir: directory,
            is_link: false,
            size: bytes,
            modified_ms: 1791873000000,
        },
        depth: if tree { depth } else { 0 },
        expanded: tree && children,
        selected: index == 0,
        available: true,
        state: LoadState::Complete,
    })
    .collect()
}

// Trace-only layout evidence for the recursive card's natural-height regression.
pub(super) fn view_layout_trace(target: &'static str, bounds: Vec<Bounds<Pixels>>) {
    crate::record(serde_json::json!({"event": "settings_view_layout", "target": target,
        "children": bounds.into_iter().map(|b| [f32::from(b.left()), f32::from(b.top()),
            f32::from(b.size.width), f32::from(b.size.height)]).collect::<Vec<_>>() }));
}
