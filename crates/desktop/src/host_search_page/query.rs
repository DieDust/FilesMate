//! One SavedSearch -> existing index DTO adapter for local and dedicated-page hosts.
use fm_contracts::{FileId, LocatedFile, SearchCategorySnapshot, SearchConditionsSnapshot, SearchSnapshot, ViewOptions};
use fm_query::{conditions::Conditions, suggestions::SavedSearch};
use fm_settings::{SearchScope, search_preferences::SearchPreferences};

pub(crate) struct PreparedQuery {
    pub scope: SearchScope,
    pub snapshot: SearchSnapshot,
}
impl PreparedQuery {
    pub fn new(saved: &SavedSearch, prefs: &SearchPreferences) -> Result<Self, String> {
        saved.validate()?;
        let categories=prefs.category_values()?;
        fm_query::filter_facets::validate_selection(saved,&categories).map_err(|error|error.to_string())?;
        let category = categories
            .into_iter()
            .find(|c| c.id == saved.category_id)
            .ok_or_else(|| fm_settings::localization::tr("分类已删除，请重新选择").to_owned())?;
        category.search_expression(saved.scope_id == "global")?;
        let scope = match saved.scope_id.as_str() {
            "directory" => SearchScope::Directory,
            "subtree" => SearchScope::Subtree,
            "global" => SearchScope::Global,
            _ => return Err(fm_settings::localization::tr("搜索范围无效").into()),
        };
        let snapshot = SearchSnapshot {
            ranking: result_ranking(prefs, scope == SearchScope::Global, category.id == "All"),
            usage: prefs.usage_scores(&saved.query),
            conditions: SearchConditionsSnapshot {
                folder: saved.query.conditions.folder.clone(),
                extensions: fm_query::filter_facets::canonical_extensions(&saved.query.conditions.extensions).map_err(|error|error.to_string())?,
                size: saved.query.conditions.size.clone(),
                modified: saved.query.conditions.modified.clone(),
            },
            category: SearchCategorySnapshot {
                id: category.id,
                name: category.name,
                builtin: category.builtin.map(|c| c.id().into()),
                extensions: category.extensions,
                visible: category.visible,
            },
            sort: saved.sort.column.id().into(),
            descending: saved.sort.descending,
            hidden: prefs.hidden.clone(),
            include_executables: prefs.include_executables,
        };
        snapshot.validate()?;
        Ok(Self { scope, snapshot })
    }
    /// Global uses registered index roots, never the page's former local context.
    /// Local scopes retain both captured guards for worker validation.
    pub fn release_global_context_root(&self, root: &mut Option<LocatedFile>, expected: &mut Option<FileId>) {
        if self.scope == SearchScope::Global {
            *root = None;
            *expected = None;
        }
    }
    /// Budget record for the exact prepared editor request, not a restore command.
    pub fn new_page_record(&self, saved:&SavedSearch, path:std::path::PathBuf,
        prefs:&fm_settings::Preferences)->fm_settings::SavedTab {
        let original=ViewOptions {sort:prefs.sort,grouping:prefs.view.grouping,
            show_hidden:prefs.view.show_hidden,descending:prefs.descending,..Default::default()};
        fm_settings::SavedTab {page_kind:fm_settings::SavedPageKind::Search,pinned:false,custom_title:None,panes:None,
            directory:fm_contracts::SavedRoot {id:None,path},
            options:self.page_options(saved,&original),scope:self.scope,depth:prefs.recursive_depth,
            recursive:Some(false),sleeping:false,view:None,
            unavailable:Some(fm_settings::localization::tr("目录身份尚未确认，待重试").into()),back:vec![],forward:vec![]}
    }
    pub fn page_options(&self, saved: &SavedSearch, original: &ViewOptions) -> ViewOptions {
        let mut options = original.clone();
        options.query = Some(saved.query.text.clone());
        options.search = Some(self.snapshot.clone());
        if self.scope == SearchScope::Global {
            options.grouping = fm_contracts::EntryGrouping::Mixed;
        }
        options.query_case = saved.query.flags.match_case;
        options.query_path = saved.query.flags.match_path;
        options.query_regex = saved.query.flags.regex;
        options.query_extended = saved.query.flags.extended;
        options.query_offset = 0;
        options
    }
    pub fn neutral_directory(&self, saved: &SavedSearch) -> bool {
        self.scope == SearchScope::Directory
            && self.snapshot.sort!="tags"
            && self.snapshot.ranking.secondary_sort.as_deref()!=Some("tags")
            && saved.query.text.is_empty()
            && saved.query.conditions == Conditions::default()
            && self.snapshot.category.builtin.as_deref() == Some("All")
            && self.snapshot.hidden.is_empty()
            && self.snapshot.include_executables
    }
}
/// A type order is applied only when the user configured one for all global results.
pub(crate) fn result_ranking(prefs: &SearchPreferences, global: bool, all: bool) -> fm_contracts::SearchRanking {
    let mut ranking = prefs.ranking.clone();
    if !global || !all {
        ranking.type_priority.clear();
        ranking.extension_priority.clear();
    } else if ranking.priority_count() != 0 {
        for (_, kind) in crate::search_order_bridge::FILE_TYPES {
            if !ranking.type_priority.contains(&kind) { ranking.type_priority.push(kind); }
        }
    }
    ranking
}

