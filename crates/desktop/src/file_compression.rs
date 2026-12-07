//! Copy-only compression for the file menu, inspector and quick preview.
mod batch;
mod codec;
mod view;

use crate::{input, operation_dialog as dialog, ui_catalog::Glyph, ui_style};
use batch::{Destination, FileResult, Kind, Source};
use codec::{ImageSettings, MAX_EDGE, PdfProfile, PngEffort, Settings};
use fm_contracts::{Cancel, LocatedFile, ThemeSnapshot};
use fm_settings::localization::{format, tr};
use gpui::{prelude::*, *};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

gpui::actions!(
    file_compression,
    [
        DismissCompression,
        NextCompressionField,
        PreviousCompressionField
    ]
);
const KEY_CONTEXT: &str = "FileCompression";

pub(crate) fn bindings() -> [KeyBinding; 3] {
    [
        KeyBinding::new("escape", DismissCompression, Some(KEY_CONTEXT)),
        KeyBinding::new("tab", NextCompressionField, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-tab", PreviousCompressionField, Some(KEY_CONTEXT)),
    ]
}

static WORKING: AtomicBool = AtomicBool::new(false);
static DIALOG_OWNER: AtomicU64 = AtomicU64::new(0);

struct Permit;

impl Permit {
    fn acquire() -> Option<Self> {
        WORKING
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| Self)
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        DIALOG_OWNER.store(0, Ordering::Release);
        WORKING.store(false, Ordering::Release);
    }
}

pub(crate) fn supported(path: &Path) -> bool {
    Kind::detect(path).is_some()
}

pub(crate) fn dialog_active(window: &Window) -> bool {
    DIALOG_OWNER.load(Ordering::Acquire) == window.window_handle().window_id().as_u64() + 1
}

pub(crate) fn start(
    path: PathBuf,
    theme: Entity<ThemeSnapshot>,
    window: &mut Window,
    cx: &mut App,
) {
    present(vec![Source::new(path)], theme, window, cx);
}

pub(crate) fn start_batch(
    files: Vec<LocatedFile>,
    theme: Entity<ThemeSnapshot>,
    window: &mut Window,
    cx: &mut App,
) {
    present(
        files.into_iter().map(Source::from).collect(),
        theme,
        window,
        cx,
    );
}

fn present(sources: Vec<Source>, theme: Entity<ThemeSnapshot>, window: &mut Window, cx: &mut App) {
    if !sources.iter().any(|source| source.kind.is_some()) {
        return;
    }
    let Some(permit) = Permit::acquire() else {
        return;
    };
    let view = cx.new(|cx| CompressionView::new(sources, theme, Arc::new(permit), cx));
    if window.present_prompt(view, cx) {
        DIALOG_OWNER.store(
            window.window_handle().window_id().as_u64() + 1,
            Ordering::Release,
        );
    }
}

