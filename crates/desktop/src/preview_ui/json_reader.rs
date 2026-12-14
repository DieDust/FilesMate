//! File-scoped structure view for complete JSON in both preview surfaces.
use crate::{semantic, ui_catalog::Glyph, ui_style};
use fm_application::preview_model::markdown::{Document, Mode};
use fm_contracts::{LocatedFile, ThemeSnapshot};
use fm_platform_windows::accessibility::{Action, Role};
use gpui::{prelude::*, *};
use std::{cell::RefCell, collections::{BTreeMap, BTreeSet}, path::Path, rc::Rc, sync::{Arc, Weak}};

#[path = "json_tree_model.rs"]
mod model;

const SOURCE: &str = "preview_json_source_v1";
pub(crate) const TREE_LABEL: &str = "preview.json.tree";

pub(crate) fn is_json(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
}

pub(crate) fn preferred_mode(cx: &App) -> Mode {
    match cx.try_global::<crate::shared_preferences::Shared>()
        .and_then(|state| state.0.read(cx).prefs.extensions.get(SOURCE))
        .and_then(serde_json::Value::as_bool)
    {
        Some(true) => Mode::Source,
        _ => Mode::Rendered,
    }
}

pub(crate) fn save_mode(mode: Mode, cx: &mut App) {
    let Some(preferences) = cx.try_global::<crate::shared_preferences::Shared>() else { return; };
    let preferences = preferences.0.clone();
    preferences.update(cx, |state, cx| state.change(|prefs| {
        if mode == Mode::Source {
            prefs.extensions.insert(SOURCE.into(), true.into());
        } else {
            prefs.extensions.remove(SOURCE);
        }
    }, cx));
}

struct Active {
    document: Weak<Document>,
    tree: Option<Rc<model::Tree>>,
    line_count: usize,
    char_count: usize,
    base: u64,
    collapsed: BTreeSet<usize>,
    focus: BTreeMap<usize, FocusHandle>,
    scroll: UniformListScrollHandle,
    search_query: String,
    search_matches: Vec<usize>,
    active_match: Option<usize>,
}

#[derive(Clone, Default)]
pub(crate) struct Reader(Rc<RefCell<Option<Active>>>);
impl Reader {
    pub(crate) fn clear(&self) { self.0.borrow_mut().take(); }
    pub(crate) fn available(&self) -> bool {
        self.0.borrow().as_ref().is_some_and(|state| state.tree.is_some())
    }
    pub(crate) fn has_collapsible(&self) -> bool {
        self.0.borrow().as_ref()
            .and_then(|state| state.tree.as_ref())
            .is_some_and(|tree| tree.nodes.iter().skip(1).any(|node| node.can_expand()))
    }
    /// Expands the shallowest currently visible collapsed expandable layer (+1 level).
    pub(crate) fn expand_one_level(&self, window: &mut Window) {
        let mut state = self.0.borrow_mut();
        let Some(current) = state.as_mut() else { return; };
        let Some(tree) = current.tree.as_ref() else { return; };
        let visible = tree.visible(&current.collapsed);
        let min_depth = visible
            .iter()
            .filter(|&&(idx, _)| tree.nodes[idx].can_expand() && current.collapsed.contains(&idx))
            .map(|&(_, depth)| depth)
            .min();
        let Some(target_depth) = min_depth else { return; };
        let mut changed = false;
        for (idx, depth) in visible {
            if depth == target_depth && current.collapsed.remove(&idx) {
                changed = true;
            }
        }
        drop(state);
        if changed {
            window.refresh();
        }
    }

    /// Collapses the deepest currently visible expanded expandable layer (-1 level, keeping root open).
    pub(crate) fn collapse_one_level(&self, window: &mut Window) {
        let mut state = self.0.borrow_mut();
        let Some(current) = state.as_mut() else { return; };
        let Some(tree) = current.tree.as_ref() else { return; };
        let visible = tree.visible(&current.collapsed);
        let max_depth = visible
            .iter()
            .filter(|&&(idx, _)| idx > 0 && tree.nodes[idx].can_expand() && !current.collapsed.contains(&idx))
            .map(|&(_, depth)| depth)
            .max();
        let Some(target_depth) = max_depth else { return; };
        let mut changed = false;
        for (idx, depth) in visible {
            if idx > 0 && depth == target_depth && tree.nodes[idx].can_expand() && current.collapsed.insert(idx) {
                changed = true;
            }
        }
        drop(state);
        if changed {
            window.refresh();
        }
    }

