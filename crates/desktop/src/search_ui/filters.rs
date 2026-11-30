//! Edits of the existing SavedSearch draft, never a second query model.
use super::layout::Flyout;
use fm_query::{conditions::Conditions, suggestions::SavedSearch};

pub fn editable(popup: Flyout) -> bool {
    matches!(
        popup,
        Flyout::Scope
            | Flyout::Type
            | Flyout::Categories
            | Flyout::Size
            | Flyout::Date
            | Flyout::Matching
            | Flyout::Sort
    )
}

/// Keywords are independently editable while the filter transaction is open.
pub fn changed(before: &SavedSearch, current: &SavedSearch) -> bool {
    before.query.conditions != current.query.conditions
        || before.query.flags != current.query.flags
        || before.category_id != current.category_id
        || before.scope_id != current.scope_id
        || before.directory != current.directory
        || before.sort != current.sort
}

pub fn clear_current(saved: &mut SavedSearch, popup: Flyout) {
    match popup {
        Flyout::Scope => saved.query.conditions.folder.clear(),
        Flyout::Type | Flyout::Categories => {
            saved.category_id = "All".into();
            saved.query.conditions.extensions.clear();
        }
        Flyout::Size => saved.query.conditions.size.clear(),
        Flyout::Date => saved.query.conditions.modified.clear(),
        Flyout::Matching => saved.query.flags = Default::default(),
        _ => {}
    }
}

pub fn clear_all(saved: &mut SavedSearch) {
    saved.query.conditions = Conditions::default();
    saved.query.flags = Default::default();
    saved.category_id = "All".into();
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> SavedSearch {
        let mut saved = SavedSearch::default();
        saved.scope_id = "subtree".into();
        saved.directory = r"E:\fixture".into();
        saved.query.text = "report".into();
        saved.category_id = "Documents".into();
        saved.query.conditions.folder = r"E:\fixture\inside".into();
        saved.query.conditions.extensions = "pdf;txt".into();
        saved.query.conditions.size = ">1mb".into();
        saved.query.conditions.modified = "7days".into();
        saved.query.flags.match_case = true;
        saved.sort.descending = true;
        saved
    }
    #[test]
    fn pending_filter_feedback_ignores_keywords_and_tracks_sort_and_scope() {
        let original = sample();
        let mut edited = original.clone();
        edited.query.text = "another keyword".into();
        assert!(!changed(&original, &edited));
        edited.sort.descending = !original.sort.descending;
        assert!(changed(&original, &edited));
        edited.sort = original.sort;
        edited.scope_id = "global".into();
        assert!(changed(&original, &edited));
        edited.scope_id = original.scope_id.clone();
        clear_current(&mut edited, Flyout::Date);
        assert!(changed(&original, &edited));
    }
    #[test]
    fn individual_clear_preserves_all_other_filters_and_context() {
        for group in [
            Flyout::Scope,
            Flyout::Type,
            Flyout::Categories,
            Flyout::Size,
            Flyout::Date,
            Flyout::Matching,
        ] {
            let original = sample();
            let mut actual = original.clone();
            clear_current(&mut actual, group);
            let mut expected = original;
            match group {
                Flyout::Scope => expected.query.conditions.folder.clear(),
                Flyout::Type | Flyout::Categories => {
                    expected.category_id = "All".into();
                    expected.query.conditions.extensions.clear();
                }
                Flyout::Size => expected.query.conditions.size.clear(),
                Flyout::Date => expected.query.conditions.modified.clear(),
                Flyout::Matching => expected.query.flags = Default::default(),
                _ => unreachable!(),
            }
            assert_eq!(actual, expected);
        }
    }
    #[test]
    fn all_clear_keeps_query_scope_directory_and_sort() {
        let original = sample();
        let mut actual = original.clone();
        clear_all(&mut actual);
        assert_eq!(actual.query.text, original.query.text);
        assert_eq!(actual.directory, original.directory);
        assert_eq!(actual.scope_id, original.scope_id);
        assert_eq!(actual.sort, original.sort);
        assert_eq!(actual.query.conditions, Conditions::default());
        assert_eq!(actual.query.flags, Default::default());
        assert_eq!(actual.category_id, "All");
    }
    #[test]
    fn sort_and_history_are_not_accidentally_reset_by_single_clear() {
        for popup in [Flyout::Sort, Flyout::History, Flyout::Suggestions] {
            let mut actual = sample();
            clear_current(&mut actual, popup);
            assert_eq!(actual, sample());
        }
    }
}
