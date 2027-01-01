//! Legacy local filters and quick-search presentation. The host owns results, commands and requests.
mod filters;
mod empty_recovery;
mod instant_ui;
use crate::instant_filter::{SizeEditor, SizeUnit, DateEditor, DateMode};
mod command_popups;
mod quick_filters;
mod quick_feedback;
pub(crate) use quick_feedback::QuickIndexProgress;
pub(crate) mod quick_modes;
mod entry_policy;
mod quick_filter_ui;
mod layout;
mod page;
pub(crate) mod body_ui;
pub(crate) mod body_progress;
mod page_state;
mod quick_navigation;
pub(crate) mod quick_interaction;
mod quick_path_click;
mod quick_scrollbar;
mod compact;
mod launcher_apps;
pub(crate) mod quick_window;
mod context_visibility;
mod result_layout;
pub(crate) mod quick_scope;
mod scope_hint;
mod scope_notice;
mod quick_choice;
mod quick_choice_motion;
mod shell_shape;
pub(crate) mod inline_details;
use crate::input::{Input, Submitted};
use crate::semantic;
use crate::ui_catalog::{self, CommandId, CommandState};
use crate::ui_style;
use fm_contracts::ThemeSnapshot;
use fm_query::{
    categories::{Builtin, Category},
    conditions::Conditions,
    filter_facets,
    ordering::{SortColumn, SearchSort},
    suggestions::{History, SavedSearch, Suggestion, complete_condition, suggest},
    syntax::Flags,
};
use fm_settings::{SearchScope, search_preferences::SearchPreferences};
use gpui::{prelude::*, *};
#[cfg(test)]
use ::core::prelude::v1::test;
pub use layout::{Flyout, Surface};
pub(crate) const QUICK_FILE_LIMIT: usize = 50;
use layout::{Metrics, QueryGate, format_selected};
pub(crate) use page::{empty_folder_message, folder_search_message};
pub use page::{SearchPage, SearchPageAction, SearchPageEvent};
pub use page_state::{
    PageOpenPlan, PageOpenRequest, PageStatus, ResultIdentity, plan_page_open,
};
use std::{cell::RefCell, collections::HashMap, rc::Rc, time::Duration};

#[derive(Clone, Debug)]
pub enum SearchEvent {
    Submit(SavedSearch),
    /// A launcher edit can show live results without recording a query.
    Preview(SavedSearch),
    /// Reorder the accepted query without publishing or restoring the editor draft.
    Sort(SavedSearch),
    Cancel,
    /// A complete edit invalidates prior requests before debounce or validation.
    Edited,
    ClearHistory,
}
/// File actions are captured by the host. This component never resolves paths or performs writes.
pub type QuickClick = Rc<dyn Fn(&ClickEvent, bool, f32, &mut crate::Browser, &mut Context<crate::Browser>)>;
pub type QuickContext = Rc<dyn Fn(Point<Pixels>, &mut Window, &mut crate::Browser, &mut Context<crate::Browser>)>;
pub type QuickFolder = Rc<dyn Fn(usize, &mut crate::Browser, &mut Context<crate::Browser>)>;
pub(crate) struct InlinePrimary {
    pub primary_id: fm_contracts::RowId,
    pub primary_file: fm_contracts::LocatedFile,
    pub row_id: fm_contracts::RowId,
    pub file: fm_contracts::LocatedFile,
    pub selected: bool,
    pub available: bool,
    pub name: String,
    pub kind: String,
    pub parent: String,
}
struct AppLaunch {
    request: u64,
    token: launcher_apps::AppToken,
    cancel: fm_contracts::Cancel,
}