enum Phase {
    Editing,
    Working { done: usize, total: usize },
    Finished,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PdfMode {
    Preserve,
    Profile(PdfProfile),
    Custom,
}

struct ImageFields {
    quality: Entity<input::Input>,
    edge: Entity<input::Input>,
}

impl ImageFields {
    fn read(&self, cx: &App) -> Option<ImageSettings> {
        let quality = self
            .quality
            .read(cx)
            .buffer
            .text
            .trim()
            .parse::<u8>()
            .ok()
            .filter(|value| (1..=100).contains(value))?;
        let text = self.edge.read(cx).buffer.text.trim();
        let edge = if text.is_empty() {
            None
        } else {
            let value = text
                .parse::<u32>()
                .ok()
                .filter(|value| *value <= MAX_EDGE)?;
            (value != 0).then_some(value)
        };
        Some(ImageSettings { quality, edge })
    }
}

struct CompressionView {
    sources: Arc<[Source]>,
    sizes: Vec<Option<u64>>,
    results: Vec<FileResult>,
    selected: usize,
    pdf_mode: PdfMode,
    png_effort: PngEffort,
    jpeg: ImageFields,
    pdf: ImageFields,
    webp: ImageFields,
    last_pdf: Option<Settings>,
    last_jpeg: Option<Settings>,
    last_webp: Option<Settings>,
    mode_open: bool,
    mode_selection: usize,
    mode_anchor: std::rc::Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    theme: Entity<ThemeSnapshot>,
    destination: Entity<input::Input>,
    destination_error: bool,
    choosing_directory: bool,
    phase: Phase,
    cancel: Cancel,
    preview_delay: Option<Task<()>>,
    preview_ready: bool,
    preview_row: Option<usize>,
    queued_save: Option<Destination>,
    permit: Arc<Permit>,
    focus: FocusHandle,
    files_focus: FocusHandle,
    list_scroll: UniformListScrollHandle,
    mode_focus: FocusHandle,
    directory_focus: FocusHandle,
    secondary_focus: FocusHandle,
    copy_focus: FocusHandle,
    primary_focus: FocusHandle,
    focus_pending: bool,
}

impl Drop for CompressionView {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl EventEmitter<PromptResponse> for CompressionView {}

impl Focusable for CompressionView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl CompressionView {
    fn new(
        mut sources: Vec<Source>,
        theme: Entity<ThemeSnapshot>,
        permit: Arc<Permit>,
        cx: &mut Context<Self>,
    ) -> Self {
        sources.sort_by_key(|source| source.kind.is_none());
        let count = sources.len();
        let sources: Arc<[Source]> = sources.into();
        let mut field = |placeholder, value: String| {
            cx.new(|cx| {
                let mut field = input::Input::new(placeholder, theme.clone(), cx);
                let end = value.len();
                field.buffer.text = value;
                field.buffer.selection = end..end;
                field.buffer.anchor = end;
                field
            })
        };
        let destination = if count == 1 {
            let path = &sources[0].path;
            let extension = sources[0].kind.unwrap().default_extension();
            field(
                tr("compression.destination"),
                path.with_file_name(batch::copy_name(path, 1, extension))
                    .to_string_lossy()
                    .into_owned(),
            )
        } else {
            field(tr("compression.same_folder"), String::new())
        };
        let mut images = |quality: &'static str, edge: &str| ImageFields {
            quality: field(quality, quality.into()),
            edge: field(tr("compression.original_resolution"), edge.into()),
        };
        let jpeg = images("84", "");
        let pdf = images("82", "2400");
        let webp = images("80", "");
        for (kind, fields) in [(Kind::Jpeg, &jpeg), (Kind::Pdf, &pdf), (Kind::Webp, &webp)] {
            for field in [&fields.quality, &fields.edge] {
                cx.observe(field, move |view, _, cx| view.edited(kind, cx))
                    .detach();
            }
        }
        cx.subscribe(&destination, |view, _, _: &input::Submitted, cx| {
            view.submit(cx)
        })
        .detach();
        cx.observe(&theme, |_, _, cx| cx.notify()).detach();
        let stat_paths = sources.clone();
        let stat = cx.background_executor().spawn(async move {
            stat_paths
                .iter()
                .map(|source| {
                    std::fs::metadata(&source.path)
                        .ok()
                        .filter(|entry| entry.is_file())
                        .map(|entry| entry.len())
                })
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |view, cx| {
            let sizes = stat.await;
            let _ = view.update(cx, |view, cx| {
                for (cached, size) in view.sizes.iter_mut().zip(sizes) {
                    *cached = cached.or(size);
                }
                cx.notify();
            });
        })
        .detach();
        let results = sources
            .iter()
            .map(|source| {
                if source.kind.is_some() {
                    FileResult::Pending
                } else {
                    FileResult::Unsupported
                }
            })
            .collect();
        let selected = sources
            .iter()
            .position(|source| source.kind.is_some())
            .unwrap_or(0);
        let mut view = Self {
            sources,
            sizes: vec![None; count],
            results,
            selected,
            pdf_mode: PdfMode::Profile(PdfProfile::Balanced),
            png_effort: PngEffort::Balanced,
            jpeg,
            pdf,
            webp,
            last_pdf: None,
            last_jpeg: None,
            last_webp: None,
            mode_open: false,
            mode_selection: 0,
            mode_anchor: Default::default(),
            theme,
            destination,
            destination_error: false,
            choosing_directory: false,
            phase: Phase::Editing,
            cancel: Cancel::default(),
            preview_delay: None,
            preview_ready: false,
            preview_row: None,
            queued_save: None,
            permit,
            focus: cx.focus_handle(),
            files_focus: cx.focus_handle(),
            list_scroll: UniformListScrollHandle::new(),
            mode_focus: cx.focus_handle(),
            directory_focus: cx.focus_handle(),
            secondary_focus: cx.focus_handle(),
            copy_focus: cx.focus_handle(),
            primary_focus: cx.focus_handle(),
            focus_pending: false,
        };
        view.last_pdf = view.settings(Kind::Pdf, cx);
        view.last_jpeg = view.settings(Kind::Jpeg, cx);
        view.last_webp = view.settings(Kind::Webp, cx);
        view.schedule_preview(cx);
        view
    }

    fn settings(&self, kind: Kind, cx: &App) -> Option<Settings> {
        match kind {
            Kind::Pdf => match self.pdf_mode {
                PdfMode::Preserve => Some(Settings::Pdf(None)),
                PdfMode::Profile(profile) => Some(Settings::PdfPreset(profile)),
                PdfMode::Custom => Some(Settings::Pdf(Some(self.pdf.read(cx)?))),
            },
            Kind::Png => Some(Settings::Png(self.png_effort)),
            Kind::Jpeg => Some(Settings::Jpeg(self.jpeg.read(cx)?)),
            Kind::Webp => Some(Settings::Webp(self.webp.read(cx)?)),
        }
    }

