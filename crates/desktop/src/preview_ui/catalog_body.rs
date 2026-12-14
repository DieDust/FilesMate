//! Lightweight, read-only preview bodies using the owner's admitted catalog and diagnostics.
use super::body_style;
use crate::{columns, ui_catalog::Glyph, ui_elided_label, ui_style};
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};
use std::{cell::RefCell, collections::{BTreeMap, BTreeSet}, rc::Rc};

#[path = "catalog_tree.rs"]
mod catalog_tree;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CatalogRow {
    pub name: String,
    pub is_dir: bool,
    pub size: Option<u64>,
    pub type_label: String,
}

#[derive(Clone, Default)]
pub(crate) struct ArchiveTree {
    state: Rc<RefCell<Option<ArchivePresentation>>>,
}

struct ArchivePresentation {
    revision: u64,
    generation: u64,
    tree: catalog_tree::Tree,
    expanded: BTreeSet<usize>,
    focus: BTreeMap<usize, FocusHandle>,
    scroll: ScrollHandle,
    search_query: String,
    search_matches: Vec<usize>,
    active_match: Option<usize>,
    pending_scroll_node: Option<usize>,
}

impl ArchiveTree {
    pub(crate) fn clear(&self) {
        self.state.borrow_mut().take();
    }

    pub(crate) fn is_focused(&self, window: &Window) -> bool {
        self.state.borrow().as_ref().is_some_and(|state|
            state.focus.values().any(|focus| focus.is_focused(window)))
    }

    pub(crate) fn has_expandable(&self) -> bool {
        self.state.borrow().as_ref().is_some_and(|state|
            state.tree.nodes.iter().any(|node| node.can_expand()))
    }

    pub(crate) fn state_handle(&self) -> Self {
        self.clone()
    }

    pub(crate) fn expand_all_handle(handle: &Self, window: &mut Window) {
        handle.expand_all(window);
    }

    pub(crate) fn collapse_all_handle(handle: &Self, window: &mut Window) {
        handle.collapse_all(window);
    }

    pub(crate) fn expand_one_level_handle(handle: &Self, window: &mut Window) {
        handle.expand_one_level(window);
    }

    pub(crate) fn collapse_one_level_handle(handle: &Self, window: &mut Window) {
        handle.collapse_one_level(window);
    }

    pub(crate) fn scroll_to_top_handle(handle: &Self, window: &mut Window) {
        if let Some(state) = handle.state.borrow().as_ref() {
            state.scroll.set_offset(point(px(0.), px(0.)));
            window.refresh();
        }
    }

    /// Expands the shallowest currently visible collapsed expandable layer (+1 level).
    pub(crate) fn expand_one_level(&self, window: &mut Window) {
        let mut guard = self.state.borrow_mut();
        let Some(state) = guard.as_mut() else { return; };
        let visible = state.tree.visible(&state.expanded);
        let min_depth = visible
            .iter()
            .filter(|&&(idx, _)| state.tree.nodes[idx].can_expand() && !state.expanded.contains(&idx))
            .map(|&(_, depth)| depth)
            .min();
        let Some(target_depth) = min_depth else { return; };
        let mut changed = false;
        for (idx, depth) in visible {
            if depth == target_depth && state.tree.nodes[idx].can_expand() && state.expanded.insert(idx) {
                changed = true;
            }
        }
        drop(guard);
        if changed {
            window.refresh();
        }
    }

    /// Collapses the deepest currently visible expanded layer (-1 level).
    pub(crate) fn collapse_one_level(&self, window: &mut Window) {
        let mut guard = self.state.borrow_mut();
        let Some(state) = guard.as_mut() else { return; };
        let visible = state.tree.visible(&state.expanded);
        let max_depth = visible
            .iter()
            .filter(|&&(idx, _)| state.expanded.contains(&idx))
            .map(|&(_, depth)| depth)
            .max();
        let Some(target_depth) = max_depth else { return; };
        let mut changed = false;
        for (idx, depth) in visible {
            if depth == target_depth && state.expanded.remove(&idx) {
                changed = true;
            }
        }
        drop(guard);
        if changed {
            window.refresh();
        }
    }

