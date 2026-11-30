//! Only our captured window handle is queried. No desktop/session switching.
pub(crate)fn visible(hwnd:isize)->bool{
 if hwnd==0{return false;}
 #[link(name="user32")]unsafe extern "system"{fn IsWindowVisible(hwnd:isize)->i32;fn IsIconic(hwnd:isize)->i32;}
 unsafe{IsWindowVisible(hwnd)!=0&&IsIconic(hwnd)==0}
}
