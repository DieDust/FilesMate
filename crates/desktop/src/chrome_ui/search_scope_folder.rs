//! Search-scope symbols. Both scopes share one outer silhouette.
use gpui::{prelude::*, *};

pub(super) fn render(side: f32, ink: u32, accent_fill: Option<u32>) -> Div {
    div().relative().size(px(side)).flex_none().child(canvas(
        |bounds, _, _| bounds,
        move |_, bounds, window, _| {
            // Use one outer contour at every scale. Hollow scopes show the surface through the inset.
            let mut path = PathBuilder::fill().with_style(PathStyle::Fill(
                FillOptions::default().with_fill_rule(FillRule::EvenOdd),
            ));
            trace(&mut path, bounds, side, 0.);
            if accent_fill.is_none() {
                trace(&mut path, bounds, side, 1.45);
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, rgb(ink));
            }
            if let Some(accent) = accent_fill {
                // The opaque foreground beneath the inset avoids an antialiased seam.
                let mut inside = PathBuilder::fill();
                trace(&mut inside, bounds, side, 1.45);
                if let Ok(path) = inside.build() {
                    window.paint_path(path, rgb(accent));
                }
            }
        },
    ).size_full())
}

fn trace(path: &mut PathBuilder, bounds: Bounds<Pixels>, side: f32, inset: f32) {
    let p = |x, y| point(bounds.left() + px(x * side / 20.), bounds.top() + px(y * side / 20.));
    let left = 1.55 + inset;
    let right = 18.45 - inset;
    let top = 3.15 + inset;
    let shelf = 6.05 + inset;
    let bottom = 16.85 - inset;
    let radius = (2.35 - inset).max(0.75);
    let tab_end = 7.45 - inset * 0.30;
    let slope_end = tab_end + 2.7;
    path.move_to(p(left + radius, top));
    path.line_to(p(tab_end - 0.55, top));
    path.curve_to(p(tab_end + 0.55, top + 0.52), p(tab_end + 0.25, top));
    path.line_to(p(slope_end - 0.55, shelf - 0.50));
    path.curve_to(p(slope_end + 0.55, shelf), p(slope_end - 0.30, shelf));
    path.line_to(p(right - radius, shelf));
    path.curve_to(p(right, shelf + radius), p(right, shelf));
    path.line_to(p(right, bottom - radius));
    path.curve_to(p(right - radius, bottom), p(right, bottom));
    path.line_to(p(left + radius, bottom));
    path.curve_to(p(left, bottom - radius), p(left, bottom));
    path.line_to(p(left, top + radius));
    path.curve_to(p(left + radius, top), p(left, top));
    path.close();
}