    pub(crate) fn expand_all(&self, window: &mut Window) {
        let mut state = self.0.borrow_mut();
        if let Some(current) = state.as_mut() && !current.collapsed.is_empty() {
            current.collapsed.clear();
            drop(state);
            window.refresh();
        }
    }
    pub(crate) fn collapse_all(&self, window: &mut Window) {
        let mut state = self.0.borrow_mut();
        let Some(current) = state.as_mut() else { return; };
        let Some(tree) = current.tree.as_ref() else { return; };
        let mut changed = false;
        for (index, node) in tree.nodes.iter().enumerate().skip(1) {
            if node.can_expand() && current.collapsed.insert(index) {
                changed = true;
            }
        }
        drop(state);
        if changed {
            window.refresh();
        }
    }
    pub(crate) fn scroll_to_top(&self, window: &mut Window) {
        if let Some(current) = self.0.borrow().as_ref() {
            current.scroll.scroll_to_item(0, ScrollStrategy::Top);
            window.refresh();
        }
    }

    pub(crate) fn set_search(&self, query: &str) {
        let mut state = self.0.borrow_mut();
        let Some(current) = state.as_mut() else { return; };
        let Some(tree) = current.tree.clone() else { return; };
        let trimmed = query.trim();
        if current.search_query == trimmed {
            return;
        }
        current.search_query = trimmed.to_owned();
        current.search_matches.clear();
        current.active_match = None;
        if trimmed.is_empty() {
            return;
        }
        let needle = trimmed.to_lowercase();
        for (idx, node) in tree.nodes.iter().enumerate() {
            if node.label.to_lowercase().contains(&needle)
                || node.value.to_lowercase().contains(&needle)
            {
                current.search_matches.push(idx);
            }
        }
        if let Some(&first) = current.search_matches.first() {
            for &m in current.search_matches.iter().take(64) {
                for anc in tree.ancestors_of(m) {
                    current.collapsed.remove(&anc);
                }
            }
            for anc in tree.ancestors_of(first) {
                current.collapsed.remove(&anc);
            }
            current.active_match = Some(0);
            let rows = tree.visible(&current.collapsed);
            if let Some(pos) = rows.iter().position(|&(idx, _)| idx == first) {
                current.scroll.scroll_to_item(pos, ScrollStrategy::Center);
            }
        }
    }

    pub(crate) fn clear_search(&self) {
        if let Some(current) = self.0.borrow_mut().as_mut() {
            current.search_query.clear();
            current.search_matches.clear();
            current.active_match = None;
        }
    }

    pub(crate) fn step_search_state(&self, forward: bool) -> bool {
        let mut state = self.0.borrow_mut();
        let Some(current) = state.as_mut() else { return false; };
        let Some(tree) = current.tree.clone() else { return false; };
        let len = current.search_matches.len();
        if len == 0 { return false; }
        let next = match current.active_match {
            Some(i) if forward => (i + 1) % len,
            Some(i) => (i + len - 1) % len,
            None => 0,
        };
        current.active_match = Some(next);
        let target = current.search_matches[next];
        for anc in tree.ancestors_of(target) {
            current.collapsed.remove(&anc);
        }
        let rows = tree.visible(&current.collapsed);
        if let Some(pos) = rows.iter().position(|&(idx, _)| idx == target) {
            current.scroll.scroll_to_item(pos, ScrollStrategy::Center);
        }
        true
    }

    pub(crate) fn step_search(&self, forward: bool, window: &mut Window) {
        if self.step_search_state(forward) {
            window.refresh();
        }
    }