impl Drop for AppLaunch {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

pub struct QuickRow {
    pub(crate) file: fm_contracts::LocatedFile,
    pub(crate) actor_index: usize,
    pub(crate) is_dir: bool,
    pub(crate) entry: fm_contracts::Entry,
    pub(crate) select: Option<crate::semantic::Command>,
    pub(crate) excerpt: Option<crate::body_content::Hit>,
    pub title_matches: Vec<std::ops::Range<usize>>,
    pub context: Option<QuickContext>,
    pub key: String,
    pub title: String,
    pub location: String,
    /// Only a host-validated, currently accepted result may expose this action.
    pub narrow: Option<QuickFolder>,
    pub kind: String,
    pub selected: bool,
    pub icon: Option<AnyElement>,
    /// Host selection/opening preference handler. Enter/UIA Open remains separate.
    pub click: Option<QuickClick>,
    pub open: Option<crate::semantic::Command>,
    pub reveal: Option<crate::semantic::Command>,
    pub copy_path: Option<crate::semantic::Command>,
    pub open_with: Option<crate::semantic::Command>,
    pub properties: Option<crate::semantic::Command>,
}
/// Short path label + full tooltip; only the authoritative host supplies it.
#[derive(Clone)]
pub(crate) struct QuickFolderChip {
    pub label: String,
    pub full_path: String,
    pub clear: crate::semantic::Command,
}
/// Catalog identities are supplied by the integration owner; no private command definitions.
#[derive(Clone, Copy)]
pub struct FilterCommands {
    pub apply: CommandId,
    pub clear_current: CommandId,
    pub clear_all: CommandId,
}
#[derive(Clone)]
enum Action {
    StartScopedBody,
    Popup(Flyout),
    Submit,
    Cancel,
    Reset,
    ClearCurrent(Flyout),
    ClearQuery,
    Scope(&'static str),
    Flag(&'static str),
    Category(String),
    Sort(SortColumn),
    Direction(bool),
    Format(&'static str),
    Extension{value:String,toggle:bool},
    Size(&'static str),
    Date(&'static str),
    SizeUnit(usize, SizeUnit),
    DateMode(DateMode),
    Calendar(usize),
    CalendarMonth(i32),
    CalendarDay(String),
    Recall(SavedSearch),
    Suggest(Suggestion),
    ClearHistory,
    QuickFilter(quick_filters::Change),
    QuickFilterAdvanced,
    QuickFilterDone,
    QuickFilterBack,
    Page {
        page: WeakEntity<SearchPage>,
        source: ResultIdentity,
        offset: usize,
    },
    Host(Option<crate::semantic::Command>),
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Quiet,
    Primary,
    Choice,
    Menu,
    Pill,
    Footer,
    Tab,
    Icon,
    QuickChoice,
    QuickLink,
}
pub struct SearchPanel {
    pub draft: SavedSearch,
    committed: Option<SavedSearch>,
    matching_defaults: Flags,
    app_worker: launcher_apps::Worker,
    app_launch: Option<AppLaunch>,
    app_epoch: u64,
    app_saved: Option<SavedSearch>,
    app_poll: Option<Task<()>>,
    app_privacy: (bool, Vec<fm_contracts::FileId>),
    app_order: Option<crate::search_order_bridge::Effective>,
    sort_preference: fm_query::ordering::SearchSort,
    // A column chosen on this page takes precedence over smart search ranking.
    explicit_page_order: bool,
    query: Entity<Input>,
    folder: Entity<Input>,
    extensions: Entity<Input>,
    size: Entity<Input>,
    size_min: Entity<Input>,
    size_max: Entity<Input>,
    size_editor: SizeEditor,
    date_editor: DateEditor,
    filter_only: bool,
    recycle_filter: bool,
    modified: Entity<Input>,
    date_start: Entity<Input>,
    date_end: Entity<Input>,
    calendar: Option<usize>,
    calendar_month: crate::ui_calendar::Month,
    theme: Entity<ThemeSnapshot>,
    categories: Vec<Category>,
    history: History,
    history_enabled: bool,
    suggestions_enabled: bool,
    surface: Surface,
    active: bool,
    busy: bool,
    popup: Option<Flyout>,
    popup_epoch: u64,
    popup_animation: ui_style::PopupAnimation,
    filter_checkpoint: Option<SavedSearch>,
    filter_commands: Option<FilterCommands>,
    popup_return_focus: Option<String>,
    choice_focus: Vec<FocusHandle>,
    popup_choice_groups: std::collections::BTreeMap<&'static str, ui_style::ChoiceGroup>,
    category_scroll: ScrollHandle,
    category_keys: Vec<String>,
    quick_viewport: compact::ScrollState<(u64, u64)>,
    popup_scroll: ScrollHandle,
    command_popup:Option<command_popups::State>,
    popup_host_anchor:Option<(Flyout,Bounds<Pixels>)>,
    popup_anchors:Rc<RefCell<std::collections::BTreeMap<&'static str,Bounds<Pixels>>>>,
    focus_scroll_request: Rc<RefCell<Option<String>>>,
    quick_scroll: ScrollHandle,
    quick_rail: quick_scrollbar::Rail,
    quick_shell: quick_window::ShellState,
    quick_manual_size: bool,
    quick_manual_height: Option<f32>,
    quick_size_frozen: bool,
    quick_last_height: Option<f32>,
    quick_popup_height: f32,
    quick_result_entry: ui_style::PopupAnimation,
    quick_results_visible: bool,
    host_menu_requested: bool,
    quick_result_summary: String,
    quick_folder_chip: Option<QuickFolderChip>,
    pub(crate) content_projection: quick_modes::Projection,
    pub(crate) content_menu:quick_modes::Menu,
    pub(crate) quick_more_pending: bool,
    quick_details: inline_details::Intent<fm_contracts::Ticket>,
    quick_details_view: Option<inline_details::View<fm_contracts::Ticket>>,
    quick_details_primary: Option<InlinePrimary>,
    quick_details_fit: Option<inline_details::Split>,
    quick_details_slot: Option<f32>,
    quick_filter_advanced: bool,
    quick_filter_scroll: ScrollHandle,
    quick_navigation: quick_navigation::QuickNavigation<(fm_contracts::Ticket, u64)>,
    quick_actor_order: Vec<usize>,
    quick_interaction: quick_interaction::Interaction,
    focused_control: Option<String>,
    hovered_result: Option<String>,
    quick_page_size: usize,
    quick_context: Option<(
        Point<Pixels>,
        String,
        Vec<(CommandId, Option<crate::semantic::Command>)>,
    )>,
    notice: String,
    filter_adjustment: String,
    controls: HashMap<String, FocusHandle>,
    subscriptions: Vec<Subscription>,
    focus_subscriptions: HashMap<String, Subscription>,
    pending_focus: Option<String>,
    frame: Option<crate::semantic::Frame>,
    surface_width: Option<f32>,
    gate: QueryGate,
    debounce: Option<Task<()>>,
    host: Option<WeakEntity<crate::Browser>>,
    folder_field_session: Option<u64>,
    local_scope_owner: Option<(WeakEntity<crate::Browser>, u64)>,
    settings: Option<crate::semantic::Command>,
    close: Option<crate::semantic::Command>,
    more: Option<crate::semantic::Command>,
}
impl EventEmitter<SearchEvent> for SearchPanel {}
impl SearchPanel {
    pub fn new(query: Entity<Input>, theme: Entity<ThemeSnapshot>, cx: &mut Context<Self>) -> Self {
        query.update(cx, |i, _| {
            i.focus = i.focus.clone().tab_index(0).tab_stop(true);
            i.search_context_menu = true;
        });
        let make = |label: &str, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut i = Input::new(label, theme.clone(), cx);
                i.focus = i.focus.clone().tab_index(0).tab_stop(true);
                i
            })
        };
        let folder = make(fm_settings::localization::tr("指定目录（可选）"), cx);
        let extensions = make("pdf;docx;txt", cx);
        let size = make(">100mb / 10mb..50mb", cx);
        // Input resolves its placeholder from the current catalog at paint time.
        let size_min = make("不限", cx);
        let size_max = make("不限", cx);
        let modified = make("today / 7days / YYYY-MM-DD..YYYY-MM-DD", cx);
        let date_start = make("YYYY-MM-DD", cx);
        let date_end = make("YYYY-MM-DD", cx);
        // The date editor and calendar action share one border, as in CalendarDatePicker.
        for input in [&date_start, &date_end] {
            input.update(cx, |i, _| i.chrome = false);
        }
        let mut subscriptions = Vec::new();
        for input in [
            &folder,
            &extensions,
            &size,
            &size_min,
            &size_max,
            &modified,
            &date_start,
            &date_end,
        ] {
            subscriptions.push(cx.subscribe(input, |s, _, _: &Submitted, cx| {
                s.submit_query(false, cx);
            }));
            subscriptions.push(cx.observe(input, |s, _, cx| s.query_changed(cx)));
        }
        subscriptions.push(cx.observe(&query, |s, _, cx| s.query_changed(cx)));
        subscriptions.push(cx.subscribe(&query, |panel, _, event: &crate::input::EditMenuChanged, cx| {
            if event.0 {
                panel.cancel_quick_path();
                panel.cancel_popup(false, cx);
                panel.content_menu.open = false;
                panel.quick_context = None;
            }
            cx.notify();
        }));
        let mut gate = QueryGate::default();
        gate.reset("", false);
        Self {
            draft: SavedSearch::default(),
            committed: None,
            matching_defaults: Flags::default(),
            app_worker: launcher_apps::Worker::default(),
            app_launch: None,
            app_epoch: 0,
            app_saved: None,
            app_poll: None,
            app_privacy: Default::default(),
            app_order: None,
            sort_preference: Default::default(),
            explicit_page_order: false,
            query,
            folder,
            extensions,
            size,
            size_min,
            size_max,
            size_editor: SizeEditor::default(),
            date_editor: DateEditor::default(),
            filter_only: false,
            recycle_filter: false,
            modified,
            date_start,
            date_end,
            calendar: None,
            calendar_month: crate::ui_calendar::Month::for_text(""),
            theme,
            categories: Category::defaults(),
            history: History::default(),
            history_enabled: true,
            suggestions_enabled: true,
            surface: Surface::Local,
            active: false,
            busy: false,
            popup: None,
            popup_epoch: 0,
            popup_animation: ui_style::PopupAnimation::default(),
            filter_checkpoint: None,
            filter_commands: None,
            popup_return_focus: None,
            choice_focus: Vec::new(),
            popup_choice_groups: Default::default(),
            category_scroll: ScrollHandle::new(),
            category_keys: Vec::new(),
            quick_viewport: Default::default(),
            popup_scroll: ScrollHandle::new(),
            command_popup:None,
            popup_host_anchor:None,
            popup_anchors:Default::default(),
            focus_scroll_request: Rc::default(),
            quick_scroll: ScrollHandle::new(),
            quick_rail: quick_scrollbar::Rail::default(),
            quick_shell: Default::default(),
            quick_manual_size: false,
            quick_manual_height: None,
            quick_size_frozen: false,
            quick_last_height:None,
            quick_popup_height: 0.,
            quick_result_entry: Default::default(),
            quick_results_visible: false,
            host_menu_requested: false,
            quick_result_summary: String::new(),
            quick_folder_chip: None,
            content_projection:Default::default(),content_menu:Default::default(),
            quick_more_pending: false,
            quick_details: Default::default(),
            quick_details_view: None,
            quick_details_primary: None,
            quick_details_fit: None,
            quick_details_slot: None,
            quick_filter_advanced: false,
            quick_filter_scroll: ScrollHandle::new(),
            quick_navigation: Default::default(),
            quick_actor_order: Vec::new(),
            quick_interaction: Default::default(),
            focused_control: None,
            hovered_result: None,
            quick_page_size: 1,
            quick_context: None,
            notice: String::new(),
            filter_adjustment: String::new(),
            controls: HashMap::new(),
            subscriptions,
            focus_subscriptions: HashMap::new(),
            pending_focus: None,
            frame: None,
            surface_width: None,
            gate,
            debounce: None,
            host: None,
            folder_field_session: None,
            local_scope_owner: None,
            settings: None,
            close: None,
            more: None,
        }
    }
    pub fn filter_commands(&self) -> Option<FilterCommands> { self.filter_commands }
    pub(crate) fn bind_local_scope_owner(&mut self, host: WeakEntity<crate::Browser>, session: u64) {
        self.local_scope_owner=Some((host,session));
    }
    /// A workspace move rebuilds window-local GPUI inputs only when no editor transaction is live.
    pub fn can_rehost(&self, cx: &App) -> bool {
        self.popup.is_none() && self.calendar.is_none() && self.debounce.is_none() && !self.composing(cx)
    }
    pub fn configure_filter_commands(&mut self, commands: FilterCommands, cx: &mut Context<Self>) {
        self.filter_commands = Some(commands);
        cx.notify();
    }
    /// Use the host frame and the same five input entities; never make a second semantic tree.
    pub fn render_local_in_frame(
        panel: &Entity<Self>,
        frame: &crate::semantic::Frame,
        cx: &mut App,
    ) -> crate::semantic::Semantic {
        Self::render_structured_in_frame(panel, frame, Surface::Local, cx)
    }
    /// Full search-tab editor, backed by that page's own entity and host Session.
    pub fn render_page_in_frame(
        panel: &Entity<Self>,
        frame: &crate::semantic::Frame,
        cx: &mut App,
    ) -> crate::semantic::Semantic {
        Self::render_structured_in_frame(panel, frame, Surface::Page, cx)
    }
    fn render_structured_in_frame(
        panel: &Entity<Self>,
        frame: &crate::semantic::Frame,
        surface: Surface,
        cx: &mut App,
    ) -> crate::semantic::Semantic {
        panel.update(cx, |s, cx| {
            if s.surface != surface {s.surface_width=None;}
            s.surface = surface;
            s.query.update(cx, |i, cx| {
                let role=if surface==Surface::Page {crate::input::InputRole::ChromeField}else{crate::input::InputRole::LocalQuery};
                if i.role != role {
                    i.role = role;
                    i.chrome = true;
                    cx.notify();
                }
            });
            s.frame = Some(frame.clone());
            s.set_active(true, cx);
        });
        // Give the entity a bounded flex parent before it resolves percentage widths.
        crate::semantic::element(
            div().w_full().min_w_0().flex().flex_col().child(panel.clone()),
            layout::structured_body_semantic_root(surface),
            1,
            fm_platform_windows::accessibility::Role::Group,
            fm_settings::localization::tr("搜索"),
            None,
            None,
            frame,
        )
    }
    /// Compatibility entry for the old host call site. New hosts mount this on the search surface.
    pub fn render_in_frame(
        panel: &Entity<Self>,
        frame: &crate::semantic::Frame,
        cx: &mut App,
    ) -> crate::semantic::Semantic {
        Self::render_local_in_frame(panel, frame, cx)
    }
    /// The host supplies real result metadata/icons and captured routes; no visible-row query.
    pub fn render_quick_card(
        panel: &Entity<Self>,
        frame: &crate::semantic::Frame,
        rows: Vec<QuickRow>,
        summary: &str,
        w: &mut Window,
        cx: &mut App,
    ) -> crate::semantic::Semantic {
        // Compatibility for the supplied shared adapter: never parse its summary.
        Self::quick_card(panel, frame, rows, summary, None, None, None, w, cx)
    }
    pub(crate) fn render_quick_card_with_status(
        panel: &Entity<Self>,
        frame: &crate::semantic::Frame,
        rows: Vec<QuickRow>,
        status: &crate::host_search::QuickResultStatus,
        error: Option<&str>,
        inspector: Option<(fm_contracts::LocatedFile, AnyElement)>,
        w: &mut Window,
        cx: &mut App,
    ) -> crate::semantic::Semantic {
        Self::quick_card(
            panel,
            frame,
            rows,
            &status.label(),
            Some(status),
            error,
            inspector,
            w,
            cx,
        )
    }
    fn quick_card(
        panel: &Entity<Self>,
        frame: &crate::semantic::Frame,
        mut rows: Vec<QuickRow>,
        summary: &str,
        status: Option<&crate::host_search::QuickResultStatus>,
        error: Option<&str>,
        inspector: Option<(fm_contracts::LocatedFile, AnyElement)>,
        w: &mut Window,
        cx: &mut App,
    ) -> crate::semantic::Semantic {
        let body = panel.update(cx, |s, cx| {
            s.surface = Surface::Quick;
            s.query.update(cx, |i, cx| {
                if i.role != crate::input::InputRole::QuickQuery {
                    i.role = crate::input::InputRole::QuickQuery;
                    i.chrome = false;
                    cx.notify();
                }
            });
            s.frame = Some(frame.clone());
            // Visibility belongs to the Browser; paint must not resume a hidden query.
            let t = s.theme.read(cx).clone();
            let roles = ui_style::Metrics::new(&t);
            let m = s.metrics(w, cx);
            let (style,_) = result_style(&t,m.viewport_width);
            let composing = s.composing(cx);
            let error = error.filter(|_| !composing);
            let typed_path = s.typed_quick_path(cx);
            let draft = s.snapshot(cx);
            let show_results = !composing && !typed_path
                && (!quick_scope::idle(true, &draft) || error.is_some());
            // A keystroke can change the editor before the host advances its generation.
            let accepted = s.committed.as_ref() == Some(&draft)
                && status.is_some_and(|status| !status.loading
                    && status.view_query_generation == Some(status.query_generation)
                    && status.ticket.is_some_and(|ticket| ticket.session == status.session));
            let closing = s.quick_size_frozen;
            let indexed_count = if show_results && (accepted || closing) { rows.len().min(QUICK_FILE_LIMIT) } else { 0 };
            rows.truncate(indexed_count);
            let show_more = (s.more.is_some() || s.quick_more_pending) && show_results && accepted
                && error.is_none() && s.popup.is_none() && status.is_some_and(|v| v.total > 0);
            let limit = quick_window::height_limit(w, m.gap).unwrap_or_else(|| {
                w.display(cx).map_or(compact::WINDOW_LIMIT, |display| {
                    compact::height_limit(f32::from(display.bounds().bottom()) / w.content_scale(),
                        f32::from(w.bounds().top()) / w.content_scale(), m.gap)
                })
            });
            let extra_count = if show_results { s.content_projection.additional.len() } else { 0 };
            let snippet_height:f32=rows.iter().filter_map(|r|r.excerpt.as_ref())
                .chain(s.content_projection.additional.iter().take(extra_count).map(|x|&x.hit))
                .map(|h|quick_modes::excerpt_height(&t,h.visible_line_count(s.content_projection.line_limit))).sum();
            let notice_height = if !s.filter_message().is_empty() && s.popup.is_none() {
                (t.details_font_size * 1.5).ceil() * 2. + m.gap / 2.
            } else { 0. };
            let body_only = s.content_projection.mode == fm_settings::search_preferences::GlobalSearchMode::Text;
            let pending_files = show_results && !accepted && error.is_none()
                && status.is_some_and(|v| matches!(v.index_progress, QuickIndexProgress::Ready | QuickIndexProgress::Updating));
            // Display an already accepted app query independently of a slow
            // file index, unless files can outrank it in the user's order.
            let apps = if show_results && !body_only && (!pending_files || closing
                || quick_scope::apps_first(&draft, s.app_order.as_ref()))
            {
                s.display_app_section(&draft, cx)
            } else { None };
            let mut app_rows = Vec::new();
            if let Some(apps) = apps.as_ref() {
                let mut separate_count = 0;
                for (index, app) in apps.rows.iter().enumerate() {
                    let mirror = rows.iter().position(|row| row.open.is_some() && app.mirrors(&row.file));
                    if let Some(position) = mirror {
                        if apps.open_token(index).is_none() { continue; }
                        app_rows.push((index, Some(rows.remove(position))));
                    } else if separate_count < layout::QUICK_APP_SLOTS {
                        app_rows.push((index, None));
                        separate_count += 1;
                    } else {
                        continue;
                    }
                    rows.retain(|row| !app.represents_squirrel_file(&row.file));
                }
            }
            let presented = rows.len();
            let app_count = app_rows.len();
            let has_app_matches = app_count > 0;
            let body_notice=(!s.content_projection.notice.is_empty() && show_results
                && s.content_projection.mode!=fm_settings::search_preferences::GlobalSearchMode::Files)
                .then(||s.content_projection.notice.clone());
            let body_notice_height = body_notice.as_ref().map_or(0., |_| (roles.quick_details_size * 1.4).ceil() + m.gap / 2.);
            let summary_height = s.quick_summary_height(m, cx) + body_notice_height;
            let app_position = if has_app_matches {
                let preferences = crate::shared_preferences::entity(cx);
                quick_scope::app_position(&preferences.read(cx).prefs, &draft,
                    rows.iter().map(|row| (row.title.as_str(), row.is_dir)))
            } else { presented };
            let sections = result_layout::indexed_sections(rows[..app_position].iter().map(|row| row.is_dir))
                .into_iter().flatten().chain(result_layout::indexed_sections(
                    rows[app_position..presented].iter().map(|row| row.is_dir))
                    .into_iter().flatten().map(|(index, kind)| (app_position + index, kind)))
                .collect::<Vec<_>>();
            let section_height = quick_section_height(style);
            let empty = show_results && indexed_count == 0 && extra_count == 0;
            let feedback = status.filter(|_| !composing && !typed_path).and_then(|status| {
                if body_only {
                    return (empty && body_notice.is_none()).then(|| {
                        if s.content_projection.completed {
                            QuickFeedback::new(ui_catalog::Glyph::Document, "未找到正文匹配")
                        } else {
                            QuickFeedback::new(ui_catalog::Glyph::Refresh, "正在搜索…")
                        }
                    });
                }
                let pending = show_results && !accepted;
                let mut state = quick_feedback::file_feedback(status.index_progress, empty || pending, accepted, status.partial, status.total);
                if state == Some(quick_feedback::Feedback::Empty) {
                    if has_app_matches { return None; }
                    if s.app_worker.pending() && s.app_saved.as_ref().is_some_and(|query|
                        launcher_apps::search_text(query, s.app_privacy.0).is_some()) {
                        state = Some(quick_feedback::Feedback::Searching);
                    }
                }
                if let Some(error) = error
                    && !matches!(status.index_progress, QuickIndexProgress::Building | QuickIndexProgress::Unavailable)
                {
                    return Some(QuickFeedback::failure(error));
                }
                state.map(|state| QuickFeedback::files(state, has_app_matches, error))
            });
            let file_count = status.filter(|_| accepted).map(|status| {
                let total = status.total.max(indexed_count);
                if status.partial { format!("{total}+") } else { total.to_string() }
            });
            let combined_count = (show_results
                && s.content_projection.mode == fm_settings::search_preferences::GlobalSearchMode::Both
                && (s.content_projection.completed || s.content_projection.body_matches > 0)).then(|| {
                let body = s.content_projection.body_matches.to_string();
                match &file_count {
                    Some(files) => fm_settings::localization::format(
                        "文件 {} · 正文 {}", &[("0", files.clone()), ("1", body)]),
                    None => fm_settings::localization::format("正文 {}", &[("0", body)]),
                }
            }).or_else(|| {
                // File totals do not include the separate launchable app rows.
                if !has_app_matches || presented == 0 { return None; }
                let files = file_count.clone()?;
                Some(fm_settings::localization::format("文件 {} · 应用 {}",
                    &[("0", files), ("1", app_count.to_string())]))
            });
            s.quick_result_summary = if let Some(feedback) = &feedback {
                feedback.title.clone()
            } else if status.is_some() && !show_results {
                fm_settings::localization::tr("输入关键词或设置筛选条件开始搜索").into()
            } else if body_only {
                body_notice.clone().unwrap_or_else(|| fm_settings::localization::format(
                    "{} 个结果", &[("0", extra_count.to_string())]))
            } else if has_app_matches && empty {
                fm_settings::localization::format("{} 个结果", &[("0", app_count.to_string())])
            } else if let Some(count) = &combined_count {
                count.clone()
            } else {
                summary.to_owned()
            };
            let advanced = s.popup == Some(Flyout::Matching) && s.quick_filter_advanced;
            let has_rows = presented > 0 || extra_count > 0 || has_app_matches;
            let min_results = if has_rows { style.row + section_height } else { 0. };
            let popup_limit = (limit - style.chrome_height() - if advanced { 0. } else { min_results }).max(0.);
            let popup_height = match s.popup {
                Some(Flyout::Suggestions) => style.popup_height(
                    fm_settings::localization::suggestions(&s.query.read(cx).buffer.text,
                        &s.history, &s.categories).len(), m.filter),
                Some(Flyout::History) => style.popup_height(s.quick_history_rows().count().clamp(1, 6), m.control)
                    + (m.filter - (style.details * 1.5).ceil()).max(0.),
                Some(Flyout::Matching) if advanced => popup_limit.min(440.),
                Some(Flyout::Matching) => s.quick_filter_height(m, &s.quick_result_summary, w, cx),
                Some(_) => style.popup_height(6, m.control),
                None => 0.,
            }.min(popup_limit);
            s.quick_popup_height = popup_height;
            let header_extras = popup_height + notice_height + summary_height;
            let height_budget = if s.quick_manual_size {
                s.quick_manual_height.unwrap_or_else(|| f32::from(w.viewport_size().height))
            } else {
                limit
            };
            let footer_history = !composing && !show_results && !s.content_menu.open
                && s.history_enabled && !s.history.entries().is_empty();
            let footer_has_content = feedback.is_some() || has_app_matches || footer_history
                || (accepted && indexed_count > 0)
                || (extra_count > 0 && (s.content_projection.completed || combined_count.is_some()));
            let show_footer = show_more || (footer_has_content && !typed_path && s.popup.is_none()
                && height_budget >= style.chrome_height() + header_extras + min_results + style.footer_height());
            let footer_height = if show_footer { style.footer_height() } else { 0. };
            let shell_padding = style.vertical_padding();
            let extras = header_extras + footer_height;
            let inline_feedback = feedback.as_ref().filter(|_| !show_footer && !advanced);
            let inline_height = inline_feedback.map_or(0., |_| style.status_height());
            let content_height = if advanced { 0. } else {
                (presented + app_count + extra_count) as f32 * style.row + snippet_height + inline_height
                    + (sections.len() + usize::from(extra_count > 0) + usize::from(has_app_matches)) as f32 * section_height
            };
            let results_visible = has_rows && !advanced;
            if results_visible && !s.quick_results_visible && !closing {
                s.quick_result_entry.begin();
            }
            s.quick_results_visible = results_visible;
            let visible_headings = sections.iter().filter(|(index, _)| {
                let preceding_apps = if *index >= app_position { app_count } else { 0 };
                *index + preceding_apps < compact::VISIBLE_ROWS
            }).count()
                + usize::from(has_app_matches && app_position < compact::VISIBLE_ROWS)
                + usize::from(extra_count > 0 && presented + app_count < compact::VISIBLE_ROWS);
            let heading_space = visible_headings as f32 * section_height;
            let interaction_query = (results_visible && !closing && s.popup.is_none()).then_some(draft);
            let side_open = s.quick_interaction.query == interaction_query && s.quick_side_open(cx);
            let mut extent = compact::Extent::for_content(style, limit, extras, content_height, heading_space);
            let viewport_height=f32::from(w.viewport_size().height);
            let sizing=quick_window::native_sizing(w);
            if sizing && s.quick_last_height.is_some_and(|h|(h-viewport_height).abs()>1.) {
                s.quick_manual_size=true;
                s.quick_manual_height=Some(viewport_height);
            }
            s.quick_last_height=Some(viewport_height);
            if s.quick_manual_size {
                let baseline=*s.quick_manual_height.get_or_insert(viewport_height);
                let minimum=if s.popup.is_some() {
                    (style.chrome_height()+popup_height+2.*m.gap).min(limit)
                }else{style.header_height()};
                let available=if sizing||s.quick_size_frozen {viewport_height}else{baseline.max(minimum)};
                extent.fit_manual(style, available, extras);
            } else if s.quick_size_frozen {
                extent.fit_manual(style, viewport_height, extras);
            } else if pending_files && s.popup.is_none() && viewport_height > extent.window_height {
                extent.fit_manual(style, viewport_height.min(limit), extras);
            }
            if side_open && !sizing {
                let minimum = style.chrome_height() + extras + s.quick_side_min_height(&t,cx);
                extent.fit_manual(style, extent.window_height.max(minimum.min(limit)), extras);
            }
            let overlay_height = s.quick_mode_menu_height(&t).max(s.query.read(cx).edit_menu_height(cx));
            if overlay_height > 0. && !sizing && !s.quick_size_frozen {
                // Dropdowns overlay the results. A short window can grow to
                // fit the menu without changing the list or footer geometry.
                extent.window_height = extent.window_height.max((style.chrome_height() + overlay_height).min(limit));
            }
            // An auto-sized one-result window must leave room for the host menu.
            // Keep rows unchanged; reserve only temporary blank canvas and shrink back on dismissal.
            if !s.quick_manual_size {
                let menu_metrics=crate::chrome_ui::metrics(&t);
                let minimum=menu_metrics.menu_height*7.+2.*crate::chrome_ui::popup_padding(&t)+18.;
                extent.window_height=context_visibility::window_height(extent.window_height,limit,s.host_menu_requested||s.quick_context.is_some(),minimum);
            }
            s.quick_page_size = extent.page_rows;
            let offset = s.quick_scroll.offset();
            let offset_y = s.quick_viewport.offset(
                status.map(|v| (v.session, v.query_generation)), f32::from(offset.y), extent.scroll_limit);
            if (f32::from(offset.y) - offset_y).abs() > 0.5 {
                s.quick_scroll.set_offset(point(px(0.), px(offset_y)));
            }
            // Resize the popup's client area, preserving width and top-left position.
            // Growth uses display space, never the previously shrunken viewport.
            if !s.quick_size_frozen && !sizing
                && (f32::from(w.viewport_size().height) - extent.window_height).abs() > 1. {
                crate::ui_scale::resize_content(w, size(w.viewport_size().width, px(extent.window_height)));
            }
            let outer_radius = if roles.card_radius > 0. {
                ui_style::CornerRadii::new(&t).surface.max(12.)
            } else {
                0.
            };
            s.quick_shell.sync(w, outer_radius);
            let mut results = div()
                .id("quick-search-results")
                .min_h_0()
                .flex_shrink_0()
                .h(px(extent.result_height))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .track_scroll(&s.quick_scroll)
                .when(extent.scroll_limit > 0., |results| results.pr(px(12.)));
            let rail = s.quick_rail.render(&s.quick_scroll, extent.scroll_limit,
                status.map(|v| (v.session, v.query_generation)), s.content_projection.mode, &t, cx);
            let query = status.filter(|_| show_results).and_then(|v| v.ticket.filter(|ticket| {
                ticket.session == v.session && v.view_query_generation == Some(v.query_generation)
            }).map(|ticket| (ticket, v.query_generation)));
            let ready = show_results && accepted && error.is_none() && !advanced;
            if s.quick_navigation.sync(query, ready) {
                s.clear_quick_focus_scroll();
            }
            if let Some(query) = query {
                if s.quick_navigation.observe(query, status.and_then(|v| v.primary_index)) {
                    s.clear_quick_focus_scroll();
                }
            }
            let complete = status.is_some_and(|v| indexed_count == v.total.min(QUICK_FILE_LIMIT));
            let available = s.quick_navigation.target().and_then(|index| {
                rows.iter().chain(app_rows.iter().filter_map(|(_, row)| row.as_ref()))
                    .find(|row| row.actor_index == index)
            })
                .is_some_and(|row| row.open.is_some());
            let reveal = query.and_then(|query| s.quick_navigation.consume(
                query, status.and_then(|v| v.primary_index), complete, available,
            ));
            let body_width = m.viewport_width - 2. * style.inset() - 2.;
            let details_scale = (roles.quick_details_size / 12.).max(1.);
            let fit = inline_details::split(body_width,
                extent.result_height.min((viewport_height - style.chrome_height()).max(0.)), details_scale);
            let chip = s.quick_folder_chip.as_ref().map(|chip|
                s.quick_chip_width(chip, m, w, cx).unwrap_or(m.control));
            s.quick_details_slot=inline_details::header_slot(body_width, body_width-2.*style.row_padding(),
                m.control,chip,m.gap/2.,details_scale);
            s.quick_details_fit = if ready && query.is_some() && s.popup.is_none()
                && !s.host_menu_requested && s.quick_context.is_none() && s.quick_details_slot.is_some()
                { fit } else { None };
            let details_view = s.quick_details_view.filter(|v|
                query == Some((v.query.ticket, v.query.generation))
                    && status.and_then(|x| x.revision) == Some(v.revision));
            s.quick_details_fit = s.quick_details_fit.filter(|_| details_view.is_some());
            let details_fit = s.quick_details_fit;
            let details_control_enabled = details_view.is_some_and(|view|
                s.quick_details_primary.is_some() || s.quick_details.is_open_for(view.query));
            if (details_fit.is_none() || !details_control_enabled)
                && s.controls.get("quick-inline-details").is_some_and(|focus| focus.is_focused(w)) {
                w.focus(&s.query.read(cx).focus);
            }
            let side_width = quick_interaction::pane_width(body_width, m.gap);
            let list_width = if side_open {
                body_width - side_width - m.gap
            } else if let (Some(view), Some(split)) = (details_view, details_fit)
                && s.quick_details.is_open_for(view.query)
            {
                split.list
            } else {
                body_width
            };
            let list_width = list_width - if extent.scroll_limit > 0. { 12. } else { 0. };
            let mut headings = sections.iter().copied().enumerate().peekable();
            let mut scroll_slots = [None; QUICK_FILE_LIMIT];
            let mut child_slot = 0;
            s.quick_actor_order.clear();
            let path_result = query.filter(|_| ready).zip(status.and_then(|v| v.revision))
                .map(|((ticket, query_generation), revision)| ResultIdentity { ticket, query_generation, revision });
            s.quick_interaction.begin_projection(interaction_query, path_result);
            if !advanced {
                let mut visual_candidates = Vec::with_capacity(
                    rows.len() + app_rows.len() + s.content_projection.additional.len(),
                );
                let host_present = s.host.is_some();
                let mut file_peek = rows.iter();
                for index in 0..=presented {
                    if index == app_position && has_app_matches && let Some(apps) = apps.as_ref() {
                        let mut app_slot = 0usize;
                        for (app_index, mirror) in &app_rows {
                            if let Some(row) = mirror {
                                let focus_key = format!("quick-result-{}", row.actor_index);
                                visual_candidates.push(quick_interaction::VisualCandidate {
                                    key: row.key.clone(),
                                    openable: row.open.is_some() && host_present,
                                    host_selected: row.selected,
                                    focused: s.controls.get(&focus_key).is_some_and(|f| f.is_focused(w)),
                                });
                            } else {
                                let app = &apps.rows[*app_index];
                                let row_key = app.row_key();
                                let focus_key = format!("quick-app-label-{app_slot}");
                                visual_candidates.push(quick_interaction::VisualCandidate {
                                    key: row_key,
                                    openable: apps.open_token(*app_index).is_some(),
                                    host_selected: false,
                                    focused: s.controls.get(&focus_key).is_some_and(|f| f.is_focused(w)),
                                });
                                app_slot += 1;
                            }
                        }
                    }
                    let Some(row) = file_peek.next() else { break; };
                    let focus_key = format!("quick-result-{}", row.actor_index);
                    visual_candidates.push(quick_interaction::VisualCandidate {
                        key: row.key.clone(),
                        openable: row.open.is_some() && host_present,
                        host_selected: row.selected,
                        focused: s.controls.get(&focus_key).is_some_and(|f| f.is_focused(w)),
                    });
                }
                if extra_count > 0 {
                    for (i, hit_row) in s.content_projection.additional.iter().enumerate() {
                        let key = format!(
                            "body:{}-{}",
                            hit_row.hit.file.id.volume, hit_row.hit.file.id.object
                        );
                        let focus_key = format!("quick-body-{i}");
                        visual_candidates.push(quick_interaction::VisualCandidate {
                            key,
                            openable: true,
                            host_selected: false,
                            focused: s.controls.get(&focus_key).is_some_and(|f| f.is_focused(w)),
                        });
                    }
                }
                s.update_quick_visual_selected(&visual_candidates, w, cx);
            }
            if !advanced {
                let mut files = rows.into_iter();
                let mut app_rows = app_rows.into_iter();
                for index in 0..=presented {
                    if index == app_position && has_app_matches && let Some(apps) = apps.as_ref() {
                        results = results.child(quick_section(result_layout::Section::Apps, 4, style, &t, frame));
                        child_slot += 1;
                        let mut app_slot = 0;
                        for (app_index, mirror) in app_rows.by_ref() {
                            let line = if let Some(mut row) = mirror {
                                let app = &apps.rows[app_index];
                                row.title.clone_from(&app.label);
                                row.title_matches.retain(|range| range.end <= row.title.len());
                                row.kind = fm_settings::localization::tr("应用程序").into();
                                let i = row.actor_index;
                                scroll_slots[i] = Some(child_slot);
                                s.quick_actor_order.push(i);
                                s.render_indexed_quick_row(row, child_slot, list_width, m, w, cx)
                            } else {
                                let line = s.render_app_row(apps, app_index, app_slot, child_slot, list_width, style, m, w, cx);
                                app_slot += 1;
                                line
                            };
                            results = results.child(line);
                            child_slot += 1;
                        }
                    }
                    let Some(row) = files.next() else { break; };
                    if headings.peek().is_some_and(|&(_, (start, _))| start == index) {
                        let (slot, (_, section)) = headings.next().unwrap();
                        results = results.child(quick_section(section, slot, style, &t, frame));
                        child_slot += 1;
                    }
                    scroll_slots[row.actor_index] = Some(child_slot);
                    s.quick_actor_order.push(row.actor_index);
                    results = results.child(s.render_indexed_quick_row(row, child_slot, list_width, m, w, cx));
                    child_slot += 1;
                }
            }
            if !advanced && extra_count > 0 {
                results = results.child(quick_section(result_layout::Section::Contents, 5, style, &t, frame))
                    .children(s.body_rows(child_slot + 1, list_width, m, w, cx));
            }
            if let Some(reveal) = reveal {
                let index = reveal.index;
                if let Some(slot) = scroll_slots.get(index).copied().flatten() {
                    s.quick_scroll.scroll_to_item(slot);
                }
                // Only the original navigation focus follows its accepted row.
                let row_focused = reveal.source_focus.is_some_and(|key| {
                    s.controls.get(&key).is_some_and(|focus| focus.is_focused(w))
                });
                if row_focused {
                    if let Some(focus) = s.controls.get(&format!("quick-result-{index}")).cloned() {
                        w.focus(&focus);
                    }
                }
            }
            if let Some(feedback) = inline_feedback {
                results = results.child(div().flex_none().h(px(inline_height))
                    .px(px(style.row_padding())).flex().items_center().child(feedback.render(&t, frame)));
            }
            let footer = show_footer.then(|| {
                let count = combined_count.or_else(|| {
                    let count = if body_only && s.content_projection.completed && extra_count > 0 {
                        Some(extra_count.to_string())
                    } else {
                        file_count.filter(|_| indexed_count > 0)
                    };
                    count.map(|count| fm_settings::localization::format("{} 个结果", &[("0", count)]))
                });
                let mut left = div().min_w_0().flex_1().flex().items_center().gap(px(style.gap));
                if let Some(feedback) = &feedback {
                    left = left.child(feedback.render(&t, frame));
                }
                if let Some(count) = count.filter(|_| feedback.is_none() || m.viewport_width >= 580.) {
                    left = left.child(div().min_w_0().truncate().text_color(rgb(quick_detail_ink(&t,false)))
                        .child(count));
                } else if feedback.is_none() && has_app_matches {
                    left = left.child(div().min_w_0().truncate().text_color(rgb(quick_detail_ink(&t,false)))
                        .child(fm_settings::localization::tr("应用程序")));
                } else if feedback.is_none() && footer_history {
                    left = left.child(s.button("search-trigger-history", Flyout::History.title(),
                        Action::Popup(Flyout::History), false, Kind::Footer, false, None, m, w, cx));
                }
                let action = if show_more {
                    let waiting = s.quick_more_pending;
                    let label = fm_settings::localization::tr(if waiting { "正在打开搜索页…" }
                        else if s.content_projection.mode == fm_settings::search_preferences::GlobalSearchMode::Both {
                            "查看全部文件结果"
                        } else { "查看全部结果" });
                    Some(s.button("quick-all-results", label, Action::Host(s.more.clone()),
                        false, Kind::Footer, waiting, None, m, w, cx))
                } else if status.is_some_and(|v| v.index_progress == QuickIndexProgress::Unavailable)
                    && s.settings.is_some() && !body_only {
                    Some(s.button("search-settings", fm_settings::localization::tr("设置"),
                        Action::Host(s.settings.clone()), false, Kind::Footer, false, None, m, w, cx))
                } else {
                    None
                };
                let mut hints = div().flex_none().flex().items_center().gap(px(style.gap / 2.))
                    .text_color(rgb(quick_detail_ink(&t, false)));
                if !composing && action.is_none() && !show_results && !s.content_menu.open && m.viewport_width >= 360. {
                    hints = hints.child(quick_keycap("Esc", &t)).child(fm_settings::localization::tr("关闭"));
                } else if results_visible && m.viewport_width >= 580. {
                    let list_active = s.quick_list_active(w, cx);
                    hints = if s.quick_actions_open(cx) {
                        hints.child(quick_keycap("←", &t)).child(fm_settings::localization::tr("返回"))
                    } else {
                        hints.when(!list_active, |d| d.child(quick_keycap("↓", &t)))
                            .child(quick_keycap("Space", &t)).child(fm_settings::localization::tr("预览"))
                            .when(list_active, |d| d.child(quick_keycap("→", &t)).child(fm_settings::localization::tr("操作")))
                    };
                }
                let footer_bg = ui_style::blend(t.sidebar, t.canvas, 0.52);
                div().id("quick-results-continuation").relative().h(px(footer_height + shell_padding)).flex_none()
                    .w_full()
                    .px(px(style.inset() + style.row_padding()))
                    .when(results_visible, |bar| bar.rounded_b(px((outer_radius - 1.).max(0.)))
                        .bg(ui_style::surface(&t, footer_bg))
                        .border_t_1().border_color(quick_hairline(&t)))
                    .flex().items_center().gap(px(style.gap)).text_size(px(roles.quick_details_size))
                    .line_height(relative(1.25))
                    .child(left)
                    .when(action.is_none() || m.viewport_width >= 580., |bar| bar.child(hints))
                    .children(action)
            });
            // Fit only inside today's already-laid-out body. Neither the
            // native resize path nor Extent/Page rows depend on details.
            let actions_open = s.quick_actions_open(cx);
            let side = s.quick_side_body(side_width, extent.result_height, inspector, w, cx)
                .map(|pane| quick_enter(if actions_open { "quick-actions-entry" } else { "quick-preview-entry" },
                    div().h(px(extent.result_height)).min_w_0().min_h_0()
                        .flex().flex_col().overflow_hidden()
                        .when(actions_open, |d| d.w_full())
                        .when(!actions_open, |d| d.w(px(side_width)).flex_none())
                        .child(pane), &t, 2.));
            let result_body = match (side, details_view, details_fit) {
                (Some(side), _, _) if actions_open => side,
                (Some(side), _, _) => div().w_full().h(px(extent.result_height)).min_w_0()
                    .flex().gap(px(m.gap))
                    .child(div().relative().min_w_0().flex_1().child(results).children(rail))
                    .child(side).into_any_element(),
                (None, Some(view), Some(split)) if s.quick_details.is_open_for(view.query) => {
                    let primary = s.quick_details_primary.as_ref();
                    let text = s.quick_details.details(Some(view), Some(split),
                        primary.map(|p| (&p.primary_id, &p.primary_file)),
                        primary.map(|p| inline_details::Candidate {
                            view, row_id: &p.row_id, file: &p.file, selected: p.selected, available: p.available,
                            text: inline_details::Text { name: &p.name, kind: &p.kind, parent: &p.parent },
                        }));
                    let label = fm_settings::localization::tr("属性");
                    let mut details = div().id("quick-inline-detail-card").flex_none().w(px(split.details))
                        .h(px(extent.result_height)).min_w_0().overflow_hidden()
                        .flex().flex_col().gap(px(m.gap)).p(px(m.gap * 1.5))
                        .rounded(px(roles.card_radius)).border_1()
                        .border_color(quick_hairline(&t)).bg(rgb(quick_query_well(&t)))
                        .shadow(vec![ui_style::elevation::control(&t)])
                        .child(div().text_size(px(roles.quick_details_size)).font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(t.muted)).child(label));
                    let accessible_label = if let Some(text) = text {
                        details = details
                            .child(div().min_w_0().line_clamp(2).font_weight(FontWeight::SEMIBOLD).child(text.name.to_owned()))
                            .child(div().min_w_0().line_clamp(1).text_color(rgb(t.muted)).child(text.kind.to_owned()))
                            .child(div().min_w_0().line_clamp(2).text_color(rgb(t.muted)).child(text.parent.to_owned()));
                        format!("{}: {} · {} · {}", label, text.name, text.kind, text.parent)
                    } else { label.to_owned() };
                    let card = crate::semantic::element(details,54148,54100,
                        fm_platform_windows::accessibility::Role::Label,accessible_label,None,None,frame);
                    div().w_full().min_w_0().flex().gap(px(split.gap))
                        .child(div().relative().w(px(split.list)).child(results).children(rail)).child(card).into_any_element()
                }
                _ => div().relative().w_full().child(results).children(rail).into_any_element(),
            };
            let context = s.render_quick_context(m, w, cx);
            let list = div().relative().flex_shrink_0().mx(px(style.inset())).child(result_body);
            let list = if results_visible && !closing {
                quick_enter(s.quick_result_entry.id("quick-result-entry"), list, &t, 3.)
            } else { list.into_any_element() };
            div()
                .relative()
                .id("quick-search-card")
                .capture_key_down(cx.listener(|s, event, w, cx| {
                    s.cancel_quick_path();
                    s.quick_keyboard(event, w, cx);
                }))
                .w_full()
                .h(px(extent.window_height))
                .when(extent.card_height > extent.window_height, |card| card.overflow_y_scroll())
                .min_w_0()
                .flex()
                .flex_col()
                .pt(px(shell_padding))
                .pb(px(if show_footer { 0. } else { shell_padding }))
                .rounded(px(outer_radius))
                .border_1()
                .border_color(quick_hairline(&t))
                .bg(quick_shell_fill(&t))
                .text_color(rgb(t.text))
                .text_size(px(t.details_font_size))
                .font(ui_style::font(&t))
                .child(s.quick_path_input(cx))
                .child(div().flex_shrink_0().px(px(style.inset())).child(panel.clone()))
                .children(body_notice.map(|message| div().flex_none().h(px(body_notice_height))
                    .mx(px(style.inset()+style.row_padding())).flex().items_center().text_color(rgb(t.muted))
                    .child(div().min_w_0().truncate().child(message))))
                .when(content_height > 0., |card| card.child(list))
                .children(footer)
                .child(div().id("quick-drag-edge").absolute().top(px(0.)).left(px(0.))
                    .w_full().h(px(shell_padding)).cursor(CursorStyle::OpenHand)
                    .on_mouse_down(MouseButton::Left, |_, w, cx| {
                        quick_window::begin_geometry(w, None); cx.stop_propagation();
                    }))
                .children((1u8..=8).map(|edge|{
                    let top = matches!(edge,3|4|5);
                    let bottom = matches!(edge,6|7|8);
                    let left = matches!(edge,1|4|7);
                    let vertical = matches!(edge,1|2);
                    let corner = matches!(edge,4|5|7|8);
                    div().id(("quick-resize-edge",u64::from(edge))).absolute()
                        .when(top,|d|d.top_0()).when(bottom,|d|d.bottom_0())
                        .when(left,|d|d.left_0()).when(matches!(edge,2|5|8),|d|d.right_0())
                        .when(vertical,|d|d.top(px(5.)).bottom(px(5.)).w(px(5.)))
                        .when(matches!(edge,3|6),|d|d.left(px(5.)).right(px(5.)).h(px(5.)))
                        .when(corner,|d|d.size(px(6.)))
                        .cursor(if vertical {CursorStyle::ResizeLeftRight} else if corner {CursorStyle::ResizeUpLeftDownRight}
                            else {CursorStyle::ResizeUpDown})
                        .on_mouse_down(MouseButton::Left,cx.listener(move|s,_,w,cx|{
                            if quick_window::begin_geometry(w,Some(edge)){
                                s.quick_manual_size=true;
                                s.quick_manual_height=Some(f32::from(w.viewport_size().height));
                                cx.notify();
                            }
                            cx.stop_propagation();
                        }))
                }))
                .children(context)
        });
        crate::semantic::element(
            body,
            54100,
            1,
            fm_platform_windows::accessibility::Role::Group,
            fm_settings::localization::tr("快速搜索"),
            None,
            None,
            frame,
        )
    }
    pub(crate) fn set_host_menu_requested(&mut self,requested:bool,cx:&mut Context<Self>){
        if self.host_menu_requested!=requested {
            self.cancel_quick_path();
            self.host_menu_requested=requested;self.hovered_result=None;cx.notify();
        }
    }
    pub(crate) fn set_quick_folder_chip(&mut self, chip: Option<QuickFolderChip>) {
        if self.quick_folder_chip.as_ref().map(|chip| &chip.full_path)
            != chip.as_ref().map(|chip| &chip.full_path) {
            self.cancel_quick_path();
        }
        self.quick_folder_chip=chip;
    }
    pub fn quick_actions(
        &mut self,
        host: WeakEntity<crate::Browser>,
        settings: Option<crate::semantic::Command>,
        close: Option<crate::semantic::Command>,
        more: Option<crate::semantic::Command>,
        cx: &mut Context<Self>,
    ) {
        if self.host.is_some() {
            // Availability follows the accepted actor projection on each host render.
            self.more = more;
            return;
        }
        self.host = Some(host);
        self.settings = settings;
        self.close = close;
        self.more = more;
        cx.notify();
    }
    /// Call on tab/window surface changes, including hidden/settings/directory surfaces.
    pub(crate) fn toggle_host_popup(&mut self,kind:Flyout,bounds:Option<Bounds<Pixels>>,cx:&mut Context<Self>) {
        self.cancel_quick_path();
        if self.popup_trigger_open(kind){self.cancel_popup(false,cx);return;}
        self.open_popup(kind,cx);self.popup_host_anchor=bounds.map(|bounds|(kind,bounds));
        self.popup_return_focus = Some(format!("search-trigger-{}", kind.key()));
    }
    pub(crate) fn popup_trigger_open(&self, kind: Flyout) -> bool {
        layout::trigger_owns_popup(self.surface, kind, self.popup)
    }
    pub(crate) fn bind_host_popup_focus(&mut self, kind: Flyout, focus: FocusHandle) {
        self.controls.insert(format!("search-trigger-{}", kind.key()), focus);
    }
    pub(crate) fn update_host_popup_anchor(&mut self,kind:Flyout,bounds:Bounds<Pixels>){
        if self.popup_host_anchor.is_some_and(|(owner,_)|owner==kind){self.popup_host_anchor=Some((kind,bounds));}
    }
    pub(crate) fn dismiss_transient(&mut self,cx:&mut Context<Self>) {
        self.cancel_quick_path();
        self.query.update(cx, |input, cx| input.close_edit_menu(cx));
        self.cancel_popup(false,cx);self.quick_context=None;self.calendar=None;
        self.debounce=None;self.gate.invalidate();self.busy=false;
    }
    pub(crate) fn set_quick_inline_projection(&mut self,
        view: Option<inline_details::View<fm_contracts::Ticket>>, primary: Option<InlinePrimary>) {
        self.quick_details.retain_query(view.map(|v| v.query));
        self.quick_details_view = view;
        self.quick_details_primary = primary;
    }
    pub(crate) fn toggle_quick_details(&mut self,
        displayed: inline_details::View<fm_contracts::Ticket>, current: Option<inline_details::View<fm_contracts::Ticket>>,
        has_primary: bool, cx: &mut Context<Self>) -> bool {
        if !self.active || self.composing(cx) || self.quick_details_view != current
            || self.popup.is_some() || self.host_menu_requested || self.quick_context.is_some()
            || (!has_primary && !self.quick_details.is_open_for(displayed.query))
        { return false; }
        let changed = self.quick_details.toggle(displayed, current, self.quick_details_fit);
        if changed { cx.notify(); }
        changed
    }
    pub(crate) fn set_app_privacy(&mut self, include: bool, hidden: &[fm_contracts::FileId]) {
        if self.app_privacy.0 != include || self.app_privacy.1.as_slice() != hidden {
            self.app_worker.clear_display();
            self.app_privacy = (include, hidden.to_vec());
        }
    }
    /// Rebind only an already accepted, still-current app query; do not
    /// submit the file query, kick discovery, or make stale tokens valid.
    pub(crate) fn refresh_registered_app_order(
        &mut self,
        order: crate::search_order_bridge::Effective,
        cx: &mut Context<Self>,
    ) {
        if self.app_order.as_ref() == Some(&order) { return; }
        self.app_order = Some(order);
        self.app_epoch = self.app_epoch.wrapping_add(1);
        if !self.active || self.surface != Surface::Quick || self.composing(cx) {
            self.app_saved = None;
        }
        cx.notify();
    }
    pub(crate) fn retire_app_query(&mut self) {
        self.app_worker.clear_display();
        self.app_epoch = self.app_epoch.wrapping_add(1);
        self.app_saved = None;
        self.app_launch = None;
    }
    pub(crate) fn accept_app_query(
        &mut self, saved: &SavedSearch, include: bool,
        effective_order: crate::search_order_bridge::Effective, cx: &mut Context<Self>,
    ) {
        self.retire_app_query();
        self.app_order = Some(effective_order);
        if !self.active || !include || self.composing(cx) { return; }
        self.app_saved = Some(saved.clone());
        self.app_worker.refresh_if_due(std::time::Instant::now(), saved, include);
        self.watch_app_jobs(cx);
    }
    pub(crate) fn warm_launcher_apps(&mut self, cx: &mut Context<Self>) {
        if !self.active || self.surface != Surface::Quick || self.composing(cx) { return; }
        self.app_worker.warm_if_due(std::time::Instant::now());
        self.watch_app_jobs(cx);
    }
    fn watch_app_jobs(&mut self, cx: &mut Context<Self>) {
        if !self.app_worker.pending() || self.app_poll.is_some() { cx.notify(); return; }
        self.app_poll = Some(cx.spawn(async move |panel,cx| {
            let mut polls = 0;
            loop {
                let delay = if polls < 3 { 16 } else { 48 };
                polls += 1;
                cx.background_executor().timer(Duration::from_millis(delay)).await;
                let pending = panel.update(cx, |panel,cx| {
                    if panel.app_worker.poll() && panel.active { cx.notify(); }
                    panel.app_worker.pending()
                });
                if !matches!(pending, Ok(true)) { break; }
            }
            let _ = panel.update(cx, |panel,_| { let _completion = panel.app_poll.take(); });
        }));
        cx.notify();
    }
    fn display_app_section(&mut self, draft: &SavedSearch, cx: &App)
        -> Option<std::rc::Rc<launcher_apps::AppSection>>
    {
        // The caller has excluded IME composition, path input and text-only mode.
        if !self.active || self.surface != Surface::Quick || self.popup.is_some()
            || !self.app_privacy.0 || self.app_saved.as_ref() != Some(draft) { return None; }
        let shared = crate::shared_preferences::entity(cx);
        let usage = shared.read(cx).prefs.search.usage_scores(&draft.query);
        self.app_worker.display_section(self.app_epoch, draft, usage, &self.app_privacy.1)
    }
    fn fresh_app_section(&self, cx: &App) -> Option<launcher_apps::AppSection> {
        if !self.active || self.surface != Surface::Quick || self.popup.is_some() || self.composing(cx) {
            return None;
        }
        let (include, hidden) = &self.app_privacy;
        let saved = self.app_saved.as_ref()?;
        if *saved != self.snapshot(cx) { return None; }
        let shared = crate::shared_preferences::entity(cx);
        let usage = shared.read(cx).prefs.search.usage_scores(&saved.query);
        let mut apps = self.app_worker.section(self.app_epoch, saved, *include, false, &usage)?;
        apps.exclude_hidden(hidden);
        Some(apps)
    }

    pub(crate) fn matches_app_launch(&self, request: u64) -> bool {
        self.app_launch.as_ref().is_some_and(|launch| launch.request == request)
    }

    pub(crate) fn clear_app_launch(&mut self, cx: &mut Context<Self>) {
        if self.app_launch.take().is_some() { cx.notify(); }
    }

    pub(crate) fn finish_app_launch(&mut self, request: u64, cx: &mut Context<Self>) -> bool {
        let matches = self.matches_app_launch(request);
        if matches { self.clear_app_launch(cx); }
        matches
    }

    fn open_quick_app(&mut self, token: launcher_apps::AppToken, cx: &mut Context<Self>) {
        if self.app_launch.is_some() || self.composing(cx) { return; }
        let Some(host) = self.host.clone() else { return; };
        let Some(candidate) = self.fresh_app_section(cx)
            .and_then(|apps| apps.open_candidate(&token).cloned()) else { return; };
        let request = crate::next();
        let cancel = fm_contracts::Cancel::default();
        self.app_launch = Some(AppLaunch { request, token: token.clone(), cancel: cancel.clone() });
        crate::record(serde_json::json!({
            "event": "quick_app_launch_started", "request": request,
            "file": candidate.file().map(|c| &c.entry.file), "packaged": candidate.file().is_none(),
        }));
        cx.notify();
        let expected_panel = cx.entity().entity_id();
        let panel = cx.weak_entity();
        cx.defer(move |cx| {
            let current = panel.update(cx, |panel, cx| {
                if panel.app_launch.as_ref().is_none_or(|launch| launch.request != request) {
                    return None;
                }
                let available = panel.fresh_app_section(cx)
                    .is_some_and(|section| section.open_candidate(&token).is_some());
                if !available {
                    panel.finish_app_launch(request, cx);
                    return None;
                }
                Some((panel.app_privacy.1.clone(), panel.app_saved.as_ref()?.query.clone()))
            }).ok().flatten();
            let Some((hidden, query)) = current else { return; };
            let _ = host.update(cx, |host, cx| {
                let preferences = &host.preferences.read(cx).prefs.search;
                if host.is_primary || !host.quick_presentation.interactive()
                    || host.search_panel.entity_id() != expected_panel
                    || !preferences.include_executables || preferences.hidden != hidden
                {
                    let _ = panel.update(cx, |panel, cx| panel.finish_app_launch(request, cx));
                    return;
                }
                let session = host.tabs[host.active].session.id;
                let candidate = match candidate {
                    launcher_apps::AppTarget::File(candidate) => candidate,
                    launcher_apps::AppTarget::Packaged(app) => {
                        let result = launcher_apps::start_packaged(app, cancel);
                        cx.spawn(async move |_, cx| {
                            let outcome = result.recv().await;
                            let _ = cx.update(|cx| {
                                let status = launcher_apps::activation_result(outcome.ok(), request);
                                if status.is_err() {
                                    let _ = panel.update(cx, |s, cx| {
                                        if s.matches_app_launch(request) {
                                            s.app_worker.refresh_packages();
                                            s.watch_app_jobs(cx);
                                        }
                                    });
                                }
                                crate::host_search::report_quick_open_result(session, request, status, cx);
                            });
                        }).detach();
                        return;
                    }
                };
                let file = candidate.entry.file.clone();
                let usage = preferences.open_context(&query);
                let command = fm_contracts::SystemRequest {
                    schema: fm_contracts::SYSTEM_COMMAND_SCHEMA, id: request, session,
                    origin: fm_contracts::CommandOrigin::List,
                    command: fm_contracts::SystemCommand::Open, files: vec![file],
                };
                let check: fm_application::SystemPreflight = Box::new(move |cancel| {
                    launcher_apps::revalidate_open(&candidate, cancel).map(drop)
                });
                host.operations.update(cx, |ops, cx| {
                    ops.system_with_checked_search_usage(
                        command, host.native_handle, usage, Some((cancel, check)), cx,
                    );
                    if !ops.system_cancellations.contains_key(&request) {
                        crate::host_search::report_quick_open_result(session, request, Err(ops.message.clone()), cx);
                    }
                });
            });
        });
    }

    fn app_shortcut_action(&self, token: launcher_apps::ShortcutRevealToken,
        command: fm_contracts::SystemCommand, cx: &Context<Self>) -> crate::semantic::Command {
        let weak = cx.weak_entity();
        let expected_panel = cx.entity().entity_id();
        Rc::new(move |host, cx| {
            if host.is_primary || host.search_panel.entity_id() != expected_panel { return; }
            let prefs = &host.preferences.read(cx).prefs.search;
            if !prefs.include_executables { return; }
            let hidden = prefs.hidden.clone();
            let session = host.tabs[host.active].session.id;
            let captured = weak.update(cx, |panel, cx| {
                if panel.app_privacy.1 != hidden { return None; }
                panel.fresh_app_section(cx)?.shortcut_reveal_request(&token,
                    crate::next(), session, fm_contracts::CommandOrigin::Menu)
            }).ok().flatten();
            if let Some(mut request) = captured.filter(|_| host.tabs[host.active].session.id == session) {
                request.command = command;
                host.submit_captured_system(request, cx);
            }
        })
    }

    fn render_app_row(&mut self, apps: &launcher_apps::AppSection, catalog_index: usize, i: usize,
        slot: usize, list_width: f32, style: compact::Style, m: Metrics, w: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let roles = ui_style::Metrics::new(&t);
        let frame = self.frame.clone();
        let row = &apps.rows[catalog_index];
        let label = row.label.clone();
        let row_key = row.row_key();
        let label_key = format!("quick-app-label-{i}");
        let active = self.quick_visual_selected(&row_key);
        let (path, parent, item, artwork) = match &row.target {
            launcher_apps::AppTarget::File(c) => (
                c.entry.file.path.to_string_lossy().into_owned(),
                c.entry.file.path.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
                quick_interaction::Item::File(c.entry.clone()),
                // The shortcut owns its artwork even when its launch arguments
                // require a distinct app row. Use the same key as file results.
                crate::ui_icons::launcher_entry_icon(&c.entry, true, roles.quick_icon_size),
            ),
            launcher_apps::AppTarget::Packaged(app) => {
                let source = fm_settings::localization::tr("launcher.windows_app");
                let art = crate::ui_icons::system::packaged_app(app.id.clone(), roles.quick_icon_size);
                (format!("{source} · {}", app.package_name()), source.to_owned(),
                    quick_interaction::Item::Packaged(app.clone()),
                    crate::ui_icons::system::visible_icon(art, roles.quick_icon_size).into_any_element())
            }
        };
        let location = self.result_location(
            &format!("quick-app-location-{i}"), parent, active, m, cx);
        let name = div().min_w_0().truncate().line_height(px((roles.quick_name_size * 1.25).ceil()))
            .text_size(px(roles.quick_name_size)).when(active, |d| d.font_weight(FontWeight::SEMIBOLD))
            .child(crate::ui_elided_label::label(
                label.clone(), roles.quick_name_size, crate::ui_elided_label::Elide::Middle)
                .with_inherited_line_height());
        let token = apps.shortcut_reveal_token(catalog_index);
        let reveal = token.clone().map(|token| self.app_shortcut_action(token, fm_contracts::SystemCommand::Reveal, cx));
        let copy = token.map(|token| self.app_shortcut_action(token, fm_contracts::SystemCommand::CopyPath, cx));
        let context_key = row_key.clone();
        let context_token=apps.open_token(catalog_index);
        let context_panel=cx.weak_entity();
        let launch = self.app_launch.as_ref().filter(|launch| context_token.as_ref() == Some(&launch.token))
            .map(|launch| launch.request);
        let context_open=context_token.map(|token| Rc::new(move |_:&mut crate::Browser,cx:&mut Context<crate::Browser>|{
            let _=context_panel.update(cx,|panel,cx|panel.open_quick_app(token.clone(),cx));
        }) as crate::semantic::Command);
        let hint = self.register_quick_result(quick_interaction::ResultRow {
            focus: label_key.clone(), key: row_key.clone(), item, slot,
            open: context_open.clone(),
            reveal: reveal.clone(), copy: copy.clone(), open_with: None, properties: None, narrow: None,
            select: None, context: None, excerpt: None,
        });
        let opening_label = fm_settings::localization::tr("launcher.opening_app");
        let app_type = fm_settings::localization::tr("quick.result.app");
        let (actions, _) = self.quick_row_trailing(&row_key, &label_key, &format!("app-{i}"),
            ("application.exe", false, app_type), hint, active, (reveal, copy), list_width, m, w, cx);
        let name = if let Some(request) = launch {
            let feedback = div().min_w_0().truncate().text_size(px(roles.quick_details_size))
                .text_color(rgb(t.accent)).child(opening_label);
            div().min_w_0().flex().items_center().gap(px(6.))
                .child(div().flex_1().min_w_0().child(name))
                .child(quick_enter(("quick-app-opening", request), feedback, &t, 0.))
        } else { name };
        let columns = quick_modes::result_columns(
            style, Some(artwork), name, location, None, actions);
        let focus = self.focus_handle(&label_key, false, w, cx);
        let can_open = apps.open_token(catalog_index).is_some();
        let opening_tint = launch.map(|request| {
            let tint = div().size_full().rounded(px(roles.row_radius))
                .bg(rgb(quick_selected_ink(&t)));
            div().absolute().inset_0().child(quick_enter(("quick-app-press", request), tint, &t, 0.))
        });
        let mut line = self.track_result_hover(div().id(SharedString::from(label_key.clone())), row_key, cx)
            .relative().h(px(style.row)).flex_shrink_0().min_w_0().flex().flex_col().px(px(style.row_padding()))
            .rounded(px(roles.row_radius)).track_focus(&focus).tab_stop(can_open)
            .border_1().border_color(transparent_black())
            .hover(|row| row.bg(rgb(if active { quick_selected_ink(&t) } else { quick_hover_ink(&t) })))
            .focus(|row| row.border_color(rgb(t.accent)))
            .when(active, |row| row.bg(rgb(quick_selected_ink(&t))))
            .children(opening_tint).child(columns)
            .when(active, |row| row.child(quick_selection_mark(&t, style.row)));
        line = line.on_mouse_down(MouseButton::Right, cx.listener(move |panel, _: &MouseDownEvent, w, cx| {
            panel.quick_side_for(&context_key, quick_interaction::SideMode::Actions, w, cx);
            cx.stop_propagation();
        }));
        let mut route = None;
        if let Some(token) = apps.open_token(catalog_index).filter(|_| can_open) {
            let weak = cx.weak_entity();
            let action: crate::semantic::Command = Rc::new(move |_, cx| {
                let _ = weak.update(cx, |panel, cx| panel.open_quick_app(token.clone(), cx));
            });
            let click = action.clone();
            let keyboard = action.clone();
            let key_focus = focus.clone();
            line = line.cursor_pointer()
                .on_click(cx.listener(move |panel, event: &ClickEvent, _, cx| {
                    if !event.is_keyboard() && event.click_count() == 1 {
                        panel.dispatch(Action::Host(Some(click.clone())), cx);
                    }
                    cx.stop_propagation();
                }))
                .on_key_down(cx.listener(move |panel, event: &KeyDownEvent, w, cx| {
                    if key_focus.is_focused(w) && !event.keystroke.modifiers.modified()
                        && event.keystroke.key == "enter" {
                        if !event.is_held { panel.dispatch(Action::Host(Some(keyboard.clone())), cx); }
                        cx.stop_propagation();
                    }
                }));
            route = Some(crate::semantic::Route::Button { key: "quick-app-open", run: action });
        }
        match (frame.as_ref(), layout::native_id(&label_key,None)) {
            (Some(frame), Some(id)) => crate::semantic::element(line, id, 54100,
                if route.is_some() { fm_platform_windows::accessibility::Role::Button }
                else { fm_platform_windows::accessibility::Role::Label },
                label, route, Some(focus), frame).focus_outline(false).selected(active).description(Some(if launch.is_some() {
                    format!("{path} · {opening_label}")
                } else { path })).into_any_element(),
            _ => line.into_any_element(),
        }
    }
    pub(crate) fn freeze_quick_size(&mut self, frozen: bool) {
        if frozen { self.cancel_quick_path(); }
        self.quick_size_frozen = frozen;
    }

    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active == active {
            return;
        }
        self.active = active;
        self.debounce = None;
        self.reset_edit_gate(cx);
        if !active {
            self.query.update(cx, |input, cx| input.close_edit_menu(cx));
            self.retire_app_query();
            self.set_quick_inline_projection(None, None);
            self.quick_details_fit = None;
            self.quick_details_slot = None;
            self.quick_navigation.deactivate();
            self.quick_interaction.reset();
            self.clear_quick_focus_scroll();
            self.cancel_popup(false, cx);
            self.quick_context = None;
        }
    }
    pub(crate) fn resume_quick(&mut self, cx: &mut Context<Self>) {
        self.set_active(true, cx);
        // Revalidate the current editor through the existing actor submission path.
        if !self.composing(cx) && (self.committed.is_some() || !self.query.read(cx).buffer.text.trim().is_empty()) {
            self.submit_query(false, cx);
        }
    }
    pub fn is_active(&self) -> bool {
        self.active
    }
    pub fn quick_page_rows(&self, _cx: &App) -> usize {
        self.quick_page_size
    }

