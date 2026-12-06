//! Shared PDF toolbar composition. Owners supply real commands, editable input,
//! native popup lifetime and accessibility routes; no hidden state lives here.
use crate::chrome_ui::model::{Item, Model};
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};

#[path = "pdf_toolbar_layout.rs"]
pub(super) mod popup_layout;

/// Pagination is previous / input / page count / jump / next. Zoom is
/// minus / percentage / plus. Fixed arrays make the two complete groups explicit
/// at both call sites. Child controls retain their existing size and routes.
pub(crate) struct Groups {
    /// Compact hosts move jump and +/- zoom commands into their native More menu.
    pub compact: bool,
    pub navigation: AnyElement,
    pub pagination: [AnyElement; 5],
    pub zoom: [AnyElement; 3],
    /// Empty in a narrow Inspector. These same commands remain in the native
    /// More menu; a wide popup may additionally show them inline.
    pub secondary: Vec<AnyElement>,
    pub overflow: AnyElement,
}

fn atomic(controls: impl IntoIterator<Item = AnyElement>, gap: f32) -> Div {
    // The default flex direction is a non-wrapping row. Only the outer toolbar
    // can wrap; it sees whole groups rather than individual buttons or labels.
    div()
        .flex()
        .items_center()
        .flex_shrink_0()
        .whitespace_nowrap()
        .gap(px(gap))
        .children(controls)
}

fn pagination(controls: impl IntoIterator<Item = AnyElement>, gap: f32) -> Div {
    // Match InputRole::PdfControl's font and centered line box, so the page
    // number and total share a baseline at every theme size and display scale.
    let font_size = crate::ui_style::Typography::BODY;
    atomic(controls, gap)
        .text_size(px(font_size))
        .line_height(px((font_size * 1.5).ceil()))
}

pub(crate) fn toolbar(theme: &ThemeSnapshot, groups: Groups) -> Div {
    if groups.compact {
        let [previous, input, count, _jump, next] = groups.pagination;
        let [_minus, percentage, _plus] = groups.zoom;
        return div()
            .min_w_0()
            .w_full()
            .min_h(px(34.))
            .px(px(theme.gap * 1.5)).py(px(theme.gap * 0.5))
            .border_b_1().border_color(rgb(theme.border))
            .flex()
            .items_center()
            .flex_shrink_0()
            .whitespace_nowrap()
            .gap(px(3.))
            .child(groups.navigation)
            .child(pagination([previous, input, count, next], 3.))
            .child(div().flex_1().min_w_0())
            .child(atomic([percentage, groups.overflow], 3.));
    }
    let gap = theme.gap * 0.5;
    let pagination = pagination(groups.pagination, gap);
    let zoom = atomic(groups.zoom, gap);
    let mut actions = atomic([zoom.into_any_element()], gap);
    if !groups.secondary.is_empty() {
        actions = actions.child(atomic(groups.secondary, gap));
    }
    actions = actions.child(groups.overflow);
    div()
        .min_w_0()
        .w_full()
        .flex()
        .items_center()
        .px(px(theme.gap * 1.5)).py(px(theme.gap * 0.5))
        .border_b_1().border_color(rgb(theme.border))
        .flex_shrink_0()
        .gap(px(gap))
        .child(groups.navigation)
        .child(pagination)
        .child(div().flex_1().min_w_0())
        .child(actions)
}

/// The floating reader gives paging its own group beside reading and zoom tools.
pub(crate) struct PopupGroups {
    pub navigation: AnyElement,
    pub pagination: [AnyElement; 4],
    pub zoom: [AnyElement; 3],
    pub overflow: AnyElement,
    pub fullscreen: AnyElement,
    pub text: super::pdf_text_controls::Parts,
}
pub(super) fn popup_toolbar(theme: &ThemeSnapshot, plan: popup_layout::Plan, groups: PopupGroups) -> Div {
    use super::common_header::{tool_row, tool_strip};
    use popup_layout::Arrangement;

    let radii = crate::ui_style::CornerRadii::new(theme);
    let segments = crate::ui_style::ChoiceGroup::new(
        "pdf-page-text-segment", Some(if groups.text.showing_text { 141 } else { 151 }), theme,
    ).transparent_segments(radii.control);
    let [page, text] = groups.text.modes;
    let track = div().flex().items_center().gap(px(super::header_layout::TOOL_GAP))
        .child(segments.item(151, page)).child(segments.item(141, text));
    let reading = div().flex().items_center().flex_none().gap(px(plan.gap))
        .child(groups.navigation).child(segments.finish(track));
    let font_size = crate::ui_style::Typography::BODY;
    let pages = pagination(groups.pagination, plan.gap);
    let [minus, percent, plus] = groups.zoom;
    let zoom = atomic(plan.zoom_steps.then_some(minus), plan.gap).child(percent)
        .children(plan.zoom_steps.then_some(plus));
    let actions = [groups.text.toggle, groups.fullscreen, groups.overflow];
    let row = || tool_row(theme).gap(px(plan.gap));
    let strip = tool_strip(theme).bg(crate::ui_style::surface(theme, super::common_header::chrome_color(theme)))
        .border_b_1();
    let strip = if plan.arrangement == Arrangement::Wrapped {
        strip.child(row().justify_between().child(reading).child(atomic(actions, plan.gap)))
            .child(row().justify_between().child(pages).child(zoom))
    } else {
        let trailing = atomic([zoom.into_any_element()].into_iter().chain(actions), plan.gap);
        let row = if plan.arrangement == Arrangement::Centered {
            row().child(div().flex().flex_1().min_w_0().child(reading))
                .child(pages)
                .child(div().flex().flex_1().min_w_0().justify_end().child(trailing))
        } else {
            row().justify_between().child(reading).child(pages).child(trailing)
        };
        strip.child(row)
    };
    div().w_full().min_w_0().flex().flex_col().flex_none()
        .font(crate::ui_style::font(theme)).text_size(px(font_size))
        .text_color(rgb(theme.text)).child(strip).children(groups.text.search)
}

