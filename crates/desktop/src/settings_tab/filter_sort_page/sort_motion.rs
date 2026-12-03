use super::presentation::{DragItem, DragKind};
use super::*;
use crate::insertion_policy::Tween;
use fm_settings::Column;
use std::{cell::RefCell, collections::HashMap, rc::Rc, time::Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Destination {
    Shown(Option<Column>),
    Available,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Drop {
    column: Column,
    from_available: bool,
    to: Destination,
}

impl Drop {
    fn targeted(drag: &DragItem, kind: DragKind, before: Option<Column>) -> Option<Self> {
        let column = Column::from_id(&drag.key)?;
        let from_available = drag.kind == DragKind::SortHidden;
        if !matches!(drag.kind, DragKind::SortShown | DragKind::SortHidden) {
            return None;
        }
        let to = match kind {
            DragKind::SortShown => Destination::Shown(before),
            DragKind::SortHidden if !from_available && column != Column::Name => Destination::Available,
            _ => return None,
        };
        Some(Self { column, from_available, to })
    }

    fn apply(self, columns: &mut Vec<Column>) {
        let Destination::Shown(before) = self.to else {
            crate::directory_sort::set_visible(columns, self.column, false);
            return;
        };
        if before == Some(self.column) {
            return;
        }
        columns.retain(|item| *item != self.column);
        let index = before.and_then(|target| columns.iter().position(|item| *item == target))
            .unwrap_or(columns.len());
        columns.insert(index, self.column);
    }
}

#[derive(Default)]
pub(super) struct Motion {
    plan: Option<Drop>,
    offsets: HashMap<Column, Tween>,
}

impl Motion {
    fn hover(&mut self, plan: Option<Drop>, shown: &[Column], height: f32, now: Instant) -> bool {
        if self.plan == plan {
            return false;
        }
        self.plan = plan;
        let mut next = shown.to_vec();
        if let Some(plan) = plan { plan.apply(&mut next); }
        for (from, &column) in shown.iter().enumerate() {
            let target = next.iter().position(|value| *value == column)
                .map_or(0., |to| (to as f32 - from as f32) * height);
            self.offsets.entry(column).or_insert_with(|| Tween::new(0.)).retarget(target, now);
        }
        true
    }

    fn settle(&mut self, plan: Drop, shown: &[Column], row_height: f32, ghost_y: f32, now: Instant) {
        let mut next = shown.to_vec();
        plan.apply(&mut next);
        let old = std::mem::take(&mut self.offsets);
        for (index, &column) in next.iter().enumerate() {
            let settled_y = index as f32 * row_height;
            let displacement = if column == plan.column {
                (ghost_y - settled_y).clamp(-row_height, row_height)
            } else if let Some(from) = shown.iter().position(|c| *c == column) {
                from as f32 * row_height - settled_y + old.get(&column).map_or(0., |t| t.value(now))
            } else {
                0.
            };
            let mut tween = Tween::new(displacement);
            tween.retarget(0., now);
            self.offsets.insert(column, tween);
        }
        self.plan = None;
    }

    pub(super) fn tick(&mut self, active: bool, shown: &[Column], height: f32, now: Instant) {
        self.offsets.retain(|column, _| shown.contains(column));
        if !active {
            self.hover(None, shown, height, now);
        }
    }

    pub(super) fn offset(&mut self, column: Column, now: Instant, reduced: bool) -> (f32, bool) {
        self.offsets.get_mut(&column).map_or((0., false), |tween| {
            if reduced { tween.finish(); }
            (tween.value(now), tween.moving(now))
        })
    }

    pub(super) fn lifted(&self, column: Column, from_available: bool) -> bool {
        self.plan.is_some_and(|plan| plan.column == column && plan.from_available == from_available)
    }

    pub(super) fn arrange_preview(&self, columns: &mut Vec<Column>) {
        if let Some(plan) = self.plan {
            plan.apply(columns);
        }
    }

    pub(super) fn space(&self, shown: &[Column]) -> Option<(usize, bool)> {
        let plan = self.plan?;
        if !matches!(plan.to, Destination::Shown(_)) { return None; }
        let mut next = shown.to_vec();
        plan.apply(&mut next);
        next.iter().position(|column| *column == plan.column).map(|index| (index, plan.from_available))
    }

    pub(super) fn over_available(&self) -> bool {
        self.plan.is_some_and(|plan| plan.to == Destination::Available)
    }
}

fn insertion(shown: &[Column], position: f32, row_height: f32) -> Option<Column> {
    let boundary = (position / row_height + 0.5).floor().max(0.) as usize;
    shown.get(boundary).copied()
}

pub(super) struct Targets {
    pub page: Entity<SettingsUi>,
    pub motion: Rc<RefCell<Motion>>,
    pub shown: Rc<[Column]>,
    pub scroll: ScrollHandle,
    pub row_height: f32,
}

impl Targets {
    pub(super) fn bind(&self, card: Stateful<Div>, kind: DragKind, cx: &mut Context<Browser>) -> Stateful<Div> {
        let page = self.page.clone();
        let motion = self.motion.clone();
        let shown = self.shown.clone();
        let scroll = self.scroll.clone();
        let height = self.row_height;
        let card = card.on_drag_move(cx.listener(move |_, event: &DragMoveEvent<DragItem>, _, cx| {
            let drag = event.drag(cx);
            if drag.page.entity_id() != page.entity_id()
                || !matches!(drag.kind, DragKind::SortShown | DragKind::SortHidden)
            {
                return;
            }
            let mut motion = motion.borrow_mut();
            let shown_card = kind == DragKind::SortShown;
            let position = event.event.position;
            let plan = if event.bounds.contains(&position) {
                let row_y = f32::from(position.y - scroll.bounds().top() - scroll.offset().y);
                Drop::targeted(drag, kind, insertion(&shown, row_y, height))
            } else if motion.plan.is_some_and(|plan| matches!(plan.to, Destination::Shown(_)) == shown_card) {
                None
            } else {
                return;
            };
            if motion.hover(plan, &shown, height, Instant::now()) { cx.notify(); }
        }));
        let page = self.page.clone();
        let motion = self.motion.clone();
        let shown = self.shown.clone();
        let scroll = self.scroll.clone();
        card.on_drop(cx.listener(move |host, drag: &DragItem, window, cx| {
            if drag.page.entity_id() != page.entity_id() { return; }
            let row_y = f32::from(window.mouse_position().y - scroll.bounds().top() - scroll.offset().y);
            if let Some(plan) = Drop::targeted(drag, kind, insertion(&shown, row_y, height)) {
                motion.borrow_mut().settle(plan, &shown, height, row_y - height / 2., Instant::now());
                host.edit_directory_columns(false, |columns| plan.apply(columns), cx);
                cx.stop_propagation();
            }
        }))
    }
}

#[cfg(test)]
mod tests {
    use ::core::prelude::v1::test;
    use super::*;
    use std::time::Duration;
    use Column::{Created, Extension, Modified, Name, Size};

    #[test]
    fn sort_items_shift_before_commit_and_land_in_preview_order() {
        let mut motion = Motion::default();
        let original = [Name, Modified, Created, Size];
        let now = Instant::now();
        let plan = Drop { column: Modified, from_available: false, to: Destination::Shown(None) };
        motion.hover(Some(plan), &original, 30., now);
        let halfway = now + Duration::from_millis(80);
        let (offset, moving) = motion.offset(Created, halfway, false);
        assert!(moving && offset < 0. && offset > -30.);
        assert_eq!(motion.offset(Name, halfway, false).0, 0.);
        assert_eq!(motion.space(&original), Some((3, false)));
        motion.settle(plan, &original, 30., 90., halfway);
        assert!((motion.offset(Created, halfway, false).0 - (offset + 30.)).abs() < 0.01);
        let mut committed = original.to_vec();
        plan.apply(&mut committed);
        assert_eq!(committed, [Name, Created, Size, Modified]);
    }

    #[test]
    fn adding_a_filtered_field_uses_the_same_slot_as_the_preview() {
        let mut motion = Motion::default();
        let shown = [Name, Modified, Created];
        let now = Instant::now();
        assert_eq!(insertion(&shown, 38., 30.), Some(Modified));
        let plan = Drop { column: Extension, from_available: true, to: Destination::Shown(Some(Modified)) };
        motion.hover(Some(plan), &shown, 30., now);
        assert_eq!(motion.space(&shown), Some((1, true)));
        let mut columns = vec![Name, Size, Modified, Created];
        motion.arrange_preview(&mut columns);
        assert_eq!(columns, [Name, Size, Extension, Modified, Created]);
        assert_eq!(motion.offset(Modified, now, true), (30., false));
        motion.tick(false, &shown, 30., now);
        assert_eq!(motion.offset(Modified, now, true), (0., false));
    }
}