    pub(crate) fn expand_all(&self, window: &mut Window) {
        let mut guard = self.state.borrow_mut();
        let Some(state) = guard.as_mut() else { return; };
        let mut changed = false;
        for (index, node) in state.tree.nodes.iter().enumerate() {
            if node.can_expand() && state.expanded.insert(index) {
                changed = true;
            }
        }
        drop(guard);
        if changed {
            window.refresh();
        }
    }

    pub(crate) fn collapse_all(&self, window: &mut Window) {
        let mut guard = self.state.borrow_mut();
        let Some(state) = guard.as_mut() else { return; };
        if !state.expanded.is_empty() {
            state.expanded.clear();
            drop(guard);
            window.refresh();
        }
    }

    pub(crate) fn set_search(&self, query: &str, catalog: &fm_application::PreviewCatalog) {
        let mut guard = self.state.borrow_mut();
        let Some(state) = guard.as_mut() else { return; };
        let trimmed = query.trim();
        if state.search_query == trimmed {
            return;
        }
        state.search_query = trimmed.to_owned();
        state.search_matches.clear();
        state.active_match = None;
        state.pending_scroll_node = None;
        if trimmed.is_empty() {
            return;
        }
        let needle = trimmed.to_lowercase();
        for (idx, node) in state.tree.nodes.iter().enumerate() {
            let source = &catalog.entries[node.source].name;
            let name = node.name(source);
            let path = node.path(source);
            if name.to_lowercase().contains(&needle) || path.to_lowercase().contains(&needle) {
                state.search_matches.push(idx);
            }
        }
        if let Some(&first) = state.search_matches.first() {
            for anc in state.tree.ancestors_of(first) {
                state.expanded.insert(anc);
            }
            // Also expand ancestors of all matches (capped reasonably) so highlights are visible
            for &m in state.search_matches.iter().take(64) {
                for anc in state.tree.ancestors_of(m) {
                    state.expanded.insert(anc);
                }
            }
            state.active_match = Some(0);
            state.pending_scroll_node = Some(first);
        }
    }

    pub(crate) fn clear_search(&self) {
        let mut guard = self.state.borrow_mut();
        if let Some(state) = guard.as_mut() {
            state.search_query.clear();
            state.search_matches.clear();
            state.active_match = None;
            state.pending_scroll_node = None;
        }
    }

    pub(crate) fn step_search_state(&self, forward: bool) -> bool {
        let mut guard = self.state.borrow_mut();
        let Some(state) = guard.as_mut() else { return false; };
        let len = state.search_matches.len();
        if len == 0 { return false; }
        let next = match state.active_match {
            Some(i) if forward => (i + 1) % len,
            Some(i) => (i + len - 1) % len,
            None => 0,
        };
        state.active_match = Some(next);
        let target = state.search_matches[next];
        for anc in state.tree.ancestors_of(target) {
            state.expanded.insert(anc);
        }
        state.pending_scroll_node = Some(target);
        true
    }

    pub(crate) fn step_search(&self, forward: bool, window: &mut Window) {
        if self.step_search_state(forward) {
            window.refresh();
        }
    }

    pub(crate) fn jump_search_state(&self, one_based: usize) -> bool {
        let mut guard = self.state.borrow_mut();
        let Some(state) = guard.as_mut() else { return false; };
        let len = state.search_matches.len();
        if len == 0 || one_based == 0 { return false; }
        let idx = (one_based - 1).min(len - 1);
        state.active_match = Some(idx);
        let target = state.search_matches[idx];
        for anc in state.tree.ancestors_of(target) {
            state.expanded.insert(anc);
        }
        state.pending_scroll_node = Some(target);
        true
    }

