use crate::{Browser, DirectoryCommand, Tab, TabKind, next};
use fm_contracts::*;
use fm_platform_windows::file_clipboard::{DirectoryPaste, ImageClipboardFormat, MAX_CONTENT_BYTES};
use gpui::{Context, Task};
use std::{io::Cursor, path::Path, time::{Duration, Instant}};

pub(super) struct Completion {
    pub operation: u64,
    pub complete: bool,
    pub(super) destination: Option<LocatedFile>,
}

impl Completion {
    pub(super) fn from_report(report: &FileReport) -> Self {
        let complete = !report.items.is_empty() && report.items.iter().all(|item| matches!(item.state, ItemState::Complete));
        let destination = match (&report.command, report.items.as_slice()) {
            (FileCommand::Create { .. } | FileCommand::CreateFromTemplate { .. } | FileCommand::Rename { .. }, [item])
                if complete => item.destination.clone(),
            _ => None,
        };
        Self { operation: report.operation, complete, destination }
    }
}

pub(crate) struct Pending {
    operation: u64,
    target: LocatedFile,
    ticket: Ticket,
    query_generation: u64,
    selection_revision: u64,
    phase: Phase,
    auto_rename: bool,
}

enum Phase {
    Preparing { _task: Task<()> },
    Creating,
    Selecting(Selection),
}

struct Selection {
    file: LocatedFile,
    deadline: Instant,
    request: Option<u64>,
    selected: bool,
    reveal_index: Option<usize>,
}

impl Pending {
    fn matches(&self, tab: &Tab) -> bool {
        tab.kind == TabKind::Directory && tab.session.id == self.ticket.session
            && tab.directory_ticket == Some(self.ticket) && tab.query_generation == self.query_generation
            && tab.session.directory == self.target.path && !tab.sleeping && !tab.unavailable
            && !tab.relocating && tab.navigation_frame.is_none()
    }

    pub(crate) fn cancel_rename(&mut self) {
        self.auto_rename = false;
    }
}

struct FileContent {
    name: String,
    bytes: Vec<u8>,
}

impl Browser {
    // A successful paste needs this directory lease for the selection command.
    // RestoreSelectionMemory performs the fresh read itself. An empty root
    // rebind would revoke the lease before the create receipt is consumed.
    pub(super) fn clipboard_selection_owns_create(&self, hub: &crate::OperationHub) -> bool {
        self.workspace_policy.pasted.as_ref().is_some_and(|paste| {
            paste.auto_rename && paste.matches(&self.tabs[self.active])
                && hub.operation_completions.back().is_some_and(|receipt| {
                    receipt.operation == paste.operation && receipt.destination.is_some()
                })
        })
    }

    pub(super) fn create_from_clipboard(&mut self, directory: &Path, data: DirectoryPaste, cx: &mut Context<Self>) {
        if self.workspace_policy.pasted.is_some() || self.naming.is_some() || self.operations.read(cx).busy {
            self.operation_error(fm_settings::localization::tr("已有活动任务").into(), cx);
            return;
        }
        let tab = &self.tabs[self.active];
        let Some(view) = tab.view.as_ref() else { return; };
        let Some(target) = view.root_file.clone().filter(|root| root.path == directory) else { return; };
        let operation = next();
        let ticket = view.ticket;
        let query_generation = view.query_generation;
        let selection_revision = view.selection_revision;
        let defaults = [
            FileContent::default_basename("TXT 文本"),
            FileContent::default_basename("Markdown 文档"),
            FileContent::default_basename("图片"),
        ];
        let prepare = cx.background_executor().spawn(async move { prepare_content(data, defaults) });
        let task = cx.spawn(async move |host, cx| {
            let result = prepare.await;
            let _ = host.update(cx, |host, cx| host.finish_clipboard_prepare(operation, result, cx));
        });
        self.workspace_policy.pasted = Some(Pending {
            operation, target, ticket, query_generation, selection_revision,
            phase: Phase::Preparing { _task: task }, auto_rename: self.is_primary && tab.options.query.is_none(),
        });
    }

    fn finish_clipboard_prepare(&mut self, operation: u64, result: Result<FileContent, String>, cx: &mut Context<Self>) {
        let Some(mut paste) = self.workspace_policy.pasted.take() else { return; };
        if paste.operation != operation {
            self.workspace_policy.pasted = Some(paste);
            return;
        }
        if !paste.matches(&self.tabs[self.active]) || !self.directory_projection_current() {
            return;
        }
        let content = match result {
            Ok(content) => content,
            Err(error) => { self.operation_error(error, cx); return; }
        };
        let request = FileRequest {
            schema: OPERATION_SCHEMA,
            captured: OperationIntent {
                id: paste.operation, origin: CommandOrigin::Keyboard, kind: OperationKind::Copy,
                sources: Vec::new(), target: paste.target.clone(),
            },
            command: FileCommand::Create { name: content.name, directory: false },
        };
        if self.operations.update(cx, |hub, cx| hub.admit_file_request(request, Some(content.bytes), cx))
            && paste.auto_rename
        {
            paste.phase = Phase::Creating;
            self.workspace_policy.pasted = Some(paste);
        }
    }

