//! Geometry is independent of GPUI so overflow and submenu placement are testable.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

fn positive(value: f32, fallback: f32) -> f32 {
    if value.is_finite() {
        value.max(0.)
    } else {
        fallback
    }
}

/// Start exactly at the cursor's lower-right corner. Clamp only an overflowing
/// axis; do not center the popup or flip it above the pointer unnecessarily.
pub fn place_menu(anchor: (f32, f32), desired: (f32, f32), viewport: (f32, f32)) -> Rect {
    let vw = positive(viewport.0, 1.).max(1.);
    let vh = positive(viewport.1, 1.).max(1.);
    let width = positive(desired.0, 240.).min(vw);
    let height = positive(desired.1, 320.).min(vh);
    Rect {
        x: positive(anchor.0, 0.).min(vw - width),
        y: positive(anchor.1, 0.).min(vh - height),
        width,
        height,
    }
}

pub fn place_menu_inset(
    anchor: (f32, f32),
    desired: (f32, f32),
    viewport: (f32, f32),
    margin: f32,
) -> Rect {
    let margin = positive(margin, 8.).min((viewport.0.min(viewport.1) * 0.5 - 1.).max(0.));
    let mut rect = place_menu(
        (anchor.0 - margin, anchor.1 - margin),
        desired,
        (viewport.0 - 2. * margin, viewport.1 - 2. * margin),
    );
    rect.x += margin;
    rect.y += margin;
    rect
}

/// Align to the trigger even when translation or zoom changes the menu width.
/// Scroll on the roomier side when neither side can take the complete list.
pub(super) fn place_end_dropdown(
    right: f32, top: f32, bottom: f32, desired: (f32, f32), viewport: (f32, f32), row_height: f32,
) -> Rect {
    const MARGIN: f32 = 8.;
    const GAP: f32 = 4.;
    let below = viewport.1 - MARGIN - bottom - GAP;
    let above = top - GAP - MARGIN;
    let flip = desired.1 > below && above > below;
    let room = if flip { above } else { below };
    // Remove complete rows so a short viewport opens with no sliver of the
    // next label. Keep the full area if even a heading and one row cannot fit.
    let hidden = ((desired.1 - room).max(0.) / row_height).ceil();
    let fitted = desired.1 - hidden * row_height;
    let height = if fitted >= 2. * row_height { fitted } else { desired.1.min(room.max(1.)) };
    let y = if flip { top - GAP - height } else { bottom + GAP };
    place_menu_inset((right - desired.0, y), (desired.0, height), viewport, MARGIN)
}