    pub(crate) fn jump_search(&self, one_based: usize, window: &mut Window) {
        if self.jump_search_state(one_based) {
            window.refresh();
        }
    }

    pub(crate) fn search_counts(&self) -> (usize, usize) {
        let guard = self.state.borrow();
        let Some(state) = guard.as_ref() else { return (0, 0); };
        (
            state.active_match.map_or(0, |i| i + 1),
            state.search_matches.len(),
        )
    }

    pub(crate) fn render(&self, catalog: &fm_application::PreviewCatalog, revision: u64,
        width: f32, theme: &ThemeSnapshot, cx: &App) -> Div {
        let mut state = self.state.borrow_mut();
        if state.as_ref().is_none_or(|state| state.revision != revision) {
            let tree = catalog_tree::Tree::build(catalog.entries.len(),
                !catalog.truncated && catalog.issues == 0, |index| {
                    let entry = &catalog.entries[index];
                    catalog_tree::Member { path: &entry.name, is_dir: entry.is_dir, size: entry.size }
                });
            let expanded = tree.initially_expanded();
            *state = Some(ArchivePresentation {
                revision,
                generation: crate::next(),
                tree,
                expanded,
                focus: BTreeMap::new(),
                scroll: ScrollHandle::new(),
                search_query: String::new(),
                search_matches: Vec::new(),
                active_match: None,
                pending_scroll_node: None,
            });
        }
        let ArchivePresentation {
            generation,
            tree,
            expanded,
            focus,
            scroll,
            search_matches,
            active_match,
            pending_scroll_node,
            ..
        } = state.as_mut().unwrap();
        let active_node = active_match.and_then(|i| search_matches.get(i).copied());
        let match_set: BTreeSet<usize> = search_matches.iter().copied().collect();
        let visible_rows = tree.visible(expanded);
        let row_metrics = super::common_header::metrics(theme);
        let row_height = (row_metrics.row_height + 4.).max(30.);
        if let Some(target_node) = pending_scroll_node.take() {
            if let Some(pos) = visible_rows.iter().position(|&(idx, _)| idx == target_node) {
                let target_y = (pos as f32 * (row_height + 1.) - 48.).max(0.);
                scroll.set_offset(point(px(0.), px(-target_y)));
            }
        }
        let generation = *generation;
        let theme = Rc::new(super::markdown_view::colors::surface(theme, theme.panel));
        let row_metrics = super::common_header::metrics(&theme);
        let text = theme.details_font_size;
        let edge = (text * 0.88).clamp(11., 14.);
        let inset = (theme.gap * 1.25).max(10.);
        let indent = (theme.gap * 2.).clamp(14., 20.);
        let max_indent = (width * 0.24).max(0.).min(indent * 6.);
        // Keep the name column usable at the same scale in narrow Inspector panes.
        let size_width = (width * 0.24).max(text * 3.5).min(text * 7.5);
        let divider = super::common_header::divider_color(&theme);
        let guide_color = rgba((theme.border << 8) | 0x60);
        let header_bg = ui_style::blend(theme.sidebar, theme.panel, 0.42);
        let muted = rgb(theme.muted);
        let row_height = (row_metrics.row_height + 4.).max(30.);
        let badge_fill = ui_style::blend(theme.text, theme.panel, 0.055);
        let header = div().w_full().min_w_0().h(px(32.))
            .flex_none().flex().items_center().gap(px(theme.gap)).px(px(inset))
            .bg(rgb(header_bg)).border_b_1().border_color(divider).text_color(muted)
            .text_size(px((text - 0.5).max(11.5))).font_weight(FontWeight::SEMIBOLD)
            .child(div().min_w_0().flex_1().pl(px(edge + row_metrics.row_icon + theme.gap * 1.75))
                .child(fm_settings::localization::tr("名称")))
            .child(div().w(px(size_width)).flex_none().text_right()
                .child(fm_settings::localization::tr("大小")));
        let mut rows_list = div().id("preview-archive-rows").w_full().min_w_0().flex_1().min_h_0()
            .overflow_y_scroll().track_scroll(scroll).flex().flex_col().gap(px(1.)).py(px(6.)).px(px(6.));
        let row_radius = ui_style::CornerRadii::new(&theme).row;
        let hit_fill = rgba((theme.search_hit << 8) | 0x72);
        let active_hit_fill = rgba((theme.accent << 8) | 0x26);
        let active_hit_border = rgba((theme.accent << 8) | 0xaa);
        for (position, (index, depth)) in visible_rows.into_iter().enumerate() {
            let node = &tree.nodes[index];
            let source = &catalog.entries[node.source].name;
            let label = node.name(source);
            let open = expanded.contains(&index);
            let expandable = node.can_expand();
            let is_match = match_set.contains(&index);
            let is_active_match = active_node == Some(index);
            let path = node.path(source).to_owned();
            let tooltip_theme = theme.clone();
            let size = node.size.map(columns::format_size);
            let child_count = node.child_count();
            let shown_depth = ((depth as f32 * indent).min(max_indent) / indent).round() as usize;
            let guides = (0..shown_depth).map(|_| {
                div().w(px(indent)).h_full().flex_none().flex().justify_center()
                    .child(div().w(px(1.)).h_full().bg(guide_color))
            });
            let row_hover = ui_style::role_surface(&theme, ui_style::SurfaceRole::ControlHover);
            let row = div().id(("preview-archive-member", index))
                .w_full().min_w_0().h(px(row_height))
                .flex_none().flex().items_center().gap(px(theme.gap))
                .px(px((inset - 4.).max(6.))).rounded(px(row_radius))
                .border_1().border_color(if is_active_match { active_hit_border } else { rgba(0) })
                .when(is_active_match, |d| d.bg(active_hit_fill))
                .when(!is_active_match && is_match, |d| d.bg(hit_fill))
                .when(!is_match && position % 2 == 1, |d| d.bg(ui_style::role_surface(&theme, ui_style::SurfaceRole::FileStripe)))
                .hover(move |style| if is_active_match { style } else { style.bg(row_hover) })
                .child(div().min_w_0().flex_1().h_full().flex().items_center().gap(px(theme.gap * 0.85))
                    .children(guides)
                    .child(div().size(px(edge)).flex_none().flex().items_center().justify_center()
                        .when(expandable, |d| d.child(ui_style::glyph(
                            if open { Glyph::ChevronDown } else { Glyph::ChevronRight }, edge, theme.muted))))
                    .child(crate::ui_icons::file_icon(label, node.is_dir, row_metrics.row_icon))
                    .child(div().min_w_0().flex_1().flex().items_center().gap(px(6.)).overflow_hidden()
                        .child(div().min_w_0().flex_1().when(node.is_dir, |d| d.font_weight(FontWeight::MEDIUM))
                            .child(ui_elided_label::label(label.to_owned(), text, ui_elided_label::Elide::Middle)))
                        .when(node.is_dir && child_count > 0, |d| d.child(
                            div().flex_none().px(px(6.)).py(px(1.)).rounded_full()
                                .bg(rgb(badge_fill)).font_family("Consolas")
                                .text_size(px(10.5)).line_height(relative(1.2))
                                .text_color(muted)
                                .child(fm_settings::localization::format("{child_count} 项", &[("child_count", child_count.to_string())]))
                        ))))
                .child(div().w(px(size_width)).flex_none().font_family("Consolas")
                    .text_size(px((text - 0.5).max(11.5))).text_color(muted)
                    .when_some(size, |d, size| d.child(ui_elided_label::label(
                        size, (text - 0.5).max(11.5), ui_elided_label::Elide::Tail).align_right())))
                .tooltip(move |_, cx| cx.new(|_| ui_style::Hint {
                    text: path.clone(), theme: (*tooltip_theme).clone(),
                }).into());
            let row = if expandable {
                let focus = focus.entry(index).or_insert_with(|| cx.focus_handle()).clone();
                let mouse_focus = focus.clone();
                let key_focus = focus.clone();
                let mouse = self.state.clone();
                let keys = self.state.clone();
                let focus_color = rgb(theme.focus);
                row.track_focus(&focus).tab_stop(true).cursor_pointer()
                    .focus(move |style| style.border_color(focus_color))
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        window.focus(&mouse_focus);
                        cx.stop_propagation();
                    })
                    .on_click(move |_, window, cx| {
                        Self::set_open(&mouse, generation, index, None, window);
                        cx.stop_propagation();
                    })
                    .on_key_down(move |event, window, cx| {
                        if !key_focus.is_focused(window) || event.keystroke.modifiers.modified() { return; }
                        match event.keystroke.key.as_str() {
                            "enter" | "space" => cx.stop_propagation(),
                            "left" | "right" => {
                                Self::set_open(&keys, generation, index,
                                    Some(event.keystroke.key == "right"), window);
                                cx.stop_propagation();
                            }
                            _ => {}
                        }
                    })
            } else { row };
            rows_list = rows_list.child(row);
        }
        div().size_full().min_h_0().min_w_0().flex().flex_col()
            .bg(ui_style::surface(&theme, theme.panel))
            .font(ui_style::font(&theme)).text_size(px(text)).text_color(rgb(theme.text))
            .child(header)
            .child(rows_list)
    }

    fn set_open(state: &RefCell<Option<ArchivePresentation>>, generation: u64,
        index: usize, expanded: Option<bool>, window: &mut Window) {
        let mut state = state.borrow_mut();
        let Some(state) = state.as_mut().filter(|state| state.generation == generation) else { return };
        let changed = if expanded.unwrap_or_else(|| !state.expanded.contains(&index)) {
            state.expanded.insert(index)
        } else {
            state.expanded.remove(&index)
        };
        if changed { window.refresh(); }
    }
}

