//! Drag insertion extents and post-commit FLIP offsets, keyed by stable identities.
use std::{collections::BTreeMap,time::{Duration,Instant}};
const DURATION:Duration=Duration::from_millis(160);
#[derive(Clone,Copy,Debug,PartialEq,Eq,PartialOrd,Ord)]pub enum Edge{Before,After}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]pub struct Zone{pub surface:u8,pub id:u64,pub slot:bool}
pub fn tab_edge(source:Option<usize>,target:Option<usize>)->Edge{if matches!((source,target),(Some(a),Some(b))if a<b){Edge::After}else{Edge::Before}}
#[derive(Clone)]pub struct Tween{from:f32,to:f32,start:Option<Instant>}
impl Tween{
 pub fn new(value:f32)->Self{Self{from:value,to:value,start:None}}
 pub fn value(&self,now:Instant)->f32{let p=self.start.map_or(1.,|s|(now.saturating_duration_since(s).as_secs_f32()/DURATION.as_secs_f32()).clamp(0.,1.));self.from+(self.to-self.from)*(1.-(1.-p).powi(3))}
 pub fn retarget(&mut self,to:f32,now:Instant){if !to.is_finite()||self.to==to{return;}self.from=self.value(now);self.to=to;self.start=Some(now);}
 pub(crate) fn moving(&self,now:Instant)->bool{(self.value(now)-self.to).abs()>0.01}
 pub(crate) fn finish(&mut self){self.from=self.to;self.start=None;}
}
// The original hit-test geometry stays stable. Shift only siblings between
// the dragged item and the destination, leaving a single hole at the destination.
fn sibling_shifts(order: &[u64], source: u64, target: u64, edge: Edge, pitch: f32) -> BTreeMap<u64, f32> {
    let Some(from) = order.iter().position(|id| *id == source) else { return BTreeMap::new(); };
    let boundary = if target == 0 {
        order.iter().position(|id| *id == 0).unwrap_or(order.len())
    } else {
        let Some(at) = order.iter().position(|id| *id == target) else { return BTreeMap::new(); };
        at + usize::from(edge == Edge::After)
    };
    let to = boundary.saturating_sub(usize::from(from < boundary));
    if from < to {
        order[from + 1..=to].iter().map(|id| (*id, -pitch)).collect()
    } else {
        order[to..from].iter().map(|id| (*id, pitch)).collect()
    }
}

