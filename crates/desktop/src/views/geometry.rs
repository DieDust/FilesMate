//! Source identity and visual placement are separate; list columns fill downwards.
use std::ops::Range;

/// GPUI rounds each measured row in physical pixels. Virtual offsets must use
/// that same height, otherwise fractional-DPI error accumulates over deep lists.
pub fn physical_row_height(height: f32, scale: f32) -> f32 {
    if !height.is_finite() || height <= 0. || !scale.is_finite() || scale <= 0. { return height; }
    let physical = height * scale;
    if !physical.is_finite() { return height; }
    physical.round().max(1.) / scale
}
#[cfg(test)] mod physical_row_tests {
    use super::*;
    #[test] fn fractional_dpi_virtual_and_measured_heights_agree() {
        for scale in [1.,1.25,1.5,1.75,2.,2.25,2.5,3.] {
            let aligned=physical_row_height(27.,scale);
            assert!((aligned*scale-(27.*scale).round()).abs()<0.00001);
        }
        assert!((physical_row_height(27.,1.75)-47./1.75).abs()<0.00001);
    }
    #[test] fn sixty_thousand_row_viewport_demands_the_actual_visible_page() {
        let rows=60000;let source=45000;let measured=47./1.75;
        let mut g=Geometry::default();g.band_height=27.;
        let old_actual=(source as f32*g.band_height/measured).floor()as usize;
        let old=g.viewport_demand(0.,source as f32*g.band_height,480.,rows,128,4);
        assert!(!old.contains(&old_actual),"reproduces the missing page under fractional DPI");
        g.band_height=physical_row_height(27.,1.75);
        let actual=(source as f32*g.band_height/measured).floor()as usize;
        let demand=g.viewport_demand(0.,source as f32*g.band_height,480.,rows,128,4);
        assert!(actual.abs_diff(source)<=1 && demand.contains(&actual));
    }
    #[test] fn all_view_bands_match_measurement_without_changing_child_sizes() {
        for kind in [LayoutKind::Details, LayoutKind::List, LayoutKind::Icons, LayoutKind::TypeCards] {
            for scale in [1.,1.25,1.5,1.75,2.,2.25,2.5,3.] {
                for font in [13.,15.,18.] {
                    for preset in [32.,48.,72.,96.,128.,192.,256.] {
                        let old=Geometry::new(kind,640.,28.,font,8.,preset,120)
                            .with_list_details_size(font-1.,120);
                        let next=old.with_pixel_aligned_rows(scale);
                        assert!((next.band_height*scale-(old.band_height*scale).round()).abs()<0.0001);
                        assert_eq!((next.highlight_height,next.name_height,next.name_size,next.icon_size),
                            (old.highlight_height,old.name_height,old.name_size,old.icon_size));
                        assert_eq!(next.with_pixel_aligned_rows(scale),next);
                    }
                }
            }
        }
    }
    #[test]
    fn picker_grid_fits_four_large_items_and_preserves_navigation() {
        let original = Geometry::new(LayoutKind::Icons, 909., 32., 13., 6., 128., 100);
        let grid = original.with_picker_grid();
        assert_eq!(grid.columns, 4);
        assert_eq!(grid.band(7), 1);
        assert_eq!(grid.source_at_offset(grid.band_height, 8), 4);
        assert_eq!(grid.icon_size, original.icon_size);
        assert!(grid.item_width * 4. + grid.gap * 3. <= grid.viewport_width);
        assert!(grid.band_height > grid.highlight_height);
        let detail = Geometry::default();
        assert_eq!(detail.with_picker_grid(), detail);
    }
    #[test] fn small_icon_deep_page_uses_the_rendered_band_height() {
        let old=Geometry::new(LayoutKind::Icons,640.,28.,13.,8.,48.,100);
        let measured=physical_row_height(old.band_height,1.75);
        let source=45000/old.columns*old.columns;
        let offset=old.band(source)as f32*old.band_height;
        let actual=(offset/measured).floor()as usize*old.columns;
        assert!(!old.viewport_demand(0.,offset,480.,60000,128,4).contains(&actual));
        let next=old.with_pixel_aligned_rows(1.75);
        let offset=next.band(source)as f32*next.band_height;
        let actual=(offset/measured).floor()as usize*next.columns;
        assert!(next.viewport_demand(0.,offset,480.,60000,128,4).contains(&actual));
    }
    #[test] fn list_fit_uses_the_final_measured_row_height() {
        let old=Geometry::new(LayoutKind::List,640.,28.,15.,8.,48.,100);
        assert_eq!(old.band_height,30.);
        let next=old.with_pixel_aligned_rows(1.25).with_list_height(488.);
        assert_eq!(old.with_list_height(488.).list_rows,16);
        assert_eq!(next.list_rows,15);
        assert!(next.list_rows as f32*next.band_height<=488.-next.gap);
        assert_eq!(next.sources_in_band(0,60000,1..2),vec![next.list_rows]);
    }
    #[test] fn invalid_scale_keeps_the_existing_logical_height() {
        for scale in [0.,-1.,f32::NAN,f32::INFINITY] { assert_eq!(physical_row_height(27.,scale),27.); }
    }
}