#[cfg(test)]
#[test]
fn global_all_applies_saved_type_order_independently_of_scope_categories() {
    use fm_contracts::SearchResultType as Type;
    let mut prefs = SearchPreferences::default();
    let default = result_ranking(&prefs, true, true);
    assert!(default.smart_enabled && default.type_priority.is_empty());
    prefs.ranking.type_priority = vec![Type::Folder, Type::Document];
    assert_eq!(&result_ranking(&prefs, true, true).type_priority[..2], &[Type::Folder, Type::Document]);
    assert_eq!(result_ranking(&prefs, true, true).type_priority.len(), 7);
    assert!(result_ranking(&prefs, false, true).type_priority.is_empty());
    assert!(result_ranking(&prefs, true, false).type_priority.is_empty());
}

#[cfg(test)]
#[path = "query_root_tests.rs"]
mod query_root_tests;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn full_query_dto_keeps_conditions_scope_and_sort() {
        let mut saved = SavedSearch {
            scope_id: "global".into(),
            ..Default::default()
        };
        saved.query.text = "report".into();
        saved.query.conditions.extensions = "pdf;txt".into();
        saved.query.conditions.size = ">1mb".into();
        saved.query.conditions.modified = "7days".into();
        saved.sort.column = fm_query::ordering::SortColumn::Modified;
        saved.sort.descending = true;
        let prepared = PreparedQuery::new(&saved, &SearchPreferences::default()).unwrap();
        assert_eq!(prepared.scope, SearchScope::Global);
        assert_eq!(prepared.snapshot.conditions.extensions, "pdf;txt");
        assert_eq!(prepared.snapshot.conditions.size, ">1mb");
        assert_eq!(prepared.snapshot.conditions.modified, "7days");
        assert_eq!(prepared.snapshot.sort, "modified");
        assert!(prepared.snapshot.descending);
        assert!(!prepared.neutral_directory(&saved));
    }
    #[test]
    fn installing_page_options_preserves_directory_and_unrelated_view_options() {
        let original = ViewOptions {
            query: Some("local".into()),
            query_offset: 256,
            filter: "visible".into(),
            grouping: fm_contracts::EntryGrouping::Mixed,
            ..Default::default()
        };
        let before = original.clone();
        let mut saved = SavedSearch {
            scope_id: "global".into(),
            ..Default::default()
        };
        saved.query.flags.match_case = true;
        saved.query.flags.match_path = true;
        saved.query.flags.extended = true;
        let prepared = PreparedQuery::new(&saved, &SearchPreferences::default()).unwrap();
        let page = prepared.page_options(&saved, &original);
        assert_eq!(original, before);
        assert_eq!(page.query.as_deref(), Some(""));
        assert!(page.search.is_some());
        assert!(page.query_case && page.query_path && page.query_extended);
        assert_eq!(page.query_offset, 0);
        assert_eq!(page.filter, original.filter);
        assert_eq!(page.grouping, original.grouping);
    }
    #[test]
    fn empty_global_remains_a_query_and_local_neutrality_is_explicit() {
        let mut saved = SavedSearch {
            scope_id: "global".into(),
            ..Default::default()
        };
        let prefs = SearchPreferences::default();
        assert!(
            !PreparedQuery::new(&saved, &prefs)
                .unwrap()
                .neutral_directory(&saved)
        );
        saved.scope_id = "directory".into();
        saved.directory = "E:\\fixture".into();
        assert!(
            PreparedQuery::new(&saved, &prefs)
                .unwrap()
                .neutral_directory(&saved)
        );
        saved.query.conditions.size = ">1mb".into();
        assert!(
            !PreparedQuery::new(&saved, &prefs)
                .unwrap()
                .neutral_directory(&saved)
        );
    }
    #[test]
    fn invalid_scope_category_and_unavailable_sort_are_rejected_before_tab_changes() {
        let prefs = SearchPreferences::default();
        assert!(PreparedQuery::new(&SavedSearch::default(), &prefs).is_err());
        let mut saved = SavedSearch {
            scope_id: "global".into(),
            ..Default::default()
        };
        saved.category_id = "removed".into();
        assert!(PreparedQuery::new(&saved, &prefs).is_err());
        saved.category_id = "All".into();
        saved.sort.column = fm_query::ordering::SortColumn::Priority;
        assert!(PreparedQuery::new(&saved, &prefs).is_err());
    }
    #[test]
    fn empty_local_tag_sort_keeps_directory_scope_and_uses_the_index() {
        let mut saved = SavedSearch {scope_id:"directory".into(),directory:"E:\\fixture".into(),category_id:"All".into(),..Default::default()};
        let mut prefs = SearchPreferences::default();
        saved.sort.column = fm_query::ordering::SortColumn::Tags;
        let prepared = PreparedQuery::new(&saved,&prefs).unwrap();
        assert_eq!(prepared.scope,SearchScope::Directory);
        assert!(!prepared.neutral_directory(&saved));
        saved.sort.column = fm_query::ordering::SortColumn::Name;
        prefs.ranking.secondary_sort = Some("tags".into());
        let prepared = PreparedQuery::new(&saved,&prefs).unwrap();
        assert_eq!(prepared.scope,SearchScope::Directory);
        assert!(!prepared.neutral_directory(&saved));
    }
}

