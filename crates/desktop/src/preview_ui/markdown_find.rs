use fm_application::preview_model::markdown::{BlockKind, Document, Span, SpanKind};
use fm_contracts::ThemeSnapshot;
use gpui::{App, HighlightStyle, ScrollHandle, StyledText, TextLayout, TextRun, Window, point, px, rgb};
use std::{collections::BTreeMap, ops::Range, sync::Arc};

use super::super::text_reader::FindMatches;

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Unit {
    Block(usize),
    Cell(usize, usize),
    Caption(usize),
}

pub(super) fn embedded_image(document: &Document, span: &Span) -> Option<usize> {
    if !matches!(span.kind, SpanKind::ImageAlt { .. }) {
        return None;
    }
    document.images.iter().position(|image| image.range == span.range)
}

pub(super) struct Projection {
    pub source: Arc<str>,
    ranges: BTreeMap<Unit, Range<usize>>,
}

impl Projection {
    pub fn new(document: &Document) -> Self {
        let mut builder = ProjectionBuilder::default();
        for (index, block) in document.blocks.iter().enumerate() {
            match &block.kind {
                BlockKind::TableRow { cells, .. } => {
                    for (column, cell) in cells.iter().enumerate() {
                        builder.spans(document, Unit::Cell(index, column), &cell.spans);
                    }
                }
                BlockKind::Code { text, .. } => {
                    builder.unit(Unit::Block(index), [text.trim_end_matches(['\r', '\n'])]);
                }
                BlockKind::Rule => {}
                _ => builder.spans(document, Unit::Block(index), &block.spans),
            }
        }
        Self { source: builder.source.into(), ranges: builder.ranges }
    }
    pub fn block_at(&self, byte: usize, document: &Document) -> Option<usize> {
        let (unit, _) = self.ranges.iter().find(|(_, range)| range.contains(&byte))?;
        match *unit {
            Unit::Block(index) | Unit::Cell(index, _) => Some(index),
            Unit::Caption(source) => document.blocks.partition_point(|block| block.range.start <= source).checked_sub(1),
        }
    }
}

#[derive(Default)]
struct ProjectionBuilder {
    source: String,
    ranges: BTreeMap<Unit, Range<usize>>,
}

impl ProjectionBuilder {
    fn unit<'a>(&mut self, key: Unit, parts: impl IntoIterator<Item = &'a str>) {
        let start = self.source.len();
        self.source.extend(parts);
        if self.source.len() > start {
            self.ranges.insert(key, start..self.source.len());
            self.source.push('\n');
        }
    }

    fn spans(&mut self, document: &Document, key: Unit, spans: &[Span]) {
        self.unit(key, spans.iter().filter(|span| embedded_image(document, span).is_none())
            .map(|span| span.text.as_ref()));
        for span in spans.iter().filter(|span| embedded_image(document, span).is_some()) {
            self.unit(Unit::Caption(span.range.start), [span.text.as_ref()]);
        }
    }
}

pub(super) struct Paint<'a> {
    pub projection: Option<&'a Projection>,
    pub matches: FindMatches,
    pub jump: Option<(TextLayout, usize, Option<ScrollHandle>)>,
}

impl Paint<'_> {
    fn hits(&self, unit: Unit) -> impl Iterator<Item = (Range<usize>, bool)> + '_ {
        let range = self.projection.and_then(|projection| projection.ranges.get(&unit));
        let first = range.map_or(self.matches.hits.len(), |range| {
            self.matches.hits.partition_point(|hit| hit.end <= range.start)
        });
        self.matches.hits.iter().enumerate().skip(first).map_while(move |(index, hit)| {
            let range = range.filter(|range| hit.start < range.end)?;
            let start = hit.start.saturating_sub(range.start);
            let end = hit.end.min(range.end) - range.start;
            Some((start..end, self.matches.active == Some(index)))
        })
    }

    fn fill(theme: &ThemeSnapshot, active: bool) -> u32 {
        if active { theme.selected }
        else { crate::ui_style::blend(theme.accent, theme.panel, 0.14) }
    }

    pub fn highlights(&self, unit: Unit, theme: &ThemeSnapshot) -> Vec<(Range<usize>, HighlightStyle)> {
        self.hits(unit).map(|(range, active)| (range, HighlightStyle {
            background_color: Some(rgb(Self::fill(theme, active)).into()), ..Default::default()
        })).collect()
    }

    pub fn runs(&self, unit: Unit, runs: Vec<TextRun>, theme: &ThemeSnapshot) -> Vec<TextRun> {
        let mut hits = self.hits(unit).peekable();
        if hits.peek().is_none() {
            return runs;
        }
        let mut marked = Vec::with_capacity(runs.len());
        let mut offset = 0;
        for run in runs {
            let end = offset + run.len;
            while let Some((range, active)) = hits.peek() {
                if range.start >= end {
                    break;
                }
                if offset < range.start {
                    marked.push(TextRun { len: range.start - offset, ..run.clone() });
                    offset = range.start;
                }
                let stop = range.end.min(end);
                let fill = Self::fill(theme, *active);
                let ink = super::colors::readable(theme.text, fill, 4.5);
                marked.push(TextRun {
                    len: stop - offset, background_color: Some(rgb(fill).into()), color: rgb(ink).into(), ..run.clone()
                });
                offset = stop;
                if offset == range.end {
                    hits.next();
                }
            }
            if offset < end {
                marked.push(TextRun { len: end - offset, ..run });
                offset = end;
            }
        }
        marked
    }

    pub fn track(&mut self, unit: Unit, text: StyledText, horizontal: Option<&ScrollHandle>) -> StyledText {
        if let Some(byte) = self.matches.jump
            && let Some(range) = self.projection.and_then(|projection| projection.ranges.get(&unit))
            && range.contains(&byte)
        {
            self.jump = Some((text.layout().clone(), byte - range.start, horizontal.cloned()));
        }
        text
    }

    pub fn scroll_to_match(self, vertical: &ScrollHandle, w: &mut Window, _cx: &mut App) {
        self.scroll_to_match_in(super::ReadingScroll::Eager(vertical.clone()), w);
    }

    pub fn scroll_to_match_in(self, vertical: super::ReadingScroll, w: &mut Window) {
        let Some((layout, byte, horizontal)) = self.jump else { return; };
        w.on_next_frame(move |window, _| {
            let Some(point_at_match) = layout.position_for_index(byte) else { return; };
            let viewport = vertical.bounds();
            if point_at_match.y < viewport.top() + px(8.) || point_at_match.y > viewport.bottom() - px(32.) {
                vertical.step(point_at_match.y - viewport.top() - px(20.));
                window.refresh();
            }
            if let Some(horizontal) = horizontal {
                let viewport = horizontal.bounds();
                if point_at_match.x < viewport.left() || point_at_match.x > viewport.right() - px(16.) {
                    let x = (horizontal.offset().x + viewport.left() - point_at_match.x + px(12.))
                        .clamp(-horizontal.max_offset().width, px(0.));
                    horizontal.set_offset(point(x, horizontal.offset().y));
                }
            }
        });
    }
}
