//! View-owned candidate layouts. Keep the public baseline layout as the default.
pub const MAX_COVERS: usize = 3;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Candidate {
    #[default]
    Partition,
    LightOverlap,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slot {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}
pub fn layout(edge: f32, count: usize) -> [Option<Slot>; MAX_COVERS] {
    variant(Candidate::Partition, edge, count)
}
pub fn variant(candidate: Candidate, edge: f32, count: usize) -> [Option<Slot>; MAX_COVERS] {
    let mut slots = [None; MAX_COVERS];
    if !edge.is_finite() || edge < 48. {
        return slots;
    }
    let edge = edge.min(256.);
    let count = count.min(MAX_COVERS);
    if count == 0 {
        return slots;
    }
    let slot = |x: f32, y: f32, w: f32, h: f32| {
        Some(Slot {
            x: x * edge,
            y: y * edge,
            width: w * edge,
            height: h * edge,
        })
    };
    if candidate == Candidate::LightOverlap && count > 1 {
        if count == 2 {
            slots[0] = slot(0.08, 0.34, 0.62, 0.45);
            slots[1] = slot(0.30, 0.39, 0.62, 0.45);
        } else {
            for (i, s) in slots.iter_mut().enumerate() {
                *s = slot(0.08 + i as f32 * 0.20, 0.33 + i as f32 * 0.05, 0.44, 0.38);
            }
        }
        return slots;
    }
    let (left, top, width, height, gap) = (0.09, 0.35, 0.82, 0.47, 0.035);
    match count {
        1 => slots[0] = slot(left, top, width, height),
        2 => {
            let half = (width - gap) / 2.;
            slots[0] = slot(left, top, half, height);
            slots[1] = slot(left + half + gap, top, half, height);
        }
        _ => {
            let lead = (width - gap) * 0.56;
            let side = width - gap - lead;
            let half = (height - gap) / 2.;
            slots[0] = slot(left, top, lead, height);
            slots[1] = slot(left + lead + gap, top, side, half);
            slots[2] = slot(left + lead + gap, top + half + gap, side, half);
        }
    }
    slots
}
pub fn paint_order(candidate: Candidate, count: usize) -> Vec<usize> {
    let mut order = (0..count.min(MAX_COVERS)).collect::<Vec<_>>();
    if candidate == Candidate::LightOverlap {
        order.reverse();
    }
    order
}
fn area(s: Slot) -> f32 {
    s.width * s.height
}
fn intersect(a: Slot, b: Slot) -> Option<Slot> {
    let x = a.x.max(b.x);
    let y = a.y.max(b.y);
    let right = (a.x + a.width).min(b.x + b.width);
    let bottom = (a.y + a.height).min(b.y + b.height);
    (right > x && bottom > y).then_some(Slot {
        x,
        y,
        width: right - x,
        height: bottom - y,
    })
}
/// Rectangle measurement only: excludes corner radii, borders and folder alpha pixels.
pub fn visible_fractions(candidate: Candidate, edge: f32, count: usize) -> [Option<f32>; 3] {
    let slots = variant(candidate, edge, count);
    let order = paint_order(candidate, count);
    let mut result = [None; 3];
    for (position, &index) in order.iter().enumerate() {
        let Some(s) = slots[index] else {
            continue;
        };
        let mut covered = 0.;
        let covers = order[position + 1..]
            .iter()
            .filter_map(|i| slots[*i].and_then(|c| intersect(s, c)))
            .collect::<Vec<_>>();
        for cover in &covers {
            covered += area(*cover);
        }
        if covers.len() == 2 {
            if let Some(common) = intersect(covers[0], covers[1]) {
                covered -= area(common);
            }
        }
        result[index] = Some((1. - covered / area(s)).clamp(0., 1.));
    }
    result
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn actual_counts_are_zero_one_two_three_without_padding_or_duplicates() {
        for candidate in [Candidate::Partition, Candidate::LightOverlap] {
            for edge in [48., 96., 192., 256.] {
                for n in 0..=7 {
                    let slots = variant(candidate, edge, n);
                    assert_eq!(slots.into_iter().flatten().count(), n.min(3));
                    for s in slots.into_iter().flatten() {
                        assert!(
                            s.x >= 0.
                                && s.y >= 0.
                                && s.width > 0.
                                && s.height > 0.
                                && s.x + s.width <= edge
                                && s.y + s.height <= edge
                        );
                    }
                    assert_eq!(paint_order(candidate, n).len(), n.min(3));
                }
            }
        }
        assert_eq!(layout(32., 3), [None; 3]);
    }
    #[test]
    fn partition_never_occludes_and_overlap_exposes_each_real_image() {
        for n in 1..=3 {
            assert!(
                visible_fractions(Candidate::Partition, 96., n)
                    .into_iter()
                    .flatten()
                    .all(|v| (v - 1.).abs() < 0.001)
            );
            assert!(
                visible_fractions(Candidate::LightOverlap, 96., n)
                    .into_iter()
                    .flatten()
                    .all(|v| v > 0.42)
            );
        }
        assert_eq!(
            variant(Candidate::Partition, 96., 1),
            variant(Candidate::LightOverlap, 96., 1)
        );
    }
    #[test]
    fn emit_native_candidate_metrics() {
        for edge in [48., 96., 192.] {
            for n in 1..=3 {
                for candidate in [Candidate::Partition, Candidate::LightOverlap] {
                    println!(
                        "COVER_METRIC {:?} edge={} count={} fractions={:?} slots={:?}",
                        candidate,
                        edge,
                        n,
                        visible_fractions(candidate, edge, n),
                        variant(candidate, edge, n)
                    );
                }
            }
        }
    }
}
