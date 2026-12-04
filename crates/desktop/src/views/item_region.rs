//! Pointer ownership includes the icon-to-right body and reordered metadata content.
//! Bounds come from painting in window-global logical pixels; no DPI conversion.
use super::geometry::{Geometry,LayoutKind};
use crate::directory_marquee::input::Rect;

const MAX_PREFIX_CELLS: usize = 11;
const EMPTY: Rect = Rect { x: 0., y: 0., w: 0., h: 0. };

/// Bounded row-local metadata spans before a reordered Name column. Name's tree
/// gutter is deliberately absent; the ordinary icon-to-right span stays intact.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Spec {
    pub icon_left: f32,
    prefix: [(f32, f32); MAX_PREFIX_CELLS],
    len: usize,
}
impl Spec {
    pub fn new(icon_left: f32) -> Self { Self { icon_left, prefix: [(0., 0.); MAX_PREFIX_CELLS], len: 0 } }
    pub fn add_metadata(&mut self, left: f32, right: f32) {
        if self.len < MAX_PREFIX_CELLS && left.is_finite() && right.is_finite() && left >= 0. && right > left {
            self.prefix[self.len] = (left, right); self.len += 1;
        }
    }
    pub fn metadata(&self) -> impl Iterator<Item = (f32, f32)> + '_ { self.prefix[..self.len].iter().copied() }
}

pub(crate) struct Regions { rects: [Rect; MAX_PREFIX_CELLS + 1], len: usize }
impl Regions {
    pub fn iter(&self) -> impl Iterator<Item = Rect> + '_ { self.rects[..self.len].iter().copied() }
    fn push(&mut self, rect: Rect) { if self.len < self.rects.len() { self.rects[self.len] = rect; self.len += 1; } }
}

/// One source for pointer ownership, cursor/tooltip and hover. Metadata cells are
/// clipped separately, so column padding and Name's leading gutter remain blank.
pub(crate) fn regions(g: Geometry, row: Rect, clip: Rect, spec: Spec, right: f32, details_inset: f32) -> Regions {
    let mut result = Regions { rects: [EMPTY; MAX_PREFIX_CELLS + 1], len: 0 };
    let valid = |r: Rect| [r.x, r.y, r.w, r.h, r.x + r.w, r.y + r.h].iter().all(|v| v.is_finite()) && r.w > 0. && r.h > 0.;
    if !valid(row) || !valid(clip) || !g.highlight_height.is_finite() || g.highlight_height <= 0.
        || ![spec.icon_left, right, details_inset].iter().all(|v| v.is_finite() && *v >= 0.) { return result; }
    if g.kind == LayoutKind::Details {
        for (left, right) in spec.metadata() {
            let x = (row.x + left).max(row.x).max(clip.x);
            let end = (row.x + right).min(row.x + row.w).min(clip.x + clip.w);
            let y = (row.y + 1.).max(clip.y);
            let bottom = (row.y + 1. + g.highlight_height).min(row.y + row.h).min(clip.y + clip.h);
            if end > x && bottom > y { result.push(Rect { x, y, w: end - x, h: bottom - y }); }
        }
    }
    if let Some(body) = bounds(g, row, clip, spec.icon_left, right, details_inset) { result.push(body); }
    result
}

pub(crate) fn bounds(g:Geometry,row:Rect,clip:Rect,left:f32,right:f32,details_inset:f32)->Option<Rect> {
    let valid=|r:Rect|[r.x,r.y,r.w,r.h,r.x+r.w,r.y+r.h].iter().all(|v|v.is_finite())&&r.w>0.&&r.h>0.;
    if !valid(row)||!valid(clip)||![left,right,details_inset,g.highlight_height].iter().all(|v|v.is_finite()&&*v>=0.) {return None;}
    let (x,end)=match g.kind {
        // `left` is the actual content/icon start, including recursive indentation.
        // The decorative selection surface is wider and is not an input target.
        LayoutKind::Details=>(row.x+left,(row.x+row.w).min(clip.x+clip.w-details_inset)),
        LayoutKind::Icons=>(row.x+4.,row.x+row.w-4.),
        _=>(row.x+left,row.x+row.w-right),
    };
    let top=row.y+if g.kind==LayoutKind::Icons{0.}else{1.};
    let x=x.max(clip.x);let y=top.max(clip.y);
    let end=end.min(clip.x+clip.w);let bottom=(top+g.highlight_height).min(row.y+row.h).min(clip.y+clip.h);
    if end>x&&bottom>y {Some(Rect{x,y,w:end-x,h:bottom-y})}else{None}
}