    pub(crate) fn quick_actor_order(&self) -> &[usize] {
        &self.quick_actor_order
    }
    fn clear_quick_focus_scroll(&mut self) {
        if self.focus_scroll_request.borrow().as_ref().is_some_and(|key| key.starts_with("quick-")) {
            self.focus_scroll_request.borrow_mut().take();
        }
    }
    /// Navigation belongs to a stable actor query; ordinary projections cannot replace it.
    pub fn navigate_result(&mut self, ticket: fm_contracts::Ticket, query_generation: u64, index: usize, cx: &mut Context<Self>) {
        let query = (ticket, query_generation);
        let source_focus = self.focused_control.clone().filter(|key| {
            key.starts_with("quick-result-") || key.starts_with("quick-reveal-")
                || key.starts_with("quick-copy-path-")
        });
        if self.quick_navigation.sync(Some(query), true) {
            self.clear_quick_focus_scroll();
        }
        if self.quick_navigation.request(query, index, source_focus) {
            self.clear_quick_focus_scroll();
            cx.notify();
        }
    }
    pub fn busy(&mut self, busy: bool, cx: &mut Context<Self>) {
        if self.busy != busy {
            self.busy = busy;
            cx.notify();
        }
    }
    pub(crate) fn cancel_query(&mut self, cx: &mut Context<Self>) {
        self.debounce = None;
        self.gate.invalidate();
        cx.emit(SearchEvent::Cancel);
        cx.notify();
    }
    /// Host acknowledgement also covers a query submitted through a shared shortcut/header.
    pub fn accepted(&mut self, saved: SavedSearch, cx: &mut Context<Self>) {
        self.committed = Some(saved);
        cx.notify();
    }
    pub fn preferences(
        &mut self,
        prefs: &SearchPreferences,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let matching_defaults = prefs.default_matching.flags();
        if self.committed.is_none() && self.query.read(cx).buffer.text.is_empty()
            && self.draft.query.flags == self.matching_defaults
        {
            self.draft.query.flags = matching_defaults;
        }
        self.matching_defaults = matching_defaults;
        let sort = prefs.sort_value()?;
        if self.sort_preference != sort {
            self.sort_preference = sort;
            if !self.explicit_page_order {
                self.draft.sort = sort;
            }
        }
        self.categories = prefs.category_values()?;
        if !self.categories.iter().any(|category|category.id==self.draft.category_id) {
            self.notice=fm_settings::localization::tr("分类已删除，请重新选择").into();
        }
        let valid: std::collections::HashSet<String> = self
            .categories
            .iter()
            .flat_map(|c| {
                [
                    format!("search-category-{}", c.id),
                    format!("search-popup-category-{}", c.id),
                ]
            })
            .collect();
        let category_key = |key: &str| {
            key.starts_with("search-category-") || key.starts_with("search-popup-category-")
        };
        self.controls
            .retain(|key, _| !category_key(key) || valid.contains(key));
        self.focus_subscriptions.retain(|key, _| {
            !category_key(key) || valid.contains(key.strip_suffix("-focus").unwrap_or(key))
        });
        self.history = prefs.history_value();
        self.history_enabled = prefs.history_enabled;
        self.suggestions_enabled = prefs.suggestions_enabled;
        if (self.popup == Some(Flyout::Suggestions) && !self.suggestions_enabled)
            || (self.popup == Some(Flyout::History) && !self.history_enabled)
        {
            self.close_popup(true, cx);
        }
        cx.notify();
        Ok(())
    }
    /// Called once by the independent host, before any restore or submission.
    pub(crate) fn configure_independent(&mut self, cx: &mut Context<Self>) {
        self.surface = Surface::Quick;
        self.draft = quick_scope::normalize(true, self.draft.clone());
        cx.notify();
    }
    pub fn context(
        &mut self,
        scope: SearchScope,
        directory: &std::path::Path,
        cx: &mut Context<Self>,
    ) {
        self.cancel_popup(false, cx);
        let scope_id = match quick_scope::scope(self.surface == Surface::Quick, scope) {
            SearchScope::Directory => "directory",
            SearchScope::Subtree => "subtree",
            SearchScope::Global => "global",
        };
        self.draft = entry_policy::with_scope(&self.draft, scope_id, directory);
        if scope_id=="global" && self.surface==Surface::Local {self.filter_only=false;}
        if self.surface == Surface::Quick { self.draft.directory.clear(); }
        // Invalidate even a pending local-query timer when the destination
        // becomes Global. Input text, selection and IME remain untouched.
        self.debounce = None;
        self.reset_edit_gate(cx);
        if self.active && self.folder_preview_session().is_some()
            && !self.composing(cx) && !self.query.read(cx).buffer.text.trim().is_empty() {
            self.schedule_query(self.gate.revision(), cx);
        }
        cx.notify();
    }
    pub fn snapshot(&self, cx: &App) -> SavedSearch {
        let mut saved = self.draft.clone();
        saved.query.text = self.query.read(cx).buffer.text.clone();
        saved.query.conditions = Conditions {
            folder: self.folder.read(cx).buffer.text.clone(),
            extensions: self.extensions.read(cx).buffer.text.clone(),
            size: self.size_value(cx).unwrap_or_else(|e| format!("invalid-size:{e}")),
            modified: self.date_value(cx).unwrap_or_else(|e| format!("invalid-date:{e}")),
        };
        quick_scope::normalize(self.surface == Surface::Quick, saved)
    }
    /// A host context restore must not retain another tab's transaction or accepted labels.
    pub fn restore(&mut self, saved: SavedSearch, cx: &mut Context<Self>) {
        self.close_popup(false, cx);
        self.busy=false;
        self.committed = None;
        self.explicit_page_order = false;
        self.restore_draft(saved, true, cx);
    }
    /// Invalid edits remain in the live editor; persistence retains the last valid query.
    pub fn persisted_draft(&self, cx: &App) -> SavedSearch {
        self.candidate(cx).unwrap_or_else(|_| self.committed.clone().unwrap_or_else(|| self.draft.clone()))
    }
    /// More-results handoff uses the accepted query, not an open filter editor.
    pub fn committed_search(&self) -> Option<SavedSearch> {
        self.committed.clone()
    }
    /// Live editor and accepted actor query must still agree before opening more results.
    pub fn accepted_quick_search(&self, cx: &App) -> Option<SavedSearch> {
        if self.busy || self.filter_checkpoint.is_some() || !self.notice.is_empty()
            || self.composing(cx)
        {
            return None;
        }
        let saved = self.committed.as_ref()?;
        if saved.query.text.trim().is_empty() || self.snapshot(cx) != *saved {
            return None;
        }
        Some(saved.clone())
    }
    fn restore_draft(&mut self, saved: SavedSearch, restore_query: bool, cx: &mut Context<Self>) {
        let saved = quick_scope::normalize(self.surface == Surface::Quick, saved);
        self.quick_navigation.deactivate();
        self.clear_quick_focus_scroll();
        self.debounce = None;
        if restore_query {
            Self::set_text(&self.query, &saved.query.text, cx);
        }
        self.reset_edit_gate(cx);
        for (input, text) in [
            (&self.folder, &saved.query.conditions.folder),
            (&self.extensions, &saved.query.conditions.extensions),
            (&self.size, &saved.query.conditions.size),
            (&self.modified, &saved.query.conditions.modified),
        ] {
            input.update(cx, |i, cx| {
                i.buffer.text = text.clone();
                i.buffer.marked = None;
                i.buffer.selection = text.len()..text.len();
                i.buffer.anchor = text.len();
                cx.notify();
            });
        }
        self.sync_size_fields(&saved.query.conditions.size, cx);
        self.sync_date_fields(&saved.query.conditions.modified, cx);
        self.draft = saved;
        self.reset_edit_gate(cx);
        self.notice.clear();
        self.filter_adjustment.clear();
        cx.notify();
    }
    pub fn open(&mut self, cx: &mut Context<Self>) {
        self.open_popup(Flyout::Matching, cx);
    }
    pub(crate) fn page_order(&self) -> Option<fm_query::ordering::SearchSort> {
        self.explicit_page_order.then_some(self.draft.sort)
    }
    pub(crate) fn set_page_order(&mut self, order: fm_query::ordering::SearchSort) {
        self.explicit_page_order = true;
        self.draft.sort = order;
    }
    fn choose_order(&mut self, order: fm_query::ordering::SearchSort) {
        if self.surface == Surface::Page && self.draft.scope_id == "global" {
            self.set_page_order(order);
        }
    }
    /// Full-query header sorting; accepted state is acknowledged by the host.
    pub fn apply_sort(&mut self, column: SortColumn, cx: &mut Context<Self>) {
        let sort = self
            .committed
            .as_ref()
            .or(self.filter_checkpoint.as_ref())
            .map(|s| s.sort)
            .unwrap_or(self.draft.sort);
        let descending = if sort.column == column {
            !sort.descending
        } else {
            sort.descending
        };
        self.apply_header_sort(column, descending, cx);
    }
    /// Accept the direction derived from the host's displayed header without applying a filter draft.
    pub fn apply_header_sort(
        &mut self,
        column: SortColumn,
        descending: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(mut saved) = self.committed.clone() else { return; };
        saved.sort.column = column;
        saved.sort.descending = descending;
        if let Err(error) = self.validate_search(&saved) {
            self.notice = error;
            cx.notify();
            return;
        }
        self.choose_order(saved.sort);
        // Pending debounce/IME/filter text remains a draft, never part of this request.
        self.debounce = None;
        self.reset_edit_gate(cx);
        cx.emit(SearchEvent::Sort(saved));
        cx.notify();
    }
    fn validate_search(&self, saved: &SavedSearch) -> Result<(), String> {
        let validated = if self.filter_only && self.recycle_filter { saved.validate_listing_filter() } else { saved.validate() };
        validated.and_then(|_| {
            filter_facets::validate_selection(saved,&self.categories).map_err(|error|error.to_string())?;
            if !crate::main_menu::filter_settings::sort_supported(saved.sort.column){return Err(fm_settings::localization::tr("UNC 标签仓库暂不支持排序").into());}
            self.categories
                .iter()
                .find(|c| c.id == saved.category_id)
                .ok_or_else(|| fm_settings::localization::tr("分类已删除，请重新选择").to_string())?
                .search_expression(saved.scope_id == "global")?;
            if matches!(saved.sort.column, SortColumn::Priority) {
                return Err(fm_settings::localization::tr("该排序尚未接入").into());
            }
            Ok(())
        })
    }
    pub fn submit(&mut self, cx: &mut Context<Self>) {
        self.submit_query(true,cx);
    }
    pub(crate) fn submit_mode_change(&mut self, cx: &mut Context<Self>) {
        self.quick_interaction.reset();
        self.submit_query(false, cx);
        self.pending_focus = Some("field-query".into());
        cx.notify();
    }
    /// The same validation/publication path, with a retained popup for radio changes.
    fn submit_query(&mut self, close_popup: bool, cx: &mut Context<Self>) {
        if self.composing(cx) || self.typed_quick_path(cx) {
            if crate::record_enabled() {
                crate::record(serde_json::json!({"event":"folder_filter_deferred","scope":self.draft.scope_id,
                    "reason":if self.composing(cx) {"ime_composition"} else {"path_input"}}));
            }
            return;
        }
        self.debounce = None;
        self.reset_edit_gate(cx);
        let mut saved = match self.candidate(cx) {
            Ok(saved)=>saved,
            Err(error)=>{
                if crate::record_enabled() {crate::record(serde_json::json!({"event":"folder_filter_rejected","scope":self.draft.scope_id,"reason":"incomplete_fields"}));}
                self.notice=error;cx.notify();return;
            }
        };
        let extensions=saved.query.conditions.extensions.clone();
        let result=filter_facets::edit_extensions(&mut saved,&extensions,&self.categories)
            .map_err(|error|error.to_string()).and_then(|_|self.validate_search(&saved));
        match result {
            Ok(()) => {
                Self::set_text(&self.extensions,&saved.query.conditions.extensions,cx);
                Self::set_text(&self.modified, &saved.query.conditions.modified, cx);
                self.draft = saved.clone();
                self.notice.clear();
                if close_popup && !self.filter_only { self.close_popup(false, cx); }
                self.reset_edit_gate(cx);
                if !close_popup && (self.surface == Surface::Quick || self.folder_preview_session().is_some()) {
                    cx.emit(SearchEvent::Preview(saved));
                } else {
                    cx.emit(SearchEvent::Submit(saved));
                }
            }
            Err(error) => {
                if crate::record_enabled() {crate::record(serde_json::json!({"event":"folder_filter_rejected","scope":self.draft.scope_id,"reason":"validation"}));}
                self.notice = error;
            }
        }
        cx.notify();
    }
    fn apply(&mut self, cx: &mut Context<Self>) {
        if self.composing(cx) {
            return;
        }
        self.submit(cx);
        if self.notice.is_empty() {
            self.pending_focus = Some("field-query".into());
        }
    }
    // One editor is shared by folder tabs. A timer must never follow it to
    // a different session, even when the two folders have the same path.
    pub(crate) fn bind_folder_field(&mut self, owner: Option<u64>, cx: &App) {
        if self.folder_field_session != owner {
            self.folder_field_session = owner;
            self.debounce = None;
            self.reset_edit_gate(cx);
        }
    }
    pub(crate) fn folder_preview_session(&self) -> Option<u64> {
        self.folder_field_session.filter(|_| self.surface == Surface::Local
            && !self.filter_only && entry_policy::folder_preview(&self.draft.scope_id))
    }
    fn automatic(&self) -> bool {
        self.filter_only || self.folder_preview_session().is_some()
            || entry_policy::automatic(self.surface, &self.draft.scope_id)
    }
    fn reset_edit_gate(&mut self, cx: &App) {
        let signature=self.edit_signature(cx);
        self.gate.reset(&signature,self.composing(cx));
    }
    fn schedule_query(&mut self, ticket: u64, cx: &mut Context<Self>) {
        self.debounce = None;
        if !self.active || !self.automatic() { return; }
        let delay = if self.surface == Surface::Quick && !self.filter_only && self.popup.is_none() {
            16
        } else if self.folder_preview_session().is_some() {
            if self.draft.scope_id == "directory" { 48 } else { 80 }
        } else if self.surface == Surface::Page && self.popup.is_none() {
            160
        } else {
            QueryGate::DELAY_MS
        };
        let timer=cx.background_executor().timer(Duration::from_millis(delay));
        self.debounce=Some(cx.spawn(async move |s,cx| {
            timer.await;
            let _=s.update(cx,|s,cx| {
                if s.active && s.automatic() && s.gate.ready(ticket,&s.edit_signature(cx),s.composing(cx)) {
                    let _completion=s.debounce.take();
                    s.submit_query(false,cx);
                }
            });
        }));
    }
    fn query_changed(&mut self, cx: &mut Context<Self>) {
        let signature=self.edit_signature(cx);
        let marked=self.composing(cx);
        let previous=self.gate.revision();
        let ticket=self.gate.observe(&signature,marked);
        if self.gate.revision()==previous {return;}
        self.quick_interaction.reset();
        self.retire_app_query();
        self.debounce=None;
        let address = self.typed_quick_path(cx);
        if marked || address {
            self.notice.clear();
        }
        if self.active && self.automatic() {
            // A plain folder keeps its last valid listing while composing.
            // The accepted replacement starts a fresh query generation.
            if self.folder_preview_session().is_none() {
                cx.emit(SearchEvent::Edited);
            }
            if !marked && !address {
                self.notice=self.candidate(cx).and_then(|saved|self.validate_search(&saved)).err().unwrap_or_default();
                if self.notice.is_empty() {if let Some(ticket)=ticket {self.schedule_query(ticket,cx);}}
            }
        }
        cx.notify();
    }
    fn typed_quick_path(&self, cx: &App) -> bool {
        self.surface == Surface::Quick
            && crate::typed_navigation::quick_path(&self.query.read(cx).buffer.text).is_some()
    }
    pub(crate) fn history_clear_failed(&mut self, error: String, cx: &mut Context<Self>) {
        self.notice = fm_settings::localization::format("尚未保存：{e}", &[("e", error)]);
        cx.notify();
    }
    pub(crate) fn path_error(&mut self, error: String, cx: &mut Context<Self>) {
        self.notice = error;
        cx.notify();
    }
    pub(crate) fn composing(&self, cx: &App) -> bool {
        [
            &self.query,
            &self.folder,
            &self.extensions,
            &self.size,
            &self.size_min,
            &self.size_max,
            &self.modified,
            &self.date_start,
            &self.date_end,
        ]
        .iter()
        .any(|i| i.read(cx).buffer.marked.is_some())
    }
    fn metrics(&self, w: &Window, cx: &App) -> Metrics {
        let t = self.theme.read(cx);
        let roles = ui_style::Metrics::new(t);
        layout::metrics(
            if self.surface==Surface::Quick {f32::from(w.viewport_size().width)}
                else {self.surface_width.unwrap_or(f32::from(w.viewport_size().width))},
            f32::from(w.viewport_size().height),
            roles.control_height,
            if self.surface == Surface::Quick {
                roles.quick_query_height
            } else {
                roles.input_height
            },
            roles.gap,
        )
    }
    fn open_popup(&mut self, popup: Flyout, cx: &mut Context<Self>) {
        if self.surface == Surface::Quick && popup == Flyout::Scope { return; }
        if self.surface!=Surface::Quick&&popup==Flyout::Matching&&self.popup!=Some(popup){self.quick_filter_advanced=false;}
        if self.surface == Surface::Quick && popup == Flyout::Matching && self.popup.is_none() {
            self.quick_filter_advanced = false;
        }
        if !filters::editable(popup) && self.filter_checkpoint.is_some() {
            self.cancel_popup(false, cx);
        }
        if self.popup.is_none() {
            self.popup_return_focus = Some(format!("search-trigger-{}", popup.key()));
        }
        self.calendar = None;
        self.quick_context = None;
        if self.popup!=Some(popup){self.command_popup=None;}
        self.popup = Some(popup);
        self.popup_animation.begin();
        self.popup_epoch = self.popup_epoch.saturating_add(1);
        self.popup_scroll.set_offset(point(px(0.), px(0.)));
        self.pending_focus = match popup {
            Flyout::Scope => Some(format!(
                "search-scope-{}",
                if self.draft.directory.is_empty() {
                    "global"
                } else {
                    &self.draft.scope_id
                }
            )),
            Flyout::Type => Some("field-extensions".into()),
            Flyout::Categories => self
                .categories
                .iter()
                .filter(|c| c.visible && (self.draft.scope_id == "global" || c.builtin != Some(Builtin::Applications)))
                .find(|c| c.id == self.draft.category_id)
                .or_else(|| {
                    self.categories
                        .iter()
                        .find(|c| c.visible && (self.draft.scope_id == "global" || c.builtin != Some(Builtin::Applications)))
                })
                .map(|c| format!("search-popup-category-{}", c.id)),
            Flyout::Size => Some("field-size".into()),
            Flyout::Date => Some("field-date-start".into()),
            Flyout::Matching => Some(if self.surface == Surface::Quick {
                "quick-filter-any-type".into()
            } else { "search-flag-case".into() }),
            Flyout::Sort => {
                let visible=Self::configured_sort_columns(cx).into_iter().filter(|column|crate::directory_sort::available(column.id())).collect::<Vec<_>>();
                Some(fm_query::sort_menu::focus_column(self.draft.sort.column,&visible)
                    .map(|column|format!("search-sort-{}",column.id()))
                    .unwrap_or_else(||"search-ascending".into()))
            }
            Flyout::History => Some(if self.surface == Surface::Quick && self.quick_history_rows().next().is_some() {
                "search-history-0".into()
            } else {
                "search-clear-history".into()
            }),
            Flyout::Suggestions => {
                if fm_settings::localization::suggestions(
                    &self.query.read(cx).buffer.text,
                    &self.history,
                    &self.categories,
                )
                .is_empty()
                {
                    self.popup_return_focus.clone()
                } else {
                    Some("search-suggestion-0".into())
                }
            }
        };
        cx.notify();
    }
    fn cancel_popup(&mut self, return_focus: bool, cx: &mut Context<Self>) {
        // Closing a live editor never rolls back applied conditions or raw invalid input.
        let target=self.popup_return_focus.take();
        self.close_popup(false,cx);
        if return_focus {self.pending_focus=target;}
    }
    fn reset_filters(&mut self, cx: &mut Context<Self>) {
        let mut saved = self.snapshot(cx);
        filters::clear_all(&mut saved);
        self.restore_draft(saved, false, cx);
        self.stage_or_submit(cx);
    }
    fn stage_or_submit(&mut self, cx: &mut Context<Self>) {
        self.debounce=None;
        self.reset_edit_gate(cx);
        if self.active && self.automatic() {
            cx.emit(SearchEvent::Edited);
            self.submit_query(false,cx);
        } else {cx.notify();}
    }
    fn filter_message(&self)->String {
        if self.notice.is_empty(){self.filter_adjustment.clone()}else{fm_settings::localization::validation_error(&self.notice)}
    }
    fn configured_sort_columns(cx:&App)->Vec<SortColumn> {
        let shared=crate::shared_preferences::entity(cx);
        crate::directory_sort::search_columns(&shared.read(cx).prefs)
    }
    fn configured_extensions(&self,saved:&SavedSearch,cx:&App)->Result<Vec<String>,String> {
        let shared=crate::shared_preferences::entity(cx);
        let management=fm_settings::filter_sort_settings::Management::read(&shared.read(cx).prefs)?;
        let category=self.categories.iter().find(|category|category.id==saved.category_id)
            .ok_or_else(||fm_settings::localization::tr("分类已删除，请重新选择").to_string())?;
        filter_facets::extension_candidates(category,&management.extensions).map_err(|error|error.to_string())
    }
    fn select_category(&mut self,id:&str,cx:&mut Context<Self>)->bool {
        let mut saved=self.snapshot(cx);
        let result=(||{
            let category=self.categories.iter().find(|category|category.id==id)
                .ok_or_else(||fm_settings::localization::tr("分类已删除，请重新选择").to_string())?;
            category.search_expression(saved.scope_id=="global")?;
            filter_facets::choose_category(&mut saved,category).map_err(|error|error.to_string())
        })();
        match result {
            Ok(edit)=>{
                self.install_facets(saved,cx);
                if !edit.removed_extensions.is_empty() {
                    self.filter_adjustment=fm_settings::localization::format("已移除不属于当前类别的扩展名：{extensions}",
                        &[("extensions",edit.removed_extensions.join(";"))]);
                }
                true
            }
            Err(error)=>{self.notice=error;cx.notify();false}
        }
    }
    fn close_popup(&mut self, query_focus: bool, cx: &mut Context<Self>) {
        self.filter_checkpoint = None;
        self.command_popup=None;
        self.popup_host_anchor=None;
        self.popup = None;
        self.calendar = None;
        self.popup_return_focus = None;
        self.pending_focus = None;
        *self.focus_scroll_request.borrow_mut() = None;
        self.popup_epoch = self.popup_epoch.saturating_add(1);
        if query_focus {
            self.pending_focus = Some("field-query".into());
        }
        cx.notify();
    }
    fn set_text(input: &Entity<Input>, text: &str, cx: &mut Context<Self>) {
        input.update(cx, |i, cx| {
            i.buffer.text = text.into();
            i.buffer.marked = None;
            i.buffer.selection = text.len()..text.len();
            i.buffer.anchor = text.len();
            cx.notify();
        });
    }
    fn dispatch(&mut self, action: Action, cx: &mut Context<Self>) {
        self.cancel_quick_path();
        match action {
            Action::StartScopedBody => {
                if !self.active || self.composing(cx) {return;}
                let term=self.query.read(cx).buffer.text.trim().to_owned();
                let local=self.surface==Surface::Local;
                let owner=if local {self.local_scope_owner.clone().map(|(h,s)|(h,Some(s)))} else if self.surface==Surface::Quick {self.host.clone().map(|h|(h,None))} else {None};
                let editor=cx.entity_id();
                if let Some((host,session))=owner {
                    cx.defer(move|cx|{let _=host.update(cx,move|h,cx|{
                        if h.session_closing.is_some() || h.search_panel.entity_id()!=editor {return;}
                        if let Some(id)=session {
                            let Some(t)=h.tabs.get(h.active).filter(|t|t.kind==crate::TabKind::Directory && t.session.id==id) else{return;};
                            let root=t.session.directory.clone();
                            h.open_document_search_entry(Some(root),term,cx);
                        }else{h.quick_document_search_entry(term,cx);}
                    });});
                }
            }
            Action::QuickFilter(change) => self.apply_quick_filter(change, cx),
            Action::QuickFilterAdvanced => {
                self.quick_filter_advanced = !self.quick_filter_advanced;
                self.command_popup=None;
                self.popup_epoch=self.popup_epoch.saturating_add(1);
                self.popup_animation.begin();
                self.popup_scroll.set_offset(point(px(0.), px(0.)));
                self.pending_focus=Some("field-size-min".into());
                cx.notify();
            }
            Action::QuickFilterDone => self.cancel_popup(true, cx),
            Action::QuickFilterBack => {
                self.cancel_popup(false, cx);
                self.open_popup(Flyout::Matching, cx);
            }
            Action::Popup(p) => {
                if self.surface==Surface::Local && p==Flyout::Scope {
                    // The local trigger opens the host's existing scope/advanced
                    // menu from its own measured bounds, never a hidden toolbar slot.
                    let owner=self.local_scope_owner.clone();
                    let bounds=self.popup_anchors.borrow().get(Flyout::Scope.key()).copied();
                    let editor=cx.entity_id();
                    self.cancel_popup(false,cx);
                    if let (Some((host,session)),Some(bounds))=(owner,bounds) {
                        cx.defer(move|cx|{let _=host.update(cx,move|browser,cx| {
                            if browser.session_closing.is_some() || !browser.advanced_search
                                || browser.tabs.get(browser.active).is_none_or(|tab|tab.kind!=crate::TabKind::Directory || tab.session.id!=session)
                                || browser.search_panel.entity_id()!=editor {return;}
                            browser.approved_chrome.trigger_bounds.insert("search-scope-menu",bounds);
                            browser.approved_chrome.anchors.insert("search-scope-menu",bounds.bottom_left());
                            browser.queue_main_menu("search-scope-menu",cx);
                        });});
                    }
                    return;
                }
                let p=if !self.quick_filter_advanced&&matches!(p,Flyout::Type|Flyout::Categories|Flyout::Size|Flyout::Date){Flyout::Matching}else{p};
                if layout::trigger_owns_popup(self.surface,p,self.popup) {
                    self.cancel_popup(false, cx);
                } else {
                    self.open_popup(p, cx);
                }
            }
            Action::Submit => self.apply(cx),
            Action::Cancel => self.cancel_query(cx),
            Action::Reset => self.reset_filters(cx),
            Action::ClearCurrent(popup) => {
                self.clear_editor_group(popup,cx);
                self.stage_or_submit(cx);
            }
            Action::ClearQuery => {
                self.cancel_popup(false, cx);
                Self::set_text(&self.query, "", cx);
                if entry_policy::automatic(self.surface, &self.draft.scope_id) { self.submit(cx); }
                self.pending_focus = Some("field-query".into());
                cx.notify();
            }
            Action::Scope(id) => {
                if self.surface == Surface::Quick { return; }
                self.draft.scope_id = id.into();
                self.stage_or_submit(cx);
            }
            Action::Flag(id) => {
                let f = &mut self.draft.query.flags;
                match id {
                    "case" => f.match_case = !f.match_case,
                    "path" => f.match_path = !f.match_path,
                    "regex" => f.regex = !f.regex,
                    _ => f.extended = !f.extended,
                }
                self.stage_or_submit(cx);
            }
            Action::Category(id) => {
                if !self.select_category(&id,cx){return;}
                self.stage_or_submit(cx);
                if self.popup == Some(Flyout::Categories) {
                    self.open_popup(Flyout::Type, cx);
                }
            }
            Action::Sort(column) => {
                if let Some(reason)=crate::directory_sort::unavailable(column.id()){self.notice=fm_settings::localization::tr(reason).into();cx.notify();return;}
                self.draft.sort.column = column;
                self.choose_order(self.draft.sort);
                self.stage_or_submit(cx);
            }
            Action::Direction(descending) => {
                if let Some(reason)=crate::directory_sort::unavailable(self.draft.sort.column.id()){self.notice=fm_settings::localization::tr(reason).into();cx.notify();return;}
                self.draft.sort.descending = descending;
                self.choose_order(self.draft.sort);
                self.stage_or_submit(cx);
            }
            Action::Format(exts) => {
                let mut saved=self.snapshot(cx);
                if let Err(error)=filter_facets::toggle_extensions(&mut saved,exts,&self.categories) {
                    self.notice=error.to_string();cx.notify();return;
                }
                self.install_facets(saved,cx);
                self.stage_or_submit(cx);
            }
            Action::Extension{value,toggle}=>{
                let mut saved=self.snapshot(cx);
                let result=if toggle{filter_facets::toggle_extension(&mut saved,&value,&self.categories)}
                    else{filter_facets::edit_extensions(&mut saved,&value,&self.categories)};
                if let Err(error)=result{self.notice=error.to_string();cx.notify();return;}
                self.install_facets(saved,cx);self.stage_or_submit(cx);
            }
            Action::Size(value) => {
                Self::set_text(&self.size, value, cx);
                self.sync_size_fields(value,cx);
                self.stage_or_submit(cx);
            }
            Action::SizeUnit(endpoint, unit) => {
                let before=self.edit_signature(cx);let previous=self.current_size_editor(cx).value();
                let mut editor=self.current_size_editor(cx);
                if endpoint==0 {editor.set_minimum(&self.size_min.read(cx).buffer.text,unit);}
                else {editor.set_maximum(&self.size_max.read(cx).buffer.text,unit);}
                let unchanged=matches!((&previous,&editor.value()),(Ok(a),Ok(b)) if a==b);
                self.size_editor=editor;self.finish_presentation_edit(&before,unchanged,cx);
            }
            Action::DateMode(mode) => {
                let before=self.edit_signature(cx);let previous=self.current_date_editor(cx).value();
                let mut editor=self.current_date_editor(cx);editor.set_mode(mode);
                let unchanged=matches!((&previous,&editor.value()),(Ok(a),Ok(b)) if a==b);
                self.date_editor=editor;self.calendar=None;self.finish_presentation_edit(&before,unchanged,cx);
            }
            Action::Calendar(endpoint) => {
                if self.calendar == Some(endpoint) {
                    self.calendar = None;
                } else {
                    let input = if endpoint == 0 {
                        &self.date_start
                    } else {
                        &self.date_end
                    };
                    self.calendar_month =
                        crate::ui_calendar::Month::for_text(&input.read(cx).buffer.text);
                    self.calendar = Some(endpoint);
                }
                cx.notify();
            }
            Action::CalendarMonth(delta) => {
                if let Some(month) = self.calendar_month.shift(delta) {
                    self.calendar_month = month;
                }
                cx.notify();
            }
            Action::CalendarDay(value) => {
                if let Some(endpoint) = self.calendar {
                    let input = if endpoint == 0 {
                        &self.date_start
                    } else {
                        &self.date_end
                    };
                    Self::set_text(input, &value, cx);
                    self.stage_or_submit(cx);
                    self.calendar = None;
                    cx.notify();
                }
            }
            Action::Date(value) => {
                Self::set_text(&self.modified, value, cx);
                self.sync_date_fields(value, cx);
                self.stage_or_submit(cx);
            }
            Action::Recall(saved) => {
                self.restore_draft(saved, true, cx);
                self.stage_or_submit(cx);
                self.close_popup(true, cx);
            }
            Action::Suggest(Suggestion::History(entry)) => {
                self.dispatch(Action::Recall(entry.search), cx)
            }
            Action::Suggest(Suggestion::Condition { token, .. }) => {
                self.cancel_popup(false, cx);
                self.debounce = None;
                let text = complete_condition(&self.query.read(cx).buffer.text, token);
                self.gate.reset(&text, false);
                Self::set_text(&self.query, &text, cx);
                self.close_popup(true, cx);
            }
            Action::Suggest(Suggestion::Category { id, .. }) => {
                self.cancel_popup(false, cx);
                if self.select_category(&id,cx){self.submit(cx);if self.notice.is_empty(){self.close_popup(true,cx);}}
            }
            Action::ClearHistory => {
                cx.emit(SearchEvent::ClearHistory);
                cx.notify();
            }
            Action::Page {
                page,
                source,
                offset,
            } => {
                let _ = page.update(cx, |page, cx| {
                    cx.emit(SearchPageEvent {
                        session: page.session(),
                        action: SearchPageAction::Page { source, offset },
                    })
                });
            }
            Action::Host(Some(run)) => {
                self.quick_context = None;
                cx.notify();
                if let Some(host) = self.host.clone() {
                    // Mouse callbacks currently borrow this panel. Defer host actions that read it.
                    cx.defer(move |cx| {
                        let _ = host.update(cx, |host, cx| run(host, cx));
                    });
                }
            }
            Action::Host(None) => {}
        }
    }
    fn sync_date_fields(&mut self, value: &str, cx: &mut Context<Self>) {
        self.date_editor=DateEditor::from_expression_at(value,&crate::ui_calendar::today());
        Self::set_text(&self.date_start,self.date_editor.start(),cx);
        Self::set_text(&self.date_end,self.date_editor.end(),cx);
        self.calendar=None;
    }
    fn observe_focus(
        &mut self,
        key: &str,
        focus: &FocusHandle,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let subscription_key = format!("{key}-focus");
        if self.focus_subscriptions.contains_key(&subscription_key) {
            return;
        }
        let focus_key = key.to_owned();
        self.focus_subscriptions.insert(
            subscription_key,
            cx.on_focus(focus, w, move |s, _, cx| {
                s.focused_control = Some(focus_key.clone());
                *s.focus_scroll_request.borrow_mut() = Some(focus_key.clone());
                if let Some(index) = s.category_keys.iter().position(|key| key == &focus_key) {
                    s.category_scroll.scroll_to_item(index);
                }
                if s.surface == Surface::Quick {
                    if let Some(host) = s.host.clone() {
                        cx.defer(move |cx| {
                            let _ = host.update(cx, |_, cx| cx.notify());
                        });
                    }
                }
                cx.notify();
            }),
        );
    }
    fn focus_handle(
        &mut self,
        key: &str,
        disabled: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> FocusHandle {
        let focus = self
            .controls
            .entry(key.into())
            .or_insert_with(|| cx.focus_handle())
            .clone()
            .tab_index(0)
            .tab_stop(!disabled);
        self.controls.insert(key.into(), focus.clone());
        self.observe_focus(key, &focus, w, cx);
        focus
    }
    /// Measure the actual nested card/input; logical preset indices are not scroll children.
    /// One deferred adjustment per focus transition, without a timer or idle frame loop.
    fn focus_measure(&self, key: &str, scroll: &ScrollHandle, cx: &Context<Self>) -> AnyElement {
        let key = key.to_owned();
        let request = self.focus_scroll_request.clone();
        let scroll = scroll.clone();
        let owner = cx.entity().downgrade();
        let epoch = self.popup_epoch;
        let quick_scroll_epoch = self.quick_navigation.focus_epoch();
        let quick = key.starts_with("quick-");
        canvas(
            move |bounds, _, cx| {
                if request.borrow().as_ref() != Some(&key) {
                    return;
                }
                *request.borrow_mut() = None;
                let scroll = scroll.clone();
                let owner = owner.clone();
                cx.defer(move |cx| {
                    let _ = owner.update(cx, |s, cx| {
                        if !s.active || s.popup_epoch != epoch
                            || quick && !s.quick_navigation.accepts_focus_epoch(quick_scroll_epoch)
                        {
                            return;
                        }
                        let viewport = scroll.bounds();
                        let mut offset = scroll.offset();
                        let next = layout::reveal_offset(
                            f32::from(offset.y),
                            f32::from(viewport.top()),
                            f32::from(viewport.bottom()),
                            f32::from(bounds.top()),
                            f32::from(bounds.bottom()),
                        );
                        if next != f32::from(offset.y) {
                            offset.y = px(next);
                            scroll.set_offset(offset);
                            cx.notify();
                            if let Some(host) = s.host.clone() {
                                cx.defer(move |cx| {
                                    let _ = host.update(cx, |_, cx| cx.notify());
                                });
                            }
                        }
                    });
                });
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
        .into_any_element()
    }
    fn category_index(&self, key: &str) -> Option<usize> {
        self.categories.iter().position(|c| {
            key == format!("search-category-{}", c.id)
                || key == format!("search-popup-category-{}", c.id)
        })
    }
    fn button(
        &mut self,
        key: &str,
        caption: &str,
        action: Action,
        selected: bool,
        kind: Kind,
        disabled: bool,
        popup: Option<Flyout>,
        m: Metrics,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let roles = ui_style::Metrics::new(&t);
        let resolved_id = match (&action, self.filter_commands) {
            (Action::ClearCurrent(_), Some(ids)) => Some(ids.clear_current),
            (Action::Reset, Some(ids)) => Some(ids.clear_all),
            (Action::Submit, Some(ids)) if key == "search-apply" => Some(ids.apply),
            _ => command_id(key, &action),
        };
        let command = resolved_id
            .map(|id| ui_catalog::resolve(id, CommandState::enabled(!disabled).checked(selected)));
        let static_caption = key != "quick-all-results" && matches!(
            &action,
            Action::Submit
                | Action::Cancel
                | Action::Reset
                | Action::ClearCurrent(_)
                | Action::Flag(_)
                | Action::ClearHistory
                | Action::Host(_)
                | Action::Page { .. }
        );
        let label = if static_caption {
            command.as_ref().map(|p| p.spec.label).unwrap_or(caption)
        } else {
            caption
        }
        .to_owned();
        // Catalog identity stays shared; these reference surfaces use text-only actions.
        let history_row = self.surface == Surface::Quick && matches!(&action, Action::Recall(_));
        let text_only = (key=="search-submit" && self.surface==Surface::Local)
            || matches!(key, "search-apply" | "quick-all-results")
            || (key == "search-clear-query" && kind != Kind::Icon)
            || kind == Kind::QuickLink
            || matches!(action, Action::Popup(Flyout::Sort) | Action::Sort(_));
        let row_action = self.surface == Surface::Quick && kind == Kind::Icon && quick_icon_action(key);
        let icon = command
            .as_ref()
            .and_then(|p| p.spec.icon)
            .or_else(|| if history_row { Some(ui_catalog::Glyph::History) } else { match key {
                "quick-inline-details" => Some(ui_catalog::Glyph::Info),
                "search-submit" => Some(ui_catalog::Glyph::Search),
                _ => None,
            }})
            .filter(|_| !text_only || history_row)
            .map(|icon| {
                ui_style::glyph(
                    icon,
                    if row_action { (roles.command_icon_size - 2.).max(14.) } else { roles.command_icon_size },
                    if disabled || history_row || row_action {
                        t.muted
                    } else if self.surface == Surface::Quick && key == "search-submit" {
                        ui_style::blend(t.accent, t.text, 0.78)
                    } else if kind == Kind::Primary {
                        t.canvas
                    } else {
                        t.text
                    },
                )
                .into_any_element()
            });
        let accessible_label = if key.starts_with("quick-filter-clear-") {
            fm_settings::localization::format("移除条件：{condition}", &[("condition", label.clone())])
        } else if key == "quick-filter-reset" {
            fm_settings::localization::tr("清除全部筛选").to_owned()
        } else { label.clone() };
        let tooltip = command.as_ref().map(|p| p.tooltip(cx)).unwrap_or_else(|| accessible_label.clone());
        let tooltip_theme = t.clone();
        let quick_feedback = self.surface == Surface::Quick && kind == Kind::Icon
            && !disabled && (quick_icon_action(key) || matches!(key, "search-submit" | "search-trigger-matching"));
        let focus = self.focus_handle(key, disabled, w, cx);
        let disclosure = if matches!(action, Action::QuickFilterAdvanced) {
            Some(self.quick_filter_advanced)
        } else if key == "quick-inline-details" { Some(selected) } else { None };
        let checkable = kind == Kind::QuickChoice || matches!(
            &action,
            Action::Scope(_)
                | Action::Flag(_)
                | Action::Category(_)
                | Action::Sort(_)
                | Action::Direction(_)
                | Action::Format(_)
                | Action::Size(_)
                | Action::Date(_)
                | Action::CalendarDay(_)
                | Action::SizeUnit(_, _)
                | Action::DateMode(_)
        );
        let is_choice = checkable && kind != Kind::Tab;
        let menu_choice = popup == Some(Flyout::Sort);
        let light_choice = kind == Kind::QuickChoice || (kind == Kind::Choice
            && self.surface == Surface::Quick && popup == Some(Flyout::Matching));
        let card_surface = !menu_choice && (is_choice || (matches!(&action, Action::Popup(_))
            && !matches!(kind, Kind::Icon | Kind::Footer)));
        if !disabled && checkable && (kind != Kind::Tab || self.popup.is_none()) {
            self.choice_focus.push(focus.clone());
        }
        let quick_radio = light_choice && matches!(&action,
            Action::QuickFilter(quick_filters::Change::Date(_) | quick_filters::Change::Size(_))
                | Action::SizeUnit(_, _) | Action::DateMode(_));
        let mouse_action = action.clone();
        let popup_mouse_action = matches!(&action, Action::Popup(_)).then(|| action.clone());
        let popup_click_focus = focus.clone();
        let keyboard_action = action.clone();
        let keyboard_focus = focus.clone();
        let click_focus = focus.clone();
        let grouped_choice = if is_choice && popup.is_some() && !light_choice {
            let kind = match &action {
                Action::Scope(_) => Some("scope"), Action::Category(_) => Some("category"),
                Action::Sort(_) => Some("sort"), Action::Direction(_) => Some("direction"),
                Action::Size(_) => Some("size"), Action::Date(_) => Some("date"),
                Action::SizeUnit(0,_)=>Some("size-min-unit"), Action::SizeUnit(_,_)=>Some("size-max-unit"),
                Action::DateMode(_)=>Some("date-mode"),
                Action::QuickFilter(quick_filters::Change::Date(_)) => Some("quick-date"),
                Action::QuickFilter(quick_filters::Change::Size(_)) => Some("quick-size"),
                _ => None,
            };
            kind.map(|kind| {
                let key_id = layout::native_id(key, self.category_index(key)).unwrap_or_else(|| {
                    key.bytes().fold(0xcbf29ce484222325u64, |hash, byte| (hash ^ byte as u64).wrapping_mul(0x100000001b3))
                });
                let group = self.popup_choice_groups.entry(kind).or_insert_with(|| {
                    let group=ui_style::ChoiceGroup::new(SharedString::from(format!("search-choice-{}-{kind}", popup.unwrap().key())), None, &t);
                    if menu_choice {group.menu_surface(roles.row_radius)}
                    else if card_surface {group.card_surfaces()} else {group}
                });
                if selected && !disabled { group.set_selected(Some(key_id)); }
                (group.clone(), key_id)
            })
        } else { None };
        let quick_card_theme = t.clone();
        let grouped=grouped_choice.is_some();
        let mut button = if menu_choice {
            div().when(selected&&!grouped, |d| d.bg(ui_style::role_surface(&t,ui_style::SurfaceRole::FileSelected)))
                .when(!disabled, |d|d.hover(|d|d.bg(if grouped&&selected {transparent_black()}else{ui_style::command_hover_surface(&t,selected)})))
        } else if card_surface {
            // The backing card owns the selected fill and its transition. Give a hovered
            // selection a visible edge without covering that fill with the idle hover color.
            let hover = if selected {
                StyleRefinement::default().border_color(rgb(t.accent))
            } else {
                StyleRefinement::default().bg(ui_style::choice_tint(&t, false))
            };
            div().border_1().border_color(transparent_black())
                .text_color(rgb(if disabled { t.disabled } else { t.text }))
                .when(!disabled, |d| d.hover(|_| hover))
        } else if is_choice {
            let state = ui_style::ChoiceCardState { selected, enabled: !disabled };
            if grouped_choice.is_some() { ui_style::choice_group_card(&t, state) }
            else { ui_style::choice_card(&t, state) }
        } else {
            div()
        }
        .id(SharedString::from(key.to_owned()))
        .track_focus(&focus)
        .tab_stop(!disabled)
        .min_w_0()
        .flex_shrink_0()
        .h(px(
            if matches!(kind, Kind::Primary | Kind::Icon | Kind::Menu | Kind::Pill | Kind::Footer | Kind::QuickChoice | Kind::QuickLink) {
                m.control
            } else {
                m.filter
            },
        ))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(m.gap / 2.))
        .px(px(m.gap))
        .py(px(0.))
        .rounded(px(roles.control_radius))
        .when(!is_choice, |d| {
            d.text_color(rgb(if disabled { t.muted } else { t.text }))
        })
        .tooltip(move |_, cx| {
            cx.new(|_| ui_style::Hint {
                text: tooltip.clone(),
                theme: tooltip_theme.clone(),
            })
            .into()
        });
        if menu_choice {
            button=button.h(px(crate::chrome_ui::popup_row_height(&t)))
                .px(px(crate::chrome_ui::popup_row_padding(&t)))
                .rounded(px(roles.row_radius));
        }
        if matches!(kind, Kind::QuickChoice | Kind::QuickLink) {
            button = button.h(px(m.control)).w_full().flex_shrink_0().justify_start()
                .px(px(m.gap / 2.)).py(px(0.));
        }
        if kind == Kind::QuickChoice {
            button = button.justify_center().px(px(m.gap))
                .when(selected, |b| b.font_weight(FontWeight::SEMIBOLD));
        }
        if kind == Kind::Icon {
            button = button.w(px(m.control)).flex_shrink_0().p_0();
        }
        if kind == Kind::Menu || (kind != Kind::Choice && matches!(action, Action::Flag(_))) {
            button = button.w_full().justify_start();
        }
        if is_choice {
            button = button.when(kind == Kind::Choice, |d| d.flex_1());
        } else if kind == Kind::Primary {
            button = button
                .bg(rgb(t.accent))
                .text_color(rgb(t.canvas))
                .border_1()
                .border_color(rgb(t.accent));
        } else if kind == Kind::Tab {
            button = button.relative().flex_shrink_0();
            if selected {
                button = button.child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left(px(m.gap))
                        .right(px(m.gap))
                        .h(px(2.))
                        .rounded(px(1.))
                        .bg(rgb(t.accent)),
                );
            }
        } else if kind == Kind::Footer && self.surface == Surface::Quick {
            button = button.h(px(quick_style(&t).footer_control_height()))
                .px(px(m.gap * 0.75)).text_color(rgb(if disabled { t.muted } else { t.accent }));
        } else if matches!(kind, Kind::Pill | Kind::Footer) {
            button = button
                .when(kind == Kind::Pill, |button| button.rounded(px(m.control / 2.)))
                .px(px(m.gap * 1.5))
                .border_1()
                .border_color(rgb(t.border))
                .bg(ui_style::surface(&t, t.raised));
        } else if kind == Kind::Choice && !menu_choice {
            button = button
                .when(matches!(popup, Some(Flyout::History | Flyout::Suggestions)), |d| {
                    d.h(px(m.filter)).flex_shrink_0()
                })
                .when(!matches!(popup, Some(Flyout::History | Flyout::Suggestions)), |d| d.flex_1())
                .border_1()
                .border_color(rgb(if selected { t.accent } else { t.border }))
                .bg(crate::ui_style::surface(
                    &t,
                    if selected { t.selected } else { t.panel },
                ));
        } else if selected && !card_surface {
            button = button.bg(crate::ui_style::surface(&t, t.selected));
        }
        // Let the live filter's wrapping rows break before a translated
        // choice loses its caption, even at the largest details font.
        if kind == Kind::Choice && popup == Some(Flyout::Matching)
            && matches!(action, Action::Flag(_) | Action::Scope(_)) {
            let text = scope_hint::text_width(&label, t.details_font_size, &t, w);
            let extra = if icon.is_some() { 24. } else { 0. };
            let available = (m.popup_width(Flyout::Matching) - 2. * m.gap - 4.).max(1.);
            button = button.min_w(px((text.ceil() + 2. * m.gap + extra + 6.).min(available)));
        }
        let icon_only = kind == Kind::Icon && icon.is_some();
        if let Some(icon) = icon {
            button = button.child(icon);
        }
        if !icon_only {
            button = button.child(div().min_w_0().truncate().child(label.clone()));
        }
        if key == "quick-all-results" && !disabled {
            button = button.child(ui_style::glyph(ui_catalog::Glyph::ChevronRight, 10., t.muted));
        }
        if matches!(action, Action::QuickFilterAdvanced) {
            button = button.child(ui_style::glyph(if self.quick_filter_advanced {
                ui_catalog::Glyph::ChevronDown
            } else { ui_catalog::Glyph::ChevronRight }, 10., t.muted));
        }
        if quick_feedback {
            button = row_action_feedback(button, &t);
        }
        if key.starts_with("quick-filter-clear-") {
            button = button.child(ui_style::glyph(ui_catalog::Glyph::Close, 12., t.muted));
        }
        if matches!(action, Action::Popup(_)) && kind != Kind::Icon {
            button = button.child(
                div()
                    .flex_shrink_0()
                    .ml(px(m.gap / 2.))
                    .child(ui_style::glyph(
                        ui_catalog::Glyph::ChevronDown,
                        10.,
                        t.muted,
                    )),
            );
        }
        if matches!(action, Action::Format(_)) {
            button = button
                .px(px(m.gap / 2.))
                .text_size(px(t.details_font_size * 11. / 12.));
        }
        if !disabled {
            button = button
                .cursor_pointer()
                .when(!is_choice && !quick_feedback, |d| {
                    d.hover(move |s| {
                        s.bg(ui_style::role_surface(
                            &t,
                            ui_style::SurfaceRole::ControlHover,
                        ))
                    })
                })
                .when_some(popup_mouse_action, |button, action| {
                    button.on_mouse_down(MouseButton::Left, cx.listener(move |s, _: &MouseDownEvent, w, cx| {
                        // Switch during this down event, before an old outside-down defer
                        // can roll back the shared transaction. The following click is consumed.
                        w.focus(&popup_click_focus);
                        s.dispatch(action.clone(), cx);
                        cx.stop_propagation();
                    }))
                })
                .on_click(cx.listener(move |s, event: &ClickEvent, w, cx| {
                    if event.is_keyboard() || matches!(&mouse_action, Action::Popup(_)) {
                        cx.stop_propagation();
                        return;
                    }
                    w.focus(&click_focus);
                    s.dispatch(mouse_action.clone(), cx);
                    cx.stop_propagation();
                }))
                .on_key_down(cx.listener(move |s, event: &KeyDownEvent, w, cx| {
                    if keyboard_focus.is_focused(w)
                        && matches!(event.keystroke.key.as_str(), "enter" | "space")
                    {
                        if !event.is_held {
                            s.dispatch(keyboard_action.clone(), cx);
                        }
                        cx.stop_propagation();
                    }
                }));
        }
        if key.starts_with("quick-filter-clear-") {
            button = button.relative().child(self.focus_measure(key, &self.quick_filter_scroll, cx));
        } else if popup.is_some() {
            button = button
                .relative()
                .child(self.focus_measure(key, &self.popup_scroll, cx));
        } else if key.starts_with("quick-reveal-") || key.starts_with("quick-copy-path-") {
            button = button
                .relative()
                .child(self.focus_measure(key, &self.quick_scroll, cx));
        }
        let rendered = if let (Some(frame), Some(id)) = (
            &self.frame,
            layout::native_id(key, self.category_index(key)),
        ) {
            let weak = cx.entity().downgrade();
            let run = match action {
                Action::Host(Some(run)) => run,
                other => Rc::new(
                    move |_: &mut crate::Browser, cx: &mut Context<crate::Browser>| {
                        let _ = weak.update(cx, |s, cx| s.dispatch(other.clone(), cx));
                    },
                ) as crate::semantic::Command,
            };
            let semantic = crate::semantic::element(
                button,
                id,
                54100,
                if kind == Kind::Tab {
                    fm_platform_windows::accessibility::Role::Tab
                } else if quick_radio {
                    fm_platform_windows::accessibility::Role::RadioButton
                } else if kind == Kind::QuickChoice {
                    fm_platform_windows::accessibility::Role::CheckBox
                } else {
                    fm_platform_windows::accessibility::Role::Button
                },
                accessible_label,
                Some(crate::semantic::Route::Button {
                    key: if disclosure.is_some() { "search-disclosure" } else { "search-control" },
                    run,
                }),
                Some(focus),
                frame,
            );
            let semantic = if let Some(expanded) = disclosure { semantic.expanded(expanded) } else { semantic };
            // Only real tabs use SelectionItem. Ordinary actions retain Invoke.
            let semantic = if kind == Kind::Tab {
                semantic.selected(selected)
            } else if checkable {
                semantic.checked(selected)
            } else {
                semantic
            };
            semantic.when(menu_choice, |s| s.sidebar_row_focus()).focus_on_accent(kind == Kind::Primary).disabled(disabled).into_any_element()
        } else {
            button.into_any_element()
        };
        if let Some((group,key))=grouped_choice {group.item(key,rendered)}
        else if card_surface {quick_choice::card(key,selected,!disabled,light_choice,&quick_card_theme,rendered)} else {rendered}
    }

    fn field(
        &mut self,
        key: &str,
        label: &str,
        input: Entity<Input>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let focus = input.read(cx).focus.clone();
        self.controls.insert(key.into(), focus.clone());
        self.observe_focus(key, &focus, w, cx);
        let element = if let Some(frame) = &self.frame {
            crate::semantic::element(
                input.clone(),
                layout::native_id(key, None).unwrap(),
                54100,
                fm_platform_windows::accessibility::Role::TextInput,
                label,
                Some(crate::semantic::Route::InputEntity(input.clone())),
                Some(focus.clone()),
                frame,
            )
            .value(input.read(cx).buffer.text.clone())
            // The surrounding search chrome owns the query field's focus border.
            .focus_outline(!(key == "field-query" && matches!(self.surface, Surface::Quick | Surface::Page)))
            .into_any_element()
        } else {
            input.into_any_element()
        };
        let quick_field = key == "field-query" && self.surface == Surface::Quick;
        let mut field = div()
            .w_full()
            .min_w_0()
            .flex_1()
            .flex()
            .flex_col()
            .when(quick_field, |d| d.justify_center())
            .when(!quick_field, |d| d.gap(px(t.gap / 2.)));
        let date_endpoint = match key {
            "field-date-start" => Some(0),
            "field-date-end" => Some(1),
            _ => None,
        };
        if key != "field-query" {
            field = field.child(div().text_color(rgb(t.muted)).child(label.to_owned()));
        }
        let roles = ui_style::Metrics::new(&t);
        let input_height = match (key, self.surface) {
            ("field-query", Surface::Quick) => roles.quick_query_height,
            // Match the ChromeField's border-free slot in the navigation row.
            ("field-query", Surface::Page) => crate::chrome_ui::metrics(&t).input_height - 2.,
            _ => roles.input_height,
        };
        // The semantic/entity child has no intrinsic flex measurement. Give
        // both wrappers a definite height so the full-page query cannot collapse.
        let mut input_row = div()
            .w_full()
            .min_w_0()
            .h(px(input_height))
            .flex_shrink_0()
            .flex()
            .items_center();
        input_row = input_row
            .when(key == "field-query" && self.surface == Surface::Quick, |row| row
                .capture_any_mouse_down(cx.listener(|panel, event: &MouseDownEvent, _, cx| {
                    if event.button == MouseButton::Left { panel.return_to_quick_editing(cx); }
                })))
            .child(div().flex_1().min_w_0().h_full().flex().child(element));
        if let Some(endpoint) = date_endpoint {
            let calendar_key = if endpoint == 0 {
                "calendar-start"
            } else {
                "calendar-end"
            };
            let m = self.metrics(w, cx);
            input_row = input_row
                .border_1()
                .border_color(rgb(t.border))
                .rounded(px(roles.address_radius))
                .overflow_hidden()
                .bg(ui_style::surface(&t, t.panel))
                .child(self.button(
                    calendar_key,
                    fm_settings::localization::tr("选择日期"),
                    Action::Calendar(endpoint),
                    self.calendar == Some(endpoint),
                    Kind::Icon,
                    false,
                    self.popup,
                    m,
                    w,
                    cx,
                ));
        }
        if key != "field-query" && self.popup.is_some() {
            input_row = input_row
                .relative()
                .child(self.focus_measure(key, &self.popup_scroll, cx));
        }
        field.child(input_row).into_any_element()
    }
    fn query_row(&mut self, m: Metrics, w: &mut Window, cx: &mut Context<Self>) -> Div {
        // Page headers call query_row directly, without SearchPanel::render.
        let quick = self.surface == Surface::Quick;
        let hint = if quick && self.content_projection.mode == fm_settings::search_preferences::GlobalSearchMode::Files
            && self.quick_folder_chip.is_none() {
            "搜索文件和应用"
        } else {
            entry_policy::query_hint(self.surface, &self.draft.scope_id, self.filter_only)
        };
        self.query.update(cx,|input,_|input.set_placeholder(fm_settings::localization::tr(hint)));
        let t = self.theme.read(cx).clone();
        let style = quick_style(&t);
        let query = self.field("field-query", fm_settings::localization::tr("搜索"), self.query.clone(), w, cx);
        let mut row = div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(m.gap))
            .min_w_0();
        if quick {
            let outer_r = if ui_style::Metrics::new(&t).card_radius > 0. {
                ui_style::CornerRadii::new(&t).surface.max(12.)
            } else {
                0.
            };
            let input = self.query.read(cx);
            let query_focused = input.focus.is_focused(w);
            let idle = input.buffer.text.trim().is_empty() && self.popup.is_none();
            let well_radius = ui_style::inset_radius(outer_r, style.inset()).max(8.);
            let well_border = if query_focused {
                rgba((t.accent << 8) | if idle { 0x42 } else { 0x6a }).into()
            } else {
                quick_hairline(&t)
            };
            let well_fill = if t.skin == fm_contracts::Skin::Light {
                t.panel
            } else {
                quick_query_well(&t)
            };
            row = row.h(px(style.header_height())).px(px(style.query_padding())).gap(px(style.gap))
                .rounded(px(well_radius))
                .border_1().border_color(well_border)
                .bg(ui_style::surface(&t, well_fill))
                .when(!idle, |well| well.shadow(vec![ui_style::elevation::control(&t)]))
                .child(div().w(px(style.glyph_slot)).h_full().flex_none().flex().items_center().justify_center()
                    .child(self.button("search-submit", fm_settings::localization::tr("搜索"),
                        Action::Submit, false, Kind::Icon, false, None, m, w, cx)));
        }
        row = row.child(div().flex_1().min_w_0().flex().flex_col()
            .when(quick, |field| field.h_full().justify_center()).child(query));
        if !quick && self.surface==Surface::Local && self.local_scope_owner.is_some() {
            let label=fm_settings::localization::tr("搜本目录正文");
            row=row.child(self.button("search-scoped-body",label,Action::StartScopedBody,false,Kind::Quiet,false,None,m,w,cx));
        }
        if self.surface == Surface::Page {
            return row;
        }
        if !quick {
            row = row.child(self.button("search-submit", fm_settings::localization::tr("搜索"),
                Action::Submit, false, Kind::Primary, false, None, m, w, cx));
            if self.busy {
                row = row.child(self.button(
                    "search-cancel",
                    fm_settings::localization::tr("停止"),
                    Action::Cancel,
                    false,
                    Kind::Icon,
                    false,
                    None,
                    m,
                    w,
                    cx,
                ));
            }
        } else {
            let applied = self.committed.as_ref().or(self.filter_checkpoint.as_ref()).unwrap_or(&self.draft);
            let filtered = applied.query.has_conditions() || applied.category_id != "All"
                || applied.query.flags != Default::default();
            if !self.query.read(cx).buffer.text.is_empty() && !self.composing(cx) {
                row = row.child(self.button("search-clear-query", fm_settings::localization::tr("清空查询"),
                    Action::ClearQuery, false, Kind::Icon, false, None, m, w, cx));
            }
            if let Some(chip)=self.quick_folder_chip.clone() {
                let width = self.quick_chip_width(&chip, m, w, cx);
                let key = "quick-clear-folder";
                row = row.child(self.quick_path_control(key, layout::native_id(key, None).unwrap(),
                    width.map(|_| chip.label), chip.full_path, chip.clear,
                    width.unwrap_or(m.control), true, false, None, m, w, cx));
            }
            row = row.child(div().flex_none().flex().items_center().gap(px(2.))
                .rounded(px(ui_style::Metrics::new(&t).control_radius))
                .when(m.viewport_width >= 480., |bar| bar.child(
                    div().w(px(1.)).h(px(18.)).mr(px(4.)).bg(quick_hairline(&t))))
                .child(self.mode_trigger(w, cx))
                .child(self.trigger(Flyout::Matching, fm_settings::localization::tr("筛选"), filtered, m, w, cx)));
        }
        row
    }
    fn trigger(
        &mut self,
        popup: Flyout,
        caption: &str,
        active: bool,
        m: Metrics,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = format!("search-trigger-{}", popup.key());
        let disabled = (popup == Flyout::History && !self.history_enabled)
            || (popup == Flyout::Suggestions && !self.suggestions_enabled);
        let button = self.button(
            &key,
            caption,
            Action::Popup(popup),
            active,
            if popup == Flyout::Matching && self.surface == Surface::Quick {
                Kind::Icon
            } else {
                Kind::Quiet
            },
            disabled,
            None,
            m,
            w,
            cx,
        );
        let mut anchor = div()
            .relative()
            .min_w_0()
            // Use the same right-edge slot as Copy on result rows.
            .when(popup == Flyout::Matching && self.surface == Surface::Quick, |d|
                d.w(px(m.control)).flex_shrink_0())
            .max_w(px(if popup == Flyout::Scope { 180. } else { 220. }))
            .child(button);
        let bounds=self.popup_anchors.clone();
        anchor=anchor.child(canvas(move|rect,_,_|{bounds.borrow_mut().insert(popup.key(),rect);},|_,_,_,_|{}).absolute().size_full());
        let attached=layout::trigger_owns_popup(self.surface,popup,self.popup);
        if attached && self.surface != Surface::Quick {
            let active_popup = self.popup.unwrap();
            if self.uses_command_popup(active_popup){
                return anchor.child(self.render_command_popup(active_popup,w,cx)).into_any_element();
            }
            let body = self.popup_body(active_popup, m, w, cx);
            let t = self.theme.read(cx).clone();
            let epoch = self.popup_epoch;
            let padding=crate::chrome_ui::popup_padding(&t);
            let header_height=crate::chrome_ui::MenuRoles::SECONDARY*1.5+padding;
            let body_height=crate::chrome_ui::menu::body_limit(
                f32::from(w.viewport_size().height),padding,header_height,m.popup_height);
            let popup_element = div()
                .id("search-flyout")
                .w(px(m.popup_width(active_popup)))
                .max_w(px((f32::from(w.viewport_size().width)-16.).max(1.)))
                .max_h(px((f32::from(w.viewport_size().height)-16.).max(1.)))
                .flex()
                .flex_col()
                .gap(px(padding))
                .p(px(padding))
                .rounded(px(crate::chrome_ui::metrics(&t).card_radius.max(12.)))
                .border_1()
                .border_color(rgb(ui_style::blend(t.border, t.panel, 0.72)))
                .bg(ui_style::floating_material(&t))
                .shadow(ui_style::elevation::shadows(&t, ui_style::elevation::Elevation::Floating))
                .text_color(rgb(t.text))
                .occlude()
                .on_mouse_down(MouseButton::Left, |_,_,cx|cx.stop_propagation())
                .on_mouse_down(MouseButton::Right, |_,_,cx|cx.stop_propagation())
                .on_mouse_down_out(cx.listener(move |_, _, _, cx| {
                    let panel = cx.entity().downgrade();
                    cx.defer(move |cx| {
                        let _ = panel.update(cx, |s, cx| {
                            if s.popup_epoch == epoch {
                                s.cancel_popup(false, cx);
                            }
                        });
                    });
                }))
                .child(
                    div().flex_shrink_0().h(px(header_height-padding))
                        .px(px(crate::chrome_ui::popup_row_padding(&t)))
                        .text_size(px(crate::chrome_ui::MenuRoles::SECONDARY))
                        .text_color(rgb(t.muted))
                        .child(active_popup.title()),
                )
                .child(
                    body.id("search-flyout-scroll")
                        .max_h(px(body_height))
                        .flex_shrink_0()
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(&self.popup_scroll),
                );
            anchor = anchor.child(
                deferred(
                    anchored()
                        .snap_to_window_with_margin(px(8.))
                        .offset(point(px(0.), px(m.filter + m.gap / 2.)))
                        .child(ui_style::appear(
                            self.popup_animation.id("search-popup-appear"),
                            popup_element,
                            &t,
                        )),
                )
                .with_priority(2),
            );
        }
        anchor.into_any_element()
    }
    fn filter_bar(&mut self, m: Metrics, w: &mut Window, cx: &mut Context<Self>) -> Div {
        if self.surface==Surface::Page {
            let mut bar=div().min_w_0().h(px(0.)).flex();
            if let Some(popup)=self.popup {
                if self.uses_command_popup(popup) {bar=bar.child(self.render_command_popup(popup,w,cx));}
                else {bar=bar.child(self.filter_editor_overlay(popup,m,w,cx));}
            }
            return bar;
        }
        let saved=self.committed.clone().unwrap_or_else(||self.snapshot(cx));
        div().flex().items_center().gap(px(m.gap / 2.))
            .child(self.trigger(Flyout::Matching,"筛选",saved.query.has_conditions() || saved.category_id!="All" || saved.query.flags!=Default::default(),m,w,cx))
            .child(div().flex_1().min_w_0())
            .child(div().text_color(rgb(self.theme.read(cx).muted)).child(layout::scope_label(&self.draft.scope_id)))
    }
    fn quick_popup_actions(&mut self, popup: Flyout, m: Metrics,
        w: &mut Window, cx: &mut Context<Self>) -> Div {
        let mut actions = div().min_w_0().flex_shrink_0().flex().items_center()
            .justify_end().gap(px(m.gap));
        if popup != Flyout::Sort {
            actions = actions.child(self.button("quick-filter-back", fm_settings::localization::tr("返回常用筛选"),
                Action::QuickFilterBack, false, Kind::Quiet, false, Some(popup), m, w, cx));
        }
        if self.filter_commands.is_some() && popup != Flyout::Sort {
            actions = actions.child(self.button("search-clear-current", "",
                Action::ClearCurrent(popup), false, Kind::Quiet, false, Some(popup), m, w, cx));
        }
        if popup == Flyout::Matching {
            actions = actions.child(self.button("search-reset", fm_settings::localization::tr("清除筛选"),
                Action::Reset, false, Kind::Quiet, false, Some(popup), m, w, cx));
        }
        actions.child(self.button("quick-filter-done", "完成",
            Action::QuickFilterDone, false, Kind::Quiet, false, Some(popup), m, w, cx))
    }
    fn popup_body(
        &mut self,
        popup: Flyout,
        m: Metrics,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        self.popup_choice_groups.clear();
        let body = self.popup_controls(popup, m, w, cx);
        // Single-select members record bounds during prepaint. Without the group's
        // finish wrapper they still accept clicks but paint neither a card nor a selection.
        let mut body = body.into_any_element();
        for group in std::mem::take(&mut self.popup_choice_groups).into_values() {
            body = group.finish(body);
        }
        div().min_w_0().flex().flex_col().child(body)
    }
    fn quick_history_rows(&self) -> impl Iterator<Item = &fm_query::suggestions::HistoryEntry> {
        let mut previous: Option<&fm_query::suggestions::HistoryEntry> = None;
        self.history.entries().iter().filter(move |entry| {
            let older = *entry;
            let Some(newer) = previous.replace(older) else { return true; };
            let (before, after) = (&older.search, &newer.search);
            let prefix = before.query.text.trim();
            let full = after.query.text.trim();
            let same_search = before.scope_id == after.scope_id && before.directory == after.directory
                && before.category_id == after.category_id && before.sort == after.sort
                && before.query.flags == after.query.flags && before.query.conditions == after.query.conditions;
            // Earlier versions saved each live draft. Fold adjacent prefixes
            // from the same typing burst without editing saved history.
            !(same_search && !prefix.is_empty() && prefix.len() < full.len() && full.starts_with(prefix)
                && older.submitted_ms > 0 && newer.submitted_ms >= older.submitted_ms
                && newer.submitted_ms - older.submitted_ms <= 1250)
        })
    }
    fn popup_controls(&mut self, popup: Flyout, m: Metrics, w: &mut Window, cx: &mut Context<Self>) -> Div {
        if popup == Flyout::Matching && self.quick_filter_advanced {
            return self.instant_advanced_body(m, w, cx);
        }
        if popup == Flyout::Matching && self.surface == Surface::Quick {
            return self.quick_filter_body(m, w, cx);
        }
        let list = matches!(popup, Flyout::History | Flyout::Suggestions);
        let compact_matching = self.surface == Surface::Quick && popup == Flyout::Matching;
        let mut body = div().flex().flex_col().flex_shrink_0().gap(px(if popup == Flyout::Sort { 0. } else if list || compact_matching { m.gap / 2. } else { m.gap }));
        match popup {
            Flyout::Scope => {
                for id in ["directory", "subtree", "global"] {
                    let key = format!("search-scope-{id}");
                    body = body.child(self.button(
                        &key,
                        layout::scope_label(id),
                        Action::Scope(id),
                        self.draft.scope_id == id,
                        Kind::Menu,
                        id != "global" && self.draft.directory.is_empty(),
                        Some(popup),
                        m,
                        w,
                        cx,
                    ));
                }
                body = body.child(self.field(
                    "field-folder",
                    fm_settings::localization::tr("附加目录条件"),
                    self.folder.clone(),
                    w,
                    cx,
                ));
            }
            Flyout::Type => {
                let name = self
                    .categories
                    .iter()
                    .find(|c| c.id == self.draft.category_id)
                    .map(|c| fm_settings::localization::category_name(c).to_owned())
                    .unwrap_or_else(|| fm_settings::localization::tr("全部类型").into());
                body = body.child(self.button(
                    "search-shortcut-categories",
                    &name,
                    Action::Popup(Flyout::Categories),
                    false,
                    Kind::Choice,
                    false,
                    Some(popup),
                    m,
                    w,
                    cx,
                ));
                body = body.child(div().child(fm_settings::localization::tr("文件格式")));
                let formats = [
                    ("PDF", "pdf"),
                    ("Word", "doc;docx;odt"),
                    ("Excel", "xls;xlsx;csv"),
                    ("PowerPoint", "ppt;pptx"),
                    ("TXT", "txt;md"),
                    (fm_settings::localization::tr("图片"), "png;jpg;jpeg;gif;webp;svg"),
                    (fm_settings::localization::tr("影音"), "mp3;wav;flac;mp4;mkv;mov"),
                    (fm_settings::localization::tr("压缩包"), "zip;7z;rar;tar;gz"),
                ];
                let current = self.extensions.read(cx).buffer.text.clone();
                let mut formats_grid = div().flex().flex_col().gap(px(m.gap / 2.));
                for (chunk_index, chunk) in formats.chunks(m.format_columns).enumerate() {
                    let mut row = div().flex().gap(px(m.gap / 2.));
                    for (offset, (name, exts)) in chunk.iter().enumerate() {
                        let key =
                            format!("search-format-{}", chunk_index * m.format_columns + offset);
                        row = row.child(self.button(
                            &key,
                            name,
                            Action::Format(exts),
                            format_selected(&current, exts),
                            Kind::Choice,
                            false,
                            Some(popup),
                            m,
                            w,
                            cx,
                        ));
                    }
                    formats_grid = formats_grid.child(row);
                }
                body = body.child(formats_grid).child(self.field(
                    "field-extensions",
                    fm_settings::localization::tr("扩展名"),
                    self.extensions.clone(),
                    w,
                    cx,
                )).child(div().text_color(rgb(self.theme.read(cx).muted))
                    .child(fm_settings::localization::tr(filter_facets::EXTENSION_INPUT_HINT)));
            }
            Flyout::Categories => {
                let categories = self.categories.clone();
                for category in categories.into_iter().filter(|c| c.visible) {
                    let key = format!("search-popup-category-{}", category.id);
                    body = body.child(self.button(
                        &key,
                        fm_settings::localization::category_name(&category),
                        Action::Category(category.id.clone()),
                        self.draft.category_id == category.id,
                        Kind::Menu,
                        category.builtin == Some(Builtin::Applications) && self.draft.scope_id != "global",
                        Some(popup),
                        m,
                        w,
                        cx,
                    ));
                }
            }
            Flyout::Size => {
                let mut presets = div().flex().flex_wrap().gap(px(m.gap * 0.75));
                for (row, (name, value)) in [
                    (fm_settings::localization::tr("任意大小"), ""),
                    ("< 1 MiB", "<1mb"),
                    ("1–100 MiB", "1mb..100mb"),
                    ("> 100 MiB", ">100mb"),
                    ("> 1 GiB", ">1gb"),
                ]
                .into_iter()
                .enumerate()
                {
                    presets = presets.child(div().w(px(m.preset_width(popup))).child(self.button(
                        &format!("search-size-preset-{row}"),
                        name,
                        Action::Size(value),
                        self.size_value(cx).is_ok_and(|v|v==value),
                        Kind::Choice,
                        false,
                        Some(popup),
                        m,
                        w,
                        cx,
                    )));
                }
                body = body.child(presets).child(self.instant_size_fields(m,w,cx));
            }
            Flyout::Date => {
                // Make the full calendar visible; presets return when the calendar closes.
                if self.calendar.is_none() {
                    let mut presets = div().flex().flex_wrap().gap(px(m.gap * 0.75));
                    for (row, (name, value)) in [
                        (fm_settings::localization::tr("任意日期"), ""),
                        (fm_settings::localization::tr("今天"), "today"),
                        (fm_settings::localization::tr("昨天"), "yesterday"),
                        (fm_settings::localization::tr("最近7天"), "7days"),
                        (fm_settings::localization::tr("最近30天"), "30days"),
                        (fm_settings::localization::tr("最近90天"), "90days"),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        presets =
                            presets.child(div().w(px(m.preset_width(popup))).child(self.button(
                                &format!("search-date-preset-{row}"),
                                name,
                                Action::Date(value),
                                self.date_value(cx).is_ok_and(|v|v==value),
                                Kind::Choice,
                                false,
                                Some(popup),
                                m,
                                w,
                                cx,
                            )));
                    }
                    body = body.child(presets);
                }
                body = body.child(self.instant_date_fields(m,w,cx));
                if self.calendar.is_some() {
                    let month = self.calendar_month;
                    let t = self.theme.read(cx).clone();
                    let header = div()
                        .flex()
                        .items_center()
                        .gap(px(m.gap))
                        .child(self.button(
                            "calendar-previous",
                            fm_settings::localization::tr("上个月"),
                            Action::CalendarMonth(-1),
                            false,
                            Kind::Icon,
                            month.shift(-1).is_none(),
                            Some(popup),
                            m,
                            w,
                            cx,
                        ))
                        .child(
                            div()
                                .flex_1()
                                .text_center()
                                .child(fm_settings::localization::format("{}年{}月", &[("0", format!("{}", month.year)), ("1", format!("{}", month.month))])),
                        )
                        .child(self.button(
                            "calendar-next",
                            fm_settings::localization::tr("下个月"),
                            Action::CalendarMonth(1),
                            false,
                            Kind::Icon,
                            month.shift(1).is_none(),
                            Some(popup),
                            m,
                            w,
                            cx,
                        ));
                    let mut cells = Vec::new();
                    for (i, date) in month.cells().into_iter().enumerate() {
                        let label = date
                            .as_deref()
                            .map(|s| s[8..].trim_start_matches('0'))
                            .unwrap_or("");
                        let checked = date.as_ref().is_some_and(|d| {
                            d == &self.date_start.read(cx).buffer.text
                                || d == &self.date_end.read(cx).buffer.text
                        });
                        let cell = self.button(
                            &format!("calendar-day-{i}"),
                            label,
                            Action::CalendarDay(date.clone().unwrap_or_default()),
                            checked,
                            Kind::Quiet,
                            date.is_none(),
                            Some(popup),
                            m,
                            w,
                            cx,
                        );
                        cells.push(div().flex_1().min_w_0().child(cell).into_any_element());
                    }
                    body = body
                        .child(header)
                        .child(crate::ui_calendar::grid(cells, &t));
                }
            }
            Flyout::Matching => {
                let mut navigation = div().grid().grid_cols(2).gap(px(m.gap / 2.));
                for p in [Flyout::Type, Flyout::Date, Flyout::Scope, Flyout::Size] {
                    navigation = navigation.child(self.button(&format!("search-shortcut-{}", p.key()),
                        p.title(), Action::Popup(p), false, Kind::Menu, false, Some(popup), m, w, cx));
                }
                let mut flags = div().flex().flex_col().gap(px(m.gap / 2.));
                for (id, name, value) in [
                    ("case", fm_settings::localization::tr("区分大小写"), self.draft.query.flags.match_case),
                    ("path", fm_settings::localization::tr("匹配完整路径"), self.draft.query.flags.match_path),
                    ("regex", fm_settings::localization::tr("正则表达式"), self.draft.query.flags.regex),
                    ("extended", fm_settings::localization::tr("增强语法"), self.draft.query.flags.extended),
                ] {
                    flags = flags.child(self.button(&format!("search-flag-{id}"), name, Action::Flag(id),
                        value, Kind::Menu, false, Some(popup), m, w, cx));
                }
                body = body.child(navigation)
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(Flyout::Matching.title()))
                    .child(flags)
                    .child(div().grid().grid_cols(2).gap(px(m.gap / 2.))
                        .child(self.button("search-trigger-history", Flyout::History.title(), Action::Popup(Flyout::History),
                            false, Kind::Menu, !self.history_enabled, Some(popup), m, w, cx))
                        .child(self.button("search-trigger-suggestions", Flyout::Suggestions.title(), Action::Popup(Flyout::Suggestions),
                            false, Kind::Menu, !self.suggestions_enabled, Some(popup), m, w, cx)));
            }
            Flyout::Sort => {
                let sort = self.draft.sort;
                let (up,down)=crate::chrome_ui::menu::direction_labels(sort.column.id());
                for column in Self::configured_sort_columns(cx) {
                    body = body.child(self.button(
                        &format!("search-sort-{}", column.id()),
                        fm_settings::localization::tr(column.label()),
                        Action::Sort(column),
                        sort.column == column,
                        Kind::Menu,
                        !crate::directory_sort::available(column.id()),
                        Some(popup),
                        m,
                        w,
                        cx,
                    ));
                }
                body = body.child(
                    div()
                        .flex()
                        .gap(px(m.gap))
                        .child(self.button(
                            "search-ascending",
                            fm_settings::localization::tr(up),
                            Action::Direction(false),
                            !sort.descending,
                            Kind::Choice,
                            !crate::directory_sort::available(sort.column.id()),
                            Some(popup),
                            m,
                            w,
                            cx,
                        ))
                        .child(self.button(
                            "search-descending",
                            fm_settings::localization::tr(down),
                            Action::Direction(true),
                            sort.descending,
                            Kind::Choice,
                            !crate::directory_sort::available(sort.column.id()),
                            Some(popup),
                            m,
                            w,
                            cx,
                        )),
                );
            }
            Flyout::History => {
                let quick = self.surface == Surface::Quick;
                let entries = if quick { self.quick_history_rows().cloned().collect() } else { self.history.entries().to_vec() };
                if entries.is_empty() {
                    body = body.child(div().child(fm_settings::localization::tr("暂无查询历史")));
                }
                for (row, entry) in entries.into_iter().enumerate() {
                    let title = if entry.search.query.text.trim().is_empty() {
                        fm_settings::localization::tr("条件查询").into()
                    } else {
                        layout::compact(&entry.search.query.text)
                    };
                    let caption = if quick && entry.search.scope_id == "global" {
                        title
                    } else { format!(
                        "{title} · {} · {}",
                        layout::scope_label(&entry.search.scope_id),
                        fm_settings::localization::tr(entry.search.sort.column.label())
                    ) };
                    body = body.child(self.button(
                        &format!("search-history-{row}"),
                        &caption,
                        Action::Recall(entry.search),
                        false,
                        if quick { Kind::QuickLink } else { Kind::Choice },
                        false,
                        Some(popup),
                        m,
                        w,
                        cx,
                    ));
                }
                if !quick {
                    body = body.child(self.button(
                        "search-clear-history",
                        fm_settings::localization::tr("清空查询历史"),
                        Action::ClearHistory,
                        false,
                        Kind::Quiet,
                        !self.history_enabled,
                        Some(popup),
                        m,
                        w,
                        cx,
                    ));
                }
            }
            Flyout::Suggestions => {
                let suggestions = fm_settings::localization::suggestions(
                    &self.query.read(cx).buffer.text,
                    &self.history,
                    &self.categories,
                );
                if suggestions.is_empty() {
                    body = body.child(div().child(fm_settings::localization::tr("暂无查询建议")));
                }
                for (row, suggestion) in suggestions.into_iter().enumerate() {
                    let caption = match &suggestion {
                        Suggestion::History(e) => layout::compact(&e.search.query.text),
                        Suggestion::Condition { label, .. } => label.to_string(),
                        Suggestion::Category { label, .. } => label.clone(),
                    };
                    body = body.child(self.button(
                        &format!("search-suggestion-{row}"),
                        &caption,
                        Action::Suggest(suggestion),
                        false,
                        Kind::Choice,
                        !self.suggestions_enabled,
                        Some(popup),
                        m,
                        w,
                        cx,
                    ));
                }
            }
        }
        if !self.filter_message().is_empty() {
            let t = self.theme.read(cx);
            body = body.child(div().text_color(rgb(if self.notice.is_empty(){t.muted}else{t.danger})).child(self.filter_message().to_owned()));
        }
        if self.surface != Surface::Quick && matches!(
            popup,
            Flyout::Scope
                | Flyout::Type
                | Flyout::Size
                | Flyout::Date
                | Flyout::Matching
                | Flyout::Sort
        ) {
            if self.filter_commands.is_some() && popup != Flyout::Sort {
                body = body.child(self.button(
                    "search-clear-current",
                    "",
                    Action::ClearCurrent(popup),
                    false,
                    Kind::Quiet,
                    false,
                    Some(popup),
                    m,
                    w,
                    cx,
                ));
            }
            body = body.child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(m.gap))
                    .when(popup == Flyout::Matching, |d| {
                        d.child(self.button(
                            "search-reset",
                            fm_settings::localization::tr("清除筛选"),
                            Action::Reset,
                            false,
                            Kind::Quiet,
                            false,
                            Some(popup),
                            m,
                            w,
                            cx,
                        ))
                    })
                    .child(self.button(
                        "quick-filter-back",
                        fm_settings::localization::tr("返回筛选"),
                        Action::QuickFilterBack,
                        false,
                        Kind::Quiet,
                        false,
                        Some(popup),
                        m,
                        w,
                        cx,
                    )),
            );
        }
        body
    }

    fn quick_chip_width(&self, chip: &QuickFolderChip, m: Metrics, w: &Window, cx: &App) -> Option<f32> {
        let theme = self.theme.read(cx);
        let size = ui_style::Metrics::new(theme).quick_details_size;
        let width = scope_hint::text_width(&chip.label, size, theme, w);
        scope_hint::fitted_chip_width(m.viewport_width, m.control, width, m.gap)
    }

    fn quick_path_control(&mut self, key: &str, native_id: u64, label: Option<String>, full_path: String,
        run: crate::semantic::Command, width: f32, clear: bool, selected: bool,
        path: Option<(quick_interaction::PathTarget, usize)>,
        m: Metrics, w: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme=self.theme.read(cx).clone();
        let hint_theme=theme.clone();
        let hover_theme=theme.clone();
        let roles=ui_style::Metrics::new(&theme);
        let verb=if clear {fm_settings::localization::tr("清除目录范围")} else {
            fm_settings::localization::tr("长按锁定仅在此文件夹中搜索（含子文件夹）")};
        let accessible_name=fm_settings::localization::format("{label}：{path}", &[("label",verb.into()),("path",full_path.clone())]);
        let tooltip = if clear {
            full_path.clone()
        } else {
            fm_settings::localization::format("长按锁定此目录搜索：{path}", &[("path", full_path.clone())])
        };
        let focus=self.focus_handle(key,false,w,cx);
        let key_focus=focus.clone();
        let click=run.clone(); let keyboard=run.clone(); let native=run.clone();
        let hold_progress = path
            .as_ref()
            .and_then(|(target, depth)| self.quick_path_hold_progress(target, *depth));
        if hold_progress.is_some() {
            w.request_animation_frame();
        }
        let down_path = path.clone();
        let click_path = path;
        let radius = if clear { roles.control_radius } else { roles.row_radius };
        let mut control=div().id(SharedString::from(key.to_owned()))
            .relative().overflow_hidden()
            .min_w_0().h(px(if clear {(m.control*0.80).max(22.)} else {result_layout::parent_height(roles.quick_details_size)})).flex().items_center().gap(px(m.gap/2.))
            .px(px(if clear { m.gap / 2. } else { 2. }))
            .when(clear && label.is_none(), |d| d.justify_center())
            .cursor_pointer().rounded(px(radius))
            .track_focus(&focus).tab_stop(clear || selected)
            .w(px(width)).max_w(px(width))
            .flex_shrink_0()
            .when(clear, |d|d.bg(ui_style::role_surface(&theme,ui_style::SurfaceRole::ControlHover)))
            .hover(move|s|s.bg(ui_style::role_surface(&hover_theme,ui_style::SurfaceRole::ControlHover)))
            .focus(|s|s.bg(rgb(quick_hover_ink(&theme))))
            .active(|s|s.bg(rgb(quick_pressed_ink(&theme))))
            .when_some(hold_progress, |d, progress| {
                d.child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(relative(progress))
                        .rounded(px(radius))
                        .bg(rgba((theme.accent << 8) | 0x30)),
                )
            })
            .on_mouse_down(MouseButton::Left, cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                if let Some((target, depth)) = &down_path {
                    s.begin_quick_path_hold(target, *depth, e, w, cx);
                }
                cx.stop_propagation();
            }))
            .on_click(cx.listener(move |s,e:&ClickEvent,w,cx|{
                if let Some((target, depth)) = &click_path {
                    s.quick_path_click(target, *depth, e, w, cx);
                } else if clear && !e.is_keyboard() && !s.composing(cx) {
                    s.dispatch(Action::Host(Some(click.clone())),cx);
                }
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(move |s,e:&KeyDownEvent,w,cx|{
                if key_focus.is_focused(w) && !s.composing(cx) && !e.keystroke.modifiers.modified()
                    && matches!(e.keystroke.key.as_str(),"enter"|"space") {
                    if !e.is_held{s.dispatch(Action::Host(Some(keyboard.clone())),cx);}
                    cx.stop_propagation();
                }
            }))
            .when(context_visibility::show_row_hint(self.host_menu_requested), |d|
                d.tooltip(move |_, cx| cx.new(|_| ui_style::Hint { text: tooltip.clone(), theme: hint_theme.clone() }).into()));
        if let Some(label)=label {
            control=control.child(div().min_w_0().flex_1().overflow_hidden()
                .line_height(px((roles.quick_details_size*1.25).ceil()))
                .text_size(px(roles.quick_details_size))
                .text_color(rgb(if clear {theme.text} else {quick_detail_ink(&theme,selected)}))
                .child(crate::ui_elided_label::label(label, roles.quick_details_size,
                    crate::ui_elided_label::Elide::Tail).with_inherited_line_height()));
        }
        if clear {
            control=control.child(div().flex_shrink_0()
                .child(ui_style::glyph(ui_catalog::Glyph::Close,11.,theme.muted)));
        }
        if let Some(frame) = &self.frame {
            let weak=cx.weak_entity();
            return crate::semantic::element(control,native_id,54100,fm_platform_windows::accessibility::Role::Button,
                accessible_name,Some(crate::semantic::Route::Button{key:"quick-folder-scope",
                    run:Rc::new(move |_,cx|{let _=weak.update(cx,|s,cx|{
                        if !s.composing(cx){s.dispatch(Action::Host(Some(native.clone())),cx);}
                    });})}),Some(focus),frame).into_any_element();
        }
        control.into_any_element()
    }
    fn quick_result_path(&mut self, index: usize, parent: &std::path::Path, run: QuickFolder,
        target: quick_interaction::PathTarget,
        available: f32, selected: bool, m: Metrics, w: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme.read(cx).clone();
        let size = ui_style::Metrics::new(&theme).quick_details_size;
        let parts = scope_hint::path_parts(parent);
        let widths: Vec<_> = parts.iter().map(|part|
            scope_hint::text_width(&part.label, size, &theme, w) + 4.).collect();
        let slash = scope_hint::text_width("\\", size, &theme, w);
        let ellipsis = scope_hint::text_width("…", size, &theme, w);
        let tail = scope_hint::suffix_start(&widths, slash, ellipsis, available);
        let command = |depth| -> crate::semantic::Command {
            let run = run.clone();
            Rc::new(move |host, cx| run(depth, host, cx))
        };
        let down_target = target.clone();
        let clicked = target.clone();
        let separator = |text: &'static str| div().flex_none().child(text);
        let mut path = div().id(("quick-result-location", index)).w_full().min_w_0()
            .h(px(result_layout::parent_height(size))).flex().items_center().overflow_hidden()
            .text_size(px(size)).text_color(rgb(quick_detail_ink(&theme, selected)))
            .line_height(px((size * 1.25).ceil())).cursor_pointer()
            .on_mouse_down(MouseButton::Left, cx.listener(move |s, event: &MouseDownEvent, w, cx| {
                s.begin_quick_path_hold(&down_target, 0, event, w, cx);
                cx.stop_propagation();
            }))
            .on_click(cx.listener(move |s, event: &ClickEvent, w, cx| {
                s.quick_path_click(&clicked, 0, event, w, cx);
                cx.stop_propagation();
            }));
        let mut room = available;
        for (position, (part, width)) in parts.into_iter().zip(widths).enumerate() {
            if position > 0 && position < tail { continue; }
            if position > 0 {
                if room <= slash { break; }
                path = path.child(separator("\\"));
                room -= slash;
            }
            if position == tail && tail > 1 {
                if room <= ellipsis + slash { break; }
                path = path.child(separator("…")).child(separator("\\"));
                room -= ellipsis + slash;
            }
            let width = if position == 0 { width } else { width.min(room.max(0.)) };
            room -= width;
            let (key, id) = if part.levels_up == 0 {
                let key = format!("quick-narrow-folder-{index}");
                let id = layout::native_id(&key, None).unwrap();
                (key, id)
            } else {
                (format!("quick-location-{index}-{}", part.levels_up),
                    100_000_000 + ((index as u64) << 16) + part.levels_up as u64)
            };
            path = path.child(self.quick_path_control(&key, id, Some(part.label), part.full_path,
                command(part.levels_up), width, false, selected, Some((target.clone(), part.levels_up)), m, w, cx));
        }
        path.into_any_element()
    }

    fn track_result_hover(&self, row: Stateful<Div>, key: String, cx: &mut Context<Self>) -> Stateful<Div> {
        row.on_hover(cx.listener(move |s, hovering: &bool, _, cx| {
            if *hovering {
                if s.hovered_result.as_ref() == Some(&key) { return; }
                s.hovered_result = Some(key.clone());
            } else if s.hovered_result.as_ref() == Some(&key) {
                s.hovered_result = None;
            } else {
                return;
            }
            cx.notify();
        }))
    }

    fn quick_row_trailing(&mut self, row: &str, row_focus: &str, suffix: &str,
        (filename, directory, kind): (&str, bool, &str), hint: Option<&'static str>, selected: bool,
        (reveal, copy): (Option<semantic::Command>, Option<semantic::Command>),
        list_width: f32, m: Metrics, w: &mut Window, cx: &mut Context<Self>) -> (Div, f32) {
        let t = self.theme.read(cx).clone();
        let size = ui_style::Metrics::new(&t).quick_details_size;
        let gap = (m.gap * 0.5).clamp(4., 7.);
        let measure = |w: &Window, text: &str, font_size: f32, weight: FontWeight| {
            let mut font = w.text_style().font();
            font.weight = weight;
            let run = TextRun { len: text.len(), font, color: rgb(t.text).into(),
                background_color: None, underline: None, strikethrough: None };
            f32::from(w.text_system().shape_line(text.to_owned().into(), px(font_size), &[run], None).width)
                .ceil()
        };
        let badge_size = (size * 0.86).max(10.5);
        let badge_pad = 5.;
        // Reserve the same column for every row, including localized folder
        // names such as フォルダー. Selecting an app must not shift the hints.
        let kind_width = ["JSON", fm_settings::localization::tr("quick.result.app"),
            fm_settings::localization::tr("文件夹"), fm_settings::localization::tr("文件")]
            .into_iter().map(|kind| measure(w, kind, badge_size, FontWeight::SEMIBOLD))
            .fold(0., f32::max);
        let badge_col_width = (kind_width + 2. * badge_pad + 4.).max(44.);
        let type_limit = (size * 3.65 + 10.).ceil().max(badge_col_width);
        let action_width = if list_width >= 451. + type_limit {
            2. * m.control + gap
        } else {
            0.
        };
        let reveal_key = format!("quick-reveal-{suffix}");
        let copy_key = format!("quick-copy-path-{suffix}");
        let show = action_width > 0. && !self.host_menu_requested
            && (selected || self.hovered_result.as_deref() == Some(row)
                || [row_focus, reveal_key.as_str(), copy_key.as_str()].iter().any(|key|
                    self.controls.get(*key).is_some_and(|focus| focus.is_focused(w))));
        let mut trailing = div().flex_none().flex().items_center().gap(px(gap));
        if action_width > 0. {
            let mut lane = div().flex_none().w(px(action_width)).flex().justify_end();
            if show && (reveal.is_some() || copy.is_some()) {
                let available = self.host.is_some();
                let mut controls = div().flex_none().flex().items_center().gap(px(gap));
                for (key, label, command) in [
                    (reveal_key, "打开所在位置", reveal),
                    (copy_key, "复制完整路径", copy),
                ] {
                    if command.is_some() {
                        controls = controls.child(self.button(&key, fm_settings::localization::tr(label),
                            Action::Host(command), false, Kind::Icon, !available, None, m, w, cx));
                    }
                }
                lane = lane.child(controls);
            }
            trailing = trailing.child(lane);
        }
        use crate::ui_elided_label::{Elide, label};

        let height = (size * 1.45).ceil().max(19.);
        let (fill, ink) = ui_style::type_badge_palette(&t, filename, directory, selected);
        trailing = trailing.child(
            div()
                .w(px(badge_col_width))
                .h(px(height))
                .px(px(badge_pad))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .border_1()
                .border_color(rgba((ink << 8) | 0x2a))
                .bg(ui_style::surface(&t, fill))
                .font_weight(FontWeight::SEMIBOLD)
                .line_height(px(height - 2.))
                .text_color(rgb(ink))
                .child(label(kind.to_owned(), badge_size, Elide::Tail)
                    .with_inherited_line_height().align_center_ink()),
        );
        let mut used_width = badge_col_width;
        if action_width > 0. {
            used_width += action_width + gap;
        }
        let key_size = (size * 0.84).max(10.);
        let key_pad = 4.;
        let key_col_width = (measure(w, "Ctrl+9", key_size, FontWeight::MEDIUM) + 2. * key_pad + 4.).max(44.);
        let mut key_slot = div()
            .w(px(key_col_width))
            .flex_none()
            .flex()
            .items_center()
            .justify_center();
        if let Some(hint) = hint {
            let is_return = hint == "↵";
            let key_width = if is_return {
                (height + 8.).min(key_col_width)
            } else {
                (measure(w, hint, key_size, FontWeight::MEDIUM) + 2. * key_pad + 2.)
                    .clamp(height, key_col_width)
            };
            let key = quick_keycap_shell(&t).w(px(key_width)).h(px(height));
            let key = if is_return {
                key.child(ui_style::glyph(ui_catalog::Glyph::ReturnKey, key_size, quick_detail_ink(&t, false)))
            } else {
                key.px(px(key_pad)).line_height(px(height - 2.))
                    .child(label(hint, key_size, Elide::Tail)
                        .with_inherited_line_height().align_center_ink())
            };
            key_slot = key_slot.child(key);
        }
        trailing = trailing.child(key_slot);
        used_width += key_col_width + gap;
        (trailing, used_width)
    }

    fn result_location(&self, key: &str, full: String, selected: bool,
        m: Metrics, cx: &App) -> AnyElement {
        let theme = self.theme.read(cx).clone();
        let size = ui_style::Metrics::new(&theme).quick_details_size;
        let hint = theme.clone();
        let show_path = crate::shared_preferences::entity(cx).read(cx).prefs.show_file_path_tooltip;
        div().id(SharedString::from(key.to_owned()))
            .w_full().min_w_0().h(px(result_layout::parent_height(size)))
            .flex().items_center().truncate().text_size(px(size))
            .line_height(px((size * 1.25).ceil()))
            .text_color(rgb(quick_detail_ink(&theme, selected)))
            .child(crate::ui_elided_label::label(crate::ui_elided_label::directory_label::display(&full),
                size, crate::ui_elided_label::Elide::Directory)
                .with_inherited_line_height())
            .when(show_path && !full.is_empty() && context_visibility::show_row_hint(self.host_menu_requested)
                && quick_auto_path_hint(m.viewport_width,theme.font_size,theme.details_font_size),
                |path| path.tooltip(move |_,cx| cx.new(|_| ui_style::Hint {
                    text: full.clone(), theme: hint.clone(),
                }).into()))
            .into_any_element()
    }

    fn render_indexed_quick_row(&mut self, row: QuickRow, slot: usize, list_width: f32, m: Metrics, w: &mut Window,
        cx: &mut Context<Self>) -> AnyElement {
        let excerpt = row.excerpt.as_ref().and_then(|hit| {
            quick_modes::excerpt(hit, self.theme.read(cx), self.content_projection.line_limit)
        });
        self.quick_row(row.actor_index, row, slot, list_width, excerpt, m, w, cx)
    }

    fn quick_row(
        &mut self,
        index: usize,
        row: QuickRow,
        slot: usize,
        list_width: f32,
        excerpt: Option<(AnyElement,usize)>,
        m: Metrics,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme.read(cx).clone();
        let roles = ui_style::Metrics::new(&t);
        let (style,_) = result_style(&t,m.viewport_width);
        let focus = self.focus_handle(
            &format!("quick-result-{index}"),
            row.open.is_none() || self.host.is_none(),
            w,
            cx,
        );
        let open = row.open.clone();
        let keyboard_open = open.clone();
        let mouse_click = row.click.clone();
        let name_hit = crate::item_interaction::NameHit::default();
        let context_key = row.key.clone();
        let clicked_key = row.key.clone();
        let keyboard_focus = focus.clone();
        let hovered = self.hovered_result.as_ref() == Some(&row.key);
        let row_surface = div().id(SharedString::from(format!("quick-row-{}", row.key)));
        let row_height=style.row+quick_modes::excerpt_height(&t,excerpt.as_ref().map_or(0,|(_,n)|*n));
        let narrow = row.narrow.filter(|_| row.open.is_some() && self.host.is_some());
        let hint = self.register_quick_result(quick_interaction::ResultRow {
            focus: format!("quick-result-{index}"), key: row.key.clone(), item: quick_interaction::Item::File(row.entry.clone()), slot,
            open: open.clone(), reveal: row.reveal.clone(), copy: row.copy_path.clone(),
            open_with: row.open_with, properties: row.properties, narrow: narrow.clone(),
            select: row.select, context: row.context, excerpt: None,
        });
        let primary_visual = self.quick_visual_selected(&row.key);
        let mut content = self.track_result_hover(row_surface, row.key.clone(), cx)
            .track_focus(&focus)
            .tab_stop(open.is_some() && self.host.is_some())
            .h(px(row_height))
            .flex_shrink_0()
            .min_w_0()
            .flex()
            .flex_col()
            .px(px(style.row_padding()))
            .rounded(px(roles.row_radius.max(9.)))
            .border_1()
            .border_color(if primary_visual {
                rgba((t.accent << 8) | 0x44).into()
            } else {
                transparent_black()
            })
            .when(hovered && !primary_visual, |d| d.bg(rgb(quick_hover_ink(&t))))
            .when(primary_visual, |d| {
                d.bg(rgb(quick_selected_ink(&t)))
            })
            .text_color(rgb(if row.open.is_some() && self.host.is_some() {
                t.text
            } else {
                t.muted
            }));
        // Always reserve the same icon column, including a missing/late icon.
        // Launcher hierarchy: filename first, directly actionable directory below.
        // The same two-line geometry owns paint, scroll and keyboard page sizes.
        let name=div().min_w_0().truncate().line_height(px((roles.quick_name_size*1.25).ceil())).text_size(px(roles.quick_name_size))
            .when(primary_visual, |d| d.font_weight(FontWeight::SEMIBOLD)).child(
            crate::ui_elided_label::label(row.title.clone(),roles.quick_name_size,
                crate::ui_elided_label::Elide::Middle).with_inherited_line_height()
                .with_search_matches(row.title_matches,rgb(t.accent).into()).with_name_hit(name_hit.clone(),row.title.len()));
        let app = row.kind == fm_settings::localization::tr("应用程序");
        let (filename, kind) = if app {
            ("application.exe", fm_settings::localization::tr("quick.result.app"))
        } else { (row.entry.name.as_str(), row.kind.as_str()) };
        let (actions, trailing_width) = self.quick_row_trailing(&row.key, &format!("quick-result-{index}"),
            &index.to_string(), (filename, row.entry.is_dir, kind), hint, primary_visual && open.is_some(),
            (row.reveal, row.copy_path), list_width, m, w, cx);
        let path_width = (list_width - 2. * style.row_padding() - 2. - style.glyph_slot - 2. * style.gap
            - trailing_width).max(0.);
        let parent = if let Some(((run, folder), target)) = narrow.zip(row.file.path.parent())
            .zip(self.quick_interaction.path_target(&row.key, w)) {
            self.quick_result_path(index, folder, run, target, path_width, primary_visual, m, w, cx)
        } else {
            self.result_location(&format!("quick-path-{index}"), row.location.clone(), primary_visual, m, cx)
        };
        let columns = quick_modes::result_columns(
            style, row.icon, name, parent, excerpt.map(|(card, _)| card), actions);
        content = content.relative().child(columns)
            .when(primary_visual, |d| d.child(quick_selection_mark(&t, row_height)))
            .child(self.focus_measure(
            &format!("quick-result-{index}"),
            &self.quick_scroll,
            cx,
        ));
        if row.open.is_some() && self.host.is_some() {
            content = content
                .cursor_pointer()
                .hover(|s| {
                    s.bg(rgb(if primary_visual { quick_selected_ink(&t) } else { quick_hover_ink(&t) }))
                })
                .focus(|s| s.border_color(rgb(t.accent)))
                .active(|s| s.bg(rgb(quick_pressed_ink(&t))))
                .on_key_down(cx.listener(move |s, event: &KeyDownEvent, w, cx| {
                    let modifiers = event.keystroke.modifiers;
                    if keyboard_focus.is_focused(w)&&event.keystroke.key=="enter"&&!modifiers.modified() {
                        if !event.is_held {s.dispatch(Action::Host(keyboard_open.clone()),cx);}
                        cx.stop_propagation();return;
                    }
                }))
                .on_mouse_down(MouseButton::Right, cx.listener(move |s, _: &MouseDownEvent, w, cx| {
                    s.quick_side_for(&context_key, quick_interaction::SideMode::Actions, w, cx);
                    cx.stop_propagation();
                }))
                .on_click(cx.listener(move |s, event: &ClickEvent, w, cx| {
                    // Enter/Space key-up also generates a default Click. Only
                    // key-down owns keyboard activation; mouse routing stays intact.
                    if event.is_keyboard() {cx.stop_propagation();return;}
                    if event.click_count() == 1 && !event.modifiers().modified() {
                        s.quick_follow_clicked(&clicked_key, w, cx);
                    }
                    if let (Some(click), Some(host)) = (&mouse_click, &s.host) {
                        let name = crate::item_interaction::name_contains(&name_hit, event.mouse_position());
                        let _ = host.update(cx, |host, cx| click(event, name, w.scale_factor(), host, cx));
                    }
                    cx.stop_propagation();
                }));
        }
        if let Some(frame) = &self.frame {
            crate::semantic::element(
                content,
                layout::native_id(&format!("quick-result-{index}"), None).unwrap(),
                54100,
                fm_platform_windows::accessibility::Role::Button,
                row.title,
                open.map(|run| crate::semantic::Route::Button {
                    key: "quick-result-open",
                    run,
                }),
                Some(focus),
                frame,
            )
            // Keep the full unelided path and type available to assistive technology.
            .description(Some(format!("{} · {}",row.kind,row.location)))
            .focus_outline(false).selected(primary_visual)
            .disabled(row.open.is_none() || self.host.is_none())
            .into_any_element()
        } else {
            content.into_any_element()
        }
    }
    fn render_quick_context(
        &mut self,
        m: Metrics,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (position, title, actions) = self.quick_context.clone()?;
        let t = self.theme.read(cx).clone();
        let width = 240f32.min((m.viewport_width - m.gap * 4.).max(100.));
        let height = m.control * 4. + m.gap * 2.;
        let x = f32::from(position.x)
            .min((m.viewport_width - width - m.gap * 2.).max(0.))
            .max(0.);
        let y = f32::from(position.y)
            .min((f32::from(w.viewport_size().height) - height - m.gap * 2.).max(0.))
            .max(0.);
        let mut menu = div()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(width))
            .p(px(m.gap))
            .rounded(px(ui_style::Metrics::new(&t).card_radius))
            .bg(crate::ui_style::surface(&t, t.panel))
            .border_1()
            .border_color(rgb(t.border))
            .shadow(ui_style::elevation::shadows(&t, ui_style::elevation::Elevation::Popover))
            .occlude()
            .flex()
            .flex_col()
            .gap(px(m.gap / 2.))
            .child(div().truncate().text_color(rgb(t.muted)).child(title))
            .on_mouse_down_out(cx.listener(|s, _, _, cx| {
                s.quick_context = None;
                cx.notify();
            }));
        for (i, (id, command)) in actions.into_iter().enumerate() {
            menu = menu.child(self.button(
                &format!("quick-context-{i}"),
                id.spec().label,
                Action::Host(command.clone()),
                false,
                Kind::Menu,
                command.is_none(),
                None,
                m,
                w,
                cx,
            ));
        }
        Some(menu.into_any_element())
    }
    /// Escape actions reach the host before key-down listeners. Both paths use this priority.
    pub fn dismiss_popup(&mut self, cx: &mut Context<Self>) -> bool {
        if self.quick_context.take().is_some() {
            cx.notify();
            true
        } else if self.calendar.take().is_some() {
            cx.notify();
            true
        } else if self.popup.is_some() {
            let submenu_closed = self.command_popup.as_ref().is_some_and(|popup| {
                popup.menu.update(cx, |menu, cx| menu.escape_submenu(cx))
            });
            if !submenu_closed { self.cancel_popup(true, cx); }
            true
        } else {
            false
        }
    }
    fn key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.content_menu.open && event.keystroke.key=="escape" && !self.composing(cx){
            self.content_menu.open=false; self.pending_focus=Some("quick-content-mode".into());cx.notify();cx.stop_propagation();return;
        }
        if self.composing(cx) {
            return;
        }
        if matches!(
            event.keystroke.key.as_str(),
            "left" | "right" | "up" | "down" | "home" | "end"
        ) {
            if let Some(index) = self.choice_focus.iter().position(|f| f.is_focused(w)) {
                let length = self.choice_focus.len();
                let next = match event.keystroke.key.as_str() {
                    "home" => 0,
                    "end" => length - 1,
                    "left" | "up" => index.saturating_sub(1),
                    _ => (index + 1).min(length - 1),
                };
                w.focus(&self.choice_focus[next]);
                cx.stop_propagation();
                return;
            }
        }
        if event.keystroke.key == "escape" {
            if self.quick_context.is_some() {
                self.quick_context = None;
                cx.notify();
            } else if self.calendar.is_some() {
                self.calendar = None;
                cx.notify();
            } else if self.popup.is_some() {
                self.cancel_popup(true, cx);
            } else if self.surface == Surface::Quick {
                self.dispatch(Action::Host(self.close.clone()), cx);
            }
            cx.stop_propagation();
        }
    }
}
/// Thin module action -> common presentation mapping. It never duplicates the host capability gate.
fn command_id(key: &str, action: &Action) -> Option<CommandId> {
    Some(match action {
        Action::Calendar(_) => CommandId::CalendarOpen,
        Action::CalendarMonth(step) if *step < 0 => CommandId::CalendarPrevious,
        Action::CalendarMonth(_) => CommandId::CalendarNext,
        Action::Page { .. } if key == "search-page-previous" => CommandId::PreviousPage,
        Action::Page { .. } => CommandId::NextPage,
        Action::ClearQuery => CommandId::ClearQuery,
        Action::Popup(Flyout::Scope) => CommandId::ScopeMenu,
        Action::Popup(Flyout::Matching) => CommandId::SearchMatching,
        Action::Host(_) if key == "search-more" => CommandId::MoreResults,
        Action::Submit => CommandId::SearchSubmit,
        Action::Cancel => CommandId::SearchCancel,
        Action::Reset => CommandId::SearchReset,
        Action::Scope("directory") => CommandId::ScopeDirectory,
        Action::Scope("subtree") => CommandId::ScopeSubtree,
        Action::Scope(_) => CommandId::ScopeGlobal,
        Action::Flag("case") => CommandId::SearchCase,
        Action::Flag("path") => CommandId::SearchPath,
        Action::Flag("regex") => CommandId::SearchRegex,
        Action::Flag(_) => CommandId::SearchGrammar,
        Action::Direction(false) => CommandId::SortAscending,
        Action::Direction(true) => CommandId::SortDescending,
        Action::ClearHistory => CommandId::SearchClearHistory,
        Action::Category(_) => CommandId::SearchCategory,
        Action::Sort(_) => CommandId::SortMenu,
        Action::Popup(Flyout::Type | Flyout::Categories) => CommandId::SearchCategory,
        Action::Popup(Flyout::Size) => CommandId::SearchSize,
        Action::Popup(Flyout::Date) => CommandId::SearchDate,
        Action::Popup(Flyout::Sort) => CommandId::SortMenu,
        Action::Popup(Flyout::History) => CommandId::SearchHistory,
        Action::Popup(Flyout::Suggestions) => CommandId::SearchSuggestions,
        Action::Host(_) if key == "quick-context-0" => CommandId::Open,
        Action::Host(_) if key == "quick-context-1" => CommandId::Reveal,
        Action::Host(_) if key == "quick-context-2" => CommandId::CopyPath,
        Action::Host(_) if key == "search-settings" => CommandId::Settings,
        Action::Host(_) if key == "search-close" => CommandId::CloseWindow,
        Action::Host(_) if key.starts_with("quick-reveal-") => CommandId::Reveal,
        Action::Host(_) if key.starts_with("quick-copy-path-") => CommandId::CopyPath,
        _ => return None,
    })
}