    pub(crate) fn jump_search_state(&self, one_based: usize) -> bool {
        let mut state = self.0.borrow_mut();
        let Some(current) = state.as_mut() else { return false; };
        let Some(tree) = current.tree.clone() else { return false; };
        let len = current.search_matches.len();
        if len == 0 || one_based == 0 { return false; }
        let idx = (one_based - 1).min(len - 1);
        current.active_match = Some(idx);
        let target = current.search_matches[idx];
        for anc in tree.ancestors_of(target) {
            current.collapsed.remove(&anc);
        }
        let rows = tree.visible(&current.collapsed);
        if let Some(pos) = rows.iter().position(|&(idx, _)| idx == target) {
            current.scroll.scroll_to_item(pos, ScrollStrategy::Center);
        }
        true
    }

    pub(crate) fn jump_search(&self, one_based: usize, window: &mut Window) {
        if self.jump_search_state(one_based) {
            window.refresh();
        }
    }

    pub(crate) fn search_counts(&self) -> (usize, usize) {
        let guard = self.0.borrow();
        let Some(current) = guard.as_ref() else { return (0, 0); };
        (
            current.active_match.map_or(0, |i| i + 1),
            current.search_matches.len(),
        )
    }
    pub(crate) fn is_focused(&self, window: &Window) -> bool {
        self.0.borrow().as_ref().is_some_and(|state|
            state.focus.values().any(|focus| focus.is_focused(window)))
    }

    /// Build once per admitted complete document within the tree's fixed budget.
    pub(crate) fn sync(&self, path: &Path, document: Option<&Arc<Document>>) -> bool {
        let Some(document) = document.filter(|doc| is_json(path) && !doc.source_truncated) else {
            self.clear();
            return false;
        };
        let mut state = self.0.borrow_mut();
        if let Some(current) = state.as_ref()
            && current.document.as_ptr() == Arc::as_ptr(document)
        {
            return current.tree.is_some();
        }
        let tree = model::Tree::parse(&document.source).map(Rc::new);
        let available = tree.is_some();
        let line_count = document.source.lines().count().max(1);
        let char_count = document.source.chars().count();
        *state = Some(Active {
            document: Arc::downgrade(document),
            tree,
            line_count,
            char_count,
            base: (1 << 51) + (crate::next() << 13),
            collapsed: BTreeSet::new(),
            focus: BTreeMap::new(),
            scroll: UniformListScrollHandle::new(),
            search_query: String::new(),
            search_matches: Vec::new(),
            active_match: None,
        });
        available
    }

