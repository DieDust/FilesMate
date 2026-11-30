use crate::ui_icons;
use fm_settings::search_preferences::GlobalSearchMode;
use gpui::{prelude::*, *};

/// Use the FilesMate folder and page art at a consistent optical size. The
/// combined mark leaves the top of the page visible behind the folder.
pub(super) fn render(mode: GlobalSearchMode, side: f32) -> Div {
    let mark = div()
        .size(px(side))
        .relative()
        .flex_none()
        .flex()
        .items_center()
        .justify_center();
    match mode {
        GlobalSearchMode::Files => mark.child(ui_icons::bundled_file_icon("", true, side)),
        GlobalSearchMode::Text => mark.child(document(side)),
        GlobalSearchMode::Both => mark
            .child(
                div().absolute().top_0().left_0()
                    .child(document(side * 0.84)),
            )
            .child(
                div().absolute().right_0().bottom_0()
                    .child(ui_icons::bundled_file_icon("", true, side * 0.76)),
            ),
    }
}

fn document(side: f32) -> Div {
    div().size(px(side)).flex_none().child(canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let unit = px(side / 20.);
            let p = |x, y| point(bounds.left() + unit * x, bounds.top() + unit * y);
            let mut sheet = PathBuilder::fill();
            sheet.move_to(p(5.4, 1.7));
            sheet.line_to(p(11.5, 1.7));
            sheet.line_to(p(17.1, 7.1));
            sheet.line_to(p(17.1, 16.1));
            sheet.curve_to(p(14.9, 18.3), p(17.1, 18.3));
            sheet.line_to(p(5.4, 18.3));
            sheet.curve_to(p(3.2, 16.1), p(3.2, 18.3));
            sheet.line_to(p(3.2, 3.9));
            sheet.curve_to(p(5.4, 1.7), p(3.2, 1.7));
            sheet.close();
            if let Ok(path) = sheet.build() {
                window.paint_path(path, linear_gradient(155.,
                    linear_color_stop(rgb(0xf8fbff), 0.),
                    linear_color_stop(rgb(0xb6cce6), 1.)));
            }

            let mut fold = PathBuilder::fill();
            fold.move_to(p(11.5, 1.7));
            fold.line_to(p(17.1, 7.1));
            fold.line_to(p(12.7, 7.1));
            fold.curve_to(p(11.5, 5.9), p(11.5, 7.1));
            fold.close();
            if let Ok(path) = fold.build() {
                window.paint_path(path, rgb(0x8eacd2));
            }

            for (y, length) in [(8.7, 7.9), (11.5, 7.9), (14.3, 5.3)] {
                window.paint_quad(fill(Bounds::new(p(6., y), size(unit * length, unit * 1.3)),
                    rgb(0x51749d)).corner_radii(unit * 0.65));
            }
        },
    ).size_full())
}
