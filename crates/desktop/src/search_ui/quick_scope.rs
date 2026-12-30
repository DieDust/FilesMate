//! Independent search never inherits a browser folder's scope or location.
use fm_query::suggestions::SavedSearch;
use fm_settings::SearchScope;

pub(crate) fn scope(independent: bool, requested: SearchScope) -> SearchScope {
    if independent { SearchScope::Global } else { requested }
}

/// Explicit query conditions stay intact; only implicit browser context is removed.
/// Work on an owned copy so recalling shared history cannot alter the original entry.
pub(crate) fn normalize(independent: bool, mut saved: SavedSearch) -> SavedSearch {
    if independent {
        saved.scope_id = "global".into();
        saved.directory.clear();
    }
    saved
}

/// Empty independent input is idle; explicit filters still issue a global query.
pub(crate) fn idle(independent: bool, saved: &SavedSearch) -> bool {
    independent && saved.query.text.trim().is_empty()
        && !saved.query.has_conditions() && saved.category_id == "All"
}

pub(super) fn apps_first(saved: &SavedSearch, order: Option<&crate::search_order_bridge::Effective>) -> bool {
    use crate::search_order_bridge::Availability;
    saved.category_id == "Apps" || order.is_some_and(|rank| matches!(
        rank.availability(), Availability::Neutral | Availability::ExplicitAppsFirst
    ))
}

