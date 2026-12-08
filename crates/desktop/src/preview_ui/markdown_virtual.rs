use super::*;

const VIRTUAL_BLOCKS: usize = 256;
const TABLE_ROWS: usize = 32;
// The reader scrubber represents progress in the whole document, including
// rows that have yet to be measured by GPUI.
const ROW_STEP: f32 = 40.;

#[derive(Clone)]
pub(crate) struct Rows {
    pub list: ListState,
    starts: Rc<[usize]>,
}

impl Rows {
    pub fn new(document: &Document) -> Option<Self> {
        if document.blocks.len() <= VIRTUAL_BLOCKS && document.source.len() <= 512 * 1024 {
            return None;
        }
        let mut starts = Vec::new();
        let mut block = 0;
        while block < document.blocks.len() {
            starts.push(block);
            block = table_end(document, block, TABLE_ROWS);
        }
        starts.push(block);
        let count = starts.len() - 1 + usize::from(document.render_truncated || document.source_truncated);
        Some(Self { list: ListState::new(count, ListAlignment::Top, px(180.)), starts: starts.into() })
    }
    pub fn top_block(&self) -> usize {
        let row = self.list.logical_scroll_top().item_ix;
        self.starts[row.min(self.starts.len().saturating_sub(2))]
    }
    pub fn block_range(&self, row: usize) -> Option<Range<usize>> {
        Some(*self.starts.get(row)?..*self.starts.get(row + 1)?)
    }
    pub fn jump(&self, block: usize) {
        let item_ix = self.starts.partition_point(|start| *start <= block).saturating_sub(1);
        self.list.scroll_to(ListOffset { item_ix, offset_in_item: px(0.) });
    }
}

pub(super) fn table_end(document: &Document, start: usize, limit: usize) -> usize {
    let mut end = start + 1;
    if matches!(document.blocks[start].kind, BlockKind::TableRow { .. }) {
        while end < document.blocks.len() && end - start < limit
            && matches!(document.blocks[end].kind, BlockKind::TableRow { header: false, .. })
        {
            end += 1;
        }
    }
    end
}

#[derive(Clone)]
pub(crate) enum Scroll {
    Eager(ScrollHandle),
    Virtual(Rows),
}

impl Scroll {
    pub fn bounds(&self) -> Bounds<Pixels> {
        match self {
            Self::Eager(scroll) => scroll.bounds(),
            Self::Virtual(rows) => rows.list.viewport_bounds(),
        }
    }
    pub fn offset(&self) -> Point<Pixels> {
        match self {
            Self::Eager(scroll) => scroll.offset(),
            Self::Virtual(rows) if rows.list.item_count() <= 1 => rows.list.scroll_px_offset_for_scrollbar(),
            Self::Virtual(rows) => {
                let top = rows.list.logical_scroll_top();
                let max = self.max_offset().height;
                let at_end = rows.list.item_count().checked_sub(1).and_then(|last| rows.list.bounds_for_item(last))
                    .is_some_and(|last| last.bottom() <= self.bounds().bottom() + px(1.));
                let y = if at_end && top.item_ix > 0 { max }
                    else { px(top.item_ix as f32 * ROW_STEP) + top.offset_in_item.min(px(ROW_STEP - 1.)) };
                point(px(0.), -y.min(max))
            }
        }
    }
    pub fn max_offset(&self) -> Size<Pixels> {
        match self {
            Self::Eager(scroll) => scroll.max_offset(),
            Self::Virtual(rows) if rows.list.item_count() <= 1 => rows.list.max_offset_for_scrollbar(),
            Self::Virtual(rows) => size(px(0.), px(rows.list.item_count().saturating_sub(1) as f32 * ROW_STEP)),
        }
    }
    pub fn set_offset(&self, offset: Point<Pixels>) {
        match self {
            Self::Eager(scroll) => scroll.set_offset(offset),
            Self::Virtual(rows) if rows.list.item_count() <= 1 => rows.list.set_offset_from_scrollbar(offset),
            Self::Virtual(rows) => {
                let y = -f32::from(offset.y);
                let item_ix = if y >= f32::from(self.max_offset().height) && y > 0. {
                    rows.list.item_count()
                } else {
                    (y / ROW_STEP).max(0.).floor() as usize
                };
                rows.list.scroll_to(ListOffset { item_ix, offset_in_item: px(0.) });
            }
        }
    }
    pub fn step(&self, distance: Pixels) {
        match self {
            Self::Eager(scroll) => {
                let old = scroll.offset();
                scroll.set_offset(point(old.x, (old.y - distance).clamp(-scroll.max_offset().height, px(0.))));
            }
            Self::Virtual(rows) => rows.list.scroll_by(distance),
        }
    }
}
