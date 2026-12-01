//! Physical outer-window placement inside a monitor work area. Never convert
//! these screen coordinates to per-monitor DIPs or include the taskbar again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub(crate) struct Rect { pub left: i32, pub top: i32, pub right: i32, pub bottom: i32 }
impl Rect {
    pub(crate) fn array(self) -> [i32; 4] { [self.left,self.top,self.right,self.bottom] }
    pub(crate) fn width(self) -> i64 { i64::from(self.right) - i64::from(self.left) }
    pub(crate) fn height(self) -> i64 { i64::from(self.bottom) - i64::from(self.top) }
    pub(crate) fn contains(self, other: Self) -> bool {
        other.width() > 0 && other.height() > 0 && self.left <= other.left && self.top <= other.top
            && other.right <= self.right && other.bottom <= self.bottom
    }
}
pub(crate) fn centered(outer: Rect, work: Rect) -> Option<Rect> {
    let (ww,wh) = (work.width(),work.height());
    if ww <= 0 || wh <= 0 || ww > i64::from(i32::MAX) || wh > i64::from(i32::MAX)
        || outer.width() <= 0 || outer.height() <= 0 { return None; }
    let width = outer.width().min(ww); let height = outer.height().min(wh);
    let left = i64::from(work.left) + (ww - width) / 2;
    let top = i64::from(work.top) + (wh - height) / 2;
    Some(Rect { left: i32::try_from(left).ok()?, top: i32::try_from(top).ok()?,
        right: i32::try_from(left + width).ok()?, bottom: i32::try_from(top + height).ok()? })
}

pub(crate) fn anchored(outer: Rect, work: Rect, anchor: Rect) -> Option<Rect> {
    let fitted = centered(outer, work)?;
    let width = fitted.width();
    let height = fitted.height();
    let left = i64::from(anchor.left).clamp(i64::from(work.left), i64::from(work.right) - width);
    let top = i64::from(anchor.top).clamp(i64::from(work.top), i64::from(work.bottom) - height);
    Some(Rect { left: left as i32, top: top as i32, right: (left + width) as i32, bottom: (top + height) as i32 })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rect(left:i32,top:i32,right:i32,bottom:i32)->Rect {Rect{left,top,right,bottom}}
    #[test]
    fn negative_origins_and_left_top_taskbars_use_work_area_center() {
        let window=rect(0,0,900,700);
        let left_monitor=rect(-2500,40,0,1400);
        assert_eq!(centered(window,left_monitor),Some(rect(-1700,370,-800,1070)));
        let top_and_left_taskbar=rect(80,48,1920,1080);
        assert_eq!(centered(window,top_and_left_taskbar),Some(rect(550,214,1450,914)));
    }
    #[test]
    fn small_work_area_shrinks_outer_frame_on_both_axes() {
        let window=rect(-500,-500,1500,1500);let work=rect(-300,-200,200,100);
        let placed=centered(window,work).unwrap();assert_eq!(placed,work);assert!(work.contains(placed));
        let narrow=centered(rect(0,0,2000,100),work).unwrap();assert_eq!(narrow,rect(-300,-100,200,0));
    }
    #[test]
    fn overflow_inputs_fail_or_clamp_without_wrapping() {
        let huge=rect(i32::MIN,i32::MIN,i32::MAX,i32::MAX);
        let work=rect(0,0,1920,1040);assert_eq!(centered(huge,work),Some(work));
        assert!(centered(work,huge).is_none());assert!(centered(rect(0,0,0,1),work).is_none());
        assert!(centered(work,rect(2,2,1,1)).is_none());
        let edge=rect(i32::MAX-1000,i32::MAX-1000,i32::MAX,i32::MAX);
        assert!(edge.contains(centered(work,edge).unwrap()));
    }
}