    fn invalidate(&mut self, kind: Kind, cx: &mut Context<Self>) {
        for (index, (source, result)) in self.sources.iter().zip(&mut self.results).enumerate() {
            if source.kind == Some(kind) && !matches!(result, FileResult::Saved { .. }) {
                *result = FileResult::Pending;
                if self.preview_row == Some(index) {
                    self.cancel.cancel();
                }
            }
        }
        self.schedule_preview(cx);
    }

    fn edited(&mut self, kind: Kind, cx: &mut Context<Self>) {
        if !matches!(self.phase, Phase::Editing) {
            return;
        }
        let current = self.settings(kind, cx);
        let previous = match kind {
            Kind::Jpeg => &mut self.last_jpeg,
            Kind::Pdf => &mut self.last_pdf,
            Kind::Webp => &mut self.last_webp,
            _ => return,
        };
        if current != *previous {
            *previous = current;
            self.invalidate(kind, cx);
            cx.notify();
        }
    }

    fn can_save(&self, cx: &App) -> bool {
        matches!(self.phase, Phase::Editing)
            && !self.choosing_directory
            && self
                .sources
                .iter()
                .zip(&self.results)
                .filter(|(_, result)| !matches!(result, FileResult::Saved { .. }))
                .filter_map(|(source, _)| source.kind)
                .all(|kind| self.settings(kind, cx).is_some())
            && self
                .results
                .iter()
                .any(|result| matches!(result, FileResult::Pending | FileResult::Preview(_)))
    }

    fn schedule_preview(&mut self, cx: &mut Context<Self>) {
        self.preview_ready = false;
        self.preview_delay = Some(cx.spawn(async move |view, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            let _ = view.update(cx, |view, cx| {
                view.preview_ready = true;
                view.preview_next(cx);
            });
        }));
    }