impl Render for SearchPanel {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme.read(cx).clone();
        let m = self.metrics(w, cx);
        self.choice_focus.clear();
        if self.filter_only {
            let body=self.render_filter_only(m,w,cx);
            if let Some(key)=self.pending_focus.take() {
                if let Some(focus)=self.controls.get(&key) {w.focus(focus);}
            }
            return body;
        }
        let query = (self.surface!=Surface::Page).then(||self.query_row(m,w,cx));
        self.category_keys.clear();
        let controls = (self.surface != Surface::Quick).then(|| self.filter_bar(m, w, cx));
        let measured=cx.entity().downgrade();
        let mut panel = div()
            .id("search-surface")
            .relative()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap(px(if self.surface == Surface::Quick { m.gap / 2. } else { m.gap * 0.75 }))
            .text_color(rgb(t.text))
            .text_size(px(t.details_font_size))
            .font(ui_style::font(&t))
            .on_key_down(cx.listener(Self::key))
            .when(self.surface!=Surface::Quick,|panel|panel.child(canvas(move|bounds,_,cx| {
                let width=f32::from(bounds.size.width);
                if !width.is_finite() || width<=0. {return;}
                let measured=measured.clone();
                cx.defer(move|cx|{let _=measured.update(cx,|panel,cx|{
                    if panel.surface!=Surface::Quick && panel.surface_width.is_none_or(|old|(old-width).abs()>0.5) {
                        panel.surface_width=Some(width);cx.notify();
                    }
                });});
            },|_,_,_,_|{}).absolute().size_full()))
            .children(query)
            .children(controls);
        if self.surface == Surface::Quick {
            if self.content_menu.open {
                panel = panel.child(div().absolute().inset_0().child(self.mode_popup(w, cx)));
            }
            if self.quick_summary_height(m, cx) > 0. {
                panel = panel.child(self.quick_filter_summary(m, w, cx));
            }
            if let Some(popup) = self.popup {
                let epoch = self.popup_epoch;
                let body = self.popup_body(popup, m, w, cx);
                let actions = matches!(popup, Flyout::Scope | Flyout::Type | Flyout::Size
                    | Flyout::Date | Flyout::Sort)
                    .then(|| self.quick_popup_actions(popup, m, w, cx));
                let header = if popup == Flyout::Matching {
                    self.quick_filter_header(m, w, cx)
                } else if popup == Flyout::History {
                    let clear = self.button("search-clear-history", fm_settings::localization::tr("清空查询历史"),
                        Action::ClearHistory, false, Kind::Quiet,
                        !self.history_enabled || self.history.entries().is_empty(), Some(popup), m, w, cx);
                    div().h(px(m.filter)).flex_shrink_0().flex().items_center().justify_between()
                        .child(div().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(popup.title()))
                        .child(clear)
                } else {
                    div().flex_shrink_0().font_weight(FontWeight::SEMIBOLD).child(popup.title())
                };
                let surface = div().id("quick-search-filter-panel")
                    .h(px((self.quick_popup_height - m.gap / 2.).max(1.)))
                    .min_w_0().flex_shrink_0().flex().flex_col().gap(px(m.gap / 2.))
                    .p(px(m.gap))
                    .rounded(px(ui_style::Metrics::new(&t).card_radius))
                    .border_1().border_color(quick_hairline(&t))
                    .bg(ui_style::surface(&t, quick_query_well(&t)))
                    .on_mouse_down(MouseButton::Left, |_,_,cx|cx.stop_propagation())
                    .on_mouse_down(MouseButton::Right, |_,_,cx|cx.stop_propagation())
                    .on_mouse_down_out(cx.listener(move |_, _, _, cx| {
                        let panel = cx.entity().downgrade();
                        cx.defer(move |cx| { let _ = panel.update(cx, |s, cx| {
                            if s.popup_epoch == epoch { s.cancel_popup(false, cx); }
                        }); });
                    }))
                    .child(header)
                    .child(body.id("search-flyout-scroll").min_w_0().min_h_0().flex_1()
                        .overflow_y_scroll()
                        .track_scroll(&self.popup_scroll))
                    .children(actions);
                panel = panel.child(quick_enter(self.popup_animation.id("quick-filter-entry"), surface, &t, 4.));
            }
        }
        if !self.filter_message().is_empty() && self.popup.is_none() {
            let hint = self.filter_message().to_owned();
            let hint_theme = t.clone();
            panel = panel.child(div().id("search-query-notice").text_color(rgb(if self.notice.is_empty(){t.muted}else{t.danger}))
                .tooltip(move |_, cx| cx.new(|_| ui_style::Hint {
                    text: hint.clone(), theme: hint_theme.clone(),
                }).into())
                .when(self.surface == Surface::Quick, |d| {
                    d.h(px((t.details_font_size * 1.5).ceil() * 2.)).line_clamp(2)
                }).child(self.filter_message().to_owned()));
        }
        if let Some(key) = self.pending_focus.take() {
            if let Some(focus) = self.controls.get(&key) {
                w.focus(focus);
            }
        }
        // Subscriptions are retained with the original inputs for the panel lifetime.
        let _ = &self.subscriptions;
        panel
    }
}

