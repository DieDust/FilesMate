//! One editor per search tab. The host supplies its existing virtual result view and actor status.
use super::{Action, FilterCommands, Kind, SearchEvent, SearchPanel, page_state::*};
use crate::{
    input::{Input, Submitted},
    semantic, ui_style,
};
use fm_contracts::{LoadState, ThemeSnapshot};
use fm_query::suggestions::SavedSearch;
use fm_settings::search_preferences::SearchPreferences;
use gpui::{prelude::*, *};

#[derive(Clone, Debug)]
pub enum SearchPageAction {
    Search(SearchEvent),
    Page {
        source: ResultIdentity,
        offset: usize,
    },
}
#[derive(Clone, Debug)]
pub struct SearchPageEvent {
    pub session: u64,
    pub action: SearchPageAction,
}
pub struct SearchPage {
    session: u64,
    panel: Entity<SearchPanel>,
    query: Entity<Input>,
    theme: Entity<ThemeSnapshot>,
    pub(crate) body_host: Option<WeakEntity<crate::Browser>>,
    body: Option<Entity<super::body_ui::ContentView>>,
    picker_generation:u64,
    accepted_identity: Option<ResultIdentity>,
    details_open: bool,
    details_focus: FocusHandle,
    #[cfg(feature="experimental-compact-index")]
    admission_error: Option<String>,
    subscriptions: Vec<Subscription>,
}
pub(crate) fn empty_folder_message(
    theme: &ThemeSnapshot,
    empty: bool,
    hidden: bool,
    frame: &semantic::Frame,
) -> Div {
    let title = fm_settings::localization::tr(if empty {
        "此文件夹为空"
    } else {
        "没有可显示的文件"
    });
    let hint = if hidden && !empty {
        fm_settings::localization::tr("开启“显示隐藏文件”即可查看隐藏项目")
    } else { "" };
    empty_message(theme, crate::ui_catalog::Glyph::Folder, title, hint, false, frame, true)
}

pub(crate) fn folder_search_message(
    theme: &ThemeSnapshot, frame: &semantic::Frame, status: PageStatus<'_>,
    recovery: Option<(String, AnyElement)>,
) -> Div {
    use crate::ui_catalog::Glyph;
    use fm_settings::localization::tr;
    if status.no_matches(status.session) {
        return no_matches_message(theme, frame, true, recovery);
    }
    if status.partial_empty(status.session) {
        let hint = tr("搜索范围暂不完整");
        let caption = recovery.as_ref().filter(|(summary, _)| !summary.is_empty())
            .map_or_else(|| hint.to_owned(), |(summary, _)| format!("{hint} · {summary}"));
        let message = empty_message(theme, Glyph::Info, tr("search.empty.partial"), &caption, false, frame, true);
        return with_recovery(theme, message, recovery);
    }
    let (glyph, title, failure) = match status.state {
        LoadState::Cancelled => (Glyph::Info, tr("搜索已停止"), false),
        LoadState::Failed(_) => (Glyph::Info, tr("搜索暂不可用"), true),
        LoadState::Partial(_) => (Glyph::Info, tr("搜索范围暂不完整"), false),
        _ => (Glyph::Refresh, tr("正在搜索"), false),
    };
    empty_message(theme, glyph, title, "", failure, frame, true)
}

fn no_matches_message(
    theme: &ThemeSnapshot, frame: &semantic::Frame, local: bool, recovery: Option<(String, AnyElement)>,
) -> Div {
    use fm_settings::localization::tr;
    let hint = recovery.as_ref().filter(|(summary, _)| !summary.is_empty()).map_or_else(|| tr("试试其他关键词或减少筛选条件"), |(summary, _)| summary.as_str());
    let message = empty_message(theme, crate::ui_catalog::Glyph::Search, tr("没有匹配项"), hint, false, frame, local);
    with_recovery(theme, message, recovery)
}

fn with_recovery(theme: &ThemeSnapshot, message: Div, recovery: Option<(String, AnyElement)>) -> Div {
    match recovery {
        Some((_, action)) => message.gap(px(ui_style::Metrics::new(theme).gap * 1.5))
            .child(div().max_w_full().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(action)),
        None => message,
    }
}

