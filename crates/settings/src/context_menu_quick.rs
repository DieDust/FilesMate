//! Presentation-only top bar. No command authority is created here.
pub const DEFAULT: [&str;5] = ["clipboard-cut","clipboard-copy","clipboard-paste","recycle","rename"];
pub fn leaf(key:&str)->bool { matches!(key,"clipboard-cut"|"clipboard-copy"|"clipboard-paste"|"recycle"|"rename"|"system-open"|"system-copy-path"|"system-properties"|"system-reveal"|"system-preview") }
pub fn valid(keys:&[String])->bool { keys.len()<=5 && keys.iter().enumerate().all(|(i,k)|leaf(k)&&!keys[..i].contains(k)) }
pub fn insert(keys:&mut Vec<String>,key:String,before:Option<&str>)->bool {
 if !leaf(&key)||(!keys.contains(&key)&&keys.len()>=5){return false;}
 if before==Some(key.as_str()){return true;}
 keys.retain(|k|k!=&key); let at=before.and_then(|b|keys.iter().position(|k|k==b)).unwrap_or(keys.len()); keys.insert(at,key);true
}
#[cfg(test)]mod tests {use super::*;
 #[test]fn zero_to_five_only(){assert!(valid(&[]));let d=DEFAULT.map(str::to_owned).to_vec();assert!(valid(&d));let mut six=d.clone();six.push("system-open".into());assert!(!valid(&six));assert!(!valid(&vec!["rename".into(),"rename".into()]));}
 #[test]fn no_groups_or_dynamic_cascades(){for k in ["group:1","shell:Bandizip","system-open-with","shell-more-options",""]{assert!(!leaf(k));}}
 #[test]fn reorder_does_not_duplicate_or_exceed_capacity(){let mut k=DEFAULT.map(str::to_owned).to_vec();assert!(insert(&mut k,"rename".into(),Some("clipboard-cut")));assert_eq!(k[0],"rename");assert!(!insert(&mut k,"system-open".into(),None));k.pop();assert!(insert(&mut k,"system-open".into(),None));assert!(valid(&k));}
}