#[derive(Default)]pub struct Layout{
 target:Option<(Zone,Edge,f32)>,gaps:BTreeMap<(u8,u64,Edge),Tween>,references:BTreeMap<(u8,u64),f32>,
 order:Vec<u64>,tabs:BTreeMap<u64,(f32,f32)>,flips:BTreeMap<u64,Tween>,
 pending:Option<(u64,f32,BTreeMap<u64,f32>)>,
 drag_target: Option<(Zone,u64,Edge)>,
 drag_offsets: BTreeMap<(u8,u64),Tween>,
}
impl Layout{
 pub fn moving(&self,now:Instant)->bool{self.gaps.values().chain(self.flips.values()).chain(self.drag_offsets.values()).any(|m|m.moving(now))}
 pub fn measure_reference(&mut self,surface:u8,id:u64,extent:f32){if extent.is_finite()&&extent>0.{self.references.insert((surface,id),extent);}}
 pub fn reference_extent(&self,surface:u8,id:u64)->Option<f32>{self.references.get(&(surface,id)).copied()}
 pub fn hover(&mut self,z:Zone,inside:bool,allowed:bool,edge:Edge,extent:f32,now:Instant)->bool{
  let next=if inside&&allowed&&extent.is_finite(){Some((z,edge,extent.clamp(0.,2048.)))}else if self.target.is_some_and(|t|t.0==z){None}else{return false;};
  if self.target==next{return false;}self.target=next;
  for (&(surface,id,e),motion) in &mut self.gaps{let value=next.filter(|t|t.0.surface==surface&&t.0.id==id&&t.1==e).map_or(0.,|t|t.2);motion.retarget(value,now);}
  if let Some((z,e,extent))=next{self.gaps.entry((z.surface,z.id,e)).or_insert_with(||Tween::new(0.)).retarget(extent,now);}true
 }
 pub fn cancel(&mut self, now: Instant) -> bool {
    let changed = self.target.take().is_some() | self.drag_target.take().is_some();
    if changed {
        for motion in self.gaps.values_mut().chain(self.drag_offsets.values_mut()) {
            motion.retarget(0., now);
        }
    }
    changed
 }
 pub fn commit(&mut self, surface: u8) {
    self.gaps.retain(|key,_| key.0 != surface);
    self.drag_offsets.retain(|key,_| key.0 != surface);
    if self.target.is_some_and(|target| target.0.surface == surface) { self.target = None; }
    if self.drag_target.is_some_and(|target| target.0.surface == surface) { self.drag_target = None; }
 }
 pub fn hover_order(&mut self, zone: Zone, source: u64, order: &[u64], edge: Edge,
     pitch: f32, permitted: bool, now: Instant) -> bool {
    let offsets = if permitted && pitch.is_finite() && pitch > 0. {
        sibling_shifts(order, source, zone.id, edge, pitch)
    } else if self.drag_target.is_some_and(|(target, _, _)| target == zone) {
        BTreeMap::new()
    } else {
        return false;
    };
    let next = (!offsets.is_empty()).then_some((zone, source, edge));
    if next == self.drag_target { return false; }
    self.drag_target = next;
    for (&(surface,id), motion) in &mut self.drag_offsets {
        let next = if surface == zone.surface { offsets.get(&id).copied().unwrap_or(0.) } else { 0. };
        motion.retarget(next, now);
    }
    for (id, offset) in offsets {
        self.drag_offsets.entry((zone.surface,id)).or_insert_with(|| Tween::new(0.)).retarget(offset, now);
    }
    true
 }
 pub fn source_lifted(&self, surface: u8, id: u64) -> bool {
    self.drag_target.is_some_and(|(target, source, _)| target.surface == surface && source == id)
 }
 pub fn hover_tab(&mut self, target: u64, source: u64, order: Option<&[u64]>, edge: Edge,
     pitch: f32, inside: bool, allowed: bool) -> bool {
    let zone = Zone { surface: 2, id: target, slot: false };
    let now = Instant::now();
    self.hover(zone, inside, allowed, edge, 0., now)
        | self.hover_order(zone, source, order.unwrap_or_default(), edge, pitch,
            order.is_some() && inside && allowed, now)
 }
 pub fn reorder_offset(&mut self, surface: u8, id: u64, now: Instant, reduced: bool) -> (f32,bool) {
    let key = (surface,id);
    let Some(motion) = self.drag_offsets.get_mut(&key) else { return (0.,false); };
    if reduced { motion.finish(); }
    let value = motion.value(now);
    let moving = motion.moving(now);
    if !moving && motion.to == 0. { self.drag_offsets.remove(&key); }
    (value,moving)
 }
 pub fn tab_extent(&self, id: u64) -> Option<f32> {
    self.tabs.get(&id).map(|(_, width)| *width)
 }
 pub fn tab_bounds(&self, id: u64) -> Option<(f32, f32)> {
    self.tabs.get(&id).copied()
 }
 pub fn sample(&mut self,surface:u8,id:u64,now:Instant,reduced:bool)->(f32,f32,bool){
  let mut values=[0.,0.];let mut moving=false;
  for (i,edge) in [Edge::Before,Edge::After].into_iter().enumerate(){let key=(surface,id,edge);if let Some(m)=self.gaps.get_mut(&key){if reduced{m.finish();}values[i]=m.value(now);moving|=m.moving(now);if !m.moving(now)&&m.to==0.{self.gaps.remove(&key);}}}
  (values[0],values[1],moving)
 }
 pub fn measure_tab(&mut self,id:u64,x:f32,width:f32){if x.is_finite()&&width.is_finite()&&width>0.{self.tabs.insert(id,(x,width));}}
 pub fn prepare_tab_drop(&mut self, source: u64, x: f32) {
    if x.is_finite() {
        let now = Instant::now();
        let positions = self.tabs.iter().map(|(&id, &(left, _))| {
            let offset = self.drag_offsets.get(&(2,id)).map_or(0., |motion| motion.value(now));
            (id, left + offset)
        }).collect();
        self.pending = Some((source,x,positions));
    }
    self.commit(2);
 }
 #[cfg(test)]
 pub fn begin_tabs(&mut self, order: &[u64], now: Instant) {
    let widths = order.iter().map(|&id| (id, self.tab_extent(id).unwrap_or(0.))).collect::<Vec<_>>();
    self.begin_tabs_with_widths(&widths, now);
 }

