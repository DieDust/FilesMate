//! Shared native PDF text/search toolbar. Hosts retain the real editable input,
//! focus handles, owner gates and semantic IDs; this module owns only grouping
//! and pointer presentation. Search counts always describe the whole document.
use super::pdf_text_host::{Action, OnAction, SearchStatus};
use crate::ui_style;
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Find,
    Previous,
    Next,
    SearchToggle,
    CloseSearch,
}

pub(crate) struct ControlState {
    pub kind: Kind,
    pub action: Action,
    /// Full localized accessible label, including for the short arrow buttons.
    pub label: String,
    pub selected: bool,
    pub enabled: bool,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct State {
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
    state: State,
    on_action: &OnAction,
    decorate: &mut impl FnMut(Stateful<Div>, ControlState) -> AnyElement,
) -> AnyElement {
    use crate::ui_catalog::Glyph;
    let (key, action, glyph) = match kind {
        Kind::SearchToggle => ("preview.pdf.search.find_document", Action::ToggleSearch, Glyph::Search),
        Kind::Find => ("preview.pdf.search.find_document", Action::Find, Glyph::Search),
        Kind::CloseSearch => ("preview.find.close", Action::ToggleSearch, Glyph::Close),
        Kind::Previous => ("preview.pdf.text.previous_hit", Action::PreviousHit, Glyph::Up),
        Kind::Next => ("preview.pdf.text.next_hit", Action::NextHit, Glyph::Down),
    };
    let selected = kind == Kind::SearchToggle && state.search_expanded;
    let enabled = !matches!(kind, Kind::Previous | Kind::Next) || state.can_navigate();
    let mut label = tr(key);
    if kind == Kind::SearchToggle && !selected {
        let status = state.full_status();
        if !status.is_empty() {
            label.push_str(" · ");
            label.push_str(&status);
        }
    }
    let hint = label.clone();
    let hint_theme = theme.clone();
    let click = on_action.clone();
    let icon_color = if !enabled { theme.disabled } else if selected { theme.accent } else { theme.text };
    let face = ui_style::button::Face::new(
        theme,
        if selected { ui_style::button::Tone::Selected } else { ui_style::button::Tone::Quiet },
        enabled,
    );
    let row = face.feedback(div().id(("pdf-text-toolbar", kind as usize)).size(px(if kind == Kind::SearchToggle { 28. } else { 26. }))
        .flex().flex_none().items_center().justify_center()
        .rounded(px(ui_style::CornerRadii::new(theme).control))
        .when(selected, |d| d.bg(rgb(face.fill))))
        .tooltip(move |_, cx| cx.new(|_| ui_style::Hint { text: hint.clone(), theme: hint_theme.clone() }).into())
        .when(enabled, |d| d.on_click(move |event, window, cx| {
            if !event.is_keyboard() { click(action, window, cx); }
            cx.stop_propagation();
        }))
        .child(ui_style::glyph(glyph, 13., icon_color));
    decorate(row, ControlState { kind, action, label, selected, enabled })
}

pub(crate) struct Parts {
    pub toggle: AnyElement,
    pub search: Option<AnyElement>,
}

/// Hosts provide the editable input and semantic routes. The search row exists
/// only while expanded, and the closed toggle carries the last search status.
pub(crate) fn parts(
    theme: &ThemeSnapshot,
    state: State,
    query: AnyElement,
    on_action: OnAction,
    mut decorate_control: impl FnMut(Stateful<Div>, ControlState) -> AnyElement,
    decorate_status: impl FnOnce(Div, String) -> AnyElement,
    wide_status: bool,
) -> Parts {
    let toggle = control(theme, Kind::SearchToggle, state, &on_action, &mut decorate_control);
    let search = state.search_expanded.then(|| {
        let full_status = state.full_status();
        let hint = full_status.clone();
        let hint_theme = theme.clone();
        let status = div()
            .w(px(if wide_status {72.} else {40.}))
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
            .max_w(px(380.))
            .min_w_0()
            .h(px(crate::input::PREVIEW_FIND_HEIGHT + 6.))
            .px(px(4.))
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
                state,
                &on_action,
                &mut decorate_control,
            ))
            .child(div().min_w_0().flex_1().h(px(crate::input::PREVIEW_FIND_HEIGHT)).child(query))
            .children(status.map(|status| div().font_family("Consolas").text_color(rgb(theme.muted)).child(status)))
            .child(control(
                theme,
                Kind::Previous,
                state,
                &on_action,
                &mut decorate_control,
            ))
            .child(control(
                theme,
                Kind::Next,
                state,
                &on_action,
                &mut decorate_control,
            ))
            .child(div().flex_none().w(px(1.)).h(px(14.)).mx(px(2.)).bg(super::common_header::divider_color(theme)))
            .child(control(theme, Kind::CloseSearch, state, &on_action, &mut decorate_control));
        let search_row = div().w_full().min_w_0().flex().items_center().justify_end()
            .child(search);
        search_row.into_any_element()
    });
    Parts { toggle, search }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    fn state(status: SearchStatus, count: usize, current: usize) -> State {
        State {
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
