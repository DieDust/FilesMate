//! The active Browser supplies one right-side Inspector to the outer tab shell.
//! Directory actors, media controls and file commands retain their original owners.
use super::{inspector_geometry, tab_panes};
use crate::*;
use std::{cell::Cell, rc::Rc};
#[path = "inspector_header.rs"]
mod inspector_header;
pub(super) use inspector_header::append_file_actions;

#[derive(Clone, Copy)]
pub(crate) struct Settings {
    pub open: bool,
    width_ratio: Option<f32>,
    pub mode: preview_window::PaneMode,
    pub wrap: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            open: false,
            width_ratio: None,
            wrap: true,
            mode: preview_window::PaneMode::Preview,
        }
    }
}
pub(crate) type Shared = Rc<Cell<Settings>>;

#[derive(Clone, Copy)]
pub(crate) struct Resize {
    origin: Pixels,
    displayed_width: f32,
    original_ratio: Option<f32>,
}

fn settings(s: &Browser) -> Shared {
    tab_panes::embedded(s).map_or_else(|| s.tabs[s.active].panes.inspector.clone(), |b| b.inspector)
}
pub(super) fn active(s: &Browser) -> bool {
    tab_panes::embedded(s).map_or(s.tabs[s.active].panes.model.active_index() == 0, |b| {
        b.is_active.get()
    })
}
pub(crate) fn show(s: &Browser) -> bool {
    s.tabs[s.active].kind != TabKind::Recycle && settings(s).get().open && active(s)
}
pub(crate) fn toggle(s: &mut Browser, cx: &mut Context<Browser>) {
    if s.tabs[s.active].kind == TabKind::Recycle { return; }
    let _ = cancel_resize(s, cx);
    let state = settings(s);
    let mut value = state.get();
    value.open = !value.open;
    state.set(value);
    if !value.open {
        s.selected_file.borrow_mut().inspector_images.clear(cx);
        for tab in &mut s.tabs { suspend(tab, cx); }
        crate::app_lifecycle::schedule_memory_release(cx);
    } else {
        s.release_file_context_warmth();
    }
    s.preview_sidebar = value.open;
    s.preview_resize = None;
    s.accessibility_epoch += 1;
    cx.notify();
}
pub(crate) fn set_launcher_open(s: &mut Browser, open: bool, cx: &mut Context<Browser>) {
    let state = settings(s);
    let mut value = state.get();
    if value.open == open { return; }
    value.open = open;
    state.set(value);
    if !open { sync(s, cx); }
}

pub(crate) fn sync_launcher(s: &mut Browser, open: bool, cx: &mut Context<Browser>) {
    let was_open = settings(s).get().open;
    set_launcher_open(s, open, cx);
    if open || !was_open { sync(s, cx); }
}

pub(crate) fn mode(s: &mut Browser, mode: preview_window::PaneMode, cx: &mut App) {
    let state = settings(s);
    let mut value = state.get();
    if value.mode != mode && mode == preview_window::PaneMode::Information {
        super::inspector_pdf::suspend(&mut s.tabs[s.active], cx);
    }
    value.mode = mode;
    state.set(value);
}
fn set_width(s: &Browser, width: f32, w: &Window, cx: &App) -> bool {
    let state = settings(s);
    let mut value = state.get();
    let budget = width_budget(s, w, cx);
    let width = budget.clamp(width);
    if budget.display(value.width_ratio) == width {
        return false;
    }
    value.width_ratio = Some(budget.ratio(width));
    state.set(value);
    true
}
pub(crate) fn cancel_resize(s: &mut Browser, cx: &mut Context<Browser>) -> bool {
    let Some(resize) = s.preview_resize.take() else { return false; };
    let state = settings(s);
    let mut value = state.get();
    value.width_ratio = resize.original_ratio;
    state.set(value);
    cx.notify();
    true
}
pub(crate) fn resize(s: &mut Browser, e: &MouseMoveEvent, w: &Window, cx: &mut Context<Browser>) -> bool {
    let Some(resize) = s.preview_resize else {
        return false;
    };
    if e.pressed_button != Some(MouseButton::Left) {
        // The native preview can receive a release over its child window.
        // Keep the last width in that case. Escape handles explicit cancellation.
        s.preview_resize = None;
        cx.notify();
        return false;
    }
    if set_width(s, resize.displayed_width + f32::from(resize.origin - e.position.x), w, cx) {
        cx.notify();
    }
    cx.stop_propagation();
    true
}
fn width_budget(s: &Browser, w: &Window, cx: &App) -> inspector_geometry::WidthBudget {
    let whole = tab_panes::chrome_width(s, w);
    let sidebar = s.main_sidebar_width(whole, chrome_ui::Density::for_width(whole), cx);
    inspector_geometry::WidthBudget::new(whole, whole - sidebar - s.theme.read(cx).gap)
}

