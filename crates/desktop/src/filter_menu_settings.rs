//! Thin adapter to the settings owner's unique dedicated-page entry.
pub(crate) use crate::settings_tab::filter_sort_binding::Section;
use crate::*;
#[path = "menu_capabilities.rs"]
mod capabilities;
pub(crate) fn open(host: &mut Browser, section: Section, cx: &mut Context<Browser>) {
    host.open_filter_sort_settings(section, false, cx);
}
pub(crate) fn tags_supported() -> bool {
    crate::directory_sort::available("tags")
}
pub(crate) fn sort_supported(column: fm_query::ordering::SortColumn) -> bool {
    column != fm_query::ordering::SortColumn::Tags || tags_supported()
}
