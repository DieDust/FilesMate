//! Search success accounting only. Uses the existing capture/Windows receipt/settings writer.
use crate::*;
use fm_query::{conditions::SearchQuery, ranking::OpenContext};
use fm_settings::search_preferences::SearchPreferences;

/// Remember ranking changes and the transition to empty usage without
/// retaining a second copy of the usage log or saved queries per window.
#[derive(Clone)]
pub(crate) struct AppliedSearch {
    pub global_hotkey: String,
    ranking: fm_contracts::SearchRanking,
    pub sort: String,
    pub descending: bool,
    has_usage: bool,
}

impl From<&SearchPreferences> for AppliedSearch {
    fn from(p: &SearchPreferences) -> Self {
        Self {
            global_hotkey: p.global_hotkey.clone(),
            ranking: p.ranking.clone(),
            sort: p.sort.clone(),
            descending: p.descending,
            has_usage: !p.usage.is_empty(),
        }
    }
}

pub(super) fn reproject_after_preferences(previous: &AppliedSearch, next: &AppliedSearch) -> bool {
    // A recorded open contributes to the next query. Replaying the visible
    // query now would send an unsupported Options command to Lertaro.
    previous.ranking != next.ranking
        || previous.sort != next.sort
        || previous.descending != next.descending
        || (previous.has_usage && !next.has_usage)
}

impl Browser {
    pub(super) fn search_open_context(&self, cx: &App) -> Option<OpenContext> {
        let tab = &self.tabs[self.active];
        let view = tab.view.as_ref()?;
        if !matches!(tab.session.state, LoadState::Complete | LoadState::Partial(_))
            || view.query_generation != tab.query_generation
            || tab.directory_ticket != Some(view.ticket) || !tab.session.accepts(view.ticket) {
            return None;
        }
        self.preferences.read(cx).prefs.search.open_context(&query_from_options(&tab.options))
    }
    pub(super) fn refresh_tab_search_ranking(&mut self, index: usize, cx: &App) {
        let prefs = &self.preferences.read(cx).prefs.search;
        let tab = &mut self.tabs[index];
        // A plain folder name filter keeps the directory's existing sort. Global
        // search preferences belong to Search pages and explicitly prepared queries.
        // Do not manufacture an unsupported advanced request for this local filter.
        if !inherit_search_ranking(tab.kind == TabKind::Directory,
            tab.search_scope != SearchScope::Global, tab.options.search.is_some()) { return; }
        let query = query_from_options(&tab.options);
        let by_column = page_column_order(tab, cx);
        if tab.options.query.is_some() && tab.options.search.is_none() && prefs.ranking != Default::default() {
            tab.options.search = Some(SearchSnapshot {sort: prefs.sort.clone(), descending: prefs.descending, ..Default::default()});
        }
        if let Some(snapshot) = tab.options.search.as_mut() {
            project_ranking(snapshot, prefs, &query, tab.search_scope == SearchScope::Global, by_column);
        }
    }
    /// Re-project active sessions after ranking/usage changes; never reorder a visible page alone.
    pub(super) fn sync_search_ranking(&mut self, prefs: &fm_settings::search_preferences::SearchPreferences, primary_changed: bool, cx: &mut Context<Self>) {
        let mut errors = Vec::new();
        let mut reopen = Vec::new();
        #[cfg(all(windows, feature = "experimental-native-filename-index"))]
        let external = fm_application::lertaro_query::configured();
        #[cfg(not(all(windows, feature = "experimental-native-filename-index")))]
        let external = false;
        for (index, tab) in self.tabs.iter_mut().enumerate() {
            let query = query_from_options(&tab.options);
            let by_column = page_column_order(tab, cx);
            // Another page may just have written its last-used sort to preferences.
            let primary_changed = primary_changed && !by_column;
            #[cfg(feature="experimental-compact-index")]
            if compact_owner::is_present(cx){
                let mut desired=tab.options.clone();
                let Some(snapshot)=desired.search.as_mut() else{continue};
                project_ranking(snapshot, prefs, &query, tab.search_scope == SearchScope::Global, by_column);
                if primary_changed{snapshot.sort=prefs.sort.clone();snapshot.descending=prefs.descending;}
                let old_options=std::mem::replace(&mut tab.options,desired);
                if let Err(error)=tab.submit_experimental_options(cx){tab.options=old_options;errors.push(error);}
                continue;
            }
            let Some(snapshot) = tab.options.search.as_mut() else { continue; };
            let previous = snapshot.clone();
            project_ranking(snapshot, prefs, &query, tab.search_scope == SearchScope::Global, by_column);
            if primary_changed {
                snapshot.sort = prefs.sort.clone();
                snapshot.descending = prefs.descending;
                if let Some(saved) = tab.search_draft.as_mut() { saved.sort = prefs.sort_value().unwrap_or_default(); }
            }
            if *snapshot == previous { continue; }
            if let Some(ticket) = tab.directory_ticket {
                if external && tab.search_scope == SearchScope::Global {
                    reopen.push(index);
                    continue;
                }
                if let Err(error) = tab.send_directory_command(&self.directories.client,DirectoryCommand::Options {
                    ticket, query_generation: tab.query_generation, options: tab.options.clone(),
                },cx) { errors.push(error); }
            }
        }
        for index in reopen {
            if self.tabs[index].kind == TabKind::Search {
                self.restart_search_page_order(index, cx);
            } else {
                self.reload(index, cx);
            }
        }
        if !errors.is_empty() { self.operation_error(errors.join("; "), cx); }
    }
}
fn page_column_order(tab: &Tab, cx: &App) -> bool {
    tab.search_scope == SearchScope::Global && tab.search_page.as_ref().is_some_and(|binding| {
        binding.editor.read(cx).panel().read(cx).page_order().is_some()
    })
}

