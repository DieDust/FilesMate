//! Production directory paint. Hosts add commands; previews have no bindings.
use crate::{columns, ui_style};
use super::{Geometry, LayoutKind};
use fm_contracts::{DirectoryRow, ThemeSnapshot, TreeLines};
use gpui::{prelude::*, *};
#[path = "row_layout.rs"]
pub(super) mod row_layout;
#[path = "table_parts.rs"]
pub(crate) mod table_parts;

/// The reference details table keeps a tree gutter before the file icon and
/// a readable gap before its name. These are presentation measurements only.
pub struct DetailsMetrics {
    pub left_align_type: bool,
    pub icon_slot: f32,
    pub icon_size: f32,
    pub name_inset: f32,
    pub name_gap: f32,
    pub cell_padding: f32,
    pub badge_width: f32,
    pub badge_height: f32,
    pub badge_font_size: f32,
}
impl DetailsMetrics {
    /// Badge rounding follows the active control radius, never table gutters.
    pub fn badge_radius(&self, t: &ThemeSnapshot) -> f32 {
        ui_style::Metrics::new(t).control_radius.min(self.badge_height * 0.5)
    }
    pub fn main(t: &ThemeSnapshot) -> Self {
        let mut m = Self::new(t);
        m.left_align_type = true;
        m.icon_slot = 19.;
        m.icon_size = 19.;
        m.name_gap = t.gap * 0.5;
        m.cell_padding = t.gap * 0.75;
        // The original details badge uses a size below the secondary text.
        m.badge_font_size = (t.details_font_size - 1.).max(1.);
        m.badge_height = (m.badge_font_size * 1.5 + 1.).ceil().max(20.);
        m.badge_width = (60. * t.details_font_size / 12.).max(60.);
        m
    }
    pub fn new(t: &ThemeSnapshot) -> Self {
        Self {
            left_align_type: t.explorer,
            // Directory content metrics are independent of toolbar glyph sizing.
            icon_slot: 18., icon_size: 18.,
            name_inset: t.gap * 0.875,
            name_gap: t.gap * 0.75,
            cell_padding: t.gap,
            badge_width: (60. * t.details_font_size / 12.).max(60.),
            badge_height: super::geometry::details_badge_height(t.details_font_size),
            badge_font_size: t.details_font_size,
        }
    }
}
/// Main Details uses a smaller filename and keeps the secondary text size.
/// Geometry, painting and inline editing use this same local presentation.
pub fn main_details_theme(t: &ThemeSnapshot) -> ThemeSnapshot {
    let mut display=t.clone();
    display.font_size = (display.font_size - 0.5).max(1.);
    display.details_font_size += 0.5;
    display.row_height=super::geometry::main_details_row_height(t.row_height, display.font_size, display.details_font_size);
    display
}
pub fn column_heading(column: fm_settings::Column) -> &'static str {
    match column {
        fm_settings::Column::Modified => fm_settings::localization::tr("修改日期"),
        fm_settings::Column::Created => fm_settings::localization::tr("创建日期"),
        fm_settings::Column::Accessed => fm_settings::localization::tr("访问日期"),
        fm_settings::Column::Extension => fm_settings::localization::tr("扩展名"),
        _ => column.label(),
    }
}
pub fn header_height(t: &ThemeSnapshot) -> f32 {
    t.row_height.max((t.details_font_size * 1.5).ceil() + 4.)
}
pub fn header_frame(layout: &columns::Layout, t: &ThemeSnapshot) -> Div {
    div().h(px(header_height(t)))
        .flex().items_center().gap(px(layout.gap)).pl(px(layout.left)).pr(px(layout.right))
        .bg(ui_style::surface(t, t.panel)).border_b_1().border_color(rgba((t.border<<8)|0x30))
        .text_size(px(t.details_font_size)).flex_shrink_0()
}
pub(crate) fn details_surface(body: Div, theme: &ThemeSnapshot) -> Div {
    body.mx(px(theme.gap)).mb(px(theme.gap)).border_1().overflow_hidden()
        .rounded(px(ui_style::Metrics::new(theme).control_radius))
        .border_color(rgba((theme.border << 8) | 0x45))
        // Keep the same insets for header measurement, hit tests and inline rename.
        .when(theme.explorer, |d| d.rounded_none().border_color(transparent_black()))
        .bg(ui_style::surface(theme, theme.panel))
}
pub fn name_leading(layout: &columns::Layout, t: &ThemeSnapshot) -> f32 {
    name_leading_with(layout,t,&DetailsMetrics::new(t))
}
pub fn name_leading_with(layout: &columns::Layout, t: &ThemeSnapshot, details: &DetailsMetrics) -> f32 {
    let m = ui_style::Metrics::new(t);
    let first = layout.cells.first().is_some_and(|(c, _)| *c == fm_settings::Column::Name);
    row_layout::name_slots(first,layout.left,details.name_inset,m.command_icon_size,t.gap).1
        + details.icon_slot + details.name_gap
}
pub fn row_frame(g: Geometry, layout: &columns::Layout) -> Div {
    div().relative().w(px(if g.kind == LayoutKind::Details { layout.column_end() } else { g.item_width }))
        .h(px(if g.kind == LayoutKind::Icons { g.highlight_height } else { g.band_height }))
        .flex_shrink_0().min_w_0().overflow_hidden()
}

