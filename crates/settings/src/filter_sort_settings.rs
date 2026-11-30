//! Settings-owned editing. Runtime filtering and sorting remain in fm-query/host menus.
use crate::{Preferences, search_preferences::CategoryPreference};
use fm_query::{categories::Category, ordering::SortColumn, syntax::parse_extensions};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;

pub const PREFERENCE_KEY: &str = "filter_sort_management";
pub const FORMAT: u16 = 1;
/// Separate versioned namespace keeps rollback to r9/r10 lossless: old readers
/// preserve unknown preference keys instead of rejecting a new management shape.
pub const EXTENSION_INTENT_KEY: &str = "filter_sort_extension_intent";
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExtensionIntent { UnknownLegacy, ExplicitEmpty, Managed }
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExtensionIntentRecord { format: u16, intent: ExtensionIntent }
fn read_intent(management: &Management, marker: Option<&Value>, present: bool) -> Result<ExtensionIntent, String> {
    let intent = match marker {
        Some(value) => {
            let record: ExtensionIntentRecord = serde_json::from_value(value.clone()).map_err(|error| format!("Invalid extension intent: {error}"))?;
            if record.format != 1 { return Err("Unsupported extension intent version".into()); }
            record.intent
        },
        None if present && management.extensions.is_empty() => ExtensionIntent::UnknownLegacy,
        None => ExtensionIntent::Managed,
    };
    // An older app preserves this unknown marker but may still edit the registry.
    // Actual custom entries remain usable; an empty registry with a stale Managed
    // marker returns to unknown rather than inventing a deliberate empty choice.
    Ok(if !management.extensions.is_empty() { ExtensionIntent::Managed }
        else if intent == ExtensionIntent::Managed { ExtensionIntent::UnknownLegacy }
        else { intent })
}
pub fn extension_intent(preferences: &Preferences) -> Result<ExtensionIntent, String> {
    read_intent(&Management::read(preferences)?, preferences.extensions.get(EXTENSION_INTENT_KEY), preferences.extensions.contains_key(PREFERENCE_KEY))
}
pub const EXTENSION_HELP: &str = "多个扩展名用空格或分号分隔";
pub const DEFAULT_SORT_ORDER: [&str; 6] = ["name", "modified", "type", "size", "created", "tags"];
pub const EXTRA_SORT_ORDER: [&str; 5] = ["extension", "attributes", "accessed", "location", "path"];

/// Shared built-in suffix presets. Used for a missing namespace and the add-group UI.
pub const EXTENSION_GROUPS: &[(&str, &str)] = &[
    (
        "图片",
        "jpg jpeg png webp gif bmp tif tiff heic avif svg ico",
    ),
    ("文档", "pdf txt md doc docx xls xlsx csv ppt pptx odt rtf"),
    ("音视频", "mp3 flac wav aac m4a ogg mp4 mkv mov avi webm"),
    ("压缩与安装", "zip 7z rar tar gz bz2 xz exe msi iso"),
    (
        "开发",
        "json xml yaml toml js ts py rs c cpp h css html sql",
    ),
    ("字体", "ttf otf woff woff2"),
];

/// Presets and presentation only; never an active filter, sort key or query.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Management {
    pub format: u16,
    pub extensions: Vec<String>,
    pub visible_sort_order: Vec<String>,
}
impl Default for Management {
    fn default() -> Self {
        Self {
            format: FORMAT,
            extensions: EXTENSION_GROUPS
                .iter()
                .flat_map(|(_, input)| input.split_ascii_whitespace().map(str::to_owned))
                .collect(),
            visible_sort_order: DEFAULT_SORT_ORDER.into_iter().map(str::to_owned).collect(),
        }
    }
}
impl Management {
    pub fn read(preferences: &Preferences) -> Result<Self, String> {
        let value = match preferences.extensions.get(PREFERENCE_KEY) {
            // Only absence means first use. A saved legacy empty list has unknown
            // intent; never refill it or replace a saved custom registry silently.
            None => Self::default(),
            Some(value) => serde_json::from_value(value.clone())
                .map_err(|e| format!("Invalid filter/sort settings: {e}"))?,
        };
        value.validate()?;
        Ok(value)
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.format != FORMAT {
            return Err("Unsupported filter/sort settings version".into());
        }
        validate_extensions(&self.extensions, true)?;
        if self.visible_sort_order.is_empty()
            || self.visible_sort_order.len() > SortColumn::AVAILABLE.len()
        {
            return Err("At least one available sort item must be visible".into());
        }
        let mut seen = HashSet::new();
        for id in &self.visible_sort_order {
            if SortColumn::from_id(id).is_none_or(|c| !SortColumn::AVAILABLE.contains(&c))
                || !seen.insert(id)
            {
                return Err(format!("Unknown or duplicate sort item: {id}"));
            }
        }
        Ok(())
    }
    /// Hidden items stay addable; no second copy of runtime sort-column definitions.
    pub fn hidden_sort_items(&self) -> Vec<SortColumn> {
        DEFAULT_SORT_ORDER
            .into_iter()
            .chain(EXTRA_SORT_ORDER)
            .filter(|id| !self.visible_sort_order.iter().any(|s| s == id))
            .filter_map(SortColumn::from_id)
            .collect()
    }
}

