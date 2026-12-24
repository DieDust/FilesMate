//! Approved C sidebar: common ink/label columns and dense, integrated drive rows.
use crate::{
    chrome_ui::{self as chrome, Density, Icon},
    ui_elided_label, ui_style,
};
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};
#[derive(Clone, Copy)]
pub(crate) struct Metrics {
    pub label: f32,
    pub secondary: f32,
    pub row: f32,
    pub heading: f32,
    pub icon: f32,
    pub slot: f32,
    pub gap: f32,
    pub padding: f32,
    pub radius: f32,
    pub drive: f32,
}
pub(crate) fn metrics(t: &ThemeSnapshot) -> Metrics {
    let details=crate::views::presentation::DetailsMetrics::main(t);
    Metrics {
        label: t.font_size,
        secondary: t.details_font_size,
        row: (t.font_size * 1.5 + 10.).ceil().max(30.),
        heading: (t.details_font_size * 1.5 + 8.).ceil(),
        icon: chrome::ChromeRoles::TOOLBAR_ICON,
        slot: details.icon_slot.max(20.),
        gap: details.name_gap.max(7.),
        padding: 12.,
        radius: if t.explorer { 4. } else { ui_style::Metrics::new(t).row_radius },
        drive: (t.font_size * 1.5 + 20.).ceil().max(40.),
    }
}
fn selected(d: Stateful<Div>, value: bool, t: &ThemeSnapshot) -> Stateful<Div> {
    d.relative()
        .rounded(px(metrics(t).radius))
        .text_color(rgb(if value && !t.explorer { t.accent } else { t.text }))
        .when(value, |d| {
            d.bg(ui_style::surface(t, ui_style::explorer::sidebar_selection(t)))
            .when(!t.explorer, |d| d.font_weight(FontWeight::MEDIUM))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(relative(0.3))
                    .h(relative(0.4))
                    .w(px(3.))
                    .rounded_full()
                    .bg(rgb(t.accent)),
            )
        })
        .hover(|d| {
            if value && t.explorer {
                return d.bg(ui_style::surface(t, ui_style::explorer::sidebar_selection(t)));
            }
            d.bg(ui_style::role_surface(
                t,
                if value {
                    ui_style::SurfaceRole::FileSelectedHover
                } else {
                    ui_style::SurfaceRole::FileHover
                },
            ))
        })
}
pub(crate) fn item(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    icon: AnyElement,
    is_selected: bool,
    density: Density,
    t: &ThemeSnapshot,
) -> Stateful<Div> {
    selected(item_body(id, label, icon, density, t), is_selected, t)
}
pub(crate) fn item_body(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    icon: AnyElement,
    density: Density,
    t: &ThemeSnapshot,
) -> Stateful<Div> {
    let m = metrics(t);
    let label = label.into();
    let hint = label.to_string();
    let theme = t.clone();
    div()
            .id(id)
            .w_full().h(px(m.row))
            .min_w_0()
            .flex_none()
            .flex()
            .items_center()
            .px(px(if density.sidebar_labels() {
                m.padding
            } else {
                4.
            }))
            .gap(px(if density.sidebar_labels() { m.gap } else { 0. }))
            .font(ui_style::font(t))
            .text_size(px(m.label))
            .cursor_pointer()
            .child(
                div()
                    .w(px(m.slot))
                    .h(px(m.row))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon),
            )
            .when(density.sidebar_labels(), |d| {
                d.child(div().flex_1().min_w_0().child(ui_elided_label::label(
                    label,
                    m.label,
                    ui_elided_label::Elide::Tail,
                )))
            })
            .tooltip(move |_, cx| {
                cx.new(|_| ui_style::Hint {
                    text: hint.clone(),
                    theme: theme.clone(),
                })
                .into()
            })
}
const SIDE_INSET: f32 = 8.;

pub(crate) const PIN_TILE_ICON: f32 = 21.;
pub(crate) const PIN_GRID_GAP: f32 = 6.;

/// Keep the same column tracks when pins are added or removed, even on the first row.
pub(crate) fn pin_grid_columns(width: f32, font_size: f32) -> usize {
    let available = (width - SIDE_INSET * 2.).max(0.);
    let min_tile = (font_size * 5.).max(60.);
    (((available + PIN_GRID_GAP) / (min_tile + PIN_GRID_GAP)).floor() as usize).max(1)
}

fn pin_tile_height(font_size: f32) -> f32 {
    (font_size * 3.9).ceil().max(57.)
}

#[::core::prelude::v1::test]
fn pin_grid_fits_sidebar_and_font_size() {
    assert_eq!(pin_grid_columns(176., 12.), 2);
    assert_eq!(pin_grid_columns(212., 12.), 3);
    assert_eq!(pin_grid_columns(246., 12.), 3);
    assert_eq!(pin_grid_columns(212., 17.), 2);
    assert_eq!(pin_grid_columns(280., 12.), 4);
    assert_eq!(pin_grid_columns(176., 20.), 1);
    assert_eq!(pin_grid_columns(60., 12.), 1);
    assert_eq!(pin_tile_height(12.), 57.);
    for size in 10..=20 {
        let size = size as f32;
        assert!(pin_tile_height(size) >= PIN_TILE_ICON + 3. + (size * 1.3).ceil() + 12.);
    }
}

