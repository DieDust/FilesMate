//! Pure pointer ownership and painted-region hit tests. No window or file I/O.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Rect { pub x:f32, pub y:f32, pub w:f32, pub h:f32 }
impl Rect {
    pub fn covers(self,other:Self)->bool { self.x<=other.x&&self.y<=other.y&&self.x+self.w>=other.x+other.w&&self.y+self.h>=other.y+other.h }
    pub fn contains(self,x:f32,y:f32)->bool { x>=self.x&&y>=self.y&&x<self.x+self.w&&y<self.y+self.h }
    pub fn intersects(self,other:Self)->bool { self.x<other.x+other.w&&other.x<self.x+self.w&&self.y<other.y+other.h&&other.y<self.y+self.h }
    pub fn between(a:(f32,f32),b:(f32,f32))->Self { Self{x:a.0.min(b.0),y:a.1.min(b.1),w:(a.0-b.0).abs(),h:(a.1-b.1).abs()} }
}
// Keep the press point in content coordinates as the viewport scrolls.
pub(crate) fn content_point(point: (f32, f32), viewport_origin: (f32, f32),
    scroll: (f32, f32)) -> (f32, f32) {
    (point.0 - viewport_origin.0 + scroll.0, point.1 - viewport_origin.1 + scroll.1)
}
pub(crate) struct CellHit { pub index:usize, pub available:bool, pub rect:Rect }
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum HitError { Unknown, Limit }
pub(crate) fn hits(cells:&[CellHit],rect:Rect,limit:usize)->Result<Vec<usize>,HitError> {
    let mut indices=Vec::new();
    for cell in cells {
        if cell.rect.intersects(rect) {
            if !cell.available { return Err(HitError::Unknown); }
            indices.push(cell.index);
        }
    }
    indices.sort_unstable();indices.dedup();
    if indices.len()>limit { return Err(HitError::Limit); }
    Ok(indices)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Origin<K> { Unknown, Item(K), Blank, ReleasedItem(K), ReleasedBlank }
pub(crate) struct Pointer<K> { origin:Origin<K> }
impl<K> Default for Pointer<K> { fn default()->Self { Self{origin:Origin::Unknown} } }
impl<K:Copy+Eq> Pointer<K> {
    pub fn reset(&mut self) { self.origin=Origin::Unknown; }
    pub fn item(&mut self,key:K) { if self.origin==Origin::Unknown { self.origin=Origin::Item(key); } }
    pub fn can_begin_blank(&self)->bool { self.origin==Origin::Unknown }
    pub fn blank(&mut self)->bool {
        if !self.can_begin_blank() { return false; }
        self.origin=Origin::Blank;true
    }
    pub fn release(&mut self)->bool {
        match self.origin {
            Origin::Item(key)=>{ self.origin=Origin::ReleasedItem(key);false },
            Origin::Blank=>{ self.origin=Origin::ReleasedBlank;true },
            _=>false,
        }
    }
    pub fn accepts_click(&self,key:K)->bool { self.origin==Origin::ReleasedItem(key) }
}

#[cfg(test)] mod tests {
    use super::*;
    fn cell(index:usize,x:f32,y:f32,w:f32,h:f32)->CellHit { CellHit{index,available:true,rect:Rect{x,y,w,h}} }
    #[test] fn name_and_icon_union_deduplicates_one_file() {
        let regions=[cell(4,0.,0.,16.,16.),cell(4,24.,0.,65.,20.)];
        assert_eq!(hits(&regions,Rect{x:0.,y:0.,w:90.,h:20.},10),Ok(vec![4]));
    }
    #[test] fn item_body_absorbs_nested_icon_regions_without_filling_gaps() {
        let body=Rect{x:12.,y:1.,w:216.,h:26.};
        assert!(body.covers(Rect{x:24.,y:4.,w:20.,h:20.}));
        assert!(!body.covers(Rect{x:0.,y:4.,w:16.,h:20.}));
        assert!(!body.covers(Rect{x:230.,y:1.,w:8.,h:26.}));
    }
    #[test] fn item_interior_whitespace_is_owned_but_the_gap_between_surfaces_is_blank() {
        let regions=[cell(0,12.,1.,216.,26.),cell(1,12.,29.,216.,26.)];
        assert_eq!(hits(&regions,Rect{x:180.,y:1.,w:15.,h:20.},10),Ok(vec![0]));
        assert_eq!(hits(&regions,Rect{x:0.,y:27.,w:240.,h:2.},10),Ok(vec![]));
        assert_eq!(hits(&regions,Rect{x:230.,y:0.,w:8.,h:60.},10),Ok(vec![]));
    }
    #[test] fn unknown_cached_cell_rejects_the_whole_marquee() {
        let regions=[cell(0,0.,0.,10.,10.),CellHit{index:1,available:false,rect:Rect{x:20.,y:0.,w:10.,h:10.}}];
        assert_eq!(hits(&regions,Rect{x:0.,y:0.,w:40.,h:10.},10),Err(HitError::Unknown));
    }
    #[test] fn one_press_never_changes_from_file_drag_to_marquee() {
        let mut pointer=Pointer::default();pointer.item((10,3));
        assert!(!pointer.blank());assert!(!pointer.can_begin_blank());
        assert!(!pointer.release());assert!(pointer.accepts_click((10,3)));assert!(!pointer.accepts_click((10,4)));
    }
    #[test] fn blank_press_cannot_become_a_file_click_on_release() {
        let mut pointer=Pointer::default();assert!(pointer.blank());pointer.item((10,3));
        assert!(pointer.release());assert!(!pointer.accepts_click((10,3)));assert!(!pointer.release());
    }
    #[test] fn each_new_down_replaces_previous_gesture_and_unknown_is_not_blank() {
        let mut pointer=Pointer::default();assert!(!pointer.release());assert!(!pointer.accepts_click(2));
        pointer.item(2);pointer.release();pointer.reset();assert!(!pointer.accepts_click(2));
        assert!(pointer.blank());pointer.release();pointer.reset();pointer.item(3);pointer.release();assert!(pointer.accepts_click(3));
    }
    #[test] fn ctrl_and_double_click_sequences_keep_distinct_item_ownership() {
        let mut pointer=Pointer::default();
        for key in [1,2,3,3] { pointer.reset();pointer.item(key);assert!(!pointer.blank());pointer.release();assert!(pointer.accepts_click(key)); }
    }
    #[test] fn non_contiguous_grid_does_not_select_the_enclosing_range() {
        let regions=(0..6).map(|i|cell(i,(i%3)as f32*20.,(i/3)as f32*20.,10.,10.)).collect::<Vec<_>>();
        assert_eq!(hits(&regions,Rect{x:0.,y:0.,w:9.,h:40.},10),Ok(vec![0,3]));
    }
    #[test]
    fn wheel_motion_extends_the_drag_from_its_original_content_anchor() {
        let viewport = (43., 117.);
        let start = content_point((45., 125.), viewport, (0., 600.));
        let pointer = (80., 170.);
        let before = Rect::between(start, content_point(pointer, viewport, (0., 600.)));
        let after = Rect::between(start, content_point(pointer, viewport, (0., 660.)));
        let cells = [cell(3, 4., 615., 40., 19.), cell(7, 4., 680., 40., 19.)];
        assert_eq!(hits(&cells, before, 10), Ok(vec![3]));
        assert_eq!(hits(&cells, after, 10), Ok(vec![3, 7]));
        assert_eq!(hits(&cells, before, 10), Ok(vec![3]));
    }

    #[test] fn reversed_rectangles_boundaries_and_limit_are_exact() {
        assert_eq!(Rect::between((20.,30.),(5.,4.)),Rect{x:5.,y:4.,w:15.,h:26.});
        let a=Rect{x:0.,y:0.,w:10.,h:10.};assert!(!a.contains(10.,5.));
        assert!(!a.intersects(Rect{x:10.,y:0.,w:3.,h:3.}));
        assert_eq!(hits(&[cell(0,0.,0.,10.,10.),cell(1,20.,0.,10.,10.)],Rect{x:0.,y:0.,w:40.,h:10.},1),Err(HitError::Limit));
    }
}