/// Called only for an admitted, current app section. The file sort column and
/// direction order files within a type, never the position of the app section.
pub(super) fn app_position<'a>(
    prefs: &fm_settings::Preferences,
    saved: &SavedSearch,
    mut files: impl ExactSizeIterator<Item = (&'a str, bool)>,
) -> usize {
    use crate::search_order_bridge::{self, Availability, REGISTERED_APPS};
    if saved.category_id == "Apps" { return 0; }
    let effective = search_order_bridge::read_effective(prefs);
    let count = files.len();
    match effective.availability() {
        Availability::Neutral | Availability::ExplicitAppsFirst => return 0,
        Availability::MirrorConflict | Availability::Unavailable => return count,
        Availability::RequiresTypedFiles => {}
    }
    let rank = crate::host_search_page::result_ranking(&prefs.search, true, true);
    let order = search_order_bridge::displayed_order_for(&effective);
    let app_rank = order.iter().position(|key| key == REGISTERED_APPS).unwrap_or(rank.priority_count());
    files.position(|(title, is_dir)| usize::from(fm_index::type_rank(title, is_dir, &rank)) >= app_rank)
        .unwrap_or(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ordinary_launcher_puts_apps_before_files_even_after_resetting_custom_order() {
        let mut prefs = fm_settings::Preferences::default();
        let saved = normalize(true, SavedSearch::default());
        assert!(apps_first(&saved, Some(&crate::search_order_bridge::read_effective(&prefs))));
        let files = [("Edge", true), ("Microsoft Edge.lnk", false), ("Edge.pdf", false)];
        assert_eq!(app_position(&prefs, &saved, files.into_iter()), 0);
        prefs.extensions.insert(crate::compat_order::KEY.into(), serde_json::json!({
            "version": 1, "order": [], "saved_order": ["folder", "registered_apps"]
        }));
        assert_eq!(app_position(&prefs, &saved, files.into_iter()), 0);
    }

    #[test]
    fn explicit_order_controls_the_whole_app_section_and_keeps_file_only_fallback() {
        let mut prefs = fm_settings::Preferences::default();
        let mut saved = normalize(true, SavedSearch::default());
        let files = [("Microsoft Edge.lnk", false), ("Edge.pdf", false)];
        prefs.search.ranking.type_priority = vec![fm_contracts::SearchResultType::Shortcut];
        prefs.extensions.insert(crate::compat_order::KEY.into(), serde_json::json!({
            "version": 1, "order": ["shortcut", "registered_apps"]
        }));
        let order = crate::search_order_bridge::read_effective(&prefs);
        assert!(!apps_first(&saved, Some(&order)));
        assert!(!apps_first(&saved, None));
        assert_eq!(app_position(&prefs, &saved, files.into_iter()), 1);
        assert_eq!(app_position(&prefs, &saved, files[..1].iter().copied()), 1);
        saved.category_id = "Apps".into();
        assert!(apps_first(&saved, Some(&order)));
        assert_eq!(app_position(&prefs, &saved, files.into_iter()), 0);
        saved.category_id = "All".into();
        prefs.search.ranking.type_priority.clear();
        assert_eq!(app_position(&prefs, &saved, files.into_iter()), files.len());
    }

    #[test]
    fn empty_input_is_idle_but_filter_only_and_keyword_queries_still_search() {
        let mut saved = normalize(true, SavedSearch::default());
        assert!(idle(true, &saved));
        assert!(!idle(false, &saved));
        saved.query.text = "  ".into(); assert!(idle(true, &saved));
        saved.query.text = "QQ".into(); assert!(!idle(true, &saved));
        saved.query.text.clear();
        saved.query.conditions.size = ">1mb".into(); assert!(!idle(true, &saved));
        saved.query.conditions.size.clear();
        saved.category_id = "Documents".into(); assert!(!idle(true, &saved));
    }
    #[test]
    fn independent_entry_and_preference_changes_always_resolve_global() {
        for requested in [SearchScope::Directory, SearchScope::Subtree, SearchScope::Global] {
            assert_eq!(scope(true, requested), SearchScope::Global);
            assert_eq!(scope(false, requested), requested);
        }
    }
    #[test]
    fn recalling_directory_history_keeps_query_conditions_and_original_main_state() {
        let mut original = SavedSearch::default();
        original.scope_id = "subtree".into();
        original.directory = r"E:\main-folder".into();
        original.query.text = "QQ".into();
        original.query.conditions.size = ">1mb".into();
        original.query.conditions.folder = "work".into();
        original.query.conditions.extensions = "lnk".into();
        original.query.flags.match_path = true;
        original.sort.descending = true;
        let quick = normalize(true, original.clone());
        assert_eq!(quick.scope_id, "global");
        assert!(quick.directory.is_empty());
        assert_eq!(quick.query, original.query);
        assert_eq!(quick.category_id, original.category_id);
        assert_eq!(quick.sort, original.sort);
        assert_eq!(normalize(false, original.clone()), original);
        assert_eq!(original.scope_id, "subtree");
        assert_eq!(original.directory, r"E:\main-folder");
        assert_eq!(normalize(true, quick.clone()), quick);
    }
    #[test]
    fn normalized_request_reaches_the_global_actor_adapter_even_when_empty() {
        use crate::host_search_page::PreparedQuery;
        use fm_settings::search_preferences::SearchPreferences;
        for text in ["", "QQ"] {
            let mut browser = SavedSearch::default();
            browser.scope_id = "directory".into();
            browser.directory = r"E:\main-folder".into();
            browser.query.text = text.into();
            let request = normalize(true, browser.clone());
            let prefs = SearchPreferences::default();
            let prepared = PreparedQuery::new(&request, &prefs).unwrap();
            assert_eq!(prepared.scope, SearchScope::Global);
            assert!(!prepared.neutral_directory(&request));
            assert_eq!(PreparedQuery::new(&browser, &prefs).unwrap().scope, SearchScope::Directory);
        }
    }
    #[test]
    fn empty_and_stale_quick_drafts_cannot_restore_a_folder_scope() {
        for id in ["directory", "subtree", "global", "obsolete"] {
            let mut saved = SavedSearch::default();
            saved.scope_id = id.into();
            saved.directory = r"E:\stale".into();
            let quick = normalize(true, saved);
            assert_eq!(quick.scope_id, "global");
            assert!(quick.directory.is_empty());
            assert!(quick.query.text.is_empty());
            assert!(quick.validate().is_ok());
        }
    }
}
