//! XLSX previews retain the decoder's cell values and lay out the viewport only.
use super::{body_style, text_reader};
use crate::{ui_elided_label, ui_style};
use fm_application::preview_model::markdown::{BlockKind, Document};
use fm_contracts::ThemeSnapshot;
use fm_settings::localization::tr;
use gpui::{prelude::*, *};
use std::{cell::Cell, ops::Range, rc::Rc, sync::Arc};

const RAIL: f32 = 12.;
const WIDTH_SAMPLE_ROWS: usize = 80;

struct Sheet {
    document: Arc<Document>,
    section: Range<usize>,
    header: Option<usize>,
    rows: Range<usize>,
    column_units: Vec<f32>,
}

impl Sheet {
    fn new(document: Arc<Document>, section: Range<usize>) -> Self {
        let first = section.start + 1;
        let header = document.blocks.get(first).filter(|_| first < section.end).and_then(|block| {
            match &block.kind {
                BlockKind::TableRow { header: true, cells, .. } => Some((first, cells.len())),
                _ => None,
            }
        });
        let mut rows = first..first;
        let (header, columns) = if let Some((index, columns)) = header {
            rows.start += 1;
            rows.end = rows.start + document.blocks[rows.start..section.end].iter()
                .take_while(|block| matches!(block.kind, BlockKind::TableRow { header: false, .. }))
                .count();
            (Some(index), columns)
        } else {
            (None, 0)
        };
        let mut column_units: Vec<f32> = vec![0.; columns];
        // Sample the beginning and the rest of the sheet without shaping every cell.
        let sample_step = rows.len().div_ceil(WIDTH_SAMPLE_ROWS).max(1);
        for index in header.into_iter().chain(rows.clone().take(16)).chain(rows.clone().step_by(sample_step)) {
            let BlockKind::TableRow { cells, .. } = &document.blocks[index].kind else { continue };
            for (cell, units) in cells.iter().zip(&mut column_units) {
                let Some(span) = cell.spans.first() else { continue };
                let estimated = span.text.chars().take(32)
                    .map(|ch| if ch.is_ascii() { 0.6 } else { 1. })
                    .sum::<f32>();
                *units = units.max(estimated);
            }
        }
        Self { document, section, header, rows, column_units }
    }

    fn row(&self, index: usize, geometry: &Geometry, theme: &ThemeSnapshot) -> Div {
        let block = &self.document.blocks[index];
        let BlockKind::TableRow { header, cells, .. } = &block.kind else { return div() };
        let line = ui_style::blend(theme.border, theme.panel, 0.6);
        let stripe = ui_style::blend(theme.sidebar, theme.panel, 0.32);
        let fill = if *header { ui_style::blend(theme.accent, theme.panel, 0.11) }
            else if index % 2 == 0 { stripe } else { theme.panel };
        let row = div().relative().w_full().h(px(geometry.row)).flex_none().bg(rgb(fill))
            .border_b_1().border_color(rgb(line))
            .when(*header, |d| d.font_weight(FontWeight::SEMIBOLD));
        let scroll = -f32::from(geometry.columns.offset().x);
        let visible_columns = cells.iter().enumerate().skip(1).chain(cells.first().map(|cell| (0, cell)));
        row.children(visible_columns.filter_map(|(column, cell)| {
            let (mut left, width) = geometry.column(column)?;
            if column == 0 {
                left = scroll;
            } else if left + width <= scroll + geometry.edges[1] || left >= scroll + geometry.viewport + 1. {
                return None;
            }
            let value = cell.spans.first().map_or("", |span| span.text.as_ref());
            Some(div().id(("worksheet-cell", (index * 64 + column) as u64))
                .absolute().top_0().left(px(left)).w(px(width)).h_full().overflow_hidden()
                .flex().items_center().px(px(theme.gap)).border_r_1().border_color(rgb(line))
                .when(column == 0, |d| d.bg(rgb(ui_style::blend(theme.sidebar, fill, 0.5))))
                .child(ui_elided_label::label(value.to_owned(), theme.details_font_size, ui_elided_label::Elide::Tail))
                .when(value.chars().take(17).count() > 16, |d| {
                    let hint = value.to_owned();
                    let theme = theme.clone();
                    d.tooltip(move |_, cx| cx.new(|_| ui_style::Hint { text: hint.clone(), theme: theme.clone() }).into())
                }))
        }))
    }
}

#[derive(Clone)]
struct Geometry {
    row: f32,
    edges: Arc<[f32]>,
    viewport: f32,
    columns: ScrollHandle,
}

impl Geometry {
    fn column(&self, index: usize) -> Option<(f32, f32)> {
        let right = *self.edges.get(index + 1)?;
        let left = self.edges[index];
        Some((left, right - left))
    }
}

