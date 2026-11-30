//! File-operation history belongs to file pages, never search editors/results.
//! This only gates presentation; the operation hub and recovery data stay intact.
pub(super) fn visible(primary: bool, search_page: bool, index_settings: bool,
    local_editor: bool, local_query: bool) -> bool {
    primary && !search_page && !index_settings && !local_editor && !local_query
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quick_never_mounts_file_history_even_during_hide_or_empty_query() {
        assert!(!visible(false,false,false,false,false));
    }
    #[test]
    fn search_page_index_settings_local_editor_and_draft_are_exclusive() {
        for flags in [(true,false,false,false),(false,true,false,false),
            (false,false,true,false),(false,false,false,true)] {
            assert!(!visible(true,flags.0,flags.1,flags.2,flags.3));
        }
    }
    #[test]
    fn ordinary_files_and_nonindex_settings_keep_recovery_history() {
        assert!(visible(true,false,false,false,false));
    }
}