#[cfg(test)]
mod ranking_adapter_tests {
    use super::*;
    #[test]
    fn both_search_hosts_receive_query_scoped_scores_and_disabled_snapshots_are_empty() {
        let mut prefs=SearchPreferences::default();prefs.set_smart_ranking_enabled(true).unwrap();
        let mut saved=SavedSearch {scope_id:"global".into(),..Default::default()};saved.query.text="QQ".into();
        let context=prefs.open_context(&saved.query).unwrap();
        prefs.record_successful_open(fm_query::ranking::SuccessfulSearchOpen {query_key:context.query_key,
            generation:context.generation,file:fm_contracts::FileId {volume:1,object:2}},100).unwrap();
        let prepared=PreparedQuery::new(&saved,&prefs).unwrap();assert_eq!(prepared.snapshot.usage.len(),1);
        saved.query.text="mail".into();assert!(PreparedQuery::new(&saved,&prefs).unwrap().snapshot.usage.is_empty());
        saved.query.text="QQ".into();prefs.set_smart_ranking_enabled(false).unwrap();
        let prepared=PreparedQuery::new(&saved,&prefs).unwrap();assert!(prepared.snapshot.usage.is_empty());
        assert!(!prepared.snapshot.ranking.smart_enabled);
    }
}

/// Rehydrate only the accepted query DTO; the result owner/session is always new.
pub(super) fn restored_search(saved:&fm_settings::SavedTab)->Result<SavedSearch,String> {
    if saved.page_kind!=fm_settings::SavedPageKind::Search {return Err("Saved tab is not a search page".into());}
    let options=&saved.options;let detail=options.search.as_ref().ok_or("Saved search page has no query snapshot")?;detail.validate()?;
    let search=SavedSearch {
        query:fm_query::conditions::SearchQuery {text:options.query.clone().ok_or("Saved search page has no query")?,
            flags:fm_query::syntax::Flags {match_case:options.query_case,match_path:options.query_path,regex:options.query_regex,extended:options.query_extended},
            conditions:Conditions {folder:detail.conditions.folder.clone(),extensions:detail.conditions.extensions.clone(),size:detail.conditions.size.clone(),modified:detail.conditions.modified.clone()}},
        category_id:detail.category.id.clone(),sort:fm_query::ordering::SearchSort {column:fm_query::ordering::SortColumn::from_id(&detail.sort).ok_or("Unsupported saved search sort")?,descending:detail.descending},
        scope_id:match saved.scope {SearchScope::Directory=>"directory",SearchScope::Subtree=>"subtree",SearchScope::Global=>"global"}.into(),
        directory:saved.directory.path.to_string_lossy().into_owned(),
    };search.validate_stored()?;Ok(search)
}

