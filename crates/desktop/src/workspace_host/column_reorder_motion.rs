use super::column_layout::reordered;
use crate::insertion_policy::Tween;
use fm_settings::Column;
use std::time::Instant;

#[derive(Clone, Copy, Default)]
pub(super) struct Frame {
    pub lifted: Option<Column>,
    pub gap: Option<(f32, f32)>,
    pub animating: bool,
    offsets: [f32; Column::ALL.len()],
}

impl Frame {
    pub fn offset(&self, column: Column) -> f32 {
        self.offsets[column as usize]
    }
}

#[derive(Default)]
pub(super) struct Motion {
    plan: Option<(Column, Column)>,
    gap: Option<(f32, f32)>,
    offsets: Vec<(Column, Tween)>,
    pub frame: Frame,
}

/// Original column centers stay fixed even when the visible cells move.
pub(super) fn target(cells: &[(Column, f32)], gap: f32, source: Column, x: f32) -> Option<Column> {
    let from = cells.iter().position(|(column, _)| *column == source)?;
    let mut next = source;
    let mut left = 0.;
    for (index, &(column, width)) in cells.iter().enumerate() {
        let center = left + width / 2.;
        if (index < from && x < center && next == source) || (index > from && x >= center) {
            next = column;
        }
        left += width + gap;
    }
    Some(next)
}

fn positions(cells: &[(Column, f32)], order: &[Column], gap: f32) -> [f32; Column::ALL.len()] {
    let mut left = 0.;
    let mut positions = [0.; Column::ALL.len()];
    for &column in order {
        positions[column as usize] = left;
        left += cells.iter().find(|(item, _)| *item == column).map_or(0., |(_, width)| *width) + gap;
    }
    positions
}

impl Motion {
    pub fn preview(&mut self, cells: &[(Column, f32)], gap: f32, plan: Option<(Column, Column)>, now: Instant) -> bool {
        if self.plan == plan {
            return false;
        }
        self.plan = plan;
        self.gap = None;
        let order: Vec<_> = cells.iter().map(|(column, _)| *column).collect();
        let current = positions(cells, &order, gap);
        let mut target = current;
        if let Some((source, destination)) = plan {
            if let Some(next) = reordered(&order, source, destination) {
                target = positions(cells, &next, gap);
            }
            if let Some((_, width)) = cells.iter().find(|(column, _)| *column == source) {
                self.gap = Some((target[source as usize], *width));
            }
        }
        for &(column, _) in cells {
            self.tween(column).retarget(target[column as usize] - current[column as usize], now);
        }
        true
    }

    pub fn destination(&self, source: Column) -> Option<Column> {
        self.plan.filter(|(origin, _)| *origin == source).map(|(_, target)| target)
    }

    pub fn finish(&mut self, cells: &[(Column, f32)], gap: f32, next: &[Column], now: Instant) {
        let order: Vec<_> = cells.iter().map(|(column, _)| *column).collect();
        let current = positions(cells, &order, gap);
        let target = positions(cells, next, gap);
        let source = self.plan.take().map(|(source, _)| source);
        self.gap = None;
        for &column in next {
            let tween = self.tween(column);
            let displacement = if source == Some(column) {
                0.
            } else {
                current[column as usize] + tween.value(now) - target[column as usize]
            };
            *tween = Tween::new(displacement);
            tween.retarget(0., now);
        }
    }

    fn tween(&mut self, column: Column) -> &mut Tween {
        if let Some(index) = self.offsets.iter().position(|(item, _)| *item == column) {
            return &mut self.offsets[index].1;
        }
        self.offsets.push((column, Tween::new(0.)));
        &mut self.offsets.last_mut().expect("inserted column").1
    }

    pub fn sample(&mut self, dragging: bool, reduced: bool, now: Instant) -> bool {
        if !dragging && self.plan.take().is_some() {
            self.gap = None;
            for (_, tween) in &mut self.offsets {
                tween.retarget(0., now);
            }
        }
        self.frame.lifted = self.plan.map(|(source, _)| source);
        self.frame.gap = self.gap;
        let mut moving = false;
        self.offsets.retain_mut(|(column, tween)| {
            if reduced {
                tween.finish();
            }
            let offset = tween.value(now);
            let changing = tween.moving(now);
            self.frame.offsets[*column as usize] = offset;
            moving |= changing;
            changing || offset != 0.
        });
        self.frame.animating = moving;
        moving
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Column::{Modified, Name, Size, Type};
    use std::time::Duration;

    const CELLS: [(Column, f32); 4] = [(Name, 200.), (Type, 100.), (Size, 60.), (Modified, 130.)];

    #[test]
    fn both_header_and_rows_can_sample_the_live_preview_before_release() {
        let mut motion = Motion::default();
        let start = Instant::now();
        let halfway = start + Duration::from_millis(80);
        assert_eq!(target(&CELLS, 4., Type, 337.), Some(Type));
        assert_eq!(target(&CELLS, 4., Type, 339.), Some(Size));
        assert!(motion.preview(&CELLS, 4., Some((Type, Size)), start));
        assert!(motion.sample(true, false, halfway));
        let frame = motion.frame;
        assert_eq!(frame.lifted, Some(Type));
        assert_eq!(frame.gap, Some((268., 100.)));
        let size = frame.offset(Size);
        assert!(size < 0. && size > -104.);
        assert_eq!(frame.offset(Modified), 0.);
        motion.finish(&CELLS, 4., &[Name, Size, Type, Modified], halfway);
        assert!(motion.sample(false, false, halfway));
        assert_eq!(motion.frame.lifted, None);
        assert!((motion.frame.offset(Size) - size - 104.).abs() < 0.01);
    }

    #[test]
    fn moving_back_uses_original_centers_and_cancellation_restores_columns() {
        let mut motion = Motion::default();
        let now = Instant::now();
        assert_eq!(target(&CELLS, 4., Type, 80.), Some(Name));
        assert_eq!(target(&CELLS, 4., Type, 180.), Some(Type));
        motion.preview(&CELLS, 4., Some((Type, Name)), now);
        assert!(!motion.sample(true, true, now));
        assert_eq!(motion.frame.offset(Name), 104.);
        assert_eq!(motion.frame.offset(Type), -204.);
        assert!(!motion.frame.animating);
        assert!(!motion.sample(false, true, now));
        assert_eq!(motion.frame.offset(Name), 0.);
        assert_eq!(motion.frame.gap, None);
    }
}
