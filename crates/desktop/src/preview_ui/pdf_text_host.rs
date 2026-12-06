//! Shared admission and UI for actual native PDF text/outline and document search.
//! Page/outline metadata and explicit full-document queries use separate cancellable
//! sessions. One bounded page, outline and search result are retained. No decoder,
//! filesystem, timer or
//! background thread is created here. Owners charge metadata with raster/base
//! data in their shared ledger, and gate deferred callbacks by document epoch.
use super::{body_style, markdown_view::colors};
use fm_application::{
    PdfContent, PdfContentOperation as Operation, Runtime, Session,
    preview_model::pdf_text as model,
};
use fm_contracts::{Cancel, Lane, LocatedFile, ThemeSnapshot, Ticket};
use gpui::{prelude::*, *};
use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
    mem::size_of,
    ops::Range,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, Weak},
};

const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_FAILURES: usize = 128;
// Conservative allowance for failure bookkeeping and the live selection overlay.
const UI_RESERVE: usize =
    MAX_FAILURES * 64 + model::MAX_SELECTION_RECTANGLES * size_of::<model::Rect>() + 16 * 1024;
pub(crate) type OnAction = Rc<dyn Fn(Action, &mut Window, &mut App)>;
#[derive(Clone, Copy, Debug)]
pub(crate) enum Action {
    ShowPage,
    ToggleSearch,
    ToggleText,
    ToggleOutline,
    ToggleNavigation,
    ShowThumbnails,
    ShowOutline,
    Find,
    PreviousHit,
    NextHit,
    JumpHit(usize),
    SelectAll,
    CopySelection,
    SelectionEnd,
    Start {
        document: model::Identity,
        page: u32,
        byte: u32,
    },
    Extend {
        document: model::Identity,
        page: u32,
        byte: u32,
    },
    Outline {
        document: model::Identity,
        id: u32,
    },
    Move {
        forward: bool,
        extend: bool,
    },
    Boundary {
        end: bool,
        extend: bool,
    },
}
#[derive(Debug)]
pub(crate) enum Schedule {
    Idle,
    Pending,
    Unbound,
    Started {
        ticket: Ticket,
        operation: Operation,
    },
    Failed {
        error: String,
    },
}
#[derive(Clone, Copy, Debug)]
pub(crate) struct Acceptance {
    pub matched: bool,
    pub accepted: bool,
    pub budget_rejected: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SearchStatus {
    Idle,
    Queued,
    Searching,
    Complete,
    Partial,
    Limited,
    Cancelled,
    Failed,
    Budget,
    Invalid,
}
struct SearchPending {
    ticket: Ticket,
    query: model::Query,
    cancel: Cancel,
}
struct Binding {
    file: LocatedFile,
    revision: u64,
}
struct Pending {
    ticket: Ticket,
    operation: Operation,
    cancel: Cancel,
}
pub(crate) struct Controller {
    binding: Option<Binding>,
    session: Session,
    pending: Option<Pending>,
    search_session: Session,
    search_pending: Option<SearchPending>,
    search_queued: bool,
    search_state: SearchStatus,
    document_search: Option<Arc<model::DocumentSearch>>,
    search_error: Option<String>,
    pending_jump: Option<u32>,
    current: Option<u32>,
    attempted: Option<u32>,
    outline_attempted: bool,
    failures: BTreeSet<u32>,
    paused: bool,
    page: Option<Arc<model::PageText>>,
    outline: Option<Arc<model::Outline>>,
    query: Option<model::Query>,
    search: Option<Arc<model::SearchPage>>,
    active_hit: usize,
    selection: Option<model::Selection>,
    dragging: bool,
    text_open: bool,
    pub(crate) navigation: super::pdf_navigation::State,
    outline_follow: Cell<Option<u32>>,
    search_open: bool,
    error: Option<String>,
    budget_error: bool,
    query_invalid: bool,
    palette: Cell<(u32, u32)>,
    text_scroll: ScrollHandle,
    outline_scroll: ScrollHandle,
}
impl Controller {
    pub fn new(session_id: u64) -> Self {
        Self {
            binding: None,
            session: Session::new(session_id, PathBuf::new()),
            pending: None,
            search_session: Session::new(crate::next(), PathBuf::new()),
            search_pending: None,
            search_queued: false,
            search_state: SearchStatus::Idle,
            document_search: None,
            search_error: None,
            pending_jump: None,
            current: None,
            attempted: None,
            outline_attempted: false,
            failures: BTreeSet::new(),
            paused: false,
            page: None,
            outline: None,
            query: None,
            search: None,
            active_hit: 0,
            selection: None,
            dragging: false,
            text_open: false,
            navigation: Default::default(),
            outline_follow: Cell::new(None),
            search_open: false,
            error: None,
            budget_error: false,
            query_invalid: false,
            palette: Cell::new((0x4488cc, 0xc9ddf4)),
            text_scroll: ScrollHandle::new(),
            outline_scroll: ScrollHandle::new(),
        }
    }
    pub fn bind(&mut self, file: &LocatedFile, revision: u64, cx: &mut App) -> bool {
        if self
            .binding
            .as_ref()
            .is_some_and(|b| b.file == *file && b.revision == revision)
        {
            return false;
        }
        self.reset(cx);
        self.binding = Some(Binding {
            file: file.clone(),
            revision,
        });
        true
    }
    pub fn reset(&mut self, _cx: &mut App) {
        self.cancel();
        self.binding = None;
        self.current = None;
        self.attempted = None;
        self.outline_attempted = false;
        self.failures.clear();
        self.paused = false;
        self.page = None;
        self.outline = None;
        self.query = None;
        self.search = None;
        self.document_search = None;
        self.search_error = None;
        self.search_queued = false;
        self.search_state = SearchStatus::Idle;
        self.pending_jump = None;
        self.selection = None;
        self.active_hit = 0;
        self.error = None;
        self.budget_error = false;
        self.query_invalid = false;
        self.text_open = false;
        self.navigation = Default::default();
        self.outline_follow.set(None);
        self.search_open = false;
        self.text_scroll = ScrollHandle::new();
        self.outline_scroll = ScrollHandle::new();
    }
    fn cancel_metadata(&mut self) {
        if let Some(p) = self.pending.take() {
            p.cancel.cancel();
            if p.operation == Operation::Outline {
                self.outline_attempted = false;
            }
        }
        self.session.cancel(Lane::Preview);
        self.attempted = None;
        self.dragging = false;
    }
    pub fn cancel_metadata_pending(&mut self) {
        self.cancel_metadata();
    }
    pub fn cancel_search(&mut self) {
        let active = self.search_queued || self.search_pending.is_some();
        if let Some(pending) = self.search_pending.take() {
            pending.cancel.cancel();
        }
        self.search_session.cancel(Lane::Preview);
        self.search_queued = false;
        self.pending_jump = None;
        if active {
            self.search_state = SearchStatus::Cancelled;
        }
    }
    pub fn cancel(&mut self) {
        self.cancel_metadata();
        self.cancel_search();
    }
    pub fn busy(&self) -> bool {
        self.pending.is_some() || self.search_busy()
    }
    pub fn pending(&self) -> Option<(Ticket, Operation)> {
        self.pending
            .as_ref()
            .map(|p| (p.ticket, p.operation.clone()))
            .or_else(|| {
                self.search_pending.as_ref().map(|p| {
                    (
                        p.ticket,
                        Operation::Find {
                            query: p.query.clone(),
                        },
                    )
                })
            })
    }
    pub fn search_expanded(&self) -> bool {
        self.search_open
    }
    pub fn search_busy(&self) -> bool {
        self.search_queued || self.search_pending.is_some()
    }
    pub fn search_status(&self) -> SearchStatus {
        self.search_state
    }
    pub fn search_finished(&self) -> bool {
        matches!(
            self.search_state,
            SearchStatus::Complete | SearchStatus::Partial | SearchStatus::Limited
        ) && self.active_document_search().is_some()
    }
    pub fn search_query(&self) -> Option<&str> {
        self.query.as_ref().map(|q| q.text.as_str())
    }
    pub fn search_progress(&self) -> Option<(u32, u32)> {
        self.active_document_search()
            .map(|s| (s.scanned_pages, s.pages))
    }
    pub fn search_hit_count(&self) -> usize {
        self.active_document_search().map_or(0, |s| s.hits.len())
    }
    pub fn search_result(&self) -> Option<&model::DocumentSearch> {
        self.active_document_search()
    }
    pub fn active_hit_snippet(&self) -> Option<&str> {
        self.active_document_search()
            .and_then(|s| s.hits.get(self.active_hit))
            .map(|hit| hit.snippet.as_str())
    }
    pub fn take_pending_jump(&mut self) -> Option<u32> {
        self.pending_jump.take()
    }
    pub fn search_status_key(&self) -> Option<&'static str> {
        Some(match self.search_state {
            SearchStatus::Idle => return None,
            SearchStatus::Queued | SearchStatus::Searching => "preview.pdf.search.searching",
            SearchStatus::Complete if self.search_hit_count() == 0 => {
                "preview.pdf.search.no_matches"
            }
            SearchStatus::Complete => "preview.pdf.search.complete",
            SearchStatus::Partial => "preview.pdf.search.partial",
            SearchStatus::Limited => "preview.pdf.search.limited",
            SearchStatus::Cancelled => "preview.pdf.search.cancelled",
            SearchStatus::Failed => "preview.pdf.search.failed",
            SearchStatus::Budget => "preview.pdf.search.budget",
            SearchStatus::Invalid => "preview.pdf.search.query_invalid",
        })
    }
    fn active_document_search(&self) -> Option<&model::DocumentSearch> {
        self.document_search.as_deref().filter(|result| {
            self.query.as_ref() == Some(&result.query)
                && Some(result.document) == self.identity()
                && matches!(
                    self.search_state,
                    SearchStatus::Complete | SearchStatus::Partial | SearchStatus::Limited
                )
        })
    }
    pub fn text_enabled(&self) -> bool {
        self.text_open
    }
    pub fn active_hit_index(&self) -> usize {
        if self.search_hit_count() > 0 {
            self.active_hit + 1
        } else {
            0
        }
    }
    pub fn outline_enabled(&self) -> bool { self.navigation.outline() }
    pub fn set_outline(&mut self, enabled: bool) {
        if enabled {self.navigation.choose(super::pdf_navigation::Mode::Outline);self.text_open=false;}
        else {self.navigation.close_outline();}
    }
    pub fn set_outline_enabled(&mut self, enabled: bool) { self.set_outline(enabled); }
    pub fn page(&self) -> Option<&model::PageText> {
        self.page
            .as_deref()
            .filter(|p| Some(p.page) == self.current)
    }
    pub fn outline(&self) -> Option<&model::Outline> {
        self.outline.as_deref()
    }
    pub fn search(&self) -> Option<&model::SearchPage> {
        self.search
            .as_deref()
            .filter(|s| Some(s.page) == self.current)
    }
    pub fn retention_bytes(&self) -> usize {
        self.metadata_cost(
            self.page.as_deref(),
            self.outline.as_deref(),
            self.query.as_ref(),
            self.search.as_deref(),
            self.error.as_ref(),
        )
    }
    fn metadata_cost(
        &self,
        page: Option<&model::PageText>,
        outline: Option<&model::Outline>,
        query: Option<&model::Query>,
        search: Option<&model::SearchPage>,
        error: Option<&String>,
    ) -> usize {
        with_document_cost(
            cost(page, outline, query, search, error),
            self.document_search.as_deref(),
            if self.search_queued {
                query
            } else {
                self.search_pending.as_ref().map(|p| &p.query)
            },
            self.search_error.as_ref(),
        )
    }
    fn identity(&self) -> Option<model::Identity> {
        self.binding.as_ref().map(|b| model::Identity {
            volume: b.file.id.volume,
            object: b.file.id.object,
            revision: b.revision,
        })
    }
    fn search_matches(&self, ticket: Ticket) -> bool {
        self.binding.is_some()
            && self.search_pending.as_ref().is_some_and(|pending| {
                pending.ticket == ticket
                    && ticket.lane == Lane::Preview
                    && self.search_session.accepts(ticket)
                    && !pending.cancel.is_cancelled()
                    && self.query.as_ref() == Some(&pending.query)
            })
    }
    pub fn matches(&self, ticket: Ticket) -> bool {
        self.search_matches(ticket)
            || (self.binding.is_some()
                && self.pending.as_ref().is_some_and(|p| {
                    p.ticket == ticket
                        && ticket.lane == Lane::Preview
                        && self.session.accepts(ticket)
                        && !p.cancel.is_cancelled()
                }))
    }
    fn failed(&mut self, operation: Operation) {
        if let Operation::Page(page) = operation {
            if self.failures.len() < MAX_FAILURES {
                self.failures.insert(page);
            } else {
                self.paused = true;
            }
        }
    }
    /// Explicit refresh only. Routine paints/navigation do not retry failed work.
    pub fn retry(&mut self) {
        if let Some(page) = self.current {
            self.failures.remove(&page);
        }
        self.paused = false;
        self.attempted = None;
        self.outline_attempted = false;
    }
    pub fn schedule(&mut self, runtime: &Runtime, current_page: u32) -> Schedule {
        if self.current != Some(current_page) {
            if self
                .pending
                .as_ref()
                .is_some_and(|p| matches!(p.operation,Operation::Page(page) if page!=current_page))
            {
                self.cancel_metadata();
            }
            self.current = Some(current_page);
            self.attempted = None;
            self.selection = None;
            self.dragging = false;
            self.select_hit();
        }
        if self.search_queued {
            return self.schedule_search(runtime);
        }
        let Some(binding) = &self.binding else {
            return Schedule::Unbound;
        };
        if self.pending.is_some() {
            return Schedule::Pending;
        }
        if current_page >= model::MAX_PAGES {
            return Schedule::Idle;
        }
        let operation = if self.page().is_none()
            && self.attempted != Some(current_page)
            && !self.failures.contains(&current_page)
            && !self.paused
        {
            self.attempted = Some(current_page);
            Operation::Page(current_page)
        } else if self.outline_enabled() && self.outline.is_none() && !self.outline_attempted {
            self.outline_attempted = true;
            Operation::Outline
        } else {
            return Schedule::Idle;
        };
        let file = binding.file.clone();
        let revision = binding.revision;
        let (ticket, cancel) = self.session.begin(Lane::Preview);
        self.pending = Some(Pending {
            ticket,
            operation: operation.clone(),
            cancel: cancel.clone(),
        });
        if let Err(error) = runtime.pdf_content(file, revision, ticket, cancel, operation.clone()) {
            self.pending.take().unwrap().cancel.cancel();
            self.session.cancel(Lane::Preview);
            self.failed(operation.clone());
            return Schedule::Failed { error };
        }
        Schedule::Started { ticket, operation }
    }
    pub fn accept(
        &mut self,
        ticket: Ticket,
        result: Result<PdfContent, String>,
        retain: impl FnOnce(usize) -> bool,
        _cx: &mut App,
    ) -> Acceptance {
        if self.search_matches(ticket) {
            return self.accept_search(ticket, result, retain);
        }
        if !self.matches(ticket) {
            return admission(false, false, false);
        }
        let pending = self.pending.take().unwrap();
        let identity = self.identity().unwrap();
        match result {
            Ok(PdfContent::Page(page))
                if pending.operation == Operation::Page(page.page)
                    && Some(page.page) == self.current
                    && page.document == identity
                    && page.validate().is_ok() =>
            {
                let search = match &self.query {
                    Some(query) => match page.search(query, || pending.cancel.is_cancelled()) {
                        Ok(search) => Some(search),
                        Err(_) => {
                            self.failed(pending.operation);
                            return admission(true, false, false);
                        }
                    },
                    None => None,
                };
                let bytes = self.metadata_cost(
                    Some(&page),
                    self.outline.as_deref(),
                    self.query.as_ref(),
                    search.as_ref(),
                    None,
                );
                if bytes > MAX_BYTES || !retain(bytes) {
                    self.failed(pending.operation);
                    self.budget_error = true;
                    return admission(true, false, true);
                }
                self.page = Some(Arc::new(page));
                self.search = search.map(Arc::new);
                self.selection = None;
                self.select_hit();
                self.error = None;
                self.budget_error = false;
                admission(true, true, false)
            }
            Ok(PdfContent::Outline(outline))
                if pending.operation == Operation::Outline
                    && outline.document == identity
                    && outline.validate().is_ok() =>
            {
                let bytes = self.metadata_cost(
                    self.page.as_deref(),
                    Some(&outline),
                    self.query.as_ref(),
                    self.search.as_deref(),
                    None,
                );
                if bytes > MAX_BYTES || !retain(bytes) {
                    self.budget_error = true;
                    return admission(true, false, true);
                }
                self.outline = Some(Arc::new(outline));
                self.error = None;
                self.budget_error = false;
                admission(true, true, false)
            }
            other => {
                self.failed(pending.operation);
                let error = short_error(match other {
                    Err(error) => error,
                    _ => "Invalid PDF metadata result".into(),
                });
                let bytes = self.metadata_cost(
                    self.page.as_deref(),
                    self.outline.as_deref(),
                    self.query.as_ref(),
                    self.search.as_deref(),
                    Some(&error),
                );
                if bytes <= MAX_BYTES && retain(bytes) {
                    self.error = Some(error);
                } else {
                    self.budget_error = true;
                }
                admission(true, false, self.budget_error)
            }
        }
    }
    pub fn set_query(&mut self, text: &str, retain: impl FnOnce(usize) -> bool) -> bool {
        self.cancel_search();
        if text.is_empty()
            || text.len() > model::MAX_QUERY_BYTES
            || text.chars().count() > model::MAX_QUERY_SCALARS
            || text.contains('\0')
        {
            self.query_invalid = true;
            self.search_state = SearchStatus::Invalid;
            return false;
        }
        let query = match model::Query::new(text, model::Case::AsciiInsensitive) {
            Ok(query) => query,
            Err(_) => {
                self.query_invalid = true;
                self.search_state = SearchStatus::Invalid;
                return false;
            }
        };
        let local = match self.page() {
            Some(page) => match page.search(&query, || false) {
                Ok(result) => Some(result),
                Err(_) => None,
            },
            None => None,
        };
        let bytes = with_document_cost(
            cost(
                self.page.as_deref(),
                self.outline.as_deref(),
                Some(&query),
                local.as_ref(),
                self.error.as_ref(),
            ),
            None,
            Some(&query),
            None,
        );
        if bytes > MAX_BYTES || !retain(bytes) {
            self.budget_error = true;
            self.search_state = SearchStatus::Budget;
            return false;
        }
        self.query = Some(query);
        self.search = local.map(Arc::new);
        self.document_search = None;
        self.search_error = None;
        self.active_hit = 0;
        self.pending_jump = None;
        self.selection = None;
        self.query_invalid = false;
        self.budget_error = false;
        self.search_queued = true;
        self.search_state = SearchStatus::Queued;
        true
    }
    fn schedule_search(&mut self, runtime: &Runtime) -> Schedule {
        let Some(binding) = &self.binding else {
            return Schedule::Unbound;
        };
        let Some(query) = self.query.as_ref().cloned() else {
            return Schedule::Idle;
        };
        if self.search_pending.is_some() {
            return Schedule::Pending;
        }
        let file = binding.file.clone();
        let revision = binding.revision;
        let operation = Operation::Find {
            query: query.clone(),
        };
        let (ticket, cancel) = self.search_session.begin(Lane::Preview);
        self.search_pending = Some(SearchPending {
            ticket,
            query,
            cancel: cancel.clone(),
        });
        self.search_queued = false;
        self.search_state = SearchStatus::Searching;
        if let Err(error) = runtime.pdf_content(file, revision, ticket, cancel, operation.clone()) {
            self.search_pending.take().unwrap().cancel.cancel();
            self.search_session.cancel(Lane::Preview);
            self.search_state = SearchStatus::Failed;
            // Schedule errors are returned to the owner; no uncharged String is retained.
            return Schedule::Failed { error };
        }
        Schedule::Started { ticket, operation }
    }
    fn accept_search(
        &mut self,
        ticket: Ticket,
        result: Result<PdfContent, String>,
        retain: impl FnOnce(usize) -> bool,
    ) -> Acceptance {
        if !self.search_matches(ticket) {
            return admission(false, false, false);
        }
        let pending = self.search_pending.take().unwrap();
        let identity = self.identity().unwrap();
        match result {
            Ok(PdfContent::Search(result))
                if result.document == identity
                    && result.query == pending.query
                    && self.query.as_ref() == Some(&result.query)
                    && result.validate().is_ok() =>
            {
                let bytes = with_document_cost(
                    cost(
                        self.page.as_deref(),
                        self.outline.as_deref(),
                        self.query.as_ref(),
                        self.search.as_deref(),
                        self.error.as_ref(),
                    ),
                    Some(&result),
                    None,
                    None,
                );
                if bytes > MAX_BYTES || !retain(bytes) {
                    self.search_state = SearchStatus::Budget;
                    self.budget_error = true;
                    return admission(true, false, true);
                }
                self.search_state = document_status(&result);
                self.document_search = Some(Arc::new(result));
                self.search_error = None;
                self.active_hit = 0;
                self.pending_jump = self
                    .active_document_search()
                    .and_then(|s| s.hits.first())
                    .map(|h| h.page);
                if self.pending_jump.is_some() {
                    self.text_open = false;
                }
                self.select_hit();
                admission(true, true, false)
            }
            other => {
                let error = short_error(match other {
                    Err(error) => error,
                    _ => "Invalid PDF document search result".into(),
                });
                let bytes = with_document_cost(
                    cost(
                        self.page.as_deref(),
                        self.outline.as_deref(),
                        self.query.as_ref(),
                        self.search.as_deref(),
                        self.error.as_ref(),
                    ),
                    self.document_search.as_deref(),
                    None,
                    Some(&error),
                );
                if bytes <= MAX_BYTES && retain(bytes) {
                    self.search_error = Some(error);
                    self.search_state = SearchStatus::Failed;
                    admission(true, false, false)
                } else {
                    self.search_state = SearchStatus::Budget;
                    self.budget_error = true;
                    admission(true, false, true)
                }
            }
        }
    }
    /// UI actions originate from the real host listener. Only a validated native
    /// outline destination or an admitted global hit returns a real source page.
    pub fn dispatch(
        &mut self,
        action: Action,
        query: &str,
        retain: impl FnOnce(usize) -> bool,
        _window: &mut Window,
        cx: &mut App,
    ) -> Option<u32> {
        self.dispatch_app(action, query, retain, cx)
    }
    /// Input::Submitted subscriptions have App/Context but no Window.
    pub fn dispatch_app(
        &mut self,
        action: Action,
        query: &str,
        retain: impl FnOnce(usize) -> bool,
        cx: &mut App,
    ) -> Option<u32> {
        match action {
            Action::ShowPage
            | Action::ToggleText
            | Action::ToggleOutline
            | Action::ToggleNavigation
            | Action::ShowThumbnails
            | Action::ShowOutline
            | Action::ToggleSearch => {
                self.apply_view_action(action);
            }
            Action::Find => {
                self.search_open = true;
                if self.set_query(query, retain) {
                    self.text_open = false;
                }
            }
            Action::PreviousHit | Action::NextHit => {
                let n = self.search_hit_count();
                if n > 0 {
                    self.text_open = false;
                    self.active_hit = if matches!(action, Action::NextHit) {
                        (self.active_hit + 1) % n
                    } else {
                        (self.active_hit + n - 1) % n
                    };
                    self.pending_jump = None;
                    self.select_hit();
                    return self
                        .active_document_search()
                        .and_then(|s| s.hits.get(self.active_hit))
                        .map(|h| h.page);
                }
            }
            Action::JumpHit(one_based) => {
                let n = self.search_hit_count();
                if n > 0 && one_based >= 1 {
                    self.text_open = false;
                    self.active_hit = (one_based - 1).min(n - 1);
                    self.pending_jump = None;
                    self.select_hit();
                    return self
                        .active_document_search()
                        .and_then(|s| s.hits.get(self.active_hit))
                        .map(|h| h.page);
                }
            }
            Action::Outline { document, id } => {
                if Some(document) == self.identity() {
                    let page = self
                        .outline
                        .as_deref()
                        .and_then(|o| o.destination(id).ok().flatten())
                        .map(|dest| dest.page);
                    if let Some(page) = page {
                        self.text_open = false;
                            return Some(page);
                    }
                }
            }
            Action::Start {
                document,
                page,
                byte,
            } => {
                if self.valid_position(document, page, byte) {
                    let position = model::Position { page, byte };
                    self.selection = Some(model::Selection {
                        document,
                        anchor: position,
                        focus: position,
                    });
                    self.dragging = true;
                }
            }
            Action::Extend {
                document,
                page,
                byte,
            } => {
                if self.dragging && self.valid_position(document, page, byte) {
                    if let Some(selection) = &mut self.selection {
                        if selection.document == document {
                            selection.focus = model::Position { page, byte };
                        }
                    }
                }
            }
            Action::SelectionEnd => self.dragging = false,
            Action::SelectAll => {
                if let Some(page) = self.page() {
                    self.selection = Some(model::Selection {
                        document: page.document,
                        anchor: model::Position {
                            page: page.page,
                            byte: 0,
                        },
                        focus: model::Position {
                            page: page.page,
                            byte: page.text.len() as u32,
                        },
                    });
                }
            }
            Action::CopySelection => {
                if let (Some(page), Some(selection)) = (self.page(), self.selection) {
                    if let Ok(Some(selected)) = page.selected(selection, || false) {
                        if !selected.text.is_empty() {
                            cx.write_to_clipboard(ClipboardItem::new_string(selected.text));
                        }
                    }
                }
            }
            Action::Move { forward, extend } => self.move_caret(forward, extend, None),
            Action::Boundary { end, extend } => self.move_caret(end, extend, Some(end)),
        }
        None
    }
    fn apply_view_action(&mut self, action: Action) {
        match action {
            Action::ShowPage => self.text_open=false,
            Action::ToggleText => self.text_open=!self.text_open,
            Action::ToggleOutline => {self.navigation.toggle_mode(super::pdf_navigation::Mode::Outline);self.text_open=false;},
            Action::ToggleNavigation => self.navigation.toggle(),
            Action::ShowThumbnails => self.navigation.choose(super::pdf_navigation::Mode::Thumbnails),
            Action::ShowOutline => self.navigation.choose(super::pdf_navigation::Mode::Outline),
            Action::ToggleSearch => self.search_open=!self.search_open,
            _ => {}
        }
    }
    fn valid_position(&self, document: model::Identity, page: u32, byte: u32) -> bool {
        self.page().is_some_and(|p| {
            p.document == document
                && p.page == page
                && (byte as usize) <= p.text.len()
                && p.text.is_char_boundary(byte as usize)
        })
    }
    fn local_active_hit(&self) -> usize {
        let Some(global) = self
            .active_document_search()
            .and_then(|s| s.hits.get(self.active_hit))
        else {
            return usize::MAX;
        };
        self.search()
            .and_then(|local| {
                local.hits.iter().position(|hit| {
                    hit.page == global.page && hit.start == global.start && hit.end == global.end
                })
            })
            .unwrap_or(usize::MAX)
    }
    fn select_hit(&mut self) {
        let selected = self
            .active_document_search()
            .and_then(|s| s.hits.get(self.active_hit))
            .and_then(|hit| {
                let page = self.page()?;
                let local = self.search()?;
                if page.document != local.document
                    || page.page != hit.page
                    || !local
                        .hits
                        .iter()
                        .any(|h| h.page == hit.page && h.start == hit.start && h.end == hit.end)
                    || !valid_hit_range(&page.text, hit.start, hit.end)
                {
                    return None;
                }
                Some(model::Selection {
                    document: page.document,
                    anchor: model::Position {
                        page: hit.page,
                        byte: hit.start,
                    },
                    focus: model::Position {
                        page: hit.page,
                        byte: hit.end,
                    },
                })
            });
        self.selection = selected;
    }
    fn move_caret(&mut self, forward: bool, extend: bool, boundary: Option<bool>) {
        let Some(page) = self.page() else {
            return;
        };
        let at = self
            .selection
            .map_or(0, |s| s.focus.byte as usize)
            .min(page.text.len());
        let next = match boundary {
            Some(true) => page.text.len(),
            Some(false) => 0,
            None if forward => page.text[at..]
                .chars()
                .next()
                .map_or(at, |ch| at + ch.len_utf8()),
            None => page.text[..at]
                .char_indices()
                .next_back()
                .map_or(0, |(ix, _)| ix),
        };
        let focus = model::Position {
            page: page.page,
            byte: next as u32,
        };
        let anchor = if extend {
            self.selection.map_or(focus, |s| s.anchor)
        } else {
            focus
        };
        self.selection = Some(model::Selection {
            document: page.document,
            anchor,
            focus,
        });
    }

