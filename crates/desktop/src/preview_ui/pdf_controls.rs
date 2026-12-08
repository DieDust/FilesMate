//! Shared PDF menu items. Hosts keep each command tied to the active document.
use crate::chrome_ui::model::{Item, Model};
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};

pub(crate) fn page_rail(
    theme: &ThemeSnapshot, page_count: u32, previous: AnyElement, page: AnyElement, next: AnyElement,
) -> Div {
    let digits = page_count.max(1).ilog10() + 1;
    let width = (digits as f32 * theme.details_font_size * 0.72 + 18.).max(38.);
    let muted = super::markdown_view::colors::readable(theme.muted, theme.raised, 4.5);
    super::floating_capsule::horizontal_shell(theme)
        .gap(px(4.))
        .child(previous)
        .child(div().w(px(width)).child(page))
        .child(div().text_color(rgb(muted)).text_size(px((theme.details_font_size - 0.5).max(11.5)))
            .px(px(2.)).line_height(relative(1.15)).child(format!("/ {page_count}")))
        .child(next)
}

/// Vertical floating search + pagination items for Standalone Space PDF preview.
/// Zoom controls live in the unified top-bar `ZoomPill`.
pub(crate) fn vertical_page_items(
    theme: &ThemeSnapshot,
    current_page: u32,
    page_count: u32,
    search_toggle: AnyElement,
    previous: AnyElement,
    page: AnyElement,
    next: AnyElement,
) -> Vec<AnyElement> {
    let readout = super::floating_capsule::vertical_counter_readout(
        theme,
        page,
        current_page as usize,
        page_count as usize,
    );
    vec![
        search_toggle,
        super::floating_capsule::vertical_divider(theme).into_any_element(),
        previous,
        readout,
        next,
    ]
}

pub(crate) fn floating_page_rail(rail: Div, theme: &ThemeSnapshot, _compact: bool) -> Div {
    super::common_header::bottom_center_hud(rail.into_any_element(), theme)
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
        .unwrap_or(fm_application::preview_model::pdf::Quality::High)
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
