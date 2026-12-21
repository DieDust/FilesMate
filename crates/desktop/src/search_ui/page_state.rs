//! Search-page routing and read-only actor projection. No query engine, row cache or tab manager.
use fm_contracts::{LoadState, MAX_PAGE, Ticket, ViewSummary};
use fm_query::suggestions::SavedSearch;
use std::ops::Range;

/// A captured accepted result, including the query generation paired with its rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResultIdentity {
    pub ticket: Ticket,
    pub revision: u64,
    pub query_generation: u64,
}
impl ResultIdentity {
    pub fn from_view(view: &ViewSummary) -> Self {
        Self {
            ticket: view.ticket,
            revision: view.revision,
            query_generation: view.query_generation,
        }
    }
    pub fn matches(self, view: &ViewSummary, query_generation: u64) -> bool {
        self == Self::from_view(view) && self.query_generation == query_generation
    }
}

#[derive(Clone, Debug)]
pub enum PageOpenRequest {
    /// Home/sidebar focus an existing global page without replacing its current query.
    Global { directory: String },
    /// A deliberately submitted full query, e.g. the global choice from a local editor.
    Query(SavedSearch),
    /// Quick More carries the accepted query and its captured actor identity.
    Results {
        source: ResultIdentity,
        search: SavedSearch,
    },
}
/// Created only by a SearchPage; directory labels cannot become candidates accidentally.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageCandidate {
    session: u64,
    draft: SavedSearch,
    accepted: Option<SavedSearch>,
}
impl PageCandidate {
    pub(super) fn new(session: u64, draft: SavedSearch, accepted: Option<SavedSearch>) -> Self {
        Self {
            session,
            draft,
            accepted,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PageOpenPlan {
    Focus { session: u64 },
    Create { search: SavedSearch, submit: bool },
}
/// Order candidates active-first. This returns an intention and never changes an existing page.
/// The host must validate Results.source against its live view before calling this function.
pub fn plan_page_open(
    request: &PageOpenRequest,
    candidates: &[PageCandidate],
) -> Result<PageOpenPlan, String> {
    let (search, submit) = match request {
        PageOpenRequest::Global { directory } => {
            if let Some(page) = candidates.iter().find(|p| p.draft.scope_id == "global") {
                return Ok(PageOpenPlan::Focus {
                    session: page.session,
                });
            }
            (
                SavedSearch {
                    scope_id: "global".into(),
                    directory: directory.clone(),
                    ..Default::default()
                },
                false,
            )
        }
        PageOpenRequest::Query(search) | PageOpenRequest::Results { search, .. } => {
            search.validate()?;
            if let Some(page) = candidates
                .iter()
                .find(|p| p.accepted.as_ref() == Some(search) && &p.draft == search)
            {
                return Ok(PageOpenPlan::Focus {
                    session: page.session,
                });
            }
            (search.clone(), true)
        }
    };
    search.validate()?;
    Ok(PageOpenPlan::Create { search, submit })
}

/// All paging, selection and result fields remain in the existing host Tab and actor.
/// In particular, offset is the accepted Tab.offset, not a pending request's query_offset.
#[derive(Clone, Copy)]
pub struct PageStatus<'a> {
    pub session: u64,
    pub query_generation: u64,
    pub ticket: Option<Ticket>,
    pub state: &'a LoadState,
    pub view: Option<&'a ViewSummary>,
    pub offset: usize,
}
impl<'a> PageStatus<'a> {
    pub fn bound_view(self, owner: u64) -> Option<&'a ViewSummary> {
        self.view.filter(|v| {
            self.session == owner
                && v.ticket.session == owner
                && Some(v.ticket) == self.ticket
                && v.query_generation == self.query_generation
        })
    }
    pub fn range(self, owner: u64) -> Option<Range<usize>> {
        let view = self.bound_view(owner)?;
        let start = self.offset.min(view.total);
        Some(start..start.saturating_add(view.rows).min(view.total))
    }
    /// A blank page while refreshing, or an offset past the last row, is not a failed match.
    pub(crate) fn no_matches(self, owner: u64) -> bool {
        matches!(self.state, LoadState::Empty | LoadState::Complete)
            && self.bound_view(owner).is_some_and(|v| {
                v.total == 0 && v.rows == 0 && matches!(v.state, LoadState::Empty | LoadState::Complete)
            })
    }
    /// Partial coverage permits widening this exact query, never claiming a complete miss.
    pub(crate) fn partial_empty(self, owner: u64) -> bool {
        self.offset == 0 && matches!(self.state, LoadState::Partial(_))
            && self.bound_view(owner).is_some_and(|v| {
                v.total == 0 && v.rows == 0 && matches!(v.state, LoadState::Partial(_))
            })
    }
    pub fn has_rows(self, owner: u64) -> bool {
        self.range(owner).is_some_and(|r| !r.is_empty())
    }
    pub fn can_reuse(self, owner: u64, identity: ResultIdentity) -> bool {
        matches!(
            self.state,
            LoadState::Complete | LoadState::Empty | LoadState::Partial(_)
        ) && self
            .bound_view(owner)
            .is_some_and(|view| identity.matches(view, self.query_generation))
    }
    pub fn page_offsets(self, owner: u64) -> (Option<usize>, Option<usize>) {
        let Some(view) = self.bound_view(owner) else {
            return (None, None);
        };
        if matches!(
            self.state,
            LoadState::Loading | LoadState::Unknown | LoadState::Cancelled | LoadState::Failed(_)
        ) || view.total == 0
        {
            return (None, None);
        }
        if self.offset == 0 && view.rows == view.total {
            return (None, None);
        }
        // An index refresh can shrink the result set below the retained window.
        let last_offset = (view.total - 1) / MAX_PAGE * MAX_PAGE;
        let previous =
            (self.offset > 0).then(|| self.offset.saturating_sub(MAX_PAGE).min(last_offset));
        let next = self
            .offset
            .checked_add(MAX_PAGE)
            .filter(|offset| *offset < view.total);
        (previous, next)
    }
    /// An idle editor shows its hint instead of the state of an earlier query.
    /// The actor's progress and terminal states remain available during a query.
    pub fn surface_caption(self,owner:u64,idle:bool)->String {
        if idle && self.session==owner {
            fm_settings::localization::tr("输入关键词或设置筛选条件开始搜索").into()
        } else {self.caption(owner)}
    }
    pub fn caption(self, owner: u64) -> String {
        if self.session != owner {
            return fm_settings::localization::tr("搜索页面暂不可用，请重试").into();
        }
        let counts = self.bound_view(owner).map(|view| {
            let range = self.range(owner).unwrap();
            if range.is_empty() {
                fm_settings::localization::format("{} 个结果", &[("0", format!("{}", view.total))])
            } else {
                fm_settings::localization::format("{} 个结果 · 第 {}–{} 个 · 已选择 {}", &[("0", format!("{}", view.total)), ("1", format!("{}", range.start + 1)), ("2", format!("{}", range.end)), ("3", format!("{}", view.selected))])
            }
        });
        let message = match self.state {
            LoadState::Loading => Some(fm_settings::localization::tr("正在搜索…").to_owned()),
            LoadState::Cancelled => Some(fm_settings::localization::tr("搜索已停止").to_owned()),
            LoadState::Failed(error) => Some(fm_settings::localization::format("搜索失败：{error}", &[("error", fm_settings::localization::render(&fm_settings::localization::index_text(error)))])),
            LoadState::Partial(reason) => Some(fm_settings::localization::format("部分结果可用：{reason}", &[("reason", fm_settings::localization::render(&fm_settings::localization::index_text(reason)))])),
            LoadState::Unknown if self.view.is_none() => {
                Some(fm_settings::localization::tr("输入关键词或设置筛选条件开始搜索").to_owned())
            }
            _ if self.bound_view(owner).is_none() => Some(fm_settings::localization::tr("正在准备结果…").to_owned()),
            _ if self.bound_view(owner).is_some_and(|v| v.total == 0) => {
                Some(fm_settings::localization::tr("未找到结果，试试其他关键词或减少筛选条件").to_owned())
            }
            _ => None,
        };
        match (counts, message) {
            (Some(counts), Some(message)) => format!("{counts} · {message}"),
            (Some(counts), None) => counts,
            (None, Some(message)) => message,
            (None, None) => fm_settings::localization::tr("正在准备结果…").into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_contracts::{Lane, RowId};
    fn search(text: &str) -> SavedSearch {
        SavedSearch {
            scope_id: "global".into(),
            query: fm_query::conditions::SearchQuery {
                text: text.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
    fn view(session: u64) -> ViewSummary {
        ViewSummary {
            cache_epoch: 0, selection_revision: 0, memory_revision: 0, cached_rows: Vec::new(),
            metadata: Default::default(),
            selection_size: Default::default(),
            ticket: Ticket {
                session,
                lane: Lane::Directory,
                generation: 3,
            },
            revision: 4,
            query_generation: 2,
            root: RowId(0),
            root_file: None,
            rows: 25,
            total: 75,
            selected: 1,
            state: LoadState::Complete,
            issues: 0,
            unknown: 0,
            anchor_index: 0,
            preview_changed: false,
            primary: None,
            primary_index: None,
        }
    }
    #[test]
    fn global_entry_focuses_page_without_replacing_query_filters_or_sort() {
        let mut saved = search("existing");
        saved.query.conditions.size = ">1mb".into();
        saved.sort.descending = true;
        let pages = vec![PageCandidate::new(9, saved.clone(), Some(saved))];
        let before = pages.clone();
        assert_eq!(
            plan_page_open(
                &PageOpenRequest::Global {
                    directory: "E:\\other".into()
                },
                &pages
            )
            .unwrap(),
            PageOpenPlan::Focus { session: 9 }
        );
        assert_eq!(pages, before);
    }
    #[test]
    fn more_creates_page_instead_of_overwriting_an_edited_or_different_query() {
        let accepted = search("report");
        let pages = vec![
            PageCandidate::new(8, search("report draft"), Some(accepted.clone())),
            PageCandidate::new(9, search("different"), Some(search("different"))),
        ];
        let before = pages.clone();
        let request = PageOpenRequest::Results {
            source: ResultIdentity::from_view(&view(100)),
            search: accepted.clone(),
        };
        assert_eq!(
            plan_page_open(&request, &pages).unwrap(),
            PageOpenPlan::Create {
                search: accepted,
                submit: true
            }
        );
        assert_eq!(pages, before);
    }
    #[test]
    fn identical_accepted_page_is_focused_without_requerying_or_resetting_pagination() {
        let saved = search("report");
        let pages = vec![PageCandidate::new(9, saved.clone(), Some(saved.clone()))];
        assert_eq!(
            plan_page_open(&PageOpenRequest::Query(saved), &pages).unwrap(),
            PageOpenPlan::Focus { session: 9 }
        );
        let rows = view(9);
        let status = PageStatus {
            session: 9,
            query_generation: 2,
            ticket: Some(rows.ticket),
            state: &LoadState::Complete,
            view: Some(&rows),
            offset: 25,
        };
        assert_eq!(status.range(9), Some(25..50));
    }
    #[test]
    fn new_global_page_waits_for_input_and_invalid_seed_is_rejected() {
        let PageOpenPlan::Create {
            search: saved,
            submit,
        } = plan_page_open(
            &PageOpenRequest::Global {
                directory: String::new(),
            },
            &[],
        )
        .unwrap()
        else {
            panic!("expected new page")
        };
        assert_eq!(saved.scope_id, "global");
        assert!(!submit);
        assert!(plan_page_open(&PageOpenRequest::Query(SavedSearch::default()), &[]).is_err());
    }
    #[test]
    fn stale_session_revision_and_query_generation_cannot_supply_result_identity() {
        let rows = view(9);
        let identity = ResultIdentity::from_view(&rows);
        assert!(identity.matches(&rows, 2));
        assert!(!identity.matches(&rows, 3));
        let mut replaced = rows.clone();
        replaced.revision += 1;
        assert!(!identity.matches(&replaced, 2));
        replaced = view(10);
        assert!(!identity.matches(&replaced, 2));
        let status = PageStatus {
            session: 9,
            query_generation: 3,
            ticket: Some(rows.ticket),
            state: &LoadState::Loading,
            view: Some(&rows),
            offset: 25,
        };
        assert!(status.bound_view(9).is_none());
        assert!(status.range(9).is_none());
        assert_eq!(status.caption(9), "正在搜索…");
        assert!(!status.has_rows(10));
        let refreshed = PageStatus {
            query_generation: 2,
            ticket: Some(Ticket {
                generation: rows.ticket.generation + 1,
                ..rows.ticket
            }),
            ..status
        };
        assert!(refreshed.bound_view(9).is_none());
        assert!(!refreshed.has_rows(9));
    }
    #[test]
    fn pagination_routes_are_bound_to_current_actor_and_keep_window_offsets_separate() {
        let mut rows = view(9);
        rows.rows = MAX_PAGE;
        rows.total = MAX_PAGE * 3;
        let status = PageStatus {
            session: 9,
            query_generation: 2,
            ticket: Some(rows.ticket),
            state: &LoadState::Complete,
            view: Some(&rows),
            offset: MAX_PAGE,
        };
        assert_eq!(status.page_offsets(9), (Some(0), Some(MAX_PAGE * 2)));
        assert!(status.can_reuse(9, ResultIdentity::from_view(&rows)));
        assert_eq!(status.page_offsets(10), (None, None));
        let loading = PageStatus {
            state: &LoadState::Loading,
            ..status
        };
        assert_eq!(loading.page_offsets(9), (None, None));
        assert!(!loading.can_reuse(9, ResultIdentity::from_view(&rows)));
        let last = PageStatus {
            offset: MAX_PAGE * 2,
            ..status
        };
        assert_eq!(last.page_offsets(9), (Some(MAX_PAGE), None));
        let mut shrunken_rows = rows.clone();
        shrunken_rows.total = 1;
        shrunken_rows.rows = 0;
        let shrunken = PageStatus {
            view: Some(&shrunken_rows),
            offset: MAX_PAGE * 2,
            ..status
        };
        assert_eq!(shrunken.page_offsets(9), (Some(0), None));
    }
    #[test]
    fn paging_count_is_bounded_by_actor_total_without_a_quick_fifty_limit() {
        let mut rows = view(9);
        rows.rows = 100;
        let status = PageStatus {
            session: 9,
            query_generation: 2,
            ticket: Some(rows.ticket),
            state: &LoadState::Complete,
            view: Some(&rows),
            offset: 50,
        };
        assert_eq!(status.range(9), Some(50..75));
        assert!(status.caption(9).contains("第 51–75 个"));
        let mut empty_rows = rows.clone();
        empty_rows.total = 0;
        let empty = PageStatus {
            view: Some(&empty_rows),
            ..status
        };
        assert_eq!(empty.range(9), Some(0..0));
        assert!(!empty.has_rows(9));
        assert!(empty.caption(9).contains("未找到结果"));
    }
    #[test]
    fn only_the_accepted_complete_query_can_show_no_matches() {
        let mut rows = view(9);
        rows.total = 0;
        rows.rows = 0;
        rows.state = LoadState::Empty;
        let status = PageStatus {
            session: 9, query_generation: 2, ticket: Some(rows.ticket),
            state: &LoadState::Empty, view: Some(&rows), offset: 0,
        };
        assert!(status.no_matches(9));
        assert!(!status.no_matches(10));
        assert!(!PageStatus { query_generation: 3, ..status }.no_matches(9));
        assert!(!PageStatus { ticket: None, ..status }.no_matches(9));
        for state in [LoadState::Unknown, LoadState::Loading, LoadState::Cancelled,
                      LoadState::Failed("error".into()), LoadState::Partial("partial".into())] {
            assert!(!PageStatus { state: &state, ..status }.no_matches(9));
            let partial = ViewSummary { state, ..rows.clone() };
            assert!(!PageStatus { view: Some(&partial), ..status }.no_matches(9));
        }
        let past = ViewSummary { total: 1, ..rows.clone() };
        assert!(!PageStatus { view: Some(&past), offset: 100, ..status }.no_matches(9));
    }
    #[test]
    fn partial_empty_recovery_requires_the_live_empty_projection() {
        let mut rows = view(9);
        rows.rows = 0;
        rows.total = 0;
        rows.state = LoadState::Partial("read issues".into());
        let status = PageStatus {
            session: 9, query_generation: 2, ticket: Some(rows.ticket),
            state: &rows.state, view: Some(&rows), offset: 0,
        };
        assert!(status.partial_empty(9));
        assert!(!status.no_matches(9));
        assert!(!status.partial_empty(10));
        assert!(!PageStatus { query_generation: 3, ..status }.partial_empty(9));
        assert!(!PageStatus { ticket: None, ..status }.partial_empty(9));
        assert!(!PageStatus { offset: 100, ..status }.partial_empty(9));
        for state in [LoadState::Loading, LoadState::Cancelled, LoadState::Complete,
                      LoadState::Failed("read".into()), LoadState::Unknown] {
            assert!(!PageStatus { state: &state, ..status }.partial_empty(9));
            let changed = ViewSummary { state, ..rows.clone() };
            assert!(!PageStatus { view: Some(&changed), ..status }.partial_empty(9));
        }
        for (total, count) in [(1, 1), (1, 0), (0, 1)] {
            let changed = ViewSummary { total, rows: count, ..rows.clone() };
            assert!(!PageStatus { view: Some(&changed), ..status }.partial_empty(9));
        }
    }
    #[test]
    fn idle_surface_is_instruction_not_a_successful_empty_search() {
        let rows=view(9);
        let status=PageStatus{session:9,query_generation:2,ticket:Some(rows.ticket),state:&LoadState::Complete,view:Some(&rows),offset:0};
        let hint=status.surface_caption(9,true);
        assert_eq!(hint,"输入关键词或设置筛选条件开始搜索");
        assert!(!hint.contains("75"));
        assert!(status.surface_caption(9,false).contains("75"));
        assert_eq!(status.surface_caption(10,true),"搜索页面暂不可用，请重试");
    }
    #[test]
    fn active_query_keeps_real_loading_failure_partial_and_cancel_visible() {
        for (state,expected) in [(LoadState::Loading,"正在搜索"),(LoadState::Failed("owned-test-error".into()),"owned-test-error"),(LoadState::Partial("owned-test-incomplete".into()),"owned-test-incomplete"),(LoadState::Cancelled,"搜索已停止")] {
            let status=PageStatus{session:9,query_generation:2,ticket:None,state:&state,view:None,offset:0};
            assert_eq!(status.surface_caption(9,true),"输入关键词或设置筛选条件开始搜索");
            assert!(status.surface_caption(9,false).contains(expected));
            assert!(!status.surface_caption(9,false).contains("全盘已完成"));
        }
    }
    #[test]
    fn stale_query_rows_do_not_inflate_current_search_status() {
        let rows=view(9);let status=PageStatus{session:9,query_generation:3,ticket:Some(rows.ticket),state:&LoadState::Loading,view:Some(&rows),offset:0};
        assert_eq!(status.surface_caption(9,false),"正在搜索…");
        assert!(!status.has_rows(9));
    }

}
