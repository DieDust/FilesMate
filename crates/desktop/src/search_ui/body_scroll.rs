use gpui::{Bounds, ListAlignment, ListOffset, ListState, Pixels, Point, point, px};
use std::{cell::RefCell, rc::Rc};

#[derive(Clone)]
pub(crate) struct BodyScroll {
    pub(crate) list: ListState,
    /// Band start positions, followed by the total height. Grid cells in one
    /// band share its maximum height; the individual tiles keep their own height.
    starts: Rc<RefCell<Vec<f32>>>,
}
impl BodyScroll {
    pub(crate) fn new() -> Self {
        Self {list: ListState::new(0, ListAlignment::Top, px(96.)), starts: Default::default()}
    }
    pub(crate) fn reset(&self) {
        self.list.reset(0);
        self.starts.borrow_mut().clear();
    }
    pub(crate) fn sync(&self, heights: &[f32]) {
        let mut starts=Vec::with_capacity(heights.len()+1);
        let mut y=0.;
        starts.push(y);
        for height in heights {y+=height;starts.push(y);}
        if *self.starts.borrow()==starts {return;}
        let anchor=self.list.logical_scroll_top();
        *self.starts.borrow_mut()=starts;
        self.list.reset(heights.len());
        if let Some(last)=heights.len().checked_sub(1) {
            let i=anchor.item_ix.min(last);
            self.list.scroll_to(ListOffset{item_ix:i,offset_in_item:anchor.offset_in_item.clamp(px(0.),px((heights[i]-1.).max(0.)))});
        }
    }
    pub(crate) fn bounds(&self)->Bounds<Pixels>{self.list.viewport_bounds()}
    pub(crate) fn total(&self)->f32 {self.starts.borrow().last().copied().unwrap_or(0.)}
    pub(crate) fn top(&self,i:usize)->f32 {self.starts.borrow().get(i).copied().unwrap_or_else(||self.total())}
    pub(crate) fn band_at(&self,y:f32)->usize {
        let starts=self.starts.borrow();
        starts.partition_point(|p|*p<=y).saturating_sub(1).min(starts.len().saturating_sub(2))
    }
    pub(crate) fn offset(&self)->Point<Pixels>{
        let top=self.list.logical_scroll_top();
        point(px(0.),-px(self.top(top.item_ix))-top.offset_in_item)
    }
    pub(crate) fn set_offset(&self,p:Point<Pixels>){
        let max=(self.total()-f32::from(self.bounds().size.height)).max(0.);
        let y=(-f32::from(p.y)).clamp(0.,max);
        let i=self.band_at(y);
        self.list.scroll_to(ListOffset{item_ix:i,offset_in_item:px(y-self.top(i))});
    }
    pub(crate) fn reveal(&self,band:usize) {
        let top=self.top(band);let bottom=self.top(band+1);
        let height=f32::from(self.bounds().size.height);
        let current=-f32::from(self.offset().y);
        if top<current || bottom>current+height {
            let target=if bottom-top>=height {top} else {(top+bottom-height)/2.};
            self.set_offset(point(px(0.),px(-target)));
        }
    }
}
