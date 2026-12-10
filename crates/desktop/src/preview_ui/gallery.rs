use super::*;
use crate::{ui_catalog::Glyph, ui_style};
use fm_settings::localization::{format, tr};
pub(super) const ITEM_BASE: u64 = 368_000;
pub(super) const SUMMARY_NODE: u64 = ITEM_BASE - 1;

pub(super) struct Gallery {
    pub primary: Option<LocatedFile>,
    pub count: usize,
    pub files: Vec<LocatedFile>,
    active: Option<usize>,
    pub(super) pictures: Vec<Option<Arc<RenderImage>>>,
    pub(super) focus: Vec<FocusHandle>,
    cancel: Cancel,
}

impl Gallery {
    pub fn new(primary: Option<LocatedFile>, count: usize, files: Vec<LocatedFile>,
        cx: &mut Context<PreviewWindow>) -> Self {
        let focus = files.iter().map(|_| cx.focus_handle()).collect();
        let pictures = vec![None; files.len()];
        Self { primary, count, files, active: None, pictures, focus, cancel: Cancel::default() }
    }

    pub fn neighbor(&self, forward: bool) -> Option<usize> {
        match (self.active, forward) {
            (Some(i), true) if i + 1 < self.files.len() => Some(i + 1),
            (Some(i), false) => i.checked_sub(1),
            (None, true) if !self.files.is_empty() => Some(0),
            _ => None,
        }
    }

    pub fn position(&self) -> Option<(usize, usize)> {
        self.active.map(|i| (i + 1, self.files.len()))
    }
}

impl Drop for Gallery {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl PreviewWindow {
    pub(super) fn open_gallery_file(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(gallery) = &mut self.gallery else { return };
        let Some(file) = gallery.files.get(index).cloned() else { return };
        gallery.active = Some(index);
        self.steady_navigation = true;
        if self.aggregate { self.mode = PaneMode::Preview; }
        self.capture(file, cx);
    }

    pub(super) fn return_to_gallery(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.invalidate(String::new(), cx);
        let Some(gallery) = &mut self.gallery else { return };
        let previous = gallery.active.take();
        let focus = previous.and_then(|i| gallery.focus.get(i)).cloned();
        self.aggregate = true;
        self.mode = PaneMode::Preview;
        self.resume_gallery_thumbnails(cx);
        if let Some(focus) = focus {
            w.defer(cx, move |w, _| w.focus(&focus));
        } else {
            w.focus(&self.focus);
        }
        cx.notify();
    }

    pub(super) fn suspend_gallery_thumbnails(&self) {
        if let Some(gallery) = &self.gallery { gallery.cancel.cancel(); }
    }

    pub(super) fn resume_gallery_thumbnails(&mut self, cx: &mut Context<Self>) {
        let Some(gallery) = &mut self.gallery else { return; };
        if gallery.cancel.is_cancelled() {
            gallery.cancel = Cancel::default();
            self.load_gallery_thumbnails(cx);
        }
    }

    pub(super) fn load_gallery_thumbnails(&self, cx: &mut Context<Self>) {
        let Some(gallery) = &self.gallery else { return };
        let files = gallery.files.iter().enumerate()
            .filter(|(index, _)| gallery.pictures[*index].is_none())
            .map(|(index, file)| (index, file.clone())).collect::<Vec<_>>();
        let cancel = gallery.cancel.clone();
        let executor = cx.background_executor().clone();
        cx.spawn(async move |preview, cx| {
            for (index, file) in files {
                if cancel.is_cancelled() { break; }
                if !fm_preview::thumbnails::is_image(&file.path) { continue; }
                let current = cancel.clone();
                let image = executor.spawn(async move {
                    let entry = fm_platform_windows::resolve(&file, &current).ok()?;
                    if entry.is_dir || entry.is_link || entry.size > 8 * 1024 * 1024 { return None; }
                    fm_preview::thumbnails::read(&file, 96, &current).ok()
                }).await;
                if cancel.is_cancelled() { break; }
                let Some(image) = image else { continue };
                if preview.update(cx, |view, cx| {
                    if view.mode != PaneMode::Preview || cancel.is_cancelled() { return; }
                    if let Some(slot) = view.gallery.as_mut().and_then(|g| g.pictures.get_mut(index)) {
                        *slot = Some(render_image(image));
                        cx.notify();
                    }
                }).is_err() { break; }
            }
        }).detach();
    }

