//! Shared read-only section navigation for the sidebar and the Space preview.
use super::{office_pages67::Pages, worksheet};
use crate::{semantic, ui_catalog::Glyph, ui_elided_label, ui_style};
use fm_contracts::ThemeSnapshot;
use fm_platform_windows::accessibility::Role;
use fm_settings::localization::{format, tr};
use gpui::{prelude::*, *};
use std::{cell::Cell, rc::Rc};

pub(crate) const BASE: u64 = 1 << 37;
pub(crate) const LAST: u64 = BASE + 1_400;
pub(crate) const TOGGLE: u64 = BASE - 1;
pub(crate) const PREVIOUS: u64 = BASE - 2;
pub(crate) const NEXT: u64 = BASE - 3;
const RAIL_WIDTH: f32 = 126.;
const CARD_HEIGHT: f32 = 79.;

pub(crate) type Select = Rc<dyn Fn(u64, &mut Window, &mut App)>;
pub(crate) type Route = Rc<dyn Fn(u64) -> semantic::Route>;

#[derive(Default)]
pub(crate) struct Navigation {
    vertical: UniformListScrollHandle,
    horizontal: ScrollHandle,
    grab: Rc<Cell<Option<f32>>>,
    previous: Cell<Option<(usize, bool)>>,
    pub(crate) hidden: bool,
    pub(crate) focus: Option<FocusHandle>,
}

impl Navigation {
    pub(crate) fn body_width(&self, width: f32, slides: bool) -> f32 {
        if slides && self.vertical_layout(width) {
            width - RAIL_WIDTH
        } else {
            width
        }
    }

    fn vertical_layout(&self, width: f32) -> bool {
        width >= 445. && !self.hidden
    }

    pub(crate) fn key(keystroke: &Keystroke, pages: &Pages) -> Option<u64> {
        if keystroke.modifiers.modified() || pages.count() == 0 {
            return None;
        }
        Some(match keystroke.key.as_str() {
            "pageup" | "up" => PREVIOUS,
            "pagedown" | "down" => NEXT,
            "home" => BASE,
            "end" => BASE + pages.count().saturating_sub(1) as u64,
            _ => return None,
        })
    }

    pub(crate) fn act(&mut self, command: u64, pages: &mut Pages) -> bool {
        if pages.count() == 0 {
            return false;
        }
        match command {
            TOGGLE if pages.document().is_some() => {
                self.hidden = !self.hidden;
                self.previous.set(None);
                true
            }
            PREVIOUS => pages.select(pages.selected().saturating_sub(1)),
            NEXT => pages.select(pages.selected() + 1),
            BASE..=LAST => pages.select((command - BASE) as usize),
            _ => false,
        }
    }

    pub(crate) fn toolbar(
        &self,
        pages: &Pages,
        slides: bool,
        theme: &ThemeSnapshot,
        frame: &semantic::Frame,
        select: &Select,
        route: &Route,
    ) -> Div {
        let count = format(
            "preview.office.section_count",
            &[
                ("current", (pages.selected() + 1).to_string()),
                ("total", pages.count().to_string()),
            ],
        );
        let mut bar = div()
            .flex()
            .items_center()
            .justify_between()
            .min_w_0()
            .flex_none()
            .gap(px(theme.gap * 0.5))
            .px(px((theme.gap * 1.25).max(10.)))
            .h(px(34.))
            .bg(ui_style::surface(theme, super::common_header::chrome_color(theme)))
            .border_b_1()
            .border_color(super::common_header::divider_color(theme));
        bar = if slides {
            bar.child(control(
                TOGGLE,
                tr("preview.office.slides"),
                Some(if self.hidden { Glyph::OpenPane } else { Glyph::ClosePane }),
                true,
                !self.hidden,
                theme,
                frame,
                select,
                route,
            ))
        } else {
            bar.child(div().font_weight(FontWeight::MEDIUM).text_size(px(theme.details_font_size))
                .text_color(rgb(theme.muted)).child(tr("preview.office.sheets")))
        };
        bar.child(
            div()
                .flex()
                .items_center()
                .min_w_0()
                .gap(px(theme.gap * 0.35))
                .child(control(
                    PREVIOUS,
                    tr("上一页"),
                    Some(Glyph::PreviousFile),
                    pages.can_turn(false),
                    false,
                    theme,
                    frame,
                    select,
                    route,
                ))
                .child(
                    div()
                        .flex_none()
                        .text_size(px(theme.details_font_size))
                        .text_color(rgb(theme.muted))
                        .child(count),
                )
                .child(control(
                    NEXT,
                    tr("下一页"),
                    Some(Glyph::NextFile),
                    pages.can_turn(true),
                    false,
                    theme,
                    frame,
                    select,
                    route,
                )),
        )
    }