#[cfg(test)]mod tests {
    use super::*;
    fn rect(x:f32,y:f32,w:f32,h:f32)->Rect{Rect{x,y,w,h}}
    #[test]fn filename_right_whitespace_belongs_to_each_item_surface(){
        for kind in [LayoutKind::Details,LayoutKind::List,LayoutKind::Icons,LayoutKind::TypeCards]{
            let g=Geometry::new(kind,640.,28.,13.,8.,48.,100);
            let row=rect(100.,200.,g.item_width,if kind==LayoutKind::Icons{g.highlight_height}else{g.band_height});
            let body=bounds(g,row,rect(100.,200.,640.,480.),12.,12.,6.).unwrap();
            // The name ends well before the item's right cap.
            assert!(body.contains(body.x+body.w-3.,body.y+body.h/2.));
            assert!(!body.contains(row.x-1.,body.y));
            assert!(!body.contains(row.x+row.w+1.,body.y));
            assert!(!body.contains(body.x,body.y+body.h));
        }
    }
    #[test]fn icon_tile_gutters_and_reserved_row_space_stay_blank(){
        let g=Geometry::new(LayoutKind::Icons,640.,28.,13.,8.,48.,100);
        let clip=rect(0.,0.,640.,480.);let a=bounds(g,rect(0.,0.,g.item_width,g.highlight_height),clip,12.,12.,6.).unwrap();
        let b=bounds(g,rect(g.item_width+g.gap,0.,g.item_width,g.highlight_height),clip,12.,12.,6.).unwrap();
        assert!(!a.contains(g.item_width+g.gap/2.,10.)&&!b.contains(g.item_width+g.gap/2.,10.));
        assert!(!a.contains(20.,g.highlight_height+3.));assert!(g.band_height>g.highlight_height+3.);
    }
    #[test]fn list_column_gap_and_two_dip_row_gap_stay_blank(){
        let g=Geometry::new(LayoutKind::List,640.,28.,13.,8.,48.,120);
        let clip=rect(0.,0.,640.,480.);let a=bounds(g,rect(0.,0.,g.item_width,g.band_height),clip,12.,12.,6.).unwrap();
        let b=bounds(g,rect(0.,g.band_height,g.item_width,g.band_height),clip,12.,12.,6.).unwrap();
        assert!(!a.contains(100.,g.band_height-0.5)&&!b.contains(100.,g.band_height-0.5));
        assert!(!a.contains(g.item_width+g.gap/2.,10.));
    }
    #[test]fn details_clipping_does_not_reintroduce_a_gutter_before_an_offscreen_icon(){
        let g=Geometry::new(LayoutKind::Details,900.,28.,13.,8.,48.,100);
        let body=bounds(g,rect(-100.,100.,900.,28.),rect(0.,100.,400.,480.),12.,12.,6.).unwrap();
        assert_eq!(body,rect(0.,101.,394.,26.));
        assert!(body.contains(3.,110.));assert!(!body.contains(397.,110.));
    }
    #[test]fn details_body_ends_at_the_last_column_even_with_room_to_the_right(){
        let g=Geometry::new(LayoutKind::Details,1200.,28.,13.,8.,48.,100);
        let clip=rect(80.,100.,1200.,480.);
        for row in [rect(80.,100.,680.,28.),rect(-40.,100.,680.,28.)] {
            let item=regions(g,row,clip,Spec::new(24.),16.,6.);
            let hit=|x|item.iter().any(|r|r.contains(x,110.));
            let end=row.x+row.w;
            assert!(hit(end-1.));
            assert!(!hit(end)&&!hit(end+20.));
            assert!(!item.iter().any(|r|r.contains(end-1.,row.y+row.h-0.5)));
        }
    }
    #[test]fn left_of_icon_is_blank_but_short_names_keep_their_right_side(){
        for kind in [LayoutKind::Details,LayoutKind::List,LayoutKind::TypeCards]{
            for scale in [1.,1.25,1.5,1.75,2.,2.25,2.5,3.] {
                for depth in [0.,8.,64.,320.] {
                    let g=Geometry::new(kind,900.,28.,13.,8.,48.,100);
                    let row=rect(100.,200.,900.,g.band_height);
                    let icon_left=31.+depth;
                    let body=bounds(g,row,rect(100.,200.,900.,480.),icon_left,12.,6.).unwrap();
                    let y=(body.y+body.h/2.)*scale/scale;
                    assert!(!body.contains((row.x+icon_left-1.)*scale/scale,y));
                    assert!(body.contains((row.x+icon_left+1.)*scale/scale,y));
                    assert!(body.contains((body.x+body.w-1.)*scale/scale,y));
                }
            }
        }
    }
    #[test]fn clipping_never_claims_another_pane_or_a_nonexistent_item(){
        let g=Geometry::new(LayoutKind::List,640.,28.,13.,8.,48.,100);
        let body=bounds(g,rect(420.,100.,240.,28.),rect(480.,110.,100.,100.),12.,12.,6.).unwrap();
        assert_eq!(body,rect(480.,110.,100.,17.));
        assert!(!body.contains(479.,115.));assert!(!body.contains(581.,115.));
        assert!(bounds(g,rect(0.,0.,240.,28.),rect(480.,110.,100.,100.),12.,12.,6.).is_none());
    }
    #[test]fn invalid_or_completely_clipped_bounds_fail_closed(){
        let g=Geometry::default();let row=rect(0.,0.,240.,28.);let clip=rect(0.,0.,640.,480.);
        for bad in [rect(0.,0.,0.,28.),rect(f32::NAN,0.,240.,28.),rect(0.,0.,f32::INFINITY,28.)]{assert!(bounds(g,bad,clip,12.,12.,6.).is_none());}
        assert!(bounds(g,row,clip,f32::NAN,12.,6.).is_none());
    }
    #[test]fn reordered_name_keeps_real_metadata_and_tree_gutter_distinct(){
        let g=Geometry::new(LayoutKind::Details,640.,28.,13.,8.,48.,100);
        let row=rect(320.,100.,640.,28.);let clip=rect(320.,100.,640.,480.);
        let mut spec=Spec::new(132.);spec.add_metadata(18.,84.);
        let regions=regions(g,row,clip,spec,16.,6.);
        let hit=|x|regions.iter().any(|r|r.contains(x,110.));
        assert!(hit(340.)); // Actual metadata before the Name column.
        assert!(!hit(410.)&&!hit(451.)); // Reordered Name's arrow/leading gutter.
        assert!(hit(453.)&&hit(950.)); // Icon, a short name and the right item area.
        assert!(!hit(319.)&&!hit(956.));
    }
    #[test]fn metadata_padding_gaps_stay_blank_and_horizontal_clipping_is_local(){
        let g=Geometry::new(LayoutKind::Details,900.,28.,13.,8.,48.,100);
        let mut spec=Spec::new(320.);spec.add_metadata(18.,74.);spec.add_metadata(94.,160.);
        let result=regions(g,rect(-120.,100.,900.,28.),rect(0.,100.,400.,480.),spec,16.,6.);
        let hits:Vec<_>=result.iter().collect();
        assert_eq!(hits,vec![rect(0.,101.,40.,26.),rect(200.,101.,194.,26.)]);
        assert!(!hits.iter().any(|r|r.contains(100.,110.)));
        assert!(hits.iter().all(|r|r.x>=0.&&r.x+r.w<=400.));
    }
    #[test]fn prefix_regions_are_bounded_and_do_not_change_first_name_layout(){
        let g=Geometry::new(LayoutKind::Details,900.,28.,13.,8.,48.,100);
        let row=rect(0.,0.,900.,28.);let clip=rect(0.,0.,900.,480.);
        let plain=Spec::new(22.);
        assert_eq!(regions(g,row,clip,plain,16.,6.).iter().collect::<Vec<_>>(),
            vec![bounds(g,row,clip,22.,16.,6.).unwrap()]);
        let mut many=Spec::new(500.);
        for i in 0..100 {many.add_metadata(i as f32*10.,i as f32*10.+5.);}
        assert_eq!(many.metadata().count(),MAX_PREFIX_CELLS);
        assert_eq!(regions(g,row,clip,many,16.,6.).iter().count(),MAX_PREFIX_CELLS+1);
    }
    #[test]fn invalid_geometry_does_not_leave_metadata_as_an_accidental_item_target(){
        let g=Geometry::new(LayoutKind::Details,900.,28.,13.,8.,48.,100);
        let row=rect(0.,0.,900.,28.);let clip=rect(0.,0.,900.,480.);
        let mut spec=Spec::new(f32::NAN);spec.add_metadata(18.,74.);
        assert_eq!(regions(g,row,clip,spec,16.,6.).iter().count(),0);
        spec.icon_left=100.;
        assert_eq!(regions(g,row,clip,spec,f32::INFINITY,6.).iter().count(),0);
        assert_eq!(regions(g,row,clip,spec,16.,f32::NAN).iter().count(),0);
    }
}