    pub(crate) fn render(&self, theme: &ThemeSnapshot, frame: &semantic::Frame, parent: u64,
        session: u64, file: &LocatedFile, _cx: &App) -> Div {
        let active = self.0.borrow();
        let Some(state) = active.as_ref() else { return div(); };
        let Some(tree) = state.tree.clone() else { return div(); };
        let rows = tree.visible(&state.collapsed);
        let base = state.base;
        let line_count = state.line_count;
        let char_count = state.char_count;
        let scroll = state.scroll.clone();
        let active_match_node = state
            .active_match
            .and_then(|i| state.search_matches.get(i).copied());
        let match_set: Rc<BTreeSet<usize>> = Rc::new(state.search_matches.iter().copied().collect());
        drop(active);
        let theme = super::markdown_view::colors::surface(theme, theme.panel);
        let text = theme.details_font_size.max(13.);
        let row_height = (text * 1.85).max(26.);
        let total = if matches!(tree.nodes[0].kind, model::Kind::Object | model::Kind::Array) {
            tree.nodes.len() - 1
        } else { 1 };
        let status = fm_settings::localization::format("preview.catalog.total", &[("total", total.to_string())]);
        let counts = fm_settings::localization::format("{line_count} 行 · {char_count} 字符", &[("line_count", line_count.to_string()), ("char_count", char_count.to_string())]);
        let digits = rows.len().max(1).to_string().len();
        let gutter_width = (digits as f32 * (text - 1.).max(11.5) * 0.65 + 18.).max(38.);
        let gutter_divider = rgba((theme.border << 8) | 0x66);
        let gutter_ink = rgba((theme.muted << 8) | 0xb0);
        let frame = frame.clone();
        let state = self.0.clone();
        let file = file.clone();
        let row_theme = theme.clone();
        let dark = super::markdown_view::colors::dark_surface(theme.panel);
        let guide_color = rgba((theme.border << 8) | 0x66);
        let badge_fill = ui_style::blend(theme.text, theme.panel, if dark { 0.09 } else { 0.055 });
        let badge_border = rgba((theme.border << 8) | 0x88);
        let hit_fill = rgba((theme.search_hit << 8) | 0x72);
        let active_hit_fill = rgba((theme.accent << 8) | 0x26);
        let active_hit_border = rgba((theme.accent << 8) | 0xaa);
        let list = uniform_list("json-structure", rows.len(), move |visible, _, cx| {
            visible.map(|position| {
                let (index, depth) = rows[position];
                let node = &tree.nodes[index];
                let theme = &row_theme;
                let is_match = match_set.contains(&index);
                let is_active_match = active_match_node == Some(index);
                let value_seed = match node.kind {
                    model::Kind::Object | model::Kind::Array => theme.muted,
                    model::Kind::Text => if dark { 0x6bd498 } else { 0x247a4c },
                    model::Kind::Number => if dark { 0xf0a858 } else { 0xb56212 },
                    model::Kind::Literal => if dark { 0xc39bf5 } else { 0x7a49b8 },
                };
                let is_container = matches!(node.kind, model::Kind::Object | model::Kind::Array);
                let edge = (text * 0.92).clamp(11., 14.);
                let expandable = node.can_expand();
                let (expanded, focus) = {
                    let mut current = state.borrow_mut();
                    let Some(current) = current.as_mut().filter(|current| current.base == base) else {
                        return div().h(px(row_height)).into_any_element();
                    };
                    (!current.collapsed.contains(&index), expandable.then(||
                        current.focus.entry(index).or_insert_with(|| cx.focus_handle()).clone()))
                };
                let label = if node.label.is_empty() {
                    node.value.clone()
                } else {
                    format!("{}: {}", node.label, node.value)
                };
                let key_color = super::markdown_view::colors::readable(theme.accent, theme.panel, 4.5);
                let value_color = super::markdown_view::colors::readable(value_seed, theme.panel, 4.5);
                let shown_depth = depth.min(8);
                let guides = (0..shown_depth).map(|_| {
                    div().w(px(16.)).h_full().flex_none().flex().justify_center()
                        .child(div().w(px(1.)).h_full().bg(guide_color))
                });
                let value_el = if is_container {
                    div().flex_none().px(px(6.)).py(px(1.)).rounded(px(4.))
                        .border_1().border_color(badge_border).bg(rgb(badge_fill))
                        .font_family("Consolas").text_size(px((text - 1.).max(11.5)))
                        .line_height(relative(1.2))
                        .text_color(rgb(value_color))
                        .child(node.value.clone())
                        .into_any_element()
                } else {
                    div().min_w_0().flex_1().overflow_hidden().whitespace_nowrap()
                        .font_family("Consolas").text_color(rgb(value_color))
                        .child(node.value.clone())
                        .into_any_element()
                };
                let content = div().min_w_0().flex_1().flex().items_center().gap(px(4.)).overflow_hidden()
                    .when(!node.label.is_empty(), |d| {
                        d.child(div().min_w_0().max_w(relative(0.55)).overflow_hidden().whitespace_nowrap()
                            .font_family("Consolas").font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(key_color))
                            .child(node.label.clone()))
                            .child(div().flex_none().font_family("Consolas")
                                .text_color(rgb(theme.muted)).child(":"))
                    })
                    .child(value_el);
                let hint = label.clone();
                let hint_theme = theme.clone();
                let line_gutter = div()
                    .w(px(gutter_width))
                    .h_full()
                    .flex_none()
                    .pr(px(10.))
                    .mr(px(8.))
                    .flex()
                    .items_center()
                    .justify_end()
                    .border_r_1()
                    .border_color(gutter_divider)
                    .font_family("Consolas")
                    .text_size(px((text - 1.).max(11.5)))
                    .text_color(gutter_ink)
                    .child((position + 1).to_string());
                let row = div().id(("json-tree-node", index)).w_full().min_w_0().h(px(row_height))
                    .flex().items_center().pl(px(4.)).pr(px(14.))
                    .rounded(px(ui_style::CornerRadii::new(theme).row))
                    .border_1().border_color(if is_active_match { active_hit_border } else { rgba(0) })
                    .when(is_active_match, |d| d.bg(active_hit_fill))
                    .when(!is_active_match && is_match, |d| d.bg(hit_fill))
                    .hover(move |d| if is_active_match { d } else { d.bg(ui_style::role_surface(theme, ui_style::SurfaceRole::ControlHover)) })
                    .tooltip(move |_, cx| cx.new(|_| ui_style::Hint { text: hint.clone(), theme: hint_theme.clone() }).into())
                    .child(line_gutter)
                    .children(guides)
                    .child(div().w(px(18.)).h_full().flex_none().flex().items_center().justify_center()
                        .when(expandable, |d| {
                            d.child(ui_style::glyph(if expanded { Glyph::ChevronDown } else { Glyph::ChevronRight },
                                edge, theme.muted))
                        }))
                    .child(content);
                let id = base + index as u64;
                let Some(focus) = focus else {
                    return semantic::element(row, id, parent, Role::Label, label, None, None, &frame).into_any_element();
                };
                let run = Self::action(state.clone(), base, index, focus.clone());
                let mouse = run.clone();
                let keys = run.clone();
                let key_focus = focus.clone();
                let row = row.track_focus(&focus).tab_stop(true).cursor_pointer()
                    .on_click(move |event, window, cx| {
                        if !event.is_keyboard() { mouse(Action::Click, None, window, cx); }
                        cx.stop_propagation();
                    })
                    .on_key_down(move |event, window, cx| {
                        if !key_focus.is_focused(window) || event.is_held || event.keystroke.modifiers.modified() { return; }
                        let action = match event.keystroke.key.as_str() {
                            "enter" | "space" => Action::Click, "left" => Action::Collapse,
                            "right" => Action::Expand, _ => return,
                        };
                        keys(action, None, window, cx);
                        cx.stop_propagation();
                    });
                semantic::element(row, id, parent, Role::TreeItem, label,
                    Some(semantic::Route::Markdown { session, file: file.clone(),
                        kind: super::markdown_view::outline_a11y::Kind::Fold(index), run }),
                    Some(focus), &frame).expanded(expanded).into_any_element()
            }).collect()
        }).track_scroll(scroll).flex_1().min_h_0().w_full();
        div().size_full().min_h_0().min_w_0().flex().flex_col().font(ui_style::font(&theme))
            .text_size(px(text)).line_height(px(row_height)).bg(ui_style::surface(&theme, theme.panel))
            .child(div().flex_1().min_h_0().w_full().py(px(4.)).flex().flex_col().child(list))
            .child(
                super::common_header::footer_bar(&theme)
                    .child(div().flex_none().child(status))
                    .child(div().flex_none().font_family("Consolas").child(counts)),
            )
    }

    fn action(shared: Rc<RefCell<Option<Active>>>, base: u64, index: usize,
        focus: FocusHandle) -> super::markdown_view::outline_a11y::Run {
        Rc::new(move |action, _, window, cx| {
            let mut state = shared.borrow_mut();
            let Some(current) = state.as_mut().filter(|current| current.base == base) else { return false; };
            let collapse = match action {
                Action::Click => !current.collapsed.contains(&index),
                Action::Expand => false,
                Action::Collapse => true,
                Action::Focus => { drop(state); window.focus(&focus); return true; }
                _ => return false,
            };
            let changed = if collapse { current.collapsed.insert(index) } else { current.collapsed.remove(&index) };
            drop(state);
            window.focus(&focus);
            if changed { window.refresh(); }
            true
        })
    }
}