    pub fn toolbar(
        &self,
        query: Entity<crate::input::Input>,
        theme: &ThemeSnapshot,
        on_action: OnAction,
    ) -> AnyElement {
        self.palette.set((theme.accent, theme.selected));
        let mut bar = div()
            .min_w_0()
            .w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(theme.gap * 0.5))
            .text_size(px(theme.details_font_size))
            .text_color(rgb(theme.text));
        bar = bar
            .child(button(
                "pdf-text-toggle",
                tr(if self.text_open {
                    "preview.pdf.text.hide"
                } else {
                    "preview.pdf.text.show"
                }),
                theme,
                Action::ToggleText,
                &on_action,
            ))
            .child(div().min_w(px(100.)).max_w(px(240.)).flex_1().child(query))
            .child(button(
                "pdf-text-find",
                tr("preview.pdf.search.find_document"),
                theme,
                Action::Find,
                &on_action,
            ))
            .child(button(
                "pdf-text-prev",
                tr("preview.pdf.text.previous_hit"),
                theme,
                Action::PreviousHit,
                &on_action,
            ))
            .child(button(
                "pdf-text-next",
                tr("preview.pdf.text.next_hit"),
                theme,
                Action::NextHit,
                &on_action,
            ))
            .child(button(
                "pdf-outline-toggle",
                tr(if self.outline_enabled() {
                    "preview.pdf.outline.hide"
                } else {
                    "preview.pdf.outline.show"
                }),
                theme,
                Action::ToggleOutline,
                &on_action,
            ));
        if let Some(key) = self.search_status_key() {
            bar = bar.child(tr(key));
        }
        if self.search_finished() {
            bar = bar.child(fm_settings::localization::format(
                "preview.pdf.text.hit_count",
                &[
                    ("count", self.search_hit_count().to_string()),
                    ("index", self.active_hit_index().to_string()),
                ],
            ));
            if let Some((scanned, pages)) = self.search_progress() {
                bar = bar.child(fm_settings::localization::format(
                    "preview.pdf.search.progress",
                    &[
                        ("scanned", scanned.to_string()),
                        ("pages", pages.to_string()),
                    ],
                ));
            }
        }
        bar.into_any_element()
    }
    pub fn body(
        &self,
        theme: &ThemeSnapshot,
        focus: &FocusHandle,
        on_action: OnAction,
    ) -> AnyElement {
        self.body_with(theme, focus, on_action, |_, _, visual| visual)
    }
    pub fn body_with(
        &self,
        theme: &ThemeSnapshot,
        focus: &FocusHandle,
        on_action: OnAction,
        mut decorate: impl FnMut(Action, &str, AnyElement) -> AnyElement,
    ) -> AnyElement {
        self.palette.set((theme.accent, theme.selected));
        if !self.text_open {
            return div().into_any_element();
        }
        let palette = colors::surface(theme, theme.raised);
        let theme = &palette;
        let workspace = |content: Stateful<Div>| {
            body_style::workspace(theme).size_full().min_w_0().min_h_0().flex().flex_col()
                .p(px(body_style::inset(theme))).child(content).into_any_element()
        };
        let copy_label = tr("preview.pdf.text.copy_selection");
        let copy = text_action_button(
            "pdf-text-copy",
            tr("\u{590d}\u{5236}"),
            copy_label.clone(),
            theme,
            Action::CopySelection,
            &on_action,
        );
        let copy = decorate(Action::CopySelection, &copy_label, copy);
        let all_label = tr("preview.pdf.text.select_all");
        let all = text_action_button(
            "pdf-text-all",
            tr("preview.pdf.text.select_all_short"),
            all_label.clone(),
            theme,
            Action::SelectAll,
            &on_action,
        );
        let all = decorate(Action::SelectAll, &all_label, all);
        let mut body = body_style::panel(div(), theme, theme.raised)
            .id("pdf-native-text-panel")
            .min_w_0()
            .w_full()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.text_scroll)
            .p(px(theme.gap))
            .text_color(rgb(theme.text))
            .font(crate::ui_style::font(theme))
            .text_size(px(theme.font_size))
            .line_height(px(theme.font_size * 1.6))
            .flex()
            .flex_col()
            .gap(px(theme.gap * 0.5))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .h(px(28.))
                    .whitespace_nowrap()
                    .gap(px(3.))
                    .child(copy)
                    .child(all),
            );
        let Some(page) = self.page() else {
            return workspace(body.child(tr(self.text_status_key())));
        };
        if !page.complete {
            body = body.child(tr("preview.pdf.text.partial"));
        }
        if page.text.is_empty() {
            return workspace(body.child(tr("preview.pdf.text.empty")));
        }
        let text = StyledText::new(page.text.clone()).with_highlights(highlights(
            page,
            self.search(),
            self.selection,
            theme,
        ));
        let layout = text.layout().clone();
        let weak = self.page.as_ref().map(Arc::downgrade).unwrap();
        let down = on_action.clone();
        let down_weak = weak.clone();
        let down_layout = layout.clone();
        let focus = focus.clone();
        let track_focus = focus.clone();
        let moved = on_action.clone();
        let move_weak = weak;
        let move_layout = layout;
        let up = on_action.clone();
        let out = on_action.clone();
        let key_action = on_action;
        body = body.child(
            div()
                .id("pdf-native-selectable-text")
                .min_w_0()
                .w_full()
                .cursor_text()
                .track_focus(&track_focus)
                .tab_stop(true)
                .on_mouse_down(MouseButton::Left, move |event, w, cx| {
                    w.focus(&focus);
                    if let Some(page) = down_weak.upgrade() {
                        let index = down_layout
                            .index_for_position(event.position)
                            .unwrap_or_else(|index| index);
                        let byte = clamp_byte(&page.text, index);
                        down(
                            Action::Start {
                                document: page.document,
                                page: page.page,
                                byte: byte as u32,
                            },
                            w,
                            cx,
                        );
                        cx.stop_propagation();
                    }
                })
                .on_mouse_move(move |event, w, cx| {
                    if event.pressed_button == Some(MouseButton::Left) {
                        if let Some(page) = move_weak.upgrade() {
                            let index = move_layout
                                .index_for_position(event.position)
                                .unwrap_or_else(|index| index);
                            let byte = clamp_byte(&page.text, index);
                            moved(
                                Action::Extend {
                                    document: page.document,
                                    page: page.page,
                                    byte: byte as u32,
                                },
                                w,
                                cx,
                            );
                            cx.stop_propagation();
                        }
                    }
                })
                .on_mouse_up(MouseButton::Left, move |_, w, cx| {
                    up(Action::SelectionEnd, w, cx)
                })
                .on_mouse_up_out(MouseButton::Left, move |_, w, cx| {
                    out(Action::SelectionEnd, w, cx)
                })
                .on_key_down(move |event, w, cx| {
                    if let Some(action) = key_action_for(event) {
                        key_action(action, w, cx);
                        cx.stop_propagation();
                    }
                })
                .child(text),
        );
        workspace(body.child(
            div()
                .text_size(px(theme.details_font_size))
                .text_color(rgb(theme.muted))
                .child(tr("preview.pdf.text.selection_hint")),
        ))
    }
    pub fn outline_view(&self, theme: &ThemeSnapshot, on_action: OnAction) -> AnyElement {
        self.outline_view_with(theme, on_action, |_, _, _, _, visual| visual)
    }
    pub fn outline_view_with(
        &self,
        theme: &ThemeSnapshot,
        on_action: OnAction,
        mut decorate: impl FnMut(u32, &str, Action, bool, AnyElement) -> AnyElement,
    ) -> AnyElement {
        if !self.outline_enabled() {
            return div().into_any_element();
        }
        let surface = body_style::navigation_color(theme);
        let palette = colors::surface(theme, surface);
        let theme = &palette;
        let selection = body_style::navigation_selection(theme);
        let active_ink = colors::readable(theme.accent, selection, 4.5);
        let hover = crate::ui_style::blend(theme.text, surface, 0.07);
        let mut body = div()
            .id("pdf-native-outline")
            .min_w_0()
            .w_full()
            .flex_1()
            .min_h_0()
            .h_full()
            .overflow_y_scroll()
            .track_scroll(&self.outline_scroll)
            .p(px(theme.gap))
            .text_color(rgb(theme.text))
            .text_size(px(theme.details_font_size))
            .flex()
            .flex_col()
            .gap(px(theme.gap * 0.4));
        let Some(outline) = self.outline() else {
            return body
                .child(tr(
                    if self
                        .pending
                        .as_ref()
                        .is_some_and(|p| p.operation == Operation::Outline)
                    {
                        "preview.pdf.outline.loading"
                    } else {
                        "preview.pdf.outline.unavailable"
                    },
                ))
                .into_any_element();
        };
        if !outline.complete {
            body = body.child(tr("preview.pdf.outline.partial"));
        }
        if outline.nodes.is_empty() {
            return body
                .child(tr("preview.pdf.outline.empty"))
                .into_any_element();
        }
        let row_radius = crate::ui_style::CornerRadii::new(theme).row;
        let mut depths = BTreeMap::new();
        let active = super::pdf_navigation::active_outline(outline,self.current.unwrap_or(0));
        for node in &outline.nodes {
            let depth = node
                .parent
                .and_then(|id| depths.get(&id).copied())
                .unwrap_or(0usize);
            depths.insert(node.id, depth + 1);
            let title = if node.title.is_empty() {
                tr("preview.pdf.outline.untitled")
            } else {
                node.title.clone()
            };
            let action = Action::Outline {
                document: outline.document,
                id: node.id,
            };
            let enabled = node.destination.is_some();
            let selected = active == Some(node.id);
            // Follow the Markdown outline's 12 DIP step. Cap indentation in the
            // reader's narrow drawer so deep, long titles still have room to wrap.
            let indent = depth.min(4) as f32 * 12.;
            let (scale, weight) = match depth {
                0 => (1.14, FontWeight::SEMIBOLD),
                1 => (1.05, FontWeight::MEDIUM),
                _ => (1., FontWeight::NORMAL),
            };
            let row = div().relative().min_w_0().flex_shrink_0()
                .when(selected, |d| d.bg(rgb(selection)).rounded(px(row_radius))
                    .child(div().absolute().left(px(2.)).top(px(4.)).bottom(px(4.))
                        .w(px(2.)).rounded(px(1.)).bg(rgb(active_ink))));
            let hint=title.clone();let hint_theme=theme.clone();let click=on_action.clone();
            let visual=row.w_full().child(div().id(("pdf-native-outline-node",node.id as usize))
                .w_full().min_w_0().pl(px(theme.gap * 0.5 + indent)).pr(px(theme.gap * 0.5))
                .py(px(theme.gap * 0.3)).rounded(px(row_radius))
                .text_size(px(theme.details_font_size * scale)).font_weight(weight)
                .text_color(rgb(if selected {active_ink} else if enabled {theme.text} else {theme.muted}))
                .child(div().w_full().min_w_0().whitespace_normal().line_height(relative(1.3)).child(title.clone()))
                .tooltip(move|_,cx|cx.new(|_|crate::ui_style::Hint{text:hint.clone(),theme:hint_theme.clone()}).into())
                .when(enabled,|d|d.cursor_pointer().hover(|d|d.bg(rgb(if selected { selection } else { hover })))
                    .on_click(move|event,w,cx|{if !event.is_keyboard(){click(action,w,cx);}cx.stop_propagation();})))
                .into_any_element();
            body = body.child(decorate(node.id, &title, action, enabled, visual));
        }
        if self.outline_follow.replace(active)!=active {
            if let Some(index)=outline.nodes.iter().position(|n|Some(n.id)==active) {self.outline_scroll.scroll_to_item(index+usize::from(!outline.complete));}
        }
        body.into_any_element()
    }
    /// Only the admitted current page gets metadata highlights/selection. Native
    /// normalized boxes are rotated once, then scaled by measured logical bounds.
    pub fn overlay(
        &self,
        page: u32,
        rotation: u16,
        visual: AnyElement,
        on_action: OnAction,
    ) -> AnyElement {
        if Some(page) != self.current || !matches!(rotation, 0 | 90 | 180 | 270) {
            return visual;
        }
        let source = self.page.as_ref().filter(|p| p.page == page);
        let global = self.active_document_search();
        if source.is_none()
            && !global.is_some_and(|result| result.hits.iter().any(|hit| hit.page == page))
        {
            return visual;
        }
        let weak = source.map(Arc::downgrade).unwrap_or_else(Weak::new);
        let search = self.search.as_ref().map(Arc::downgrade);
        let global_weak = if global.is_some() {
            self.document_search.as_ref().map(Arc::downgrade)
        } else {
            None
        };
        let identity = self.identity();
        let global_active = self.active_hit;
        let selection = self.selection;
        let active = self.local_active_hit();
        let colors = self.palette.get();
        let bounds = Rc::new(Cell::new(None));
        let measured = bounds.clone();
        let drawn_page = weak.clone();
        let down_weak = weak.clone();
        let move_weak = weak;
        let down_bounds = bounds.clone();
        let move_bounds = bounds;
        let down = on_action.clone();
        let moved = on_action.clone();
        let up = on_action.clone();
        let out = on_action;
        let overlay = canvas(
            move |actual, _, _| {
                measured.set(Some(actual));
            },
            move |actual, _, window, cx| {
                let source = drawn_page.upgrade();
                let global = global_weak
                    .as_ref()
                    .and_then(Weak::upgrade)
                    .filter(|result| Some(result.document) == identity);
                window.with_content_mask(Some(ContentMask { bounds: actual }), |window| {
                    if let Some(result) = &global {
                        for (index, hit) in result
                            .hits
                            .iter()
                            .enumerate()
                            .filter(|(_, hit)| hit.page == page)
                        {
                            for rect in &hit.rectangles {
                                paint_rect(
                                    *rect,
                                    rotation,
                                    actual,
                                    if index == global_active {
                                        colors.0
                                    } else {
                                        colors.1
                                    },
                                    0x45,
                                    window,
                                );
                            }
                        }
                    } else if let (Some(source), Some(search)) =
                        (source.as_deref(), search.as_ref().and_then(Weak::upgrade))
                    {
                        if search.document == source.document && search.page == source.page {
                            for (index, hit) in search.hits.iter().enumerate() {
                                for rect in &hit.rectangles {
                                    paint_rect(
                                        *rect,
                                        rotation,
                                        actual,
                                        if index == active { colors.0 } else { colors.1 },
                                        0x45,
                                        window,
                                    );
                                }
                            }
                        }
                    }
                    if let (Some(source), Some(selection)) = (source.as_deref(), selection) {
                        if let Ok(Some(selected)) = source.selected(selection, || false) {
                            for rect in selected.rectangles {
                                paint_rect(rect, rotation, actual, colors.0, 0x65, window);
                            }
                        }
                    }
                    let _ = cx;
                });
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        div()
            .relative()
            .size_full()
            .on_mouse_down(MouseButton::Left, move |event, w, cx| {
                if let Some((document, page, byte)) =
                    glyph_at(&down_weak, down_bounds.get(), event.position, rotation, true)
                {
                    down(
                        Action::Start {
                            document,
                            page,
                            byte,
                        },
                        w,
                        cx,
                    );
                    cx.stop_propagation();
                }
            })
            .on_mouse_move(move |event, w, cx| {
                if event.pressed_button == Some(MouseButton::Left) {
                    if let Some((document, page, byte)) =
                        glyph_at(&move_weak, move_bounds.get(), event.position, rotation, false)
                    {
                        moved(
                            Action::Extend {
                                document,
                                page,
                                byte,
                            },
                            w,
                            cx,
                        );
                        cx.stop_propagation();
                    }
                }
            })
            .on_mouse_up(MouseButton::Left, move |_, w, cx| {
                up(Action::SelectionEnd, w, cx)
            })
            .on_mouse_up_out(MouseButton::Left, move |_, w, cx| {
                out(Action::SelectionEnd, w, cx)
            })
            .child(visual)
            .child(overlay)
            .into_any_element()
    }
    fn text_status_key(&self) -> &'static str {
        if self.budget_error {
            "preview.pdf.text.budget"
        } else if self
            .pending
            .as_ref()
            .is_some_and(|p| matches!(p.operation, Operation::Page(_)))
        {
            "preview.pdf.text.loading"
        } else {
            "preview.pdf.text.unavailable"
        }
    }
}
impl Drop for Controller {
    fn drop(&mut self) {
        self.cancel();
    }
}
fn admission(matched: bool, accepted: bool, budget_rejected: bool) -> Acceptance {
    Acceptance {
        matched,
        accepted,
        budget_rejected,
    }
}
fn cost(
    page: Option<&model::PageText>,
    outline: Option<&model::Outline>,
    query: Option<&model::Query>,
    search: Option<&model::SearchPage>,
    error: Option<&String>,
) -> usize {
    let mut bytes = size_of::<Controller>() + UI_RESERVE;
    if let Some(page) = page {
        bytes = bytes
            .saturating_add(page.retained_bytes())
            .saturating_add(page.text.capacity())
            .saturating_add(2 * size_of::<usize>());
    }
    if let Some(outline) = outline {
        bytes = bytes
            .saturating_add(outline.retained_bytes())
            .saturating_add(
                outline
                    .nodes
                    .iter()
                    .map(|n| n.title.capacity())
                    .sum::<usize>(),
            )
            .saturating_add(2 * size_of::<usize>());
    }
    if let Some(query) = query {
        bytes = bytes.saturating_add(query.text.capacity());
    }
    if let Some(search) = search {
        bytes = bytes
            .saturating_add(size_of::<model::SearchPage>() + 2 * size_of::<usize>())
            .saturating_add(search.hits.capacity() * size_of::<model::Hit>())
            .saturating_add(
                search
                    .hits
                    .iter()
                    .map(|h| h.rectangles.capacity() * size_of::<model::Rect>())
                    .sum::<usize>(),
            );
    }
    bytes.saturating_add(error.map_or(0, String::capacity))
}
fn with_document_cost(
    base: usize,
    document: Option<&model::DocumentSearch>,
    pending_query: Option<&model::Query>,
    error: Option<&String>,
) -> usize {
    base.saturating_add(document.map_or(0, |s| {
        s.retained_bytes().saturating_add(2 * size_of::<usize>())
    }))
    .saturating_add(pending_query.map_or(0, |q| q.text.capacity()))
    .saturating_add(error.map_or(0, String::capacity))
}
fn document_status(result: &model::DocumentSearch) -> SearchStatus {
    if !result.source_complete || result.scanned_pages != result.pages {
        SearchStatus::Partial
    } else if result.limited {
        SearchStatus::Limited
    } else if !result.complete {
        SearchStatus::Partial
    } else {
        SearchStatus::Complete
    }
}
fn valid_hit_range(text: &str, start: u32, end: u32) -> bool {
    start < end
        && (end as usize) <= text.len()
        && text.is_char_boundary(start as usize)
        && text.is_char_boundary(end as usize)
}
fn short_error(mut text: String) -> String {
    let mut end = text.len().min(512);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text.shrink_to_fit();
    text
}
fn tr(key: &'static str) -> String {
    fm_settings::localization::tr(key).to_string()
}
fn text_action_button(
    id: &'static str,
    caption: String,
    label: String,
    theme: &ThemeSnapshot,
    action: Action,
    on_action: &OnAction,
) -> AnyElement {
    let on_action = on_action.clone();
    let hint_theme = theme.clone();
    div()
        .id(id)
        .h(px(28.))
        .min_w_0()
        .px(px(6.))
        .flex()
        .items_center()
        .justify_center()
        .whitespace_nowrap()
        .rounded(px(crate::ui_style::CornerRadii::new(theme).control))
        .border_1()
        .border_color(rgb(theme.border))
        .bg(rgb(theme.raised))
        .text_color(rgb(theme.text))
        .cursor_pointer()
        .tooltip(move |_, cx| {
            cx.new(|_| crate::ui_style::Hint {
                text: label.clone(),
                theme: hint_theme.clone(),
            })
            .into()
        })
        .on_click(move |event, w, cx| {
            if !event.is_keyboard() {
                on_action(action, w, cx);
            }
            cx.stop_propagation();
        })
        .child(caption)
        .into_any_element()
}
fn button(
    id: &'static str,
    label: String,
    theme: &ThemeSnapshot,
    action: Action,
    on_action: &OnAction,
) -> AnyElement {
    button_id(id.into(), label, theme, action, on_action)
}
fn button_id(
    id: ElementId,
    label: String,
    theme: &ThemeSnapshot,
    action: Action,
    on_action: &OnAction,
) -> AnyElement {
    let on_action = on_action.clone();
    div()
        .id(id)
        .px(px(theme.gap * 0.6))
        .py(px(theme.gap * 0.3))
        .rounded(px(crate::ui_style::CornerRadii::new(theme).control))
        .border_1()
        .border_color(rgb(theme.border))
        .bg(rgb(theme.raised))
        .text_color(rgb(theme.text))
        .cursor_pointer()
        .on_click(move |_, w, cx| on_action(action, w, cx))
        .child(label)
        .into_any_element()
}
fn clamp_byte(text: &str, index: usize) -> usize {
    let mut index = index.min(text.len());
    while !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}