    pub(super) fn clipboard_selection_restored(&mut self, ticket: Ticket, request: u64,
        result: &Result<MemoryRestoreSummary, String>) -> bool
    {
        let Some(paste) = &mut self.workspace_policy.pasted else { return false; };
        let Phase::Selecting(selection) = &mut paste.phase else { return false; };
        if paste.ticket != ticket || selection.request != Some(request) {
            return false;
        }
        if result.as_ref().is_ok_and(|result| result.selected == 1) {
            selection.selected = true;
        } else {
            // This command already read the directory, including when no
            // watcher event arrived. A failed selection is terminal.
            self.workspace_policy.pasted = None;
        }
        true
    }

    pub(crate) fn poll_clipboard_rename(&mut self, cx: &mut Context<Self>) {
        let Some(mut paste) = self.workspace_policy.pasted.take() else { return; };
        if matches!(paste.phase, Phase::Preparing { .. }) {
            self.workspace_policy.pasted = Some(paste);
            return;
        }
        let tab = &self.tabs[self.active];
        if !paste.auto_rename || !paste.matches(tab) || self.naming.is_some() || self.batch_rename.is_some() {
            return;
        }
        if matches!(paste.phase, Phase::Creating) {
            let hub = self.operations.read(cx);
            let Some(receipt) = hub.operation_completions.iter().find(|receipt| receipt.operation == paste.operation) else {
                self.workspace_policy.pasted = Some(paste);
                return;
            };
            let Some(file) = receipt.destination.clone() else { return; };
            if file.path.parent() != Some(paste.target.path.as_path()) { return; }
            paste.phase = Phase::Selecting(Selection {
                file, deadline: Instant::now() + Duration::from_secs(8), request: None,
                selected: false, reveal_index: None,
            });
        }
        let Phase::Selecting(selection) = &mut paste.phase else { return; };
        if Instant::now() >= selection.deadline {
            return;
        }
        let Some(view) = tab.view.as_ref().filter(|view| {
            view.ticket == paste.ticket && view.query_generation == paste.query_generation
                && view.root_file.as_ref() == Some(&paste.target)
                && matches!(view.state, LoadState::Complete | LoadState::Empty | LoadState::Partial(_))
        }) else {
            self.workspace_policy.pasted = Some(paste);
            return;
        };
        if selection.selected {
            if let Some((row, entry)) = &view.primary
                && entry.file == selection.file
                && let Some(index) = view.primary_index
            {
                if tab.cache.get(&index).is_some_and(|item| item.id == *row && item.available
                    && item.entry.file == selection.file) && row_visible(tab, index, view.rows)
                {
                    let request = FileRequest {
                        schema: OPERATION_SCHEMA,
                        captured: OperationIntent { id: next(), origin: CommandOrigin::Keyboard, kind: OperationKind::Copy,
                            sources: vec![selection.file.clone()], target: paste.target.clone() },
                        command: FileCommand::Rename { name: String::new() },
                    };
                    self.begin_policy_rename(request, cx);
                    return;
                }
                if selection.reveal_index != Some(index) {
                    selection.reveal_index = Some(index);
                    self.reveal_view_source(index);
                    cx.notify();
                }
            }
        } else if selection.request.is_none() {
            if view.selection_revision != paste.selection_revision {
                return;
            }
            let ticket = view.ticket;
            let ratio = (tab.fractional_offset / tab.geometry.band_height).clamp(0., 0.999999);
            let memory = crate::directory_click_intent::returned_child_memory(
                paste.target.clone(), tab.options.clone(), selection.file.clone(),
                tab.cache.get(&tab.top).map(|row| row.entry.file.clone()), tab.top, ratio,
            );
            let request = next();
            if self.send_directory_command(DirectoryCommand::RestoreSelectionMemory { ticket, request, memory }, cx).is_ok() {
                selection.request = Some(request);
            }
        }
        self.workspace_policy.pasted = Some(paste);
    }
}

fn row_visible(tab: &Tab, index: usize, rows: usize) -> bool {
    let geometry = tab.geometry;
    let scroll = tab.scroll.0.borrow();
    let y = -f32::from(scroll.base_handle.offset().y);
    let page = f32::from(scroll.base_handle.bounds().size.height);
    let item_y = geometry.offset_for(index, 0.);
    let x = -f32::from(tab.horizontal.offset().x);
    page > 0. && item_y >= y - 1. && item_y + geometry.band_height <= y + page + 1.
        && (geometry.kind != crate::views::LayoutKind::List || (geometry.reveal_horizontal(x, index, rows) - x).abs() < 1.)
}

