//! One saved logical placement; layout clamping is not a new user scroll.
use crate::views::{Geometry, LayoutKind};
use fm_contracts::{LocatedFile, RowId, Ticket, ViewSummary, ViewOptions};
pub(crate) enum Confirmation { Pending, Repaint, Confirmed, Retained, UserControl }

pub(crate) struct RestoredViewport {
    ticket: Ticket,
    revision: u64,
    query: u64,
    epoch: u64,
    root: RowId,
    root_file: LocatedFile,
    rows: usize,
    target_row: Option<RowId>,
    pub index: usize,
    pub ratio: f32,
    measured: Option<(f32, f32)>,
    applied: Option<Geometry>,
    confirmed: bool,
    confirmed_max: Option<(f32,f32)>,
    presented: bool,
    memory_revision: u64,
    options: ViewOptions,
    scope: fm_application::SearchScope,
}
impl RestoredViewport {
    pub fn new(view: &ViewSummary, ratio: f32, target_row: Option<RowId>, options: ViewOptions, scope: fm_application::SearchScope) -> Option<Self> {
        if view.cache_epoch == 0 || view.rows == 0 { return None; }
        Some(Self { ticket: view.ticket, revision: view.revision, query: view.query_generation,
            epoch: view.cache_epoch, root: view.root, root_file: view.root_file.clone()?,
            rows: view.rows, target_row, index: view.anchor_index.min(view.rows-1),
            ratio: if ratio.is_finite() {ratio.clamp(0.,0.999999)} else {0.},
            measured: None, applied: None, confirmed: false, confirmed_max: None, presented: false,
            memory_revision:view.memory_revision,options,scope })
    }
    pub fn matches(&self, view: &ViewSummary, row: Option<RowId>) -> bool {
        self.ticket == view.ticket && self.revision == view.revision
            && self.query == view.query_generation && self.epoch == view.cache_epoch
            && self.root == view.root && Some(&self.root_file) == view.root_file.as_ref()
            && self.rows == view.rows
            && match (self.target_row,row) {(Some(a),Some(b))=>a==b,_=>true}
    }
    pub fn confirmed(&self) -> bool { self.confirmed }
    pub fn unpresented(&self) -> bool { !self.presented }
    pub fn unchanged_memory(&self, view: &ViewSummary, options: &ViewOptions, scope: fm_application::SearchScope) -> bool {
        self.memory_revision==view.memory_revision && self.options==*options && self.scope==scope
    }
    pub fn height(&self, fallback: f32) -> f32 { self.measured.map_or(fallback,|(_,h)|h) }
    pub fn measure(&mut self, width: f32, height: f32) -> bool {
        self.presented=true;
        if !width.is_finite() || !height.is_finite() || width <= 0. || height <= 0. {
            self.confirmed=false;self.measured=None;self.applied=None;return false;
        }
        let changed=self.measured.is_none_or(|(w,h)|(w-width).abs()>0.5||(h-height).abs()>0.5);
        if changed {self.measured=Some((width,height));self.confirmed=false;self.applied=None;}
        changed
    }
    pub fn needs_apply(&self, geometry: Geometry) -> bool { self.applied != Some(geometry) }
    pub fn applied(&mut self, geometry: Geometry) {self.applied=Some(geometry);self.confirmed=false;}
    pub fn confirm(&mut self, geometry: Geometry, width: f32, height: f32,
        x: f32, y: f32, max_x: f32, max_y: f32) -> Confirmation {
        if self.applied != Some(geometry)
            || self.measured.is_none_or(|(w,h)|(w-width).abs()>0.5||(h-height).abs()>0.5)
            || ![width,height,x,y,max_x,max_y,geometry.band_height].iter().all(|v|v.is_finite())
            || width<=0. || height<=0. || geometry.band_height<=0. || max_x<0. || max_y<0.
            || geometry.columns==0 || geometry.list_rows==0 {return Confirmation::Pending;}
        if geometry.kind==LayoutKind::List
            && (geometry.with_list_height(height).list_rows != geometry.list_rows
                || !geometry.item_width.is_finite() || !geometry.gap.is_finite()
                || geometry.item_width+geometry.gap<=0.) {return Confirmation::Pending;}
        if self.confirmed_max.is_some_and(|(x,y)|(x-max_x).abs()>0.51||(y-max_y).abs()>0.51) {
            self.confirmed=false;self.applied=None;self.confirmed_max=Some((max_x,max_y));return Confirmation::Repaint;
        }
        self.confirmed_max=Some((max_x,max_y));
        let desired_x=if geometry.kind==LayoutKind::List {-geometry.horizontal_offset_for(self.index)} else {x};
        // List columns contain every fitted row; their vertical extent cannot
        // express an arbitrary source remainder as a vertical scroll offset.
        let desired_y=if geometry.kind==LayoutKind::List {0.} else {-geometry.offset_for(self.index,self.ratio)};
        let offset_matches=(x-desired_x.clamp(-max_x,0.)).abs()<=0.51 && (y-desired_y.clamp(-max_y,0.)).abs()<=0.51;
        if !offset_matches {return if self.confirmed {Confirmation::UserControl} else {Confirmation::Pending};}
        if geometry.kind==LayoutKind::List {
            let left=geometry.horizontal_offset_for(self.index);
            if left+geometry.item_width <= -x || left >= -x+width {return Confirmation::Pending;}
        }
        if self.confirmed {return Confirmation::Retained;}
        self.confirmed=true;
        self.confirmed_max=Some((max_x,max_y));
        Confirmation::Confirmed
    }
}