#[cfg(test)]
mod restored_page_contract_tests {
    use super::*;
    #[test]
    fn restored_page_keeps_captured_scope_query_conditions_and_sort() {
        for scope in [SearchScope::Directory,SearchScope::Subtree,SearchScope::Global] {
            let mut saved=fm_settings::SavedTab::from_point(fm_settings::NavigationPoint {
                directory:fm_contracts::SavedRoot {id:Some(fm_contracts::FileId {volume:1,object:2}),path:std::path::PathBuf::from(r"C:\owned")},
                options:ViewOptions {query:Some("report".into()),query_case:true,query_path:true,search:Some(SearchSnapshot {sort:"tags".into(),descending:true,conditions:SearchConditionsSnapshot {extensions:"txt".into(),..Default::default()},..Default::default()}),..Default::default()},
                scope,depth:1,recursive:Some(false),sleeping:false,view:None,unavailable:None});
            saved.page_kind=fm_settings::SavedPageKind::Search;
            let restored=restored_search(&saved).unwrap();assert_eq!(restored.query.text,"report");assert!(restored.query.flags.match_case&&restored.query.flags.match_path);
            assert_eq!(restored.query.conditions.extensions,"txt");assert_eq!(restored.sort.column,fm_query::ordering::SortColumn::Tags);assert!(restored.sort.descending);
            assert_eq!(restored.scope_id,match scope {SearchScope::Directory=>"directory",SearchScope::Subtree=>"subtree",SearchScope::Global=>"global"});
            saved.page_kind=fm_settings::SavedPageKind::Directory;assert!(restored_search(&saved).is_err());
        }
    }
}

#[cfg(test)]
mod new_page_preflight_tests {
 use super::*;
 #[test]
 fn actual_prepared_search_record_keeps_all_scopes_conditions_and_full_snapshot_budget(){
  for scope in ["directory","subtree","global"] {
   let prefs=fm_settings::Preferences::default();let path=std::env::temp_dir().join("owned-search-preflight");
   let mut search=SavedSearch {scope_id:scope.into(),directory:path.to_string_lossy().into_owned(),..Default::default()};
   search.query.text="report".into();search.query.conditions.extensions="txt;pdf".into();
   search.query.conditions.size=">1mb".into();search.query.flags.match_case=true;
   let prepared=PreparedQuery::new(&search,&prefs.search).unwrap();
   let record=prepared.new_page_record(&search,path.clone(),&prefs);
   assert_eq!(record.options.query.as_deref(),Some("report"));assert!(record.options.query_case);
   assert_eq!(record.options.search.as_ref(),Some(&prepared.snapshot));assert_eq!(record.scope,prepared.scope);
   assert_eq!(record.directory.path,path);assert!(record.directory.id.is_none());assert!(record.unavailable.is_some());
   let mut snapshot=fm_settings::Snapshot {schema:fm_settings::SCHEMA,revision:1,preferences:prefs};
   snapshot.preferences.navigation.tabs=vec![record.clone()];
   assert!(fm_settings::validate_snapshot_bytes(&snapshot).is_ok());
   snapshot.preferences.navigation.tabs[0].options.search=None;
   assert!(fm_settings::validate_snapshot_bytes(&snapshot).is_err());
   snapshot.preferences.navigation.tabs[0]=record;
   snapshot.preferences.extensions.insert("retained".into(),serde_json::json!("x".repeat(fm_settings::LIMIT as usize)));
   assert!(fm_settings::validate_snapshot_bytes(&snapshot).is_err());
  }
 }
}