fn quick_style(theme: &ThemeSnapshot) -> compact::Style {
    let roles = ui_style::Metrics::new(theme);
    compact::Style { query: roles.quick_query_height, control: roles.control_height,
        row: roles.quick_result_height, glyph_slot: roles.quick_glyph_slot.max(roles.control_height),
        details: roles.quick_details_size, gap: theme.gap.max(4.) }
}

fn result_style(theme:&ThemeSnapshot,width:f32)->(compact::Style,result_layout::Row) {
    let mut style=quick_style(theme);
    let roles=ui_style::Metrics::new(theme);
    let row=result_layout::measure(width,roles.quick_name_size,roles.quick_details_size,
        style.control,style.row,style.glyph_slot,style.gap);
    style.row = row.height;
    (style,row)
}

pub(crate) fn initial_quick_height(theme: &ThemeSnapshot) -> f32 {
    let style = quick_style(theme);
    compact::Extent::for_content(style, compact::WINDOW_LIMIT, style.footer_height(), 0., 0.).window_height
}

pub(crate) const QUICK_PREFERRED_WIDTH: f32 = 736.;
pub(crate) const QUICK_MINIMUM_HEIGHT: f32 = compact::WINDOW_MINIMUM;

struct QuickFeedback {
    glyph: ui_catalog::Glyph,
    title: String,
    hint: Option<String>,
}