/// The caller owns scrolling and the loading/partial/error meaning of `detail` and `footer`.
pub(crate) fn render_directory(
    name: &str, detail: &str, rows: &[CatalogRow], footer: &str, theme: &ThemeSnapshot,
) -> Div {
    let mut palette = super::markdown_view::colors::surface(theme, theme.raised);
    palette.panel = theme.raised;
    let theme = &palette;
    let row_radius = ui_style::CornerRadii::new(theme).row;
    let preview_metrics=super::common_header::metrics(theme);
    let text = theme.font_size.max(theme.details_font_size);
    let mut body = body_style::panel(div(), theme, theme.raised)
        .w_full().min_w_0().flex().flex_col().gap(px(theme.gap * 0.6))
        .px(px(theme.gap * 0.75)).py(px(theme.gap * 0.5)).font(ui_style::font(theme))
        .text_size(px(theme.details_font_size)).text_color(rgb(theme.text))
        .child(div().w_full().min_w_0().flex().items_center().gap(px(theme.gap * 1.5))
            .pb(px(theme.gap)).border_b_1().border_color(rgba((theme.border<<8)|0x90))
            .child(crate::ui_icons::file_icon(name,true,(text*1.75).max(20.)))
            .child(div().flex_1().min_w_0().flex().flex_col().gap(px(theme.gap * 0.5))
                .child(div().min_w_0().font_weight(FontWeight::SEMIBOLD)
                    .text_size(px((text * 1.25).max(16.)))
                    .child(ui_elided_label::label(name.to_owned(), (text * 1.25).max(16.), ui_elided_label::Elide::Middle)))
                .when(!detail.is_empty(), |d| d.child(div().min_w_0().text_color(rgb(theme.muted))
                    .child(detail.to_owned())))));
    let mut entries = div().w_full().min_w_0().flex().flex_col();
    for (index, entry) in rows.iter().enumerate() {
        let trailing = if entry.is_dir {
            entry.type_label.clone()
        } else {
            entry.size.map(columns::format_size).unwrap_or_else(|| "—".into())
        };
        let row = div().id(("preview-catalog-entry", index))
            .w_full().min_w_0().h(px(preview_metrics.row_height))
            .font(ui_style::font(theme))
            .flex_none().flex().items_center().gap(px(theme.gap))
            .px(px(theme.gap * 0.5)).py(px(theme.gap * 0.25)).rounded(px(row_radius))
            .when(index % 2 == 0, |d| d.bg(ui_style::role_surface(theme, ui_style::SurfaceRole::FileStripe)))
            .child(crate::ui_icons::file_icon(&entry.name,entry.is_dir,preview_metrics.row_icon))
            .child(div().flex_1().min_w_0()
                .child(ui_elided_label::label(entry.name.clone(), theme.details_font_size, ui_elided_label::Elide::Tail)))
            .child(div().w(px(text * 7.)).flex_none().min_w_0().text_color(rgb(theme.muted))
                .child(ui_elided_label::label(trailing, theme.details_font_size, ui_elided_label::Elide::Tail).align_right()));
        entries = entries.child(row);
    }
    body = body.child(entries);
    if !footer.is_empty() {
        body = body.child(div().w_full().min_w_0().border_t_1().border_color(rgb(theme.border))
            .pt(px(theme.gap)).text_color(rgb(theme.muted)).child(footer.to_owned()));
    }
    body_style::workspace(theme).w_full().min_w_0().p(px(body_style::inset(theme))).child(body)
}