/// A natural second-level popup sits 4 DIP beside its owning row. The menu keeps
/// the branch open while the pointer crosses this gap.
/// Prefer the right side, then the left, then clamp the side with more free room.
pub fn place_submenu(parent: Rect, row_y: f32, desired: (f32, f32), viewport: (f32, f32)) -> Rect {
    let width = positive(desired.0, 160.).min(positive(viewport.0, 1.).max(1.));
    let right = parent.x + parent.width + 4.;
    let x = if right + width <= viewport.0 {
        right
    } else if parent.x >= width + 4. {
        parent.x - width - 4.
    } else {
        // Neither side fits completely. Clamp the side with more free room so
        // the child covers as little of its owning menu as possible.
        let left_room = parent.x.max(0.);
        let right_room = (viewport.0 - parent.x - parent.width).max(0.);
        if left_room > right_room { parent.x - width - 4. } else { right }
    };
    place_menu((x, row_y), (width, desired.1), viewport)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Density {
    Full,
    Compact,
    Rail,
}

impl Density {
    pub fn for_width(width: f32) -> Self {
        if width < 780. {
            Self::Rail
        } else if width < 1180. {
            Self::Compact
        } else {
            Self::Full
        }
    }
    pub fn sidebar_labels(self) -> bool {
        self != Self::Rail
    }
    pub fn toolbar_labels(self) -> bool {
        self == Self::Full
    }
}

pub fn capacity_fraction(used: u64, total: u64) -> Option<f32> {
    (total > 0).then(|| (used as f64 / total as f64).clamp(0., 1.) as f32)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cursor_anchor_only_moves_when_an_axis_overflows() {
        assert_eq!(
            place_menu((150., 90.), (280., 430.), (1487., 1058.)),
            Rect {
                x: 150.,
                y: 90.,
                width: 280.,
                height: 430.
            }
        );
        let p = place_menu((1450., 90.), (280., 430.), (1487., 1058.));
        assert_eq!((p.x, p.y), (1207., 90.));
        let p = place_menu((1450., 1030.), (280., 430.), (1487., 1058.));
        assert_eq!((p.x, p.y), (1207., 628.));
    }
    #[test]
    fn oversized_and_invalid_popups_remain_inside_viewport() {
        for viewport in [(240., 180.), (800., 600.), (1487., 1058.)] {
            for anchor in [(0., 0.), (2000., 2000.), (f32::NAN, -1.)] {
                let p = place_menu(anchor, (500., 900.), viewport);
                assert!(p.x >= 0. && p.y >= 0.);
                assert!(p.x + p.width <= viewport.0 && p.y + p.height <= viewport.1);
            }
        }
    }
    #[test]
    fn submenu_opens_beside_its_row_and_flips_only_when_needed() {
        let p = Rect {
            x: 200.,
            y: 100.,
            width: 250.,
            height: 400.,
        };
        assert_eq!(place_submenu(p, 220., (160., 210.), (1000., 700.)).x, 454.);
        assert_eq!(place_submenu(p, 220., (160., 210.), (550., 700.)).x, 36.);
        assert_eq!(place_submenu(p, 650., (160., 210.), (550., 700.)).y, 490.);
    }
    #[test]
    fn capacity_does_not_invent_unknown_space_or_overflow() {
        assert_eq!(capacity_fraction(0, 0), None);
        assert_eq!(capacity_fraction(500, 100), Some(1.));
        assert_eq!(capacity_fraction(25, 100), Some(0.25));
    }
    #[test]
    fn end_dropdown_follows_the_button_and_keeps_it_clear() {
        for width in [154., 208., 260.5] {
            let r = place_end_dropdown(620.5, 114., 146., (width, 224.), (960., 540.), 30.);
            assert_eq!((r.x + r.width, r.y, r.height), (620.5, 150., 224.));
        }
        let short = place_end_dropdown(420., 120., 152., (180., 224.), (480., 300.), 30.);
        assert_eq!((short.y, short.height), (156., 134.));
        let flipped = place_end_dropdown(280., 173., 205., (180., 224.), (360., 260.), 30.);
        assert_eq!((flipped.y, flipped.height), (35., 134.));
        let tiny = place_end_dropdown(210., 41., 73., (180., 224.), (240., 122.), 30.);
        assert_eq!((tiny.y, tiny.height), (77., 37.));
        let above = place_end_dropdown(300., 380., 412., (220., 224.), (400., 440.), 30.);
        assert_eq!((above.x, above.y + above.height), (80., 376.));
        let narrow = place_end_dropdown(104., 20., 52., (260., 224.), (175., 380.), 30.);
        assert_eq!((narrow.x, narrow.width), (8., 159.));
    }
    #[test]
    fn popup_margin_preserves_nonoverflowing_cursor_position() {
        let p = place_menu_inset((200., 100.), (300., 400.), (1488., 1060.), 8.);
        assert_eq!((p.x, p.y), (200., 100.));
        let p = place_menu_inset((1480., 1050.), (300., 400.), (1488., 1060.), 8.);
        assert_eq!((p.x + p.width, p.y + p.height), (1480., 1052.));
    }
}

/// Apply the same screen inset before choosing right/left, so the final clamp cannot cover the owner.
pub fn place_submenu_inset(parent:Rect,row_y:f32,desired:(f32,f32),viewport:(f32,f32),margin:f32)->Rect{
    let margin=positive(margin,8.).min((viewport.0.min(viewport.1)*0.5-1.).max(0.));
    let translated=Rect{x:parent.x-margin,y:parent.y-margin,..parent};
    let mut rect=place_submenu(translated,row_y-margin,desired,(viewport.0-2.*margin,viewport.1-2.*margin));
    rect.x+=margin;rect.y+=margin;rect
}
#[cfg(test)]mod inset_submenu_tests{
 use super::*;
 #[test]fn the_margin_is_reserved_before_selecting_the_side(){
  let parent=Rect{x:320.,y:20.,width:100.,height:200.};
  let rect=place_submenu_inset(parent,30.,(120.,150.),(550.,400.),8.);
  assert!(rect.x+rect.width<=parent.x-4.);assert!(rect.x>=8.&&rect.y>=8.);
 }
 #[test]fn narrow_right_edge_branch_uses_the_roomier_left_side(){
  let parent=Rect{x:260.,y:60.,width:304.,height:273.};
  let rect=place_submenu_inset(parent,130.,(260.,336.),(572.,480.),8.);
  assert_eq!(rect.x,8.);assert!(rect.x+rect.width-parent.x<=8.);
  assert!(rect.y>=8.&&rect.y+rect.height<=472.);
 }
 #[test]fn narrow_left_edge_branch_uses_the_roomier_right_side(){
  let parent=Rect{x:8.,y:60.,width:304.,height:273.};
  let rect=place_submenu_inset(parent,130.,(260.,336.),(572.,480.),8.);
  assert_eq!(rect.x,304.);assert!(parent.x+parent.width-rect.x<=8.);
 }
 #[test]fn oversized_submenus_stay_scrollable_inside_the_viewport(){
  let rect=place_submenu_inset(Rect{x:200.,y:60.,width:100.,height:200.},60.,(700.,900.),(500.,400.),8.);
  assert_eq!(rect.width,484.);assert_eq!(rect.height,384.);assert_eq!(rect.x,8.);assert_eq!(rect.y,8.);
 }
}

