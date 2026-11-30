//! Quick host context menu has visual priority over underlying result hints.
pub(super) fn show_row_hint(menu_requested:bool)->bool { !menu_requested }
pub(super) fn window_height(normal:f32,limit:f32,menu_requested:bool,menu_minimum:f32)->f32 {
 if !menu_requested {return normal;}
 normal.max(menu_minimum.min(limit.max(normal)))
}
#[cfg(test)]mod tests{
 use super::*;
 #[test]fn pending_and_visible_menu_suppress_row_hint(){assert!(!show_row_hint(true));assert!(show_row_hint(false));}
 #[test]fn short_auto_window_grows_only_for_menu(){assert_eq!(window_height(160.,800.,true,280.),280.);assert_eq!(window_height(160.,800.,false,280.),160.);}
 #[test]fn large_window_and_monitor_limit_are_respected(){assert_eq!(window_height(500.,800.,true,280.),500.);assert_eq!(window_height(160.,200.,true,280.),200.);assert_eq!(window_height(160.,120.,true,280.),160.);}
}
