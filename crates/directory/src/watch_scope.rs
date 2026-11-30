//! Native watch coverage. No filesystem reads or reparse traversal.
use std::{collections::{HashMap, HashSet}, path::{Path, PathBuf}};

pub(super) fn key(path: &Path) -> String {
    let text=path.to_string_lossy().replace('\\', "/").to_lowercase();
    let text=if let Some(unc)=text.strip_prefix("//?/unc/") {format!("//{unc}")}
        else {text.trim_start_matches("//?/").to_string()};
    text.trim_end_matches('/').to_string()
}
fn descendant(root: &str, path: &str) -> bool {
    path == root || path.strip_prefix(root).is_some_and(|tail| tail.starts_with('/'))
}
pub(crate) fn covered(root: &Path, recursive: bool, path: &Path) -> bool {
    let root=key(root);let path=key(path);
    if recursive { return descendant(&root,&path); }
    path==root || path.rsplit_once('/').is_some_and(|(parent,_)| parent==root)
}
pub(crate) fn relevant(roots: &HashMap<PathBuf,bool>, paths: &[PathBuf]) -> bool {
    paths.is_empty() || roots.iter().any(|(root,recursive)|
        paths.iter().any(|path| covered(root,*recursive,path)))
}
/// A dropped ordinary event affects only roots whose configured scope covered
/// it. A native overflow/invalid frame can have lost direct-child events too:
/// retain the conservative root-prefix recovery in that case.
pub(crate) fn lost_roots(roots: &HashMap<PathBuf,bool>, paths: &[PathBuf], native_gap: bool) -> HashSet<PathBuf> {
    roots.iter().filter(|(root,recursive)| paths.iter().take(128)
        .any(|path| covered(root,**recursive || native_gap,path)))
        .map(|(root,_)|root.clone()).collect()
}
pub(crate) fn access_sensitive(options: &fm_contracts::ViewOptions) -> bool {
    options.sort==fm_contracts::SortKey::Accessed || options.query.is_some() || options.search.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ordinary_roots_cover_direct_children_and_root_but_not_deep_noise() {
        let root=Path::new("D:/owned-root");
        for path in ["D:/owned-root","d:/OWNED-root/file.txt","D:/owned-root/folder","D:/owned-root/link"] {
            assert!(covered(root,false,Path::new(path)));
        }
        for path in ["D:/owned-root/folder/file.txt","D:/owned-root-other/file.txt","C:/owned-root/file.txt"] {
            assert!(!covered(root,false,Path::new(path)));
        }
        assert!(covered(Path::new("D:/"),false,Path::new("D:/file.txt")));
        assert!(!covered(Path::new("D:/"),false,Path::new("D:/folder/file.txt")));
        assert!(covered(Path::new(r"\\?\D:\owned-root"),false,Path::new("D:/owned-root/file.txt")));
        assert!(covered(Path::new(r"\\?\UNC\server\share"),false,Path::new(r"\\server\share\file.txt")));
        assert!(!covered(Path::new(r"\\server\share"),false,Path::new(r"\\server\share\nested\file.txt")));
    }
    #[test]
    fn a_rename_crossing_either_root_boundary_is_retained() {
        let roots=HashMap::from([(PathBuf::from("D:/owned-root"),false)]);
        for paths in [vec!["D:/outside.txt","D:/owned-root/in.txt"],vec!["D:/owned-root/out.txt","D:/other/out.txt"],
            vec!["D:/owned-root/old.txt","D:/owned-root/new.txt"],vec!["D:/owned-root","D:/renamed-root"]] {
            assert!(relevant(&roots,&paths.into_iter().map(PathBuf::from).collect::<Vec<_>>()));
        }
        assert!(!relevant(&roots,&[PathBuf::from("D:/owned-root/folder/a"),PathBuf::from("D:/owned-root/folder/b")]));
    }
    #[test]
    fn recursive_and_overlapping_roots_keep_actual_descendant_updates() {
        let roots=HashMap::from([(PathBuf::from("D:/owned-root"),false),(PathBuf::from("D:/owned-root/deep"),true)]);
        assert!(relevant(&roots,&[PathBuf::from("D:/owned-root/deep/child/file")]));
        assert!(!relevant(&roots,&[PathBuf::from("D:/owned-root/other/child/file")]));
        let paths=[PathBuf::from("D:/owned-root/deep/child/file")];
        assert_eq!(lost_roots(&roots,&paths,false),HashSet::from([PathBuf::from("D:/owned-root/deep")]));
        assert_eq!(lost_roots(&roots,&paths,true).len(),2);
        assert!(relevant(&roots,&[]),"pathless native loss must never be filtered as noise");
    }
    #[test]
    fn access_sort_and_queries_keep_strict_access_metadata() {
        let mut options=fm_contracts::ViewOptions::default();assert!(!access_sensitive(&options));
        options.sort=fm_contracts::SortKey::Modified;assert!(!access_sensitive(&options));
        options.sort=fm_contracts::SortKey::Accessed;assert!(access_sensitive(&options));
        options.sort=fm_contracts::SortKey::Name;options.query=Some("owned query".into());assert!(access_sensitive(&options));
    }
}
