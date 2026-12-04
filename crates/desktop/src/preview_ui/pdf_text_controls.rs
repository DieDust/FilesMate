//! Shared native PDF text/search toolbar. Hosts retain the real editable input,
//! focus handles, owner gates and semantic IDs; this module owns only grouping
//! and pointer presentation. Search counts always describe the whole document.
use super::pdf_text_host::{Action, OnAction, SearchStatus};
use crate::ui_style;
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Page,
    Text,
    Outline,
    Find,
    Previous,
    Next,
    SearchToggle,
    CloseSearch,
}

pub(crate) struct ControlState {
    pub kind: Kind,
    pub action: Option<Action>,
    /// Full localized accessible label, including for the short arrow buttons.
    pub label: String,
    pub selected: bool,
    pub enabled: bool,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct State {
    pub text_enabled: bool,
    pub outline_enabled: bool,
    /// Explicit Controller::search_expanded(); query/results survive collapsing.
    pub search_expanded: bool,
    pub query_focused: bool,
    pub hit_count: usize,
    /// One based; zero when no accepted document result exists.
    pub current_hit: usize,
    /// search_busy(), not unrelated page-text or outline metadata work.
    pub pending: bool,
    pub status: SearchStatus,
    /// Actual accepted scanned/pages; absent is not zero-percent progress.
    pub progress: Option<(u32, u32)>,
}

impl State {
    fn can_navigate(self) -> bool {
        !self.pending
            && matches!(
                self.status,
                SearchStatus::Complete | SearchStatus::Partial | SearchStatus::Limited
            )
            && self.current_hit > 0
            && self.current_hit <= self.hit_count
    }
    fn status_key(self) -> Option<&'static str> {
        Some(match self.status {
            SearchStatus::Idle => return None,
            SearchStatus::Queued | SearchStatus::Searching => "preview.pdf.search.searching",
            SearchStatus::Complete if self.hit_count == 0 => "preview.pdf.search.no_matches",
            SearchStatus::Complete => "preview.pdf.search.complete",
            SearchStatus::Partial => "preview.pdf.search.partial",
            SearchStatus::Limited => "preview.pdf.search.limited",
            SearchStatus::Cancelled => "preview.pdf.search.cancelled",
            SearchStatus::Failed => "preview.pdf.search.failed",
            SearchStatus::Budget => "preview.pdf.search.budget",
            SearchStatus::Invalid => "preview.pdf.search.query_invalid",
        })
    }
    fn full_status(self) -> String {
        let mut parts = Vec::new();
        if self.hit_count > 0 {
            parts.push(fm_settings::localization::format(
                "preview.pdf.text.hit_count",
                &[
                    ("index", self.current_hit.to_string()),
                    ("count", self.hit_count.to_string()),
                ],
            ));
        }
        if let Some(key) = self.status_key() {
            parts.push(tr(key));
        }
        if let Some((scanned, pages)) = self.progress {
            parts.push(fm_settings::localization::format(
                "preview.pdf.search.progress",
                &[
                    ("scanned", scanned.to_string()),
                    ("pages", pages.to_string()),
                ],
            ));
        }
        parts.join(" · ")
    }
    fn caption(self) -> String {
        if self.pending {
            return "\u{2026}".into();
        }
        if self.hit_count > 0 {
            let warning = if matches!(self.status, SearchStatus::Partial | SearchStatus::Limited) {
                "!"
            } else {
                ""
            };
            return format!("{}/{}{warning}", self.current_hit, self.hit_count);
        }
        match self.status {
            SearchStatus::Idle => "\u{2014}".into(),
            SearchStatus::Complete => "0".into(),
            SearchStatus::Queued | SearchStatus::Searching => "\u{2026}".into(),
            _ => "!".into(),
        }
    }
}

fn tr(key: &'static str) -> String {
    fm_settings::localization::tr(key).to_string()
}