/// ZIP totals and genuine partial/error states stay visible below the scrolling rows.
/// Let native diagnostics wrap instead of clipping them to the single-line minimum.
pub(crate) fn status_bar(status: &str, theme: &ThemeSnapshot) -> Div {
    super::common_header::footer_bar(theme)
        .child(div().flex_1().min_w_0().child(status.to_owned()))
}

/// Real, owner-validated open/copy actions are passed in as existing semantic controls.
pub(crate) fn unavailable_body(message: &str, detail: Option<&str>, actions: Vec<AnyElement>,
    theme: &ThemeSnapshot) -> Div {
    let text = theme.font_size.max(theme.details_font_size);
    let icon_edge = (text * 3.4).clamp(44., 54.);
    let palette = super::markdown_view::colors::surface(theme, theme.raised);
    let theme = &palette;
    let badge_bg = ui_style::blend(theme.accent, theme.raised, 0.12);
    let badge_ink = super::markdown_view::colors::readable(theme.accent, badge_bg, 4.5);
    let mut body = body_style::paper(div(), theme, theme.raised)
        .w_full().min_w_0().flex().flex_col().items_center().text_center()
        .gap(px(theme.gap * 1.15))
        .px(px((theme.gap * 2.5).max(18.))).py(px((theme.gap * 2.25).max(16.)))
        .font(ui_style::font(theme)).text_size(px(text)).text_color(rgb(theme.text))
        .child(div().size(px(icon_edge)).flex_none().flex().items_center().justify_center()
            .rounded(px((icon_edge * 0.28).clamp(10., 14.)))
            .bg(rgb(badge_bg))
            .child(ui_style::glyph(Glyph::Document, (text * 1.65).clamp(20., 26.), badge_ink)))
        .child(div().w_full().min_w_0().font_weight(FontWeight::SEMIBOLD)
            .text_size(px((text * 1.12).max(15.))).child(message.to_owned()));
    if let Some(detail) = detail.filter(|value| !value.is_empty()) {
        body = body.child(div().w_full().max_w(px(460.)).min_w_0()
            .text_size(px(theme.details_font_size))
            .text_color(rgb(theme.muted)).child(detail.to_owned()));
    }
    body = body.child(div().min_w_0().pt(px(4.)).flex().flex_wrap().items_center().justify_center()
        .gap(px(theme.gap)).children(actions));
    body_style::workspace(theme).w_full().min_w_0().flex().flex_col().gap(px(theme.gap))
        .p(px(body_style::inset(theme))).child(body)
}
