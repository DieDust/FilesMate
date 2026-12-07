//! Persisted runtime policy. Native resources and exit ownership stay in the host.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrayLeftAction {
    #[default]
    RestoreWindow,
    OpenLauncher,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RuntimePreferences {
    pub background_after_close: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keep_background_after_close: Option<bool>,
    pub show_tray_icon: bool,
    #[serde(deserialize_with = "read_tray_left_action")]
    pub tray_left_action: TrayLeftAction,
    pub hardware_rendering: bool,
}

fn read_tray_left_action<'de, D: serde::Deserializer<'de>>(input: D) -> Result<TrayLeftAction, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum StoredAction {
        RestoreWindow,
        ShowMenu,
        OpenLauncher,
    }
    Ok(match StoredAction::deserialize(input)? {
        StoredAction::RestoreWindow | StoredAction::ShowMenu => TrayLeftAction::RestoreWindow,
        StoredAction::OpenLauncher => TrayLeftAction::OpenLauncher,
    })
}
impl Default for RuntimePreferences {
    fn default()->Self {
        Self {
            background_after_close: false,
            keep_background_after_close: None,
            show_tray_icon: true,
            tray_left_action: TrayLeftAction::default(),
            hardware_rendering: true,
        }
    }
}

pub const SEARCH_LAUNCHER_ENABLED: &str = "search_launcher_enabled";
pub const DIALOG_COMPANION_ENABLED: &str = "dialog_companion_enabled";
pub const DIALOG_COMPANION_AUTO_HANDOFF: &str = "dialog_companion_auto_handoff";

impl crate::Preferences {
    pub fn search_launcher_enabled(&self) -> bool {
        self.extensions.get(SEARCH_LAUNCHER_ENABLED)
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(true)
    }

    pub fn dialog_companion_enabled(&self) -> bool {
        self.extensions.get(DIALOG_COMPANION_ENABLED)
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(true)
    }

    pub fn dialog_companion_auto_handoff(&self) -> bool {
        self.extensions.get(DIALOG_COMPANION_AUTO_HANDOFF)
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(true)
    }

    pub fn keep_background_after_close(&self) -> bool {
        // Older profiles could hide the full window or retain the search process.
        self.runtime.keep_background_after_close.unwrap_or_else(|| {
            self.runtime.background_after_close
                || (self.search.keep_launcher_after_close && self.search_launcher_enabled())
        })
    }

    pub fn tray_left_action(&self) -> TrayLeftAction {
        if self.runtime.tray_left_action == TrayLeftAction::OpenLauncher && !self.search_launcher_enabled() {
            TrayLeftAction::RestoreWindow
        } else {
            self.runtime.tray_left_action
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn absent_policy_preserves_background_search_and_unknown_actions_are_rejected() {
        let old: crate::Preferences = serde_json::from_str("{}").unwrap();
        assert!(old.keep_background_after_close());
        assert!(old.runtime.hardware_rendering);
        assert!(old.runtime.show_tray_icon);
        assert_eq!(old.runtime.tray_left_action, TrayLeftAction::RestoreWindow);
        assert!(serde_json::from_str::<RuntimePreferences>(r#"{"tray_left_action":"launch_external"}"#).is_err());
    }
    #[test]
    fn background_and_launcher_policy_roundtrip_without_losing_future_fields() {
        let mut preferences=crate::Preferences::default();
        preferences.runtime = RuntimePreferences {
            keep_background_after_close: Some(true),
            show_tray_icon: false,
            tray_left_action: TrayLeftAction::OpenLauncher,
            hardware_rendering: false,
            ..RuntimePreferences::default()
        };
        preferences.extensions.insert("future-feature".into(), serde_json::json!({"retained":true}));
        let restored:crate::Preferences=serde_json::from_slice(&serde_json::to_vec(&preferences).unwrap()).unwrap();
        assert_eq!(restored.runtime,preferences.runtime);
        assert!(restored.keep_background_after_close());
        assert_eq!(restored.extensions,preferences.extensions);
        restored.validate().unwrap();
    }

    #[test]
    fn legacy_close_policies_and_explicit_exit_are_preserved() {
        let mut prefs: crate::Preferences = serde_json::from_str(r#"{
            "search_launcher_enabled": false
        }"#).unwrap();
        assert!(!prefs.keep_background_after_close());

        prefs.extensions.remove(SEARCH_LAUNCHER_ENABLED);
        prefs.search.keep_launcher_after_close = false;
        assert!(!prefs.keep_background_after_close());

        prefs.runtime.background_after_close = true;
        assert!(prefs.keep_background_after_close());

        prefs.runtime.keep_background_after_close = Some(false);
        assert!(!prefs.keep_background_after_close());
    }

    #[test]
    fn tray_launcher_choice_restores_files_when_launcher_is_disabled() {
        let mut prefs = crate::Preferences::default();
        prefs.runtime.tray_left_action = TrayLeftAction::OpenLauncher;
        assert_eq!(prefs.tray_left_action(), TrayLeftAction::OpenLauncher);
        prefs.extensions.insert(SEARCH_LAUNCHER_ENABLED.into(), false.into());
        assert_eq!(prefs.tray_left_action(), TrayLeftAction::RestoreWindow);
    }
}
