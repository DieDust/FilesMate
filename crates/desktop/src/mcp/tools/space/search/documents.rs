//! Bounded, in-process extraction cache owned by a search snapshot. Always
//! revalidate a no-follow read lease before using cached content. No persistent
//! text index, external converters, macro execution or remote OCR.
use super::*;
use fm_contracts::{FileId, LocatedFile};
use fm_platform_windows::{identity, source_lease};
use fm_preview::model::pdf_text::{Case, Query};
use fm_preview::pdf_content::{self, Content, Operation};
use std::io;

const CACHE_BYTES: usize = 16 << 20;
const MAX_TEXT: u64 = 2 << 20;

#[derive(Clone)]
pub(super) struct Found {
    pub snippet: String,
    pub page: Option<u32>,
    pub source: &'static str,
}
type Outcome = (Option<Found>, Option<&'static str>);

enum Data {
    Text(String),
    Pdf {
        query: String,
        ocr: bool,
        outcome: Outcome,
    },
}
struct Entry {
    id: FileId,
    size: u64,
    modified: SystemTime,
    cost: usize,
    data: Data,
}
#[derive(Default)]
pub(super) struct Cache {
    map: HashMap<PathBuf, Entry>,
    usage: usize,
    reads: usize,
    hits: usize,
}

impl Cache {
    pub fn bytes(&self) -> usize {
        self.usage + self.map.capacity() * size_of::<(PathBuf, Entry)>()
    }
    pub fn stats(&mut self, ocr: bool) -> Value {
        let v = json!({"extracted":self.reads,"cache_hits":self.hits,"cached_files":self.map.len(),
            "cache_bytes":self.bytes(),"ocr":ocr,"pdf_scope":if ocr{"text_bookmarks_and_local_ocr"}else{"text_and_bookmarks_only"}});
        self.reads = 0;
        self.hits = 0;
        v
    }
    pub fn find(
        &mut self,
        ctx: &ToolContext,
        path: &Path,
        needle: &str,
        ocr: bool,
    ) -> Result<Outcome, &'static str> {
        let ext = ext_lower(
            path.file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default(),
        );
        let office = matches!(ext.as_str(), "docx" | "xlsx" | "pptx");
        if !office && ext != "pdf" && is_known_binary_ext(&ext) {
            return Err("unsupported_format");
        }
        if !ctx.allowed_roots.is_empty() {
            ctx.validate_path(&path.to_string_lossy(), false)
                .map_err(|_| "outside_scope")?;
        }
        let mut lease = source_lease(path, false).map_err(|_| "unreadable_content")?;
        let meta = lease.metadata().map_err(|_| "unreadable_content")?;
        if !meta.is_file()
            || meta.file_attributes() & 0x400 != 0
            || is_cloud_placeholder(meta.file_attributes())
        {
            return Err("unverified_file");
        }
        let id = identity(&lease).map_err(|_| "unverified_file")?;
        let size = meta.len();
        let modified = meta.modified().map_err(|_| "unverified_file")?;
        let matches_text = |text: &str| {
            (
                excerpt(text, needle).map(|snippet| Found {
                    snippet,
                    page: None,
                    source: if office { "office" } else { "text" },
                }),
                None,
            )
        };
        if let Some(e) = self
            .map
            .get(path)
            .filter(|e| e.id == id && e.size == size && e.modified == modified)
        {
            let result = match &e.data {
                Data::Text(text) => Some(matches_text(text)),
                Data::Pdf {
                    query,
                    ocr: prior,
                    outcome,
                } if query == needle && *prior == ocr => Some(outcome.clone()),
                _ => None,
            };
            if let Some(out) = result {
                self.hits += 1;
                return Ok(out);
            }
        }
        if let Some(e) = self.map.remove(path) {
            self.usage -= e.cost;
        }
        let (data, cost, result) = if ext == "pdf" {
            let file = LocatedFile {
                id,
                path: path.to_owned(),
            };
            let out = pdf(&file, needle, ocr, &ctx.cancel)?;
            let bytes = needle.len() + out.0.as_ref().map_or(0, |f| f.snippet.capacity());
            (
                Data::Pdf {
                    query: needle.into(),
                    ocr,
                    outcome: out.clone(),
                },
                bytes,
                out,
            )
        } else {
            let text = if office {
                fm_preview::office::read_body_package(&mut lease, &ext, &ctx.cancel)
                    .map_err(|_| "office_unavailable_or_limited")?
            } else {
                if size > MAX_TEXT {
                    return Err("text_over_2_mib");
                }
                let mut buf = Vec::with_capacity(size as usize);
                lease
                    .take(MAX_TEXT + 1)
                    .read_to_end(&mut buf)
                    .map_err(|_| "unreadable_content")?;
                if buf.len() != size as usize || buf.iter().take(4096).any(|b| *b == 0) {
                    return Err("binary_or_changed");
                }
                String::from_utf8(buf).map_err(|_| "not_utf8")?
            };
            let out = matches_text(&text);
            let cost = text.capacity();
            (Data::Text(text), cost, out)
        };
        self.reads += 1;
        let cost = cost + path.as_os_str().len();
        if result.1.is_none() && self.map.len() < 4096 && self.bytes() + cost <= CACHE_BYTES {
            self.map.insert(
                path.to_owned(),
                Entry {
                    id,
                    size,
                    modified,
                    cost,
                    data,
                },
            );
            self.usage += cost;
        }
        Ok(result)
    }
}

