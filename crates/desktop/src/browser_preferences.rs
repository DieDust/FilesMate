//! State needed to apply the next settings revision. The settings entity
//! owns the full document, including sessions, bookmarks and extension data.
use crate::{folder_view_memory::AppliedSort, search_order_bridge, search_usage::AppliedSearch};
use fm_settings::{Preferences, localization::Language, sidebar::CloudFolder};
use std::rc::Rc;

#[derive(Clone)]
pub(super) struct AppliedPreferences {
    pub sort: AppliedSort,
    pub show_hidden: bool,
    pub default_recursive: bool,
    pub recursive_depth: u16,
    pub cloud_folders: Vec<CloudFolder>,
    pub language: Option<Language>,
    pub use_system_file_icons: bool,
    pub font: String,
    pub name_size: f32,
    pub details_size: f32,
    pub search: AppliedSearch,
    pub app_order: search_order_bridge::Effective,
}

impl AppliedPreferences {
    pub fn read(p: &Preferences) -> Rc<Self> {
        Rc::new(Self {
            sort: AppliedSort::read(p),
            show_hidden: p.view.show_hidden,
            default_recursive: p.view.default_recursive,
            recursive_depth: p.recursive_depth,
            cloud_folders: p.sidebar.cloud_folders.clone(),
            language: p.language,
            use_system_file_icons: p.effective_system_file_icons(),
            font: p.font.clone(),
            name_size: p.name_size,
            details_size: p.details_size,
            search: AppliedSearch::from(&p.search),
            app_order: search_order_bridge::read_effective(p),
        })
    }
}
