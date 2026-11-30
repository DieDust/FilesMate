//! Search editor scope and directory-return policy, independent of GPUI and workers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Scope {
    Directory,
    Subtree,
    Global,
}
impl Scope {
    fn parse(id: &str) -> Option<Self> {
        match id {
            "directory" => Some(Self::Directory),
            "subtree" => Some(Self::Subtree),
            "global" => Some(Self::Global),
            _ => None,
        }
    }
}

/// A browser default may be local; the old Global preference cannot turn a
/// normal folder into a global actor. Explicit per-query Directory is retained.
pub(super) fn folder_default(preferred: Scope) -> Scope {
    match preferred {
        Scope::Global => Scope::Subtree,
        local => local,
    }
}

/// Saved folder tabs without a query use today's folder default. A saved query
/// keeps its explicit scope, including Directory and legacy Global requests.
pub(super) fn restored_folder_scope(preferred: Scope, restored: Scope, has_query: bool) -> Scope {
    if has_query { restored } else { folder_default(preferred) }
}

/// Editing a scope does not submit a query. Every editor affordance uses this value.
pub(super) fn effective_scope(independent: bool, draft: &str, accepted: Scope) -> Scope {
    if independent { Scope::Global } else { Scope::parse(draft).unwrap_or(accepted) }
}

/// A cleared existing browser query returns to its directory. Empty dedicated pages,
/// newly requested global queries, explicit filters and tag ordering remain searches.
pub(super) fn returns_to_directory(
    directory_context: bool,
    active_query: bool,
    keyword: &str,
    explicit_filters: bool,
    index_ordering: bool,
    new_global_request: bool,
) -> bool {
    directory_context && active_query && keyword.trim().is_empty()
        && !explicit_filters && !index_ordering && !new_global_request
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_defaults_include_children_and_never_inherit_global() {
        assert_eq!(folder_default(Scope::Subtree), Scope::Subtree);
        assert_eq!(folder_default(Scope::Global), Scope::Subtree);
        assert_eq!(folder_default(Scope::Directory), Scope::Directory);
    }

    #[test]
    fn old_empty_tab_scope_does_not_override_new_default_but_queries_survive() {
        assert_eq!(restored_folder_scope(Scope::Subtree, Scope::Directory, false), Scope::Subtree);
        assert_eq!(restored_folder_scope(Scope::Subtree, Scope::Global, false), Scope::Subtree);
        assert_eq!(restored_folder_scope(Scope::Subtree, Scope::Directory, true), Scope::Directory);
        assert_eq!(restored_folder_scope(Scope::Subtree, Scope::Global, true), Scope::Global);
        assert_eq!(restored_folder_scope(Scope::Global, Scope::Subtree, false), Scope::Subtree);
    }

    #[test]
    fn scope_edit_is_visible_before_actor_submission_without_altering_the_actor() {
        let actor = Scope::Directory;
        assert_eq!(effective_scope(false, "global", actor), Scope::Global);
        assert_eq!(effective_scope(false, "subtree", actor), Scope::Subtree);
        assert_eq!(actor, Scope::Directory);
        assert_eq!(effective_scope(false, "directory", Scope::Global), Scope::Directory);
    }

    #[test]
    fn quick_scope_stays_global_and_unknown_drafts_use_the_accepted_scope() {
        assert_eq!(effective_scope(true, "directory", Scope::Directory), Scope::Global);
        assert_eq!(effective_scope(false, "obsolete", Scope::Subtree), Scope::Subtree);
    }

    #[test]
    fn clearing_existing_local_or_legacy_global_results_returns_to_browsing() {
        for keyword in ["", "   ", "\u{3000}"] {
            assert!(returns_to_directory(true, true, keyword, false, false, false));
        }
        assert!(!returns_to_directory(true, true, "report", false, false, false));
    }

    #[test]
    fn empty_new_global_request_and_dedicated_pages_do_not_become_directories() {
        assert!(!returns_to_directory(true, false, "", false, false, true));
        // A global history/query request also stays global when the source
        // directory already has a local query; it is not that query's Clear.
        assert!(!returns_to_directory(true, true, "", false, false, true));
        assert!(!returns_to_directory(false, true, "", false, false, false));
    }

    #[test]
    fn clearing_only_the_keyword_keeps_filter_only_and_tag_ordered_queries() {
        assert!(!returns_to_directory(true, true, "", true, false, false));
        assert!(!returns_to_directory(true, true, "", false, true, false));
    }
}