fn empty_message(
    theme: &ThemeSnapshot, glyph: crate::ui_catalog::Glyph, title: &'static str, caption: &str, failure: bool,
    frame: &semantic::Frame, local: bool,
) -> Div {
    let metrics = ui_style::Metrics::new(theme);
    let (id, parent) = if local { (69615, 2) } else { (55001, 55000) };
    let side = (theme.details_font_size * 2.8).clamp(32., 48.);
    let tone = if failure { theme.danger } else { theme.accent };
    let fill = if failure { super::quick_mix(theme.canvas, tone, 1, 9) } else { super::quick_accent_fill(theme) };
    let ink = if super::quick_contrast(tone, fill) >= 3. { tone } else { theme.text };
    let icon = div().size(px(side)).flex_none().flex().items_center().justify_center()
        .bg(rgb(fill)).rounded(px(metrics.card_radius.min(side / 3.)))
        .child(ui_style::glyph(glyph, (side * 0.58).round(), ink));
    let text = if caption.is_empty() { title.to_owned() } else { format!("{title} · {caption}") };
    let message = div().max_w(px(420.)).min_w_0().flex().flex_col().items_center()
        .gap(px(metrics.gap)).child(icon)
        .child(div().text_center().whitespace_normal().text_size(px(theme.details_font_size + 3.))
            .font_weight(FontWeight::SEMIBOLD).text_color(rgb(if failure { theme.danger } else { theme.text })).child(title))
        .when(!caption.is_empty(), |body| body.child(
            div().min_w_0().whitespace_normal().text_center().text_size(px(theme.details_font_size))
                .text_color(rgb(theme.muted)).child(caption.to_owned())
        ));
    div().flex_1().min_h_0().min_w_0().flex().flex_col().items_center().justify_center()
        .p(px(metrics.gap * 2.))
        .child(semantic::element(message, id, parent, fm_platform_windows::accessibility::Role::Label,
            text, None, None, frame))
}

impl EventEmitter<SearchPageEvent> for SearchPage {}
impl SearchPage {
    /// Allocate a new host Session before this entity; never reuse a directory's session ID.
    pub fn new(
        session: u64,
        search: SavedSearch,
        theme: Entity<ThemeSnapshot>,
        cx: &mut Context<Self>,
    ) -> Self {
        let query = cx.new(|cx| {
            let mut input = Input::new("搜索文件", theme.clone(), cx);
            input.role = crate::input::InputRole::ChromeField;
            input
        });
        let panel = cx.new(|cx| SearchPanel::new(query.clone(), theme.clone(), cx));
        panel.update(cx, |panel, cx| panel.restore(search, cx));
        let events = cx.subscribe(&panel, move |_, _, action: &SearchEvent, cx| {
            cx.emit(SearchPageEvent {
                session,
                action: SearchPageAction::Search(action.clone()),
            });
        });
        let submit = cx.subscribe(&query, |page, _, _: &Submitted, cx| {
            page.panel.update(cx, |panel, cx| panel.apply(cx));
        });
        Self {
            session,
            panel,
            query,
            theme,
            body_host:None, body:None,picker_generation:0,
            accepted_identity: None,
            details_open: false,
            details_focus:cx.focus_handle(),
            #[cfg(feature="experimental-compact-index")]
            admission_error: None,
            subscriptions: vec![events, submit],
        }
    }
    #[cfg(feature="experimental-compact-index")]
    pub(crate) fn admission_error(&mut self,error:Option<String>,cx:&mut Context<Self>){
        self.admission_error=error;cx.notify();
    }
    #[cfg(feature="experimental-compact-index")]
    pub(crate) fn admission_error_value(&self)->Option<String>{self.admission_error.clone()}
    pub(crate) fn revoke_body(&mut self,cx:&mut Context<Self>){self.picker_generation=self.picker_generation.wrapping_add(1);if let Some(body)=self.body.take(){body.update(cx,|view,_|view.revoke());cx.notify();}}
    pub(crate) fn choose_names(&mut self, cx: &mut Context<Self>) {
        let Some(view) = &self.body else { return; };
        let draft = view.read(cx).query_input();
        if draft.read(cx).buffer.marked.is_some() {
            return;
        }
        let term = draft.read(cx).buffer.text.clone();
        self.revoke_body(cx);
        self.query.update(cx, |input, cx| {
            input.buffer.text = term;
            let end = input.buffer.text.len();
            input.buffer.selection = end..end;
            input.buffer.anchor = end;
            input.buffer.marked = None;
            cx.notify();
        });
        self.submit(cx);
        self.request_query_focus(cx);
    }