/// Baseline includes only the two managed sections. Unrelated preference edits can merge.
#[derive(Clone, Debug, PartialEq)]
pub struct ManagedToken {
    categories: Value,
    management: Option<Value>,
    extension_intent: Option<Value>,
}
impl ManagedToken {
    pub fn capture(preferences: &Preferences) -> Result<Self, String> {
        Ok(Self {
            categories: serde_json::to_value(&preferences.search.categories)
                .map_err(|e| e.to_string())?,
            management: preferences.extensions.get(PREFERENCE_KEY).cloned(),
            extension_intent: preferences.extensions.get(EXTENSION_INTENT_KEY).cloned(),
        })
    }
    pub fn matches(&self, preferences: &Preferences) -> Result<bool, String> {
        Ok(*self == Self::capture(preferences)?)
    }
}

/// Each command is all-or-nothing. Invalid input never mutates an open draft.
#[derive(Clone, Debug)]
pub enum Edit {
    UseDefaultExtensions,
    KeepEmptyExtensions,
    AddCategory {
        id: String,
        name: String,
        extensions: String,
    },
    RenameCategory {
        id: String,
        name: String,
    },
    RemoveCategory(String),
    SetCategoryVisible {
        id: String,
        visible: bool,
    },
    MoveCategory {
        id: String,
        to: usize,
    },
    SetExtensions {
        category: Option<String>,
        input: String,
    },
    AddExtensions {
        category: Option<String>,
        input: String,
    },
    RenameExtension {
        category: Option<String>,
        old: String,
        input: String,
    },
    RemoveExtension {
        category: Option<String>,
        extension: String,
    },
    MoveExtension {
        category: Option<String>,
        extension: String,
        to: usize,
    },
    SetSortVisible {
        id: String,
        visible: bool,
    },
    MoveSort {
        id: String,
        to: usize,
    },
    ResetSortOrder,
}

