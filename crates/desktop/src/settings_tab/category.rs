//! Presentation routes only. These slots never enter the preferences schema.
//! Keep the original five IDs stable for callers, accessibility and diagnostics.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(usize)]
pub(crate) enum Category {
    Appearance = 0,
    Files = 1,
    SearchIndex = 2,
    General = 3,
    Toolbar = 4,
    ViewPreview = 5,
    Skins = 6,
    FilterSort = 7,
    Bookmarks = 8,
    History = 9,
    Diagnostics = 10,
    Tags = 11,
    Shortcuts = 12,
    Devices = 13,
    Mcp = 14,
}

impl Category {
    pub const COUNT: usize = 15;
    pub const NAVIGATION: [Self; 13] = [
        Self::General,
        Self::Appearance,
        Self::Files,
        Self::Bookmarks,
        Self::Tags,
        Self::History,
        Self::ViewPreview,
        Self::SearchIndex,
        Self::Devices,
        Self::Mcp,
        Self::Shortcuts,
        Self::Toolbar,
        Self::Diagnostics,
    ];

    pub const fn index(self) -> usize {
        self as usize
    }

    /// Unknown routes go to General, never alias the last valid scroll slot.
    pub const fn from_index(index: usize) -> Self {
        match index {
            0 => Self::Appearance,
            1 => Self::Files,
            2 => Self::SearchIndex,
            3 => Self::General,
            4 => Self::Toolbar,
            5 => Self::ViewPreview,
            6 => Self::Skins,
            7 => Self::FilterSort,
            8 => Self::Bookmarks,
            9 => Self::History,
            10 => Self::Diagnostics,
            11 => Self::Tags,
            12 => Self::Shortcuts,
            13 => Self::Devices,
            14 => Self::Mcp,
            _ => Self::General,
        }
    }

    /// Legacy route 6 keeps its storage slot while sharing Appearance presentation.
    pub const fn destination(self) -> Self {
        match self { Self::Skins => Self::Appearance, other => other }
    }

    pub const fn navigation_destination(self) -> Self {
        match self.destination() {
            Self::FilterSort => Self::Files,
            destination => destination,
        }
    }

    pub const fn navigation_id(self) -> u64 {
        match self {
            Self::Tags => 52348,
            Self::Shortcuts => 52346,
            Self::Devices => 52345,
            Self::Mcp => 52344,
            // 52360 is the Light theme choice on the Appearance page.
            Self::Diagnostics => 52347,
            _ => 52350 + self.index() as u64,
        }
    }

    pub(crate) const fn icon(self) -> crate::ui_catalog::Glyph {
        use crate::ui_catalog::Glyph;
        match self {
            Self::General => Glyph::Adjust,
            Self::Appearance | Self::Skins => Glyph::Palette,
            Self::Files => Glyph::Folder,
            Self::ViewPreview => Glyph::View,
            Self::SearchIndex => Glyph::Search,
            Self::Shortcuts => Glyph::Keyboard,
            Self::Devices => Glyph::Devices,
            Self::Mcp => Glyph::Plug,
            Self::FilterSort => Glyph::Filter,
            Self::Toolbar => Glyph::Toolbar,
            Self::Bookmarks => Glyph::Bookmark,
            Self::Tags => Glyph::Tag,
            Self::History => Glyph::History,
            Self::Diagnostics => Glyph::Diagnostics,
        }
    }

    pub(crate) fn navigation_title(self) -> &'static str {
        match self {
            Self::Files => fm_settings::localization::tr("文件操作"),
            Self::Shortcuts => fm_settings::localization::tr("settings.nav.shortcuts"),
            Self::Devices => fm_settings::localization::tr("settings.nav.devices"),
            Self::Diagnostics => fm_settings::localization::tr("settings.nav.diagnostics"),
            _ => self.title(),
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::General => fm_settings::localization::tr("常规"),
            Self::Appearance => fm_settings::localization::tr("外观"),
            Self::Files => fm_settings::localization::tr("文件与文件夹"),
            Self::ViewPreview => fm_settings::localization::tr("视图与预览"),
            Self::SearchIndex => fm_settings::localization::tr("搜索与索引"),
            Self::Skins => fm_settings::localization::tr("皮肤"),
            Self::Toolbar => fm_settings::localization::tr("工具栏"),
            Self::FilterSort => fm_settings::localization::tr("文件排序"),
            Self::Bookmarks => fm_settings::localization::tr("书签"),
            Self::Tags => fm_settings::localization::tr("标签"),
            Self::History => fm_settings::localization::tr("历史记录"),
            Self::Diagnostics => fm_settings::localization::tr("诊断与恢复"),
            Self::Shortcuts => fm_settings::localization::tr("shortcuts.title"),
            Self::Devices => fm_settings::localization::tr("设备与传输"),
            Self::Mcp => fm_settings::localization::tr("mcp.nav_title"),
        }
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_navigation_target_has_its_own_artwork() {
        let mut art = std::collections::BTreeSet::new();
        for category in Category::NAVIGATION {
            assert!(art.insert(category.icon().path()), "{category:?}");
        }
    }

    #[test]
    fn legacy_route_ids_remain_stable() {
        assert_eq!(Category::Appearance.index(), 0);
        assert_eq!(Category::Files.index(), 1);
        assert_eq!(Category::SearchIndex.index(), 2);
        assert_eq!(Category::General.index(), 3);
        assert_eq!(Category::Toolbar.index(), 4);
    }

    #[test]
    fn all_destinations_have_unique_scroll_and_accessibility_slots() {
        let mut visits = [0; Category::COUNT];
        let mut ids = std::collections::BTreeSet::new();
        for category in Category::NAVIGATION {
            visits[category.index()] += 1;
            assert_eq!(Category::from_index(category.index()), category);
            assert!(ids.insert(category.navigation_id()));
        }
        let mut expected = [1; Category::COUNT];
        expected[Category::Skins.index()] = 0;
        expected[Category::FilterSort.index()] = 0;
        assert_eq!(visits, expected);
        assert_eq!(Category::from_index(14), Category::Mcp);
        assert_eq!(Category::from_index(Category::COUNT), Category::General);
        assert_eq!(Category::from_index(6).destination(), Category::Appearance);
        assert_eq!(Category::from_index(7).destination(), Category::FilterSort);
        assert_eq!(Category::FilterSort.navigation_destination(), Category::Files);
        assert_ne!(Category::ViewPreview.index(), Category::Toolbar.index());
        assert_ne!(Category::Skins.index(), Category::Toolbar.index());
    }

    #[test]
    fn skin_editor_buttons_do_not_shadow_settings_navigation() {
        let navigation = Category::NAVIGATION.map(Category::navigation_id);
        // Inspect the actual callers, not a duplicate registry fixture. Their
        // semantics share one NodeId -> route map with the navigation rail.
        for source in [include_str!("appearance_page.rs"), include_str!("skins_entry.rs")] {
            let mut inspected = 0;
            for call in source.split("self.settings_button(").skip(1) {
                let argument = call.split(',').next().unwrap().trim();
                if let Ok(id) = argument.parse::<u64>() {
                    assert!(!navigation.contains(&id), "page button shadows navigation NodeId {id}");
                    inspected += 1;
                }
            }
            assert!(inspected > 0, "real settings page calls were not inspected");
        }
    }

    #[test]
    fn stale_or_invalid_routes_do_not_alias_toolbar_or_skin() {
        for index in [Category::COUNT, 99, usize::MAX] {
            assert_eq!(Category::from_index(index), Category::General);
        }
    }
}
