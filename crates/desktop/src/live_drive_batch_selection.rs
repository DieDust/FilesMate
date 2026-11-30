//! Pure checkbox selection. Selection never starts work or selects sibling roots.
use std::path::{Path,PathBuf};
pub(crate) fn contains(roots:&[PathBuf],root:&Path)->bool{roots.iter().any(|r|r.to_string_lossy().eq_ignore_ascii_case(&root.to_string_lossy()))}
pub(crate) fn toggle(roots:&mut Vec<PathBuf>,root:PathBuf){if contains(roots,&root){roots.retain(|r|!r.to_string_lossy().eq_ignore_ascii_case(&root.to_string_lossy()));}else{roots.push(root);}}
pub(crate) fn output_parent(selected:Option<PathBuf>)->PathBuf{selected.unwrap_or_else(||PathBuf::from(r"E:\"))}
#[cfg(test)]mod tests{use super::*;
 #[test]fn requested_e_default_never_silently_falls_back_to_c(){assert_eq!(output_parent(None),PathBuf::from(r"E:\"));}
 #[test]fn chosen_output_parent_is_preserved_exactly(){let p=PathBuf::from(r"D:\Index data");assert_eq!(output_parent(Some(p.clone())),p);}
 #[test]fn three_explicit_roots_remain_selected(){let mut v=vec![];for r in ["C:\\","D:\\","E:\\"]{toggle(&mut v,r.into());}assert_eq!(v.len(),3);for r in ["C:\\","D:\\","E:\\"]{assert!(contains(&v,Path::new(r)));}}
 #[test]fn deselect_one_preserves_other_roots(){let mut v=vec!["C:\\".into(),"D:\\".into(),"E:\\".into()];toggle(&mut v,"d:\\".into());assert_eq!(v,vec![PathBuf::from("C:\\"),PathBuf::from("E:\\")]);}
 #[test]fn toggling_same_root_does_not_duplicate(){let mut v=vec![];toggle(&mut v,"C:\\".into());toggle(&mut v,"c:\\".into());assert!(v.is_empty());}
}