/// Keep late context-menu rows from moving the panel under the pointer.
/// Overflow uses the existing scroll body rather than shifting the root upward.
pub fn grow_menu_at_fixed_origin(initial:Rect, desired:(f32,f32), viewport:(f32,f32), margin:f32)->Rect {
    let margin=positive(margin,8.).min((viewport.0.min(viewport.1)*0.5-1.).max(0.));
    let available_width=(viewport.0-margin-initial.x).max(1.);
    let available_height=(viewport.1-margin-initial.y).max(1.);
    Rect {x:initial.x,y:initial.y,
        width:positive(desired.0,initial.width).min(available_width),
        height:positive(desired.1,initial.height).min(available_height)}
}
/// Preserve the opening side, then fit the actual contents vertically as they arrive.
pub fn fit_open_submenu(initial: Rect, opens_left: bool, desired: (f32, f32),
    viewport: (f32, f32), margin: f32) -> Rect {
    let margin = positive(margin, 8.).min((viewport.0.min(viewport.1) * 0.5 - 1.).max(0.));
    let height = positive(desired.1, initial.height).min((viewport.1 - 2. * margin).max(1.));
    let bottom = (viewport.1 - margin - height).max(margin);
    let (x, width) = if opens_left {
        let right = initial.x + initial.width;
        let width = positive(desired.0, initial.width).min((right - margin).max(1.));
        (right - width, width)
    } else {
        let width = positive(desired.0, initial.width).min((viewport.0 - margin - initial.x).max(1.));
        (initial.x, width)
    };
    Rect { x, y: initial.y.clamp(margin, bottom), width, height }
}
#[cfg(test)] mod stable_context_tests {
 use super::*;
 #[test] fn late_inventory_keeps_origin_inside_viewport() {
  for anchor in [(100.,20.),(100.,550.),(700.,550.)] {
   let initial=place_menu_inset(anchor,(200.,300.),(800.,600.),8.);
   for desired in [(220.,330.),(300.,900.),(180.,200.)] {
    let next=grow_menu_at_fixed_origin(initial,desired,(800.,600.),8.);
    assert_eq!((next.x,next.y),(initial.x,initial.y));
    assert!(next.x+next.width<=792.&&next.y+next.height<=592.);
    assert!(next.width>0.&&next.height>0.);
   }
  }
 }
 #[test]
 fn a_loaded_branch_fits_its_commands_without_reopening() {
     let viewport = (800., 440.);
     let desired = (180., 380.);
     for parent_x in [100., 620.] {
         let parent = Rect { x: parent_x, y: 174., width: 150., height: 246. };
         let loading = place_submenu_inset(parent, 384., (166., 30.), viewport, 8.);
         let opens_left = loading.x < parent.x;
         let loaded = fit_open_submenu(loading, opens_left, desired, viewport, 8.);
         let reopened = place_submenu_inset(parent, 384., desired, viewport, 8.);
         assert_eq!(loaded, reopened);
         assert_eq!(loaded.height, 380.);
         let anchor = |rect: Rect| if opens_left { rect.x + rect.width } else { rect.x };
         assert_eq!(anchor(loaded), anchor(loading));

         let oversized = fit_open_submenu(loading, opens_left, (180., 700.), viewport, 8.);
         assert_eq!((oversized.y, oversized.height), (8., 424.));
     }
 }
  #[test] fn growing_inventory_scrolls_instead_of_shifting_up() {
  let initial=place_menu_inset((100.,550.),(200.,300.),(800.,600.),8.);
  let old=place_menu_inset((100.,550.),(200.,350.),(800.,600.),8.);
  let stable=grow_menu_at_fixed_origin(initial,(200.,350.),(800.,600.),8.);
  assert!(old.y<initial.y);assert_eq!(stable.y,initial.y);assert_eq!(stable.height,initial.height);
 }
}

