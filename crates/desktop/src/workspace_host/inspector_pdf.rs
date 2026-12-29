//! Inspector-owned PDF reading and admitted static preview payloads.
//! The ordinary Session, selected-file controller and shared retention budget own
//! request admission. View geometry is logical DIP; pdf::Painting applies DPI once.
use crate::*;
use fm_application::preview_model::{self as model, pdf, pdf_reader as reader};
use preview_window::{pdf_navigation as reading, pdf_reader as reader_ui, pdf_reader_host as reader_host};

pub(crate) struct State {
    pub(super) office:Option<Entity<crate::office_native::NativeOffice>>,
    pub(super) office_summary: Option<bool>,
    pub(super) office_pages: preview_window::office_pages67::Pages,
    pub(super) office_navigation: preview_window::office_navigation::Navigation,
    pub(super) worksheet: preview_window::worksheet::Grid,
    pub(super) worksheet_focus: Option<FocusHandle>,
    pub(super) image: super::inspector_image::State,
    pub(super) animation:super::inspector_animation::State,
    pub(super) database: Option<preview_window::database::Database>,
    pub(super) folder_size: crate::folder_size_preview::State,
    pub catalog: Option<fm_application::PreviewCatalog>,
    pub(super) archive_tree: preview_window::catalog_body::ArchiveTree,
    pub pdf: pdf::State,
    pub size: Option<pdf::Size>,
    pub painting: Option<pdf::Painting>,
    pub viewport: Option<pdf::Viewport>,
    pub scroll: ScrollHandle,
    pub pending: Option<(Ticket, pdf::RenderKey)>,
    pub decoded: Option<(u32, pdf::Rotation, u32)>,
    attempted: Option<(u32, pdf::Rotation, u32)>,
    request_edge: u32,
    pub loading: bool,
    pub admitted: bool,
    pub input_error: Option<UiText>,
    pub read_error: Option<UiText>,
    retention: Option<preview_window::retention::CardRetention>,
    owner: Option<super::selected_file::Shared>,
    resize_task: Option<Task<()>>,
    resize_key: Option<pdf::RenderKey>,
    pub reader: reader_host::Controller,
    pub text: preview_window::pdf_text_host::Controller,
    query:Option<Entity<input::Input>>,
    search_focus: Option<bool>,
    text_focus:Option<FocusHandle>,
    thumb_focus: std::collections::BTreeMap<u32, FocusHandle>,
    base_bytes: usize,
    epoch: u64,
    more_pending: bool,
    more_anchor: std::rc::Rc<std::cell::Cell<Point<Pixels>>>,
}
impl Default for State {
    fn default() -> Self {
        let mut pdf=pdf::State::default();pdf.apply(pdf::Action::FitWidth);
        let mut reader = reader_host::Controller::new(crate::next()).with_lookahead();
        reader.set_mode(reader::Mode::Continuous);
        Self { office:None, office_summary:None, office_pages:Default::default(), office_navigation:Default::default(),
            worksheet:Default::default(), worksheet_focus:None,
            image: Default::default(),animation:Default::default(), database: None, folder_size: Default::default(), catalog: None, archive_tree: Default::default(), pdf, size: None, painting: None, viewport: None,
            scroll: ScrollHandle::new(), pending: None, decoded: None, attempted: None, request_edge: 1400, loading: false,
            admitted: false, input_error: None, read_error: None,
            retention: None, owner: None, resize_task: None, resize_key: None,
            reader,text:preview_window::pdf_text_host::Controller::new(crate::next()),query:None,search_focus:None,text_focus:None, thumb_focus:Default::default(), base_bytes: 0, epoch: crate::next(), more_pending: false,
            more_anchor: std::rc::Rc::new(std::cell::Cell::new(point(px(0.),px(0.)))) }
    }
}
impl State {
    pub(super) fn catalog_revision(&self) -> u64 { self.epoch }

    fn query_bytes(&self,cx:&App)->usize{self.query.as_ref().map_or(0,|q|q.read(cx).buffer.text.capacity())}
    fn remember_position(&self, entry: Option<&Entry>, cx: &mut App) {
        if let (Some(entry), Some(anchor)) = (entry, self.reader.reading_anchor()) {
            reading::remember_position(reading::Document::from_entry(entry), anchor, cx);
        }
    }
    fn keep_error(&mut self, error: UiText) {
        let bytes = self.retention.as_ref().map_or(0, |retention| retention.bytes())
            .saturating_add(preview_window::retention::text_bytes(&error));
        self.read_error = Some(if self.retention.as_mut().is_some_and(|retention| retention.retain(false, bytes)) {
            error
        } else { UiText::message("preview.retention_budget") });
    }
}

pub(crate) fn suspend(tab: &mut Tab, cx: &mut App) {
    if let (Some(owner), Some(ticket)) = (&tab.inspector_pdf.owner, tab.panes.inspector_request.ticket()) {
        owner.borrow_mut().suspend(ticket);
    }
    if tab.panes.inspector_request.invalidate() { tab.session.cancel(Lane::Preview); }
    let state = &mut tab.inspector_pdf;
    crate::office_native::NativeOffice::clear(&mut state.office,cx);
    state.office_pages = Default::default();
    state.office_navigation = Default::default();
    state.worksheet = Default::default();
    state.worksheet_focus = None;
    state.image.clear(cx);
    state.animation.clear();
    if let Some(database) = state.database.take() {
        database.cancel.cancel();
    }
    state.catalog = None;
    state.archive_tree.clear();
    state.folder_size.clear();
    state.pending = None; state.resize_task = None; state.resize_key = None;
    state.loading = false; state.decoded = None; state.attempted = None; state.admitted = false;
    state.read_error = None; state.input_error = None;
    let reading_mode = state.reader.reading_mode();
    state.reader.reset(|_| true, cx);
    state.reader.set_mode(reading_mode);
    state.text.reset(cx);
    state.thumb_focus.clear();
    state.search_focus = None;
    state.base_bytes = 0; state.more_pending = false;
    state.retention = None; state.owner = None;
    tab.preview.clear();
    crate::preview_images::replace(&mut tab.image, None, cx);
}
fn reset_document(tab: &mut Tab, cx: &mut Context<Browser>) {
    suspend(tab, cx);
    let viewport = tab.inspector_pdf.viewport;
    tab.inspector_pdf = State::default();
    tab.inspector_pdf.viewport = viewport;
}
fn update_geometry(tab: &mut Tab, preserve: bool) {
    let state = &mut tab.inspector_pdf;
    let (Some(page), Some(viewport)) = (state.reader.reader.page_size(state.pdf.page()).or(state.size), state.viewport) else { return; };
    let old = state.painting;
    let offset = state.scroll.offset();
    state.painting = state.pdf.painting(page, state.reader.reader.painting_viewport(viewport));
    if preserve {
        if let (Some(old), Some(new)) = (old, state.painting) {
            let position = new.preserve_center(&old, pdf::Point::new(-f32::from(offset.x), -f32::from(offset.y)));
            state.scroll.set_offset(point(px(-position.x), px(-position.y)));
        }
    }
}
fn needs_resolution(state: &State) -> bool {
    let Some(painting) = state.painting else { return false; };
    !state.decoded.is_some_and(|(page, rotation, edge)| page == state.pdf.page()
        && rotation == state.pdf.rotation() && edge >= painting.render_edge)
        && !state.attempted.is_some_and(|(page, rotation, edge)| page == state.pdf.page()
            && rotation == state.pdf.rotation() && edge >= painting.render_edge)
}
fn sync_input(input: &Entity<input::Input>, page: u32, cx: &mut Context<Browser>) {
    let text = page.max(1).to_string();
    input.update(cx, |input, cx| {
        let end = text.len(); input.buffer = TextBuffer { text, selection: end..end, anchor: end, ..Default::default() };
        cx.notify();
    });
}
fn live(s: &Browser) -> bool {
    let tab = &s.tabs[s.active];
    super::shared_inspector::show(s) && tab.preview_mode == preview_window::PaneMode::Preview
        && !tab.sleeping && !tab.unavailable && tab.navigation_frame.is_none()
}

fn photo_edge(width: f32, height: f32, scale: f32) -> u32 {
    if [width, height, scale].iter().any(|n| !n.is_finite() || *n <= 0.) {
        return 1400;
    }
    // Round up to leave room for aspect-ratio rounding and minor resizes.
    (((width.max(height) * scale + 2.) / 64.).ceil() as u32).saturating_mul(64).clamp(512, 1400)
}

#[cfg(test)]
#[test]
fn inspector_photo_edge_uses_physical_size_with_headroom() {
    assert_eq!(photo_edge(348., 570., 1.), 576);
    assert_eq!(photo_edge(570., 348., 2.), 1152);
    assert_eq!(photo_edge(100., 200., 1.), 512);
    assert_eq!(photo_edge(100., f32::NAN, 1.), 1400);
    assert_eq!(photo_edge(2160., 100., 2.), 1400);
}

