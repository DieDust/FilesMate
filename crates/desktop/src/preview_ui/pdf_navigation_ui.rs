//! The reading drawer and its single header control are shared by both hosts.
use super::{body_style, markdown_view::layout::Navigation, pdf_navigation as model, pdf_text_host::{Action, OnAction}};
use crate::{ui_catalog::Glyph, ui_style};
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};

pub(crate) struct Control {
    pub label: &'static str,
    pub expanded: bool,
}

pub(crate) fn control(theme: &ThemeSnapshot, state: &model::State, on_action: &OnAction,
    decorate: impl FnOnce(Stateful<Div>, Control) -> AnyElement) -> AnyElement {
    let expanded = state.open();
    let label = fm_settings::localization::tr(if expanded {
        "preview.pdf.navigation.hide"
    } else { "preview.pdf.navigation.show" });
    // Segoe Fluent's OpenPane (\u{e8a0}) arrow points LEFT (collapse left drawer)
    // and ClosePane (\u{e89f}) arrow points RIGHT (expand left drawer).
    let glyph = if expanded { Glyph::OpenPane } else { Glyph::ClosePane };
    let run = on_action.clone();
    let hint_theme = theme.clone();
    let face = ui_style::button::Face::new(
        theme,
        if expanded { ui_style::button::Tone::Selected } else { ui_style::button::Tone::Quiet },
        true,
    );
    let ink = if expanded {
        super::markdown_view::colors::readable(theme.accent, face.fill, 4.5)
    } else {
        face.ink
    };
    let visual = face.feedback(div().id("pdf-left-navigation").size(px(28.)).flex_none().flex()
        .items_center().justify_center()
        .rounded(px(ui_style::CornerRadii::new(theme).control))
        .when(expanded, |d| d.bg(rgb(face.fill))))
        .tooltip(move |_, cx| cx.new(|_| ui_style::Hint { text: label.to_owned(), theme: hint_theme.clone() }).into())
        .on_click(move |event, w, cx| {
            if !event.is_keyboard() { run(Action::ToggleNavigation, w, cx); }
            cx.stop_propagation();
        })
        .child(ui_style::glyph(glyph, 13.5, ink));
    decorate(visual, Control { label, expanded })
}

pub(crate) fn compose_compact(body: AnyElement, content: AnyElement, plan: Navigation, theme: &ThemeSnapshot) -> Div {
    let row = body_style::workspace(theme).relative().flex().size_full()
        .flex_1().min_h_0().min_w_0().overflow_hidden();
    let body = div().flex().flex_col().flex_1().min_w_0().min_h_0().h_full().overflow_hidden().child(body);
    if plan.drawn <= 0. { return row.child(body); }
    let panel = div().w(px(plan.drawn)).h_full().min_w_0().min_h_0().flex_none().flex().flex_col()
        .bg(rgb(body_style::navigation_color(theme))).border_r_1()
        .border_color(body_style::navigation_border(theme)).occlude()
        .when(plan.overlay, |d| d.shadow(ui_style::elevation::shadows(theme, ui_style::elevation::Elevation::Popover)))
        .child(div().flex().flex_col().flex_1().min_h_0().min_w_0().w_full()
            .p(px(theme.gap * 0.5)).overflow_hidden().child(content));
    if plan.overlay { row.child(body).child(panel.absolute().left_0().top_0()) }
    else { row.child(panel).child(body) }
}
