use crate::ui_style::{self, blend};
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};

#[derive(Clone, Copy)]
pub(super) enum Destination {
    Home,
    Cloud,
    Recycle,
    Tools,
}

pub(super) fn render(symbol: Destination, side: f32, theme: &ThemeSnapshot) -> Div {
    let edge = blend(theme.accent, theme.text, 0.68);
    let face = blend(theme.accent, theme.panel, 0.25);
    let detail = blend(theme.accent, theme.panel, 0.55);
    if matches!(symbol, Destination::Tools) {
        return div().size(px(side)).flex_none().flex().items_center().justify_center()
            .rounded(px(side * 0.25)).bg(rgb(face))
            .child(ui_style::glyph(crate::ui_catalog::Glyph::Settings, side * 0.77, edge));
    }
    div().size(px(side)).flex_none().child(canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let p = |x: f32, y: f32| point(
                bounds.left() + px(x * side / 20.),
                bounds.top() + px(y * side / 20.),
            );
            for fill in [true, false] {
                let mut path = if fill { PathBuilder::fill() } else { PathBuilder::stroke(px((side * 0.072).max(1.))) };
                match symbol {
                    Destination::Home => {
                        path.move_to(p(2.2, 9.4));
                        path.line_to(p(9.15, 3.2));
                        path.curve_to(p(10.85, 3.2), p(10., 2.5));
                        path.line_to(p(17.8, 9.4));
                        path.line_to(p(17.8, 10.25));
                        path.line_to(p(16.15, 10.25));
                        path.line_to(p(16.15, 16.25));
                        path.curve_to(p(15.2, 17.2), p(16.15, 17.2));
                        path.line_to(p(11.75, 17.2));
                        path.line_to(p(11.75, 12.5));
                        path.line_to(p(8.25, 12.5));
                        path.line_to(p(8.25, 17.2));
                        path.line_to(p(4.8, 17.2));
                        path.curve_to(p(3.85, 16.25), p(3.85, 17.2));
                        path.line_to(p(3.85, 10.25));
                        path.line_to(p(2.2, 10.25));
                        path.close();
                    }
                    Destination::Cloud => {
                        path.move_to(p(5.35, 16.05));
                        path.curve_to(p(1.9, 12.55), p(1.9, 16.05));
                        path.curve_to(p(5.15, 9.05), p(1.9, 9.65));
                        path.curve_to(p(10.1, 4.1), p(5.8, 4.1));
                        path.curve_to(p(15.15, 8.8), p(14.3, 4.1));
                        path.curve_to(p(18.2, 12.5), p(18.2, 9.15));
                        path.curve_to(p(14.9, 16.05), p(18.2, 16.05));
                        path.close();
                    }
                    Destination::Recycle => {
                        path.move_to(p(4.65, 5.75));
                        path.line_to(p(15.35, 5.75));
                        path.line_to(p(14.4, 15.85));
                        path.curve_to(p(13.2, 17.15), p(14.3, 17.15));
                        path.line_to(p(6.8, 17.15));
                        path.curve_to(p(5.6, 15.85), p(5.7, 17.15));
                        path.close();
                    }
                    Destination::Tools => return,
                }
                if let Ok(path) = path.build() { window.paint_path(path, rgb(if fill { face } else { edge })); }
            }
            if matches!(symbol, Destination::Recycle) {
                let mut path = PathBuilder::stroke(px((side * 0.072).max(1.)));
                path.move_to(p(3.35, 5.55));
                path.line_to(p(16.65, 5.55));
                path.move_to(p(8., 5.35));
                path.line_to(p(8., 3.5));
                path.line_to(p(12., 3.5));
                path.line_to(p(12., 5.35));
                if let Ok(path) = path.build() { window.paint_path(path, rgb(edge)); }
                for x in [8.55, 11.45] {
                    let div = Bounds::new(p(x - 0.45, 8.25), size(px(side * 0.045), px(side * 0.325)));
                    window.paint_quad(fill(div, rgb(detail)).corner_radii(px(side * 0.023)));
                }
            }
        },
    ).size_full())
}