 pub fn begin_tabs_with_widths(&mut self, widths: &[(u64, f32)], now: Instant) {
    if self.order.iter().copied().eq(widths.iter().map(|(id, _)| *id)) {
        self.pending = None;
        return;
    }
    if let Some((source, pick, positions)) = self.pending.take()
        && let Some(mut left) = self.tabs.values().map(|(x, _)| *x).reduce(f32::min)
    {
        self.flips.clear();
        for &(id, width) in widths {
            let before = if id == source { Some(pick) } else { positions.get(&id).copied() };
            if let Some(before) = before {
                let mut offset = Tween::new(before - left);
                offset.retarget(0., now);
                self.flips.insert(id, offset);
            }
            left += width;
        }
    }
    self.order = widths.iter().map(|(id, _)| *id).collect();
    self.tabs.retain(|id, _| self.order.contains(id));
    self.flips.retain(|id, _| self.order.contains(id));
 }
 pub fn tab_indicator(&self,id:u64)->Option<Edge>{self.target.filter(|(z,_,_)|z.surface==2&&z.id==id).map(|(_,edge,_)|edge)}
 pub fn offset(&mut self,id:u64,now:Instant,reduced:bool)->(f32,bool){self.flips.get_mut(&id).map_or((0.,false),|m|{if reduced{m.finish();}(m.value(now),m.moving(now))})}
}
#[cfg(test)]#[path="insertion_tests.rs"]mod tests;
#[cfg(test)]
#[test]
fn live_reorder_shifts_only_affected_neighbors_and_cancels_without_a_gap() {
    use std::collections::BTreeMap;
    assert_eq!(sibling_shifts(&[10,20,30,40],10,30,Edge::After,100.),
        BTreeMap::from([(20,-100.),(30,-100.)]));
    assert_eq!(sibling_shifts(&[10,20,30,40],40,20,Edge::Before,24.),
        BTreeMap::from([(20,24.),(30,24.)]));
    assert!(sibling_shifts(&[10,20,30,40],20,30,Edge::Before,100.).is_empty());
    let now = Instant::now();
    let mut state = Layout::default();
    let zone = Zone { surface: 1, id: 0, slot: true };
    assert!(state.hover_order(zone, 10, &[10,20,30], Edge::Before, 24., true, now));
    assert!(state.source_lifted(1,10));
    assert_eq!(state.reorder_offset(1,20,now,true),(-24.,false));
    assert!(state.cancel(now));
    assert!(!state.source_lifted(1,10));
    assert_eq!(state.reorder_offset(1,20,now,true),(0.,false));
}

#[cfg(test)]
#[test]
fn changing_halves_of_the_same_bookmark_row_retargets_the_animation() {
    let now = Instant::now();
    let mut state = Layout::default();
    let row = Zone { surface: 3, id: 30, slot: false };
    let order = [10, 20, 30, 40];
    assert!(state.hover_order(row, 10, &order, Edge::Before, 24., true, now));
    assert_eq!(state.reorder_offset(3, 20, now, true), (-24., false));
    assert_eq!(state.reorder_offset(3, 30, now, true), (0., false));
    assert!(state.hover_order(row, 10, &order, Edge::After, 24., true, now));
    assert_eq!(state.reorder_offset(3, 30, now, true), (-24., false));
    assert!(state.hover_order(row, 10, &order, Edge::Before, 24., true, now));
    assert_eq!(state.reorder_offset(3, 30, now, true), (0., false));
}

#[cfg(test)]
#[test]
fn incoming_tab_moves_from_the_drop_point_and_displaced_tabs_slide_from_their_old_positions() {
    let now = Instant::now();
    let mut layout = Layout::default();
    layout.begin_tabs_with_widths(&[(1, 140.), (2, 140.)], now);
    layout.measure_tab(1, 40., 140.);
    layout.measure_tab(2, 180., 140.);
    layout.prepare_tab_drop(3, 155.);
    layout.begin_tabs_with_widths(&[(1, 100.), (3, 100.), (2, 100.)], now);
    assert_eq!(layout.offset(1, now, false), (0., false));
    assert_eq!(layout.offset(3, now, false), (15., true));
    assert_eq!(layout.offset(2, now, false), (-60., true));
    assert_eq!(layout.offset(3, now + DURATION, false), (0., false));
}