fn control(
    theme: &ThemeSnapshot,
    kind: Kind,
    popup_mode_width: Option<f32>,
    state: State,
    on_action: &OnAction,
    decorate: &mut impl FnMut(Stateful<Div>, ControlState) -> AnyElement,
) -> AnyElement {
    let popup = popup_mode_width.is_some();
    let (key, action, selected, enabled) = match kind {
        Kind::Page => (
            "preview.pdf.view.page",
            Action::ShowPage,
            !state.text_enabled,
            true,
        ),
        Kind::Text => (
            "preview.pdf.text.show",
            Action::ToggleText,
            state.text_enabled,
            true,
        ),
        Kind::Outline => (
            "preview.pdf.outline.show",
            Action::ToggleOutline,
            state.outline_enabled,
            true,
        ),
        Kind::SearchToggle => (
            "preview.pdf.search.find_document",
            Action::ToggleSearch,
            state.search_expanded,
            true,
        ),
        Kind::Find => (
            "preview.pdf.search.find_document",
            Action::Find,
            false,
            true,
        ),
        Kind::CloseSearch => ("preview.find.close", Action::ToggleSearch, false, true),
        Kind::Previous => (
            "preview.pdf.text.previous_hit",
            Action::PreviousHit,
            false,
            state.can_navigate(),
        ),
        Kind::Next => (
            "preview.pdf.text.next_hit",
            Action::NextHit,
            false,
            state.can_navigate(),
        ),
    };
    let mut label = tr(key);
    if kind == Kind::SearchToggle && !state.search_expanded {
        let status = state.full_status();
        if !status.is_empty() {
            label.push_str(" \u{00b7} ");
            label.push_str(&status);
        }
    }
    use crate::ui_catalog::Glyph;
    let icon = match kind {
        Kind::Find => Some(Glyph::Search),
        Kind::Previous => Some(Glyph::Up),
        Kind::Next => Some(Glyph::Down),
        Kind::SearchToggle => Some(Glyph::Search),
        Kind::CloseSearch => Some(Glyph::Close),
        _ => None,
    };
    let caption = label.clone();
    let hint = label.clone();
    let hint_theme = theme.clone();
    let click = on_action.clone();
    let mode = matches!(kind, Kind::Page | Kind::Text | Kind::Outline);
    let toggle = kind == Kind::SearchToggle;
    let segmented = popup && matches!(kind, Kind::Page | Kind::Text);
    let segment_color = if selected { theme.selected } else { super::common_header::chrome_color(theme) };
    let ink = if segmented {
        super::markdown_view::colors::readable(if selected { theme.accent } else { theme.text }, segment_color, 4.5)
    } else if enabled { theme.text } else { theme.muted };
    let hover_ink = super::markdown_view::colors::readable(theme.accent, segment_color, 4.5);
    let row = div()
        .id(("pdf-text-toolbar", kind as usize))
        .h(px(28.))
        .min_w_0()
        .px(px(if mode {
            3.
        } else if toggle {
            4.
        } else {
            0.
        }))
        .flex()
        .items_center()
        .justify_center()
        .when(mode, |d| d.w(px(popup_mode_width.unwrap_or(56.))).flex_shrink_0())
        .when(!mode, |d| d.flex_shrink_0())
        .when(toggle, |d| d.w(px(28.)))
        .when(!mode && !toggle, |d| d.w(px(28.)))
        .whitespace_nowrap()
        .rounded(px(crate::ui_style::CornerRadii::new(theme).control))
        .border_1()
        .border_color(if selected && !segmented {
            rgb(theme.border).into()
        } else {
            transparent_black()
        })
        .text_color(rgb(ink))
        .when(selected && segmented, |d| d.font_weight(FontWeight::SEMIBOLD))
        .when(selected && !segmented, |d| {
            d.bg(ui_style::role_surface(
                theme,
                ui_style::SurfaceRole::FileSelected,
            ))
        })
        .when(enabled, |d| {
            d.cursor_pointer().hover(|d| {
                if segmented { d.text_color(rgb(hover_ink)) }
                else { d.bg(ui_style::role_surface(theme, ui_style::SurfaceRole::ControlHover)) }
            })
        })
        .tooltip(move |_, cx| {
            cx.new(|_| ui_style::Hint {
                text: hint.clone(),
                theme: hint_theme.clone(),
            })
            .into()
        })
        .when(enabled, |d| {
            d.on_click(move |event, window, cx| {
                if !event.is_keyboard() {
                    click(action, window, cx);
                }
                cx.stop_propagation();
            })
        })
        .child(if let Some(icon) = icon {
            ui_style::glyph(icon, 16., if !enabled { theme.muted } else if selected { theme.accent } else { theme.text }).into_any_element()
        } else {
            div()
                .w_full()
                .min_w_0()
                .truncate()
                .text_center()
                .child(caption).into_any_element()
        });
    decorate(
        row,
        ControlState {
            kind,
            action: Some(action),
            label,
            selected,
            enabled,
        },
    )
}

/// Hosts supply the real semantic Input and command decorators. The optional
/// search tools occupy one bounded 28-DIP row; collapsing retains status on the
/// real SearchToggle caption/tooltip rather than creating a hidden status node.
pub(crate) fn toolbar(
    theme: &ThemeSnapshot,
    state: State,
    query: AnyElement,
    on_action: OnAction,
    decorate_control: impl FnMut(Stateful<Div>, ControlState) -> AnyElement,
    decorate_status: impl FnOnce(Div, String) -> AnyElement,
) -> AnyElement {
    let parts = parts(theme,state,query,on_action,decorate_control,decorate_status,None);
    div().w_full().min_w_0().flex().flex_col().flex_shrink_0().gap(px(theme.gap * 0.6))
        .font(ui_style::font(theme)).text_size(px(ui_style::Typography::BODY)).text_color(rgb(theme.text))
        .child(div().w_full().min_w_0().h(px(28.)).flex().items_center().gap(px(3.))
            .children(parts.modes).child(div().flex_1().min_w_0()).child(parts.toggle))
        .children(parts.search).into_any_element()
}

pub(crate) struct Parts {
    pub modes: [AnyElement; 2],
    pub showing_text: bool,
    pub toggle: AnyElement,
    pub search: Option<AnyElement>,
}

