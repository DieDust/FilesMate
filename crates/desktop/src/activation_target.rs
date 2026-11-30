//! Never retry an accepted navigation on another window. Selection has no mutation.
pub(super) fn primary_preferred(live:bool)->bool{live}
pub(super) fn choose(hosts:&[(bool,bool)])->Option<usize>{
 let eligible=hosts.iter().enumerate().filter(|(_,h)|h.0).collect::<Vec<_>>();
 let active=eligible.iter().filter(|(_,h)|h.1).map(|(i,_)|*i).collect::<Vec<_>>();
 if active.len()==1{return Some(active[0]);}
 if active.is_empty() && eligible.len()==1{return Some(eligible[0].0);}
 None
}
#[cfg(test)] mod tests {use super::*;
 #[test] fn original_live_primary_preferred(){assert!(primary_preferred(true));assert!(!primary_preferred(false));}
 #[test] fn lone_surviving_host_is_target(){assert_eq!(choose(&[(true,false)]),Some(0));}
 #[test] fn unique_active_host_wins(){assert_eq!(choose(&[(true,false),(true,true)]),Some(1));}
 #[test] fn no_host_rejects(){assert_eq!(choose(&[]),None);}
 #[test] fn ambiguous_inactive_hosts_reject(){assert_eq!(choose(&[(true,false),(true,false)]),None);}
 #[test] fn closing_or_staged_excluded(){assert_eq!(choose(&[(false,true),(true,false)]),Some(1));assert_eq!(choose(&[(false,true)]),None);}
 #[test] fn inconsistent_multiple_active_reject(){assert_eq!(choose(&[(true,true),(true,true)]),None);}
}
