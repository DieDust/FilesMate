//! Bounded, std-only admission/search/selection of actual native PDF metadata.
//! This module never opens a file, extracts text, performs OCR or runs an engine.
//! Unsupported extraction must be reported by the adapter as an error. An empty
//! complete page is valid only after a real native extraction found no text.
use std::{collections::BTreeMap, fmt, mem::size_of};

pub const MAX_PAGES: u32 = 100_000;
pub const MAX_TEXT_BYTES: usize = 256 * 1024;
pub const MAX_GLYPHS: usize = 8192;
pub const MAX_QUERY_BYTES: usize = 1024;
pub const MAX_QUERY_SCALARS: usize = 256;
pub const MAX_PAGE_HITS: usize = 256;
pub const MAX_DOCUMENT_HITS: usize = 256;
pub const MAX_DOCUMENT_HIT_RECTANGLES: usize = 64;
pub const MAX_DOCUMENT_RECTANGLES: usize = 8192;
pub const MAX_SNIPPET_BYTES: usize = 256;
pub const MAX_HIT_RECTANGLES: usize = 512;
pub const MAX_SELECTION_RECTANGLES: usize = 2048;
pub const MAX_COPY_BYTES: usize = 64 * 1024;
pub const MAX_OUTLINE_NODES: usize = 2048;
pub const MAX_OUTLINE_DEPTH: usize = 16;
pub const MAX_TITLE_BYTES: usize = 512;
pub const MAX_OUTLINE_TITLE_BYTES: usize = 256 * 1024;
pub const MAX_RETAINED_BYTES: usize = 2 * 1024 * 1024;

/// Owner-bound identity/version, not an authority to open a path. The transport
/// still checks the read-only source lease and exact file identity/version.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Identity {
    pub volume: u64,
    pub object: u64,
    pub revision: u64,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}
