//! The initial window previews three rows per group. Once the window
//! changes size, distribute its actual viewport among unfinished lists.
use super::Layout;

pub(super) const HEADER: f32 = 54.;
pub(super) const FOOTER: f32 = 66.;
pub(super) const GAP: f32 = 10.;

#[derive(Clone, Copy)]
pub(super) struct Preview {
    pub min: f32,
    pub initial: f32,
    pub max: f32,
}

impl Preview {
    pub fn new(layout: Layout, items: usize) -> Self {
        let fixed = layout.header + layout.note + 2.; // one outline, both edges
        let height = |n: usize| fixed + layout.row * n as f32;
        Self {
            min: height(1),
            initial: height(items.min(3)),
            max: height(items),
        }
    }
}

pub(super) fn chrome(count: usize) -> f32 {
    HEADER + FOOTER + GAP * (1 + count) as f32
}

// Every group keeps a complete first row. Scroll the stack if even those
// don't fit. A short list stops growing as soon as its last item fits.
pub(super) fn fit(previews: &[Preview], viewport: f32) -> Vec<f32> {
    let mut heights: Vec<_> = previews.iter().map(|p| p.min).collect();
    let mut spare = (viewport - chrome(previews.len()) - heights.iter().sum::<f32>()).floor();
    let mut order: Vec<_> = (0..previews.len()).collect();
    let room = |i: usize| previews[i].max - previews[i].min;
    order.sort_by(|&a, &b| room(a).total_cmp(&room(b)));
    for (pos, i) in order.into_iter().enumerate() {
        if spare <= 0. {
            break;
        }
        let extra = (spare / (heights.len() - pos) as f32).ceil().min(room(i));
        heights[i] += extra;
        spare -= extra;
    }
    heights
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preview(n: usize) -> Preview {
        let layout = Layout {
            header: 80.,
            row: 64.,
            note: 36.,
            footer: 66.,
            button: 36.,
            width: 572.,
            lines: n.min(6),
        };
        Preview::new(layout, n)
    }

    #[test]
    fn resizing_twelve_plus_one_adds_rows_only_to_the_long_preview() {
        let p = [preview(12), preview(1)];
        let initial = chrome(2) + p[0].initial + p[1].initial;
        assert_eq!(fit(&p, initial), [p[0].initial, p[1].max]);
        assert_eq!(fit(&p, initial + 128.), [p[0].initial + 128., p[1].max]);
        assert_eq!(fit(&p, 2000.), [p[0].max, p[1].max]);
        assert_eq!(fit(&p, 240.), [p[0].min, p[1].min]);
    }

    #[test]
    fn extra_space_is_shared_until_each_list_is_full() {
        let p = [preview(2048), preview(2), preview(9)];
        let min = chrome(3) + p.iter().map(|x| x.min).sum::<f32>();
        let h = fit(&p, min + 321.);
        assert_eq!(h[1], p[1].max);
        assert!((h[0] - h[2]).abs() <= 1.);
        assert_eq!(h.iter().sum::<f32>() + chrome(3), min + 321.);
    }
}
