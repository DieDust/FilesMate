//! PDF wheel policy: ordinary scrolling and other modified gestures stay local.
pub(crate) fn direction(delta:[f32;2],control:bool,platform:bool,alt:bool,shift:bool)->Option<bool>{
 if (!control&&!platform)||alt||shift||!delta[0].is_finite()||!delta[1].is_finite()||delta[1].abs()<0.01{return None;}
 Some(delta[1]>0.)
}
#[cfg(test)]mod tests{
 use super::*;
 #[test]fn ordinary_pdf_wheel_remains_scroll(){assert_eq!(direction([0.,120.],false,false,false,false),None);assert_eq!(direction([120.,0.],false,false,false,false),None);}
 #[test]fn control_zoom_in_and_out(){assert_eq!(direction([0.,120.],true,false,false,false),Some(true));assert_eq!(direction([0.,-120.],true,false,false,false),Some(false));}
 #[test]fn platform_modifier_is_supported(){assert_eq!(direction([0.,1.],false,true,false,false),Some(true));}
 #[test]fn unrelated_modified_gestures_are_not_hijacked(){assert_eq!(direction([0.,120.],true,false,true,false),None);assert_eq!(direction([0.,120.],true,false,false,true),None);}
 #[test]fn horizontal_and_ended_zero_delta_are_not_zoom(){assert_eq!(direction([120.,0.],true,false,false,false),None);assert_eq!(direction([0.,0.],true,false,false,false),None);}
 #[test]fn invalid_input_does_not_change_zoom(){for d in [[0.,f32::NAN],[0.,f32::INFINITY],[f32::NAN,120.],[0.,0.001]]{assert_eq!(direction(d,true,false,false,false),None);}}
}
