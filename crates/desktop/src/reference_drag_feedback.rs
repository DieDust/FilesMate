//! Pure geometry for a quiet, text-free reference insertion cue. No drop authority.
#[derive(Clone,Copy,Debug,PartialEq)]
pub(super) struct Marker {pub vertical:bool,pub thickness:f32,pub inset:f32}
pub(super) fn marker(horizontal:bool,cross_extent:f32)->Marker {
 let extent=if cross_extent.is_finite(){cross_extent.max(0.)}else{0.};
 Marker{vertical:horizontal,thickness:2.,inset:4f32.min(extent/4.)}
}
#[cfg(test)]mod tests {
 use super::*;
 #[test]fn bar_and_sidebar_use_the_same_thin_cue(){assert!(marker(true,32.).vertical);assert!(!marker(false,32.).vertical);assert_eq!(marker(true,32.).thickness,2.);}
 #[test]fn inset_stays_inside_short_rows(){for extent in [0.,1.,4.,16.,32.,48.]{let m=marker(true,extent);assert!(m.inset*2.<=extent);assert!(m.inset<=4.);}}
 #[test]fn invalid_measurements_never_create_nonfinite_styles(){for extent in [f32::NAN,f32::INFINITY,-4.]{let m=marker(false,extent);assert!(m.inset.is_finite());assert_eq!(m.inset,0.);}}
}