    pub(super) fn gallery_grid(&self, theme: &ThemeSnapshot, frame: &semantic::Frame, cx: &mut Context<Self>) -> Div {
        let Some(gallery) = &self.gallery else { return div() };
        let metrics = ui_style::Metrics::new(theme);
        let summary = format("preview.gallery.summary", &[
            ("shown", gallery.files.len().to_string()), ("total", gallery.count.to_string()),
        ]);
        body_style::workspace(theme).w_full().min_w_0().flex().flex_col()
            .gap(px((theme.gap * 1.25).max(10.))).p(px(body_style::inset(theme)))
            .child(semantic::element(div().text_size(px(theme.details_font_size)).text_color(rgb(theme.muted)).child(summary.clone()),
                SUMMARY_NODE, 1, fm_platform_windows::accessibility::Role::Label, summary, None, None, frame))
            .child(div().w_full().flex().flex_wrap().gap(px((theme.gap * 1.15).max(10.)))
                .children(gallery.files.iter().enumerate().map(|(index, file)| {
                    let focus = &gallery.focus[index];
                    let keyboard = focus.clone();
                    let surface = ui_style::command_hover_surface(theme, false);
                    let accent = theme.accent;
                    let name = file.path.file_name().unwrap_or(file.path.as_os_str()).to_string_lossy().into_owned();
                    let visual = match gallery.pictures[index].clone() {
                        Some(image) => img(image).size_full().object_fit(ObjectFit::Contain).rounded(px(4.)).into_any_element(),
                        None => crate::ui_icons::file_icon(&name, false, 32.).into_any_element(),
                    };
                    let tile = body_style::paper(div(), theme, theme.raised)
                        .id(("preview-gallery-file", index)).w(px(134.)).max_w_full().min_w_0()
                        .flex().flex_col().items_center().gap(px(theme.gap * 0.65)).p(px(theme.gap))
                        .cursor_pointer()
                        .hover(move |d| d.bg(surface).border_color(rgb(accent)))
                        .focus(move |d| d.border_color(rgb(accent)))
                        .track_focus(focus).tab_stop(true)
                        .on_click(cx.listener(move |s, e: &ClickEvent, _, cx| {
                            if !e.is_keyboard() { s.open_gallery_file(index, cx); }
                        }))
                        .on_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
                            if keyboard.is_focused(w) && !e.is_held && !e.keystroke.modifiers.modified()
                                && matches!(e.keystroke.key.as_str(), "enter" | "space") {
                                s.open_gallery_file(index, cx);
                                w.focus(&s.focus);
                                cx.stop_propagation();
                            }
                        }))
                        .child(div().w_full().h(px(84.)).rounded(px(metrics.row_radius))
                            .bg(rgb(theme.canvas)).flex().items_center().justify_center().p(px(4.)).child(visual))
                        .child(div().w_full().text_center().text_size(px(theme.details_font_size))
                            .child(crate::ui_elided_label::label(name.clone(), theme.details_font_size, crate::ui_elided_label::Elide::Middle)));
                    semantic::element(tile, ITEM_BASE + index as u64, 1, fm_platform_windows::accessibility::Role::Button,
                        name, Some(semantic::Route::Preview), Some(focus.clone()), frame)
                })))
    }

    pub(super) fn gallery_return_button(&self, theme: &ThemeSnapshot, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.gallery.as_ref()?.position()?;
        let face = ui_style::button::Face::new(theme, ui_style::button::Tone::Quiet, true);
        Some(face.feedback(div().id("preview-gallery-return").h(px(28.)).flex().items_center().gap(px(5.))
            .px(px(9.)).rounded_full())
            .text_size(px(theme.details_font_size)).text_color(rgb(face.ink))
            .on_click(cx.listener(|s, _, w, cx| s.return_to_gallery(w, cx)))
            .child(ui_style::glyph(Glyph::Back, 13., theme.accent))
            .child(tr("preview.gallery.return")).into_any_element())
    }
}