    pub(crate) fn choose_indexed_body(&mut self, visibility: super::body_ui::IndexedVisibility,
        mode: fm_settings::search_preferences::GlobalSearchMode,
        seed: Option<String>, cx: &mut Context<Self>) {
        if seed.is_none() && let Some(body) = &self.body {
            body.update(cx, |view, cx| view.choose_mode(mode, visibility, cx));
            return;
        }
        let query = self.visible_query(cx);
        if seed.is_none() && query.read(cx).buffer.marked.is_some() {
            return;
        }
        let term = seed.unwrap_or_else(|| query.read(cx).buffer.text.trim().to_owned());
        let Some(host) = self.body_host.clone() else { return; };
        self.revoke_body(cx);
        let (weak, theme, session) = (cx.weak_entity(), self.theme.clone(), self.session);
        let view = cx.new(|cx| super::body_ui::ContentView::new_indexed(visibility, mode, weak, host.clone(), session, theme, cx));
        cx.observe(&view, move |_, _, cx| { let _ = host.update(cx, |_, cx| cx.notify()); }).detach();
        if !term.is_empty() { view.update(cx, |v,cx| v.seed(term,cx)); }
        self.body = Some(view);
        cx.notify();
    }

    pub(crate) fn choose_body(&mut self,cx:&mut Context<Self>){
        let term=self.visible_query(cx).read(cx).buffer.text.trim().to_owned();
        self.start_body_entry(None,term,cx);
    }
    pub(crate) fn start_body_entry(&mut self,root:Option<std::path::PathBuf>,term:String,cx:&mut Context<Self>){
        use fm_settings::search_preferences::GlobalSearchMode as Mode;
        let mode = if self.content_mode(cx) == Mode::Text { Mode::Text } else { Mode::Both };
        if let Some(root)=root {self.revoke_body(cx);self.activate_body_seed(root,term,mode,cx);return;}
        // Keep the active scope and draft usable if the chooser is cancelled.
        self.picker_generation=self.picker_generation.wrapping_add(1);
        let ticket=self.picker_generation;
        let pick=crate::file_dialog::prompt_for_paths(PathPromptOptions{files:false,directories:true,multiple:false,prompt:Some(fm_settings::localization::tr("只搜所选文件夹本层：TXT、MD、DOCX、XLSX、PPTX、短文本型 PDF").into())}, cx);
        cx.spawn(async move|page,cx|{if let Ok(Ok(Some(paths)))=pick.await{if paths.len()==1{let root=paths[0].clone();let _=page.update(cx,|p,cx|{if p.picker_generation==ticket{p.revoke_body(cx);p.activate_body_seed(root,term,mode,cx);}});}}}).detach();
    }
    pub(crate) fn activate_body(&mut self,root:std::path::PathBuf,cx:&mut Context<Self>){
        self.activate_body_seed(root,String::new(),fm_settings::search_preferences::GlobalSearchMode::Both,cx);
    }
    fn activate_body_seed(&mut self,root:std::path::PathBuf,term:String,
        mode:fm_settings::search_preferences::GlobalSearchMode,cx:&mut Context<Self>){
        let Some(host)=self.body_host.clone()else{return};let weak=cx.weak_entity();let theme=self.theme.clone();let session=self.session;
        let view=cx.new(|cx|super::body_ui::ContentView::new(root,mode,weak,host.clone(),session,theme,cx));
        // Results and the footer are rendered by the owning browser. Wake it when
        // the scoped worker publishes rows or the body selection changes.
        cx.observe(&view, move |_, _, cx| {
            let _ = host.update(cx, |_, cx| cx.notify());
        }).detach();
        if !term.is_empty(){view.update(cx,|v,cx|v.seed(term,cx));}
        self.body=Some(view);cx.notify();
    }
    pub(crate) fn content_mode(&self, cx: &App) -> fm_settings::search_preferences::GlobalSearchMode {
        self.body.as_ref().map(|body| body.read(cx).mode()).unwrap_or_default()
    }
    pub(crate) fn body_view(&self) -> Option<Entity<super::body_ui::ContentView>> {
        self.body.clone()
    }

