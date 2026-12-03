//! Measurement shared by every command popup; no arbitrary wide root minimum.
pub(super) const SHORTCUT_INSET: f32 = 8.;

pub fn row_width(
    label: f32,
    shortcut: Option<f32>,
    icons: bool,
    submenu: bool,
    gap: f32,
    icon_slot: f32,
    arrow: f32,
) -> f32 {
    label
        + gap * 2.
        + if icons { icon_slot + gap } else { 0. }
        + shortcut.map_or(0., |width| width + gap + SHORTCUT_INSET)
        + if submenu { arrow + gap } else { 0. }
}
pub fn panel_width(rows: f32, root: bool, quick: bool, filter: bool, gap: f32, quick_button: f32) -> f32 {
    let strip = if quick { quick_button * 5. + gap } else { 0. };
    rows.max(strip).max(if filter { 220. } else if root { 136. } else { 0. }) + gap * 2. + 2.
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn plain_leaf_does_not_reserve_shortcut_or_submenu_space() {
        assert_eq!(row_width(100., None, false, false, 6., 18., 10.), 112.);
        assert_eq!(row_width(100., Some(50.), true, true, 6., 18., 10.), 216.);
    }
    #[test]
    fn five_approved_icons_fit_without_old_284dip_floor() {
        assert_eq!(panel_width(100., true, true, false, 6., 28.), 160.);
        assert_eq!(panel_width(230., true, true, false, 6., 28.), 244.);
        assert_eq!(panel_width(100., true, false, false, 6., 28.), 150.);
        assert_eq!(panel_width(42., false, false, false, 6., 28.), 56.);
    }
}

/// Measured rows include their own horizontal padding, independently of icon gaps.
pub fn padded_row_width(label:f32, shortcut:Option<f32>, icons:bool, submenu:bool,
    gap:f32, icon_slot:f32, arrow:f32, padding:f32)->f32 {
    row_width(label,shortcut,icons,submenu,gap,icon_slot,arrow)+2.*(padding-gap)
}
/// Reserve the border, shell padding and header before assigning a scroll viewport.
pub fn body_limit(viewport:f32, padding:f32, header:f32, preferred:f32)->f32 {
    let viewport=if viewport.is_finite(){viewport.max(1.)}else{500.};
    preferred.max(0.).min((viewport-16.-2.-padding*2.-header).max(0.))
}
#[cfg(test)]
mod popup_tests {
    use super::*;
    #[test]fn padding_is_included_in_width(){
        assert_eq!(padded_row_width(100.,None,false,false,6.,20.,11.,12.),124.);
        assert_eq!(padded_row_width(100.,None,true,true,6.,20.,11.,12.),167.);
    }
    #[test]fn tiny_and_short_windows_never_overflow_the_shell(){
        for height in [1.,80.,160.,300.,540.,1080.] {
            let body=body_limit(height,8.,36.,420.);
            assert!(body>=0. && body<=420.);
            assert!(body+70.<=height || body==0.);
        }
        assert_eq!(body_limit(300.,8.,36.,420.),230.);
    }
}
