//! Display preferences shared by Markdown readers in the same profile.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    Rendered,
    Source,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MarkdownPreviewPreferences {
    pub mode: Mode,
    pub wrap: bool,
    /// None lets the outline choose its original responsive default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outline_open: Option<bool>,
}

impl Default for MarkdownPreviewPreferences {
    fn default() -> Self {
        Self { mode: Mode::Rendered, wrap: true, outline_open: None }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_profiles_use_the_original_reader_defaults() {
        let prefs: crate::Preferences = serde_json::from_str("{}").unwrap();
        assert_eq!(prefs.markdown_preview, MarkdownPreviewPreferences::default());
    }

    #[test]
    fn display_choices_round_trip_without_document_data() {
        let choices = MarkdownPreviewPreferences { mode: Mode::Source, wrap: false, outline_open: Some(false) };
        let prefs = crate::Preferences { markdown_preview: choices, ..Default::default() };
        let stored = serde_json::to_value(&prefs).unwrap();
        assert_eq!(stored["markdown_preview"], serde_json::json!({
            "mode": "source",
            "wrap": false,
            "outline_open": false,
        }));
        let restored: crate::Preferences = serde_json::from_value(stored).unwrap();
        assert_eq!(restored.markdown_preview, choices);
    }
}