impl QuickFeedback {
    fn new(glyph: ui_catalog::Glyph, title: &'static str) -> Self {
        Self { glyph, title: fm_settings::localization::tr(title).into(), hint: None }
    }

    fn files(state: quick_feedback::Feedback, has_apps: bool, error: Option<&str>) -> Self {
        use quick_feedback::Feedback;
        use ui_catalog::Glyph;
        let (glyph, title, hint) = match state {
            Feedback::Building => (Glyph::Refresh, "正在建立索引", None),
            Feedback::Updating => (Glyph::Refresh, "正在更新索引范围…", None),
            Feedback::Unavailable => (Glyph::Info, "索引暂不可用", error.map(quick_error_summary)),
            Feedback::Searching => (Glyph::Refresh, "正在搜索…", None),
            Feedback::Displaying => (Glyph::Refresh, "正在显示结果…", None),
            Feedback::Limited => (Glyph::Info, "搜索范围暂不完整", None),
            Feedback::Empty => (Glyph::Search,
                if has_apps { "未找到匹配的文件" } else { "未找到匹配项" },
                Some(fm_settings::localization::tr("试试其他关键词或减少筛选条件").into())),
        };
        Self { hint, ..Self::new(glyph, title) }
    }

    fn failure(error: &str) -> Self {
        Self { glyph: ui_catalog::Glyph::Info, title: quick_error_summary(error), hint: Some(error.to_owned()) }
    }