impl FileContent {
    fn default_basename(label: &'static str) -> String {
        use fm_settings::localization::{format, tr};
        format("新建{type}", &[("type", tr(label).to_owned())])
    }
}

fn prepare_content(input: DirectoryPaste, defaults: [String; 3]) -> Result<FileContent, String> {
    let [text_name, markdown_name, image_name] = defaults;
    let (name, bytes) = match input {
        DirectoryPaste::Text { text, markdown: false } => (format!("{text_name}.txt"), text.into_bytes()),
        DirectoryPaste::Text { text, markdown: true } => (format!("{markdown_name}.md"), text.into_bytes()),
        DirectoryPaste::Image { format, bytes, name } => {
            let (format, bytes) = if format == ImageClipboardFormat::Dib {
                (ImageClipboardFormat::Png, dib_to_png(&bytes)?)
            } else { (format, bytes) };
            let name = name.filter(|name| ImageClipboardFormat::from_name(name) == Some(format)
                && fm_operations::coordinator::validate_name(name).is_ok());
            let extension = match format {
                ImageClipboardFormat::Png => "png",
                ImageClipboardFormat::Jpeg => "jpg",
                ImageClipboardFormat::Gif => "gif",
                ImageClipboardFormat::Webp => "webp",
                ImageClipboardFormat::Dib => unreachable!("the DIB was encoded as PNG"),
            };
            (name.unwrap_or_else(|| format!("{image_name}.{extension}")), bytes)
        }
        DirectoryPaste::Files(_) => return Err("File clipboard data uses the transfer operation".into()),
    };
    if bytes.len() > MAX_CONTENT_BYTES {
        return Err("Clipboard file exceeds 64 MiB".into());
    }
    Ok(FileContent { name, bytes })
}

fn dib_to_png(bytes: &[u8]) -> Result<Vec<u8>, String> {
    use image::{DynamicImage, ImageDecoder, Limits, codecs::bmp::BmpDecoder};
    let mut decoder = BmpDecoder::new_without_file_header(Cursor::new(bytes)).map_err(|error| error.to_string())?;
    let (width, height) = decoder.dimensions();
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > 15 * 1024 * 1024 {
        return Err("Clipboard bitmap dimensions exceed the image size limit".into());
    }
    let mut limits = Limits::default();
    limits.max_alloc = Some(MAX_CONTENT_BYTES as u64);
    decoder.set_limits(limits).map_err(|error| error.to_string())?;
    let pixels = DynamicImage::from_decoder(decoder).map_err(|error| error.to_string())?;
    let mut png = Cursor::new(Vec::new());
    pixels.write_to(&mut png, image::ImageFormat::Png).map_err(|error| error.to_string())?;
    Ok(png.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defaults() -> [String; 3] {
        ["New Text".into(), "New Markdown".into(), "New Image".into()]
    }

    #[test]
    fn plain_text_is_kept_verbatim_even_when_it_looks_like_markdown() {
        for (markdown, extension) in [(false, "txt"), (true, "md")] {
            let text = "# 标题\r\n🙂";
            let file = prepare_content(DirectoryPaste::Text { text: text.into(), markdown }, defaults()).unwrap();
            assert!(file.name.ends_with(extension));
            assert_eq!(file.bytes, text.as_bytes());
        }
    }

    #[test]
    fn bottom_up_clipboard_dib_becomes_png_with_matching_name_only() {
        let mut dib = vec![0; 40];
        dib[0..4].copy_from_slice(&40u32.to_le_bytes());
        dib[4..8].copy_from_slice(&1i32.to_le_bytes());
        dib[8..12].copy_from_slice(&2i32.to_le_bytes());
        dib[12..14].copy_from_slice(&1u16.to_le_bytes());
        dib[14..16].copy_from_slice(&24u16.to_le_bytes());
        dib.extend_from_slice(&[255, 0, 0, 0, 0, 0, 255, 0]);
        for (given, wanted) in [("source.jpg", "New Image.png"), ("照片.PNG", "照片.PNG")] {
            let file = prepare_content(DirectoryPaste::Image {
                format: ImageClipboardFormat::Dib, bytes: dib.clone(), name: Some(given.into()),
            }, defaults()).unwrap();
            assert_eq!(file.name, wanted);
            let pixels = image::load_from_memory_with_format(&file.bytes, image::ImageFormat::Png).unwrap().to_rgb8();
            assert_eq!(pixels.into_raw(), [255, 0, 0, 0, 0, 255]);
        }
    }
}