#[derive(Default)]
pub(crate) struct Grid {
    sheet: Option<Arc<Sheet>>,
    rows: UniformListScrollHandle,
    columns: ScrollHandle,
    vertical_grab: Rc<Cell<Option<f32>>>,
    horizontal_grab: Rc<Cell<Option<f32>>>,
}

impl Grid {
    pub(crate) fn sync(&mut self, sheet: Option<(Arc<Document>, Range<usize>)>) {
        match sheet {
            Some((document, section)) => {
                if self.sheet.as_ref().is_some_and(|current|
                    Arc::ptr_eq(&current.document, &document) && current.section == section) {
                    return;
                }
                *self = Self { sheet: Some(Arc::new(Sheet::new(document, section))), ..Default::default() };
            }
            None if self.sheet.is_some() => *self = Self::default(),
            None => {}
        }
    }

    pub(crate) fn render(&self, theme: &ThemeSnapshot, width: f32, focus: FocusHandle) -> Div {
        let Some(sheet) = &self.sheet else { return div() };
        let inset = body_style::inset(theme).min(10.);
        let viewport = (width - inset * 2. - RAIL - 2.).max(1.);
        let font = theme.details_font_size;
        let mut edges = vec![0.];
        let mut content_width = 0.;
        for (index, units) in sheet.column_units.iter().enumerate() {
            let width = if index == 0 { (font * 4.25).max(44.) }
                else { (font * (units + 1.) + theme.gap * 2.).clamp(font * 4.5, font * 17.) };
            content_width += width.ceil();
            edges.push(content_width);
        }
        let geometry = Geometry {
            row: (theme.details_font_size * 1.55 + theme.gap).ceil().max(24.),
            edges: edges.into(),
            viewport,
            columns: self.columns.clone(),
        };
        let rows = self.rows.0.borrow().base_handle.clone();
        let grid = if let Some(header) = sheet.header {
            let header = sheet.row(header, &geometry, theme);
            let items = sheet.rows.clone();
            let count = items.len();
            let data = sheet.clone();
            let style = theme.clone();
            let list = uniform_list("worksheet-rows", count, move |visible, _, _| {
                visible.map(|row| data.row(items.start + row, &geometry, &style)).collect()
            }).track_scroll(self.rows.clone()).flex_1().min_h_0().w_full();
            div().relative().flex_1().min_w_0().min_h_0().flex()
                .child(div().id("worksheet-columns").relative().flex_1().min_w_0().min_h_0()
                    .overflow_hidden().track_scroll(&self.columns)
                    .child(div().w(px(content_width.max(viewport))).h_full().flex().flex_col()
                        .child(header).child(list)))
                .child(rail(true, rows.clone(), self.vertical_grab.clone(), theme))
                .child(wheel(rows.clone(), self.columns.clone()))
        } else {
            div().flex_1().min_h_0().flex().items_center().justify_center()
                .text_color(rgb(theme.muted)).child(tr("preview.worksheet.empty"))
        };
        let keyboard = focus.clone();
        let horizontal = self.columns.clone();
        let vertical = rows;
        let reader = body_style::workspace(theme).id("worksheet-reader").size_full().min_h_0().min_w_0()
            .p(px(inset)).track_focus(&focus).tab_stop(true)
            .on_mouse_down(MouseButton::Left, move |_, w, _| w.focus(&focus))
            .on_key_down(move |event, w, cx| {
                if !keyboard.is_focused(w) || event.keystroke.modifiers.modified() { return; }
                let page = f32::from(vertical.bounds().size.height);
                let step = match event.keystroke.key.as_str() {
                    "up" => -40., "down" => 40., "pageup" => -page, "pagedown" => page,
                    "home" => -f32::from(vertical.max_offset().height),
                    "end" => f32::from(vertical.max_offset().height),
                    "left" | "right" => {
                        let delta = if event.keystroke.key == "left" { -40. } else { 40. };
                        scroll_by(&horizontal, false, delta);
                        w.refresh(); cx.stop_propagation(); return;
                    }
                    _ => return,
                };
                scroll_by(&vertical, true, step);
                w.refresh();
                cx.stop_propagation();
            })
            .child(body_style::panel(div().size_full().min_h_0().flex().flex_col(), theme, theme.panel)
                .child(grid)
                .when(content_width > viewport + 1. && sheet.header.is_some(), |d|
                    d.child(rail(false, self.columns.clone(), self.horizontal_grab.clone(), theme)))
                .when(sheet.document.source_truncated, |d| d.child(
                    div().px(px(theme.gap)).py(px(3.)).flex_none().text_size(px(theme.details_font_size))
                        .text_color(rgb(theme.muted)).child(tr("preview.worksheet.partial")))));
        div().size_full().child(reader)
    }
}