    fn render(&self, theme: &ThemeSnapshot, frame: &crate::semantic::Frame) -> AnyElement {
        let theme = theme.clone();
        let fill = quick_accent_fill(&theme);
        let ink = if quick_contrast(theme.accent, fill) >= 3. { theme.accent } else { theme.text };
        let hint = self.hint.clone().unwrap_or_else(|| self.title.clone());
        let row = div().id("quick-search-feedback").min_w_0().flex().items_center()
            .gap(px(theme.gap.max(4.) * 0.75))
            .child(div().size(px(22.)).flex_none().flex().items_center().justify_center()
                .rounded(px(ui_style::Metrics::new(&theme).control_radius.min(11.)))
                .bg(rgb(fill)).child(ui_style::glyph(self.glyph, 13., ink)))
            .child(div().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(self.title.clone()))
            .tooltip(move |_, cx| cx.new(|_| ui_style::Hint {
                text: hint.clone(), theme: theme.clone(),
            }).into());
        crate::semantic::element(row, 54138, 54100, fm_platform_windows::accessibility::Role::Label,
            self.title.clone(), None, None, frame)
            .description(self.hint.clone())
            .into_any_element()
    }
}

// Keep diagnostic paths and OS details in the tooltip and trace, not in the query line.
fn quick_error_summary(error:&str)->String {
    scope_notice::root_failure(error)
        .map(|msg|fm_settings::localization::tr(msg).to_owned())
        .unwrap_or_else(||fm_settings::localization::validation_error(error))
}