    fn preview_next(&mut self, cx: &mut Context<Self>) {
        if self.preview_row.is_some()
            || !self.preview_ready
            || !matches!(self.phase, Phase::Editing)
        {
            return;
        }
        let next = std::iter::once(self.selected)
            .chain(0..self.sources.len())
            .find_map(|i| {
                if !matches!(self.results[i], FileResult::Pending) {
                    return None;
                }
                Some((i, self.settings(self.sources[i].kind?, cx)?))
            });
        let Some((index, settings)) = next else {
            return;
        };
        self.preview_row = Some(index);
        self.cancel = Cancel::default();
        let token = self.cancel.clone();
        let source = self.sources[index].clone();
        let permit = self.permit.clone();
        cx.spawn(async move |view, cx| {
            let cancel = token.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let _permit = permit;
                    FileResult::Pending.process(&source, settings, None, &token)
                })
                .await;
            let _ = view.update(cx, |view, cx| {
                view.preview_row = None;
                if !cancel.is_cancelled() {
                    view.set_result(index, result);
                }
                if let Some(destination) = view.queued_save.take() {
                    view.save(destination, cx);
                } else {
                    view.preview_next(cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn set_result(&mut self, index: usize, result: FileResult) {
        if let Some((size, _)) = result.sizes() {
            self.sizes[index] = Some(size);
        }
        self.results[index] = result;
    }

    fn set_destination(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.destination.update(cx, |input, cx| {
            input.buffer.text = path.to_string_lossy().into_owned();
            let end = input.buffer.text.len();
            input.buffer.selection = end..end;
            input.buffer.anchor = end;
            cx.notify();
        });
        self.destination_error = false;
    }

    fn destination_path(&self, cx: &App) -> PathBuf {
        PathBuf::from(
            self.destination
                .read(cx)
                .buffer
                .text
                .trim()
                .trim_matches('"'),
        )
    }

    fn choose_directory(&mut self, cx: &mut Context<Self>) {
        if self.choosing_directory || !matches!(self.phase, Phase::Editing) {
            return;
        }
        self.choosing_directory = true;
        self.mode_open = false;
        cx.notify();
        let response = crate::file_dialog::prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(tr("compression.destination_folder").into()),
        }, cx);
        cx.spawn(async move |view, cx| {
            let response = response.await;
            let _ = view.update(cx, |view, cx| {
                view.choosing_directory = false;
                match response {
                    Ok(Ok(Some(mut paths))) if paths.len() == 1 => {
                        let mut directory = paths.remove(0);
                        if view.sources.len() == 1 {
                            let current = view.destination_path(cx);
                            let source = &view.sources[0];
                            let extension = source.kind.unwrap().default_extension();
                            let name = batch::copy_name(&source.path, 1, extension);
                            directory.push(current.file_name().unwrap_or(name.as_os_str()));
                        }
                        view.set_destination(directory, cx);
                    }
                    Ok(Ok(_)) => {}
                    _ => view.destination_error = true,
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if !self.can_save(cx) {
            return;
        }
        let mut path = self.destination_path(cx);
        let destination = if self.sources.len() > 1 {
            if path.as_os_str().is_empty() {
                Some(Destination::Batch(None))
            } else {
                path.is_absolute().then_some(Destination::Batch(Some(path)))
            }
        } else {
            let settings = self.settings(self.sources[0].kind.unwrap(), cx).unwrap();
            let extension = settings.extension();
            if path.extension().is_none() && path.file_name().is_some() {
                path.set_extension(extension);
            }
            let output = path.extension().and_then(|ext| ext.to_str()).unwrap_or("");
            let valid = output.eq_ignore_ascii_case(extension)
                || extension == "jpg" && output.eq_ignore_ascii_case("jpeg");
            (path.is_absolute() && valid).then_some(Destination::Single(path))
        };
        if let Some(destination) = destination {
            self.mode_open = false;
            self.destination_error = false;
            if self.preview_row.is_some() {
                self.queued_save = Some(destination);
                self.phase = Phase::Working {
                    done: 0,
                    total: self.job_count(),
                };
                self.focus_pending = true;
                cx.notify();
            } else {
                self.save(destination, cx);
            }
        } else {
            self.destination_error = true;
            cx.notify();
        }
    }

    fn job_count(&self) -> usize {
        self.results
            .iter()
            .filter(|result| matches!(result, FileResult::Pending | FileResult::Preview(_)))
            .count()
    }

    fn save(&mut self, destination: Destination, cx: &mut Context<Self>) {
        let jobs: Vec<_> = self
            .sources
            .iter()
            .enumerate()
            .filter(|(i, _)| {
                matches!(
                    self.results[*i],
                    FileResult::Pending | FileResult::Preview(_)
                )
            })
            .filter_map(|(i, source)| Some((i, self.settings(source.kind?, cx)?)))
            .collect();
        if jobs.is_empty() {
            self.phase = Phase::Finished;
            self.focus_pending = true;
            cx.notify();
            return;
        }
        self.cancel = Cancel::default();
        let cancel = self.cancel.clone();
        let sources = self.sources.clone();
        let permit = self.permit.clone();
        self.mode_open = false;
        self.destination_error = false;
        self.focus_pending = true;
        self.phase = Phase::Working {
            done: 0,
            total: jobs.len(),
        };
        cx.spawn(async move |view, cx| {
            let _permit = permit;
            // Move only one trial into a worker at a time. Completed writes and
            // unprocessed trials stay owned by their rows if the user stops.
            for (index, settings) in jobs {
                if cancel.is_cancelled() {
                    break;
                }
                let Ok(previous) =
                    view.update(cx, |view, _| std::mem::take(&mut view.results[index]))
                else {
                    break;
                };
                let sources = sources.clone();
                let destination = destination.clone();
                let token = cancel.clone();
                let outcome = cx
                    .background_executor()
                    .spawn(async move {
                        previous.process(&sources[index], settings, Some(&destination), &token)
                    })
                    .await;
                let updated = view.update(cx, |view, cx| {
                    view.set_result(index, outcome);
                    if let Phase::Working { done, .. } = &mut view.phase {
                        *done += 1;
                    }
                    cx.notify();
                });
                if updated.is_err() {
                    break;
                }
            }
            let _ = view.update(cx, |view, cx| {
                view.phase = Phase::Finished;
                view.focus_pending = true;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn cancel_or_close(&mut self, cx: &mut Context<Self>) {
        if self.mode_open {
            self.mode_open = false;
        } else if matches!(self.phase, Phase::Working { .. }) {
            self.cancel.cancel();
            if self.queued_save.take().is_some() {
                self.phase = Phase::Finished;
                self.focus_pending = true;
            }
        } else {
            self.cancel.cancel();
            DIALOG_OWNER.store(0, Ordering::Release);
            cx.emit(PromptResponse(0));
        }
        cx.notify();
    }

    fn can_resume(&self) -> bool {
        self.results.iter().any(|state| {
            matches!(
                state,
                FileResult::Error(_) | FileResult::Pending | FileResult::Preview(_)
            )
        })
    }
    fn has_saved_copies(&self) -> bool {
        self.results
            .iter()
            .any(|result| matches!(result, FileResult::Saved { .. }))
    }

    fn resume(&mut self, cx: &mut Context<Self>) {
        for result in &mut self.results {
            if matches!(result, FileResult::Error(_)) {
                *result = FileResult::Pending;
            }
        }
        self.phase = Phase::Editing;
        self.focus_pending = true;
        self.schedule_preview(cx);
        cx.notify();
    }
}