fn scroll_by(scroll: &ScrollHandle, vertical: bool, delta: f32) {
    let old = scroll.offset();
    let maximum = scroll.max_offset();
    let next = if vertical {
        point(old.x, px((f32::from(old.y) - delta).clamp(-f32::from(maximum.height).max(0.), 0.)))
    } else {
        point(px((f32::from(old.x) - delta).clamp(-f32::from(maximum.width).max(0.), 0.)), old.y)
    };
    scroll.set_offset(next);
}

fn wheel(rows: ScrollHandle, columns: ScrollHandle) -> impl IntoElement {
    canvas(|bounds, _, _| bounds, move |_, bounds, w, _| {
        w.on_mouse_event(move |event: &ScrollWheelEvent, phase, w, cx| {
            if phase != DispatchPhase::Capture || !bounds.contains(&event.position) { return; }
            let modifiers = event.modifiers;
            if modifiers.control || modifiers.alt || modifiers.platform { return; }
            let delta = event.delta.pixel_delta(px(40.));
            let (x, y) = (f32::from(delta.x), f32::from(delta.y));
            match text_reader::policy::wheel_axis(x, y, modifiers.shift) {
                Some(text_reader::policy::WheelAxis::Vertical) => scroll_by(&rows, true, -y),
                Some(text_reader::policy::WheelAxis::Horizontal) => scroll_by(&columns, false,
                    if modifiers.shift && x == 0. { -y } else { -x }),
                None => return,
            }
            w.refresh();
            cx.stop_propagation();
        });
    }).absolute().size_full()
}

pub(super) fn rail(vertical: bool, scroll: ScrollHandle, grab: Rc<Cell<Option<f32>>>, theme: &ThemeSnapshot) -> Stateful<Div> {
    let measured = Rc::new(Cell::new(Bounds::<Pixels>::default()));
    let press_bounds = measured.clone();
    let paint_scroll = scroll.clone();
    let paint_grab = grab.clone();
    let ink = theme.muted;
    let coordinate = move |bounds: Bounds<Pixels>, at: Point<Pixels>| {
        f32::from(if vertical { at.y - bounds.top() } else { at.x - bounds.left() })
    };
    let geometry = move |bounds: Bounds<Pixels>, handle: &ScrollHandle| {
        let view = f32::from(if vertical { bounds.size.height } else { bounds.size.width });
        let maximum = f32::from(if vertical { handle.max_offset().height } else { handle.max_offset().width });
        let at = -f32::from(if vertical { handle.offset().y } else { handle.offset().x });
        (crate::scrollbar::Geometry::new(view, view + maximum), at)
    };
    div().id(("worksheet-scrollbar", vertical as u64)).flex_none()
        .when(vertical, |d| d.w(px(RAIL)).h_full())
        .when(!vertical, |d| d.w_full().h(px(RAIL))).cursor_pointer()
        .child(canvas(move |bounds, _, _| measured.set(bounds), move |bounds, _, w, _| {
            let (track, at) = geometry(bounds, &paint_scroll);
            if track.max_scroll <= 0. { return; }
            let offset = px(track.thumb_top(at));
            let width = px(crate::scrollbar::thumb_width(bounds.contains(&w.mouse_position()), paint_grab.get().is_some()));
            let thumb = if vertical {
                Bounds::new(point(bounds.left() + (bounds.size.width - width) / 2., bounds.top() + offset), size(width, px(track.thumb)))
            } else {
                Bounds::new(point(bounds.left() + offset, bounds.top() + (bounds.size.height - width) / 2.), size(px(track.thumb), width))
            };
            w.paint_quad(fill(thumb, rgb(ink)).corner_radii(width / 2.));
            let drag = paint_grab.clone();
            let handle = paint_scroll.clone();
            w.on_mouse_event(move |event: &MouseMoveEvent, phase, w, cx| {
                if phase != DispatchPhase::Capture { return; }
                let Some(grabbed) = drag.get() else { return; };
                if event.pressed_button != Some(MouseButton::Left) { drag.set(None); return; }
                let (track, at) = geometry(bounds, &handle);
                scroll_by(&handle, vertical, track.scroll_at(coordinate(bounds, event.position) - grabbed) - at);
                w.refresh(); cx.stop_propagation();
            });
            let drag = paint_grab.clone();
            w.on_mouse_event(move |_: &MouseUpEvent, phase, _, _| {
                if phase == DispatchPhase::Capture { drag.set(None); }
            });
        }).size_full())
        .on_mouse_down(MouseButton::Left, move |event, w, cx| {
            let bounds = press_bounds.get();
            let (track, at) = geometry(bounds, &scroll);
            if track.max_scroll <= 0. { return; }
            let position = coordinate(bounds, event.position);
            let start = track.thumb_top(at);
            let offset = if (start..=start + track.thumb).contains(&position) { position - start } else { track.thumb / 2. };
            grab.set(Some(offset));
            scroll_by(&scroll, vertical, track.scroll_at(position - offset) - at);
            w.refresh(); cx.stop_propagation();
        })
}
