//! Query-lifetime UIA identities; an old Cancel provider must never target a new job.
const BASE:u64=1u64<<50;
const LIMIT:u64=1u64<<48;
pub fn node(generation:u64)->Option<u64>{(generation<LIMIT).then(||BASE+generation)}
pub fn accepts(expected:u64,current:u64,busy:bool,cancelled:bool)->bool{
 expected==current&&busy&&!cancelled
}
#[cfg(test)]mod tests{
 use super::*;
 #[test]fn refresh_has_distinct_provider_identity(){assert_ne!(node(1062),node(1070));}
 #[test]fn old_provider_is_absent_from_refreshed_tree(){let old=node(1062).unwrap();let current=[node(1070).unwrap()];assert!(!current.contains(&old));}
 #[test]fn accepts_only_live_matching_generation(){assert!(accepts(10,10,true,false));assert!(!accepts(10,11,true,false));assert!(!accepts(10,10,false,false));assert!(!accepts(10,10,true,true));}
 #[test]fn identity_namespace_is_bounded(){assert_eq!(node(LIMIT),None);assert!(node(0).unwrap()>(1u64<<49));assert!(node(LIMIT-1).unwrap()<(1u64<<56));}
 #[test]fn identity_is_exact_not_wrapped(){assert_eq!(node(u64::MAX),None);assert_eq!(node(0),Some(BASE));}
}
