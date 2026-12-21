//! Ordinary folder fields can preview in place. Advanced drafts and global
//! handoffs from a folder still require an explicit submission.
use super::layout::Surface;
use fm_query::suggestions::SavedSearch;
pub(super) fn folder_preview(scope: &str) -> bool {
    matches!(scope, "directory" | "subtree")
}

pub(super) fn automatic(surface: Surface, _scope: &str) -> bool {
    surface != Surface::Local
}
pub(super) fn query_hint(surface: Surface, scope: &str, filter_only: bool) -> &'static str {
    match (surface == Surface::Local && !filter_only, scope) {
        (true, "directory") => "搜索当前文件夹 · Enter",
        (true, "subtree") => "搜索当前文件夹及子文件夹 · Enter",
        (true, "global") => "搜索全局索引 · Enter",
        (false, "directory") => "搜索当前文件夹",
        (false, "subtree") => "搜索当前文件夹及子文件夹",
        (false, "global") => "搜索全局索引",
        _ => "搜索",
    }
}
pub(super) fn with_scope(saved: &SavedSearch, scope: &str, directory: &std::path::Path) -> SavedSearch {
    let mut draft = saved.clone();
    draft.scope_id = scope.into();
    draft.directory = directory.to_string_lossy().into_owned();
    draft
}
#[cfg(test)]
mod tests {
    use super::*;
    use super::super::layout::QueryGate;
    #[test]
    fn query_hints_follow_scope_and_preserve_manual_vs_live_submission() {
        for (scope,label) in [("directory","搜索当前文件夹"),("subtree","搜索当前文件夹及子文件夹"),("global","搜索全局索引")] {
            assert_eq!(query_hint(Surface::Local,scope,false),format!("{label} · Enter"));
            assert_eq!(query_hint(Surface::Page,scope,false),label);
            assert_eq!(query_hint(Surface::Quick,scope,false),label);
            assert_eq!(query_hint(Surface::Local,scope,true),label);
        }
    }
    #[test]
    fn scope_switch_keeps_original_keyword_conditions_and_sort() {
        let mut saved=SavedSearch::default();
        saved.query.text="QQ personal 草稿".into();saved.query.conditions.extensions="lnk;exe".into();
        saved.query.flags.match_case=true;saved.sort.descending=true;
        let staged=with_scope(&saved,"global",std::path::Path::new(r"E:\fixture"));
        assert_eq!(staged.query,saved.query);assert_eq!(staged.sort,saved.sort);
        assert_eq!(staged.scope_id,"global");assert_eq!(saved.scope_id,"directory");
    }
    #[test]
    fn folder_preview_never_opens_a_global_tab_on_its_own() {
        assert!(folder_preview("directory"));
        assert!(folder_preview("subtree"));
        assert!(!folder_preview("global"));
        assert!(!folder_preview("unknown"));
    }
    #[test]
    fn old_debounce_cannot_submit_global_draft_and_dedicated_surfaces_stay_live() {
        let mut gate=QueryGate::default();gate.reset("Q",false);
        let ticket=gate.observe("QQ",false).unwrap();
        assert!(gate.ready(ticket,"QQ",false));
        assert!(!automatic(Surface::Local,"global"));
        assert!(!automatic(Surface::Local,"directory"));
        assert!(!automatic(Surface::Local,"subtree"));
        assert!(automatic(Surface::Page,"global"));assert!(automatic(Surface::Quick,"global"));
    }
}