    pub(crate) fn with_body(
        &self,
        pages: &Pages,
        width: f32,
        slides: bool,
        body: AnyElement,
        theme: &ThemeSnapshot,
        frame: &semantic::Frame,
        select: Select,
        route: Route,
        focus: FocusHandle,
    ) -> AnyElement {
        if slides && self.hidden {
            return body;
        }
        let wide = slides && self.vertical_layout(width);
        let current = (pages.selected(), wide);
        if self.previous.get() != Some(current) {
            if wide {
                self.vertical
                    .scroll_to_item(current.0, ScrollStrategy::Center);
            } else {
                self.horizontal.scroll_to_item(current.0);
            }
            self.previous.set(Some(current));
        }
        let entries: Rc<Vec<_>> = Rc::new(
            (0..pages.count())
                .map(|i| pages.section(i).unwrap_or_default())
                .collect(),
        );
        let theme_copy = theme.clone();
        let frame_copy = frame.clone();
        let nav_focus = focus.clone();
        let tile = move |i: usize| {
            tile(
                i,
                current.0,
                &entries[i],
                slides,
                &theme_copy,
                &frame_copy,
                &select,
                &route,
                nav_focus.clone(),
            )
        };
        let navigation = if wide {
            let vertical_handle = self.vertical.0.borrow().base_handle.clone();
            let list = uniform_list("office-slide-list", pages.count(), move |rows, _, _| {
                rows.map(&tile).collect()
            })
            .track_scroll(self.vertical.clone())
            .flex_1()
            .min_w_0()
            .min_h_0();
            div()
                .w(px(RAIL_WIDTH))
                .h_full()
                .flex_none()
                .flex()
                .min_h_0()
                .border_r_1()
                .border_color(super::body_style::navigation_border(theme))
                .bg(rgb(super::body_style::navigation_color(theme)))
                .child(list)
                .child(worksheet::rail(
                    true,
                    vertical_handle,
                    self.grab.clone(),
                    theme,
                ))
        } else {
            let strip = div()
                .id("office-sections-strip")
                .w_full()
                .min_w_0()
                .flex()
                .overflow_x_scroll()
                .gap(px(4.))
                .px(px(3.))
                .track_scroll(&self.horizontal)
                .children((0..pages.count()).map(tile));
            div()
                .flex()
                .flex_col()
                .flex_none()
                .min_w_0()
                .border_color(rgb(theme.border))
                .bg(rgb(theme.raised))
                .when(slides, |d| d.border_b_1())
                .when(!slides, |d| d.border_t_1())
                .child(strip)
                .child(worksheet::rail(
                    false,
                    self.horizontal.clone(),
                    self.grab.clone(),
                    theme,
                ))
        };
        let row = div()
            .size_full()
            .min_h_0()
            .min_w_0()
            .flex()
            .when(!wide, |d| d.flex_col());
        let rail = navigation
            .id("office-sections")
            .track_focus(&focus)
            .tab_stop(true);
        let area = div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .child(body);
        if slides {
            row.child(rail).child(area).into_any_element()
        } else {
            row.child(area).child(rail).into_any_element()
        }
    }
}

