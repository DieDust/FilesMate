//! Current-tab pane geometry in logical pixels. No OS window or DPI conversion.
/// Only the painted bar consumes layout space. The hit target overlays adjacent content.
pub use crate::sidebar::splitter::geometry::{Axis, Rect};
pub const BAR_WIDTH: f32 = crate::sidebar::splitter::geometry::BAR_WIDTH;
pub const HIT_WIDTH: f32 = crate::sidebar::splitter::geometry::HIT_WIDTH;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Layout {
    #[default]
    Single,
    LeftRight,
    TopBottom,
    LeftOneRightTwo,
    TopOneBottomTwo,
    ThreeColumns,
    LeftTwoRightOne,
    TopTwoBottomOne,
    ThreeRows,
    FourGrid,
}
impl Layout {
    pub fn next_primary(self)->Self {
        match self {Self::Single=>Self::LeftRight,Self::LeftRight=>Self::LeftOneRightTwo,
            Self::LeftOneRightTwo=>Self::ThreeColumns,Self::ThreeColumns=>Self::FourGrid,Self::FourGrid=>Self::Single,
            Self::TopBottom|Self::TopOneBottomTwo|Self::TopTwoBottomOne|Self::ThreeRows=>Self::LeftRight,
            Self::LeftTwoRightOne=>Self::ThreeColumns}
    }
    pub fn count(self) -> usize {
        match self {
            Self::Single => 1,
            Self::LeftRight | Self::TopBottom => 2,
            Self::FourGrid => 4,
            Self::LeftOneRightTwo | Self::TopOneBottomTwo | Self::ThreeColumns
            | Self::LeftTwoRightOne | Self::TopTwoBottomOne | Self::ThreeRows => 3,
        }
    }
    pub fn diagram(self) -> usize {
        match self {
            Self::Single => 0, Self::LeftRight => 1, Self::TopBottom => 2,
            Self::LeftOneRightTwo => 3, Self::TopOneBottomTwo => 4, Self::ThreeColumns => 5,
            Self::LeftTwoRightOne => 6, Self::TopTwoBottomOne => 7, Self::ThreeRows => 8, Self::FourGrid => 9,
        }
    }
    fn line_axis(self) -> Option<Axis> {
        match self {
            Self::ThreeColumns => Some(Axis::X),
            Self::ThreeRows => Some(Axis::Y),
            _ => None,
        }
    }
}
/// Only the top outside corners of the complete pane grid are rounded.
/// Pane dividers, lower rows and retained hidden peers keep square corners.
pub fn top_corners(layout: Layout, index: usize) -> (bool, bool) {
    if index >= layout.count() { return (false, false); }
    match layout {
        Layout::Single | Layout::TopBottom | Layout::TopOneBottomTwo | Layout::ThreeRows => (index == 0, index == 0),
        Layout::LeftRight | Layout::LeftOneRightTwo => (index == 0, index == 1),
        Layout::ThreeColumns | Layout::LeftTwoRightOne => (index == 0, index == 2),
        Layout::TopTwoBottomOne | Layout::FourGrid => (index == 0, index == 1),
    }
}
/// Pane rectangles include both one-DIP frame borders. Tables and other body
/// content use the remaining inner width before reserving their scroll rail.
pub fn content_width(outer_width: f32, framed: bool) -> f32 {
    let width = if outer_width.is_finite() { outer_width.max(0.) } else { 0. };
    (width - if framed { 2. } else { 0. }).max(0.)
}
#[derive(Clone, Copy, Debug)]
pub struct Divider {
    pub rect: Rect,
    pub axis: Axis,
    pub index: usize,
    start: f32,
    extent: f32,
    minimum: f32,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grab {
    pub index: usize,
    offset: f32,
}
impl Divider {
    pub fn center(self) -> f32 {
        crate::sidebar::splitter::geometry::bar_center(self.axis, self.rect)
    }
    pub fn grab(self, coordinate: f32) -> Option<Grab> {
        coordinate.is_finite().then(|| Grab {
            index: self.index,
            offset: coordinate - self.center(),
        })
    }
    pub fn handle(self, width: f32, height: f32) -> crate::sidebar::splitter::geometry::Handle {
        crate::sidebar::splitter::geometry::Handle::from_bar(self.axis, self.rect,
            Rect::new(0., 0., finite(width, 0.).max(0.), finite(height, 0.).max(0.)))
    }
    pub fn hit_rect(self, width: f32, height: f32) -> Rect {
        self.handle(width, height).hit
    }
}
#[derive(Clone, Debug)]
pub struct Geometry {
    pub panels: Vec<Rect>,
    pub dividers: Vec<Divider>,
}
impl Geometry {
    /// Matches the paint order: the primary divider owns a shared T junction.
    pub fn hit_test(&self, width: f32, height: f32, x: f32, y: f32) -> Option<Divider> {
        self.dividers.iter().copied().find(|d| d.hit_rect(width, height).contains(x, y))
    }
}
#[derive(Clone, Debug)]
pub struct State {
    pub layout: Layout,
    pub ratios: [f32; 2],
    pub active: usize,
    /// Spatial reading order of the stable primary and peer slots.
    pub order: [usize; 4],
}
#[derive(Debug)]
pub struct ClosePlan {
    pub geometry: State,
    /// The old peer slot that takes over the primary when slot zero is closed.
    pub promoted: Option<usize>,
}
impl Default for State {
    fn default() -> Self {
        Self {
            layout: Layout::Single,
            ratios: [0.5; 2],
            active: 0,
            order: [0, 1, 2, 3],
        }
    }
}
fn finite(value: f32, fallback: f32) -> f32 {
    if value.is_finite() { value } else { fallback }
}
fn split(extent: f32, ratio: f32, minimum: f32) -> (f32, f32, f32) {
    let gap = BAR_WIDTH.min(extent);
    let usable = (extent - gap).max(0.);
    let minimum = minimum.min(usable / 2.);
    let first = (usable * finite(ratio, 0.5)).clamp(minimum, usable - minimum);
    (first, gap, usable - first)
}
impl State {
    pub fn swap_slots(&mut self, from: usize, to: usize) -> bool {
        if from == to { return false; }
        let spatial = &mut self.order[..self.layout.count()];
        let Some(a) = spatial.iter().position(|&slot| slot == from) else { return false };
        let Some(b) = spatial.iter().position(|&slot| slot == to) else { return false };
        spatial.swap(a, b);
        true
    }