pub(crate) fn parts(
    theme: &ThemeSnapshot,
    state: State,
    query: AnyElement,
    on_action: OnAction,
    mut decorate_control: impl FnMut(Stateful<Div>, ControlState) -> AnyElement,
    decorate_status: impl FnOnce(Div, String) -> AnyElement,
    popup_mode_width: Option<f32>,
) -> Parts {
    let popup = popup_mode_width.is_some();
    let modes = [Kind::Page, Kind::Text].map(|kind| control(theme, kind, popup_mode_width, state, &on_action, &mut decorate_control));
    let toggle = control(theme, Kind::SearchToggle, popup_mode_width, state, &on_action, &mut decorate_control);
    let search = state.search_expanded.then(|| {
        let full_status = state.full_status();
        let hint = full_status.clone();
        let hint_theme = theme.clone();
        let status = div()
            .w(px(if popup {72.} else {40.}))
            .h(px(28.))
            .min_w_0()
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(ui_style::Typography::HELP))
            .child(
                div()
                    .id("pdf-text-search-status")
                    .w_full()
                    .min_w_0()
                    .truncate()
                    .text_center()
                    .tooltip(move |_, cx| {
                        cx.new(|_| ui_style::Hint {
                            text: hint.clone(),
                            theme: hint_theme.clone(),
                        })
                        .into()
                    })
                    .child(state.caption()),
            );
        let status = (!full_status.is_empty()).then(|| decorate_status(status, full_status));
        let border = if state.query_focused { rgb(theme.accent) }
            else { super::common_header::divider_color(theme) };
        let search = div()
            .w_full()
            .max_w(px(364.))
            .min_w_0()
            .h(px(crate::input::PREVIEW_FIND_HEIGHT + 6.))
            .px(px(3.))
            .flex()
            .items_center()
            .flex_shrink_0()
            .whitespace_nowrap()
            .gap(px(2.))
            .rounded(px(ui_style::CornerRadii::new(theme).control))
            .border_1().border_color(border)
            .bg(ui_style::surface(theme, theme.panel))
            .child(control(
                theme,
                Kind::Find,
                popup_mode_width,
                state,
                &on_action,
                &mut decorate_control,
            ))
            .child(div().min_w_0().flex_1().h(px(crate::input::PREVIEW_FIND_HEIGHT)).child(query))
            .children(status)
            .child(control(
                theme,
                Kind::Previous,
                popup_mode_width,
                state,
                &on_action,
                &mut decorate_control,
            ))
            .child(control(
                theme,
                Kind::Next,
                popup_mode_width,
                state,
                &on_action,
                &mut decorate_control,
            ))
            .child(div().flex_none().w(px(1.)).h(px(16.)).bg(super::common_header::divider_color(theme)))
            .child(control(theme, Kind::CloseSearch, popup_mode_width, state, &on_action, &mut decorate_control));
        let search_row = div().w_full().min_w_0().flex().items_center().justify_end()
            .when(popup,|d|d.px(px(theme.gap * 1.25)).py(px(theme.gap * 0.5))
                .bg(ui_style::surface(theme, super::common_header::chrome_color(theme)))
                .border_b_1().border_color(super::common_header::divider_color(theme)))
            .child(search);
        search_row.into_any_element()
    });
    Parts { modes, showing_text:state.text_enabled, toggle, search }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    fn state(status: SearchStatus, count: usize, current: usize) -> State {
        State {
            text_enabled: false,
            outline_enabled: false,
            search_expanded: true,
            query_focused: false,
            hit_count: count,
            current_hit: current,
            pending: false,
            status,
            progress: None,
        }
    }

    #[test]
    fn navigation_requires_an_accepted_global_result_and_one_based_current_hit() {
        for status in [
            SearchStatus::Complete,
            SearchStatus::Partial,
            SearchStatus::Limited,
        ] {
            assert!(state(status, 10_000, 9_999).can_navigate());
            assert!(!state(status, 10_000, 0).can_navigate());
            assert!(!state(status, 10_000, 10_001).can_navigate());
            assert!(!state(status, 0, 0).can_navigate());
        }
        for status in [
            SearchStatus::Idle,
            SearchStatus::Queued,
            SearchStatus::Searching,
            SearchStatus::Cancelled,
            SearchStatus::Failed,
            SearchStatus::Budget,
            SearchStatus::Invalid,
        ] {
            assert!(!state(status, 3, 1).can_navigate());
        }
        let mut pending = state(SearchStatus::Complete, 3, 1);
        pending.pending = true;
        assert!(!pending.can_navigate());
    }

    #[test]
    fn partial_or_limited_empty_search_never_claims_no_document_matches() {
        assert_eq!(
            state(SearchStatus::Complete, 0, 0).status_key(),
            Some("preview.pdf.search.no_matches")
        );
        assert_eq!(
            state(SearchStatus::Partial, 0, 0).status_key(),
            Some("preview.pdf.search.partial")
        );
        assert_eq!(
            state(SearchStatus::Limited, 0, 0).status_key(),
            Some("preview.pdf.search.limited")
        );
    }
}