use crate::ui_style::color_math::{contrast as quick_contrast, mix as quick_mix};
fn quick_shell_fill(t: &ThemeSnapshot) -> Background {
    let top = quick_mix(t.canvas, t.raised, 4, 5);
    let top = if quick_contrast(t.text, top) >= 4.5 && quick_contrast(t.muted, top) >= 4.5 {
        top
    } else {
        t.canvas
    };
    linear_gradient(165., linear_color_stop(ui_style::surface(t, top), 0.),
        linear_color_stop(ui_style::surface(t, t.canvas), 1.))
}
fn quick_hairline(t: &ThemeSnapshot) -> Hsla {
    rgba((quick_mix(t.border, t.text, 1, 6) << 8) | 0x73).into()
}
pub(crate) fn row_action_capsule(theme: &ThemeSnapshot, gap: f32) -> Div {
    div().flex_none().flex().items_center().gap(px(gap))
        .rounded(px(ui_style::Metrics::new(theme).control_radius))
        .bg(ui_style::surface(theme, quick_query_well(theme)))
}

pub(crate) fn row_action_feedback(button: Stateful<Div>, theme: &ThemeSnapshot) -> Stateful<Div> {
    let base = quick_selected_ink(theme);
    let edge = rgba((theme.accent << 8) | 0x70);
    let hover = rgb(ui_style::blend(theme.accent, base, 0.14));
    let press = rgb(ui_style::blend(theme.accent, base, 0.24));
    button.border_1().border_color(transparent_black())
        .hover(|d| d.bg(hover))
        .focus(|d| d.bg(hover).border_color(edge))
        .active(|d| d.bg(press).border_color(edge))
}

pub(crate) fn quick_enter<E: IntoElement + Styled + 'static>(
    id: impl Into<ElementId>,
    element: E,
    theme: &ThemeSnapshot,
    distance: f32,
) -> AnyElement {
    let duration = ui_style::motion_duration(theme, ui_style::MotionRole::Popup)
        .min(Duration::from_millis(140));
    if duration.is_zero() {
        return element.into_any_element();
    }
    element.with_animation(id, Animation::new(duration).with_easing(ui_style::motion::ease_out),
        move |element, p| element.relative().top(px(distance * (1. - p).powi(2))).opacity(0.76 + 0.24 * p))
        .into_any_element()
}
fn quick_section_height(style: compact::Style) -> f32 {
    (style.details * 1.5).ceil() + style.gap / 2.
}
fn quick_section(
    section: result_layout::Section,
    slot: usize,
    style: compact::Style,
    theme: &ThemeSnapshot,
    frame: &crate::semantic::Frame,
) -> AnyElement {
    use result_layout::Section::*;
    use ui_catalog::Glyph;
    let (key, icon) = match section {
        Apps => ("应用程序", Glyph::Applications),
        Files => ("文件", Glyph::Files),
        Folders => ("文件夹", Glyph::Folder),
        FilesAndFolders => ("文件与文件夹", Glyph::FolderText),
        Contents => ("正文匹配", Glyph::Document),
    };
    let label = fm_settings::localization::tr(key);
    let ink = quick_detail_ink(theme, false);
    let icon_size = (style.details + 2.).clamp(14., 18.);
    let heading = div().flex_none().h(px(quick_section_height(style))).px(px(style.row_padding())).pt(px(2.))
        .flex().items_center().gap(px(style.gap))
        .text_size(px((style.details - 0.5).max(11.5))).text_color(rgb(ink))
        .child(div().flex_none().flex().items_center().gap(px(6.))
            .child(ui_style::glyph(icon, icon_size, ink))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(label)))
        .child(div().flex_1().h(px(1.)).bg(rgba((theme.border << 8) | 0x55)));
    crate::semantic::element(heading, 54760 + slot as u64, 54100,
        fm_platform_windows::accessibility::Role::Label, label, None, None, frame).into_any_element()
}
fn quick_accent_fill(t: &ThemeSnapshot) -> u32 {
    let fill = quick_mix(t.canvas, t.accent, 1, 7);
    if quick_contrast(t.text, fill) >= 4.5 { fill } else { t.canvas }
}
fn quick_query_well(t:&ThemeSnapshot)->u32 {
    // A quiet well distinguishes the editor from ordinary rows without a divider.
    let hover_well=if t.skin == fm_contracts::Skin::Light {
        quick_mix(t.canvas,t.panel,3,4)
    } else {
        quick_mix(t.canvas,t.hover,5,8)
    };
    let well=if hover_well==t.canvas {quick_mix(t.canvas,t.text,1,24)} else {hover_well};
    if quick_contrast(t.text,well)>=4.5 {well} else {t.canvas}
}
fn quick_hover_ink(t:&ThemeSnapshot)->u32 {
    let hover=quick_mix(t.canvas,t.hover,3,4);
    if quick_contrast(t.text,hover)>=4.5 {hover} else {t.canvas}
}
fn quick_selected_ink(t:&ThemeSnapshot)->u32 {
    // Respect precise user-defined selection tokens; only stock themes get extra tint.
    let candidate=quick_mix(t.selected,t.accent,1,10);
    // Do not sacrifice already readable directory text for decoration.
    if !t.custom_colors && quick_contrast(t.text,candidate)>=4.5
        && !(quick_contrast(t.muted,t.selected)>=4.5 && quick_contrast(t.muted,candidate)<4.5) {
        candidate
    } else {t.selected}
}
fn quick_pressed_ink(t: &ThemeSnapshot) -> u32 {
    let base = quick_selected_ink(t);
    let pressed = quick_mix(base, t.accent, 2, 9);
    if quick_contrast(t.text, pressed) >= 4.5 { pressed } else { base }
}
fn quick_selection_mark(t: &ThemeSnapshot, row_height: f32) -> Div {
    let height = (row_height - 10.).clamp(14., 24.);
    let ink = if quick_contrast(t.accent, quick_selected_ink(t)) >= 3. { t.accent } else { t.text };
    div().absolute().left(px(1.5)).top(px((row_height - height) / 2.))
        .w(px(2.5)).h(px(height)).rounded_full().bg(rgb(ink))
}
fn quick_keycap_shell(t: &ThemeSnapshot) -> Div {
    ui_style::keycap::shell(t, quick_query_well(t), quick_detail_ink(t, false), t.border)
}

fn quick_keycap(label: &'static str, t: &ThemeSnapshot) -> Div {
    quick_keycap_shell(t).min_w(px(20.)).h(px((t.details_font_size * 1.5).ceil().max(20.)))
        .px(px(5.)).font_family("Consolas")
        .shadow(vec![ui_style::elevation::control(t)])
        .child(label)
}
fn quick_detail_ink(t:&ThemeSnapshot,selected:bool)->u32 {
    let (base,hover)=if selected {
        let selected=quick_selected_ink(t);
        (selected,selected)
    } else {(t.canvas,quick_hover_ink(t))};
    let readable = |fg| quick_contrast(fg,base)>=4.5 && quick_contrast(fg,hover)>=4.5;
    // Prefer the softest readable shade, rather than jumping straight to primary.
    for weight in [0, 1, 2, 4] {
        let tone=quick_mix(t.muted,t.text,weight,8);
        if readable(tone) {return tone;}
    }
    t.text
}
#[cfg(test)]
mod quick_detail_contrast_tests {
    use super::*;
    #[test] fn default_selected_details_use_readable_theme_text() {
        for skin in [fm_contracts::Skin::Light,fm_contracts::Skin::Dark,fm_contracts::Skin::Forest] {
            let t=ThemeSnapshot::new(skin,0);
            assert_ne!(quick_query_well(&t),t.canvas);
            assert!(quick_contrast(t.text,quick_query_well(&t))>=4.5);
            assert!(quick_contrast(quick_detail_ink(&t,true),quick_selected_ink(&t))>=4.5);
            assert!(quick_contrast(quick_detail_ink(&t,false),t.canvas)>=4.5);
            assert!(quick_contrast(quick_detail_ink(&t,false),quick_hover_ink(&t))>=4.5);
        }
    }
    #[test] fn adequate_custom_muted_color_is_preserved() {
        let mut t=ThemeSnapshot::new(fm_contracts::Skin::Dark,0);
        t.custom_colors=true;t.muted=t.text;t.accent=0xe5b37b;
        assert_eq!(quick_selected_ink(&t),t.selected);
        assert_eq!(quick_detail_ink(&t,true),t.muted);
        assert!(quick_contrast(t.text,quick_query_well(&t))>=4.5);
    }
}

// Full-path hover cards can cover the entire native popup at narrow widths or
// large typography. Keep paths in semantic names and explicit path commands;
// do not change global Hint positioning or the input/focus lifecycle.
fn quick_auto_path_hint(width:f32,name:f32,details:f32)->bool {
    width.is_finite() && name.is_finite() && details.is_finite()
        && width>420. && name>0. && name<22. && details>0. && details<18.
}
#[cfg(test)]
mod quick_auto_path_hint_tests {
    use super::quick_auto_path_hint;
    #[test] fn narrow_and_large_type_disable_automatic_full_path_cards() {
        assert!(!quick_auto_path_hint(360.,24.,20.));
        assert!(!quick_auto_path_hint(420.,14.,12.));
        assert!(!quick_auto_path_hint(620.,24.,20.));
        assert!(!quick_auto_path_hint(620.,14.,18.));
        assert!(!quick_auto_path_hint(f32::NAN,14.,12.));
    }
    #[test] fn normal_width_and_type_preserve_hints() {
        assert!(quick_auto_path_hint(620.,14.,12.));
        assert!(quick_auto_path_hint(421.,16.,14.));
    }
}

fn quick_icon_action(key: &str) -> bool {
    key.starts_with("quick-reveal-") || key.starts_with("quick-copy-path-")
}