    pub fn close_plan(&self, closed: usize) -> Option<ClosePlan> {
        let count = self.layout.count();
        if count == 1 || closed >= count {
            return None;
        }
        let spatial = &self.order[..count];
        let at = spatial.iter().position(|&slot| slot == closed)?;
        let active = if self.active == closed {
            spatial.get(at + 1).copied().unwrap_or(spatial[at.saturating_sub(1)])
        } else {
            self.active
        };
        let promoted = (closed == 0).then_some(active);
        let slot_after_close = |slot| match promoted {
            Some(primary) if slot == primary => 0,
            Some(primary) => slot - usize::from(slot > primary),
            None => slot - usize::from(slot > closed),
        };
        let mut order = [0, 1, 2, 3];
        let survivors = if self.layout == Layout::FourGrid {
            if at % 2 == 0 { vec![spatial[at ^ 2], spatial[1], spatial[3]] }
            else { vec![spatial[0], spatial[2], spatial[at ^ 2]] }
        } else {
            spatial.iter().copied().filter(|&slot| slot != closed).collect()
        };
        for (new, old) in order.iter_mut().zip(survivors) {
            *new = slot_after_close(old);
        }
        let [outer, inner] = self.ratios;
        let (layout, ratio) = match self.layout {
            Layout::FourGrid if at % 2 == 0 => (Layout::LeftOneRightTwo, outer),
            Layout::FourGrid => (Layout::LeftTwoRightOne, outer),
            Layout::Single | Layout::LeftRight | Layout::TopBottom => (Layout::Single, 0.5),
            Layout::LeftOneRightTwo if at == 0 => (Layout::TopBottom, inner),
            Layout::LeftTwoRightOne if at == 2 => (Layout::TopBottom, inner),
            Layout::TopOneBottomTwo if at == 0 => (Layout::LeftRight, inner),
            Layout::TopTwoBottomOne if at == 2 => (Layout::LeftRight, inner),
            Layout::LeftOneRightTwo | Layout::LeftTwoRightOne => (Layout::LeftRight, outer),
            Layout::TopOneBottomTwo | Layout::TopTwoBottomOne => (Layout::TopBottom, outer),
            Layout::ThreeColumns | Layout::ThreeRows => {
                let layout = if self.layout == Layout::ThreeColumns {
                    Layout::LeftRight
                } else {
                    Layout::TopBottom
                };
                let spans = [outer, inner - outer, 1. - inner];
                let mut kept = spans.into_iter().enumerate().filter(|(i, _)| *i != at).map(|(_, span)| span);
                let first = kept.next().unwrap();
                let second = kept.next().unwrap();
                (layout, finite(first / (first + second), 0.5))
            }
        };
        Some(ClosePlan {
            geometry: State { layout, ratios: [ratio, if self.layout == Layout::FourGrid { inner } else { 0.5 }],
                active: slot_after_close(active), order },
            promoted,
        })
    }
    pub fn set_layout(&mut self, layout: Layout) {
        if self.layout != layout { self.order = [0, 1, 2, 3]; }
        self.layout = layout;
        self.active = self.active.min(layout.count() - 1);
    }
    pub fn geometry(&self, width: f32, height: f32) -> Geometry {
        let mut geometry = self.spatial_geometry(width, height);
        let spatial = geometry.panels.clone();
        for (index, &slot) in self.order.iter().take(spatial.len()).enumerate() {
            geometry.panels[slot] = spatial[index];
        }
        geometry
    }
    fn spatial_geometry(&self, width: f32, height: f32) -> Geometry {
        let width = finite(width, 0.).max(0.);
        let height = finite(height, 0.).max(0.);
        let mut result = Geometry {
            panels: vec![],
            dividers: vec![],
        };
        if self.layout == Layout::Single {
            result.panels.push(Rect::new(0., 0., width, height));
            return result;
        }
        if self.layout == Layout::FourGrid {
            let (left, bar_x, right) = split(width, self.ratios[0], 240.);
            let (top, bar_y, bottom) = split(height, self.ratios[1], 140.);
            result.panels.extend([
                Rect::new(0., 0., left, top),
                Rect::new(left + bar_x, 0., right, top),
                Rect::new(0., top + bar_y, left, bottom),
                Rect::new(left + bar_x, top + bar_y, right, bottom),
            ]);
            result.dividers.extend([
                Divider { rect: Rect::new(left, 0., bar_x, height), axis: Axis::X,
                    index: 0, start: 0., extent: width, minimum: 240. },
                Divider { rect: Rect::new(0., top, width, bar_y), axis: Axis::Y,
                    index: 1, start: 0., extent: height, minimum: 140. },
            ]);
            return result;
        }
        if let Some(axis) = self.layout.line_axis() {
            let horizontal = axis == Axis::X;
            let (extent, minimum) = if horizontal { (width, 240_f32) } else { (height, 140_f32) };
            let gap=BAR_WIDTH.min(extent/2.);let usable=(extent-gap*2.).max(0.);let minimum=minimum.min(usable/3.);
            let first=(usable*finite(self.ratios[0],1./3.)).clamp(minimum,(usable-minimum*2.).max(minimum));
            let lower=(first+minimum).min(usable);
            let second=(usable*finite(self.ratios[1],2./3.)).clamp(lower,(usable-minimum).max(lower));
            let rect = |start, length| if horizontal { Rect::new(start, 0., length, height) }
                else { Rect::new(0., start, width, length) };
            result.panels.extend([rect(0.,first),rect(first+gap,second-first),rect(second+gap*2.,usable-second)]);
            for (index, edge) in [first,second+gap].into_iter().enumerate() {
                result.dividers.push(Divider{rect:rect(edge,gap),axis,index,start:0.,extent,minimum});
            }
            return result;
        }
        let horizontal = matches!(self.layout, Layout::LeftRight | Layout::LeftOneRightTwo | Layout::LeftTwoRightOne);
        let (extent, minimum) = if horizontal {
            (width, 240.)
        } else {
            (height, 140.)
        };
        let (first, gap, second) = split(extent, self.ratios[0], minimum);
        let (primary, rest, divider) = if horizontal {
            (
                Rect::new(0., 0., first, height),
                Rect::new(first + gap, 0., second, height),
                Rect::new(first, 0., gap, height),
            )
        } else {
            (
                Rect::new(0., 0., width, first),
                Rect::new(0., first + gap, width, second),
                Rect::new(0., first, width, gap),
            )
        };
        result.dividers.push(Divider {
            rect: divider,
            axis: if horizontal { Axis::X } else { Axis::Y },
            index: 0,
            start: 0.,
            extent,
            minimum,
        });
        if self.layout.count() == 2 {
            result.panels.extend([primary, rest]);
        } else {
            let branch_first = matches!(self.layout, Layout::LeftTwoRightOne | Layout::TopTwoBottomOne);
            let (single, rest) = if branch_first { (rest, primary) } else { (primary, rest) };
            let (extent, minimum, start) = if horizontal {
                (rest.height, 140., rest.y)
            } else {
                (rest.width, 240., rest.x)
            };
            let (first, gap, second) = split(extent, self.ratios[1], minimum);
            let (one, two, divider) = if horizontal {
                (
                    Rect::new(rest.x, rest.y, rest.width, first),
                    Rect::new(rest.x, rest.y + first + gap, rest.width, second),
                    Rect::new(rest.x, rest.y + first, rest.width, gap),
                )
            } else {
                (
                    Rect::new(rest.x, rest.y, first, rest.height),
                    Rect::new(rest.x + first + gap, rest.y, second, rest.height),
                    Rect::new(rest.x + first, rest.y, gap, rest.height),
                )
            };
            result.panels.extend(if branch_first { [one, two, single] } else { [single, one, two] });
            result.dividers.push(Divider {
                rect: divider,
                axis: if horizontal { Axis::Y } else { Axis::X },
                index: 1,
                start,
                extent,
                minimum,
            });
        }
        result
    }
    /// Preserve the exact point grabbed inside the broad transparent target, avoiding a jump.
    pub fn drag_grab(&mut self, divider: Divider, coordinate: f32, grab: Grab) {
        if divider.index == grab.index {
            self.drag(divider, coordinate - grab.offset);
        }
    }
    /// Coordinates are relative to the measured content area, not the native window.
    pub fn drag(&mut self, divider: Divider, coordinate: f32) {
        if !coordinate.is_finite() {
            return;
        }
        if let Some(axis) = self.layout.line_axis() {
            let gap=BAR_WIDTH.min(divider.extent/2.);let usable=(divider.extent-gap*2.).max(0.);
            if usable<=0. {return;}
            let horizontal = axis == Axis::X;
            let geometry=if horizontal { self.spatial_geometry(divider.extent,1.) }
                else { self.spatial_geometry(1.,divider.extent) };
            let minimum=divider.minimum.min(usable/3.);
            if (coordinate-geometry.dividers[divider.index].center()).abs()<0.0001 {return;}
            let edge = |index: usize| {
                let rect = geometry.dividers[index].rect;
                if horizontal { rect.x } else { rect.y }
            };
            let mut edges=[edge(0),edge(1)-gap];
            let position=coordinate-gap*(divider.index as f32+0.5);
            if divider.index==0 {edges[0]=position.clamp(minimum,(edges[1]-minimum).max(minimum));}
            else {let lower=(edges[0]+minimum).min(usable);edges[1]=position.clamp(lower,(usable-minimum).max(lower));}
            let other=1-divider.index;let actual=edges[other]/usable;
            if (actual-finite(self.ratios[other],actual)).abs()>0.00001 {self.ratios[other]=actual;}
            self.ratios[divider.index]=edges[divider.index]/usable;return;
        }
        let usable = (divider.extent - BAR_WIDTH.min(divider.extent)).max(0.);
        if usable <= 0. {
            return;
        }
        let minimum = divider.minimum.min(usable / 2.);
        let position = (coordinate - divider.start - (BAR_WIDTH / 2.).min(divider.extent / 2.))
            .clamp(minimum, usable - minimum);
        self.ratios[divider.index] = position / usable;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn area(r: Rect) -> f32 {
        r.width * r.height
    }
    #[test]
    fn layout_shortcut_returns_to_single_from_every_split_without_resetting_ratios() {
        for layout in layouts() {
            let mut state = State { layout, ratios: [0.31, 0.68], active: 2, ..Default::default() };
            let mut recovered = false;
            for _ in 0..5 {
                state.set_layout(state.layout.next_primary());
                if state.layout == Layout::Single {
                    recovered = true;
                    break;
                }
            }
            assert!(recovered, "{layout:?} must have a bounded keyboard recovery path");
            assert_eq!(state.active, 0);
            assert_eq!(state.ratios, [0.31, 0.68]);
        }
    }
    fn layouts() -> [Layout; 6] {
        [
            Layout::LeftRight,
            Layout::TopBottom,
            Layout::LeftOneRightTwo,
            Layout::TopOneBottomTwo,
            Layout::ThreeColumns,
            Layout::FourGrid,
        ]
    }
    #[test]
    fn every_split_has_one_dip_visual_bar_and_eight_dip_overlay_hit_target() {
        for layout in layouts() {
            let s = State {
                layout,
                ratios: [0.37, 0.64],
                ..Default::default()
            };
            let g = s.geometry(1200., 800.);
            for d in &g.dividers {
                let hit = d.hit_rect(1200., 800.);
                match d.axis {
                    Axis::X => {
                        assert_eq!(d.rect.width, 1.);
                        assert_eq!(hit.width, 8.);
                        assert!((hit.x + hit.width / 2. - d.center()).abs() < 0.001);
                    }
                    Axis::Y => {
                        assert_eq!(d.rect.height, 1.);
                        assert_eq!(hit.height, 8.);
                        assert!((hit.y + hit.height / 2. - d.center()).abs() < 0.001);
                    }
                }
            }
            // Only the 1 DIP divider consumes space; overlay targets do not widen the gap.
            let area = g
                .panels
                .iter()
                .copied()
                .chain(g.dividers.iter().map(|d| d.rect))
                .map(area)
                .sum::<f32>();
            let crossing = if layout == Layout::FourGrid { BAR_WIDTH * BAR_WIDTH } else { 0. };
            assert!((area - crossing - 1200. * 800.).abs() < 0.5);
        }
    }
    #[test]
    fn grabbing_either_edge_of_transparent_target_never_jumps_or_moves_the_other_split() {
        for layout in layouts() {
            let model = State { layout, ..State::default() };
            for index in 0..model.geometry(1200., 800.).dividers.len() {
                for offset in [-4., -1., 0., 1., 4.] {
                    let mut state = State {
                        layout,
                        ratios: if layout==Layout::ThreeColumns {[0.3,0.7]}else{[0.4,0.6]},
                        ..Default::default()
                    };
                    let initial = state.geometry(1200., 800.).dividers[index];
                    let before = state.ratios;
                    let pointer = initial.center() + offset;
                    let grab = initial.grab(pointer).unwrap();
                    state.drag_grab(initial, pointer, grab);
                    assert_eq!(state.ratios, before, "click must not recenter the bar");
                    for delta in [37., -20., 52.] {
                        let divider = state.geometry(1200., 800.).dividers[index];
                        state.drag_grab(divider, pointer + delta, grab);
                        let actual = state.geometry(1200., 800.).dividers[index].center();
                        assert!((actual - initial.center() - delta).abs() < 0.001);
                        assert_eq!(state.ratios[1 - index], before[1 - index]);
                    }
                }
            }
        }
    }
    #[test]
    fn captured_motion_outside_entire_content_still_resizes_and_clamps_minimums() {
        for layout in layouts() {
            let model = State { layout, ..State::default() };
            for index in 0..model.geometry(1200., 800.).dividers.len() {
                let mut state = State {
                    layout,
                    ..Default::default()
                };
                let initial = state.geometry(1200., 800.).dividers[index];
                let grab = initial.grab(initial.center() + 4.).unwrap();
                for coordinate in [-10000., 10000., -1., 1400.] {
                    let divider = state.geometry(1200., 800.).dividers[index];
                    state.drag_grab(divider, coordinate, grab);
                    let g = state.geometry(1200., 800.);
                    for panel in &g.panels {
                        assert!(panel.width >= 240. - 0.001 && panel.height >= 140. - 0.001);
                    }
                    assert!(state.ratios[index] > 0. && state.ratios[index] < 1.);
                }
            }
        }
    }
    #[test]
    fn transparent_targets_stay_inside_content_even_at_degenerate_sizes() {
        for layout in layouts() {
            for (width, height) in [
                (0., 0.),
                (1., 1.),
                (4., 8.),
                (10., 10.),
                (640., 420.),
                (1920., 1080.),
            ] {
                for divider in (State {
                    layout,
                    ..Default::default()
                })
                .geometry(width, height)
                .dividers
                {
                    let hit = divider.hit_rect(width, height);
                    assert!(hit.x >= 0. && hit.y >= 0. && hit.width >= 0. && hit.height >= 0.);
                    assert!(
                        hit.x + hit.width <= width + 0.001 && hit.y + hit.height <= height + 0.001
                    );
                }
            }
        }
    }
    #[test]
    fn invalid_or_wrong_bar_grab_cannot_modify_ratios_and_resize_preserves_capture_offset() {
        let mut state = State {
            layout: Layout::LeftOneRightTwo,
            ratios: [0.37, 0.64],
            ..Default::default()
        };
        let g = state.geometry(1000., 800.);
        assert!(g.dividers[0].grab(f32::NAN).is_none());
        assert!(g.dividers[0].grab(f32::INFINITY).is_none());
        let grab = g.dividers[0].grab(g.dividers[0].center() + 4.).unwrap();
        let before = state.ratios;
        state.drag_grab(g.dividers[1], 300., grab);
        assert_eq!(state.ratios, before);
        let resized = state.geometry(1600., 1000.).dividers[0];
        state.drag_grab(resized, resized.center() + 4., grab);
        assert!((state.ratios[0] - before[0]).abs() < 0.00001);
        assert_eq!(state.ratios[1], before[1]);
    }
    #[test]
    fn all_layouts_tile_content_without_overlap_at_all_sizes() {
        for layout in [
            Layout::Single,
            Layout::LeftRight,
            Layout::TopBottom,
            Layout::LeftOneRightTwo,
            Layout::TopOneBottomTwo,
            Layout::ThreeColumns,
        ] {
            for (width, height) in [
                (1120., 700.),
                (640., 420.),
                (10., 4.),
                (0., 0.),
                (1920., 1080.),
            ] {
                let state = State {
                    layout,
                    ratios: [0.23, 0.71],
                    ..Default::default()
                };
                let g = state.geometry(width, height);
                assert_eq!(g.panels.len(), layout.count());
                let all: Vec<_> = g
                    .panels
                    .iter()
                    .copied()
                    .chain(g.dividers.iter().map(|d| d.rect))
                    .collect();
                assert!((all.iter().copied().map(area).sum::<f32>() - width * height).abs() < 0.5);
                for (i, a) in all.iter().enumerate() {
                    assert!(a.width >= 0. && a.height >= 0. && a.x >= 0. && a.y >= 0.);
                    assert!(a.x + a.width <= width + 0.001 && a.y + a.height <= height + 0.001);
                    for b in &all[i + 1..] {
                        let overlap = (a.x + a.width).min(b.x + b.width) - a.x.max(b.x);
                        let vertical = (a.y + a.height).min(b.y + b.height) - a.y.max(b.y);
                        assert!(overlap <= 0.001 || vertical <= 0.001);
                    }
                }
            }
        }
    }
    #[test]
    fn both_three_pane_dividers_move_independently_and_clamp() {
        for layout in [Layout::LeftOneRightTwo, Layout::TopOneBottomTwo] {
            let mut s = State {
                layout,
                ..Default::default()
            };
            let g = s.geometry(1200., 800.);
            s.drag(g.dividers[0], -1000.);
            assert!(s.ratios[0] > 0. && s.ratios[0] < 0.5);
            assert_eq!(s.ratios[1], 0.5);
            s.drag(g.dividers[1], 10000.);
            assert!(s.ratios[1] > 0.5 && s.ratios[1] < 1.);
            let before = s.ratios;
            s.drag(g.dividers[0], f32::NAN);
            assert_eq!(s.ratios, before);
        }
    }
    #[test]
    fn resize_and_dpi_preserve_ratios_in_logical_coordinates() {
        let mut s = State {
            layout: Layout::LeftRight,
            ..Default::default()
        };
        let d = s.geometry(1000., 700.).dividers[0];
        s.drag(d, 350.);
        let ratio = s.ratios[0];
        for width in [800., 1000., 1600.] {
            let g = s.geometry(width, 700.);
            assert!((g.panels[0].width / (width - BAR_WIDTH) - ratio).abs() < 0.0001);
        }
        for scale in [1., 1.25, 1.5, 2.] {
            let logical = 1000. * scale / scale;
            assert_eq!(
                s.geometry(logical, 700.).panels,
                s.geometry(1000., 700.).panels
            );
        }
    }
    #[test]
    fn invalid_dimensions_and_ratios_cannot_poison_layout() {
        let s = State {
            layout: Layout::TopOneBottomTwo,
            ratios: [f32::NAN, f32::INFINITY],
            ..Default::default()
        };
        for r in s.geometry(f32::NAN, f32::INFINITY).panels {
            assert!(
                r.x.is_finite() && r.y.is_finite() && r.width.is_finite() && r.height.is_finite()
            );
        }
    }
    #[test]
    fn changing_layout_preserves_ratios_and_bounds_active_pane() {
        let mut s = State {
            layout: Layout::LeftOneRightTwo,
            ratios: [0.3, 0.7],
            active: 2,
            ..Default::default()
        };
        s.set_layout(Layout::LeftRight);
        assert_eq!(s.active, 1);
        s.set_layout(Layout::Single);
        assert_eq!(s.active, 0);
        assert_eq!(s.ratios, [0.3, 0.7]);
    }

    #[test]
    fn closing_from_left_and_stacked_right_preserves_the_surviving_split() {
        let state = State {
            layout: Layout::LeftOneRightTwo,
            ratios: [0.58, 0.43],
            active: 2,
            ..Default::default()
        };
        let upper_right = state.close_plan(1).unwrap();
        assert_eq!(upper_right.geometry.layout, Layout::LeftRight);
        assert_eq!(upper_right.geometry.ratios[0], 0.58);
        assert_eq!(upper_right.geometry.active, 1);
        assert_eq!(upper_right.promoted, None);
        let lower_right = state.close_plan(2).unwrap();
        assert_eq!(lower_right.geometry.layout, Layout::LeftRight);
        assert_eq!(lower_right.geometry.active, 1);
        let left = state.close_plan(0).unwrap();
        assert_eq!(left.geometry.layout, Layout::TopBottom);
        assert_eq!(left.geometry.ratios[0], 0.43);
        assert_eq!(left.geometry.order, [1, 0, 2, 3]);
        assert_eq!(left.geometry.active, 0);
        assert_eq!(left.promoted, Some(2));
    }

    #[test]
    fn close_uses_spatial_position_after_reordering_portions_of_the_split() {
        let state = State {
            layout: Layout::LeftTwoRightOne,
            ratios: [0.63, 0.32],
            active: 2,
            order: [2, 0, 1, 3],
        };
        let right = state.close_plan(1).unwrap();
        assert_eq!(right.geometry.layout, Layout::TopBottom);
        assert_eq!(right.geometry.ratios[0], 0.32);
        assert_eq!(right.geometry.order, [1, 0, 2, 3]);
        assert_eq!(right.geometry.active, 1);
        let lower_left = state.close_plan(0).unwrap();
        assert_eq!(lower_left.geometry.layout, Layout::LeftRight);
        assert_eq!(lower_left.geometry.ratios[0], 0.63);
        assert_eq!(lower_left.geometry.order, [0, 1, 2, 3]);
        assert_eq!(lower_left.promoted, Some(2));
    }

    #[test]
    fn closing_one_of_three_columns_redistributes_width_then_reaches_single() {
        let state = State { layout: Layout::ThreeColumns, ratios: [0.2, 0.7], ..Default::default() };
        let pair = state.close_plan(1).unwrap().geometry;
        assert_eq!(pair.layout, Layout::LeftRight);
        assert!((pair.ratios[0] - 0.4).abs() < 0.001);
        assert!(pair.close_plan(2).is_none());
        let single = pair.close_plan(1).unwrap().geometry;
        assert_eq!(single.layout, Layout::Single);
        assert_eq!(single.active, 0);
        assert!(single.close_plan(0).is_none());
    }
}