/// Apply to the actor's complete result set, including cached rows and later pages.
/// A manual sort keeps the configured secondary key, but no relevance buckets.
fn project_ranking(snapshot: &mut SearchSnapshot, prefs: &SearchPreferences, query: &SearchQuery,
    global: bool, by_column: bool) {
    if global && by_column {
        snapshot.ranking = fm_contracts::SearchRanking {
            secondary_sort: prefs.ranking.secondary_sort.clone(),
            secondary_descending: prefs.ranking.secondary_descending,
            smart_enabled: false,
            ..Default::default()
        };
        snapshot.usage.clear();
    } else {
        snapshot.ranking = crate::host_search_page::result_ranking(prefs, global, snapshot.category.id == "All");
        snapshot.usage = prefs.usage_scores(query);
    }
}

fn query_from_options(options: &ViewOptions) -> SearchQuery {
    SearchQuery {text: options.query.clone().unwrap_or_default(),
        flags: fm_query::syntax::Flags {match_case: options.query_case, match_path: options.query_path,
            regex: options.query_regex, extended: options.query_extended}, ..Default::default()}
}
impl OperationHub {
    pub(super) fn system_with_search_usage(&mut self, request: SystemRequest, owner: isize,
        context: Option<OpenContext>, cx: &mut Context<Self>) {
        self.system_with_checked_search_usage(request, owner, context, None, cx);
    }

    pub(super) fn system_with_checked_search_usage(
        &mut self,
        request: SystemRequest,
        owner: isize,
        context: Option<OpenContext>,
        preflight: Option<(fm_contracts::Cancel, fm_application::SystemPreflight)>,
        cx: &mut Context<Self>,
    ) {
        let captured = request.clone();
        self.system_with_preflight(request, owner, preflight, cx);
        if self.system_cancellations.contains_key(&captured.id) {
            if let Some(context) = context { self.search_usage.capture(&captured, context); }
        }
    }
    pub(super) fn accept_search_open(&mut self, report: &SystemReport, cx: &mut Context<Self>) {
        let Some(opened) = self.search_usage.finish(report) else { return; };
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default().as_millis().min(u128::from(u64::MAX)) as u64;
        shared_preferences::entity(cx).update(cx, |state, cx| {
            let result = state.update_search_preferences(|prefs| {
                prefs.record_successful_open(opened, now).map(|_| ())
            }, cx);
            if let Err(error) = result { state.notice = error; cx.notify(); }
        });
    }
}

