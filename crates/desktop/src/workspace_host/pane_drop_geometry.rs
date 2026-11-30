use super::pane_geometry::{Axis, Layout, Rect, State};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Edge { Left, Right, Top, Bottom }

impl Edge {
    fn axis(self) -> Axis {
        match self { Self::Left | Self::Right => Axis::X, Self::Top | Self::Bottom => Axis::Y }
    }
    fn after(self) -> bool { matches!(self, Self::Right | Self::Bottom) }
}

#[derive(Clone, Debug)]
pub(super) struct DropPlan {
    pub geometry: State,
    pub preview: Rect,
    pub target: usize,
    pub edge: Edge,
}

pub(super) fn plan(state: &State, width: f32, height: f32, x: f32, y: f32) -> Option<DropPlan> {
    plan_at_edge(state, width, height, x, y, 0.24)
}

pub(super) fn plan_on_home(state: &State, width: f32, height: f32, x: f32, y: f32) -> Option<DropPlan> {
    // A tab dropped into Home can use the whole page for the first split.
    plan_at_edge(state, width, height, x, y, 0.5)
}

fn plan_at_edge(state: &State, width: f32, height: f32, x: f32, y: f32, threshold: f32) -> Option<DropPlan> {
    let count = state.layout.count();
    if state.layout == Layout::FourGrid { return None; }
    let current = state.geometry(width, height);
    let target = current.panels.iter().position(|rect| rect.contains(x, y))?;
    let rect = current.panels[target];
    let dx = (x - rect.x) / rect.width;
    let dy = (y - rect.y) / rect.height;
    let (edge, distance) = [(Edge::Left, dx), (Edge::Right, 1. - dx), (Edge::Top, dy), (Edge::Bottom, 1. - dy)]
        .into_iter().min_by(|(_, a), (_, b)| a.total_cmp(b))?;
    if distance > threshold { return None; }

    if count == 3 {
        let ratios = match state.layout {
            Layout::LeftOneRightTwo | Layout::LeftTwoRightOne => state.ratios,
            Layout::TopOneBottomTwo | Layout::TopTwoBottomOne => [state.ratios[1], state.ratios[0]],
            _ => [0.5; 2],
        };
        let mut geometry = State { layout: Layout::FourGrid, ratios, active: 3, ..State::default() };
        let grid = geometry.geometry(width, height);
        let quadrant = grid.panels.iter().position(|rect| rect.contains(x, y))?;
        let remaining: Vec<_> = (0..4).filter(|&i| i != quadrant).collect();
        let center = |r: Rect| (r.x + r.width / 2., r.y + r.height / 2.);
        let permutations = [[0,1,2], [0,2,1], [1,0,2], [1,2,0], [2,0,1], [2,1,0]];
        let closest = permutations.into_iter().min_by(|a, b| {
            let cost = |order: &[usize; 3]| order.iter().zip(&remaining).map(|(&i, &cell)| {
                let (ax, ay) = center(current.panels[state.order[i]]);
                let (bx, by) = center(grid.panels[cell]);
                (ax - bx).powi(2) + (ay - by).powi(2)
            }).sum::<f32>();
            cost(a).total_cmp(&cost(b))
        })?;
        geometry.order[quadrant] = 3;
        for (&cell, i) in remaining.iter().zip(closest) {
            geometry.order[cell] = state.order[i];
        }
        return Some(DropPlan { geometry, preview: grid.panels[quadrant], target, edge });
    }

    let position = state.order[..count].iter().position(|&slot| slot == target)?;
    let mut order = state.order[..count].to_vec();
    order.insert(position + usize::from(edge.after()), count);
    let mut geometry = state.clone();
    geometry.layout = match (state.layout, edge.axis(), position) {
        (Layout::Single, Axis::X, _) => Layout::LeftRight,
        (Layout::Single, Axis::Y, _) => Layout::TopBottom,
        (Layout::LeftRight, Axis::X, _) => Layout::ThreeColumns,
        (Layout::TopBottom, Axis::Y, _) => Layout::ThreeRows,
        (Layout::LeftRight, Axis::Y, 0) => Layout::LeftTwoRightOne,
        (Layout::LeftRight, Axis::Y, _) => Layout::LeftOneRightTwo,
        (Layout::TopBottom, Axis::X, 0) => Layout::TopTwoBottomOne,
        (Layout::TopBottom, Axis::X, _) => Layout::TopOneBottomTwo,
        _ => return None,
    };
    geometry.order[..order.len()].copy_from_slice(&order);
    geometry.active = count;
    geometry.ratios = match geometry.layout {
        Layout::LeftRight | Layout::TopBottom => [0.5; 2],
        Layout::ThreeColumns | Layout::ThreeRows => {
            let first = state.ratios[0];
            if position == 0 { [first / 2., first] } else { [first, (1. + first) / 2.] }
        }
        _ => [state.ratios[0], 0.5],
    };
    let preview = geometry.geometry(width, height).panels[count];
    (preview.width > 0. && preview.height > 0.).then_some(DropPlan { geometry, preview, target, edge })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_four_edges_create_the_new_slot_on_that_side() {
        let state = State::default();
        for (x, y, edge, order) in [
            (10., 300., Edge::Left, [1, 0, 2, 3]), (990., 300., Edge::Right, [0, 1, 2, 3]),
            (500., 10., Edge::Top, [1, 0, 2, 3]), (500., 590., Edge::Bottom, [0, 1, 2, 3]),
        ] {
            let drop = plan(&state, 1000., 600., x, y).unwrap();
            assert_eq!(drop.edge, edge);
            assert_eq!(drop.geometry.order, order);
            assert_eq!(drop.geometry.active, 1);
            assert!(drop.preview.contains(x, y));
        }
        assert!(plan(&state, 1000., 600., 500., 300.).is_none());
    }

    #[test]
    fn every_edge_can_split_either_existing_two_pane_slot() {
        for layout in [Layout::LeftRight, Layout::TopBottom] {
            for order in [[0, 1, 2, 3], [1, 0, 2, 3]] {
                let state = State { layout, order, ..Default::default() };
                let current = state.geometry(1600., 1080.);
                for (slot, r) in current.panels.iter().enumerate() {
                    for (x, y) in [(r.x + 5., r.y + r.height / 2.), (r.x + r.width - 5., r.y + r.height / 2.),
                        (r.x + r.width / 2., r.y + 5.), (r.x + r.width / 2., r.y + r.height - 5.)] {
                        let drop = plan(&state, 1600., 1080., x, y).unwrap();
                        assert_eq!(drop.target, slot);
                        assert_eq!(drop.geometry.active, 2);
                        assert_eq!(drop.geometry.layout.count(), 3);
                        assert!(drop.geometry.order[..3].iter().all(|&s| s < 3));
                        assert_eq!(drop.geometry.order[..3].iter().sum::<usize>(), 3);
                    }
                }
            }
        }
    }

    #[test]
    fn the_fourth_pane_previews_the_quadrant_and_keeps_all_three_sessions() {
        for layout in [Layout::ThreeColumns, Layout::ThreeRows, Layout::LeftOneRightTwo] {
            let state = State { layout, order: [2, 0, 1, 3], ..State::default() };
            for (x, y) in [(5., 5.), (1595., 5.), (5., 1075.), (1595., 1075.)] {
                let drop = plan(&state, 1600., 1080., x, y).unwrap();
                assert_eq!(drop.geometry.layout, Layout::FourGrid);
                assert!(drop.preview.contains(x, y));
                let mut order = drop.geometry.order;
                order.sort_unstable();
                assert_eq!(order, [0, 1, 2, 3]);
                let closed = drop.geometry.close_plan(0).unwrap();
                let mut remaining = closed.geometry.order;
                remaining.sort_unstable();
                assert_eq!(remaining, [0, 1, 2, 3]);
                assert!(closed.geometry.active < 3);
                assert!(plan(&drop.geometry, 1600., 1080., x, y).is_none());
            }
        }
    }
}