/// A short, diagonal move toward the child should cross sibling rows without
/// transferring hover. The near edge is the target on either opening side.
pub(super) fn approaches_open_submenu(from:(f32,f32), to:(f32,f32), owner:Rect, child:Rect)->bool {
    let inside_owner = from.0 >= owner.x && from.0 < owner.x+owner.width
        && from.1 >= owner.y && from.1 < owner.y+owner.height;
    let edge = if child.x >= owner.x+owner.width {child.x}
        else if child.x+child.width <= owner.x {child.x+child.width}
        else {return false;};
    let distance = edge-from.0;
    let progress = (to.0-from.0)/distance;
    if !inside_owner || !(0.0..=1.0).contains(&progress) || progress == 0.0 {
        return false;
    }
    let top = from.1 + (child.y-from.1)*progress;
    let bottom = from.1 + (child.y+child.height-from.1)*progress;
    (top..=bottom).contains(&to.1)
}

#[cfg(test)]
mod submenu_pointer_tests {
    use super::*;
    #[test]
    fn only_motion_into_the_opening_keeps_the_branch() {
        let owner=Rect{x:100.,y:100.,width:100.,height:24.};
        let right=Rect{x:204.,y:100.,width:130.,height:130.};
        let left=Rect{x:4.,y:100.,width:92.,height:130.};
        assert!(approaches_open_submenu((150.,112.),(195.,146.),owner,right));
        assert!(approaches_open_submenu((150.,112.),(105.,146.),owner,left));
        assert!(!approaches_open_submenu((150.,112.),(150.,146.),owner,right));
        assert!(!approaches_open_submenu((150.,112.),(195.,52.),owner,right));
        assert!(!approaches_open_submenu((150.,112.),(105.,146.),owner,right));
        assert!(!approaches_open_submenu((150.,146.),(195.,149.),owner,right));
    }
}
