//! Search decoration is painted from the glyph positions on the already-shaped line.
use gpui::*;
use std::ops::Range;

#[derive(Default, Clone)]
pub(crate) struct SearchInk {
    pub ranges: Vec<Range<usize>>,
    pub accent: Option<Hsla>,
}

impl SearchInk {
    pub(crate) fn new(ranges: Vec<Range<usize>>, color: Hsla) -> Self {
        Self { ranges, accent: Some(color) }
    }

    pub(crate) fn paint(&self, line: &ShapedLine, ranges: &[Range<usize>],
        origin: Point<Pixels>, line_height: Pixels, window: &mut Window) {
        let Some(mut color) = self.accent else { return };
        if ranges.is_empty() {return}
        color.a *= 0.30;
        let height=(line.ascent+line.descent+px(1.)).min(line_height).max(px(1.));
        let top=origin.y + (line_height-height)/2.;
        for r in ranges {
            if r.is_empty() || line.text.get(r.clone()).is_none() { continue }
            let start=line.x_for_index(r.start);
            let end=line.x_for_index(r.end);
            let width=(end-start).abs();
            if width<=px(0.) {continue}
            let bounds=Bounds::new(point(origin.x+start.min(end),top), size(width,height));
            let radius=px(3.).min(width/2.).min(height/2.);
            window.paint_quad(fill(bounds,color).corner_radii(radius));
        }
    }
}