#[derive(Clone, Debug)]
pub struct Draft {
    baseline: ManagedToken,
    categories: Vec<CategoryPreference>,
    management: Management,
    extension_intent: ExtensionIntent,
}
impl Draft {
    pub fn open(preferences: &Preferences) -> Result<Self, String> {
        preferences.search.category_values()?;
        let mut draft = Self {
            baseline: ManagedToken::capture(preferences)?,
            categories: preferences.search.categories.clone(),
            management: Management::read(preferences)?,
            extension_intent: extension_intent(preferences)?,
        };
        for category in &mut draft.categories {
            if category.builtin.is_none() {
                category.extensions = parse_extensions(&category.extensions.join(" "))?;
            }
        }
        draft.validate()?;
        Ok(draft)
    }
    pub fn categories(&self) -> &[CategoryPreference] {
        &self.categories
    }
    pub fn management(&self) -> &Management {
        &self.management
    }
    pub fn extension_intent(&self) -> ExtensionIntent { self.extension_intent }
    pub fn baseline(&self) -> &ManagedToken {
        &self.baseline
    }
    pub fn suggested_category_id(&self) -> String {
        (1..=fm_query::categories::CATEGORY_LIMIT + 1)
            .map(|n| format!("custom-{n}"))
            .find(|id| !self.categories.iter().any(|c| c.id == *id))
            .unwrap()
    }
    pub fn is_dirty(&self) -> Result<bool, String> {
        let categories = serde_json::to_value(&self.categories).map_err(|e| e.to_string())?;
        let original = match &self.baseline.management {
            Some(v) => serde_json::from_value(v.clone()).map_err(|e| e.to_string())?,
            None => Management::default(),
        };
        let original_intent = read_intent(&original, self.baseline.extension_intent.as_ref(), self.baseline.management.is_some())?;
        Ok(categories != self.baseline.categories || self.management != original || self.extension_intent != original_intent)
    }
    pub fn edit(&mut self, edit: Edit) -> Result<(), String> {
        let mut next = self.clone();
        next.apply_edit(edit)?;
        next.validate()?;
        *self = next;
        Ok(())
    }
    fn apply_edit(&mut self, edit: Edit) -> Result<(), String> {
        let touches_registry = matches!(&edit,
            Edit::UseDefaultExtensions | Edit::KeepEmptyExtensions |
            Edit::SetExtensions { category: None, .. } | Edit::AddExtensions { category: None, .. } |
            Edit::RenameExtension { category: None, .. } | Edit::RemoveExtension { category: None, .. } |
            Edit::MoveExtension { category: None, .. });
        match edit {
            Edit::UseDefaultExtensions => self.management.extensions = Management::default().extensions,
            Edit::KeepEmptyExtensions => self.management.extensions.clear(),
            Edit::AddCategory {
                id,
                name,
                extensions,
            } => {
                let value = Category::custom(&id, &name, &extensions)?;
                self.categories.push(CategoryPreference {
                    id: value.id,
                    name: value.name,
                    builtin: None,
                    extensions: value.extensions,
                    visible: value.visible,
                });
            }
            Edit::RenameCategory { id, name } => self.custom_category(&id)?.name = name,
            Edit::RemoveCategory(id) => {
                self.custom_category(&id)?;
                self.categories.retain(|c| c.id != id);
            }
            Edit::SetCategoryVisible { id, visible } => {
                self.categories
                    .iter_mut()
                    .find(|c| c.id == id)
                    .ok_or("Category no longer exists")?
                    .visible = visible;
            }
            Edit::MoveCategory { id, to } => move_item(&mut self.categories, |c| c.id == id, to)?,
            Edit::SetExtensions { category, input } => {
                let allow_empty = category.is_none();
                let parsed = if input.trim().is_empty() && allow_empty {
                    vec![]
                } else {
                    parse_extensions(&input)?
                };
                *self.extension_list(category.as_deref())? = parsed;
            }
            Edit::AddExtensions { category, input } => {
                let added = parse_extensions(&input)?;
                let values = self.extension_list(category.as_deref())?;
                for extension in added {
                    if !values.contains(&extension) {
                        values.push(extension);
                    }
                }
            }
            Edit::RenameExtension {
                category,
                old,
                input,
            } => {
                let old = single_extension(&old)?;
                let replacement = single_extension(&input)?;
                let values = self.extension_list(category.as_deref())?;
                let index = values
                    .iter()
                    .position(|s| *s == old)
                    .ok_or("Extension no longer exists")?;
                if replacement != old && values.contains(&replacement) {
                    return Err("Extension already exists".into());
                }
                values[index] = replacement;
            }
            Edit::RemoveExtension {
                category,
                extension,
            } => {
                let extension = single_extension(&extension)?;
                let values = self.extension_list(category.as_deref())?;
                let index = values
                    .iter()
                    .position(|s| *s == extension)
                    .ok_or("Extension no longer exists")?;
                values.remove(index);
            }
            Edit::MoveExtension {
                category,
                extension,
                to,
            } => {
                let extension = single_extension(&extension)?;
                move_item(
                    self.extension_list(category.as_deref())?,
                    |s| *s == extension,
                    to,
                )?;
            }
            Edit::SetSortVisible { id, visible } => {
                let column = SortColumn::from_id(&id)
                    .filter(|c| SortColumn::AVAILABLE.contains(c))
                    .ok_or("Sort item is unavailable")?;
                let values = &mut self.management.visible_sort_order;
                if visible && !values.iter().any(|s| s == column.id()) {
                    values.push(id);
                } else if !visible {
                    values.retain(|s| s != &id);
                }
            }
            Edit::MoveSort { id, to } => {
                move_item(&mut self.management.visible_sort_order, |s| *s == id, to)?
            }
            Edit::ResetSortOrder => {
                self.management.visible_sort_order = Management::default().visible_sort_order
            }
        }
        if touches_registry {
            self.extension_intent = if self.management.extensions.is_empty() { ExtensionIntent::ExplicitEmpty } else { ExtensionIntent::Managed };
        }
        Ok(())
    }
    fn custom_category(&mut self, id: &str) -> Result<&mut CategoryPreference, String> {
        let category = self
            .categories
            .iter_mut()
            .find(|c| c.id == id)
            .ok_or("Category no longer exists")?;
        if category.builtin.is_some() {
            return Err("Builtin definitions are read-only; hide or reorder them instead".into());
        }
        Ok(category)
    }
    fn extension_list(&mut self, category: Option<&str>) -> Result<&mut Vec<String>, String> {
        match category {
            None => Ok(&mut self.management.extensions),
            Some(id) => Ok(&mut self.custom_category(id)?.extensions),
        }
    }
    fn validate(&self) -> Result<(), String> {
        self.management.validate()?;
        let mut search = crate::search_preferences::SearchPreferences::default();
        search.categories = self.categories.clone();
        search.category_values()?;
        // CategoryPreference::value canonicalizes its result; reject noncanonical raw storage.
        for category in &self.categories {
            if category.builtin.is_none() {
                validate_extensions(&category.extensions, false)?;
            }
        }
        Ok(())
    }
    /// Rebase onto current preferences without replacing history, active query, sort or unknown keys.
    pub fn apply_to(&self, current: &Preferences) -> Result<Preferences, String> {
        if !self.baseline.matches(current)? {
            return Err(
                "Filter/sort settings changed in another editor; reload before saving".into(),
            );
        }
        self.validate()?;
        // History owns its category reference; never silently rewrite stored searches.
        for old in &current.search.categories {
            if !self.categories.iter().any(|c| c.id == old.id)
                && current
                    .search
                    .history
                    .iter()
                    .any(|h| h.search.category_id == old.id)
            {
                return Err(format!(
                    "Category {} is referenced by search history",
                    old.id
                ));
            }
        }
        let mut next = current.clone();
        next.search.categories = self.categories.clone();
        // Preserve an absent namespace when the semantic defaults were not edited.
        if self.baseline.management.is_some() || self.management != Management::default() {
            next.extensions.insert(
                PREFERENCE_KEY.into(),
                serde_json::to_value(&self.management).map_err(|e| e.to_string())?,
            );
        }
        let original_management = match &self.baseline.management {
            Some(value) => serde_json::from_value(value.clone()).map_err(|error| error.to_string())?,
            None => Management::default(),
        };
        let original_intent = read_intent(&original_management, self.baseline.extension_intent.as_ref(), self.baseline.management.is_some())?;
        if self.baseline.extension_intent.is_some() || self.management != original_management || self.extension_intent != original_intent {
            next.extensions.insert(EXTENSION_INTENT_KEY.into(), serde_json::to_value(ExtensionIntentRecord { format: 1, intent: self.extension_intent }).map_err(|error| error.to_string())?);
        }
        next.validate()?;
        Ok(next)
    }
}

fn single_extension(input: &str) -> Result<String, String> {
    let mut values = parse_extensions(input)?;
    if values.len() != 1 {
        return Err("Enter one extension for rename or remove".into());
    }
    Ok(values.remove(0))
}
fn validate_extensions(values: &[String], allow_empty: bool) -> Result<(), String> {
    if values.is_empty() && allow_empty {
        return Ok(());
    }
    if parse_extensions(&values.join(" "))? != values {
        return Err("Extensions must be unique lowercase suffixes without leading dots".into());
    }
    Ok(())
}
fn move_item<T>(
    values: &mut Vec<T>,
    matches: impl Fn(&T) -> bool,
    to: usize,
) -> Result<(), String> {
    if to >= values.len() {
        return Err("Reorder destination is out of range".into());
    }
    let from = values
        .iter()
        .position(matches)
        .ok_or("Item no longer exists")?;
    let item = values.remove(from);
    values.insert(to, item);
    Ok(())
}

#[cfg(test)]
#[path = "filter_sort_settings_tests.rs"]
mod tests;