pub(crate) fn width(s: &Browser, w: &Window, cx: &App) -> f32 {
    let state = settings(s).get();
    if !state.open {
        return 0.;
    }
    width_budget(s, w, cx).display(state.width_ratio)
}
pub(crate) fn footprint(s: &Browser, w: &Window, cx: &App) -> f32 {
    if s.tabs[s.active].kind == TabKind::Recycle || !settings(s).get().open {
        return 0.;
    }
    width(s, w, cx) + inspector_geometry::HIT_WIDTH + s.theme.read(cx).gap
}
pub(crate) fn suspend(tab: &mut Tab, cx: &mut App) {
    super::inspector_pdf::suspend(tab, cx);
    if let Some(media) = &tab.media { media.update(cx, |media, cx| media.deactivate(cx)); }
}
pub(crate) fn accepts(tab: &mut Tab, ticket: Ticket) -> bool {
    if !tab
        .panes
        .inspector_entry
        .as_ref()
        .is_some_and(|entry| tab.panes.inspector_request.matches(entry))
    {
        return false;
    }
    tab.panes.inspector_request.complete(
        ticket,
        tab.primary.as_ref().map(|(_, file)| file),
        tab.preview_mode == preview_window::PaneMode::Preview
            && !tab.sleeping && tab.session.accepts(ticket),
    )
}
/// Refresh only a changed selected file. Selection and captured metadata originate in
/// the directory actor; layout/resize/mode switches never enumerate directories.
pub(crate) fn sync(s: &mut Browser, cx: &mut Context<Browser>) {
    if active(s) { super::selected_file::sync_active(s, cx); }
    let value = settings(s).get();
    s.preview_sidebar = value.open;
    let visible = show(s);
    if !visible { s.preview_resize = None; }
    for (index, tab) in s.tabs.iter_mut().enumerate() {
        if index != s.active || !visible || tab.sleeping || tab.unavailable || tab.navigation_frame.is_some() {
            suspend(tab, cx);
        }
    }
    let tab = &mut s.tabs[s.active];
    tab.preview_mode = value.mode;
    if !visible || tab.sleeping || tab.unavailable || tab.navigation_frame.is_some() {
        s.selected_file.borrow_mut().inspector_images.clear(cx);
        return;
    }
    let entry = tab.panes.inspector_entry.clone().filter(|entry| {
        tab.primary.as_ref().is_some_and(|(_, file)| entry.file == *file)
    });
    if value.mode == preview_window::PaneMode::Information {
        if tab.panes.inspector_request.ticket().is_some() {
            super::inspector_pdf::suspend(tab, cx);
        }
        s.selected_file.borrow_mut().inspector_images.clear(cx);
        let file = entry.as_ref().filter(|entry| !entry.is_dir).map(|entry| &entry.file);
        if media_controls::MediaView::attach(&mut tab.media, file, &s.theme, cx) {
            if let Some(media) = &tab.media {
                media.update(cx, |media, cx| media.pause_for_information(cx));
            }
        }
        return;
    }
    let Some(entry) = entry else {
        suspend(tab, cx); tab.panes.inspector_request.clear();
        media_controls::MediaView::attach(&mut tab.media, None, &s.theme, cx);
        return;
    };
    if crate::folder_preview_policy::directory_information_only(entry.is_dir,entry.is_link) {
        suspend(tab, cx); tab.panes.inspector_request.clear();
        media_controls::MediaView::attach(&mut tab.media, None, &s.theme, cx);
        return;
    }
    let current = super::inspector_pdf::waiting_geometry(tab) && tab.panes.inspector_request.same_entry(&entry)
        || tab.panes.inspector_request.matches(&entry)
            && super::inspector_pdf::owner_matches(tab, &s.selected_file)
            && tab.panes.inspector_request.ticket().is_some_and(|ticket| tab.session.accepts(ticket));
    if !current {
        media_controls::MediaView::attach(
            &mut tab.media, (!entry.is_dir).then_some(&entry.file), &s.theme, cx);
        if let Some(media) = &tab.media {
            let host = cx.weak_entity();
            media.update(cx, |m, _| {
                m.set_on_track_changed(move |_, cx| {
                    let _ = host.update(cx, |_, cx| cx.notify());
                });
            });
        }
        super::inspector_pdf::request(s, entry, cx);
    }
}

fn current_document(s:&Browser)->Option<std::sync::Arc<fm_application::preview_model::markdown::Document>> {
    let tab=&s.tabs[s.active];
    if tab.preview_mode!=preview_window::PaneMode::Preview || !tab.inspector_pdf.admitted{return None;}
    let selected=s.selected_file.borrow();
    let selected=selected.current()?;
    let (_,file)=tab.primary.as_ref()?;
    if file.id.volume!=selected.selection.file.volume || file.id.object!=selected.selection.file.object
        || file.path!=selected.selection.file.path{return None;}
    match &selected.preview {
        fm_application::preview_model::Field::Ready(fm_application::preview_model::Preview::Markdown(document))=>Some(document.clone()),
        _=>None,
    }
}

fn office_section(s:&mut Browser,session:u64,document:&std::sync::Weak<fm_application::preview_model::markdown::Document>,
    command:u64,cx:&mut Context<Browser>){
    if !show(s){return;}
    let tab=&mut s.tabs[s.active];
    if tab.session.id!=session || tab.preview_mode!=preview_window::PaneMode::Preview || !tab.inspector_pdf.admitted{return;}
    let state=&mut tab.inspector_pdf;
    if state.office_pages.belongs_to(document) &&
        state.office.as_ref().is_none_or(|office|!crate::office_native::NativeOffice::showing(office,cx)) &&
        state.office_navigation.act(command,&mut state.office_pages) {
        cx.notify();
    }
}
pub(crate) fn render(
    s: &mut Browser,
    w: &mut Window,
    frame: &semantic::Frame,
    cx: &mut Context<Browser>,
) -> Option<AnyElement> {
    render_inner(s, None, w, frame, cx)
}

pub(crate) fn render_launcher(s: &mut Browser, width: f32, w: &mut Window,
    frame: &semantic::Frame, cx: &mut Context<Browser>) -> Option<AnyElement> {
    render_inner(s, Some(width), w, frame, cx)
}

