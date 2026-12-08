//! Bounded native Markdown data. CommonMark/GFM parsing is delegated to
//! pulldown-cmark; no HTML emitter, network client or executable node exists.
use std::{io::{self, Read}, ops::Range, sync::Arc};
#[path = "markdown_parser.rs"]
mod parser;
#[path = "markdown_highlight.rs"]
mod highlight;
#[cfg(test)]
#[path = "markdown_tests.rs"]
mod tests;

pub const MAX_SOURCE_BYTES: usize = 8 * 1024 * 1024;
pub(crate) const MAX_RICH_SOURCE_BYTES: usize = 512 * 1024;
pub const MAX_NODES: usize = 131_072;
pub const MAX_BLOCKS: usize = 32_768;
pub const MAX_MODEL_BYTES: usize = MAX_SOURCE_BYTES + 4 * 1024 * 1024;
pub const MAX_DESTINATION_BYTES: usize = 2048;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode { #[default] Rendered, Source }
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ViewState { pub mode: Mode, pub rendered_scroll: usize, pub source_scroll: usize }
impl ViewState { pub fn set_mode(&mut self, mode: Mode) { self.mode = mode; } }
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkTarget { Anchor, External, Blocked }
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpanKind {
    Text, Code,
    Link { destination: Arc<str>, target: LinkTarget },
    ImageAlt { destination: Arc<str> },
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InlineStyle { pub strong: bool, pub emphasis: bool, pub strike: bool, pub code: bool }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    /// Exact original-source event offset; decoded entities/escapes live in text.
    pub range: Range<usize>, pub text: Arc<str>, pub kind: SpanKind, pub style: InlineStyle,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TableAlignment { #[default] Left, Center, Right }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableCell { pub range: Range<usize>, pub spans: Vec<Span> }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeToken {
    /// Byte offset in the parser-produced code text, separate from source offsets.
    pub range: Range<usize>, pub light: u32, pub dark: u32, pub bold: bool, pub italic: bool,
    pub dark_bold: bool, pub dark_italic: bool,
}
#[derive(Clone, Debug)]
pub struct ImageAsset { pub range: Range<usize>, pub width: u32, pub height: u32, pub bgra: Arc<[u8]> }
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BlockKind {
    Paragraph, Heading(u8), Quote { depth: u8 },
    ListItem { ordered: Option<u32>, checked: Option<bool>, depth: u8 },
    Code { language: Arc<str>, text: Arc<str>, tokens: Vec<CodeToken> }, Rule,
    TableRow { header: bool, cells: Vec<TableCell>, alignments: Vec<TableAlignment> },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub range: Range<usize>, pub kind: BlockKind, pub spans: Vec<Span>,
    pub quote_depth: u8, pub indent: u8, pub anchor: Option<String>,
}
#[derive(Clone, Debug)]
pub struct Document {
    pub source: Arc<str>, pub blocks: Vec<Block>, pub images: Vec<ImageAsset>,
    pub source_truncated: bool, pub render_truncated: bool,
}
pub enum View<'a> { Rendered(&'a [Block]), Source(&'a str) }
fn span_bytes(spans: &Vec<Span>) -> usize {
    spans.capacity() * std::mem::size_of::<Span>() + spans.iter().map(|span| span.text.len() + match &span.kind {
        SpanKind::Link { destination, .. } | SpanKind::ImageAlt { destination } => destination.len(), _ => 0,
    }).sum::<usize>()
}
impl Block {
    fn heap_bytes(&self, source: &Arc<str>) -> usize {
        span_bytes(&self.spans) + self.anchor.as_ref().map_or(0, String::capacity) + match &self.kind {
            BlockKind::TableRow { cells, alignments, .. } => cells.capacity() * std::mem::size_of::<TableCell>()
                + cells.iter().map(|cell| span_bytes(&cell.spans)).sum::<usize>()
                + alignments.capacity() * std::mem::size_of::<TableAlignment>(),
            BlockKind::Code { language, text, tokens } => language.len()
                + if Arc::ptr_eq(source, text) { 0 } else { text.len() }
                + tokens.capacity() * std::mem::size_of::<CodeToken>(),
            _ => 0,
        }
    }
}
impl Document {
    pub fn source_only(&self) -> bool { self.render_truncated && self.blocks.is_empty() }

    pub fn view(&self, state: &ViewState) -> View<'_> {
        match state.mode { Mode::Rendered => View::Rendered(&self.blocks), Mode::Source => View::Source(&self.source) }
    }
    pub fn text(&self, range: Range<usize>) -> Option<&str> { self.source.get(range) }
    pub fn anchor_index(&self, destination: &str) -> Option<usize> {
        let fragment = decode_fragment(destination.strip_prefix('#')?)?;
        self.blocks.iter().position(|block| block.anchor.as_deref() == Some(&fragment))
    }
    pub fn retained_bytes(&self) -> usize {
        self.source.len() + self.blocks.capacity() * std::mem::size_of::<Block>()
            + self.blocks.iter().map(|block| block.heap_bytes(&self.source)).sum::<usize>()
            + self.images.capacity() * std::mem::size_of::<ImageAsset>()
            + self.images.iter().map(|image| image.bgra.len() * 2).sum::<usize>()
    }
}
pub fn link_target(value: &str) -> LinkTarget {
    if value.is_empty() || value.len() > MAX_DESTINATION_BYTES || value.chars().any(|c| c.is_control() || c.is_whitespace()) { return LinkTarget::Blocked; }
    if value.starts_with('#') { return LinkTarget::Anchor; }
    let lower = value.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") || lower.starts_with("mailto:") { LinkTarget::External }
    else { LinkTarget::Blocked }
}
pub fn decode_fragment(value: &str) -> Option<String> {
    if value.len() > MAX_DESTINATION_BYTES { return None; }
    let bytes = value.as_bytes(); let mut output = Vec::with_capacity(bytes.len()); let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let high = (bytes.get(index + 1).copied()? as char).to_digit(16)?;
            let low = (bytes.get(index + 2).copied()? as char).to_digit(16)?;
            output.push((high * 16 + low) as u8); index += 3;
        } else { output.push(bytes[index]); index += 1; }
    }
    let value = String::from_utf8(output).ok()?;
    (!value.chars().any(char::is_control)).then_some(value)
}
/// Does not open a path. Callers supply an identity-verified bounded lease.
pub fn read(reader: &mut impl Read, cancelled: impl Fn() -> bool) -> io::Result<Document> {
    let mut bytes = Vec::with_capacity(8192);
    while bytes.len() <= MAX_SOURCE_BYTES {
        if cancelled() { return Err(io::ErrorKind::Interrupted.into()); }
        let mut buffer = [0; 4096]; let limit = (MAX_SOURCE_BYTES + 1 - bytes.len()).min(buffer.len());
        if limit == 0 { break; }
        let count = reader.read(&mut buffer[..limit])?; if count == 0 { break; }
        bytes.extend_from_slice(&buffer[..count]);
    }
    if cancelled() { return Err(io::ErrorKind::Interrupted.into()); }
    let limited = bytes.len() > MAX_SOURCE_BYTES; bytes.truncate(MAX_SOURCE_BYTES);
    let text = if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        let le = bytes[0] == 0xff;
        let units: Vec<_> = bytes[2..].chunks_exact(2).map(|pair| if le { u16::from_le_bytes([pair[0], pair[1]]) } else { u16::from_be_bytes([pair[0], pair[1]]) }).collect();
        String::from_utf16_lossy(&units)
    } else {
        if bytes.iter().take(4096).any(|byte| *byte == 0) { return Err(io::Error::new(io::ErrorKind::InvalidData, "binary preview")); }
        String::from_utf8_lossy(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes)).into_owned()
    };
    parse(&text, limited, cancelled)
}
pub fn parse(text: &str, already_truncated: bool, cancelled: impl Fn() -> bool) -> io::Result<Document> {
    if cancelled() { return Err(io::ErrorKind::Interrupted.into()); }
    let mut end = text.len().min(MAX_SOURCE_BYTES);
    while !text.is_char_boundary(end) { end -= 1; }
    let source: Arc<str> = text[..end].into();
    let source_truncated = already_truncated || end < text.len();
    let mut document = parser::parse(source, source_truncated, &cancelled)?;
    highlight::apply(&mut document, &cancelled)?;
    let mut remaining = MAX_MODEL_BYTES.saturating_sub(document.source.len());
    let retained = document.blocks.iter().take_while(|block| {
        let bytes = std::mem::size_of::<Block>() + block.heap_bytes(&document.source);
        if bytes > remaining { return false; }
        remaining -= bytes;
        true
    }).count();
    document.render_truncated |= retained < document.blocks.len();
    document.blocks.truncate(retained);
    document.blocks.shrink_to_fit();
    Ok(document)
}