/// Give common nesting levels more room while keeping deep rows within the column-width budget.
pub fn tree_indent(depth: u32) -> f32 {
    let depth = depth.min(128);
    let wide_levels = depth.min(12);
    (wide_levels * 14 + (depth - wide_levels) * 8) as f32
}
/// Shared by Details painting and its text-fitting checks.
pub fn details_badge_height(details_size:f32)->f32 {
    (details_size * 1.5 + 2.).ceil().max(20.)
}
/// One Details height for painting, scrolling, hit testing and the inline editor.
pub fn details_row_height(requested: f32, name_size: f32, details_size: f32) -> f32 {
    requested.max((name_size.max(details_size.max(1.)) * 1.5).ceil() + 6.)
}
/// Main-window density uses fixed logical padding, never the available window width.
pub fn main_details_row_height(requested: f32, name_size: f32, details_size: f32) -> f32 {
    requested.max(30.)
        .max((name_size.max(details_size) * 1.5).ceil() + 6.)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutKind {
    Details,
    List,
    Icons,
    TypeCards,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Geometry {
    pub kind: LayoutKind,
    pub columns: usize,
    pub band_height: f32,
    pub item_width: f32,
    pub gap: f32,
    pub list_rows: usize,
    pub viewport_width: f32,
    pub name_size: f32,
    pub icon_size: f32,
    pub name_height: f32,
    pub highlight_height: f32,
    /// High-water indentation belongs to this directory/query, not to a cache page.
    pub tree_scope: (u64, u64, u64),
    pub tree_depth: u32,
}
impl Default for Geometry {
    fn default() -> Self {
        Self {
            kind: LayoutKind::Details,
            columns: 1,
            band_height: 28.,
            item_width: 240.,
            gap: 8.,
            list_rows: 1,
            viewport_width: 240.,
            name_size: 13.,
            icon_size: 20.,
            name_height: 36.,
            highlight_height: 26.,
            tree_scope: (0, 0, 0),
            tree_depth: 0,
        }
    }
}
impl Geometry {
    pub fn new(
        kind: LayoutKind,
        width: f32,
        row_height: f32,
        font_size: f32,
        gap: f32,
        icon_size: f32,
        zoom: u16,
    ) -> Self {
        let sane = |v: f32, fallback: f32| if v.is_finite() { v.max(1.) } else { fallback };
        let width = sane(width, 240.);
        let row = sane(row_height, 28.);
        let font = sane(font_size, 13.);
        let gap = sane(gap, 8.).clamp(1., 32.);
        let icon = sane(icon_size, 48.).clamp(32., 256.);
        let zoom = (zoom as f32 / 100.).clamp(0.8, 1.6);
        // View-specific measurements of the seven original presets, not a shared theme palette.
        let (tile_width, tile_height, tile_gap): (f32, f32, f32) = match icon as u16 {
            0..=32 => (72., 100., 2.),
            33..=48 => (80., 116., 2.),
            49..=72 => (108., 144., 4.),
            73..=96 => (140., 168., 4.),
            97..=128 => (176., 200., 6.),
            129..=192 => (224., 264., 8.),
            _ => (280., 328., 8.),
        };
        let gap = if kind == LayoutKind::Icons {
            tile_gap
        } else {
            gap
        };
        let item_width = match kind {
            LayoutKind::Icons => tile_width.max(font * 4.),
            LayoutKind::List => 240. * zoom,
            _ => width,
        };
        let columns = if kind == LayoutKind::Icons {
            ((width + gap) / (item_width + gap)).floor().clamp(1., 64.) as usize
        } else {
            1
        };
        let band_height = match kind {
            LayoutKind::Details => row,
            // AppearanceSettings.FileRowHeight scales typography, not the
            // fixed 6 DIP padding or the 28 DIP minimum hit target.
            LayoutKind::List => ((font * zoom * 1.6).ceil() + 6.).max(28.),
            LayoutKind::Icons => tile_height + tile_gap + ((font * 1.35).ceil() * 2. - 36.).max(0.),
            LayoutKind::TypeCards => ((font * 1.5).ceil() * 2. + gap * 0.5).max(32.) + gap,
        };
        let name_size = if kind == LayoutKind::List {
            font * zoom
        } else {
            font
        };
        let name_height = ((name_size * 1.35).ceil() * 2.).max(36.);
        let icon_size = match kind {
            LayoutKind::Icons => icon,
            LayoutKind::List => 20. * zoom,
            LayoutKind::TypeCards => 32.,
            LayoutKind::Details => 20.,
        };
        let highlight_height = if kind == LayoutKind::Icons {
            // GridSizePreset.ChromeHeight: 2 + icon + 4 + two lines + 2.
            // The remaining tile height is blank tag/row space, not selection fill.
            icon_size + name_height + 8.
        } else {
            // FileRow.xaml Root has a 1 DIP visual inset above and below.
            (band_height - 2.).max(1.)
        };
        Self {
            kind,
            columns,
            band_height,
            item_width,
            gap,
            list_rows: 1,
            viewport_width: width,
            name_size,
            icon_size,
            name_height,
            highlight_height,
            tree_scope: (0, 0, 0),
            tree_depth: 0,
        }
    }
    pub fn with_list_details_size(mut self, details_size: f32, zoom: u16) -> Self {
        if self.kind == LayoutKind::List && details_size.is_finite() {
            let details = details_size.max(1.) * (zoom as f32 / 100.).clamp(0.8, 1.6);
            self.band_height = ((self.name_size.max(details) * 1.6).ceil() + 6.).max(28.);
            self.highlight_height = self.band_height - 2.;
        } else if self.kind == LayoutKind::Details && details_size.is_finite() {
            // Keep virtual row geometry and the painted text/badge in agreement
            // when the user raises the secondary font independently of names.
            self.band_height = details_row_height(self.band_height,self.name_size,details_size);
            self.highlight_height = self.band_height - 2.;
        } else if self.kind == LayoutKind::TypeCards && details_size.is_finite() {
            self.band_height = ((self.name_size * 1.5).ceil()
                + (details_size.max(1.) * 1.5).ceil()
                + self.gap * 0.5)
                .max(self.icon_size)
                + self.gap;
            self.highlight_height = self.band_height - 2.;
        }
        self
    }
    pub fn with_tree_extent(mut self, scope: (u64, u64, u64), depth: u32, previous: Self) -> Self {
        self.tree_scope = scope;
        self.tree_depth = depth.min(128).max(if previous.tree_scope == scope {
            previous.tree_depth
        } else { 0 });
        self
    }
    /// A directory's depth high-water survives page turnover while recursive.
    /// Returning to an ordinary view must release its hidden indentation width.
    pub fn with_tree_presentation(self, scope: (u64, u64, u64), depth: u32,
        previous: Self, recursive: bool) -> Self {
        if recursive { self.with_tree_extent(scope, depth, previous) }
        else { self.with_tree_extent(scope, 0, Self::default()) }
    }
    /// Distribute spare space in the picker without requesting larger bitmaps.
    /// Drawing, hit testing and keyboard navigation all consume this same grid.
    pub(super) fn with_picker_grid(mut self) -> Self {
        if self.kind != LayoutKind::Icons { return self; }
        let width = self.viewport_width + self.gap;
        let minimum = self.item_width.max(self.icon_size * 1.55) + self.gap;
        self.columns = self.columns.min((width / minimum).floor() as usize).max(1);
        let stride = (width / self.columns as f32).floor();
        self.item_width = (stride - self.gap).max(self.item_width);
        self.band_height = self.band_height.min(self.highlight_height + self.gap + 3.);
        self
    }

    /// UniformList repeats one physically rounded measurement for every band.
    /// Match that measurement after host fitting and before deriving List rows.
    /// Keep icon/text/highlight sizes: this changes virtual geometry, not density.
    pub fn with_pixel_aligned_rows(mut self, scale: f32) -> Self {
        self.band_height = physical_row_height(self.band_height, scale);
        self
    }
    pub fn with_list_height(mut self, height: f32) -> Self {
        if self.kind == LayoutKind::List {
            self.list_rows = if height.is_finite() {
                ((height - self.gap).max(self.band_height) / self.band_height)
                    .floor()
                    .clamp(1., 256.) as usize
            } else {
                1
            };
        }
        self
    }
    pub fn with_list_width(mut self, width: f32, zoom: u16) -> Self {
        if self.kind == LayoutKind::List && width.is_finite() {
            self.item_width = width.clamp(96., 800.) * (zoom as f32 / 100.).clamp(0.8, 1.6);
        }
        self
    }
    pub fn bands(self, rows: usize) -> usize {
        if self.kind == LayoutKind::List {
            rows.min(self.list_rows)
        } else {
            rows.div_ceil(self.columns)
        }
    }
    pub fn band(self, index: usize) -> usize {
        if self.kind == LayoutKind::List {
            index % self.list_rows
        } else {
            index / self.columns
        }
    }
    pub fn column_count(self, rows: usize) -> usize {
        if self.kind == LayoutKind::List {
            rows.div_ceil(self.list_rows)
        } else {
            self.columns
        }
    }
    pub fn horizontal_extent(self, rows: usize) -> f32 {
        if self.kind == LayoutKind::List {
            let columns = self.column_count(rows);
            if columns == 0 {
                self.viewport_width
            } else {
                (columns as f32 * (self.item_width + self.gap) - self.gap).max(self.viewport_width)
            }
        } else {
            self.viewport_width
        }
    }
    pub fn visible_columns(
        self,
        offset: f32,
        viewport: f32,
        rows: usize,
        cache_rows: usize,
    ) -> Range<usize> {
        let count = self.column_count(rows);
        if count == 0 || self.kind != LayoutKind::List {
            return 0..count;
        }
        let stride = self.item_width + self.gap;
        let offset = if offset.is_finite() {
            offset.max(0.)
        } else {
            0.
        };
        let viewport = if viewport.is_finite() {
            viewport.max(self.item_width)
        } else {
            self.item_width
        };
        let start = ((offset / stride).floor() as usize).min(count.saturating_sub(1));
        let visible = ((viewport / stride).ceil() as usize).saturating_add(1);
        let budget = (cache_rows / self.list_rows).max(1);
        start..start.saturating_add(visible.min(budget)).min(count)
    }
    pub fn sources_in_band(self, band: usize, rows: usize, columns: Range<usize>) -> Vec<usize> {
        if self.kind != LayoutKind::List {
            return self
                .source_range(band..band.saturating_add(1), rows)
                .collect();
        }
        columns
            .map(|column| column.saturating_mul(self.list_rows).saturating_add(band))
            .filter(|index| *index < rows)
            .collect()
    }
    pub fn column_source_range(self, columns: Range<usize>, rows: usize) -> Range<usize> {
        columns.start.saturating_mul(self.list_rows).min(rows)
            ..columns.end.saturating_mul(self.list_rows).min(rows)
    }
    pub fn source_range(self, bands: Range<usize>, rows: usize) -> Range<usize> {
        bands.start.saturating_mul(self.columns).min(rows)
            ..bands.end.saturating_mul(self.columns).min(rows)
    }
    pub fn source_at_offsets(self, horizontal: f32, vertical: f32, rows: usize) -> usize {
        if rows == 0 {
            return 0;
        }
        let band = (vertical.max(0.) / self.band_height).floor() as usize;
        if self.kind == LayoutKind::List {
            let column = (horizontal.max(0.) / (self.item_width + self.gap)).floor() as usize;
            column
                .saturating_mul(self.list_rows)
                .saturating_add(band.min(self.list_rows - 1))
                .min(rows - 1)
        } else {
            band.saturating_mul(self.columns)
                .min(self.band(rows - 1).saturating_mul(self.columns))
        }
    }
    pub fn source_at_offset(self, offset: f32, rows: usize) -> usize {
        self.source_at_offsets(0., offset, rows)
    }
    /// Requests are page-aligned and use the same one-page-behind eviction
    /// window as the host. Measurement callbacks must not influence demand.
    pub fn viewport_demand(self, horizontal: f32, vertical: f32, height: f32,
        rows: usize, page_size: usize, max_pages: usize) -> Range<usize> {
        if rows == 0 || page_size == 0 || max_pages == 0 { return 0..0; }
        let top = self.source_at_offsets(horizontal, vertical, rows);
        let keep_start = top.saturating_sub(page_size) / page_size * page_size;
        let keep_end = keep_start.saturating_add(page_size.saturating_mul(max_pages)).min(rows);
        let mut range = if self.kind == LayoutKind::List {
            self.visible_list_source_range(horizontal, rows, page_size, max_pages)
        } else {
            self.visible_source_range(vertical,
                if height.is_finite() { height.max(self.band_height) } else { self.band_height },
                rows, page_size, max_pages)
        };
        range.start = (range.start / page_size * page_size).max(keep_start).min(rows);
        range.end = range.end.min(keep_end).max(range.start);
        range
    }
    pub fn horizontal_offset_for(self, source: usize) -> f32 {
        if self.kind == LayoutKind::List {
            (source / self.list_rows) as f32 * (self.item_width + self.gap)
        } else {
            0.
        }
    }
    pub fn reveal_horizontal(self, offset: f32, source: usize, rows: usize) -> f32 {
        if self.kind != LayoutKind::List || rows == 0 {
            return 0.;
        }
        let offset = if offset.is_finite() {
            offset.max(0.)
        } else {
            0.
        };
        let start = self.horizontal_offset_for(source.min(rows - 1));
        let desired = if start < offset || self.item_width > self.viewport_width {
            start
        } else if start + self.item_width > offset + self.viewport_width {
            start + self.item_width - self.viewport_width
        } else {
            offset
        };
        desired.clamp(
            0.,
            (self.horizontal_extent(rows) - self.viewport_width).max(0.),
        )
    }
    pub fn offset_for(self, source: usize, fraction: f32) -> f32 {
        self.band(source) as f32 * self.band_height
            + fraction.clamp(0., 0.999999) * self.band_height
    }
    pub fn page_bands(self, height: f32) -> usize {
        if !height.is_finite() {
            1
        } else {
            (height.max(0.) / self.band_height).floor().max(1.) as usize
        }
    }
    pub fn visible_source_range(
        self,
        offset: f32,
        height: f32,
        rows: usize,
        page_size: usize,
        max_pages: usize,
    ) -> Range<usize> {
        if rows == 0 || !height.is_finite() || height <= 0. || page_size == 0 || max_pages == 0 {
            return 0..0;
        }
        if self.kind == LayoutKind::List {
            return self.visible_list_source_range(0., rows, page_size, max_pages);
        }
        let first = self.band(self.source_at_offset(offset, rows));
        let count = (height / self.band_height).ceil() as usize;
        let mut range = self.source_range(
            first
                ..first
                    .saturating_add(count.saturating_add(1))
                    .min(self.bands(rows)),
            rows,
        );
        let keep_end = (range.start / page_size * page_size)
            .saturating_add(page_size.saturating_mul(max_pages));
        range.end = range.end.min(keep_end);
        range
    }
    /// Bounded contiguous demand for the horizontally visible list columns.
    pub fn visible_list_source_range(
        self,
        horizontal: f32,
        rows: usize,
        page_size: usize,
        max_pages: usize,
    ) -> Range<usize> {
        if rows == 0 || page_size == 0 || max_pages == 0 {
            return 0..0;
        }
        let budget = page_size.saturating_mul(max_pages);
        let columns = self.visible_columns(
            horizontal,
            self.viewport_width,
            rows,
            budget.saturating_sub(page_size),
        );
        let mut range = self.column_source_range(columns, rows);
        let end = (range.start / page_size * page_size).saturating_add(budget);
        range.end = range.end.min(end);
        range
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn comfortable_main_details_keep_large_fonts_and_width_independent_geometry() {
        assert_eq!(main_details_row_height(28., 12.5, 12.5), 30.);
        assert_eq!(main_details_row_height(48., 13.5, 12.5), 48.);
        for (name, details) in [(13.5_f32, 12.5_f32), (13.5, 20.5), (24.5, 12.5)] {
            let requested = (name.max(details) * 1.6).ceil().max(22.) + 6.;
            let row = main_details_row_height(requested, name, details);
            assert!(row >= (name.max(details) * 1.5).ceil() + 2.);
            for width in [320., 779., 780., 1179., 1180., 2000.] {
                let g = Geometry::new(LayoutKind::Details, width, row, name, 8., 48., 100);
                assert_eq!(g.band_height, row);
                assert_eq!(g.name_size, name);
                assert_eq!(g.source_at_offsets(0., row * 3., 10), 3);
            }
        }
    }
    #[test]
    fn details_secondary_font_fits_without_changing_the_default_density() {
        let default = Geometry::new(LayoutKind::Details, 900., 28., 13., 8., 48., 100)
            .with_list_details_size(12., 100);
        assert_eq!(default.band_height, 28.);
        for details in [12., 16., 20.] {
            let g = default.with_list_details_size(details, 100);
            let badge_height = details_badge_height(details);
            assert!(g.band_height >= badge_height + 4.);
            assert_eq!(g.bands(10), 10);
            assert_eq!(g.source_at_offsets(0., g.band_height * 3., 10), 3);
        }
    }
    #[test]
    fn cache_page_turnover_does_not_shrink_tree_extent_but_new_query_does() {
        let first = Geometry::default().with_tree_extent((1, 1, 0), 40, Geometry::default());
        let shallow = Geometry::default().with_tree_extent((1, 1, 0), 2, first);
        assert_eq!(shallow.tree_depth, 40);
        let changed = Geometry::default().with_tree_extent((1, 1, 1), 2, shallow);
        assert_eq!(changed.tree_depth, 2);
    }
    #[test]
    fn leaving_recursive_presentation_releases_depth_even_with_old_cached_children() {
        let recursive=Geometry::default().with_tree_presentation((1,1,0),40,Geometry::default(),true);
        let ordinary=Geometry::default().with_tree_presentation((1,1,0),40,recursive,false);
        assert_eq!(ordinary.tree_depth,0);
        let again=Geometry::default().with_tree_presentation((1,1,0),2,ordinary,true);
        assert_eq!(again.tree_depth,2);
    }
    #[test]
    fn measuring_row_zero_cannot_pull_it_into_a_far_viewport() {
        for kind in [LayoutKind::Details, LayoutKind::Icons, LayoutKind::TypeCards, LayoutKind::List] {
            let g = Geometry::new(kind, 1100., 28., 13., 8., 48., 100).with_list_height(600.);
            for source in [0, 1024, 3072, 128, 4095] {
                let y=g.offset_for(source,0.);
                let x=g.horizontal_offset_for(source);
                let demand=g.viewport_demand(x,y,600.,4096,128,4);
                let anchor=g.source_at_offsets(x,y,4096);
                let keep_start=anchor.saturating_sub(128)/128*128;
                assert!(demand.start<=anchor && demand.end>anchor);
                assert_eq!(demand.start%128,0);
                assert!(demand.start>=keep_start && demand.end<=keep_start+512);
                if source>=1024 { assert!(demand.start>0); }
            }
        }
    }
    #[test]
    fn cards_fit_two_text_lines_without_reserving_two_full_rows() {
        let card=Geometry::new(LayoutKind::TypeCards,600.,28.,13.,8.,48.,100)
            .with_list_details_size(12.,100);
        assert_eq!(card.band_height,50.);
        let large=Geometry::new(LayoutKind::TypeCards,600.,45.,24.,8.,48.,100)
            .with_list_details_size(20.,100);
        assert!(large.band_height>=36.+30.+4.+8.);
    }
    #[test]
    fn original_icon_presets_and_tail_keep_source_indices() {
        for (edge, width) in [
            (32., 72.),
            (48., 80.),
            (72., 108.),
            (96., 140.),
            (128., 176.),
            (192., 224.),
            (256., 280.),
        ] {
            let g = Geometry::new(LayoutKind::Icons, 600., 28., 13., 8., edge, 100);
            assert_eq!(g.item_width, width);
            assert!(g.columns >= 1);
            let tail = g.sources_in_band(g.bands(10) - 1, 10, 0..g.columns);
            assert_eq!(*tail.last().unwrap(), 9);
        }
    }
    #[test]
    fn list_fills_down_columns_without_changing_source_identity() {
        let g =
            Geometry::new(LayoutKind::List, 500., 28., 13., 8., 48., 100).with_list_height(280.);
        assert_eq!(g.list_rows, 9);
        assert_eq!(g.bands(23), 9);
        assert_eq!(g.sources_in_band(2, 23, 0..3), vec![2, 11, 20]);
        assert_eq!(g.sources_in_band(5, 23, 0..3), vec![5, 14]);
        assert_eq!(
            g.source_at_offsets(g.horizontal_offset_for(12), g.offset_for(12, 0.), 23),
            12
        );
        assert!(
            g.column_source_range(g.visible_columns(248., 500., 10000, 4096), 10000)
                .len()
                <= 4096
        );
    }
    #[test]
    fn invalid_and_deep_anchor_measurements_are_bounded() {
        for kind in [
            LayoutKind::Details,
            LayoutKind::List,
            LayoutKind::Icons,
            LayoutKind::TypeCards,
        ] {
            let g = Geometry::new(kind, f32::NAN, f32::INFINITY, 24., 8., 256., 160)
                .with_list_height(f32::NAN);
            assert!(g.item_width.is_finite() && g.band_height.is_finite());
            assert_eq!(g.source_at_offsets(0., 0., 0), 0);
        }
    }
    #[test]
    fn icon_highlight_reserves_two_lines_without_filling_the_empty_gutter() {
        for font in [13., 18., 24., 32.] {
            for edge in [32., 48., 72., 96., 128., 192., 256.] {
                let g = Geometry::new(LayoutKind::Icons, 600., 28., font, 8., edge, 100);
                assert!(g.highlight_height < g.band_height - g.gap);
                assert!(g.name_height >= (font * 1.35).ceil() * 2.);
            }
        }
        let g = Geometry::new(LayoutKind::Icons, 600., 28., 13., 8., 48., 100);
        assert_eq!(g.highlight_height, 92.);
    }
    #[test]
    fn list_zoom_scales_name_and_icon_with_the_row() {
        let g = Geometry::new(LayoutKind::List, 600., 28., 13., 8., 48., 160);
        assert_eq!(g.icon_size, 32.);
        assert_eq!(g.band_height, 40.);
        assert!((g.name_size - 20.8).abs() < 0.001);
        assert!(g.highlight_height >= g.name_size * 1.5);
        let small = Geometry::new(LayoutKind::List, 600., 28., 13., 8., 48., 80);
        assert_eq!(small.band_height, 28.);
        let large_details = g.with_list_details_size(20., 160);
        assert_eq!(large_details.band_height, 58.);
    }
    #[test]
    fn deep_tree_preserves_each_level_and_rejects_unbounded_geometry() {
        assert_eq!(tree_indent(0), 0.);
        assert_eq!(tree_indent(1), 14.);
        assert_eq!(tree_indent(40) - tree_indent(39), 8.);
        assert_eq!(tree_indent(u32::MAX), 1096.);
    }
}