// Unicode case folding can change UTF-8 byte offsets (e.g. İ). Map matched
// boundaries back to the original text before taking the snippet.
fn excerpt(text: &str, needle: &str) -> Option<String> {
    let lower = needle.to_lowercase();
    let start = text.to_lowercase().find(&lower)?;
    let (mut at, mut begin, mut end) = (0, 0, text.len());
    for (pos, ch) in text.char_indices() {
        if at <= start {
            begin = pos;
        }
        at += ch.to_lowercase().map(char::len_utf8).sum::<usize>();
        if at >= start + lower.len() {
            end = pos + ch.len_utf8();
            break;
        }
    }
    let left = text.floor_char_boundary(begin.saturating_sub(80));
    let right = text.ceil_char_boundary((end + 110).min(text.len()).min(left + 640));
    Some(text[left..right].replace(['\n', '\r'], " "))
}

fn pdf(
    file: &LocatedFile,
    needle: &str,
    ocr: bool,
    cancel: &Cancel,
) -> Result<Outcome, &'static str> {
    let query = Query::new(needle, Case::AsciiInsensitive).map_err(|_| "invalid_pdf_query")?;
    let read = |op| pdf_content::read(file, 0, op, cancel, &mut |_| {});
    let mut warning = None;
    let mut pages = 0;
    match read(Operation::Find { query }) {
        Ok(Content::Search(result)) => {
            pages = result.pages;
            if !result.complete || !result.source_complete {
                warning = Some("partial_pdf_text");
            }
            if let Some(h) = result.hits.first() {
                return Ok((
                    Some(Found {
                        source: "pdf_text",
                        page: Some(h.page + 1),
                        snippet: h.snippet.clone(),
                    }),
                    warning,
                ));
            }
        }
        _ => warning = Some("pdf_text_unavailable"),
    }
    if cancel.is_cancelled() {
        return Err("cancelled");
    }
    if let Ok(Content::Outline(outline)) = read(Operation::Outline) {
        pages = outline.pages;
        if !outline.complete {
            warning = Some("partial_pdf_bookmarks");
        }
        for node in outline.nodes {
            if let Some(snippet) = excerpt(&node.title, needle) {
                return Ok((
                    Some(Found {
                        source: "pdf_bookmark",
                        snippet,
                        page: node.destination.map(|p| p.page + 1),
                    }),
                    warning,
                ));
            }
        }
    } else {
        warning = Some("pdf_bookmarks_unavailable");
    }
    if ocr {
        if pages == 0 {
            return Err("pdf_unavailable");
        }
        for page in 0..pages {
            if cancel.is_cancelled() {
                return Err("cancelled");
            }
            let text = recognize(file, page, cancel).map_err(|_| "ocr_unavailable_or_failed")?;
            if let Some(snippet) = excerpt(&text, needle) {
                return Ok((
                    Some(Found {
                        source: "windows_ocr",
                        snippet,
                        page: Some(page + 1),
                    }),
                    warning,
                ));
            }
        }
    }
    Ok((None, warning))
}

fn recognize(file: &LocatedFile, page: u32, cancel: &Cancel) -> io::Result<String> {
    use windows::{
        Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap},
        Media::Ocr::OcrEngine,
        Storage::Streams::DataWriter,
        Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    };
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { RoUninitialize() }
        }
    }
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(io::Error::other)?;
    let _guard = Apartment;
    let engine = OcrEngine::TryCreateFromUserProfileLanguages().map_err(io::Error::other)?;
    let options = fm_preview::PdfOptions {
        edge: 1920,
        rotation: 0,
        tile: None,
    };
    let pixels = fm_preview::read_at_with_options(file, cancel, page, options, &mut |_| {})?
        .pixels
        .ok_or_else(|| io::Error::other("PDF page unavailable"))?;
    let recognize = || -> windows::core::Result<String> {
        let writer = DataWriter::new()?;
        writer.WriteBytes(&pixels.bgra)?;
        let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
            &writer.DetachBuffer()?,
            BitmapPixelFormat::Bgra8,
            pixels.width as i32,
            pixels.height as i32,
        )?;
        Ok(engine.RecognizeAsync(&bitmap)?.get()?.Text()?.to_string())
    };
    recognize().map_err(io::Error::other)
}