/// These are the product's native menu Items, including their captured IDs,
/// enabled/selected/radio state and any real reading-mode submenu. A capability
/// absent from an owner is omitted rather than presented as an inert command.
pub(crate) struct Overflow {
    pub fit: Vec<Item>,
    pub rotate: Item,
    pub reading_mode: Option<Item>,
    pub thumbnails: Option<Item>,
    pub jump: Option<Item>,
}

pub(crate) fn overflow_model(controls: Overflow) -> Model {
    let mut items = controls.fit.into_iter().map(Item::highlight_only).collect::<Vec<_>>();
    items.push(Item::separator());
    items.push(controls.rotate);
    let reading: Vec<_> = controls
        .reading_mode
        .into_iter()
        .chain(controls.thumbnails)
        .collect();
    if !reading.is_empty() {
        items.push(Item::separator());
        items.extend(reading);
    }
    if let Some(jump) = controls.jump {
        items.push(Item::separator());
        items.push(jump);
    }
    Model::plain(items)
}

pub(crate) fn reading_modes(id: u64, mode: fm_application::preview_model::pdf_reader::Mode) -> Item {
    use fm_application::preview_model::pdf_reader::Mode;
    let tr = fm_settings::localization::tr;
    let options = [
        (Mode::Single, "preview.pdf.single_page"),
        (Mode::Continuous, "preview.pdf.continuous"),
        (Mode::Spread, "preview.pdf.spread"),
        (Mode::Overview, "preview.pdf.overview"),
    ];
    Item::submenu(id, tr("preview.pdf.reading_mode"), options.into_iter().enumerate()
        .map(|(index, (value, key))| Item::command(id + 1 + index as u64, tr(key))
            .selected(mode == value).radio(id))
        .collect())
}

pub(crate) fn quality(cx: &gpui::App) -> fm_application::preview_model::pdf::Quality {
    cx.try_global::<crate::shared_preferences::Shared>()
        .map(|shared| shared.0.read(cx).prefs.view.pdf_quality)
        .unwrap_or_default()
}

pub(crate) fn set_quality(value: fm_application::preview_model::pdf::Quality, cx: &mut gpui::App) {
    if let Some(settings) = cx.try_global::<crate::shared_preferences::Shared>().map(|state| state.0.clone()) {
        settings.update(cx, |state, cx| {
            state.change(|prefs| prefs.view.pdf_quality = value, cx);
        });
    }
}

pub(crate) fn quality_menu(id: u64, selected: fm_application::preview_model::pdf::Quality) -> Item {
    use fm_application::preview_model::pdf::Quality;
    let tr = fm_settings::localization::tr;
    Item::submenu(id, tr("preview.pdf.quality"), Quality::ALL.into_iter()
        .zip(["preview.pdf.quality_standard", "preview.pdf.quality_high"])
        .enumerate()
        .map(|(index, (value, key))| Item::command(id + 1 + index as u64, tr(key))
            .selected(selected == value).radio(id))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;

    #[test]
    fn native_overflow_retains_host_command_identity_and_capability_state() {
        let fit = vec![
            Item::command(1, "page").selected(true).radio(1),
            Item::command(2, "width").enabled(false).radio(1),
        ];
        let reading = Item::submenu(4, "reading", vec![Item::command(40, "single")]);
        let model = overflow_model(Overflow {
            fit,
            rotate: Item::command(3, "rotate"),
            reading_mode: Some(reading),
            thumbnails: Some(Item::command(5, "thumbs").selected(true)),
            jump: Some(Item::command(6, "jump")),
        });
        let commands: Vec<_> = model.items.iter().filter(|item| item.id != 0).collect();
        assert_eq!(
            commands.iter().map(|item| item.id).collect::<Vec<_>>(),
            vec![1, 2, 3, 4, 5, 6]
        );
        assert!(commands[0].selected && commands[0].choice);
        assert!(!commands[0].show_choice_mark && !commands[1].show_choice_mark);
        assert!(commands[4].show_choice_mark);
        assert!(commands[0].focusable());
        assert!(!commands[1].enabled);
        assert_eq!(commands[0].selection_group, Some(1));
        assert_eq!(commands[1].selection_group, Some(1));
        assert!(matches!(&commands[3].kind,
            crate::chrome_ui::model::Kind::Submenu(children) if children[0].id == 40));
        assert!(commands[4].selected);
    }

    #[test]
    fn absent_reading_features_add_neither_placeholder_commands_nor_empty_sections() {
        let model = overflow_model(Overflow {
            fit: vec![Item::command(1, "page"), Item::command(2, "width")],
            rotate: Item::command(3, "rotate"),
            reading_mode: None,
            thumbnails: None,
            jump: None,
        });
        assert_eq!(model.items.len(), 4);
        assert_eq!(model.items.last().unwrap().id, 3);
        assert_eq!(model.items.iter().filter(|item| item.id == 0).count(), 1);
    }
}
