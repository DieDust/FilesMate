//! One bounded adapter from the maintained CommonMark/GFM event parser to native
//! blocks. All strings are inert data; raw HTML is displayed literally.
use super::*;
use pulldown_cmark::{Alignment, CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use std::collections::{BTreeMap, BTreeSet};

const MAX_EVENTS: usize = 393_216;
const MAX_NESTING: usize = 64;
const MAX_DISPLAY_BYTES: usize = MAX_SOURCE_BYTES;
struct List { next: Option<u32> }
struct Item { used: bool, depth: u8, number: Option<u32>, checked: Option<bool> }
struct Row { range: Range<usize>, header: bool, cells: Vec<TableCell> }
struct Image { range: Range<usize>, destination: Arc<str>, text: String, style: InlineStyle }
struct Adapter {
    blocks: Vec<Block>, leaf: Option<Block>, cell: Option<TableCell>, row: Option<Row>,
    columns: Vec<TableAlignment>, lists: Vec<List>, items: Vec<Item>, quote: u8,
    styles: [usize; 3], links: Vec<(Arc<str>, LinkTarget)>, image: Option<Image>,
    code: Option<(Range<usize>, Arc<str>, String)>, nodes: usize, display_bytes: usize,
    nesting: usize, truncated: bool,
}
impl Adapter {
    fn new() -> Self { Self { blocks: Vec::new(), leaf: None, cell: None, row: None, columns: Vec::new(),
        lists: Vec::new(), items: Vec::new(), quote: 0, styles: [0; 3], links: Vec::new(), image: None, code: None,
        nodes: 0, display_bytes: 0, nesting: 0, truncated: false } }
    fn style(&self) -> InlineStyle { InlineStyle { strong: self.styles[0] > 0, emphasis: self.styles[1] > 0, strike: self.styles[2] > 0, code: false } }
    fn block(&self, range: Range<usize>, kind: BlockKind) -> Block {
        Block { range, kind, spans: Vec::new(), quote_depth: self.quote, indent: self.lists.len().min(8) as u8, anchor: None }
    }
    fn push(&mut self, mut block: Block) {
        if self.blocks.len() >= MAX_BLOCKS || self.nodes >= MAX_NODES { self.truncated = true; return; }
        block.spans.shrink_to_fit();
        if let BlockKind::TableRow { cells, .. } = &mut block.kind {
            for cell in &mut *cells { cell.spans.shrink_to_fit(); }
            cells.shrink_to_fit();
        }
        self.nodes += 1; self.blocks.push(block);
    }
    fn flush(&mut self) { if let Some(block) = self.leaf.take() { self.push(block); } }
    fn start_prose(&mut self, range: Range<usize>) {
        self.flush();
        let kind = if let Some(item) = self.items.last_mut() {
            if !item.used { item.used = true; BlockKind::ListItem { ordered: item.number, checked: item.checked, depth: item.depth } }
            else { BlockKind::Paragraph }
        } else if self.quote > 0 { BlockKind::Quote { depth: self.quote } } else { BlockKind::Paragraph };
        self.leaf = Some(self.block(range, kind));
    }
    fn add(&mut self, text: &str, range: Range<usize>, code: bool) {
        if let Some((_, _, value)) = &mut self.code { value.push_str(text); return; }
        if let Some(image) = &mut self.image { image.text.push_str(text); return; }
        let mut style = self.style(); style.code = code;
        let kind = if let Some((destination, target)) = self.links.last() {
            SpanKind::Link { destination: destination.clone(), target: target.clone() }
        } else if code { SpanKind::Code } else { SpanKind::Text };
        self.span(Span { range, text: Arc::from(text), kind, style });
    }
    fn span(&mut self, span: Span) {
        let destination_bytes = match &span.kind { SpanKind::Link { destination, .. } | SpanKind::ImageAlt { destination } => destination.len(), _ => 0 };
        let bytes = span.text.len() + destination_bytes;
        if self.nodes >= MAX_NODES || self.display_bytes.saturating_add(bytes) > MAX_DISPLAY_BYTES { self.truncated = true; return; }
        self.nodes += 1; self.display_bytes += bytes;
        if let Some(cell) = &mut self.cell { cell.spans.push(span); return; }
        if self.leaf.is_none() { self.start_prose(span.range.clone()); }
        if let Some(block) = &mut self.leaf { block.range.end = block.range.end.max(span.range.end); block.spans.push(span); }
    }
    fn finish_row(&mut self) {
        if let Some(mut row) = self.row.take() {
            while row.cells.len() < self.columns.len() && self.nodes < MAX_NODES {
                self.nodes += 1; row.cells.push(TableCell { range: row.range.end..row.range.end, spans: Vec::new() });
            }
            self.push(self.block(row.range, BlockKind::TableRow { header: row.header, cells: row.cells, alignments: self.columns.clone() }));
        }
    }
}
fn destination(value: &str) -> Arc<str> { if value.len() <= MAX_DESTINATION_BYTES { Arc::from(value) } else { Arc::from("") } }
fn slug(value: &str) -> String {
    let mut slug = String::new();
    for character in value.chars().flat_map(char::to_lowercase) {
        if character.is_alphanumeric() || matches!(character, '-' | '_') { slug.push(character); }
        else if character.is_whitespace() { slug.push('-'); }
    }
    slug
}
// A Skill's YAML delimiters otherwise turn its description into a Setext
// heading. Keep source offsets intact for the source view and outline links.
fn skill_body(source: &str) -> usize {
    let mut lines = source.split_inclusive('\n');
    let Some(first) = lines.next() else { return 0 };
    if first.trim_start_matches('\u{feff}').trim_end() != "---" { return 0; }
    let (mut name, mut description, mut offset) = (false, false, first.len());
    for line in lines.take(128) {
        offset += line.len();
        if offset > 16 * 1024 { break; }
        if line.trim_end() == "---" {
            return if name && description && !source[offset..].trim().is_empty() { offset } else { 0 };
        }
        name |= line.starts_with("name:");
        description |= line.starts_with("description:");
    }
    0
}
pub(super) fn parse(source: Arc<str>, source_truncated: bool, cancelled: &impl Fn() -> bool) -> io::Result<Document> {
    let options = Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH;
    let mut state = Adapter::new();
    let start = skill_body(&source);
    for (event_index, (event, range)) in Parser::new_ext(&source[start..], options).into_offset_iter().enumerate() {
        let range = range.start + start .. range.end + start;
        if cancelled() { return Err(io::ErrorKind::Interrupted.into()); }
        if event_index >= MAX_EVENTS || state.truncated || state.blocks.len() >= MAX_BLOCKS { state.truncated = true; break; }
        match event {
            Event::Start(tag) => {
                state.nesting += 1;
                if state.nesting > MAX_NESTING { state.truncated = true; break; }
                match tag {
                    Tag::Paragraph => state.start_prose(range),
                    Tag::Heading { level, .. } => { state.flush(); state.leaf = Some(state.block(range, BlockKind::Heading(level as u8))); }
                    Tag::BlockQuote(_) => { state.flush(); state.quote = state.quote.saturating_add(1).min(8); }
                    Tag::CodeBlock(kind) => {
                        state.flush(); let language = match kind { CodeBlockKind::Fenced(value) => value.split_whitespace().next().unwrap_or("").chars().take(64).collect::<String>(), _ => String::new() };
                        state.code = Some((range, Arc::from(language), String::new()));
                    }
                    Tag::List(start) => { state.flush(); state.lists.push(List { next: start.map(|value| value.min(u32::MAX as u64) as u32) }); }
                    Tag::Item => { state.flush(); state.items.push(Item { used: false, depth: state.lists.len().saturating_sub(1).min(8) as u8,
                        number: state.lists.last().and_then(|list| list.next), checked: None }); }
                    Tag::Table(alignments) => {
                        if alignments.len() > 32 { state.truncated = true; break; }
                        state.flush();
                        state.columns = alignments.iter().map(|alignment| match alignment {
                            Alignment::Center => TableAlignment::Center,
                            Alignment::Right => TableAlignment::Right,
                            _ => TableAlignment::Left,
                        }).collect();
                    }
                    Tag::TableHead | Tag::TableRow => { state.finish_row(); state.row = Some(Row { range, header: matches!(tag, Tag::TableHead), cells: Vec::new() }); }
                    Tag::TableCell => { state.cell = Some(TableCell { range, spans: Vec::new() }); }
                    Tag::Strong => state.styles[0] += 1,
                    Tag::Emphasis => state.styles[1] += 1,
                    Tag::Strikethrough => state.styles[2] += 1,
                    Tag::Link { dest_url, .. } => { let value = destination(&dest_url); state.links.push((value.clone(), link_target(&value))); }
                    Tag::Image { dest_url, .. } => state.image = Some(Image { range, destination: destination(&dest_url), text: String::new(), style: state.style() }),
                    Tag::HtmlBlock => { state.flush(); state.leaf = Some(state.block(range, BlockKind::Paragraph)); }
                    _ => {}
                }
            }
            Event::End(tag) => {
                state.nesting = state.nesting.saturating_sub(1);
                match tag {
                    TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::HtmlBlock => state.flush(),
                    TagEnd::BlockQuote(_) => { state.flush(); state.quote = state.quote.saturating_sub(1); }
                    TagEnd::CodeBlock => if let Some((range, language, text)) = state.code.take() {
                        state.push(state.block(range, BlockKind::Code { language, text: Arc::from(text), tokens: Vec::new() }));
                    },
                    TagEnd::Item => { state.flush(); state.items.pop(); if let Some(list) = state.lists.last_mut() { list.next = list.next.map(|number| number.saturating_add(1)); } }
                    TagEnd::List(_) => { state.flush(); state.lists.pop(); }
                    TagEnd::TableCell => if let Some(cell) = state.cell.take() { if let Some(row) = &mut state.row { if row.cells.len() < state.columns.len() { row.cells.push(cell); state.nodes += 1; } } },
                    TagEnd::TableHead | TagEnd::TableRow => state.finish_row(),
                    TagEnd::Table => { state.finish_row(); state.columns.clear(); }
                    TagEnd::Strong => state.styles[0] = state.styles[0].saturating_sub(1),
                    TagEnd::Emphasis => state.styles[1] = state.styles[1].saturating_sub(1),
                    TagEnd::Strikethrough => state.styles[2] = state.styles[2].saturating_sub(1),
                    TagEnd::Link => { state.links.pop(); }
                    TagEnd::Image => if let Some(image) = state.image.take() {
                        state.span(Span { range: image.range, text: Arc::from(image.text), kind: SpanKind::ImageAlt { destination: image.destination }, style: image.style });
                    },
                    _ => {}
                }
            }
            Event::Text(text) | Event::Html(text) | Event::InlineHtml(text) => state.add(&text, range, false),
            Event::Code(text) => state.add(&text, range, true),
            Event::SoftBreak => state.add(" ", range, false),
            Event::HardBreak => state.add("\n", range, false),
            Event::TaskListMarker(checked) => {
                if let Some(item) = state.items.last_mut() { item.checked = Some(checked); }
                if let Some(Block { kind: BlockKind::ListItem { checked: value, .. }, .. }) = &mut state.leaf { *value = Some(checked); }
            }
            Event::Rule => { state.flush(); state.push(state.block(range, BlockKind::Rule)); }
            _ => {}
        }
    }
    if !state.truncated { state.flush(); state.finish_row(); }
    let mut slugs = BTreeMap::<String, usize>::new();
    let mut used = BTreeSet::new();
    for block in &mut state.blocks {
        if matches!(block.kind, BlockKind::Heading(_)) {
            let text = block.spans.iter().map(|span| &*span.text).collect::<String>();
            let base = slug(&text); let base = if base.is_empty() { "section".to_owned() } else { base };
            let count = slugs.entry(base.clone()).or_default();
            let mut candidate = if *count == 0 { base.clone() } else { format!("{base}-{count}") };
            while used.contains(&candidate) { *count += 1; candidate = format!("{base}-{count}"); }
            used.insert(candidate.clone()); block.anchor = Some(candidate); *count += 1;
        }
    }
    let render_truncated = state.truncated;
    Ok(Document { source, blocks: state.blocks, images: Vec::new(), source_truncated, render_truncated })
}