impl shared_preferences::State {
    /// Settings binding: queue a validated snapshot before publishing it; no direct file writes.
    /// Call this for set_ranking / set_smart_ranking_enabled / clear_usage.
    pub fn update_search_preferences(&mut self,
        change: impl FnOnce(&mut fm_settings::search_preferences::SearchPreferences) -> Result<(), String>,
        cx: &mut Context<Self>) -> Result<(), String> {
        self.queue_search_preferences(change, cx)
    }
}

fn inherit_search_ranking(directory: bool, local: bool, explicit_snapshot: bool) -> bool {
    !(directory && local && !explicit_snapshot)
}
#[cfg(test)] mod local_ranking_boundary_tests {
    use super::{SearchPreferences, SearchQuery, SearchSnapshot, project_ranking};
    use super::inherit_search_ranking as inherit;

    #[test]
    fn explicit_page_sort_orders_all_matches_without_changing_other_searches() {
        let mut prefs = SearchPreferences::default();
        prefs.ranking.type_priority.push(fm_contracts::SearchResultType::Document);
        prefs.ranking.secondary_sort = Some("size".into());
        prefs.ranking.secondary_descending = true;
        let query = SearchQuery { text: "kivio".into(), ..Default::default() };
        let mut snapshot = SearchSnapshot::default();
        project_ranking(&mut snapshot, &prefs, &query, true, false);
        let original = snapshot.clone();
        assert!(original.ranking.smart_enabled && original.ranking.priority_count() > 0);
        for id in ["name", "location", "type", "size", "modified", "created", "tags"] {
            snapshot.sort = id.into();
            project_ranking(&mut snapshot, &prefs, &query, true, true);
            assert_eq!(snapshot.sort, id);
            assert!(!snapshot.ranking.smart_enabled && snapshot.usage.is_empty());
            assert_eq!(snapshot.ranking.priority_count(), 0);
            assert_eq!(snapshot.ranking.secondary_sort.as_deref(), Some("size"));
            assert!(snapshot.ranking.secondary_descending);
        }
        project_ranking(&mut snapshot, &prefs, &query, true, false);
        assert_eq!(snapshot.ranking, original.ranking);
        project_ranking(&mut snapshot, &prefs, &query, false, true);
        assert!(snapshot.ranking.smart_enabled);
        assert_eq!(snapshot.ranking.priority_count(), 0);
    }
    #[test]
    fn recording_a_successful_open_does_not_reproject_visible_results() {
        let mut previous = super::SearchPreferences::default();
        previous.set_smart_ranking_enabled(true).unwrap();
        let query = super::SearchQuery { text: "launcher".into(), ..Default::default() };
        let context = previous.open_context(&query).unwrap();
        let file = fm_contracts::FileId { volume: 1, object: 2 };
        let mut next = previous.clone();
        let opened = fm_query::ranking::SuccessfulSearchOpen {
            generation: context.generation,
            query_key: context.query_key,
            file,
        };
        assert!(next.record_successful_open(opened, 1).unwrap());
        assert_eq!(next.usage_scores(&query)[0].file, file);
        let reproject = |before: &super::SearchPreferences, after: &super::SearchPreferences| {
            super::reproject_after_preferences(&before.into(), &after.into())
        };
        assert!(!reproject(&previous, &next));
        let mut cleared = next.clone();
        cleared.clear_usage().unwrap();
        assert!(reproject(&next, &cleared));
        cleared.set_primary_sort("name", !previous.descending).unwrap();
        assert!(reproject(&previous, &cleared));
    }
    #[test] fn plain_local_folder_filter_keeps_directory_sort() {
        assert!(!inherit(true,true,false));
    }
    #[test] fn explicit_advanced_query_is_not_downgraded() {
        assert!(inherit(true,true,true));
    }
    #[test] fn global_and_search_page_keep_ranking_preferences() {
        assert!(inherit(true,false,false));
        assert!(inherit(false,true,false));
        assert!(inherit(false,false,true));
    }
}