fn render_inner(s: &mut Browser, launcher_width: Option<f32>, w: &mut Window,
    frame: &semantic::Frame, cx: &mut Context<Browser>) -> Option<AnyElement> {
    s.selected_file.borrow().markdown_navigation.reader.borrow_mut().active=false;
    if !show(s) {
        s.selected_file.borrow().markdown_navigation.stop_find();
        return None;
    }
    let t = s.theme.read(cx).clone();
    let metrics = chrome_ui::metrics(&t);
    let preview_width = launcher_width.unwrap_or_else(|| width(s, w, cx));
    let compact = launcher_width.is_some();
    let inset = 0.;
    let preview_body_height = s.preview_body_height.get().max(metrics.control_height * 4.);
    let preview_height_cell = s.preview_body_height.clone();
    let preview_height_owner = cx.entity().downgrade();
    let (pdf_header, pdf_search) = if s.tabs[s.active].preview_mode == preview_window::PaneMode::Preview {
        super::inspector_pdf::header_actions(s, w, frame, cx, true)
    } else { (None, None) };
    let pdf_body = super::inspector_pdf::body(s,(preview_width-2.*inset).max(0.),pdf_search,w,frame,cx);
    let image_body = super::inspector_image::body(s, frame, cx).or_else(||super::inspector_animation::body(s,(preview_width-2.*inset).max(0.),frame,cx));
    let overlay = s.menu || s.view_menu.open || s.approved_chrome.has_popup() || s.file_context.menu.is_some()
        || s.naming.is_some() || s.batch_rename.is_some() || s.lock_owners.is_some() || s.tag_selection_visible();
    let full_document=current_document(s);
    let office_entry=s.tabs[s.active].panes.inspector_entry.as_ref().filter(|entry|
        !entry.is_dir && s.tabs[s.active].preview_mode==preview_window::PaneMode::Preview
            && crate::office_native::eligible(&entry.file.path)
            && s.tabs[s.active].primary.as_ref().is_some_and(|(_,file)|entry.file==*file)
    ).cloned();
    let state=&mut s.tabs[s.active].inspector_pdf;
    let office_summary = state.office_summary.unwrap_or_else(|| office_entry.as_ref()
        .is_some_and(|entry| crate::office_native::prefers_builtin(&entry.file.path)));
    let native_requested=state.admitted && (!office_summary || (!state.loading && full_document.is_none()));
    crate::office_native::NativeOffice::attach(&mut state.office,
        office_entry.as_ref().filter(|_|native_requested).map(|entry|(&entry.file,(entry.size,entry.modified_ms))),cx);
    state.office_pages.sync(office_entry.as_ref().map_or(std::path::Path::new(""),|entry|entry.file.path.as_path()),
        full_document.as_ref());
    let office = &state.office;
    if let Some(office) = office {
        crate::office_native::NativeOffice::suspend(office, overlay, cx);
    }
    let office_anchor = office.as_ref().and_then(|view| crate::office_native::NativeOffice::floating_anchor(view, cx));
    let office_notice = office.as_ref().and_then(|view| crate::office_native::NativeOffice::status_label(view, cx))
        .or_else(||office_entry.as_ref().map(|_|fm_settings::localization::tr("preview.office.read_only").into()));
    let office_showing = office.as_ref().is_some_and(|view| crate::office_native::NativeOffice::showing(view, cx));
    let worksheet = (!office_showing).then(||state.office_pages.worksheet()).flatten();
    let sheet_reading=worksheet.is_some();
    state.worksheet.sync(worksheet);
    let slide_document=(!office_showing).then(||state.office_pages.document().cloned()).flatten();
    let slide_reading=slide_document.is_some();
    let office_switch = office_entry.as_ref().filter(|entry| full_document.is_some()
        && crate::office_native::builtin_view(&entry.file.path)).map(|_| s.view_available_control(54026,
        fm_settings::localization::tr(if office_summary { "preview.office.original_layout" } else { "preview.office.document_content" }),
        true, move |host, cx| {
            let state = &mut host.tabs[host.active].inspector_pdf;
            state.office_summary = Some(!office_summary);
            cx.notify();
        }, cx));
    let office_focus=(slide_reading||sheet_reading).then(||{
        s.tabs[s.active].inspector_pdf.office_navigation.focus.get_or_insert_with(||cx.focus_handle()).clone()
    });
    let office_body_width=(preview_width-2.*inset).max(0.);
    let sheet_body=sheet_reading.then(||{
        let office=&mut s.tabs[s.active].inspector_pdf;
        let focus=office.worksheet_focus.get_or_insert_with(||cx.focus_handle()).clone();
        office.worksheet.render(&t,office_body_width,focus)
    });
    let folder_footer=super::inspector_folder::footer(s,frame,cx);
    let tab = &s.tabs[s.active];
    let archive_catalog=if tab.preview_mode==preview_window::PaneMode::Preview && tab.inspector_pdf.admitted {
        tab.inspector_pdf.catalog.as_ref().filter(|c|c.archive)
    } else {None};
    let archive_status=archive_catalog.map(|catalog|{
        let mut status=fm_settings::localization::format(if catalog.truncated{"preview.catalog.archive_partial"}else{"preview.catalog.total"},
            &[("shown",catalog.entries.len().to_string()),("total",catalog.total.to_string())]);
        if let Some(bytes)=catalog.source_bytes{status.push_str(&format!(" · {}",crate::columns::format_size(bytes)));}
        status
    });
    let archive_label=archive_catalog.map(|catalog|format!("{}\n{}",archive_status.as_deref().unwrap_or(""),catalog.entries.iter().map(|e|e.name.as_str()).collect::<Vec<_>>().join("\n")));
    let preview_session = tab.session.id;
    let pdf_viewport = tab.inspector_pdf.viewport;
    let pdf_reading = tab.inspector_pdf.size.is_some() && !tab.unavailable && tab.navigation_frame.is_none()
        && tab.preview_mode == preview_window::PaneMode::Preview
        && tab.primary.as_ref().is_some_and(|(_, file)| tab.panes.inspector_request.entry.as_ref().is_some_and(|entry| entry.file == *file));
    let preview_mode = tab.preview_mode;
    let preview_information = tab
        .panes
        .inspector_entry
        .as_ref()
        .filter(|entry| {
            tab.primary
                .as_ref()
                .is_some_and(|(_, file)| entry.file == *file)
        })
        .map(preview_window::FileInformation::from_entry);
    let folder = tab
        .panes
        .inspector_entry
        .as_ref()
        .is_some_and(|entry| entry.is_dir);
    let preview_information_view =
        if preview_mode == preview_window::PaneMode::Information || folder {
            tab.primary.as_ref().map(|(_, file)| {
                let video = tab.media.as_ref().map(|media| media.read(cx))
                    .filter(|media| !media.audio_only()).map(|media| media.video_information());
                if compact {
                    preview_window::launcher_information_view(file, preview_information.as_ref(), &tab.preview, video, &t)
                } else {
                    preview_window::information_card_view(file, preview_information.as_ref(), &tab.preview, video, &t)
                }
            })
        } else {
            None
        };
    let preview = if preview_mode == preview_window::PaneMode::Information || folder {
        if let Some((_, file)) = &tab.primary {
            preview_window::information_text(file, preview_information.as_ref())
        } else {
            String::new()
        }
    } else {
        crate::directory_read_status::preview_text(&tab.preview)
    };
    let preview_image = if preview_mode == preview_window::PaneMode::Preview && tab.media.is_none() && !pdf_reading
    {
        tab.image.clone()
    } else {
        None
    };
    let media = if preview_mode == preview_window::PaneMode::Preview {
        tab.media.clone()
    } else {
        None
    };
    let content_only = tab.primary.as_ref().is_some_and(|(_, file)| preview_window::is_epub(&file.path) || crate::office_native::eligible(&file.path));
    let selected_mode = super::selected_file::document_mode(s, cx);
    let json = tab.primary.as_ref().is_some_and(|(_, file)| preview_window::json_reader::is_json(&file.path));
    let markdown_preferences = tab.primary.as_ref()
        .and_then(|(_, file)| preview_window::markdown_view::display_preferences(&file.path, cx));
    let wrap = markdown_preferences.map_or(compact || settings(s).get().wrap, |prefs| prefs.wrap);
    let document=(!office_showing && !sheet_reading).then(||slide_document.or_else(||full_document.clone())).flatten();
    let (markdown_images, json_available) = {
        let mut selected = s.selected_file.borrow_mut();
        selected.markdown_navigation.sync(document.as_ref());
        let json_available = tab.primary.as_ref().is_some_and(|(_, file)|
            selected.markdown_navigation.json.sync(&file.path, document.as_ref()));
        selected.inspector_images.sync(
            if selected_mode == fm_application::preview_model::markdown::Mode::Rendered && !json { document.as_ref() } else { None }, cx,
        );
        (selected.inspector_images.images.clone(), json_available)
    };
    let document_mode = if json && !json_available { fm_application::preview_model::markdown::Mode::Source } else { selected_mode };
    let json_tree = preview_mode == preview_window::PaneMode::Preview && json_available
        && document_mode == fm_application::preview_model::markdown::Mode::Rendered;
    let archive_reading = archive_catalog.is_some();
    let database_reading = preview_mode == preview_window::PaneMode::Preview
        && tab.inspector_pdf.database.is_some();
    let database_epoch = tab.inspector_pdf.catalog_revision();
    let document_scroll = if pdf_reading { tab.inspector_pdf.scroll.clone() }
        else { s.selected_file.borrow().markdown_navigation.scroll(document_mode).clone() };
    let show_preview_text = media.is_none() && preview_image.is_none() && !pdf_reading;
    let preview_has_visual = media.is_some() || preview_image.is_some();
    let single_code_block=document.as_ref().is_some_and(|d|matches!(d.blocks.as_slice(),[fm_application::preview_model::markdown::Block{kind:fm_application::preview_model::markdown::BlockKind::Code{..},..}]));
    let is_code=!json && tab.primary.as_ref().is_some_and(|(_,file)|
        preview_window::text_reader::is_standalone_code(&file.path,single_code_block));
    let binary_sample=preview_window::binary_model::is_binary(document.as_deref(),&tab.preview);
    let binary_hex=if binary_sample && !database_reading {
        preview_window::binary_model::hex_text(document.as_deref()).map(str::to_owned)
    } else {
        None
    };
    let binary_reading=binary_hex.is_some();
    let binary_status=fm_settings::localization::render(&preview_window::binary_model::sample_status(&tab.preview));
    let failed_preview=preview_mode==preview_window::PaneMode::Preview && !folder && !database_reading
        && !tab.inspector_pdf.loading
        && (preview_window::fallback_body::is_error_text(&tab.preview)
            || crate::directory_read_status::read_failure_text(&tab.preview));
    let unsupported_card=preview_mode==preview_window::PaneMode::Preview && !folder && !database_reading
        && !preview_has_visual && !pdf_reading && !archive_reading && !sheet_reading && !slide_reading
        && !office_showing && !binary_reading && !tab.inspector_pdf.loading
        && (failed_preview || binary_sample);
    let source_fallback = document.as_ref().is_some_and(|document| document.source_only());
    let text_reading=preview_mode==preview_window::PaneMode::Preview && !preview_has_visual && !pdf_reading
        && !folder && !json_tree && !database_reading && archive_catalog.is_none() && !unsupported_card
        && (binary_reading || tab.primary.as_ref().is_some_and(|(_,f)|preview_window::text_reader::supported(&f.path)))
        && (document.is_none()||is_code||source_fallback||binary_reading||document_mode==fm_application::preview_model::markdown::Mode::Source);
    let reader=s.selected_file.borrow().markdown_navigation.reader.clone();
    let reader_route_file=tab.primary.as_ref().map(|(_,f)|f.clone());
    let markdown_reading = document.is_some() && !json && !is_code && !source_fallback && !binary_sample && !database_reading
        && document_mode == fm_application::preview_model::markdown::Mode::Rendered;
    let find_available = !content_only && !database_reading && !unsupported_card
        && preview_mode == preview_window::PaneMode::Preview
        && (text_reading || markdown_reading && !office_showing);
    let find_reader = if markdown_reading { s.selected_file.borrow().markdown_navigation.rendered_reader.clone() } else { reader.clone() };
    let reader_find = find_reader.clone();
    let reader_cancel = find_reader.clone();
    let reader_navigation = find_reader.clone();

    let body_width=office_body_width;
    let markdown_width=tab.inspector_pdf.office_navigation.body_width(body_width,slide_reading);
    let document_toolbar = preview_window::markdown_view::layout::toolbar(preview_window::text_reader::find_model::toolbar_budget(markdown_width,t.gap,false), preview_window::common_header::metrics(&t).mode_font, t.gap);
    let active_media_file = media.as_ref().map(|m| m.read(cx).current_file().clone());
    let header_file = active_media_file
        .as_ref()
        .or_else(|| tab.primary.as_ref().map(|(_, file)| file));
    let header_name = header_file
        .map(|file| file.path.file_name().unwrap_or_default().to_string_lossy().into_owned())
        .unwrap_or_else(|| fm_settings::localization::tr("预览").to_owned());
    let header_hint = header_file
        .map(|file| file.path.display().to_string())
        .unwrap_or_default();
    let header_theme=t.clone();
    let search_button = find_available.then(|| preview_window::text_reader::open_button(
        find_reader.clone(), preview_window::text_reader::Binding {
            session: preview_session, file: reader_route_file.clone().unwrap(), frame: frame.clone(), parent: 63,
        }, &t, cx));
    let find_bar = if find_available { preview_window::text_reader::find_bar(&find_reader, &t) } else { None };
    let compact_popout = (compact && pdf_header.is_none() && !folder && preview_mode == preview_window::PaneMode::Preview).then(|| {
        let hint_text = fm_settings::localization::tr("独立预览").to_owned();
        let hint_t = t.clone();
        let hover_bg = ui_style::role_surface(&t, ui_style::SurfaceRole::ControlHover);
        div()
            .id("inspector-launcher-popout")
            .size(px(24.))
            .flex_none()
            .rounded(px(ui_style::CornerRadii::new(&t).row))
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_center()
            .hover(move |d| d.bg(hover_bg))
            .tooltip(move |_, cx| {
                cx.new(|_| ui_style::Hint {
                    text: hint_text.clone(),
                    theme: hint_t.clone(),
                })
                .into()
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|host, e: &ClickEvent, _, cx| {
                if !e.is_keyboard() {
                    host.preview_popup(cx);
                }
                cx.stop_propagation();
            }))
            .child(ui_style::glyph(ui_catalog::Glyph::Preview, 12.5, t.muted))
    });
    let file_actions = if pdf_header.is_none() && !compact {
        reader_route_file.clone().map(|file| inspector_header::more(s, preview_session, file, preview_mode,
            text_reading.then_some(wrap), &t, frame, cx))
    } else { None };
    let return_to_preview = (!compact && preview_mode == preview_window::PaneMode::Information)
        .then(|| inspector_header::return_to_preview(s, &t, frame, cx));
    let compact_tabs = (compact && pdf_header.is_none()).then(|| {
        let renderer = host_chrome::preview_command_renderer(s.theme.clone());
        preview_window::pane_tabs(preview_mode, &t, [54015, 54016, 54018], frame, [
            semantic::Route::Button { key: "preview-content",
                run: Rc::new(|host, cx| host.change_preview_mode(preview_window::PaneMode::Preview, cx)) },
            semantic::Route::Button { key: "preview-information",
                run: Rc::new(|host, cx| host.change_preview_mode(preview_window::PaneMode::Information, cx)) },
        ], s.preview_mode_focus.clone(), Browser::change_preview_mode, Some(&renderer), cx)
    });
    let document_format_controls = !content_only && !database_reading && !binary_sample
        && preview_mode == preview_window::PaneMode::Preview
        && document.is_some() && !is_code && !source_fallback && (!json || json_available);
    let rendered_label = fm_settings::localization::tr(if json { preview_window::json_reader::TREE_LABEL } else { "渲染" });
    let header_glyph = tab.primary.as_ref().map(|(_, file)| preview_window::common_header::file_glyph(&file.path, folder))
        .unwrap_or(ui_catalog::Glyph::Document);
    let header_chrome = preview_window::common_header::chrome_color(&t);
    let document_choices = crate::ui_style::ChoiceGroup::new(("inspector-document-mode", preview_session),
        Some(if document_mode==fm_application::preview_model::markdown::Mode::Rendered {54021} else {54022}), &t)
        .transparent_segments(preview_window::common_header::metrics(&t).mode_height * 0.5);
    let office_actions=(slide_reading||sheet_reading).then(||{
        use preview_window::office_navigation as nav;
        let document=std::sync::Arc::downgrade(full_document.as_ref().unwrap());
        let owner=cx.weak_entity();
        let mouse_doc=document.clone();
        let invoke:nav::Select=Rc::new(move|command,_,cx|{
            let _=owner.update(cx,|s,cx|office_section(s,preview_session,&mouse_doc,command,cx));
        });
        let route_doc=document.clone();
        let route:nav::Route=Rc::new(move|command|{
            let document=route_doc.clone();
            semantic::Route::Button{key:"office-section", run:Rc::new(move|s,cx|office_section(s,preview_session,&document,command,cx))}
        });
        (invoke,route,document)
    });
    let office_bar=office_actions.as_ref().map(|(invoke,route,_)|{
        let state=&s.tabs[s.active].inspector_pdf;
        state.office_navigation.toolbar(&state.office_pages,slide_reading,&t,frame,invoke,route)
    });
    let office_key_focus=office_focus.clone();
    let office_key_doc=office_actions.as_ref().map(|(_,_,doc)|doc.clone());
    let panel = inspector_panel(preview_width, &t)
                .when(compact, |d| d.mr_0().mb_0())
                // A real scoped action wins before Browser's global Ctrl+F.
                // Keep the Inspector's buttons out of the TextInput context.
                .when(find_available,|d|d.key_context("PreviewTextReader"))
                .on_action(move|_:&FindPreviewText,w,cx|{
                    if find_available && preview_window::text_reader::find_ui::native(&reader_find,
                        preview_window::text_reader::find_ui::Kind::Open,
                        fm_platform_windows::accessibility::Action::Click,None,w,cx) {cx.stop_propagation();}
                })
                .on_action(move|_:&CancelTask,w,cx|{
                    if find_available && preview_window::text_reader::find_ui::native(&reader_cancel,
                        preview_window::text_reader::find_ui::Kind::Close,
                        fm_platform_windows::accessibility::Action::Click,None,w,cx) {
                        cx.stop_propagation();
                    } else if launcher_width.is_some() {
                        // Return Escape to the launcher when there is no find UI to dismiss.
                        cx.propagate();
                    }
                })
                .on_key_down(move |event, w, cx| {
                    if find_available && event.keystroke.key == "f3" {
                        preview_window::text_reader::find_ui::host_key(&reader_navigation, event, w, cx);
                    }
                })
                .on_key_down(cx.listener(move|s,e:&KeyDownEvent,w,cx|{
                    use preview_window::office_navigation as nav;
                    let Some(doc)=&office_key_doc else{return};
                    let state=&s.tabs[s.active].inspector_pdf;
                    let key=&e.keystroke;
                    let command=if office_key_focus.as_ref().is_some_and(|focus|focus.is_focused(w)){
                        nav::Navigation::key(key,&state.office_pages)
                    }else if sheet_reading && state.worksheet_focus.as_ref().is_some_and(|f|f.is_focused(w))
                        && key.modifiers.control && !key.modifiers.alt && !key.modifiers.shift {
                        match key.key.as_str(){"pageup"=>Some(nav::PREVIOUS),"pagedown"=>Some(nav::NEXT),_=>None}
                    }else{None};
                    if let Some(command)=command{
                        office_section(s,preview_session,doc,command,cx);
                        cx.stop_propagation();
                    }
                }))
                .child(div().id("inspector-filename-header").w_full().min_w_0().flex().flex_shrink_0()
                    .items_center().min_h(px(if compact { 36. } else { 40. }))
                    .px(px(if compact { (t.gap * 1.0).max(8.) } else { (t.gap * 1.25).max(10.) }))
                    .py(px(4.))
                    .bg(ui_style::surface(&t, header_chrome))
                    .gap(px(t.gap * 0.65))
                    .border_b_1().border_color(preview_window::common_header::divider_color(&t))
                    .children(return_to_preview)
                    .when(preview_mode != preview_window::PaneMode::Information, |d| {
                        d.child(preview_window::common_header::file_badge(
                            &t,
                            &header_name,
                            folder,
                            header_glyph,
                            if compact { 20. } else { 22. },
                        ))
                    })
                    .child(semantic::element(div().id("inspector-filename").flex_1().min_w_0().overflow_hidden()
                        .font_weight(FontWeight::SEMIBOLD)
                        .tooltip(move|_,cx|cx.new(|_|ui_style::Hint{text:header_hint.clone(),theme:header_theme.clone()}).into())
                        .child(crate::ui_elided_label::label(header_name.clone(),t.details_font_size,crate::ui_elided_label::Elide::Middle)),
                        54029,1,fm_platform_windows::accessibility::Role::Label,header_name,None,None,&frame))
                    .children(compact_tabs)
                    .children(compact_popout)
                    .children(pdf_header)
                    .children(search_button)
                    .children(file_actions)
                )
                .when(document_format_controls, |d| d.child(div().id("inspector-document-toolbar")
                    .w_full().min_w_0().flex().items_center().justify_end().flex_shrink_0()
                    .px(px((t.gap * 1.25).max(10.))).py(px(5.))
                    .border_b_1().border_color(preview_window::common_header::divider_color(&t))
                    .bg(ui_style::surface(&t, header_chrome))
                    .child(preview_window::common_header::segmented_track(&t)
                        .child(document_choices.finish(div().flex().items_center().flex_shrink_0()
                            .child(document_choices.item(54021,s.view_document_mode_choice(54021,rendered_label,document_mode==fm_application::preview_model::markdown::Mode::Rendered,document_toolbar.font,
                                |s,cx|super::selected_file::set_document_mode(s,fm_application::preview_model::markdown::Mode::Rendered,cx),cx)))
                            .child(document_choices.item(54022,s.view_document_mode_choice(54022,fm_settings::localization::tr("\u{6e90}\u{7801}"),document_mode==fm_application::preview_model::markdown::Mode::Source,document_toolbar.font,
                                |s,cx|super::selected_file::set_document_mode(s,fm_application::preview_model::markdown::Mode::Source,cx),cx))))))))
                .children(find_bar)
                .children(office_notice.map(|text| crate::office_native::notice(&t, text, office_switch.map(IntoElement::into_any_element))))
                .children(office_bar)
                .child(div().relative().w_full().min_h_0().min_w_0().flex_1().flex().flex_col().overflow_hidden()
                  .child(pdf_body.or(image_body).unwrap_or_else(||{
                    let fill_height = markdown_reading || text_reading || sheet_reading || json_tree
                        || archive_reading || database_reading || media.is_some() || preview_image.is_some();
                    let db_owner = cx.weak_entity();
                    let media_source_version = preview_information
                        .as_ref()
                        .and_then(|info| info.size.map(|size| (size, info.modified_ms)));
                    let copy_path_button = |id_suffix: usize, compact_btn: bool| -> Option<AnyElement> {
                        let path = reader_route_file.as_ref()?.path.display().to_string();
                        let tr = fm_settings::localization::tr;
                        let label = tr("preview.unavailable.copy_path");
                        let face = ui_style::button::Face::new(&t, ui_style::button::Tone::Neutral, true);
                        let path_mouse = path.clone();
                        let path_key = path;
                        let btn = face
                            .feedback(
                                div()
                                    .id(("inspector-copy-path", id_suffix))
                                    .h(px(if compact_btn { 26. } else { 32. }))
                                    .px(px(if compact_btn { 10. } else { (t.gap * 1.5).max(12.) }))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .gap(px(5.))
                                    .cursor_pointer()
                                    .font(ui_style::font(&t))
                                    .rounded(px(ui_style::CornerRadii::new(&t).control))
                                    .border_1()
                                    .border_color(rgb(face.border))
                                    .text_size(px(if compact_btn { (t.details_font_size - 0.5).max(11.5) } else { t.details_font_size }))
                                    .text_color(rgb(face.ink))
                                    .bg(rgb(face.fill)),
                            )
                            .child(ui_style::glyph(ui_catalog::Glyph::Copy, if compact_btn { 12. } else { 14. }, face.ink))
                            .child(label)
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(move |event: &ClickEvent, _, cx| {
                                if !event.is_keyboard() {
                                    cx.write_to_clipboard(ClipboardItem::new_string(path_mouse.clone()));
                                }
                                cx.stop_propagation();
                            })
                            .on_key_down(move |e: &KeyDownEvent, _, cx| {
                                if !e.is_held
                                    && !e.keystroke.modifiers.modified()
                                    && matches!(e.keystroke.key.as_str(), "enter" | "space")
                                {
                                    cx.write_to_clipboard(ClipboardItem::new_string(path_key.clone()));
                                    cx.stop_propagation();
                                }
                            });
                        Some(btn.into_any_element())
                    };
                    let body=div()
                        .id("preview-body-scroll")
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .w_full()
                        .overflow_scroll()
                        .when(fill_height, |d| d.overflow_hidden().flex().flex_col())
                        .when(!fill_height, |d| d.track_scroll(&document_scroll))
                        .child(canvas(
                            move |b, w, cx| {
                                let height = f32::from(b.size.height);
                                let viewport = fm_application::preview_model::pdf::Viewport::new(
                                    f32::from(b.size.width), height, w.scale_factor());
                                let height_changed = (height - preview_height_cell.get()).abs() > 0.5;
                                if !office_showing && (pdf_viewport != Some(viewport) || height_changed) {
                                    preview_height_cell.set(height);
                                    cx.defer(move |cx| { let _ = preview_height_owner.update(cx, |s, cx| {
                                        super::inspector_pdf::measured(s, preview_session, viewport, cx);
                                        if height_changed { cx.notify(); }
                                    }); });
                                }
                            }, |_, _, _, _| {},
                        ).absolute().size_full())
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .w_full()
                                .min_w_0()
                                .when(fill_height, |d| d.flex_1().h_full().min_h_0())
                                .when(!fill_height, |d| d.gap(px(t.gap)))
                                .when_some(media, |d, media| {
                                    media.update(cx, |m, cx| m.observe_source_version(media_source_version, cx));
                                    d.child(media_controls::MediaView::element_in_inspector(
                                        &media, &frame, body_width, preview_body_height, cx,
                                    ))
                                })
                                .when_some(preview_image, |d, image| {
                                    d.child(
                                        div()
                                            .w_full()
                                            .flex_1()
                                            .min_w_0()
                                            .min_h_0()
                                            .p(px(t.gap))
                                            .bg(rgb(t.canvas))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(
                                                img(image)
                                                    .size_full()
                                                    .rounded(px(t.radius))
                                                    .object_fit(ObjectFit::Contain),
                                            ),
                                    )
                                })
                                .when(!office_showing && show_preview_text, |d| d.child(semantic::element(
                                    preview_information_view.unwrap_or_else(|| {
                                        if let Some(db) = tab.inspector_pdf.database.as_ref().filter(|_| database_reading) {
                                            let select_owner = db_owner.clone();
                                            let on_select: Rc<dyn Fn(usize, &mut App)> = Rc::new(move |i, cx| {
                                                let _ = select_owner.update(cx, |s, cx| {
                                                    super::inspector_pdf::read_database_table(s, preview_session, database_epoch, i, cx);
                                                });
                                            });
                                            db.render_view(body_width, &t, frame, on_select, |i| {
                                                semantic::Route::Button {
                                                    key: "inspector-db-table",
                                                    run: Rc::new(move |s, cx| {
                                                        super::inspector_pdf::read_database_table(s, preview_session, database_epoch, i, cx);
                                                    }),
                                                }
                                            })
                                        } else if let Some(catalog)=archive_catalog {
                                            tab.inspector_pdf.archive_tree.render(
                                                catalog, tab.inspector_pdf.catalog_revision(), body_width, &t, cx,
                                            )
                                        } else if let Some(hex)=&binary_hex {
                                            let tr = fm_settings::localization::tr;
                                            let banner = div()
                                                .w_full()
                                                .min_w_0()
                                                .flex_none()
                                                .px(px((t.gap * 1.1).max(10.)))
                                                .py(px(10.))
                                                .border_b_1()
                                                .border_color(preview_window::common_header::divider_color(&t))
                                                .bg(ui_style::surface(&t, t.raised))
                                                .flex()
                                                .flex_col()
                                                .gap(px(6.))
                                                .child(
                                                    div()
                                                        .w_full()
                                                        .min_w_0()
                                                        .whitespace_normal()
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_size(px(t.details_font_size))
                                                        .text_color(rgb(t.text))
                                                        .child(tr("preview.unavailable.unsupported")),
                                                )
                                                .child(semantic::element(
                                                    div()
                                                        .w_full()
                                                        .min_w_0()
                                                        .whitespace_normal()
                                                        .text_size(px((t.details_font_size - 0.5).max(11.5)))
                                                        .text_color(rgb(t.muted))
                                                        .child(binary_status.clone()),
                                                    54024,
                                                    63,
                                                    fm_platform_windows::accessibility::Role::Label,
                                                    binary_status.clone(),
                                                    None,
                                                    None,
                                                    &frame,
                                                ))
                                                .children(copy_path_button(1, true).map(|btn| {
                                                    div().w_full().min_w_0().pt(px(2.)).flex().items_center().child(btn)
                                                }));
                                            div().size_full().min_h_0().min_w_0().flex().flex_col()
                                                .child(banner)
                                                .child(semantic::element(preview_window::text_reader::render(preview_window::binary_model::display_hex(hex),&[],&t,wrap,&reader,w,cx,preview_window::text_reader::Binding{session:preview_session,file:reader_route_file.clone().unwrap(),frame:frame.clone(),parent:63}),
                                                    134,63,fm_platform_windows::accessibility::Role::Label,hex.clone(),None,None,&frame))
                                        } else if let Some(body)=sheet_body {body}
                                        else if json_tree {
                                            s.selected_file.borrow().markdown_navigation.json.render(
                                                &t, &frame, 63, preview_session, reader_route_file.as_ref().unwrap(), cx,
                                            )
                                        } else if unsupported_card {
                                            let tr = fm_settings::localization::tr;
                                            let title = tr(if crate::directory_read_status::read_failure_text(&tab.preview) {
                                                "无法访问"
                                            } else if binary_sample {
                                                "preview.unavailable.unsupported"
                                            } else {
                                                "preview.unavailable.title"
                                            });
                                            let detail = (!failed_preview && !preview.is_empty()).then_some(preview.as_str());
                                            preview_window::catalog_body::unavailable_body(
                                                title,
                                                detail,
                                                copy_path_button(2, false).into_iter().collect(),
                                                &t,
                                            )
                                        }
                                        else if let Some(document) = &document { preview_window::markdown_view::render_with_options(document,document_mode,&t,&markdown_images,&s.selected_file.borrow().markdown_navigation,wrap,is_code,markdown_width,w,cx,&frame,63,preview_session,reader_route_file.as_ref().unwrap()) }
                                        else if text_reading {
                                             let binding = preview_window::text_reader::Binding { session: preview_session,
                                                 file: reader_route_file.clone().unwrap(), frame: frame.clone(), parent: 63 };
                                             preview_window::text_reader::render(&preview, &[], &t, wrap, &reader, w, cx, binding)
                                         }
                                        else { preview_window::preview_text(&preview, preview_has_visual, &t) }
                                    }),
                                    63,
                                    1,
                                    fm_platform_windows::accessibility::Role::Label,
                                    archive_label.clone().unwrap_or_else(||preview_window::preview_label(
                                        &preview,
                                        preview_has_visual,
                                    )),
                                    None,
                                    None,
                                    &frame,
                                ))),
                        ).into_any_element();
                    if let Some(((action,route,_),focus))=office_actions.as_ref().zip(office_focus) {
                        let state=&s.tabs[s.active].inspector_pdf;
                        state.office_navigation.with_body(&state.office_pages,body_width,slide_reading,
                            body,&t,frame,action.clone(),route.clone(),focus)
                    }else{body}
                  })).children(office_anchor))
                .when_some(folder_footer,|d,footer|d.child(footer))
                .when_some(archive_status,|d,status|d.child(semantic::element(
                    preview_window::catalog_body::status_bar(&status,&t),54025,63,
                    fm_platform_windows::accessibility::Role::Label,status,None,None,&frame)))
                .when(text_reading&&!wrap,|d|{
                    let generation=reader.borrow().generation;let owner=cx.entity().downgrade();let id=preview_window::text_reader::NODE_BASE+generation;
                    let focus=s.semantic_focus(id,cx);
                    d.child(preview_window::text_reader::rail(reader.clone(),id,semantic::Route::TextScroll{session:preview_session,file:reader_route_file.clone().unwrap(),generation,state:reader.clone()},focus,&frame,&t,
                        Rc::new(move|cx|{let _=owner.update(cx,|_,cx|cx.notify());})))
                });
    Some(if launcher_width.is_some() {
        panel.into_any_element()
    } else {
        with_width_divider(s, w, frame, &t, preview_width, panel, cx)
    })
}