pub(crate) fn details_band<E: Styled>(row: E, index: usize, alternating_rows: bool, theme: &ThemeSnapshot) -> E {
    let row = row.w_full();
    if alternating_rows && index % 2 == 1 {
        row.bg(ui_style::role_surface(theme, ui_style::SurfaceRole::FileStripe))
    } else {
        row
    }
}
pub(super) fn list_icon_leading(g: Geometry, t: &ThemeSnapshot) -> f32 {
    let m = ui_style::Metrics::new(t);
    t.gap * 1.5 + 3. + (m.glyph_slot.max(g.icon_size + m.name_cell_padding) - g.icon_size).max(0.)
}

pub(super) fn branch_guides(row: &DirectoryRow, disclosure: impl Fn(f32) -> (f32, f32),
    icon_left: f32, arrow: Option<bool>, t: &ThemeSnapshot) -> Option<AnyElement>
{
    let lines = row.tree_lines?;
    let center_at = |level| {
        let (left, width) = disclosure(super::geometry::tree_indent(level));
        (width > 0.).then_some(left + width * 0.5)
    };
    let parent_level = row.depth.saturating_sub(1);
    let inherited = (0..parent_level.min(TreeLines::MAX_DEPTH))
        .filter(|&level| lines.continues_at(level)).filter_map(center_at).collect::<Vec<_>>();
    let parent = (1..=TreeLines::MAX_DEPTH).contains(&row.depth).then(|| center_at(parent_level)).flatten();
    let center = (row.depth <= TreeLines::MAX_DEPTH).then(|| center_at(row.depth)).flatten();
    let children = center.filter(|_| lines.children && row.depth < TreeLines::MAX_DEPTH);
    let end = match (arrow, center) {
        (Some(expanded), Some(center)) => center - if expanded { 5. } else { 4. },
        _ => icon_left - 3.,
    };
    let ink = Hsla::from(rgb(t.muted)).opacity(0.43);
    Some(canvas(|bounds, _, _| bounds, move |_, bounds, window, _| {
        let scale = window.scale_factor();
        let pixel = 1. / scale;
        let snap = |value: Pixels| (f32::from(value) * scale).round() * pixel;
        let align_x = |offset| snap(bounds.left() + px(offset)) + pixel * 0.5;
        let top = snap(bounds.top());
        let bottom = snap(bounds.bottom());
        let mid = snap(bounds.center().y) + pixel * 0.5;
        let vertical = |window: &mut Window, x: f32, from: f32, to: f32| {
            if to > from {
                window.paint_quad(fill(Bounds::new(point(px(x - pixel * 0.5), px(from)), size(px(pixel), px(to - from))), ink));
            }
        };
        for &rail in &inherited {
            vertical(window, align_x(rail), top, bottom);
        }
        if let Some(parent) = parent {
            let x = align_x(parent);
            let end = snap(bounds.left() + px(end)).max(x);
            if lines.continues_at(parent_level) {
                vertical(window, x, top, bottom);
                let from = x + pixel * 0.5;
                if end > from {
                    window.paint_quad(fill(Bounds::new(point(px(from), px(mid - pixel * 0.5)), size(px(end - from), px(pixel))), ink));
                }
            } else {
                let radius = (end - x).min(3.).min((mid - top).max(0.));
                let mut curve = PathBuilder::stroke(px(pixel));
                curve.move_to(point(px(x), px(top)));
                curve.line_to(point(px(x), px(mid - radius)));
                curve.curve_to(point(px(x + radius), px(mid)), point(px(x), px(mid)));
                curve.line_to(point(px(end), px(mid)));
                if let Ok(path) = curve.build() { window.paint_path(path, ink); }
            }
        }
        if let Some(center) = children {
            vertical(window, align_x(center), snap(px(mid + 6.)), bottom);
        }
    }).absolute().left_0().top_0().size_full().into_any_element())
}

