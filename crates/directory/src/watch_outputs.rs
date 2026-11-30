//! Suppress notifications from this process's diagnostic outputs and directory
//! cache before they can consume a bounded native-event queue. This is never a
//! listing/permission filter: explicit reads and scans still include the files.
use std::path::{Path,PathBuf};

fn key(path:&Path)->Option<String> {
    let path=std::path::absolute(path).ok()?;
    let text=path.to_string_lossy().replace('/',"\\");
    Some(text.strip_prefix("\\\\?\\").unwrap_or(&text).trim_end_matches('\\').to_ascii_lowercase())
}
#[derive(Default)]
pub(super) struct Outputs { cache:Option<String>, exact:Vec<String>, owned:Vec<String> }
impl Outputs {
    pub(super) fn new(cache:Option<PathBuf>,diagnostics:impl IntoIterator<Item=PathBuf>)->Self {
        Self { cache:cache.as_deref().and_then(key),exact:diagnostics.into_iter().filter_map(|p|key(&p)).collect(),owned:Vec::new() }
    }
    pub(super) fn with_owned_directories(mut self,paths:impl IntoIterator<Item=PathBuf>)->Self {
        self.owned=paths.into_iter().filter_map(|p|key(&p)).collect();self
    }
    fn contains(&self,path:&Path)->bool {
        let Some(path)=key(path)else{return false;};
        self.exact.contains(&path) || self.cache.iter().chain(self.owned.iter()).any(|root|path==*root
            || path.strip_prefix(root).is_some_and(|tail|tail.starts_with('\\')))
    }
    /// Retain all endpoints of a mixed rename. A gap/unknown-path frame is
    /// always handled conservatively by the native watcher, never hidden here.
    pub(super) fn only_own_outputs(&self,paths:&[PathBuf])->bool {
        !paths.is_empty() && paths.iter().all(|p|self.contains(p))
    }
}
#[cfg(test)] mod tests {
    use super::*;
    fn outputs()->Outputs {Outputs::new(Some(PathBuf::from("E:/owned/cache")),[PathBuf::from("E:/owned/events.jsonl"),PathBuf::from("E:/owned/directory-timing.jsonl")])}
    #[test] fn own_cache_and_exact_diagnostic_notifications_do_not_echo() {
        let p=outputs(); for name in ["E:/owned/cache","E:/owned/cache/catalog.sqlite-journal","E:/owned/events.jsonl","E:/owned/directory-timing.jsonl"] {
            assert!(p.only_own_outputs(&[name.into()]),"{name}");
        }
    }
    #[test] fn user_siblings_and_same_named_external_files_remain_observed() {
        let p=outputs(); for name in ["E:/owned/files","E:/owned/data","E:/owned/events.jsonl.backup","E:/owned/cache-user/file.txt","E:/elsewhere/events.jsonl","E:/owned"] {
            assert!(!p.only_own_outputs(&[name.into()]),"{name}");
        }
    }
    #[test] fn mixed_rename_and_unknown_frames_are_never_dropped() {
        let p=outputs();assert!(!p.only_own_outputs(&[]));
        assert!(!p.only_own_outputs(&["E:/owned/events.jsonl".into(),"E:/owned/renamed-user-log.txt".into()]));
        assert!(!p.only_own_outputs(&["E:/owned/renamed-user-log.txt".into(),"E:/owned/events.jsonl".into()]));
    }
    #[test] fn known_lifecycle_outputs_do_not_echo_but_parent_and_user_siblings_remain_observed() {
        let p=outputs().with_owned_directories([PathBuf::from("E:/owned/data/lifecycle")]);
        assert!(p.only_own_outputs(&["E:/owned/data/lifecycle".into()]));
        assert!(p.only_own_outputs(&["E:/owned/data/lifecycle/status.json".into()]));
        for path in ["E:/owned/data","E:/owned/data/lifecycle-user/status.json","E:/owned/files/user.txt","E:/other/lifecycle/status.json"] {
            assert!(!p.only_own_outputs(&[path.into()]),"{path}");
        }
        assert!(!p.only_own_outputs(&["E:/owned/data/lifecycle/status.json".into(),"E:/owned/files/moved-status.json".into()]));
        assert!(!p.only_own_outputs(&[]));
    }
    #[test] fn case_and_separator_spelling_do_not_reintroduce_echo() {
        assert!(outputs().only_own_outputs(&[PathBuf::from("e:/OWNED/Events.JSONL")]));
    }
}