fn selected_range(
    page: &model::PageText,
    selection: Option<model::Selection>,
) -> Option<Range<usize>> {
    let selection = selection.filter(|s| {
        s.document == page.document && s.anchor.page == page.page && s.focus.page == page.page
    })?;
    let start = (selection.anchor.byte.min(selection.focus.byte)) as usize;
    let end = (selection.anchor.byte.max(selection.focus.byte)) as usize;
    (start < end
        && end <= page.text.len()
        && page.text.is_char_boundary(start)
        && page.text.is_char_boundary(end))
    .then_some(start..end)
}
fn highlights(
    page: &model::PageText,
    search: Option<&model::SearchPage>,
    selection: Option<model::Selection>,
    theme: &ThemeSnapshot,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let selected = selected_range(page, selection);
    let mut boundaries = BTreeSet::new();
    if let Some(search) = search {
        for hit in &search.hits {
            boundaries.insert(hit.start as usize);
            boundaries.insert(hit.end as usize);
        }
    }
    if let Some(range) = &selected {
        boundaries.insert(range.start);
        boundaries.insert(range.end);
    }
    let boundaries: Vec<_> = boundaries.into_iter().collect();
    let mut result = Vec::new();
    for pair in boundaries.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        let selection = selected
            .as_ref()
            .is_some_and(|s| s.start <= start && s.end >= end);
        let found = search.is_some_and(|s| {
            s.hits
                .iter()
                .any(|hit| hit.start as usize <= start && hit.end as usize >= end)
        });
        if start < end && (selection || found) {
            result.push((
                start..end,
                HighlightStyle {
                    background_color: Some(
                        rgb(if selection {
                            theme.selected
                        } else {
                            theme.raised
                        })
                        .into(),
                    ),
                    ..Default::default()
                },
            ));
        }
    }
    result
}
fn key_action_for(event: &KeyDownEvent) -> Option<Action> {
    let key = &event.keystroke;
    let command = key.modifiers.control || key.modifiers.platform;
    Some(match key.key.as_str() {
        "a" if command => Action::SelectAll,
        "c" if command => Action::CopySelection,
        "left" => Action::Move {
            forward: false,
            extend: key.modifiers.shift,
        },
        "right" => Action::Move {
            forward: true,
            extend: key.modifiers.shift,
        },
        "home" => Action::Boundary {
            end: false,
            extend: key.modifiers.shift,
        },
        "end" => Action::Boundary {
            end: true,
            extend: key.modifiers.shift,
        },
        _ => return None,
    })
}
fn glyph_at(
    page: &Weak<model::PageText>,
    bounds: Option<Bounds<Pixels>>,
    position: gpui::Point<Pixels>,
    rotation: u16,
    start: bool,
) -> Option<(model::Identity, u32, u32)> {
    let page = page.upgrade()?;
    let bounds = bounds?;
    let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    if width <= 0. || height <= 0. {
        return None;
    }
    let x = ((f32::from(position.x - bounds.left())) / width).clamp(0., 1.);
    let y = ((f32::from(position.y - bounds.top())) / height).clamp(0., 1.);
    let point = match rotation {
        0 => model::Point { x, y },
        90 => model::Point { x: y, y: 1. - x },
        180 => model::Point {
            x: 1. - x,
            y: 1. - y,
        },
        270 => model::Point { x: 1. - y, y: x },
        _ => return None,
    };
    if start {
        let (mut x_padding, mut y_padding) = (3. / width, 3. / height);
        if matches!(rotation, 90 | 270) { (x_padding, y_padding) = (y_padding, x_padding); }
        if !bounds.contains(&position) || !page.glyphs.iter().filter_map(|glyph| glyph.rect).any(|rect| {
            point.x >= rect.left - x_padding && point.x <= rect.right + x_padding
                && point.y >= rect.top - y_padding && point.y <= rect.bottom + y_padding
        }) { return None; }
    }
    page.hit_test(point)
        .ok()
        .flatten()
        .map(|p| (page.document, p.page, p.byte))
}
fn paint_rect(
    rect: model::Rect,
    rotation: u16,
    bounds: Bounds<Pixels>,
    color: u32,
    alpha: u32,
    window: &mut Window,
) {
    if let Ok(rect) = rect.rotate(rotation) {
        let origin = point(
            bounds.left() + bounds.size.width * rect.left,
            bounds.top() + bounds.size.height * rect.top,
        );
        let size = size(
            bounds.size.width * (rect.right - rect.left),
            bounds.size.height * (rect.bottom - rect.top),
        );
        window.paint_quad(fill(Bounds::new(origin, size), rgba((color << 8) | alpha)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    fn bound_controller() -> Controller {
        let mut controller = Controller::new(crate::next());
        controller.binding = Some(Binding {
            file: LocatedFile {
                path: PathBuf::from("owned-state-only.pdf"),
                id: fm_contracts::FileId {
                    volume: 7,
                    object: 11,
                },
            },
            revision: 13,
        });
        controller
    }
    fn search_pending(controller: &mut Controller, text: &str) -> Ticket {
        let query = model::Query::new(text, model::Case::AsciiInsensitive).unwrap();
        controller.query = Some(query.clone());
        let (ticket, cancel) = controller.search_session.begin(Lane::Preview);
        controller.search_pending = Some(SearchPending {
            ticket,
            query,
            cancel,
        });
        controller.search_queued = false;
        controller.search_state = SearchStatus::Searching;
        ticket
    }
    fn document_result(controller: &Controller, page: u32, start: u32) -> model::DocumentSearch {
        let query = controller.query.as_ref().unwrap().clone();
        model::DocumentSearch {
            document: controller.identity().unwrap(),
            query: query.clone(),
            pages: 2,
            scanned_pages: 2,
            hits: vec![model::DocumentHit {
                page,
                start,
                end: start + query.text.len() as u32,
                rectangles: vec![model::Rect {
                    left: 0.1,
                    top: 0.2,
                    right: 0.3,
                    bottom: 0.25,
                }],
                geometry_complete: true,
                snippet: query.text,
            }],
            complete: true,
            limited: false,
            source_complete: true,
        }
    }
    #[test]
    fn metadata_cancellation_keeps_search_ticket_live_and_query_replacement_rejects_it() {
        let mut controller = bound_controller();
        let ticket = search_pending(&mut controller, "first");
        controller.cancel_metadata_pending();
        assert!(controller.matches(ticket));
        assert!(controller.search_busy());
        assert!(controller.set_query("replacement", |_| true));
        assert!(!controller.matches(ticket));
        assert_eq!(controller.search_query(), Some("replacement"));
        assert_eq!(controller.search_status(), SearchStatus::Queued);
        controller.cancel_search();
        assert_eq!(controller.search_status(), SearchStatus::Cancelled);
        assert!(!controller.search_busy());
    }
    #[test]
    fn global_result_jump_is_once_and_unloaded_range_is_not_a_local_selection() {
        let mut controller = bound_controller();
        let ticket = search_pending(&mut controller, "late");
        let result = document_result(&controller, 1, 30_000);
        controller.text_open = true;
        let mut charged = 0;
        let accepted = controller.accept_search(ticket, Ok(PdfContent::Search(result)), |bytes| {
            charged = bytes;
            true
        });
        assert!(accepted.accepted);
        assert_eq!(controller.take_pending_jump(), Some(1));
        assert_eq!(controller.take_pending_jump(), None);
        assert_eq!(controller.active_hit_index(), 1);
        assert_eq!(controller.search_progress(), Some((2, 2)));
        assert!(controller.search_finished());
        assert!(controller.selection.is_none());
        assert!(!controller.text_enabled() && !controller.outline_enabled());
        assert_eq!(charged, controller.retention_bytes());
    }
    #[test]
    fn stale_query_and_budget_rejection_never_admit_a_search_result() {
        let mut controller = bound_controller();
        let ticket = search_pending(&mut controller, "current");
        let mut stale = document_result(&controller, 1, 0);
        stale.query = model::Query::new("other", model::Case::AsciiInsensitive).unwrap();
        assert!(
            !controller
                .accept_search(ticket, Ok(PdfContent::Search(stale)), |_| true)
                .accepted
        );
        assert_eq!(controller.search_status(), SearchStatus::Failed);
        assert_eq!(controller.search_hit_count(), 0);
        let ticket = search_pending(&mut controller, "current");
        let result = document_result(&controller, 1, 0);
        let accepted = controller.accept_search(ticket, Ok(PdfContent::Search(result)), |_| false);
        assert!(accepted.budget_rejected);
        assert_eq!(controller.search_status(), SearchStatus::Budget);
        assert!(controller.document_search.is_none());
        assert_eq!(controller.take_pending_jump(), None);
    }
    #[test]
    fn incomplete_empty_result_never_uses_exhaustive_no_match_label() {
        let mut controller = bound_controller();
        let ticket = search_pending(&mut controller, "absent");
        let mut result = document_result(&controller, 0, 0);
        result.hits.clear();
        result.scanned_pages = 1;
        result.complete = false;
        result.limited = true;
        assert!(
            controller
                .accept_search(ticket, Ok(PdfContent::Search(result)), |_| true)
                .accepted
        );
        assert_eq!(controller.search_status(), SearchStatus::Partial);
        assert_eq!(
            controller.search_status_key(),
            Some("preview.pdf.search.partial")
        );
        assert_eq!(controller.search_progress(), Some((1, 2)));
        assert_eq!(controller.search_hit_count(), 0);
        assert_eq!(controller.take_pending_jump(), None);
        assert!(valid_hit_range("A\u{4e2d}B", 1, 4));
        assert!(!valid_hit_range("A\u{4e2d}B", 2, 4));
    }
    #[test]
    fn collapsing_search_keeps_live_query_ticket_and_state() {
        let mut controller = bound_controller();
        assert!(!controller.search_expanded());
        let ticket = search_pending(&mut controller, "retained");
        controller.apply_view_action(Action::ToggleSearch);
        assert!(controller.search_expanded());
        let bytes = controller.retention_bytes();
        controller.apply_view_action(Action::ToggleSearch);
        assert!(!controller.search_expanded());
        assert!(controller.matches(ticket));
        assert!(controller.search_busy());
        assert_eq!(controller.search_query(), Some("retained"));
        assert_eq!(controller.search_status(), SearchStatus::Searching);
        assert_eq!(controller.retention_bytes(), bytes);
    }
    #[test]
    fn hidden_search_result_and_navigation_survive_reopening() {
        let mut controller = bound_controller();
        let ticket = search_pending(&mut controller, "late");
        let result = document_result(&controller, 1, 0);
        assert!(
            controller
                .accept_search(ticket, Ok(PdfContent::Search(result)), |_| true)
                .accepted
        );
        assert!(!controller.search_expanded());
        controller.apply_view_action(Action::ToggleSearch);
        controller.apply_view_action(Action::ToggleSearch);
        assert!(controller.search_finished());
        assert_eq!(controller.search_hit_count(), 1);
        assert_eq!(controller.active_hit_index(), 1);
        assert_eq!(controller.search_progress(), Some((2, 2)));
        assert_eq!(controller.take_pending_jump(), Some(1));
        controller.apply_view_action(Action::ToggleSearch);
        assert_eq!(controller.search_query(), Some("late"));
        assert_eq!(controller.search_status(), SearchStatus::Complete);
    }
    #[test]
    fn reading_mode_changes_do_not_change_explicit_search_visibility() {
        let mut controller = bound_controller();
        controller.apply_view_action(Action::ToggleText);
        assert!(controller.text_enabled() && !controller.search_expanded());
        controller.apply_view_action(Action::ToggleOutline);
        assert!(
            controller.outline_enabled()
                && !controller.text_enabled()
                && !controller.search_expanded()
        );
        controller.apply_view_action(Action::ToggleSearch);
        controller.apply_view_action(Action::ShowPage);
        assert!(
            !controller.text_enabled()
                && controller.outline_enabled()
                && controller.search_expanded()
        );
        controller.apply_view_action(Action::ToggleText);
        assert!(controller.text_enabled() && controller.search_expanded());
    }
    #[test]
    fn unicode_selection_ranges_and_keyboard_motion_never_split_utf8() {
        assert_eq!(clamp_byte("中😀", 1), 0);
        assert_eq!(clamp_byte("中😀", 4), 3);
        assert_eq!(clamp_byte("中😀", 99), 7);
    }
    #[test]
    fn error_storage_is_bounded_on_a_character_boundary() {
        let error = short_error("中".repeat(1000));
        assert!(error.len() <= 512);
        assert!(error.is_char_boundary(error.len()));
        assert!(error.capacity() <= 512);
    }
    #[::core::prelude::v1::test]
    fn hidden_preview_cancel_rejects_late_search_and_preserves_query_and_open_state() {
        let mut controller = bound_controller();
        controller.apply_view_action(Action::ToggleSearch);
        let ticket = search_pending(&mut controller, "pending");
        let late = document_result(&controller, 1, 0);
        let search_cancel = controller.search_pending.as_ref().unwrap().cancel.clone();
        let (metadata_ticket, metadata_cancel) = controller.session.begin(Lane::Preview);
        controller.pending = Some(Pending {
            ticket: metadata_ticket,
            operation: Operation::Page(0),
            cancel: metadata_cancel.clone(),
        });
        assert!(controller.matches(ticket));
        assert!(controller.matches(metadata_ticket));

        // This is the existing controller cancellation used when the owner hides
        // its PDF view. A late DTO is state admission only, not a fake worker.
        controller.cancel();
        assert!(search_cancel.is_cancelled());
        assert!(metadata_cancel.is_cancelled());
        assert!(!controller.matches(ticket));
        assert!(!controller.matches(metadata_ticket));
        let rejected = controller.accept_search(ticket, Ok(PdfContent::Search(late)), |_| {
            panic!("a cancelled search must not ask the owner to admit bytes")
        });
        assert!(!rejected.matched && !rejected.accepted);
        assert_eq!(controller.take_pending_jump(), None);
        assert_eq!(controller.search_status(), SearchStatus::Cancelled);
        assert_eq!(controller.search_query(), Some("pending"));
        assert!(controller.search_expanded());
        assert!(!controller.search_busy());
    }

    #[::core::prelude::v1::test]
    fn hiding_and_resuming_preserve_an_already_completed_search_result() {
        let mut controller = bound_controller();
        controller.apply_view_action(Action::ToggleSearch);
        let ticket = search_pending(&mut controller, "complete");
        let result = document_result(&controller, 1, 0);
        assert!(controller.accept_search(ticket, Ok(PdfContent::Search(result)), |_| true).accepted);
        assert_eq!(controller.take_pending_jump(), Some(1));
        let result_address = Arc::as_ptr(controller.document_search.as_ref().unwrap());
        let retained = controller.retention_bytes();

        controller.cancel();
        assert_eq!(controller.search_status(), SearchStatus::Complete);
        assert_eq!(controller.search_query(), Some("complete"));
        assert!(controller.search_expanded());
        assert!(controller.search_finished());
        assert_eq!(controller.search_hit_count(), 1);
        assert_eq!(controller.active_hit_index(), 1);
        assert_eq!(controller.search_progress(), Some((2, 2)));
        assert_eq!(Arc::as_ptr(controller.document_search.as_ref().unwrap()), result_address);
        assert_eq!(controller.retention_bytes(), retained);

        // Resuming ordinary page metadata does not enqueue a new full scan.
        controller.cancel_metadata_pending();
        controller.apply_view_action(Action::ShowPage);
        assert!(!controller.search_busy());
        assert_eq!(controller.search_status(), SearchStatus::Complete);
        assert_eq!(controller.search_hit_count(), 1);
        assert!(controller.search_expanded());
    }

}