/// Match the actual icon position, including reordered Name columns and tree depth.
pub(crate) fn item_leading(g: Geometry, layout: &columns::Layout, t: &ThemeSnapshot, details: &DetailsMetrics, depth: u32) -> f32 {
    let m=ui_style::Metrics::new(t);
    let indent=super::geometry::tree_indent(depth);
    if g.kind==LayoutKind::Icons {return 4.;}
    if g.kind!=LayoutKind::Details {
        return indent + list_icon_leading(g, t);
    }
    let mut offset=layout.left;
    for (index,(column,width)) in layout.cells.iter().enumerate() {
        if *column==fm_settings::Column::Name {
            let content=row_layout::name_slots(index==0,layout.left,details.name_inset,m.command_icon_size,t.gap).1;
            return offset+indent+content+(details.icon_slot-details.icon_size).max(0.);
        }
        offset+=width+layout.gap;
    }
    // No Name column means there is no painted file icon to extrapolate from.
    f32::INFINITY
}
pub(crate) fn item_regions(g: Geometry, layout: &columns::Layout, t: &ThemeSnapshot, details: &DetailsMetrics, depth: u32) -> super::item_region::Spec {
    let mut spec = super::item_region::Spec::new(item_leading(g, layout, t, details, depth));
    if g.kind == LayoutKind::Details {
        let mut offset = layout.left;
        for (column, width) in &layout.cells {
            if *column == fm_settings::Column::Name { break; }
            spec.add_metadata(offset + details.cell_padding, offset + width - details.cell_padding);
            offset += width + layout.gap;
        }
    }
    spec
}
pub fn row_highlight(index: usize, selected: bool, alternating_rows: bool, g: Geometry, layout: &columns::Layout, t: &ThemeSnapshot) -> Div {
    row_highlight_with_region(index,selected,alternating_rows,g,layout,t,item_regions(g,layout,t,&DetailsMetrics::new(t),0))
}
pub(crate) fn file_row_radius(theme: &ThemeSnapshot, height: f32) -> f32 {
    if theme.explorer { return 2_f32.min(height * 0.5); }
    ui_style::Metrics::new(theme).row_radius.min(height * 0.5)
}
pub(crate) fn file_row_hover(theme: &ThemeSnapshot, selected: bool) -> Hsla {
    ui_style::role_surface(theme, if selected { ui_style::SurfaceRole::FileSelectedHover } else { ui_style::SurfaceRole::FileHover })
}
pub(crate) fn row_highlight_with_region(index: usize, selected: bool, alternating_rows: bool, g: Geometry, layout: &columns::Layout, t: &ThemeSnapshot, item_regions: super::item_region::Spec) -> Div {
    row_highlight_with_drop(index, selected, alternating_rows, g, layout, t, item_regions, None)
}

