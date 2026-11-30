//! Persisted runtime policy. Native resources and exit ownership stay in the host.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrayLeftAction {
    #[default]
    RestoreWindow,
    ShowMenu,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RuntimePreferences {
    pub background_after_close: bool,
    pub tray_left_action: TrayLeftAction,
    pub hardware_rendering: bool,
}
impl Default for RuntimePreferences {
    fn default()->Self {
        Self { background_after_close:false, tray_left_action:TrayLeftAction::default(), hardware_rendering:true }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn absent_policy_preserves_exit_on_close_and_unknown_actions_are_rejected() {
        let old: crate::Preferences = serde_json::from_str("{}").unwrap();
        assert!(!old.runtime.background_after_close);
        assert!(old.runtime.hardware_rendering);
        assert_eq!(old.runtime.tray_left_action, TrayLeftAction::RestoreWindow);
        assert!(serde_json::from_str::<RuntimePreferences>(r#"{"tray_left_action":"launch_external"}"#).is_err());
    }
    #[test]
    fn background_and_menu_policy_roundtrip_without_losing_future_fields() {
        let mut preferences=crate::Preferences::default();
        preferences.runtime=RuntimePreferences { background_after_close: true, tray_left_action: TrayLeftAction::ShowMenu, hardware_rendering:false };
        preferences.extensions.insert("future-feature".into(), serde_json::json!({"retained":true}));
        let restored:crate::Preferences=serde_json::from_slice(&serde_json::to_vec(&preferences).unwrap()).unwrap();
        assert_eq!(restored.runtime,preferences.runtime);
        assert_eq!(restored.extensions,preferences.extensions);
        restored.validate().unwrap();
    }
}