/// One request for the accepted entry/version. Explicit page/rotation actions
/// call this immediately; resize detail upgrades use the stable 120 ms debounce.
pub(crate) fn request(s: &mut Browser, entry: Entry, cx: &mut Context<Browser>) {
    let tab = &mut s.tabs[s.active];
    let same = tab.panes.inspector_request.same_entry(&entry);
    let owner_changed = tab.inspector_pdf.owner.as_ref()
        .is_some_and(|owner| !std::rc::Rc::ptr_eq(owner, &s.selected_file));
    if !same || owner_changed {
        reset_document(tab, cx);
        sync_input(&s.inspector_pdf_page, 1, cx);
    }
    if let Some(old) = tab.panes.inspector_request.ticket() { s.selected_file.borrow_mut().suspend(old); }
    tab.session.cancel(Lane::Preview);
    if tab.inspector_pdf.retention.is_none() {
        tab.inspector_pdf.owner = Some(s.selected_file.clone());
        tab.inspector_pdf.retention = Some(preview_window::native_retention(&s.selected_file, tab.session.id));
    }
    let state = &mut tab.inspector_pdf;
    state.resize_task = None; state.resize_key = None; state.read_error = None;
    state.reader.cancel();
    state.text.bind(&entry.file,state.epoch,cx);
    let base=state.base_bytes.saturating_add(state.query_bytes(cx)).saturating_add(state.text.retention_bytes()); let retention=&mut state.retention;
    let reading_mode = state.reader.mode();
    if state.reader.bind(&entry.file,1,|bytes|retention.as_mut().is_some_and(|r|r.retain(false,base.saturating_add(bytes))),cx) {
        state.reader.set_mode(reading_mode);
    }
    if !entry.is_dir && !entry.is_link && preview_window::database::supports(&entry.file.path) {
        let (ticket, _session_cancel) = tab.session.begin(Lane::Preview);
        tab.panes.inspector_request.begin(entry.clone(), ticket);
        let db_cancel = Cancel::default();
        let state = &mut tab.inspector_pdf;
        state.loading = false;
        state.admitted = true;
        state.database = Some(preview_window::database::Database::new(
            entry.file.clone(),
            db_cancel.clone(),
        ));
        let session = tab.session.id;
        let epoch = state.epoch;
        let file = entry.file.clone();
        let read_cancel = db_cancel.clone();
        let task = cx
            .background_executor()
            .spawn(async move { preview_window::database::Database::load_tables(&file, &read_cancel) });
        cx.spawn(async move |owner, cx| {
            let result = task.await;
            if db_cancel.is_cancelled() {
                return;
            }
            let _ = owner.update(cx, |s, cx| {
                if !live(s) || s.tabs[s.active].session.id != session {
                    return;
                }
                let tab = &mut s.tabs[s.active];
                let _ = tab.panes.inspector_request.complete(
                    ticket,
                    tab.primary.as_ref().map(|(_, f)| f),
                    true,
                );
                let state = &mut tab.inspector_pdf;
                if state.epoch != epoch {
                    return;
                }
                let Some(database) = &mut state.database else {
                    return;
                };
                match result {
                    Ok(tables) => {
                        database.focus = tables.names.iter().map(|_| cx.focus_handle()).collect();
                        database.tables = tables;
                        database.status = "preview.db.empty";
                        if !database.tables.names.is_empty() {
                            read_database_table(s, session, epoch, 0, cx);
                            return;
                        }
                    }
                    Err(_) => database.status = "preview.db.unavailable",
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
        return;
    }
    let (ticket, cancel) = tab.session.begin(Lane::Preview);
    tab.panes.inspector_request.begin(entry.clone(), ticket);
    if !s.selected_file.borrow_mut().begin(ticket, cancel.clone(), model::DataLane::Preview) {
        tab.panes.inspector_request.complete(ticket, tab.primary.as_ref().map(|(_, f)| f), true);
        tab.session.cancel(Lane::Preview);
        state.loading = false;
        tab.preview = UiText::message("preview.retention_budget");
        return;
    }
    state.loading = true;
    state.pending = state.painting.map(|painting| (ticket, state.pdf.render_key(&painting)));
    let options = fm_application::PdfPreviewOptions {
        edge: state.painting.map_or_else(|| {
            // The measured body is shared across selections. Only size still
            // images with native zoom support this way. Other readers keep
            // their normal first-page budget, including on the first layout.
            if entry.file.path.extension().is_some_and(|ext|
                ["jpg","jpeg","png","bmp","tiff","tif"].iter().any(|e| ext.eq_ignore_ascii_case(e)))
            {
                state.viewport.map_or(1400, |v| photo_edge(v.width, v.height, v.scale))
            } else {
                1400
            }
        }, |painting| painting.render_edge),
        rotation: state.pdf.rotation().degrees(),
        tile: None,
    };
    state.request_edge = options.edge;
    record(serde_json::json!({"event":"inspector_preview_request","ticket":ticket,"page":state.pdf.page(),"edge":options.edge,"rotation":options.rotation,"file":entry.file}));
    if tab.image.is_none() { tab.preview = UiText::message("正在加载预览…"); }
    if let Err(error) = s.runtime.preview_at_with_options(entry.file, ticket, cancel, state.pdf.page(), options) {
        s.selected_file.borrow_mut().suspend(ticket);
        tab.panes.inspector_request.complete(ticket, tab.primary.as_ref().map(|(_, f)| f), true);
        state.pending = None; state.loading = false;
        if state.size.is_some() {
            state.keep_error(error.into());
        } else {
            let text: UiText = error.into();
            let bytes = preview_window::retention::text_bytes(&text)
                .saturating_add(tab.panes.inspector_request.entry.as_ref().map_or(0, |entry|
                    entry.file.path.as_os_str().len().saturating_mul(2).saturating_add(entry.name.capacity())));
            tab.preview = if state.retention.as_mut().is_some_and(|retention| retention.retain(false, bytes)) {
                text
            } else { UiText::message("preview.retention_budget") };
        }
    }
}

fn schedule_resolution(s: &mut Browser, cx: &mut Context<Browser>) {
    if !live(s) { return; }
    let tab = &mut s.tabs[s.active];
    let state = &mut tab.inspector_pdf;
    if state.reader.reader.pages()>0 { return; }
    if state.size.is_none() || state.read_error.is_some() || !needs_resolution(state) { return; }
    let key = state.pdf.render_key(&state.painting.unwrap());
    if state.pending.is_some_and(|(_, pending)| pending == key) || state.resize_key == Some(key) { return; }
    if let Some(ticket) = tab.panes.inspector_request.ticket() {
        s.selected_file.borrow_mut().suspend(ticket);
        tab.session.cancel(Lane::Preview);
        tab.panes.inspector_request.invalidate();
    }
    state.pending = None; state.loading = true; state.resize_key = Some(key);
    let session = tab.session.id;
    state.resize_task = Some(cx.spawn(async move |owner, cx| {
        Timer::after(Duration::from_millis(120)).await;
        let _ = owner.update(cx, |s, cx| {
            if !live(s) || s.tabs[s.active].session.id != session { return; }
            let tab = &mut s.tabs[s.active];
            if tab.inspector_pdf.resize_key != Some(key) { return; }
            tab.inspector_pdf.resize_key = None; tab.inspector_pdf.resize_task = None;
            if let Some(entry) = tab.panes.inspector_entry.clone() { request(s, entry, cx); }
            cx.notify();
        });
    }));
}
pub(crate) fn waiting_geometry(tab: &Tab) -> bool { tab.inspector_pdf.resize_key.is_some() }
pub(crate) fn owner_matches(tab: &Tab, selected: &super::selected_file::Shared) -> bool {
    tab.inspector_pdf.owner.as_ref().is_some_and(|owner| std::rc::Rc::ptr_eq(owner, selected))
}
pub(crate) fn measured(s: &mut Browser, session: u64, viewport: pdf::Viewport, cx: &mut Context<Browser>) {
    if s.tabs[s.active].session.id != session { return; }
    let tab = &mut s.tabs[s.active];
    if tab.inspector_pdf.viewport == Some(viewport) { return; }
    tab.inspector_pdf.viewport = Some(viewport);
    update_geometry(tab, true);
    schedule_resolution(s, cx);
    cx.notify();
}

/// This function is the sole host path from decoded bytes to a painted image.
/// Both request/session admission and selected-file model admission precede paint.
pub(crate) fn result(tab: &mut Tab, selected: &super::selected_file::Shared,
    page_input: &Entity<input::Input>, ticket: Ticket,
    text: UiText, pixels: Option<fm_application::PreviewPixels>,
    document: Option<std::sync::Arc<model::markdown::Document>>, pages: Option<u32>, page: u32,
    pdf_page_size: Option<(f32, f32)>, animation:Option<fm_application::PreviewAnimation>, image_source:Option<fm_application::image_preview::Source>, catalog: Option<fm_application::PreviewCatalog>, cx: &mut Context<Browser>) -> bool {
    if !super::shared_inspector::accepts(tab, ticket) { return false; }
    if image_source.as_ref().is_some_and(|source|tab.panes.inspector_request.entry.as_ref().is_none_or(|e|e.file!=source.file)) {selected.borrow_mut().suspend(ticket);return true;}
    if tab.inspector_pdf.pending.is_some_and(|(pending, key)| pending == ticket && !tab.inspector_pdf.pdf.accepts(&key)) {
        tab.panes.inspector_request.invalidate(); tab.inspector_pdf.pending = None;
        tab.inspector_pdf.loading = false; selected.borrow_mut().suspend(ticket);
        return true;
    }
    let state = &mut tab.inspector_pdf;
    let old_bytes=state.retention.as_ref().map_or(0,|r|r.bytes());
    let base=preview_window::retention::text_bytes(&text)
        .saturating_add(document.as_ref().map_or(0,|d|d.retained_bytes()))
        .saturating_add(catalog.as_ref().map_or(0,|c|c.entries.capacity()*c.entries.first().map_or(0,|e|std::mem::size_of_val(e))
            +c.entries.iter().map(|e|e.name.capacity()+e.kind.capacity()).sum::<usize>()
            +c.diagnostics.capacity()*std::mem::size_of::<String>()+c.diagnostics.iter().map(String::capacity).sum::<usize>()))
        .saturating_add(tab.panes.inspector_request.entry.as_ref().map_or(0,|e|e.file.path.as_os_str().len().saturating_mul(2).saturating_add(e.name.capacity())));
    let is_pdf=pdf_page_size.is_some() && pages.is_some();
    let failed_pdf=state.size.is_some() && !is_pdf && pixels.is_none();
    let animation_bytes=animation.as_ref().map_or(0,|a|a.iter().fold(0usize,|sum,f|sum.saturating_add(f.buffer().as_raw().capacity())));
    let cost=state.reader.surface.images.bytes().saturating_add(if is_pdf{0}else{pixels.as_ref().map_or(0,|p|p.bgra.capacity())}).saturating_add(animation_bytes);
    if animation.as_ref().is_some_and(|a|a.len()>240||animation_bytes>20*1024*1024||a.is_empty()){selected.borrow_mut().suspend(ticket);state.pending=None;state.loading=false;state.read_error=Some(UiText::message("preview.retention_budget"));return true;}
    if !state.retention.as_mut().is_some_and(|r|r.retain(false,base.saturating_add(cost).saturating_add(state.text.retention_bytes()))) {
        selected.borrow_mut().suspend(ticket);state.pending=None;state.loading=false;
        state.read_error=Some(UiText::message("preview.retention_budget"));return true;
    }
    if !super::selected_file::result(selected,ticket,&text,document,pixels.as_ref().map(|p|(p.width,p.height)),pages,page) {
        if let Some(r)=&mut state.retention {let _=r.retain(false,old_bytes);}
        selected.borrow_mut().suspend(ticket);state.pending=None;state.loading=false;
        state.read_error=Some(UiText::message("当前选择已不可用"));return true;
    }
    state.pending=None;state.loading=false;
    if failed_pdf {
        if let Some(r)=&mut state.retention {let _=r.retain(false,old_bytes);}
        let error_bytes=preview_window::retention::text_bytes(&text);
        state.keep_error(text);state.base_bytes=state.base_bytes.saturating_add(error_bytes);return true;
    }
    state.base_bytes=base;
    state.archive_tree.clear();
    state.catalog=catalog.filter(|c|c.archive);
    state.admitted=true;state.read_error=None;
    if let (Some((width,height)),Some(pages),Some(pixels))=(pdf_page_size,pages,pixels.as_ref()) {
        let previous=state.pdf.page_number();state.pdf.set_pages(pages);state.pdf.apply(pdf::Action::Jump(page.saturating_add(1)));
        if previous!=state.pdf.page_number(){sync_input(page_input,state.pdf.page_number(),cx);}
        state.size=Some(pdf::Size::new(width,height));
        state.decoded=Some((page,state.pdf.rotation(),pixels.width.max(pixels.height)));
        state.attempted=Some((page,state.pdf.rotation(),state.request_edge));
    }
    tab.preview=text;
    if is_pdf {
        crate::preview_images::replace(&mut tab.image,None,cx);
        if let Some(pixels)=pixels {
            let key=reader::Key{page,rotation:state.pdf.rotation().degrees(),edge:state.request_edge,kind:reader::Kind::Full,tile:None};
            let first = state.reader.reader.pages() == 0;
            let retention=&mut state.retention;
            let base=base.saturating_add(state.text.retention_bytes());
            let accepted=state.reader.admit_foreground(key,pixels,pages.unwrap_or(0),page,pdf_page_size,
                |bytes|retention.as_mut().is_some_and(|r|r.retain(false,base.saturating_add(bytes))),cx);
            if !accepted.accepted {state.decoded=None;state.read_error=Some(UiText::message("preview.retention_budget"));}
            if first && state.reader.reader.pages() > 0 {
                let document = tab.panes.inspector_request.entry.as_ref().map(reading::Document::from_entry);
                reading::restore_reading(document.as_ref(), &mut state.pdf, &mut state.reader, cx);
                sync_input(page_input, state.pdf.page_number(), cx);
            }
        }
    } else {
        let playback=animation.as_ref().filter(|a|a.len()>1).map(|a|preview_window::animation_playback::Playback::with_plays(a.iter().map(|f|{let(n,d)=f.delay().numer_denom_ms();if d==0{100}else{((u64::from(n)+u64::from(d)/2)/u64::from(d)).max(1)}}),a.1));
        super::inspector_animation::bind(tab,playback);
        crate::preview_images::replace(&mut tab.image,animation.map(|a|std::sync::Arc::new(RenderImage::new(a.0))).or_else(||pixels.map(preview_window::render_image)),cx);
        if let Some(media)=&tab.media {media.update(cx,|media,cx|media.poster(tab.image.clone(),cx));}
    }
    super::inspector_image::bind(tab,image_source,ticket,cost,cx);
    super::inspector_folder::bind(tab,ticket,cx);
    update_geometry(tab, true);
    true
}

pub(crate) fn action(s: &mut Browser, action: pdf::Action, cx: &mut Context<Browser>) {
    if !live(s) || s.tabs[s.active].inspector_pdf.size.is_none() { return; }
    let tab = &mut s.tabs[s.active];
    update_geometry(tab, true);
    let old_page = tab.inspector_pdf.pdf.page();
    let prior_zoom = tab.inspector_pdf.pdf.mode();
    let changed = tab.inspector_pdf.pdf.apply(action);
    reading::remember_zoom(action, changed, tab.inspector_pdf.pdf.mode(), cx);
    if !changed {
        if matches!(action, pdf::Action::Jump(_)) {
            let state = &mut tab.inspector_pdf;
            state.reader.jump(state.pdf.page(), &state.pdf);
            state.remember_position(tab.panes.inspector_request.entry.as_ref(), cx);
            cx.notify();
        }
        return;
    }
    tab.inspector_pdf.input_error = None;
    let same_page=old_page==tab.inspector_pdf.pdf.page();
    let state=&mut tab.inspector_pdf;
    let anchor = (state.pdf.mode() != prior_zoom).then(|| state.reader.reading_anchor()).flatten();
    state.reader.cancel();
    if let Some(anchor) = anchor {
        state.reader.restore_anchor(anchor);
    } else {
        state.reader.jump(state.pdf.page(), &state.pdf);
    }
    if !same_page { state.remember_position(tab.panes.inspector_request.entry.as_ref(), cx); }
    state.read_error=None;
    if !same_page {sync_input(&s.inspector_pdf_page,state.pdf.page_number(),cx);}
    update_geometry(tab,same_page);
    cx.notify();
}

pub(crate) fn resume_reading(s: &mut Browser, document: &reading::Document, anchor: reading::Anchor, cx: &mut Context<Browser>) {
    if !live(s) { return; }
    let tab = &mut s.tabs[s.active];
    if tab.inspector_pdf.size.is_none() || anchor.page >= tab.inspector_pdf.pdf.pages()
        || !tab.primary.as_ref().is_some_and(|(_, file)| *file == document.file)
        || !tab.panes.inspector_request.entry.as_ref().is_some_and(|entry| document.matches_entry(entry))
    {
        return;
    }
    let state = &mut tab.inspector_pdf;
    state.pdf.apply(pdf::Action::Jump(anchor.page + 1));
    state.reader.restore_anchor(anchor);
    sync_input(&s.inspector_pdf_page, state.pdf.page_number(), cx);
    cx.notify();
}
pub(crate) fn submit(s: &mut Browser, cx: &mut Context<Browser>) {
    if !live(s) || s.tabs[s.active].inspector_pdf.size.is_none() { return; }
    let pages = s.tabs[s.active].inspector_pdf.pdf.pages();
    let value = s.inspector_pdf_page.read(cx).buffer.text.trim().parse::<u32>().ok();
    if let Some(value) = value.filter(|value| *value > 0 && *value <= pages) {
        s.tabs[s.active].inspector_pdf.input_error = None;
        if value == s.tabs[s.active].inspector_pdf.pdf.page_number()
            && s.tabs[s.active].inspector_pdf.read_error.is_some() {
            if let Some(entry) = s.tabs[s.active].panes.inspector_entry.clone() { request(s, entry, cx); }
        } else { action(s, pdf::Action::Jump(value), cx); }
        sync_input(&s.inspector_pdf_page, s.tabs[s.active].inspector_pdf.pdf.page_number(), cx);
        cx.notify();
    } else {
        s.tabs[s.active].inspector_pdf.input_error = Some(UiText::format(
            "preview.pdf.page_invalid", &[("pages", pages.to_string())]));
        cx.notify();
    }
}

fn page_button(s: &Browser, id: u64, glyph: ui_catalog::Glyph, label: &'static str, command: pdf::Action,
    enabled: bool, frame: &semantic::Frame, cx: &mut Context<Browser>) -> AnyElement {
    let t = s.theme.read(cx).clone();
    let focus = s.semantic_focus(id, cx); let key_focus = focus.clone();
    let label = fm_settings::localization::tr(label).to_owned();
    let hint = label.clone(); let hint_theme = t.clone(); let session = s.tabs[s.active].session.id;
    let file = s.tabs[s.active].panes.inspector_request.entry.as_ref().map(|entry| entry.file.clone());
    let run: semantic::Command = std::rc::Rc::new(move |s, cx| {
        if enabled && file.as_ref().is_some_and(|file| owner_live(s, session, file)) { action(s, command, cx); }
    });
    let click = run.clone(); let keyboard = run.clone();
    let face = ui_style::button::Face::new(&t, ui_style::button::Tone::Quiet, enabled);
    semantic::element(face.feedback(div().id(("inspector-pdf-button", id))
        .size(px(28.)).flex_shrink_0().flex().items_center().justify_center()
        .rounded_full().text_size(px(t.details_font_size)).text_color(rgb(if enabled { face.ink } else { t.disabled })))
        .track_focus(&focus).tab_stop(enabled).child(ui_style::glyph_inherited(glyph, 13.))
        .tooltip(move |_, cx| cx.new(|_| ui_style::Hint { text: hint.clone(), theme: hint_theme.clone() }).into())
        .on_click(cx.listener(move |s, e: &ClickEvent, _, cx| { if !e.is_keyboard() { click(s, cx); } cx.stop_propagation(); }))
        .on_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
            if key_focus.is_focused(w) && !e.is_held && matches!(e.keystroke.key.as_str(), "enter" | "space") {
                keyboard(s, cx); cx.stop_propagation();
            }
        })), id, 1, fm_platform_windows::accessibility::Role::Button, label,
        enabled.then_some(semantic::Route::Button { key: "inspector-pdf", run }), Some(focus), frame)
        .disabled(!enabled).into_any_element()
}
fn owner_live(s:&Browser,session:u64,file:&LocatedFile)->bool {
    live(s) && s.tabs[s.active].session.id==session
        && s.tabs[s.active].panes.inspector_request.entry.as_ref().is_some_and(|e|e.file==*file)
        && s.tabs[s.active].panes.inspector_entry.as_ref().is_some_and(|e|e.file==*file)
}
fn set_reading_mode(s:&mut Browser,mode:reader::Mode,cx:&mut Context<Browser>) {
    reading::remember_layout(mode, cx);
    if s.tabs[s.active].inspector_pdf.text.text_enabled() {
        text_action(s, preview_window::pdf_text_host::Action::ShowPage, cx);
    }
    let tab=&mut s.tabs[s.active];
    tab.inspector_pdf.reader.set_mode(mode);
    tab.inspector_pdf.remember_position(tab.panes.inspector_request.entry.as_ref(), cx);
    cx.notify();
}
fn open_reading_page(s:&mut Browser,page:u32,cx:&mut Context<Browser>) {
    let state=&mut s.tabs[s.active].inspector_pdf;
    if state.reader.mode()==reader::Mode::Overview { state.reader.set_mode(state.reader.reading_mode()); }
    action(s,pdf::Action::Jump(page+1),cx);
}
fn more_button(s:&Browser,run:semantic::Command,frame:&semantic::Frame,cx:&mut Context<Browser>)->AnyElement {
    let id = 54044;
    let t=s.theme.read(cx).clone();let focus=s.semantic_focus(id,cx);let key=focus.clone();let click=run.clone();let keyboard=run.clone();
    let pointer = focus.clone();
    let anchor=s.tabs[s.active].inspector_pdf.more_anchor.clone();
    let label = fm_settings::localization::tr("preview.pdf.more_options");
    let hint_theme = t.clone();
    semantic::element(div().id(("inspector-reader-control",id)).relative().h(px(28.)).min_w(px(28.)).px(px(5.)).flex_shrink_0()
        .flex().items_center().justify_center().rounded(px(crate::ui_style::CornerRadii::new(&t).control)).cursor_pointer().text_color(rgb(t.text))
        .hover(|d|d.bg(ui_style::role_surface(&t,ui_style::SurfaceRole::ControlHover)))
        .track_focus(&focus).tab_stop(true).child(ui_style::glyph_inherited(ui_catalog::Glyph::More, 13.5))
        .tooltip(move |_, cx| cx.new(|_| ui_style::Hint { text: label.to_owned(), theme: hint_theme.clone() }).into())
        .child(canvas(move|b,_,_|{anchor.set(point(b.left(),b.bottom()));},|_,_,_,_|{}).absolute().size_full())
        .on_mouse_down(MouseButton::Left, move |_, w, _| w.focus(&pointer))
        .on_click(cx.listener(move|s,e:&ClickEvent,_,cx|{if !e.is_keyboard(){click(s,cx);}cx.stop_propagation();}))
        .on_key_down(cx.listener(move|s,e:&KeyDownEvent,w,cx|{if key.is_focused(w)&&!e.is_held&&matches!(e.keystroke.key.as_str(),"enter"|"space"){keyboard(s,cx);cx.stop_propagation();}})),
        id,1,fm_platform_windows::accessibility::Role::Button,label,Some(semantic::Route::Button{key:"inspector-reader",run}),Some(focus),frame).into_any_element()
}
fn open_more(s:&mut Browser,allow_standalone:bool,w:&mut Window,cx:&mut Context<Browser>) {
    use crate::chrome_ui::model::Item;
    use preview_window::pdf_text_host::Action as TextAction;
    use std::{collections::BTreeMap,rc::Rc};
    let tab=&s.tabs[s.active];let state=&tab.inspector_pdf;
    let Some(file)=tab.panes.inspector_request.entry.as_ref().map(|e|e.file.clone())else{return;};
    let session=tab.session.id;let anchor=state.more_anchor.get();
    let text_open = state.text.text_enabled();
    let outline_open = state.text.navigation.outline();
    let thumbnails_open = state.text.navigation.thumbnails();
    let tr = fm_settings::localization::tr;
    let mut menu=preview_window::pdf_controls::overflow_model(preview_window::pdf_controls::Overflow{
        fit:vec![Item::command(54036,tr("preview.pdf.fit_page")).selected(state.pdf.mode()==pdf::Mode::FitPage).radio(54036),
            Item::command(54037,tr("preview.pdf.fit_width")).selected(state.pdf.mode()==pdf::Mode::FitWidth).radio(54036)],
        rotate:Item::command(54038,tr("preview.pdf.rotate_clockwise")),
        reading_mode:Some(preview_window::pdf_controls::reading_modes(54060,state.reader.mode())),
        thumbnails:Some(Item::command(54043,tr("preview.pdf.thumbnails")).selected(thumbnails_open)),
        jump:None});
    menu.items.extend([
        Item::command(54076,tr("preview.pdf.outline.title")).selected(outline_open),
        Item::command(54077,tr("preview.pdf.text.title")).selected(text_open),
        Item::separator(),
        Item::command(54033,tr("preview.pdf.jump")),
        Item::heading(format!("{:.0}%",state.pdf.effective_percent())),
        Item::command(54034,tr("preview.pdf.zoom_out")).enabled(state.pdf.effective_percent()>f32::from(pdf::MIN_PERCENT)),
        Item::command(54035,tr("preview.pdf.zoom_in")).enabled(state.pdf.effective_percent()<f32::from(pdf::MAX_PERCENT)),
        Item::separator(),
        preview_window::pdf_controls::quality_menu(54067, state.pdf.quality()),
        Item::command(54065,tr("preview.pdf.fullscreen")),
        Item::command(54066,tr("compression.command"))]);
    let mut commands:BTreeMap<u64,semantic::Command>=BTreeMap::new();
    super::shared_inspector::append_file_actions(&mut menu, &mut commands, session, &file,
        preview_window::PaneMode::Preview, allow_standalone);
    for (id, value) in [(54068, pdf::Quality::Standard), (54069, pdf::Quality::High)] {
        let file = file.clone();
        commands.insert(id, Rc::new(move |s, cx| {
            if owner_live(s, session, &file) { preview_window::pdf_controls::set_quality(value, cx); }
        }));
    }
    for (id,command) in [(54034,pdf::Action::ZoomOut),(54035,pdf::Action::ZoomIn),
        (54036,pdf::Action::FitPage),(54037,pdf::Action::FitWidth),(54038,pdf::Action::RotateClockwise)] {
        let file = file.clone();
        commands.insert(id, Rc::new(move |s,cx| { if owner_live(s,session,&file) { action(s,command,cx); } }));
    }
    for (id, command) in [(54043, if thumbnails_open { TextAction::ToggleNavigation } else { TextAction::ShowThumbnails }),
        (54076, TextAction::ToggleOutline), (54077, TextAction::ToggleText)] {
        let file = file.clone();
        commands.insert(id, Rc::new(move |s,cx| {
            if !owner_live(s,session,&file) { return; }
            let state = &mut s.tabs[s.active].inspector_pdf;
            if state.reader.mode() == reader::Mode::Overview {
                state.reader.set_mode(state.reader.reading_mode());
            }
            text_action(s,command,cx);
        }));
    }
    let page_file = file.clone();
    let window = w.window_handle();
    let owner = cx.weak_entity();
    commands.insert(54033, Rc::new(move |s, cx| {
        if !owner_live(s,session,&page_file) { return; }
        let focus = s.inspector_pdf_page.update(cx, |input, cx| {
            input.select_all();
            cx.notify();
            input.focus.clone()
        });
        let owner = owner.clone();
        let file = page_file.clone();
        App::defer(cx, move |cx| {
            if owner.upgrade().is_some_and(|owner| owner_live(owner.read(cx), session, &file)) {
                let _ = cx.update_window(window, |_, w, _| w.focus(&focus));
            }
        });
    }));
    for (index, mode) in [reader::Mode::Single,reader::Mode::Continuous,reader::Mode::Spread,reader::Mode::Overview].into_iter().enumerate() {
        let file=file.clone();
        commands.insert(54061 + index as u64,Rc::new(move |s,cx| {
            if owner_live(s,session,&file) { set_reading_mode(s,mode,cx); }
        }));
    }
    let fullscreen_file=file.clone();
    commands.insert(54065,Rc::new(move |s,cx| {
        if owner_live(s,session,&fullscreen_file) {
            let tab=&s.tabs[s.active];
            tab.inspector_pdf.remember_position(tab.panes.inspector_request.entry.as_ref(), cx);
            s.preview_popup_mode(true,cx);
        }
    }));
    commands.insert(54066,Rc::new(move |s,cx| {
        if owner_live(s,session,&file) {
            let path=file.path.clone();
            let theme=s.theme.clone();
            let Some(window)=s.session_window else { return; };
            App::defer(cx,move|cx|{
                let _=cx.update_window(window,|_,w,cx|crate::file_compression::start(path,theme,w,cx));
            });
        }
    }));
    s.open_chrome_menu(menu,BTreeMap::new(),commands,anchor,w,cx);
}
pub(crate) fn header_actions(s:&mut Browser,w:&mut Window,frame:&semantic::Frame,cx:&mut Context<Browser>,
    allow_standalone:bool)->(Option<AnyElement>, Option<AnyElement>) {
    let tab = &s.tabs[s.active];
    if !live(s) || tab.inspector_pdf.size.is_none() { return (None, None); }
    let Some(file) = tab.panes.inspector_request.entry.as_ref().map(|entry| entry.file.clone()) else { return (None, None); };
    let session = tab.session.id;
    let quality = s.preferences.read(cx).prefs.view.pdf_quality;
    let state = &mut s.tabs[s.active].inspector_pdf;
    let quality_changed = state.pdf.set_quality(quality);
    if quality_changed {
        state.reader.refresh_rasters();
        state.read_error = None;
        state.attempted = None;
    }
    if s.tabs[s.active].inspector_pdf.more_pending {
        s.tabs[s.active].inspector_pdf.more_pending = false;
        open_more(s,allow_standalone,w,cx);
    }
    update_geometry(&mut s.tabs[s.active],true);
    if s.tabs[s.active].inspector_pdf.query.is_none() {
        let query = cx.new(|cx| {
            let mut input = input::Input::preview_find("preview.pdf.search.placeholder",s.theme.clone(),cx);
            input.chrome = false;
            input
        });
        cx.subscribe(&query, |s,_,_:&input::Submitted,cx| text_action(s,preview_window::pdf_text_host::Action::Find,cx)).detach();
        s.tabs[s.active].inspector_pdf.query = Some(query);
        s.tabs[s.active].inspector_pdf.text_focus = Some(cx.focus_handle());
    }
    let t = s.theme.read(cx).clone();
    let more:semantic::Command=std::rc::Rc::new(move|s,cx|{if owner_live(s,session,&file){s.tabs[s.active].inspector_pdf.more_pending=true;cx.notify();}});
    let text = text_controls(s,w,frame,cx);
    let show_drawer = s.tabs[s.active].inspector_pdf.reader.mode() != reader::Mode::Overview;
    let header = search_key_scope(div().flex().items_center().flex_none().gap(px(t.gap * 0.25)), cx)
        .when(show_drawer, |header| header.child(navigation_button(s,&t,frame,cx)))
        .child(text.toggle)
        .child(more_button(s,more,frame,cx));
    (Some(header.into_any_element()), text.search)
}

fn pagination_rail(s:&Browser,t:&ThemeSnapshot,frame:&semantic::Frame,cx:&mut Context<Browser>)->AnyElement {
    let state = &s.tabs[s.active].inspector_pdf;
    let focus=s.inspector_pdf_page.read(cx).focus.clone();
    let input=semantic::element(s.inspector_pdf_page.clone(),54032,1,fm_platform_windows::accessibility::Role::TextInput,fm_settings::localization::tr("preview.pdf.jump_accessible"),Some(semantic::Route::InputEntity(s.inspector_pdf_page.clone())),Some(focus),frame).value(s.inspector_pdf_page.read(cx).buffer.text.clone());
    let previous = page_button(s,54030,ui_catalog::Glyph::PreviousFile,"上一页",pdf::Action::Prev,state.pdf.can_prev(),frame,cx);
    let next = page_button(s,54031,ui_catalog::Glyph::NextFile,"下一页",pdf::Action::Next,state.pdf.can_next(),frame,cx);
    let mut rail = preview_window::pdf_controls::page_rail(t,state.pdf.pages(),previous,input.into_any_element(),next);
    if let Some(error)=&state.input_error {
        let text=fm_settings::localization::render(error);
        let hint = text.clone();
        let theme = t.clone();
        rail=rail.child(semantic::element(div().id("inspector-pdf-page-error").text_color(rgb(t.muted)).child("!")
            .tooltip(move |_, cx| cx.new(|_| ui_style::Hint { text: hint.clone(), theme: theme.clone() }).into()),
            54040,1,fm_platform_windows::accessibility::Role::Label,text,None,None,frame));
    }
    let floating = preview_window::pdf_controls::floating_page_rail(rail,t,true);
    semantic::element(floating,54039,1,fm_platform_windows::accessibility::Role::Label,status(state),None,None,frame).into_any_element()
}
fn status(state:&State)->String {
    let mut text=fm_settings::localization::format("preview.pdf.status",&[("page",state.pdf.page_number().to_string()),("pages",state.pdf.pages().to_string()),("percent",format!("{:.0}",state.pdf.effective_percent())),("degrees",state.pdf.rotation().degrees().to_string())]);
    if state.loading || (state.reader.busy() && !state.reader.speculative()) {
        text.push_str(" · ");
        text.push_str(&fm_settings::localization::format("preview.pdf.loading_page", &[("page", state.pdf.page_number().to_string())]));
    }
    if let Some(error)=&state.read_error{text.push('\n');text.push_str(&fm_settings::localization::render(error));}
    text
}
pub(crate) fn reader_matches(tab:&Tab,ticket:Ticket)->bool{tab.inspector_pdf.reader.matches(ticket)}
pub(crate) fn reader_result(tab:&mut Tab,ticket:Ticket,pixels:Option<fm_application::PreviewPixels>,pages:Option<u32>,page:u32,native:Option<(f32,f32)>,cx:&mut Context<Browser>)->bool {
    if !tab.inspector_pdf.reader.matches(ticket){return false;}
    if tab.sleeping||tab.unavailable||tab.navigation_frame.is_some()||!tab.primary.as_ref().is_some_and(|(_,f)|tab.panes.inspector_request.entry.as_ref().is_some_and(|e|e.file==*f)&&tab.panes.inspector_entry.as_ref().is_some_and(|e|e.file==*f)) {tab.inspector_pdf.reader.cancel();return true;}
    let state=&mut tab.inspector_pdf;let base=state.base_bytes.saturating_add(state.query_bytes(cx)).saturating_add(state.text.retention_bytes());let retention=&mut state.retention;
    let key = state.reader.pending().map(|(_, key)| key);
    let speculative = state.reader.speculative();
    let result=state.reader.accept(ticket,pixels,pages,page,native,|bytes|retention.as_mut().is_some_and(|r|r.retain(false,base.saturating_add(bytes))),cx);
    record(serde_json::json!({"event":"inspector_pdf_cache_result","ticket":ticket,"page":page,"accepted":result.accepted,"reason":format!("{:?}",result.reason),"bytes":state.reader.surface.images.bytes(),"entries":state.reader.surface.images.len()}));
    if let Some(key) = key.filter(|key| !speculative && key.page == state.pdf.page()
        && key.kind == reader::Kind::Full && key.tile.is_none())
    {
        if result.accepted {
            state.read_error = None;
        } else if state.reader.surface.images.best(&key).is_none() {
            state.read_error = Some(UiText::message(if result.reason == Some(reader::Reason::Budget) {
                "preview.retention_budget"
            } else {
                "preview.pdf.page_unavailable"
            }));
        }
    }
    true
}
fn measure_callback(s:&Browser,kind:reader::Kind,cx:&Context<Browser>)->reader_ui::OnMeasure {
    let epoch=s.tabs[s.active].inspector_pdf.epoch;
    let owner=cx.entity().downgrade();let session=s.tabs[s.active].session.id;
    let file=s.tabs[s.active].panes.inspector_request.entry.as_ref().map(|e|e.file.clone());
    std::rc::Rc::new(move|measurement,cx|{let _=owner.update(cx,|s,cx|{
        if s.tabs[s.active].inspector_pdf.epoch!=epoch || !file.as_ref().is_some_and(|file|owner_live(s,session,file)){return;}
        let tab = &mut s.tabs[s.active];
        let state = &mut tab.inspector_pdf;
        let user_scrolled = kind == reader::Kind::Full && state.reader.user_scrolled(measurement);
        if state.reader.set_measurement(kind,measurement){
            if kind==reader::Kind::Full {state.viewport=Some(measurement.viewport);
                if let Some(plan)=state.reader.plan(&state.pdf) {
                    let page=plan.body.current_page;
                    if state.reader.mode().continuous() && page!=state.pdf.page(){
                        state.pdf.apply(pdf::Action::Jump(page+1));sync_input(&s.inspector_pdf_page,page+1,cx);
                    }
                }
            }
            if user_scrolled { state.remember_position(tab.panes.inspector_request.entry.as_ref(), cx); }
            cx.notify();
        }
    });})
}
pub(crate) fn body(s:&mut Browser,width:f32,search:Option<AnyElement>,w:&mut Window,
    frame:&semantic::Frame,cx:&mut Context<Browser>)->Option<AnyElement> {
    if !live(s)||s.tabs[s.active].inspector_pdf.size.is_none(){return None;}
    let text_epoch=s.tabs[s.active].inspector_pdf.epoch;let text_session=s.tabs[s.active].session.id;
    let text_file=s.tabs[s.active].panes.inspector_request.entry.as_ref()?.file.clone();
    if let Some(open) = s.tabs[s.active].inspector_pdf.search_focus.take() {
        let focus = if open {
            s.tabs[s.active].inspector_pdf.query.as_ref()?.read(cx).focus.clone()
        } else {
            s.semantic_focus(54912, cx)
        };
        let owner = cx.entity().downgrade();
        let file = text_file.clone();
        w.defer(cx, move |w, cx| {
            if owner.upgrade().is_some_and(|owner| {
                let s = owner.read(cx);
                s.tabs[s.active].inspector_pdf.epoch == text_epoch && owner_live(s, text_session, &file)
            }) {
                w.focus(&focus);
            }
        });
    }
    let owner=cx.entity().downgrade();
    let text_run:preview_window::pdf_text_host::OnAction=std::rc::Rc::new(move|a,w,cx|{let _=owner.update(cx,|s,cx|{if s.tabs[s.active].inspector_pdf.epoch==text_epoch&&owner_live(s,text_session,&text_file){if matches!(a,preview_window::pdf_text_host::Action::Start{..}){if let Some(focus)=&s.tabs[s.active].inspector_pdf.text_focus{w.focus(focus);}}text_action(s,a,cx);}});});
    {
        let state=&mut s.tabs[s.active].inspector_pdf;
        if !state.loading && state.reader.mode()!=reader::Mode::Overview && !state.reader.surface.scrubbing() {
            let _=state.text.schedule(&s.runtime,state.pdf.page());
        }
    }
    let t=s.theme.read(cx).clone();
    let canvas_width = width.max(0.);
    let overview=s.tabs[s.active].inspector_pdf.reader.mode()==reader::Mode::Overview;
    let (mut navigation_layout, _)=s.tabs[s.active].inspector_pdf.text.navigation.layout(canvas_width,t.details_font_size,t.gap);
    if overview { navigation_layout.drawn=0.; }
    {let state=&mut s.tabs[s.active].inspector_pdf;state.reader.set_thumbnails(!overview && state.text.navigation.thumbnails());}
    let navigation_content = if navigation_layout.drawn > 0. && s.tabs[s.active].inspector_pdf.text.navigation.outline() {
        text_outline_panel(s,frame,cx)
    } else { div().into_any_element() };
    let t=s.theme.read(cx).clone();let body_measure=measure_callback(s,reader::Kind::Full,cx);let thumb_measure=measure_callback(s,reader::Kind::Thumbnail,cx);
    let zoom_owner=cx.entity().downgrade();let zoom_file=s.tabs[s.active].panes.inspector_request.entry.as_ref()?.file.clone();
    let zoom:reader_ui::OnZoom=std::rc::Rc::new(move|inward,cx|zoom_owner.update(cx,|s,cx|{
        if s.tabs[s.active].inspector_pdf.epoch!=text_epoch||!owner_live(s,text_session,&zoom_file)||!live(s){return false;}
        action(s,if inward{pdf::Action::ZoomIn}else{pdf::Action::ZoomOut},cx);true
    }).unwrap_or(false));
    let tab=&mut s.tabs[s.active];let state=&mut tab.inspector_pdf;
    let entry=tab.panes.inspector_request.entry.as_ref()?;let name=entry.name.clone();let file=entry.file.clone();let session=tab.session.id;
    let plan=state.reader.plan(&state.pdf);let pages=state.pdf.pages();let selected=state.pdf.page();
    let focus_layout=plan.as_ref().and_then(|plan| if overview { Some(&plan.body) } else { plan.thumbnails.as_ref() });
    state.thumb_focus.retain(|number,_| focus_layout.is_some_and(|layout|layout.pages.iter().any(|page|page.page==*number)));
    if let Some(layout)=focus_layout {
        for page in &layout.pages { state.thumb_focus.entry(page.page).or_insert_with(||cx.focus_handle()); }
    }
    let thumb_focus=&state.thumb_focus;
    if !state.loading {if let reader_host::Schedule::Started{ticket,key}=state.reader.schedule(&s.runtime,&file){record(serde_json::json!({"event":"inspector_pdf_cache_request","ticket":ticket,"file":file,"page":key.page,"edge":key.edge,"kind":format!("{:?}",key.kind)}));}}
    let text_controller=&state.text;let rotation=state.pdf.rotation().degrees();let overlay_run=text_run.clone();
    let label=|page:u32|fm_settings::localization::format("preview.pdf.page_label",&[("page",(page+1).to_string())]);
    let overview_owner=cx.weak_entity();
    let reading_revision=state.reader.layout_revision();
    let content=if let Some(plan)=&plan {
        state.reader.surface.pages(&plan.body,&plan.tiles,&t,label,|info,element|{
            if overview {
                let page=info.page;
                let file=file.clone();
                let id=1000000+u64::from(page);
                let command:semantic::Command=std::rc::Rc::new(move |s,cx| {
                    if owner_live(s,session,&file) {open_reading_page(s,page,cx);}
                });
                let mouse=command.clone();let keyboard=command.clone();let owner=overview_owner.clone();
                let focus=thumb_focus[&page].clone();
                let key_focus=focus.clone();
                let element=reader_ui::overview_tile(element,page,page==selected,&t)
                    .id(("inspector-pdf-overview",page)).track_focus(&focus).tab_stop(true)
                    .on_mouse_down(MouseButton::Left,|_,_,cx|cx.stop_propagation())
                    .on_click(move |event,_,cx| {if !event.is_keyboard(){let _=owner.update(cx,|s,cx|mouse(s,cx));}})
                    .on_key_down(cx.listener(move|s,event:&KeyDownEvent,w,cx|{
                        if key_focus.is_focused(w)&&!event.is_held&&matches!(event.keystroke.key.as_str(),"enter"|"space"){
                            keyboard(s,cx);cx.stop_propagation();
                        }
                    }));
                return semantic::element(element,id,1,fm_platform_windows::accessibility::Role::Button,label(page),
                    Some(semantic::Route::Button{key:"pdf-overview-page",run:command}),Some(focus),frame).checked(page==selected).into_any_element();
            }
            let element=text_controller.overlay(info.page,rotation,element,overlay_run.clone());
            if let Some(edge)=info.actual_edge {
                let text=format!("{name} · {}",fm_settings::localization::format("preview.pdf.rendered_page",&[("page",(info.page+1).to_string()),("pages",pages.to_string()),("edge",edge.to_string())]));
                semantic::element(element,if info.page==selected{54041}else{800000+u64::from(info.page)},1,fm_platform_windows::accessibility::Role::Image,text,None,None,frame).into_any_element()
            }else{element}
        })
    }else{div().min_h(px(1.)).into_any_element()};
    let body=state.reader.surface.viewport_zoom("inspector-pdf-pages".into(),content,body_measure,&t,zoom);
    let navigation_content=if state.reader.thumbnails_enabled(){
        let owner=cx.entity().downgrade();let select:reader_ui::OnSelect=std::rc::Rc::new(move|page,_,cx|{let _=owner.update(cx,|s,cx|{if owner_live(s,session,&file){action(s,pdf::Action::Jump(page+1),cx);}});});
        let thumbnails=if let Some(layout)=plan.as_ref().and_then(|p|p.thumbnails.as_ref()) {
            state.reader.surface.thumbnails(layout,selected,&t,label,select,|info,_selected,element|{
                let page=info.page;
                let text=fm_settings::localization::format("preview.pdf.thumbnail_page",&[("page",(page+1).to_string())]);
                let element=if let Some(edge)=info.actual_edge {
                    let label=format!("{name} · {}",fm_settings::localization::format("preview.pdf.rendered_page",&[("page",(page+1).to_string()),("pages",pages.to_string()),("edge",edge.to_string())]));
                    semantic::element(element,1200000+u64::from(page),1,fm_platform_windows::accessibility::Role::Image,label,None,None,frame).into_any_element()
                }else{element};
                let file=entry.file.clone();let run:semantic::Command=std::rc::Rc::new(move|s,cx|{if owner_live(s,session,&file){action(s,pdf::Action::Jump(page+1),cx);}});
                let id=1000000+u64::from(page);
                let focus=thumb_focus[&page].clone();
                let key=focus.clone();let keyboard=run.clone();
                semantic::element(div().id(("inspector-thumb-focus",page)).size_full().track_focus(&focus).tab_stop(true).child(element)
                    .on_key_down(cx.listener(move|s,e:&KeyDownEvent,w,cx|{if key.is_focused(w)&&!e.is_held&&matches!(e.keystroke.key.as_str(),"enter"|"space"){keyboard(s,cx);cx.stop_propagation();}})),id,1,fm_platform_windows::accessibility::Role::Button,text,Some(semantic::Route::Button{key:"inspector-pdf-thumbnail",run}),Some(focus),frame).checked(_selected).into_any_element()
            })
        }else{div().into_any_element()};
        state.reader.surface.viewport(reader::Kind::Thumbnail,"inspector-pdf-thumbnails".into(),thumbnails,thumb_measure)
    }else{navigation_content};

    let text_focus=state.text_focus.as_ref()?.clone();let keyboard=text_focus.clone();let panel_open=state.text.text_enabled();
    let pointer_focus = text_focus.clone();
    let body=if panel_open{text_body_panel(s,&t,frame,text_run,cx)}else{
        div().flex().flex_col().flex_1().min_w_0().min_h_0()
            .on_mouse_down(MouseButton::Left, move |_, w, _| w.focus(&pointer_focus))
            .child(body).into_any_element()
    };
    let row=preview_window::pdf_navigation_ui::compose_compact(body,navigation_content,navigation_layout,&t);
    let pager = pagination_rail(s,&t,frame,cx);
    let viewport = div().relative().size_full().flex().flex_col().flex_1().min_h_0().min_w_0()
        .child(reader_ui::reading_transition(row,reading_revision,&t)).child(pager);
    let canvas = div().flex().flex_col().flex_1().min_h_0().min_w_0()
        .bg(rgb(t.canvas))
        .child(viewport);
    let search_bar = search.map(|bar| {
        div().w_full().min_w_0().flex_shrink_0()
            .px(px((t.gap * 1.25).max(10.))).py(px(6.))
            .border_b_1().border_color(preview_window::common_header::divider_color(&t))
            .bg(ui_style::surface(&t, preview_window::common_header::chrome_color(&t)))
            .child(bar)
    });
    let body = div().flex().flex_col().flex_1().min_h_0().min_w_0();
    Some(search_key_scope(body, cx)
        .when(!panel_open,|d|d.track_focus(&text_focus).tab_stop(true))
        .on_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
            use preview_window::pdf_text_host::Action;
            if !panel_open && keyboard.is_focused(w) {
                if crate::shortcuts::matching(crate::shortcuts::Command::FullScreen, &e.keystroke, cx) {
                    if !e.is_held {
                        let tab = &s.tabs[s.active];
                        tab.inspector_pdf.remember_position(tab.panes.inspector_request.entry.as_ref(), cx);
                        s.preview_popup_mode(true, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                if crate::shortcuts::matching(crate::shortcuts::Command::QuickPreview, &e.keystroke, cx) {
                    if !e.is_held { s.preview_popup(cx); }
                    cx.stop_propagation();
                    return;
                }
                let state = &mut s.tabs[s.active].inspector_pdf;
                if let Some(key) = reading::ReadingKey::from_key(&e.keystroke, state.pdf.pages()) {
                    if let Some(command) = state.reader.reading_key(key) { action(s, command, cx); }
                    else { cx.notify(); }
                    cx.stop_propagation();
                    return;
                }
            }
            let modifiers = e.keystroke.modifiers;
            let action = match e.keystroke.key.as_str() {
                "f3" if !modifiers.control && !modifiers.platform && !modifiers.alt
                    && s.tabs[s.active].inspector_pdf.text.search_expanded() =>
                    if modifiers.shift { Action::PreviousHit } else { Action::NextHit },
                "c" if !panel_open && keyboard.is_focused(w) && (modifiers.control || modifiers.platform) => Action::CopySelection,
                "a" if !panel_open && keyboard.is_focused(w) && (modifiers.control || modifiers.platform) => Action::SelectAll,
                _ => return,
            };
            text_action(s, action, cx);
            cx.stop_propagation();
        })).children(search_bar).child(canvas).into_any_element())
}

fn search_key_scope(host: Div, cx: &mut Context<Browser>) -> Div {
    use preview_window::pdf_text_host::Action::ToggleSearch;
    host.key_context("PreviewTextReader")
        .on_action(cx.listener(|s, _: &FindPreviewText, _, cx| {
            let state = &mut s.tabs[s.active].inspector_pdf;
            if state.text.search_expanded() {
                state.search_focus = Some(true);
                cx.notify();
            } else {
                text_action(s, ToggleSearch, cx);
            }
            cx.stop_propagation();
        }))
        .on_action(cx.listener(|s, _: &CancelTask, _, cx| {
            let state = &s.tabs[s.active].inspector_pdf;
            if state.text.search_expanded() && state.query.as_ref().is_some_and(|query| query.read(cx).buffer.marked.is_none()) {
                text_action(s, ToggleSearch, cx);
                cx.stop_propagation();
            }
        }))
}

pub(crate) fn text_result(s:&mut Browser,ticket:Ticket,result:Result<fm_application::PdfContent,String>,cx:&mut Context<Browser>)->bool{
    let Some(index)=s.tabs.iter().position(|t|t.inspector_pdf.text.matches(ticket))else{return false;};
    let is_search=matches!(&result,Ok(fm_application::PdfContent::Search(_)));
    if is_search&&(index!=s.active||!live(s)){s.tabs[index].inspector_pdf.text.cancel_search();return true;}
    let tab=&mut s.tabs[index];
    if tab.sleeping||tab.unavailable||tab.navigation_frame.is_some()||!tab.primary.as_ref().is_some_and(|(_,f)|tab.panes.inspector_request.entry.as_ref().is_some_and(|e|e.file==*f)&&tab.panes.inspector_entry.as_ref().is_some_and(|e|e.file==*f)){tab.inspector_pdf.text.cancel();return true;}
    let state=&mut tab.inspector_pdf;
    let operation=if is_search{Some("Find".to_owned())}else{state.text.pending().map(|(_,op)|format!("{:?}",op))};
    let base=state.base_bytes.saturating_add(state.query_bytes(cx)).saturating_add(state.reader.surface.images.bytes());let retention=&mut state.retention;
    let admitted=state.text.accept(ticket,result,|bytes|retention.as_mut().is_some_and(|r|r.retain(false,base.saturating_add(bytes))),cx);
    let jump=state.text.take_pending_jump();
    record(serde_json::json!({"event":"pdf_metadata_result","host":"inspector","ticket":ticket,"file":tab.panes.inspector_request.entry.as_ref().map(|e|e.file.clone()),"operation":operation,"metadata_page":state.text.page().map(|p|p.page),"active_page":state.pdf.page(),"accepted":admitted.accepted,"bytes":state.text.retention_bytes(),"characters":state.text.page().map(|p|p.text.chars().count()),"outline_nodes":state.text.outline().map(|o|o.nodes.len()),"full_doc":is_search,"query":state.text.search_query(),"hits":state.text.search_hit_count(),"status":format!("{:?}",state.text.search_status()),"scanned_pages":state.text.search_result().map(|r|r.scanned_pages),"search_pages":state.text.search_result().map(|r|r.pages),"complete":state.text.search_result().map(|r|r.complete),"limited":state.text.search_result().map(|r|r.limited),"source_complete":state.text.search_result().map(|r|r.source_complete),"hit_pages":state.text.search_result().map(|r|r.hits.iter().map(|h|h.page).collect::<Vec<_>>()),"jump":jump}));
    if let Some(page)=jump {open_reading_page(s,page,cx);}
    admitted.matched
}
fn text_action(s:&mut Browser,a:preview_window::pdf_text_host::Action,cx:&mut Context<Browser>){
    if !live(s){return;}
    let state=&mut s.tabs[s.active].inspector_pdf;
    let query=state.query.as_ref().map_or(String::new(),|q|q.read(cx).buffer.text.clone());
    let base=state.base_bytes.saturating_add(state.query_bytes(cx)).saturating_add(state.reader.surface.images.bytes());let retention=&mut state.retention;
    let jump=state.text.dispatch_app(a,&query,|bytes|retention.as_mut().is_some_and(|r|r.retain(false,base.saturating_add(bytes))),cx);
    if matches!(a, preview_window::pdf_text_host::Action::ToggleSearch) {
        state.search_focus = Some(state.text.search_expanded());
    }
    record(serde_json::json!({"event":"pdf_text_action","host":"inspector","action":format!("{:?}",a),"hits":state.text.search_hit_count(),"jump":jump,"query":state.text.search_query(),"active_hit":state.text.active_hit_index(),"active_page":state.pdf.page(),"status":format!("{:?}",state.text.search_status())}));
    if let Some(page)=jump{open_reading_page(s,page,cx);}
    cx.notify();
}
fn navigation_button(s:&Browser,t:&ThemeSnapshot,frame:&semantic::Frame,cx:&mut Context<Browser>)->AnyElement {
    use preview_window::pdf_text_host::Action::ToggleNavigation;
    let state=&s.tabs[s.active].inspector_pdf;let epoch=state.epoch;let session=s.tabs[s.active].session.id;
    let file=s.tabs[s.active].panes.inspector_request.entry.as_ref().unwrap().file.clone();let event_file=file.clone();let owner=cx.entity().downgrade();
    let physical:preview_window::pdf_text_host::OnAction=std::rc::Rc::new(move|a,_,cx|{let _=owner.update(cx,|s,cx|{if s.tabs[s.active].inspector_pdf.epoch==epoch&&owner_live(s,session,&event_file){text_action(s,a,cx);}});});
    preview_window::pdf_navigation_ui::control(t,&state.text.navigation,&physical,|visual,c|{
        let id=54913;let focus=s.semantic_focus(id,cx);let keyboard=focus.clone();let pointer=focus.clone();
        let run:semantic::Command=std::rc::Rc::new(move|s,cx|{if s.tabs[s.active].inspector_pdf.epoch==epoch&&owner_live(s,session,&file){text_action(s,ToggleNavigation,cx);}});let key=run.clone();
        let visual=visual.track_focus(&focus).tab_stop(true).on_mouse_down(MouseButton::Left,move|_,w,_|w.focus(&pointer)).on_key_down(cx.listener(move|s,e:&KeyDownEvent,w,cx|{if keyboard.is_focused(w)&&!e.is_held&&!e.keystroke.modifiers.modified()&&matches!(e.keystroke.key.as_str(),"enter"|"space"){key(s,cx);cx.stop_propagation();}}));
        semantic::element(visual,id,1,fm_platform_windows::accessibility::Role::Button,c.label,Some(semantic::Route::Button{key:"pdf-navigation",run}),Some(focus),frame).expanded(c.expanded).into_any_element()
    })
}
fn text_outline_panel(s:&Browser,frame:&semantic::Frame,cx:&mut Context<Browser>)->AnyElement{
    let state=&s.tabs[s.active].inspector_pdf;let epoch=state.epoch;let session=s.tabs[s.active].session.id;
    let file=s.tabs[s.active].panes.inspector_request.entry.as_ref().unwrap().file.clone();
    let owner=cx.entity().downgrade();let event_file=file.clone();
    let physical:preview_window::pdf_text_host::OnAction=std::rc::Rc::new(move|a,_,cx|{let _=owner.update(cx,|s,cx|{if s.tabs[s.active].inspector_pdf.epoch==epoch&&owner_live(s,session,&event_file){text_action(s,a,cx);}});});
    let t=s.theme.read(cx).clone();
    state.text.outline_view_with(&t,physical,|node,title,a,enabled,visual|{
        let id=2500000+u64::from(node);let focus=s.semantic_focus(id,cx);let keyboard=focus.clone();let file=file.clone();
        let run:semantic::Command=std::rc::Rc::new(move|s,cx|{if s.tabs[s.active].inspector_pdf.epoch==epoch&&owner_live(s,session,&file){text_action(s,a,cx);}});let key_run=run.clone();
        let visual=div().id(("inspector-pdf-outline",node)).track_focus(&focus).tab_stop(enabled).child(visual)
            .on_key_down(cx.listener(move|s,e:&KeyDownEvent,w,cx|{if enabled&&keyboard.is_focused(w)&&!e.is_held&&matches!(e.keystroke.key.as_str(),"enter"|"space"){key_run(s,cx);cx.stop_propagation();}}));
        semantic::element(visual,id,54909,fm_platform_windows::accessibility::Role::Button,title.to_owned(),enabled.then_some(semantic::Route::Button{key:"pdf-outline",run}),Some(focus),frame).disabled(!enabled).into_any_element()
    })
}
fn text_controls(s:&Browser,w:&Window,frame:&semantic::Frame,cx:&mut Context<Browser>)->preview_window::pdf_text_controls::Parts{
    use preview_window::pdf_text_controls::{self as controls,Kind,State};
    let t=s.theme.read(cx).clone();let state=&s.tabs[s.active].inspector_pdf;
    let query=state.query.as_ref().unwrap().clone();let focus=query.read(cx).focus.clone();
    let input=semantic::element(query.clone(),54900,1,fm_platform_windows::accessibility::Role::TextInput,fm_settings::localization::tr("preview.pdf.search.placeholder"),Some(semantic::Route::InputEntity(query.clone())),Some(focus),frame).focus_outline(false).value(query.read(cx).buffer.text.clone()).into_any_element();
    let session=s.tabs[s.active].session.id;let file=s.tabs[s.active].panes.inspector_request.entry.as_ref().unwrap().file.clone();let epoch=state.epoch;
    let owner=cx.entity().downgrade();let pointer_file=file.clone();
    let run:preview_window::pdf_text_host::OnAction=std::rc::Rc::new(move|a,_,cx|{let _=owner.update(cx,|s,cx|{if s.tabs[s.active].inspector_pdf.epoch==epoch&&owner_live(s,session,&pointer_file){text_action(s,a,cx);}});});
    let props=State{search_expanded:state.text.search_expanded(),query_focused:query.read(cx).focus.is_focused(w),hit_count:state.text.search_hit_count(),current_hit:state.text.active_hit_index(),pending:state.text.search_busy(),status:state.text.search_status(),progress:state.text.search_progress()};
    controls::parts(&t,props,input,run,|visual,c|{
        let id=match c.kind {Kind::Find=>54902,Kind::Previous=>54903,Kind::Next=>54904,Kind::SearchToggle=>54912,Kind::CloseSearch=>54916};
        let focus=s.semantic_focus(id,cx);let keyboard_focus=focus.clone();let file=file.clone();let enabled=c.enabled;let a=c.action;
        let run:semantic::Command=std::rc::Rc::new(move|s,cx|{if s.tabs[s.active].inspector_pdf.epoch==epoch&&owner_live(s,session,&file){text_action(s,a,cx);}});let key_run=run.clone();
        let pointer_focus=focus.clone();
        let visual=visual.track_focus(&focus).tab_stop(enabled).on_mouse_down(MouseButton::Left,move|_,w,_|w.focus(&pointer_focus)).on_key_down(cx.listener(move|s,e:&KeyDownEvent,w,cx|{if enabled&&keyboard_focus.is_focused(w)&&!e.is_held&&matches!(e.keystroke.key.as_str(),"enter"|"space"){key_run(s,cx);cx.stop_propagation();}}));
        semantic::element(visual,id,1,fm_platform_windows::accessibility::Role::Button,c.label,enabled.then_some(semantic::Route::Button{key:"pdf-text",run}),Some(focus),frame).segment_focus(c.kind==Kind::SearchToggle).checked(c.selected).disabled(!enabled)
            .when(c.kind == Kind::SearchToggle, |button| button.expanded(c.selected)).into_any_element()
    },|visual,label|{
        let label=if label.is_empty(){fm_settings::localization::tr("preview.pdf.search.find_document").to_owned()}else{label};
        semantic::element(visual,54908,1,fm_platform_windows::accessibility::Role::Label,label,None,None,frame).into_any_element()
    },false)
}
fn text_body_panel(s:&Browser,t:&ThemeSnapshot,frame:&semantic::Frame,run:preview_window::pdf_text_host::OnAction,cx:&mut Context<Browser>)->AnyElement{
    let state=&s.tabs[s.active].inspector_pdf;let session=s.tabs[s.active].session.id;let epoch=state.epoch;let file=s.tabs[s.active].panes.inspector_request.entry.as_ref().unwrap().file.clone();
    state.text.body_with(t,state.text_focus.as_ref().unwrap(),run,|a,label,visual|{
        let id=if matches!(a,preview_window::pdf_text_host::Action::SelectAll){54906}else{54907};let focus=s.semantic_focus(id,cx);let keyboard=focus.clone();let file=file.clone();
        let run:semantic::Command=std::rc::Rc::new(move|s,cx|{if s.tabs[s.active].inspector_pdf.epoch==epoch&&owner_live(s,session,&file){text_action(s,a,cx);}});let key_run=run.clone();
        let visual=div().id(("inspector-pdf-text-body-action",id)).track_focus(&focus).tab_stop(true).child(visual).on_key_down(cx.listener(move|s,e:&KeyDownEvent,w,cx|{if keyboard.is_focused(w)&&!e.is_held&&matches!(e.keystroke.key.as_str(),"enter"|"space"){key_run(s,cx);cx.stop_propagation();}}));
        semantic::element(visual,id,54909,fm_platform_windows::accessibility::Role::Button,label.to_owned(),Some(semantic::Route::Button{key:"pdf-text-body",run}),Some(focus),frame).into_any_element()
    })
}
#[cfg(test)]
mod resolution_tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn native_rounding_does_not_repeat_a_completed_resolution_but_new_page_does() {
        let mut state = State::default();
        state.pdf.set_pages(2);
        state.painting = state.pdf.painting(pdf::Size::new(816., 1056.), pdf::Viewport::new(400., 480., 1.75));
        let edge = state.painting.unwrap().render_edge;
        state.decoded = Some((0, pdf::Rotation::R0, edge - 1));
        assert!(needs_resolution(&state));
        state.attempted = Some((0, pdf::Rotation::R0, edge));
        assert!(!needs_resolution(&state));
        assert_eq!(state.decoded.unwrap().2, edge - 1, "actual raster size stays truthful");
        assert!(state.pdf.apply(pdf::Action::Next));
        assert!(needs_resolution(&state), "a completed prior page cannot cover the new page");
    }
    #[::core::prelude::v1::test]
    fn a_completed_lower_resolution_cannot_satisfy_a_new_rotation_or_larger_request() {
        let mut state = State::default();
        state.pdf.set_pages(2);
        state.painting = state.pdf.painting(pdf::Size::new(816., 1056.), pdf::Viewport::new(400., 480., 1.));
        let edge = state.painting.unwrap().render_edge;
        state.attempted = Some((0, pdf::Rotation::R0, edge - 1));
        assert!(needs_resolution(&state));
        state.decoded = Some((0, pdf::Rotation::R0, edge));
        assert!(!needs_resolution(&state));
        assert!(state.pdf.apply(pdf::Action::RotateClockwise));
        assert!(needs_resolution(&state));
    }
}

pub(super) fn read_database_table(
    s: &mut Browser,
    session: u64,
    epoch: u64,
    index: usize,
    cx: &mut Context<Browser>,
) {
    if !live(s) || s.tabs[s.active].session.id != session {
        return;
    }
    let state = &mut s.tabs[s.active].inspector_pdf;
    if state.epoch != epoch {
        return;
    }
    let Some(database) = &mut state.database else {
        return;
    };
    let Some(table) = database.tables.names.get(index).cloned() else {
        return;
    };
    database.cancel.cancel();
    let cancel = Cancel::default();
    database.cancel = cancel.clone();
    database.active = Some(index);
    database.sample = None;
    database.status = "preview.db.loading";
    database.scroll.set_offset(point(px(0.), px(0.)));
    let file = database.file.clone();
    let read_cancel = cancel.clone();
    let task = cx.background_executor().spawn(async move {
        preview_window::database::Database::load_sample(&file, &table, &read_cancel)
    });
    cx.spawn(async move |owner, cx| {
        let result = task.await;
        if cancel.is_cancelled() {
            return;
        }
        let _ = owner.update(cx, |s, cx| {
            if !live(s) || s.tabs[s.active].session.id != session {
                return;
            }
            let state = &mut s.tabs[s.active].inspector_pdf;
            if state.epoch != epoch {
                return;
            }
            if let Some(database) = &mut state.database {
                match result {
                    Ok(data) => database.sample = Some(data),
                    Err(_) => database.status = "preview.db.unavailable",
                }
                cx.notify();
            }
        });
    })
    .detach();
    cx.notify();
}
pub(super)fn retain_image_region(tab:&mut Tab,bytes:usize)->bool{
 let state=&mut tab.inspector_pdf;let total=state.base_bytes.saturating_add(state.image.base_bytes).saturating_add(bytes).saturating_add(state.text.retention_bytes());state.retention.as_mut().is_some_and(|r|r.retain(false,total))
}
pub(super)fn reload_image(s:&mut Browser,cx:&mut Context<Browser>){
 let entry=s.tabs[s.active].panes.inspector_entry.clone();reset_document(&mut s.tabs[s.active],cx);if let Some(entry)=entry{request(s,entry,cx);}cx.notify();
}