fn paint_folder_drop(
    target: Option<&super::folder_drop::FolderDrop>, bounds: Bounds<Pixels>,
    radius: f32, accent: u32, window: &mut Window, cx: &App,
) -> bool {
    if let Some(target) = target
        && let Some(value) = cx.active_drag_value()
        && target.highlighted(value, window, cx)
    {
        window.paint_quad(fill(bounds, rgba((accent << 8) | 0x24))
            .corner_radii(px(radius)).border_widths(px(1.)).border_color(rgb(accent)));
        true
    } else {
        false
    }
}

pub(super) fn row_highlight_with_drop(
    index: usize, selected: bool, alternating_rows: bool, g: Geometry,
    layout: &columns::Layout, t: &ThemeSnapshot, item_regions: super::item_region::Spec,
    drop_target: Option<super::folder_drop::FolderDrop>,
) -> Div {
    let icon = g.kind == LayoutKind::Icons;
    let details = g.kind == LayoutKind::Details;
    let mut theme = t.clone();
    if selected { theme.selected = ui_style::explorer::selection(t); }
    let t = &theme;
    let right=layout.right;
    let item_inset=t.gap*0.75;
    // Header cells start/end at these table insets. Decorations use the same
    // extent; filename, icon and tree-control hit regions remain independent.
    let surface_left=layout.left;
    let surface_right=if details {0.} else {layout.right};
    let selection_radius=file_row_radius(t, g.highlight_height);
    let accent = t.accent;
    let paint_radius=if details{selection_radius}else{ui_style::Metrics::new(t).control_radius};
    let inset = if details { 0. } else { layout.left };
    if details && selected {
        // The scrollbar clips the list without changing its column extent.
        // Paint the decoration inside the final visible horizontal bounds;
        // row geometry, hit targets, scrolling and rename placement stay shared.
        let selected_fill = ui_style::role_surface(t, ui_style::SurfaceRole::FileSelected);
        let hover_fill = file_row_hover(t, true);
        let outline = if t.explorer {
            ui_style::surface(t, ui_style::blend(t.accent, t.selected, 0.38))
        } else {
            ui_style::role_surface(t, ui_style::SurfaceRole::FileHoverBorder)
        };
        return div().absolute().left_0().right_0().top(px(1.))
            .h(px(g.highlight_height))
            .text_color(selected_fill)
            .child(canvas(
                move |bounds, window, _| {
                    let mask = window.content_mask().bounds;
                    let (left,width) = row_layout::visible_span_edges(f32::from(bounds.left()),
                        f32::from(bounds.right()),f32::from(mask.left()),f32::from(mask.right()),surface_left,surface_right);
                    let visible = Bounds::new(point(px(left), bounds.top()),
                        size(px(width), bounds.size.height));
                    let item=super::item_region::regions(g,
                        crate::directory_marquee::input::Rect{x:f32::from(bounds.left()),y:f32::from(bounds.top())-1.,w:f32::from(bounds.size.width),h:g.band_height},
                        crate::directory_marquee::input::Rect{x:f32::from(mask.left()),y:f32::from(mask.top()),w:f32::from(mask.size.width),h:f32::from(mask.size.height)},item_regions,right,item_inset);
                    let hits=item.iter().map(|r|window.insert_hitbox(Bounds::new(point(px(r.x),px(r.y)),size(px(r.w),px(r.h))),HitboxBehavior::Normal)).collect::<Vec<_>>();
                    (visible, hits)
                },
                move |_, (visible, hits), window, cx| {
                    if visible.size.width > px(0.) && visible.size.height > px(0.) {
                        if paint_folder_drop(drop_target.as_ref(), visible, selection_radius, accent, window, cx) {
                            return;
                        }
                        window.paint_pointer_quad(&hits,fill(visible,selected_fill).corner_radii(px(selection_radius))
                            .border_widths(px(1.)).border_color(outline),hover_fill,outline,!cx.has_active_drag());
                    }
                },
            ).size_full());
    }
    let hover_theme=theme.clone();
    let hover_left=if icon {2.}else{inset};
    div().absolute().left(px(hover_left))
        .right(px(if icon { 2. } else if details { inset } else { layout.right }))
        .top(px(if icon || details && !selected { 0. } else { 1. }))
        .h(px(if details && !selected { g.band_height } else { g.highlight_height }))
        .rounded(px(if details { if selected { selection_radius } else { 0. } }
            else { ui_style::Metrics::new(t).control_radius })).border_0()
        .when(selected || !details || alternating_rows && index % 2 == 1, |d| {
            d.bg(ui_style::role_surface(t, if selected { ui_style::SurfaceRole::FileSelected }
                else if details { ui_style::SurfaceRole::FileStripe }
                else { ui_style::SurfaceRole::QuickResult }))
        })
        .child(canvas(move |bounds,window,_| {
            let mask=window.content_mask().bounds;
            let top=if icon||details&&!selected{0.}else{1.};
            let row=crate::directory_marquee::input::Rect{x:f32::from(bounds.left())-hover_left,y:f32::from(bounds.top())-top,
                w:f32::from(bounds.size.width)+hover_left+if icon{2.}else if details{inset}else{right},h:g.band_height};
            let clip=crate::directory_marquee::input::Rect{x:f32::from(mask.left()),y:f32::from(mask.top()),w:f32::from(mask.size.width),h:f32::from(mask.size.height)};
            let regions=super::item_region::regions(g,row,clip,item_regions,right,item_inset);
            let hits=regions.iter().map(|r|window.insert_hitbox(Bounds::new(point(px(r.x),px(r.y)),size(px(r.w),px(r.h))),HitboxBehavior::Normal)).collect::<Vec<_>>();
            (bounds,hits)
        },move |_,(bounds,hits),window,cx| {
            let paint_bounds=if details {
                let mask=window.content_mask().bounds;
                let (left,width)=row_layout::visible_span_edges(f32::from(bounds.left()),f32::from(bounds.right()),
                    f32::from(mask.left()),f32::from(mask.right()),surface_left,surface_right);
                Bounds::new(point(px(left),bounds.top()+px(1.)),size(px(width),px(g.highlight_height)))
            }else{bounds};
            if paint_folder_drop(drop_target.as_ref(), paint_bounds, paint_radius, accent, window, cx) {
                return;
            }
            let hot=file_row_hover(&hover_theme, selected);
            let normal_border=if selected{rgb(hover_theme.accent).into()}else{transparent_black()};
            let hot_border=if details{transparent_black()}else{rgb(if selected{hover_theme.accent}else{ui_style::ink(&hover_theme,ui_style::SurfaceRole::FileHoverBorder)}).into()};
            window.paint_pointer_quad(&hits,fill(paint_bounds,transparent_black()).corner_radii(px(paint_radius))
                .border_widths(px(1.)).border_color(normal_border),hot,hot_border,!cx.has_active_drag());
        }).absolute().top_0().left_0().size_full())
}

/// Reuse width-bounded ellipsis while retaining shaped-ink vertical centering.
pub fn centered_badge_text(text: impl Into<SharedString>, font_size: f32) -> Div {
    div().size_full().min_w_0().overflow_hidden().flex().items_center()
        .child(crate::ui_elided_label::label(text, font_size, crate::ui_elided_label::Elide::Tail)
            .align_center_ink())
}