fn inspector_panel(width: f32, theme: &ThemeSnapshot) -> Stateful<Div> {
    div().id("preview")
        .w(px(width)).h_full().flex_shrink_0().min_w_0().min_h_0()
        .mr(px(theme.gap)).mb(px(theme.gap))
        .rounded(px(ui_style::CornerRadii::new(theme).surface))
        .overflow_hidden()
        .border_1().border_color(rgb(theme.border))
        .bg(ui_style::surface(theme, theme.panel))
        .flex().flex_col().gap(px(0.))
}

fn with_width_divider(s: &Browser, w: &Window, frame: &semantic::Frame, theme: &ThemeSnapshot,
    preview_width: f32, panel: impl IntoElement, cx: &mut Context<Browser>) -> AnyElement {
    let focus = s.semantic_focus(54019, cx);
    let mouse_focus = focus.clone();
    let session = s.tabs[s.active].session.id;
    let budget = width_budget(s, w, cx);
    let splitter = crate::sidebar::splitter::hit(s, 54019, true, s.preview_resize.is_some(), false, theme, cx)
        .id("preview-width-divider").w(px(inspector_geometry::HIT_WIDTH)).h_full()
        .flex_shrink_0().cursor(CursorStyle::ResizeLeftRight)
        .track_focus(&focus)
        .on_mouse_down(MouseButton::Left, cx.listener(move |s, e: &MouseDownEvent, w, cx| {
            if e.click_count == 2 && !e.modifiers.modified() {
                let state = settings(s);
                let mut value = state.get();
                value.width_ratio = None;
                state.set(value);
                s.preview_resize = None;
                w.focus(&mouse_focus);
                cx.notify();
                cx.stop_propagation();
                return;
            }
            s.preview_resize = Some(Resize {
                origin: e.position.x,
                displayed_width: preview_width,
                original_ratio: settings(s).get().width_ratio,
            });
            w.focus(&mouse_focus);
            cx.stop_propagation();
        }))
        .on_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
            let delta = match e.keystroke.key.as_str() { "left" => 20., "right" => -20., _ => return };
            let displayed = width(s, w, cx);
            if set_width(s, displayed + delta, w, cx) {
                cx.notify();
            }
            cx.stop_propagation();
        }));
    let divider = semantic::element(splitter, 54019, 1, fm_platform_windows::accessibility::Role::Slider,
        fm_settings::localization::tr("调整预览宽度"), Some(semantic::Route::InspectorWidth { session }),
        Some(focus), frame)
        .focus_outline(false)
        .numeric(preview_width as f64, budget.min as f64, budget.max as f64);
    div().flex().h_full().flex_shrink_0().child(divider).child(panel).into_any_element()
}

pub(crate) fn set_accessible_width(s: &mut Browser, session: u64, value: f64, w: &Window, cx: &mut Context<Browser>) {
    if show(s) && s.tabs[s.active].session.id == session && value.is_finite() && set_width(s, value as f32, w, cx) {
        s.accessibility_epoch = s.accessibility_epoch.wrapping_add(1);
        cx.notify();
    }
}
