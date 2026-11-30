//! Visible default-column plan only. No preferences, rows, identity or DPI conversion.
//! Visible columns always form a prefix of the default details layout.
#[derive(Clone,Copy,Debug,PartialEq)]
pub(super) struct Plan {pub visible:usize,pub widths:[f32;6]}
pub(super) fn plan(viewport:f32,spacing:f32,name_minimum:f32,details_font:f32,current:[f32;6])->Option<Plan>{
    if ![viewport,spacing,name_minimum,details_font].into_iter().chain(current).all(|v|v.is_finite()&&v>=0.)
        || details_font==0. || viewport==0. {return None;}
    if current.into_iter().sum::<f32>()+spacing<=viewport+0.5 {return None;}
    let available=(viewport-spacing).max(0.);
    // Existing settings minima are 64 DIP for metadata. The date needs its ten
    // characters; larger chosen fonts increase these floors in logical pixels.
    let scale=(details_font/12.5).max(1.);
    let mut widths=[0.,64.*scale,64.*scale,96.*scale,96.*scale,64.*scale];
    let mut visible=widths.len();
    while visible>1 && name_minimum+widths[1..visible].iter().sum::<f32>()>available {
        visible-=1;
    }
    widths[0]=(available-widths[1..visible].iter().sum::<f32>()).max(0.);
    for width in &mut widths[visible..] {*width=0.;}
    Some(Plan{visible,widths})
}
#[cfg(test)]mod tests{
    use super::*;
    const CURRENT:[f32;6]=[141.,78.,72.,148.,148.,80.];
    #[test]fn narrow_pane_keeps_name_and_type_then_adds_metadata_in_order(){
        for (width,count) in [(240.,2),(320.,3),(400.,4),(500.,5),(560.,6)] {
            let p=plan(width,28.,141.,12.5,CURRENT).unwrap();
            assert_eq!(p.visible,count);
            assert!(p.widths[0]>=141.);
            assert!((p.widths.iter().sum::<f32>()+28.-width).abs()<0.001);
        }
        assert_eq!(plan(200.,28.,141.,12.5,CURRENT).unwrap().visible,1);
    }
    #[test]fn every_boundary_is_finite_bounded_and_never_hides_name(){
        for width in [16.,28.,64.,160.,200.,232.9,233.,239.,240.,296.9,297.,320.,393.,457.,546.] {
            for font in [12.,12.5,16.,24.,32.] {
                let p=plan(width,28.,141.,font,CURRENT).unwrap();
                assert!((1..=6).contains(&p.visible));
                assert!(p.widths.iter().all(|v|v.is_finite()&&*v>=0.));
                assert!(p.widths.iter().sum::<f32>()+28.<=width.max(28.)+0.001);
            }
        }
    }
    #[test]fn enlarged_fonts_reserve_readable_metadata_without_scaling_a_second_time_for_dpi(){
        let normal=plan(400.,28.,141.,12.5,CURRENT).unwrap();
        let large=plan(400.,28.,141.,25.,CURRENT).unwrap();
        assert!(large.visible<normal.visible);
        assert_eq!(large.widths[1],normal.widths[1]*2.);
        for scale in [1.,1.25,1.5,1.75,2.,2.5,3.] {
            let width=400.*scale/scale;
            assert_eq!(plan(width,28.,141.,12.5,CURRENT),Some(normal));
        }
    }
    #[test]fn an_already_fitting_layout_is_not_redistributed(){
        assert!(plan(695.,28.,141.,12.5,CURRENT).is_none());
        assert!(plan(900.,28.,141.,12.5,CURRENT).is_none());
    }
    #[test]fn invalid_input_does_not_replace_the_existing_layout(){
        for bad in [f32::NAN,f32::INFINITY,-1.] {
            assert!(plan(bad,28.,141.,12.5,CURRENT).is_none());
            assert!(plan(240.,bad,141.,12.5,CURRENT).is_none());
            assert!(plan(240.,28.,141.,bad,CURRENT).is_none());
        }
    }
}
