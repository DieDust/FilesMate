//! Presentation preferences only. Directory state, sort, selection and storage remain shared.
use crate::Column;
use fm_contracts::EntryGrouping;
use serde::{Deserialize, Serialize};
pub mod column_defaults;
mod thumbnails;
pub use thumbnails::{ThumbnailFit, ThumbnailKind, ThumbnailPreferences};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ViewMode {
    #[default]
    Details,
    List,
    Icons,
    TypeCards,
}
impl ViewMode {
    pub const ALL: [Self; 4] = [Self::Details, Self::List, Self::Icons, Self::TypeCards];
    pub fn label(self) -> &'static str {
        match self {
            Self::Details => crate::localization::tr("详细信息"),
            Self::List => crate::localization::tr("列表"),
            Self::Icons => crate::localization::tr("大图标"),
            Self::TypeCards => crate::localization::tr("类型卡片"),
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AlphabetDisplay {
    #[default]
    Automatic,
    Manual,
    Always,
}
impl AlphabetDisplay {
    pub const ALL: [Self; 3] = [Self::Automatic, Self::Manual, Self::Always];

    pub fn label(self) -> &'static str {
        crate::localization::tr(match self {
            Self::Automatic => "alphabet.display.hover",
            Self::Manual => "手动开启",
            Self::Always => "alphabet.display.expanded",
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum IconSize {
    Small,
    #[default]
    Medium,
    Large,
    ExtraLarge,
    Huge,
    Jumbo,
    Maximum,
}
impl IconSize {
    pub const ALL: [Self; 7] = [
        Self::Small,
        Self::Medium,
        Self::Large,
        Self::ExtraLarge,
        Self::Huge,
        Self::Jumbo,
        Self::Maximum,
    ];
    pub fn pixels(self) -> f32 {
        match self {
            Self::Small => 32.,
            Self::Medium => 48.,
            Self::Large => 72.,
            Self::ExtraLarge => 96.,
            Self::Huge => 128.,
            Self::Jumbo => 192.,
            Self::Maximum => 256.,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Small => crate::localization::tr("小"),
            Self::Medium => crate::localization::tr("中"),
            Self::Large => crate::localization::tr("大"),
            Self::ExtraLarge => crate::localization::tr("特大"),
            Self::Huge => crate::localization::tr("巨大"),
            Self::Jumbo => crate::localization::tr("超大"),
            Self::Maximum => crate::localization::tr("最大"),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ColumnWidth {
    pub column: Column,
    pub width: f32,
}
/// Explicit visibility/order stay in Preferences.columns; untouched defaults vary by view.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ViewPreferences {
    /// Shared directory and search visibility. Hidden entries are opt-in.
    pub show_hidden: bool,
    pub mode: ViewMode,
    /// Actual return layout when the optional TypeCards presentation is turned off.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub type_cards_return: Option<ViewMode>,
    /// Default for a newly opened folder; saved explicit presentations take precedence.
    pub default_recursive: bool,
    pub tree_guides: bool,
    pub icon_size: IconSize,
    pub thumbnails: ThumbnailPreferences,
    /// Complete image or center crop for file-list large-icon thumbnails.
    pub thumbnail_fit: ThumbnailFit,
    pub pdf_quality: fm_platform_windows::pdf_preview::Quality,
    pub list_zoom: u16,
    pub grouping: EntryGrouping,
    /// Tint alternating rows in the Details presentation.
    pub alternating_rows: bool,
    pub alphabet: AlphabetDisplay,
    pub alphabet_enabled: bool,
    pub alphabet_hide_in_split: bool,
    pub auto_name_width: bool,
    pub column_widths: Vec<ColumnWidth>,
    /// Distinguish an intentional legacy-shaped order from an untouched old default.
    pub column_order_customized: bool,
}
impl Default for ViewPreferences {
    fn default() -> Self {
        Self {
            show_hidden: false,
            mode: ViewMode::Details,
            type_cards_return: None,
            default_recursive: false,
            tree_guides: true,
            icon_size: IconSize::Medium,
            thumbnails: ThumbnailPreferences::default(),
            thumbnail_fit: ThumbnailFit::default(),
            pdf_quality: fm_platform_windows::pdf_preview::Quality::High,
            list_zoom: 100,
            grouping: EntryGrouping::FoldersFirst,
            alternating_rows: false,
            alphabet: AlphabetDisplay::Automatic,
            alphabet_enabled: true,
            alphabet_hide_in_split: false,
            auto_name_width: true,
            column_widths: Vec::new(),
            column_order_customized: false,
        }
    }
}
impl crate::Preferences {
    pub fn directory_columns(&self, recursive: bool) -> &[Column] {
        column_defaults::resolve(&self.columns, self.view.column_order_customized, recursive)
    }

    /// Column settings are an explicit shared override, including the old default order.
    pub fn customize_directory_columns(&mut self) -> &mut Vec<Column> {
        column_defaults::materialize(&mut self.columns, &mut self.view.column_order_customized);
        &mut self.columns
    }
}
pub fn minimum_width(column: Column) -> f32 {
    if column == Column::Name { 96. } else { 64. }
}
pub fn default_width(column: Column) -> f32 {
    match column {
        Column::Name => 240.,
        Column::Location => 260.,
        Column::Type => 100.,
        Column::Size => 88.,
        Column::Modified | Column::Created | Column::Accessed => 148.,
        Column::FullPath => 360.,
        Column::Attributes => 180.,
        Column::Extension => 100.,
        Column::Tags => 176.,
        Column::FolderName => 164.,
        Column::NameLength | Column::PathLength | Column::ReadOnly | Column::Compressed
        | Column::Hidden | Column::System | Column::ArchiveFlag | Column::Encrypted => 110.,
    }
}
impl ViewPreferences {
    pub fn alphabet_allowed(&self, in_split_view: bool) -> bool {
        self.alphabet_enabled && !(in_split_view && self.alphabet_hide_in_split)
    }

    /// TypeCards is a switchable presentation: closing it restores the last normal layout.
    pub fn set_type_cards(&mut self, enabled: bool) {
        if enabled && self.mode != ViewMode::TypeCards {
            self.type_cards_return = Some(self.mode);
            self.mode = ViewMode::TypeCards;
        } else if !enabled && self.mode == ViewMode::TypeCards {
            self.mode = self.type_cards_return.take().filter(|mode| *mode != ViewMode::TypeCards).unwrap_or(ViewMode::Details);
        }
    }
    pub fn validate(&self) -> Result<(), String> {
        if ![80, 100, 120, 140, 160].contains(&self.list_zoom) {
            return Err(crate::localization::tr("列表缩放须为 80、100、120、140 或 160").into());
        }
        if self.column_widths.len() > Column::ALL.len() {
            return Err(crate::localization::tr("列宽数量超出限制").into());
        }
        for (i, width) in self.column_widths.iter().enumerate() {
            if !width.width.is_finite()
                || !(minimum_width(width.column)..=1200.).contains(&width.width)
            {
                return Err(crate::localization::tr("名称列宽须为 96–1200，其他列宽须为 64–1200").into());
            }
            if self.column_widths[..i]
                .iter()
                .any(|other| other.column == width.column)
            {
                return Err(crate::localization::tr("列宽配置不能重复").into());
            }
        }
        Ok(())
    }
    pub fn width(&self, column: Column) -> f32 {
        self.column_widths
            .iter()
            .find(|w| w.column == column)
            .map(|w| w.width)
            .filter(|w| w.is_finite())
            .unwrap_or_else(|| default_width(column))
            .clamp(minimum_width(column), 1200.)
    }
    pub fn set_width(&mut self, column: Column, width: f32) {
        if !width.is_finite() {
            return;
        }
        let width = width.clamp(minimum_width(column), 1200.);
        if let Some(existing) = self.column_widths.iter_mut().find(|w| w.column == column) {
            existing.width = width;
        } else {
            self.column_widths.push(ColumnWidth { column, width });
        }
    }
}
/// Reorders only enabled columns, preserving visibility and the mandatory name column.
pub fn move_column(columns: &mut [Column], column: Column, forward: bool) {
    if let Some(index) = columns.iter().position(|c| *c == column) {
        let target = if forward {
            index.checked_add(1).filter(|i| *i < columns.len())
        } else {
            index.checked_sub(1)
        };
        if let Some(target) = target {
            columns.swap(index, target);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pdf_quality_defaults_to_high_and_preserves_a_saved_choice() {
        use fm_platform_windows::pdf_preview::Quality;
        let default: ViewPreferences = serde_json::from_str("{}").unwrap();
        assert_eq!(default.pdf_quality, Quality::High);
        let standard: ViewPreferences = serde_json::from_str(r#"{"pdf_quality":"standard"}"#).unwrap();
        assert_eq!(standard.pdf_quality, Quality::Standard);
    }

    #[test]
    fn alphabet_settings_keep_legacy_modes_and_split_preferences() {
        let legacy: ViewPreferences = serde_json::from_str(r#"{"alphabet":"Manual"}"#).unwrap();
        assert_eq!(legacy.alphabet, AlphabetDisplay::Manual);
        assert!(legacy.alphabet_allowed(false));
        assert!(legacy.alphabet_allowed(true));

        let mut saved = ViewPreferences {
            alphabet: AlphabetDisplay::Always,
            alphabet_enabled: false,
            alphabet_hide_in_split: true,
            ..Default::default()
        };
        let serialized = serde_json::to_string(&saved).unwrap();
        assert_eq!(serde_json::from_str::<ViewPreferences>(&serialized).unwrap(), saved);
        assert!(!saved.alphabet_allowed(false));
        assert!(!saved.alphabet_allowed(true));

        saved.alphabet_enabled = true;
        assert_eq!(saved.alphabet, AlphabetDisplay::Always);
        assert!(!saved.alphabet_allowed(true));
        assert!(saved.alphabet_allowed(false));
    }

    #[test]
    fn width_and_zoom_reject_invalid_persisted_values() {
        let mut p = ViewPreferences::default();
        for width in [f32::NAN, f32::INFINITY, 95., 1201.] {
            p.column_widths = vec![ColumnWidth {
                column: Column::Name,
                width,
            }];
            assert!(p.validate().is_err());
        }
        p.column_widths = vec![ColumnWidth {
            column: Column::Type,
            width: 64.,
        }];
        assert!(p.validate().is_ok());
        p.column_widths.push(p.column_widths[0].clone());
        assert!(p.validate().is_err());
        p.column_widths.clear();
        p.list_zoom = 90;
        assert!(p.validate().is_err());
    }
    #[test]
    fn edits_keep_column_visibility_and_bounds() {
        let mut p = ViewPreferences::default();
        p.set_width(Column::Name, 12.);
        p.set_width(Column::Name, 300.);
        p.set_width(Column::Size, f32::NAN);
        assert_eq!(p.width(Column::Name), 300.);
        assert_eq!(p.column_widths.len(), 1);
        let mut columns = [Column::Name, Column::Size, Column::Type];
        move_column(&mut columns, Column::Name, false);
        move_column(&mut columns, Column::Name, true);
        assert_eq!(columns, [Column::Size, Column::Name, Column::Type]);
        move_column(&mut columns, Column::Tags, true);
        assert_eq!(columns.len(), 3);
    }
    #[test]
    fn missing_fields_preserve_details_and_folder_first_defaults() {
        let p: ViewPreferences = serde_json::from_str("{}").unwrap();
        assert_eq!(p, ViewPreferences::default());
        assert!(p.validate().is_ok());
    }
}

#[cfg(test)] mod recursive_default_tests {
    use super::*;
    #[test] fn default_recursive_legacy_profiles_remain_ordinary() {
        let mut old=serde_json::to_value(ViewPreferences::default()).unwrap();
        old.as_object_mut().unwrap().remove("default_recursive");
        assert!(!serde_json::from_value::<ViewPreferences>(old).unwrap().default_recursive);
    }
    #[test] fn default_recursive_roundtrips_and_retains_explicit_false() {
        for enabled in [false,true] {
            let mut p=ViewPreferences::default();p.default_recursive=enabled;
            let loaded:ViewPreferences=serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
            assert_eq!(loaded.default_recursive,enabled);loaded.validate().unwrap();
        }
    }
}

#[cfg(test)]
#[path = "type_card_toggle_tests.rs"]
mod type_card_toggle_tests;