fn tile(
    i: usize,
    selected: usize,
    value: &(String, String),
    slides: bool,
    theme: &ThemeSnapshot,
    frame: &semantic::Frame,
    action: &Select,
    route: &Route,
    focus: FocusHandle,
) -> AnyElement {
    let id = BASE + i as u64;
    let active = i == selected;
    let title = if value.0.is_empty() {
        format(
            "preview.office.slide_number",
            &[("number", (i + 1).to_string())],
        )
    } else {
        value.0.clone()
    };
    let label = if slides {
        format(
            "preview.office.slide_number",
            &[("number", (i + 1).to_string())],
        ) + " · "
            + &title
    } else {
        title.clone()
    };
    let action = action.clone();
    let bg = ui_style::command_hover_surface(theme, active);
    let caption = theme.details_font_size.max(10.);
    let card = div()
        .id(("office-section", i))
        .flex_none()
        .min_w_0()
        .cursor_pointer()
        .rounded(px(ui_style::CornerRadii::new(theme).control))
        .border_1()
        .border_color(rgb(if active { theme.accent } else { theme.border }))
        .bg(rgb(if active { theme.selected } else { theme.panel }))
        .hover(move |d| d.bg(bg))
        .text_color(rgb(theme.text))
        .text_size(px(caption))
        .on_click(move |_, w, cx| {
            w.focus(&focus);
            action(id, w, cx);
            cx.stop_propagation();
        });
    let visual = if slides {
        card.w(px(107.))
            .h(px(CARD_HEIGHT - 8.))
            .m(px(3.))
            .px(px(5.))
            .py(px(4.))
            .flex()
            .flex_col()
            .gap(px(3.))
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .min_w_0()
                    .child(
                        div()
                            .flex_none()
                            .text_color(rgb(theme.accent))
                            .text_size(px(10.))
                            .child((i + 1).to_string()),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(ui_elided_label::label(
                                title,
                                caption,
                                ui_elided_label::Elide::Tail,
                            )),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .overflow_hidden()
                    .text_size(px((caption - 1.).max(9.)))
                    .text_color(rgb(theme.muted))
                    .child(value.1.clone()),
            )
    } else {
        let width = (title
            .chars()
            .map(|ch| if ch.is_ascii() { 0.63 } else { 1. })
            .sum::<f32>()
            * caption
            + 24.)
            .clamp(56., 170.);
        card.w(px(width))
            .h(px(29.))
            .mt(px(3.))
            .px(px(8.))
            .flex()
            .items_center()
            .child(div().min_w_0().flex_1().child(ui_elided_label::label(
                title,
                caption,
                ui_elided_label::Elide::Tail,
            )))
    };
    semantic::element(
        visual,
        id,
        1,
        Role::Button,
        label,
        Some(route(id)),
        None,
        frame,
    )
    .selected(active)
    .into_any_element()
}

fn control(
    id: u64,
    label: &str,
    icon: Option<Glyph>,
    enabled: bool,
    selected: bool,
    theme: &ThemeSnapshot,
    frame: &semantic::Frame,
    action: &Select,
    route: &Route,
) -> AnyElement {
    let action = action.clone();
    let label_owned = label.to_owned();
    let hint_theme = theme.clone();
    let hover = ui_style::command_hover_surface(theme, selected);
    let glyph_only = id == PREVIOUS || id == NEXT;
    let visual = div()
        .id(("office-navigation", id))
        .h(px(26.))
        .px(px(4.))
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(4.))
        .rounded(px(ui_style::CornerRadii::new(theme).control))
        .text_color(rgb(if enabled { theme.text } else { theme.muted }))
        .text_size(px(theme.details_font_size))
        .children(icon.map(|icon| ui_style::glyph_inherited(icon, 14.)))
        .when(!glyph_only, |d| d.child(label_owned.clone()))
        .tooltip(move |_, cx| {
            cx.new(|_| ui_style::Hint {
                text: label_owned.clone(),
                theme: hint_theme.clone(),
            })
            .into()
        })
        .when(enabled, |d| {
            d.cursor_pointer()
                .hover(move |d| d.bg(hover))
                .on_click(move |_, w, cx| {
                    action(id, w, cx);
                    cx.stop_propagation();
                })
        });
    semantic::element(
        visual,
        id,
        1,
        Role::Button,
        label.to_owned(),
        enabled.then(|| route(id)),
        None,
        frame,
    )
    .when(id == TOGGLE, |e| e.checked(selected))
    .disabled(!enabled)
    .into_any_element()
}