pub(crate) fn source_document(source: Arc<str>, source_truncated: bool) -> Document {
    Document {
        source,
        blocks: Vec::new(),
        images: Vec::new(),
        source_truncated,
        render_truncated: true,
    }
}

/// A non-Markdown file reuses the inert code presenter, never the Markdown
/// parser. Original bytes (after decoding) and formatted presentation stay separate.
pub fn code_document(source: &str, presentation: &str, language: &str, truncated: bool, cancelled: impl Fn() -> bool) -> io::Result<Document> {
    if cancelled() { return Err(io::ErrorKind::Interrupted.into()); }
    let bounded = |text: &str| { let mut end = text.len().min(MAX_SOURCE_BYTES); while !text.is_char_boundary(end) { end -= 1; } end };
    let source_end = bounded(source); let presentation_end = bounded(presentation);
    let source_text: Arc<str> = source[..source_end].into();
    let presentation_text = if source == presentation {
        source_text.clone()
    } else {
        presentation[..presentation_end].into()
    };
    let mut document = Document { source: source_text, images: Vec::new(),
        source_truncated: truncated || source_end < source.len(), render_truncated: presentation_end < presentation.len(),
        blocks: vec![Block { range: 0..source_end, kind: BlockKind::Code {
            language: language.into(),
            text: presentation_text,
            tokens: Vec::new(),
        }, spans: Vec::new(), quote_depth: 0, indent: 0, anchor: None }] };
    highlight::apply(&mut document, &cancelled)?;
    if document.retained_bytes() > MAX_MODEL_BYTES { return Err(io::ErrorKind::OutOfMemory.into()); }
    Ok(document)
}
