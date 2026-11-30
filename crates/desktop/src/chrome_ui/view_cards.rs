//! Native view-menu illustrations. No image asset, web surface or second theme.
//! The surrounding MenuView row owns hit testing, focus, semantics and invocation.
use super::model::{ViewCard, ViewPreview};
use crate::ui_style;
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};

pub fn mode_height(t: &ThemeSnapshot) -> f32 {
    (super::MenuRoles::LABEL * 1.5 + t.gap * 2.).max(56.)
}

pub fn pane_height(t: &ThemeSnapshot) -> f32 {
    30. + super::MenuRoles::SECONDARY * 1.5 + t.gap * 2.
}

fn stroke(width: f32, ink: u32) -> Div {
    div()
        .w(px(width))
        .h(px(2.))
        .flex_shrink_0()
        .rounded(px(1.))
        .bg(rgb(ink))
}

fn file(t: &ThemeSnapshot, directory: bool) -> Div {
    // Same native file presenter as the directory list, at miniature diagram scale.
    super::Icon::File {
        name: "example.txt",
        directory,
    }
    .render(t, 10., t.text)
}

fn preview(kind: ViewPreview, t: &ThemeSnapshot, ink: u32) -> Div {
    let surface = div()
        .w(px(70.))
        .h(px(40.))
        .flex_shrink_0()
        .overflow_hidden()
        .p(px(3.))
        .rounded(px(4.))
        .border_1()
        .border_color(rgb(t.border))
        .bg(ui_style::role_surface(t, ui_style::SurfaceRole::Floating));
    match kind {
        ViewPreview::Details => surface
            .flex()
            .flex_col()
            .gap(px(3.))
            .children((0..3).map(|i| {
                div()
                    .h(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(3.))
                    .child(file(t, i == 0))
                    .child(stroke(20., ink))
                    .child(stroke(9., t.muted))
                    .child(stroke(9., t.muted))
            })),
        ViewPreview::List => surface.flex().gap(px(6.)).children((0..2).map(|column| {
            div()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(3.))
                .children((0..3).map(move |i| {
                    div()
                        .h(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .child(file(t, i == 0 && column == 0))
                        .child(stroke(15., ink))
                }))
        })),
        ViewPreview::Icons => surface
            .flex()
            .items_center()
            .justify_between()
            .children((0..3).map(|i| {
                div()
                    .w(px(17.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        super::Icon::File {
                            name: "example.txt",
                            directory: i == 0,
                        }
                        .render(t, 18., ink),
                    )
                    .child(stroke(14., ink))
            })),
        ViewPreview::Recursive => surface
            .flex()
            .flex_col()
            .gap(px(3.))
            .children((0..3).map(|i| {
                div()
                    .h(px(8.))
                    .ml(px(i as f32 * 10.))
                    .flex()
                    .items_center()
                    .gap(px(3.))
                    .when(i > 0, |d| {
                        d.child(
                            div()
                                .w(px(5.))
                                .h(px(7.))
                                .border_l_1()
                                .border_b_1()
                                .border_color(rgb(t.muted)),
                        )
                    })
                    .child(file(t, i < 2))
                    .child(stroke(18., ink))
            })),
    }
}

fn panes(index: usize, t: &ThemeSnapshot, ink: u32) -> Div {
    let cell = || div().flex_1().min_w_0().min_h_0().rounded(px(1.))
        .bg(ui_style::role_surface(t, ui_style::SurfaceRole::FileSelected))
        .border_1().border_color(rgb(ink));
    let preview = div().w(px(40.)).h(px(30.)).flex_shrink_0()
        .rounded(px(3.)).border_2().border_color(rgb(ink)).p(px(2.))
        .flex().gap(px(3.));
    match index {
        0 => preview.child(cell()),
        1 => preview.children([cell(), cell()]),
        2 => preview.flex_col().children([cell(), cell()]),
        3 => preview.child(cell()).child(div().flex_1().min_w_0().min_h_0()
            .flex().flex_col().gap(px(3.)).children([cell(), cell()])),
        4 => preview.flex_col().child(cell()).child(div().flex_1().min_w_0().min_h_0()
            .flex().gap(px(3.)).children([cell(), cell()])),
        5 => preview.children([cell(), cell(), cell()]),
        _ => preview.child(cell()),
    }
}

pub fn content(card: ViewCard, label: &str, enabled: bool, t: &ThemeSnapshot) -> Div {
    let ink = if enabled { t.text } else { t.muted };
    match card {
        ViewCard::Mode(kind) => div()
            .size_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(t.gap * 1.5))
            .child(preview(kind, t, ink))
            .child(div().flex_1().min_w_0().truncate().child(label.to_owned())),
        ViewCard::Pane(index) => div()
            .size_full()
            .min_w_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(t.gap * 0.5))
            .child(panes(index, t, ink))
            .child(
                div()
                    .w_full()
                    .text_center()
                    .text_size(px(super::MenuRoles::SECONDARY))
                    .line_height(px(super::MenuRoles::SECONDARY * 1.5))
                    .truncate()
                    .child(label.to_owned()),
            ),
    }
}