pub(crate) fn pin_tile_body(
    id: impl Into<ElementId>,
    label: String,
    hint: String,
    icon: AnyElement,
    selected: bool,
    t: &ThemeSnapshot,
) -> Stateful<Div> {
    let theme = t.clone();
    let size = t.details_font_size;
    div().id(id).w_full().min_w_0().h(px(pin_tile_height(size)))
        .flex_none().flex().flex_col().items_center().justify_center()
        .gap(px(3.)).px(px(2.)).pb(px(1.)).cursor_pointer().font(ui_style::font(t))
        .line_height(px((size * 1.3).ceil()))
        .when(selected, |tile| {
            let fill = ui_style::ink(t, ui_style::SurfaceRole::FileSelected);
            let ink = if ui_style::color_math::dark_surface(fill) { t.text } else { t.accent };
            tile.text_color(rgb(ui_style::color_math::readable(ink, fill, 4.5)))
                .font_weight(FontWeight::MEDIUM)
        })
        .child(div().flex_none().size(px(PIN_TILE_ICON)).flex().items_center().justify_center().child(icon))
        .child(div().w_full().min_w_0().child(
            ui_elided_label::label(label, size, ui_elided_label::Elide::Middle)
                .with_inherited_line_height().align_center_ink(),
        ))
        .tooltip(move |_, cx| {
            cx.new(|_| ui_style::Hint { text: hint.clone(), theme: theme.clone() }).into()
        })
}

pub(crate) fn layout(
    groups: Vec<AnyElement>,
    density: Density,
    t: &ThemeSnapshot,
    footer: Option<AnyElement>,
) -> Stateful<Div> {
    div()
        .id("approved-sidebar")
        .w(px(if density.sidebar_labels() {
            chrome::metrics(t).sidebar_width
        } else {
            52.
        }))
        .h_full()
        .min_h_0()
        .flex_none()
        .overflow_hidden()
        .flex()
        .flex_col()
        .px(px(if density.sidebar_labels() { SIDE_INSET } else { 4. }))
        .pt(px(8.))
        .pb(px(4.))
        // The shell paints the frame. The neighboring content panel owns the
        // single separator and its curved corner; don't paint a T junction.
        .child(
            div()
                .id("approved-sidebar-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .pb(px(10.))
                .children(groups),
        )
        .children(footer)
}
pub(crate) fn group(
    header: AnyElement,
    items: Vec<AnyElement>,
    first: bool,
    t: &ThemeSnapshot,
) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .gap(px(1.))
        .when(!first, |d| {
            d.mt(px(t.gap.min(6.))).child(
                div()
                    .mx(px(metrics(t).padding))
                    .h(px(1.))
                    .flex_none()
                    .bg(rgb(ui_style::blend(t.border, t.sidebar, 0.48))),
            )
        })
        .child(header)
        .children(items)
}
pub(crate) fn heading(
    label: impl Into<SharedString>,
    icon: Icon,
    trailing: Option<AnyElement>,
    density: Density,
    t: &ThemeSnapshot,
) -> Div {
    let side = if density.sidebar_labels() { 16. } else { metrics(t).icon };
    heading_with_icon(label, icon.render(t, side, t.muted).into_any_element(), trailing, density, t)
}

