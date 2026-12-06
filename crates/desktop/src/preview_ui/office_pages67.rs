//! Keep workbook tabs and slides independently pageable without re-reading the package.
use fm_application::preview_model::markdown::{BlockKind, Document};
use std::{
    ops::Range,
    path::Path,
    sync::{Arc, Weak},
};

#[derive(Default)]
pub(crate) struct Pages {
    source: Weak<Document>,
    sections: Vec<Range<usize>>,
    selected: usize,
    shown: Option<Arc<Document>>,
}
impl Pages {
    pub fn sync(&mut self, path: &Path, document: Option<&Arc<Document>>) {
        let pages = path
            .extension()
            .and_then(|v| v.to_str())
            .is_some_and(|v| v.eq_ignore_ascii_case("xlsx") || v.eq_ignore_ascii_case("pptx"));
        let Some(doc) = document.filter(|_| pages) else {
            if !self.sections.is_empty() {
                *self = Self::default();
            }
            return;
        };
        if self.source.upgrade().is_some_and(|s| Arc::ptr_eq(&s, doc)) {
            return;
        }
        let starts: Vec<_> = doc
            .blocks
            .iter()
            .enumerate()
            .filter_map(|(i, b)| {
                b.anchor
                    .as_deref()
                    .is_some_and(|a| a.starts_with("slide-") || a.starts_with("worksheet-"))
                    .then_some(i)
            })
            .collect();
        self.sections = starts
            .iter()
            .enumerate()
            .map(|(n, i)| *i..starts.get(n + 1).copied().unwrap_or(doc.blocks.len()))
            .collect();
        self.selected = 0;
        self.source = Arc::downgrade(doc);
        self.project();
    }
    fn project(&mut self) {
        self.shown = None;
        let Some(range) = self.sections.get(self.selected) else {
            return;
        };
        let Some(source) = self.source.upgrade() else {
            return;
        };
        if source.blocks[range.start]
            .anchor
            .as_deref()
            .is_some_and(|anchor| anchor.starts_with("worksheet-"))
        {
            return;
        }
        let mut blocks = source.blocks[range.start + 1..range.end].to_vec();
        let start = blocks.first().map_or(0, |b| b.range.start);
        let end = blocks.last().map_or(start, |b| b.range.end);
        let rebase = |r: &mut Range<usize>| {
            r.start -= start;
            r.end -= start;
        };
        for block in &mut blocks {
            rebase(&mut block.range);
            for span in &mut block.spans {
                rebase(&mut span.range);
            }
            if let BlockKind::TableRow { cells, .. } = &mut block.kind {
                for cell in cells {
                    rebase(&mut cell.range);
                    for span in &mut cell.spans {
                        rebase(&mut span.range);
                    }
                }
            }
        }
        let images = source
            .images
            .iter()
            .filter(|i| i.range.start >= start && i.range.end <= end)
            .cloned()
            .map(|mut i| {
                rebase(&mut i.range);
                i
            })
            .collect();
        // The Markdown fallback may render raw text after the last represented
        // block. Give it exactly this page's source, using page-local ranges.
        // Any truncation notice from the Office decoder is already a typed block.
        self.shown = Some(Arc::new(Document {
            source: Arc::from(&source.source[start..end]),
            blocks,
            images,
            source_truncated: source.source_truncated && range.end == source.blocks.len(),
            render_truncated: false,
        }));
    }
    pub fn worksheet(&self) -> Option<(Arc<Document>, Range<usize>)> {
        let document = self.source.upgrade()?;
        let section = self.sections.get(self.selected)?.clone();
        document.blocks[section.start]
            .anchor
            .as_deref()?
            .strip_prefix("worksheet-")?;
        Some((document, section))
    }
    pub fn document(&self) -> Option<&Arc<Document>> {
        self.shown.as_ref()
    }
    pub fn count(&self) -> usize {
        self.sections.len()
    }
    pub fn selected(&self) -> usize {
        self.selected
    }
    pub fn belongs_to(&self, document: &Weak<Document>) -> bool {
        self.source.ptr_eq(document)
    }
    pub fn select(&mut self, index: usize) -> bool {
        if index >= self.sections.len() || self.selected == index {
            return false;
        }
        self.selected = index;
        self.project();
        true
    }
    pub fn section(&self, index: usize) -> Option<(String, String)> {
        let document = self.source.upgrade()?;
        let range = self.sections.get(index)?;
        let title = document.blocks[range.start].spans.first()?.text.as_ref();
        let text = document.blocks[range.start + 1..range.end]
            .iter()
            .flat_map(|b| &b.spans)
            .map(|span| span.text.as_ref())
            .find(|text| !text.trim().is_empty() && *text != title)
            .unwrap_or_default();
        Some((
            title.chars().take(75).collect(),
            text.chars().take(85).collect(),
        ))
    }
    pub fn sheets(&self) -> Vec<(u32, String, bool)> {
        let Some(doc) = self.source.upgrade() else {
            return Vec::new();
        };
        self.sections
            .iter()
            .enumerate()
            .filter_map(|(i, section)| {
                let heading = doc.blocks.get(section.start)?;
                let id = heading
                    .anchor
                    .as_deref()?
                    .strip_prefix("worksheet-")?
                    .parse::<u32>()
                    .ok()?;
                Some((
                    id,
                    heading.spans.first()?.text.to_string(),
                    i == self.selected,
                ))
            })
            .collect()
    }
    pub fn select_sheet(&mut self, id: u32) -> bool {
        let Some(i) = self.sheets().iter().position(|(other, _, _)| *other == id) else {
            return false;
        };
        if self.selected != i {
            self.selected = i;
            self.project();
        }
        true
    }
    pub fn can_turn(&self, forward: bool) -> bool {
        if forward {
            self.selected + 1 < self.sections.len()
        } else {
            self.selected > 0
        }
    }
    pub fn turn(&mut self, forward: bool) {
        if self.can_turn(forward) {
            self.selected = if forward {
                self.selected + 1
            } else {
                self.selected - 1
            };
            self.project();
        }
    }
}
