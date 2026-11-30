use super::*;
fn near(a:f32,b:f32){assert!((a-b).abs()<0.001,"{a} != {b}");}
#[test]fn a_gap_retargets_from_its_current_value_without_jumping(){let n=Instant::now();let mut g=Tween::new(0.);g.retarget(160.,n);near(g.value(n),0.);let m=n+Duration::from_millis(60);let v=g.value(m);assert!(v>0.&&v<160.);g.retarget(0.,m);near(g.value(m),v);near(g.value(m+Duration::from_millis(160)),0.);}
#[test]fn rapid_direction_changes_keep_finite_continuous_extents(){let n=Instant::now();let mut g=Tween::new(0.);for i in 0..50{let t=n+Duration::from_millis(i*3);let v=g.value(t);g.retarget(if i%2==0{170.}else{0.},t);near(g.value(t),v);assert!((0. ..=170.).contains(&v));}near(g.value(n+Duration::from_secs(2)),0.);}
#[test]fn stale_slot_leave_cannot_clear_a_successor_target(){let n=Instant::now();let mut l=Layout::default();let a=Zone{surface:0,id:1,slot:true};let b=Zone{surface:0,id:2,slot:false};assert!(l.hover(a,true,true,Edge::Before,90.,n));assert!(l.hover(b,true,true,Edge::Before,110.,n));assert!(!l.hover(a,false,true,Edge::Before,90.,n));near(l.sample(0,2,n+Duration::from_millis(160),false).0,110.);}
#[test]fn slot_and_item_share_one_real_gap_not_two(){let n=Instant::now();let mut l=Layout::default();let slot=Zone{surface:1,id:7,slot:true};l.hover(slot,true,true,Edge::Before,32.,n);let item=Zone{slot:false,..slot};assert!(!l.hover(item,false,true,Edge::Before,32.,n));let (a,z,_)=l.sample(1,7,n+Duration::from_millis(160),false);near(a,32.);near(z,0.);}
#[test]fn rejected_targets_do_not_open_and_cancel_collapses_the_gap(){let n=Instant::now();let mut l=Layout::default();let z=Zone{surface:0,id:0,slot:false};assert!(!l.hover(z,true,false,Edge::Before,90.,n));near(l.sample(0,0,n,false).0,0.);l.hover(z,true,true,Edge::Before,90.,n);let m=n+Duration::from_millis(80);assert!(l.sample(0,0,m,false).0>0.);l.cancel(m);near(l.sample(0,0,m+Duration::from_millis(160),false).0,0.);}
#[test]fn forward_tabs_use_after_while_reverse_and_foreign_use_before(){assert_eq!(tab_edge(Some(0),Some(2)),Edge::After);assert_eq!(tab_edge(Some(2),Some(0)),Edge::Before);assert_eq!(tab_edge(None,Some(0)),Edge::Before);}
#[test]fn reduced_motion_has_no_half_open_residual(){let n=Instant::now();let mut l=Layout::default();l.hover(Zone{surface:2,id:3,slot:false},true,true,Edge::After,121.,n);let(a,b,m)=l.sample(2,3,n,true);near(a,0.);near(b,121.);assert!(!m);l.commit(2);near(l.sample(2,3,n,false).1,0.);}
#[test]fn committed_reorder_uses_real_recorded_positions_and_preserves_source_pick_offset(){let n=Instant::now();let mut l=Layout::default();l.begin_tabs(&[1,2,3,0],n);for(id,x,w)in[(1,0.,120.),(2,120.,100.),(3,340.,100.),(0,440.,40.)]{l.measure_tab(id,x,w);}l.prepare_tab_drop(1,190.);l.begin_tabs(&[2,1,3,0],n);near(l.offset(2,n,false).0,120.);near(l.offset(1,n,false).0,90.);near(l.offset(3,n,false).0,120.);for id in[1,2,3,0]{near(l.offset(id,n+Duration::from_millis(160),false).0,0.);}}

#[test]fn tab_marker_does_not_add_flow_space_and_cancel_removes_it(){let n=Instant::now();let mut l=Layout::default();let z=Zone{surface:2,id:7,slot:false};l.hover(z,true,true,Edge::Before,0.,n);assert_eq!(l.tab_indicator(7),Some(Edge::Before));assert_eq!(l.tab_indicator(8),None);assert_eq!(l.sample(2,7,n,false),(0.,0.,false));assert!(!l.moving(n));l.cancel(n);assert_eq!(l.tab_indicator(7),None);}
#[test]fn reduced_motion_finishes_post_drop_offsets(){let n=Instant::now();let mut l=Layout::default();l.begin_tabs(&[1,2],n);l.measure_tab(1,0.,120.);l.measure_tab(2,120.,100.);l.prepare_tab_drop(1,190.);l.begin_tabs(&[2,1],n);assert!(l.offset(1,n,false).1);assert_eq!(l.offset(1,n,true),(0.,false));assert_eq!(l.offset(2,n,true),(0.,false));assert!(!l.moving(n));}

#[test]fn tab_marker_commit_outside_and_invalid_targets_leave_no_residue(){
 let n=Instant::now();let mut l=Layout::default();let z=Zone{surface:2,id:7,slot:false};
 for edge in [Edge::Before,Edge::After]{
  l.hover(z,true,true,edge,0.,n);assert_eq!(l.tab_indicator(7),Some(edge));
  l.commit(2);assert_eq!(l.tab_indicator(7),None);assert!(!l.moving(n));
  l.hover(z,true,true,edge,0.,n);l.hover(z,false,true,edge,0.,n);assert_eq!(l.tab_indicator(7),None);
  l.hover(z,true,true,edge,0.,n);l.hover(z,true,false,edge,0.,n);assert_eq!(l.tab_indicator(7),None);
  assert_eq!(l.sample(2,7,n,false),(0.,0.,false));
 }
}