pub(super) fn heading_with_icon(
    label: impl Into<SharedString>,
    icon: AnyElement,
    trailing: Option<AnyElement>,
    density: Density,
    t: &ThemeSnapshot,
) -> Div {
    let m = metrics(t);
    let heading = div()
        .h(px(m.heading))
        .line_height(px(m.heading))
        .flex_none()
        .flex()
        .items_center()
        .px(px(if density.sidebar_labels() {
            m.padding
        } else {
            4.
        }))
        .text_size(px(m.secondary))
        .when(!t.explorer, |d| d.font_weight(FontWeight::MEDIUM))
        .when(t.explorer && density.sidebar_labels(), |d| d.pl(px(3.)))
        .text_color(rgb(t.muted));
    if !density.sidebar_labels() {
        return heading.child(icon);
    }
    heading.gap(px(m.gap))
        .child(div().w(px(m.slot)).flex_none().flex().items_center().justify_center().child(icon))
        .child(div().flex_1().min_w_0().child(
            ui_elided_label::label(label, m.secondary, ui_elided_label::Elide::Tail)
                .with_inherited_line_height()
                .with_clipped_tooltip(Some(t)),
        ))
        .children(trailing)
}
/// Use the final space after the icon, padding and any sidebar animation.
/// Both fonts share one baseline, even when the two text sizes differ.
pub(crate) fn drive_caption(
    label: SharedString,
    letter: Option<char>,
    capacity: &str,
    fraction: Option<f32>,
    t: &ThemeSnapshot,
) -> impl IntoElement + use<> {
    use crate::operation_history::middle_ellipsis::fit_middle;
    let m = metrics(t);
    let muted = t.muted;
    let capacity = super::capacity_text::compact(capacity, fm_settings::localization::tr(" · 已用"));
    canvas(move |bounds, window, _| {
        let style = window.text_style();
        let shape = |s: &str, size, color| {
            let run = TextRun {
                len: s.len(), font: style.font(), color, background_color: None,
                underline: None, strikethrough: None,
            };
            window.text_system().shape_line(s.to_owned().into(), px(size), &[run], None)
        };
        let name = |s: &str| shape(s, m.label, style.color);
        let usage = |s: &str| shape(s, m.secondary, rgb(muted).into());
        let width = bounds.size.width;
        let gap = px(m.gap.max(5.));
        let short = letter.map(|c| format!("{c}:")).unwrap_or_else(|| label.to_string());
        let root = name(&short);
        let available = (width - root.width - gap).max(px(0.));
        let mut right = usage(&capacity);
        if right.width > available {
            let text = if let Some(fraction) = fraction {
                super::capacity_text::fit_reading(&capacity, fraction, |s| usage(s).width <= available)
            } else {
                fit_middle(&capacity, available.into(), |s| usage(s).width.into())
            };
            right = usage(&text);
        }
        let left = if &label[..] == short.as_str() {
            root
        } else {
            let room = width - right.width - gap;
            let shown = fit_middle(&label, room.into(), |s| name(s).width.into());
            // A shortened share name must still identify its mapped drive.
            if shown.ends_with(&format!("({short})")) { name(&shown) } else { root }
        };
        (left, right)
    }, |bounds, (left, right), window, cx| {
        let ascent = left.ascent.max(right.ascent);
        let descent = left.descent.max(right.descent);
        let baseline = bounds.top() + (bounds.size.height + ascent - descent) / 2.;
        for (x, line) in [(bounds.left(), left), (bounds.right() - right.width, right)] {
            if !line.text.is_empty() && line.width <= bounds.size.width {
                let origin = point(x, baseline - line.ascent);
                let _ = line.paint(origin, line.ascent + line.descent, window, cx);
            }
        }
    }).flex_1().min_w_0().h(px((m.label.max(m.secondary) * 1.5).ceil()))
}

pub(crate) fn capacity_bar(fraction: f32, t: &ThemeSnapshot) -> Div {
    let fill_color = if fraction >= 0.90 { t.danger } else { t.accent };
    div().h(px(4.)).flex_none().w_full().rounded_full()
        .bg(ui_style::surface(t, ui_style::blend(t.border, t.panel, 0.65)))
        .child(div().h_full().w(relative(fraction)).rounded_full().bg(rgb(fill_color)))
}

pub(crate) fn drive(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    capacity: impl Into<SharedString>,
    used: u64,
    total: u64,
    density: Density,
    t: &ThemeSnapshot,
    letter: Option<char>,
    mapped: bool,
    is_selected: bool,
    show_hint: bool,
) -> Stateful<Div> {
    let m = metrics(t);
    let label = label.into();
    let capacity = capacity.into();
    let hint = format!("{label}\n{capacity}");
    let theme = t.clone();
    let bar = chrome::capacity_fraction(used, total);
    // The expanded caption already shows the drive letter. Reserve the
    // miniature on the disk itself for the collapsed, icon-only rail.
    let ink = if is_selected { t.accent } else { t.text };
    let icon = if !density.sidebar_labels() {
        Icon::SidebarDrive(letter).render(t, chrome::ChromeRoles::SIDEBAR_DRIVE_ICON, ink)
    } else if crate::ui_icons::locations::enabled(t) {
        crate::ui_icons::locations::drive(letter, mapped, m.icon, ink)
    } else {
        Icon::Drive.render(t, m.icon, ink)
    };
    let row = div()
        .id(id).w_full()
        .h_auto().min_h(px(if density.sidebar_labels() {m.drive}else{m.row}))
        .min_w_0()
        .flex_none()
        .flex()
        .flex_col().justify_center()
        .px(px(if density.sidebar_labels() {
            m.padding
        } else {
            4.
        }))
        .gap(px(4.))
        .cursor_pointer()
        .child(
            div()
                .w_full().min_w_0()
                .flex()
                .items_center()
                .gap(px(if density.sidebar_labels() { m.gap } else { 0. }))
                .child(div().w(px(m.slot)).flex_none().flex().items_center().justify_center().child(icon))
                .when(density.sidebar_labels(), |d| d.child(
                    drive_caption(label, letter, &capacity, bar, t)
                ))
                .when(!density.sidebar_labels(), |d| d.justify_center()),
        )
        .when(density.sidebar_labels(), |d| {
            d.children(bar.map(|fraction| if t.explorer {
                div().pl(px(m.slot + m.gap)).child(capacity_bar(fraction, t))
            } else { capacity_bar(fraction, t) }))
        })
        .when(show_hint, |row| row.tooltip(move |_, cx| {
            cx.new(|_| ui_style::Hint {
                text: hint.clone(),
                theme: theme.clone(),
            })
            .into()
        }));
    selected(row, is_selected, t)
}