/// Normalized top-left page coordinates before user-added rotation. The adapter
/// applies the PDF's intrinsic page rotation/crop exactly as its raster engine.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}
impl Rect {
    pub fn valid(self) -> bool {
        unit(self.left)
            && unit(self.top)
            && unit(self.right)
            && unit(self.bottom)
            && self.left < self.right
            && self.top < self.bottom
    }
    pub fn rotate(self, degrees: u16) -> Result<Self, Error> {
        if !self.valid() {
            return Err(Error::InvalidRect);
        }
        Ok(match degrees {
            0 => self,
            90 => Self {
                left: 1. - self.bottom,
                top: self.left,
                right: 1. - self.top,
                bottom: self.right,
            },
            180 => Self {
                left: 1. - self.right,
                top: 1. - self.bottom,
                right: 1. - self.left,
                bottom: 1. - self.top,
            },
            270 => Self {
                left: self.top,
                top: 1. - self.right,
                right: self.bottom,
                bottom: 1. - self.left,
            },
            _ => return Err(Error::InvalidRotation),
        })
    }
    fn distance_squared(self, point: Point) -> f32 {
        let x = (self.left - point.x).max(0.).max(point.x - self.right);
        let y = (self.top - point.y).max(0.).max(point.y - self.bottom);
        x * x + y * y
    }
}
/// One Unicode scalar's UTF-8 byte range plus its native character index.
/// Generated spaces/newlines or a clipped/unavailable glyph may have no box;
/// inventing a page-wide rectangle to replace missing geometry is forbidden.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glyph {
    pub native_index: u32,
    pub start: u32,
    pub end: u32,
    pub rect: Option<Rect>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct PageText {
    pub document: Identity,
    pub page: u32,
    pub pages: u32,
    pub width_dip: f32,
    pub height_dip: f32,
    pub text: String,
    pub glyphs: Vec<Glyph>,
    /// False means native extraction was bounded/truncated or could not map all
    /// source characters. It is not a successful whole-page completeness claim.
    pub complete: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Case {
    Sensitive,
    AsciiInsensitive,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query {
    pub text: String,
    pub case: Case,
}
impl Query {
    pub fn new(text: impl Into<String>, case: Case) -> Result<Self, Error> {
        let query = Self {
            text: text.into(),
            case,
        };
        query.validate()?;
        Ok(query)
    }
    pub fn validate(&self) -> Result<(), Error> {
        if self.text.is_empty()
            || self.text.len() > MAX_QUERY_BYTES
            || self.text.chars().count() > MAX_QUERY_SCALARS
            || self.text.contains('\0')
        {
            return Err(Error::InvalidQuery);
        }
        Ok(())
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub page: u32,
    pub start: u32,
    pub end: u32,
    pub rectangles: Vec<Rect>,
    pub geometry_complete: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub struct SearchPage {
    pub document: Identity,
    pub page: u32,
    pub hits: Vec<Hit>,
    pub limited: bool,
    pub source_complete: bool,
}
/// A genuine hit from the whole-document native scan. Offsets use the same
/// scalar-to-UTF-8 conversion as PageText, but can lie beyond its bounded local
/// extraction. Hosts must not manufacture a local selection for unloaded bytes.
#[derive(Clone, Debug, PartialEq)]
pub struct DocumentHit {
    pub page: u32,
    pub start: u32,
    pub end: u32,
    pub rectangles: Vec<Rect>,
    pub geometry_complete: bool,
    pub snippet: String,
}
#[derive(Clone, Debug, PartialEq)]
pub struct DocumentSearch {
    pub document: Identity,
    pub query: Query,
    pub pages: u32,
    /// Number of pages whose complete native character stream was visited.
    /// A timed-out current page is discarded, including its uncommitted hits.
    pub scanned_pages: u32,
    pub hits: Vec<DocumentHit>,
    /// True only when every page was scanned without extraction/hit limits.
    pub complete: bool,
    pub limited: bool,
    /// All scanned native characters mapped to valid Unicode. A false value
    /// must never be presented as an exhaustive no-match result.
    pub source_complete: bool,
}
impl DocumentSearch {
    pub fn retained_bytes(&self) -> usize {
        size_of::<Self>()
            .saturating_add(self.query.text.capacity())
            .saturating_add(self.hits.capacity().saturating_mul(size_of::<DocumentHit>()))
            .saturating_add(self.hits.iter().fold(0usize, |bytes, hit| {
                bytes.saturating_add(hit.snippet.capacity()).saturating_add(
                    hit.rectangles.capacity().saturating_mul(size_of::<Rect>()),
                )
            }))
    }
    pub fn validate_for(&self, document: Identity, query: &Query) -> Result<(), Error> {
        if self.document != document {
            return Err(Error::IdentityMismatch);
        }
        if &self.query != query {
            return Err(Error::InvalidQuery);
        }
        self.validate()
    }
    pub fn validate(&self) -> Result<(), Error> {
        self.query.validate()?;
        if self.pages == 0 || self.pages > MAX_PAGES || self.scanned_pages > self.pages {
            return Err(Error::InvalidPage);
        }
        if self.complete != (!self.limited && self.source_complete && self.scanned_pages == self.pages)
            || (!self.complete && !self.limited)
        {
            return Err(Error::InvalidSearch);
        }
        if self.hits.len() > MAX_DOCUMENT_HITS || self.retained_bytes() > MAX_RETAINED_BYTES {
            return Err(Error::SearchLimit);
        }
        let mut previous: Option<(u32, u32)> = None;
        let mut rectangles = 0usize;
        for hit in &self.hits {
            if hit.page >= self.scanned_pages || hit.start >= hit.end
                || hit.end - hit.start != self.query.text.len() as u32
                || previous.is_some_and(|(page, end)| hit.page < page || (hit.page == page && hit.start < end))
            {
                return Err(Error::InvalidRange);
            }
            if hit.snippet.len() > MAX_SNIPPET_BYTES || hit.snippet.contains('\0')
                || hit.rectangles.len() > MAX_DOCUMENT_HIT_RECTANGLES
            {
                return Err(Error::SearchLimit);
            }
            if hit.rectangles.iter().any(|rect| !rect.valid())
                || (hit.geometry_complete && hit.rectangles.is_empty())
            {
                return Err(Error::InvalidRect);
            }
            rectangles = rectangles.saturating_add(hit.rectangles.len());
            if rectangles > MAX_DOCUMENT_RECTANGLES {
                return Err(Error::SearchLimit);
            }
            previous = Some((hit.page, hit.end));
        }
        Ok(())
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Position {
    pub page: u32,
    pub byte: u32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub document: Identity,
    pub anchor: Position,
    pub focus: Position,
}
#[derive(Clone, Debug, PartialEq)]
pub struct SelectedPage {
    pub document: Identity,
    pub page: u32,
    pub start: u32,
    pub end: u32,
    pub text: String,
    pub rectangles: Vec<Rect>,
    pub geometry_complete: bool,
    pub geometry_limited: bool,
    pub text_limited: bool,
    pub source_complete: bool,
}
impl PageText {
    pub fn retained_bytes(&self) -> usize {
        size_of::<Self>()
            .saturating_add(self.text.capacity())
            .saturating_add(self.glyphs.capacity().saturating_mul(size_of::<Glyph>()))
    }
    pub fn validate(&self) -> Result<(), Error> {
        if self.pages == 0
            || self.pages > MAX_PAGES
            || self.page >= self.pages
            || !native_size(self.width_dip)
            || !native_size(self.height_dip)
        {
            return Err(Error::InvalidPage);
        }
        if self.text.len() > MAX_TEXT_BYTES {
            return Err(Error::TextLimit);
        }
        if self.text.contains('\0') {
            return Err(Error::InvalidGlyph);
        }
        if self.glyphs.len() > MAX_GLYPHS {
            return Err(Error::GlyphLimit);
        }
        if self.retained_bytes() > MAX_RETAINED_BYTES {
            return Err(Error::RetainedLimit);
        }
        let mut end = 0usize;
        let mut native = None;
        for glyph in &self.glyphs {
            let (start, next) = (glyph.start as usize, glyph.end as usize);
            if start != end
                || next <= start
                || next > self.text.len()
                || !self.text.is_char_boundary(start)
                || !self.text.is_char_boundary(next)
                || self.text[start..next].chars().count() != 1
                || native.is_some_and(|previous| glyph.native_index <= previous)
            {
                return Err(Error::InvalidGlyph);
            }
            if glyph.rect.is_some_and(|rect| !rect.valid()) {
                return Err(Error::InvalidRect);
            }
            end = next;
            native = Some(glyph.native_index);
        }
        if end != self.text.len() {
            return Err(Error::InvalidGlyph);
        }
        Ok(())
    }
    /// Literal, nonoverlapping UTF-8 search. ASCII-insensitive mode folds ASCII
    /// letters only; it does not claim Unicode normalization or full case folding.
    /// KMP bounds scanning to O(page bytes + query bytes). Cancellation is checked
    /// at entry, every 256 source bytes and before collecting hit rectangles.
    pub fn search(
        &self,
        query: &Query,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<SearchPage, Error> {
        self.validate()?;
        query.validate()?;
        check(&mut cancelled)?;
        let needle: Vec<u8> = query
            .text
            .bytes()
            .map(|byte| fold(byte, query.case))
            .collect();
        let mut prefix = vec![0usize; needle.len()];
        let mut matched = 0;
        for index in 1..needle.len() {
            while matched > 0 && needle[index] != needle[matched] {
                matched = prefix[matched - 1];
            }
            if needle[index] == needle[matched] {
                matched += 1;
            }
            prefix[index] = matched;
        }
        let mut hits = Vec::new();
        let mut limited = false;
        matched = 0;
        for (index, byte) in self.text.bytes().enumerate() {
            if index % 256 == 0 {
                check(&mut cancelled)?;
            }
            let byte = fold(byte, query.case);
            while matched > 0 && byte != needle[matched] {
                matched = prefix[matched - 1];
            }
            if byte == needle[matched] {
                matched += 1;
            }
            if matched == needle.len() {
                let start = index + 1 - needle.len();
                let end = index + 1;
                if hits.len() == MAX_PAGE_HITS {
                    limited = true;
                    break;
                }
                check(&mut cancelled)?;
                let geometry = self.rectangles(start, end, MAX_HIT_RECTANGLES, &mut cancelled)?;
                hits.push(Hit {
                    page: self.page,
                    start: start as u32,
                    end: end as u32,
                    rectangles: geometry.rectangles,
                    geometry_complete: geometry.complete && !geometry.limited,
                });
                matched = 0;
            }
        }
        check(&mut cancelled)?;
        Ok(SearchPage {
            document: self.document,
            page: self.page,
            hits,
            limited,
            source_complete: self.complete,
        })
    }
    /// The caller converts a displayed pointer through its existing inverse
    /// rotation/zoom transform first. This maps horizontal caret placement to
    /// nearest actual glyph geometry, not OCR or a fabricated character grid.
    pub fn hit_test(&self, point: Point) -> Result<Option<Position>, Error> {
        self.validate()?;
        if !unit(point.x) || !unit(point.y) {
            return Err(Error::InvalidPoint);
        }
        let glyph = self
            .glyphs
            .iter()
            .filter_map(|glyph| glyph.rect.map(|rect| (glyph, rect)))
            .min_by(|(_, a), (_, b)| {
                a.distance_squared(point)
                    .total_cmp(&b.distance_squared(point))
            });
        Ok(glyph.map(|(glyph, rect)| Position {
            page: self.page,
            byte: if point.x > (rect.left + rect.right) * 0.5 {
                glyph.end
            } else {
                glyph.start
            },
        }))
    }
    /// Applies the intersection of a possibly reversed cross-page selection.
    /// Clipboard writes and concatenation across unloaded pages remain host work.
    pub fn selected(
        &self,
        selection: Selection,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<Option<SelectedPage>, Error> {
        self.validate()?;
        check(&mut cancelled)?;
        if selection.document != self.document {
            return Err(Error::IdentityMismatch);
        }
        let (first, last) = if selection.anchor <= selection.focus {
            (selection.anchor, selection.focus)
        } else {
            (selection.focus, selection.anchor)
        };
        if first.page >= self.pages
            || last.page >= self.pages
            || first.byte as usize > MAX_TEXT_BYTES
            || last.byte as usize > MAX_TEXT_BYTES
        {
            return Err(Error::InvalidRange);
        }
        if self.page < first.page || self.page > last.page {
            return Ok(None);
        }
        let start = if self.page == first.page {
            first.byte as usize
        } else {
            0
        };
        let end = if self.page == last.page {
            last.byte as usize
        } else {
            self.text.len()
        };
        if start > end
            || end > self.text.len()
            || !self.text.is_char_boundary(start)
            || !self.text.is_char_boundary(end)
        {
            return Err(Error::InvalidRange);
        }
        if start == end {
            return Ok(None);
        }
        let geometry = self.rectangles(start, end, MAX_SELECTION_RECTANGLES, &mut cancelled)?;
        let mut copy_end = end.min(start.saturating_add(MAX_COPY_BYTES));
        while !self.text.is_char_boundary(copy_end) {
            copy_end -= 1;
        }
        check(&mut cancelled)?;
        Ok(Some(SelectedPage {
            document: self.document,
            page: self.page,
            start: start as u32,
            end: end as u32,
            text: self.text[start..copy_end].to_owned(),
            rectangles: geometry.rectangles,
            geometry_complete: geometry.complete && !geometry.limited,
            geometry_limited: geometry.limited,
            text_limited: copy_end < end,
            source_complete: self.complete,
        }))
    }
    fn rectangles(
        &self,
        start: usize,
        end: usize,
        limit: usize,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<Geometry, Error> {
        let first = self
            .glyphs
            .partition_point(|glyph| glyph.end as usize <= start);
        let mut result = Geometry {
            rectangles: Vec::new(),
            complete: true,
            limited: false,
        };
        for (index, glyph) in self.glyphs[first..]
            .iter()
            .take_while(|glyph| (glyph.start as usize) < end)
            .enumerate()
        {
            if index % 64 == 0 {
                check(cancelled)?;
            }
            if let Some(rect) = glyph.rect {
                if result.rectangles.len() == limit {
                    result.limited = true;
                    break;
                }
                result.rectangles.push(rect);
            } else {
                result.complete = false;
            }
        }
        Ok(result)
    }
}
struct Geometry {
    rectangles: Vec<Rect>,
    complete: bool,
    limited: bool,
}

/// Only internal document destinations are representable. URI/Launch/remote or
/// embedded-file actions must never become an executable model field.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Destination {
    pub page: u32,
    pub x: Option<f32>,
    pub y: Option<f32>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct OutlineNode {
    pub id: u32,
    pub parent: Option<u32>,
    pub title: String,
    pub destination: Option<Destination>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Outline {
    pub document: Identity,
    pub pages: u32,
    pub nodes: Vec<OutlineNode>,
    pub complete: bool,
}
impl Outline {
    pub fn retained_bytes(&self) -> usize {
        self.nodes.iter().fold(
            size_of::<Self>().saturating_add(
                self.nodes
                    .capacity()
                    .saturating_mul(size_of::<OutlineNode>()),
            ),
            |bytes, node| bytes.saturating_add(node.title.capacity()),
        )
    }
    pub fn validate(&self) -> Result<(), Error> {
        if self.pages == 0 || self.pages > MAX_PAGES {
            return Err(Error::InvalidPage);
        }
        if self.nodes.len() > MAX_OUTLINE_NODES {
            return Err(Error::OutlineLimit);
        }
        if self.retained_bytes() > MAX_RETAINED_BYTES {
            return Err(Error::RetainedLimit);
        }
        let mut depths = BTreeMap::new();
        let mut title_bytes = 0usize;
        for node in &self.nodes {
            title_bytes = title_bytes.saturating_add(node.title.len());
            if node.title.len() > MAX_TITLE_BYTES || title_bytes > MAX_OUTLINE_TITLE_BYTES {
                return Err(Error::OutlineLimit);
            }
            if node.title.contains('\0') || depths.contains_key(&node.id) {
                return Err(Error::InvalidOutline);
            }
            // Parent-before-child order rejects cycles, missing parents and
            // self-links without recursion or pointer chasing from native data.
            let depth = match node.parent {
                Some(parent) => depths.get(&parent).copied().ok_or(Error::InvalidOutline)? + 1,
                None => 1usize,
            };
            if depth > MAX_OUTLINE_DEPTH {
                return Err(Error::OutlineLimit);
            }
            if let Some(destination) = node.destination {
                if destination.page >= self.pages
                    || destination.x.is_some_and(|x| !unit(x))
                    || destination.y.is_some_and(|y| !unit(y))
                {
                    return Err(Error::InvalidDestination);
                }
            }
            depths.insert(node.id, depth);
        }
        Ok(())
    }
    pub fn destination(&self, id: u32) -> Result<Option<Destination>, Error> {
        self.validate()?;
        Ok(self
            .nodes
            .iter()
            .find(|node| node.id == id)
            .and_then(|node| node.destination))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Unsupported,
    InvalidPage,
    TextLimit,
    GlyphLimit,
    InvalidGlyph,
    InvalidRect,
    InvalidPoint,
    InvalidRange,
    IdentityMismatch,
    InvalidQuery,
    InvalidSearch,
    SearchLimit,
    Cancelled,
    OutlineLimit,
    InvalidOutline,
    InvalidDestination,
    InvalidRotation,
    RetainedLimit,
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PDF text model: {self:?}")
    }
}
impl std::error::Error for Error {}
fn unit(value: f32) -> bool {
    value.is_finite() && (0.0..=1.0).contains(&value)
}
fn native_size(value: f32) -> bool {
    value.is_finite() && value > 0. && value <= 1_000_000.
}
fn fold(byte: u8, case: Case) -> u8 {
    if case == Case::AsciiInsensitive {
        byte.to_ascii_lowercase()
    } else {
        byte
    }
}
fn check(cancelled: &mut impl FnMut() -> bool) -> Result<(), Error> {
    if cancelled() {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn identity() -> Identity {
        Identity {
            volume: 1,
            object: 2,
            revision: 3,
        }
    }
    fn page(text: &str) -> PageText {
        let mut glyphs = Vec::new();
        for (index, (start, ch)) in text.char_indices().enumerate() {
            let left = (index % 80) as f32 / 100.;
            let top = (index / 80) as f32 / 120.;
            glyphs.push(Glyph {
                native_index: index as u32,
                start: start as u32,
                end: (start + ch.len_utf8()) as u32,
                rect: (!ch.is_whitespace()).then_some(Rect {
                    left,
                    top,
                    right: left + 0.008,
                    bottom: top + 0.006,
                }),
            });
        }
        PageText {
            document: identity(),
            page: 0,
            pages: 3,
            width_dip: 800.,
            height_dip: 1100.,
            text: text.into(),
            glyphs,
            complete: true,
        }
    }
    #[test]
    fn admission_rejects_split_unicode_ranges_nonfinite_boxes_and_unmapped_text() {
        assert_eq!(page("\0").validate(), Err(Error::InvalidGlyph));
        let good = page("中A😀");
        good.validate().unwrap();
        let mut bad = good.clone();
        bad.glyphs[0].end = 1;
        assert_eq!(bad.validate(), Err(Error::InvalidGlyph));
        let mut bad = good.clone();
        bad.glyphs[1].native_index = 0;
        assert_eq!(bad.validate(), Err(Error::InvalidGlyph));
        let mut bad = good.clone();
        bad.glyphs[0].rect.as_mut().unwrap().left = f32::NAN;
        assert_eq!(bad.validate(), Err(Error::InvalidRect));
        let mut bad = good.clone();
        bad.glyphs.pop();
        assert_eq!(bad.validate(), Err(Error::InvalidGlyph));
        let mut bad = good;
        bad.width_dip = f32::INFINITY;
        assert_eq!(bad.validate(), Err(Error::InvalidPage));
    }
    #[test]
    fn mixed_unicode_search_returns_utf8_offsets_and_real_glyph_rectangles() {
        let source = page("ABC 中文😀 abc 中文😀");
        let result = source
            .search(&Query::new("中文😀", Case::Sensitive).unwrap(), || {
                false
            })
            .unwrap();
        assert_eq!(result.hits.len(), 2);
        assert_eq!((result.hits[0].start, result.hits[0].end), (4, 14));
        assert!(
            result
                .hits
                .iter()
                .all(
                    |hit| &source.text[hit.start as usize..hit.end as usize] == "中文😀"
                        && hit.rectangles.len() == 3
                )
        );
        assert_eq!(result.hits[0].rectangles[0], source.glyphs[4].rect.unwrap());
        assert_eq!(
            source
                .search(&Query::new("aBc", Case::AsciiInsensitive).unwrap(), || {
                    false
                })
                .unwrap()
                .hits
                .len(),
            2
        );
        assert_eq!(
            page("Éé")
                .search(&Query::new("É", Case::AsciiInsensitive).unwrap(), || false)
                .unwrap()
                .hits
                .len(),
            1
        );
    }
    #[test]
    fn search_is_nonoverlapping_and_exposes_limits_and_cancel_instead_of_false_empty_success() {
        assert_eq!(
            page("aaaaa")
                .search(&Query::new("aa", Case::Sensitive).unwrap(), || false)
                .unwrap()
                .hits
                .len(),
            2
        );
        let source = page(&"a".repeat(400));
        let query = Query::new("a", Case::Sensitive).unwrap();
        let result = source.search(&query, || false).unwrap();
        assert_eq!(result.hits.len(), MAX_PAGE_HITS);
        assert!(result.limited);
        assert_eq!(source.search(&query, || true), Err(Error::Cancelled));
        let mut checks = 0;
        let long = page(&"x".repeat(4000));
        assert_eq!(
            long.search(&Query::new("absent", Case::Sensitive).unwrap(), || {
                checks += 1;
                checks > 3
            }),
            Err(Error::Cancelled)
        );
        assert!(Query::new("", Case::Sensitive).is_err());
        assert!(Query::new("中".repeat(MAX_QUERY_SCALARS + 1), Case::Sensitive).is_err());
    }
    #[test]
    fn reversed_cross_page_selection_preserves_unicode_and_rejects_other_document() {
        let source = page("A中😀Z");
        let selection = Selection {
            document: identity(),
            anchor: Position { page: 1, byte: 2 },
            focus: Position { page: 0, byte: 1 },
        };
        let chosen = source.selected(selection, || false).unwrap().unwrap();
        assert_eq!(chosen.text, "中😀Z");
        assert_eq!((chosen.start, chosen.end), (1, 9));
        let reversed = Selection {
            anchor: selection.focus,
            focus: selection.anchor,
            ..selection
        };
        assert_eq!(
            source.selected(reversed, || false).unwrap().unwrap(),
            chosen
        );
        assert_eq!(
            source.selected(
                Selection {
                    document: Identity {
                        revision: 4,
                        ..identity()
                    },
                    ..selection
                },
                || false
            ),
            Err(Error::IdentityMismatch)
        );
        assert_eq!(
            source.selected(
                Selection {
                    focus: Position { page: 0, byte: 2 },
                    anchor: Position { page: 0, byte: 8 },
                    ..selection
                },
                || false
            ),
            Err(Error::InvalidRange)
        );
    }
    #[test]
    fn missing_geometry_and_partial_extraction_are_explicit_and_never_fabricated() {
        let mut source = page("A B");
        source.complete = false;
        let result = source
            .search(&Query::new(" ", Case::Sensitive).unwrap(), || false)
            .unwrap();
        assert!(!result.source_complete);
        assert!(result.hits[0].rectangles.is_empty());
        assert!(!result.hits[0].geometry_complete);
        let blank = page("");
        blank.validate().unwrap();
        assert!(blank.hit_test(Point { x: 0.5, y: 0.5 }).unwrap().is_none());
        assert!(
            blank
                .search(&Query::new("A", Case::Sensitive).unwrap(), || false)
                .unwrap()
                .hits
                .is_empty()
        );
    }
    #[test]
    fn hit_testing_uses_native_rectangles_and_normalized_rotation_roundtrips() {
        let source = page("中A");
        let first = source.glyphs[0].rect.unwrap();
        assert_eq!(
            source
                .hit_test(Point {
                    x: first.left + 0.001,
                    y: first.top + 0.001
                })
                .unwrap(),
            Some(Position { page: 0, byte: 0 })
        );
        assert_eq!(
            source
                .hit_test(Point {
                    x: first.right - 0.001,
                    y: first.top + 0.001
                })
                .unwrap(),
            Some(Position { page: 0, byte: 3 })
        );
        let rect = Rect {
            left: 0.1,
            top: 0.2,
            right: 0.3,
            bottom: 0.4,
        };
        let back = rect.rotate(90).unwrap().rotate(270).unwrap();
        assert!(
            (back.left - rect.left).abs() < 0.00001 && (back.bottom - rect.bottom).abs() < 0.00001
        );
        assert_eq!(rect.rotate(45), Err(Error::InvalidRotation));
    }
    #[test]
    fn outline_admission_rejects_cycles_external_shaped_destinations_and_duplicate_ids() {
        let outline = Outline {
            document: identity(),
            pages: 3,
            complete: true,
            nodes: vec![
                OutlineNode {
                    id: 7,
                    parent: None,
                    title: "目录".into(),
                    destination: None,
                },
                OutlineNode {
                    id: 9,
                    parent: Some(7),
                    title: "第一章".into(),
                    destination: Some(Destination {
                        page: 2,
                        x: None,
                        y: Some(0.2),
                    }),
                },
            ],
        };
        outline.validate().unwrap();
        assert_eq!(outline.destination(9).unwrap().unwrap().page, 2);
        assert!(outline.destination(7).unwrap().is_none());
        let mut bad = outline.clone();
        bad.nodes[0].parent = Some(9);
        assert_eq!(bad.validate(), Err(Error::InvalidOutline));
        let mut bad = outline.clone();
        bad.nodes[1].id = 7;
        assert_eq!(bad.validate(), Err(Error::InvalidOutline));
        let mut bad = outline.clone();
        bad.nodes[1].destination.as_mut().unwrap().page = 3;
        assert_eq!(bad.validate(), Err(Error::InvalidDestination));
        let mut bad = outline;
        bad.nodes[1].destination.as_mut().unwrap().y = Some(f32::INFINITY);
        assert_eq!(bad.validate(), Err(Error::InvalidDestination));
    }
    #[test]
    fn outline_depth_and_aggregate_titles_are_bounded_without_recursive_walks() {
        let mut outline = Outline {
            document: identity(),
            pages: 1,
            nodes: Vec::new(),
            complete: false,
        };
        for id in 0..MAX_OUTLINE_DEPTH as u32 {
            outline.nodes.push(OutlineNode {
                id,
                parent: id.checked_sub(1),
                title: "part".into(),
                destination: None,
            });
        }
        outline.validate().unwrap();
        outline.nodes.push(OutlineNode {
            id: 99,
            parent: Some(MAX_OUTLINE_DEPTH as u32 - 1),
            title: "deep".into(),
            destination: None,
        });
        assert_eq!(outline.validate(), Err(Error::OutlineLimit));
        outline.nodes = (0..600)
            .map(|id| OutlineNode {
                id,
                parent: None,
                title: "a".repeat(MAX_TITLE_BYTES),
                destination: None,
            })
            .collect();
        assert_eq!(outline.validate(), Err(Error::OutlineLimit));
    }
    #[test]
    fn selection_geometry_cap_is_explicit_without_losing_copied_text() {
        let source = page(&"a".repeat(3000));
        let selection = Selection {
            document: identity(),
            anchor: Position { page: 0, byte: 0 },
            focus: Position {
                page: 0,
                byte: 3000,
            },
        };
        let selected = source.selected(selection, || false).unwrap().unwrap();
        assert_eq!(selected.text.len(), 3000);
        assert_eq!(selected.rectangles.len(), MAX_SELECTION_RECTANGLES);
        assert!(selected.geometry_limited);
        assert!(!selected.geometry_complete);
        assert!(!selected.text_limited);
    }
    fn document_search() -> DocumentSearch {
        DocumentSearch {
            document: identity(), query: Query::new("AB", Case::Sensitive).unwrap(),
            pages: 139, scanned_pages: 139, hits: Vec::new(),
            complete: true, limited: false, source_complete: true,
        }
    }
    fn document_hit(page: u32, start: u32) -> DocumentHit {
        DocumentHit { page, start, end: start + 2,
            rectangles: vec![Rect { left: 0.1, top: 0.2, right: 0.3, bottom: 0.4 }],
            geometry_complete: true, snippet: "actual AB context".into() }
    }
    #[test]
    fn document_no_match_requires_every_page_and_explicit_partial_status() {
        let good = document_search(); good.validate().unwrap();
        let mut partial = good.clone(); partial.scanned_pages = 138;
        assert_eq!(partial.validate(), Err(Error::InvalidSearch));
        partial.complete = false; partial.limited = true;
        partial.validate().unwrap(); assert!(partial.hits.is_empty());
        partial.limited = false;
        assert_eq!(partial.validate(), Err(Error::InvalidSearch));
        let mut unmapped = good; unmapped.source_complete = false;
        assert_eq!(unmapped.validate(), Err(Error::InvalidSearch));
        unmapped.complete = false; unmapped.limited = true; unmapped.validate().unwrap();
    }
    #[test]
    fn document_late_page_and_beyond_local_text_prefix_keep_real_offsets_and_identity() {
        let mut result = document_search();
        result.hits = vec![document_hit(0, 2), document_hit(138, 60_000)];
        result.validate_for(identity(), &result.query).unwrap();
        assert!(result.hits[1].start as usize > MAX_GLYPHS);
        assert!(result.retained_bytes() >= result.hits[1].snippet.len());
        assert_eq!(result.validate_for(Identity { revision: 99, ..identity() }, &result.query), Err(Error::IdentityMismatch));
        assert_eq!(result.validate_for(identity(), &Query::new("CD", Case::Sensitive).unwrap()), Err(Error::InvalidQuery));
        result.hits[1].page = 139;
        assert_eq!(result.validate(), Err(Error::InvalidRange));
    }
    #[test]
    fn document_admission_rejects_reordered_overlapping_ranges_and_fake_geometry() {
        let mut result = document_search();
        result.hits = vec![document_hit(2, 8), document_hit(2, 9)];
        assert_eq!(result.validate(), Err(Error::InvalidRange));
        result.hits[1] = document_hit(1, 2);
        assert_eq!(result.validate(), Err(Error::InvalidRange));
        result.hits = vec![document_hit(2, 8)];
        result.hits[0].rectangles[0].left = f32::NAN;
        assert_eq!(result.validate(), Err(Error::InvalidRect));
        result.hits[0].rectangles.clear();
        assert_eq!(result.validate(), Err(Error::InvalidRect));
        result.hits[0].geometry_complete = false; result.validate().unwrap();
    }
    #[test]
    fn document_hit_snippet_and_aggregate_geometry_caps_are_admitted_explicitly() {
        let mut result = document_search();
        result.hits = (0..MAX_DOCUMENT_HITS).map(|i| document_hit(0, i as u32 * 2)).collect();
        result.complete = false; result.limited = true;
        result.validate().unwrap();
        result.hits.push(document_hit(1, 0));
        assert_eq!(result.validate(), Err(Error::SearchLimit));
        result.hits.pop();
        result.hits[0].snippet = "x".repeat(MAX_SNIPPET_BYTES + 1);
        assert_eq!(result.validate(), Err(Error::SearchLimit));
        result.hits[0].snippet.clear();
        for hit in &mut result.hits { hit.rectangles = vec![hit.rectangles[0]; MAX_DOCUMENT_HIT_RECTANGLES]; }
        assert_eq!(result.validate(), Err(Error::SearchLimit));
    }
}