    pub(crate) fn body_result_counts(&self, cx: &App) -> Option<(usize, usize)> {
        self.body.as_ref().map(|view| view.read(cx).result_counts())
    }

    pub fn session(&self) -> u64 {
        self.session
    }
    pub fn panel(&self) -> Entity<SearchPanel> {
        self.panel.clone()
    }
    pub fn query(&self) -> Entity<Input> {
        self.query.clone()
    }
    pub(crate) fn visible_query(&self, cx: &App) -> Entity<Input> {
        self.body.as_ref().map(|v| v.read(cx).query_input()).unwrap_or_else(|| self.query.clone())
    }

    pub fn preferences(
        &mut self,
        prefs: &SearchPreferences,
        commands: Option<FilterCommands>,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.panel.update(cx, |panel, cx| {
            panel.preferences(prefs, cx)?;
            if let Some(commands) = commands {
                panel.configure_filter_commands(commands, cx);
            }
            Ok(())
        })
    }
    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if !active {self.revoke_body(cx);}
        self.panel
            .update(cx, |panel, cx| panel.set_active(active, cx));
    }
    /// Host activation can request focus without restoring/replacing the editor draft.
    pub fn request_query_focus(&mut self, cx: &mut Context<Self>) {
        if let Some(body)=&self.body {
            body.update(cx,|v,cx|v.request_input_focus(cx));
            return;
        }
        self.panel.update(cx, |panel, cx| {
            panel.pending_focus = Some("field-query".into());
            cx.notify();
        });
    }
    pub fn focus_query(&self, window: &mut Window, cx: &App) {
        window.focus(&self.visible_query(cx).read(cx).focus);
    }
    pub fn submit(&mut self, cx: &mut Context<Self>) {
        self.panel.update(cx, |panel, cx| panel.submit(cx));
    }
    /// Call only after installing the matching actor View; request submission is not acceptance.
    pub fn accepted(
        &mut self,
        identity: ResultIdentity,
        search: SavedSearch,
        cx: &mut Context<Self>,
    ) -> bool {
        if identity.ticket.session != self.session {
            return false;
        }
        self.panel
            .update(cx, |panel, cx| panel.accepted(search, cx));
        self.accepted_identity = Some(identity);
        cx.notify();
        true
    }
    pub fn accepted_query(&self, cx: &App) -> Option<(ResultIdentity, SavedSearch)> {
        Some((
            self.accepted_identity?,
            self.panel.read(cx).committed_search()?,
        ))
    }
    pub fn candidate(&self, status: PageStatus<'_>, cx: &App) -> PageCandidate {
        let panel = self.panel.read(cx);
        let accepted = self
            .accepted_query(cx)
            .filter(|(identity, _)| status.can_reuse(self.session, *identity))
            .map(|(_, search)| search);
        PageCandidate::new(self.session, panel.persisted_draft(cx), accepted)
    }
    pub fn title(&self, cx: &App) -> String {
        let query = super::layout::compact(&self.visible_query(cx).read(cx).buffer.text);
        if query.is_empty() {
            fm_settings::localization::tr("搜索").into()
        } else {
            fm_settings::localization::format("搜索 · {}", &[("0", format!("{}", query.chars().take(32).collect::<String>()))])
        }
    }
    /// The disclosure belongs beside the folder status actions, not in a permanent
    /// second footer between result rows and the shell. Keep its keyboard/AX identity.
    pub(crate) fn details_button(page:&Entity<Self>,frame:&semantic::Frame,status:PageStatus<'_>,cx:&mut App)->Option<AnyElement> {
            let owner=page.read(cx).session;
            status.bound_view(owner)?;
            let panel=page.read(cx).panel.clone();
            let idle=super::quick_scope::idle(true,&panel.read(cx).snapshot(cx));
            #[cfg(feature="experimental-compact-index")]
            let idle=idle && !(crate::compact_owner::is_present(cx)&&status.bound_view(owner).is_some());
            if idle{return None;}
            let theme=page.read(cx).theme.read(cx).clone();
            let metrics=ui_style::Metrics::new(&theme);
            let open=page.read(cx).details_open;
            let focus=page.read(cx).details_focus.clone();
            let weak=page.downgrade(); let key=weak.clone(); let key_focus=focus.clone();
            let title=fm_settings::localization::tr(if open {"收起搜索详情"} else {"搜索详情"});
            let button=div().id("search-coverage-details").flex().items_center()
                .px(px(metrics.gap)).text_color(rgb(theme.muted)).cursor_pointer().track_focus(&focus).tab_stop(true)
                .focus(|d|d.underline())
                .on_click(move|e,_,cx|{if !e.is_keyboard(){let _=weak.update(cx,|p,cx|{p.details_open=!p.details_open;cx.notify();});}})
                .on_key_down(move|e,w,cx|{if key_focus.is_focused(w) && matches!(e.keystroke.key.as_str(),"enter"|"space"){
                    if !e.is_held {let _=key.update(cx,|p,cx|{p.details_open=!p.details_open;cx.notify();});}cx.stop_propagation();
                }}).child(title);
            let a11y=page.downgrade();
            Some(semantic::element(button,55005,69640,fm_platform_windows::accessibility::Role::Button,title,
                Some(semantic::Route::Button{key:"search-coverage-details",run:std::rc::Rc::new(move|_,cx|{
                    let _=a11y.update(cx,|p,cx|{p.details_open=!p.details_open;cx.notify();});
                })}),Some(focus),frame).into_any_element())
    }
    /// Mount only the active page. Keep its editor entity and the host Tab's paging/scroll intact.
    /// `results` must be the host's existing details/list view with its normal highlight and routes.
    pub fn render_in_frame(
        page: &Entity<Self>,
        frame: &semantic::Frame,
        results: AnyElement,
        empty_header: AnyElement,
        status: PageStatus<'_>,
        recovery: Option<(String, AnyElement)>,
        window: &mut Window,
        cx: &mut App,
    ) -> semantic::Semantic {
        if page.read(cx).body.is_some() {
            let layout=div().size_full().min_h_0().flex().flex_col().child(results);
            return semantic::element(layout,55000,1,
                fm_platform_windows::accessibility::Role::Group,fm_settings::localization::tr("正文搜索结果"),None,None,frame);
        }
        let (owner, panel, theme) = page.update(cx, |page, cx| {
            page.set_active(true, cx);
            page.panel.update(cx, |panel, cx| {
                panel.busy(
                    status.session == page.session && *status.state == LoadState::Loading,
                    cx,
                );
            });
            (
                page.session,
                page.panel.clone(),
                page.theme.read(cx).clone(),
            )
        });
        let metrics = ui_style::Metrics::new(&theme);
        let draft=panel.read(cx).snapshot(cx);
        let idle=super::quick_scope::idle(true,&draft);
        #[cfg(feature="experimental-compact-index")]
        let idle=idle && !(crate::compact_owner::is_present(cx) && status.bound_view(owner).is_some());
        let caption = status.surface_caption(owner,idle);
        let failure = status.session != owner || !idle && matches!(status.state, LoadState::Failed(_));
        // Header owns the only query input. Empty states keep the real column shell, never old rows.
        // Actor failures and the controls' validation notice remain visible.
        let show_results = !idle;
        let label = |body: AnyElement| {
            semantic::element(
                body,
                55001,
                55000,
                fm_platform_windows::accessibility::Role::Label,
                caption.clone(),
                None,
                None,
                frame,
            )
        };
        let controls = SearchPanel::render_page_in_frame(&panel, frame, cx);
        let mut body = div()
            .id("independent-search-page")
            .font(ui_style::font(&theme))
            .w_full()
            .h_full()
            .min_w_0()
            .min_h_0()
            .px(px(0.))
            .flex()
            .flex_col()
            .text_color(rgb(theme.text))
            .text_size(px(theme.details_font_size))
            .child(controls);
        #[cfg(feature="experimental-compact-index")]
        if let Some(error)=page.read(cx).admission_error.clone(){
            body=body.child(div().min_w_0().text_color(rgb(theme.danger)).child(error));
        }
        if show_results && status.has_rows(owner) {
            // The supplied result body uses flex_1; it needs a flex parent to receive the viewport height.
            body = body.child(div().flex().flex_col().flex_1().min_h_0().min_w_0().child(results));
            // Counts and selection already live in the normal status bar. Keep
            // the full backend coverage and paging semantics available on demand.
            let open=page.read(cx).details_open;
            if open {
                let scope = match draft.scope_id.as_str() {
                    "directory" => "当前文件夹",
                    "subtree" => "当前文件夹及子文件夹",
                    _ => "已索引磁盘",
                };
                let count = status.bound_view(owner).map_or(0, |view| view.total);
                let scope = fm_settings::localization::tr(scope);
                let details = if matches!(status.state, LoadState::Partial(_)) {
                    format!("{scope} · {caption}")
                } else {
                    format!("{scope} · {}", fm_settings::localization::format("{} 个结果", &[("0", count.to_string())]))
                };
                body=body.child(label(div().px(px(metrics.gap)).text_color(rgb(theme.muted))
                    .child(details).into_any_element()));
            }
        } else {
            // Retain the actual header widths/order, but mount no result body or old selection.
            // The host supplies a read-only header, so an idle sort cannot dispatch directory commands.
            use crate::ui_catalog::Glyph;
            use fm_settings::localization::tr;
            let feedback = if failure {
                empty_message(&theme, Glyph::Info, tr("搜索暂不可用"), &caption, true, frame, false)
            } else if idle {
                empty_message(&theme, Glyph::Search, tr("搜索文件"), &caption, false, frame, false)
            } else if status.no_matches(owner) {
                no_matches_message(&theme, frame, false, recovery)
            } else {
                let (glyph, title, hint) = match status.state {
                    LoadState::Loading | LoadState::Unknown => (Glyph::Refresh, tr("正在搜索"), ""),
                    LoadState::Cancelled => (Glyph::Info, tr("搜索已停止"), ""),
                    LoadState::Partial(_) => (Glyph::Info, tr("搜索范围暂不完整"), caption.as_str()),
                    _ => (Glyph::Search, tr("搜索文件"), caption.as_str()),
                };
                empty_message(&theme, glyph, title, hint, false, frame, false)
            };
            let empty=div().flex().flex_col().flex_1().min_h_0().min_w_0()
                .mx(px(theme.gap)).mb(px(theme.gap)).rounded(px(metrics.card_radius))
                .overflow_hidden().bg(ui_style::surface(&theme,theme.panel))
                .border_1().border_color(rgba((theme.border<<8)|0x45))
                .child(div().id("search-empty-columns").w_full().min_w_0().overflow_x_scroll().child(empty_header))
                .child(feedback);
            body=body.child(empty);
        }
        let (previous, next) = status.page_offsets(owner);
        if show_results && (previous.is_some() || next.is_some())
        {
            let source = status
                .bound_view(owner)
                .map(ResultIdentity::from_view)
                .unwrap();
            let weak = page.downgrade();
            let pager = panel.update(cx, |panel, cx| {
                let m = panel.metrics(window, cx);
                div()
                    .flex()
                    .justify_end()
                    .gap(px(metrics.gap))
                    .child(panel.button(
                        "search-page-previous",
                        "",
                        Action::Page {
                            page: weak.clone(),
                            source,
                            offset: previous.unwrap_or(0),
                        },
                        false,
                        Kind::Quiet,
                        previous.is_none(),
                        None,
                        m,
                        window,
                        cx,
                    ))
                    .child(panel.button(
                        "search-page-next",
                        "",
                        Action::Page {
                            page: weak,
                            source,
                            offset: next.unwrap_or(0),
                        },
                        false,
                        Kind::Quiet,
                        next.is_none(),
                        None,
                        m,
                        window,
                        cx,
                    ))
            });
            body = body.child(pager);
        }
        // Retain entity-bound subscriptions; dropping a tab drops its editor and forwarding routes.
        let _ = &page.read(cx).subscriptions;
        semantic::element(
            body,
            55000,
            1,
            fm_platform_windows::accessibility::Role::Group,
            fm_settings::localization::tr("搜索页面"),
            None,
            None,
            frame,
        )
    }
}
