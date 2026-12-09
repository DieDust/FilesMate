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
pub const DESKTOP_RECYCLE_BIN: &str = "desktop_recycle_bin";
pub const DIALOG_COMPANION_ENABLED: &str = "dialog_companion_enabled";
pub const DIALOG_COMPANION_AUTO_HANDOFF: &str = "dialog_companion_auto_handoff";
pub const MEDIA_VOLUME: &str = "media_volume";
pub const MEDIA_MUTED: &str = "media_muted";
pub const MEDIA_PLAY_MODE: &str = "media_play_mode";
pub const WINDOW_MATERIAL: &str = "window_material";

pub const MIN_BACKGROUND_OPACITY: u8 = 15;
pub const MAX_BACKGROUND_OPACITY: u8 = 100;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowMaterialStyle {
    #[default]
    Solid,
    Mica,
    Acrylic,
    FrostedGlass,
    Transparent,
}

impl WindowMaterialStyle {
    pub const ALL: [Self; 5] = [
        Self::Solid,
        Self::Mica,
        Self::Acrylic,
        Self::FrostedGlass,
        Self::Transparent,
    ];

    pub fn default_opacity(self) -> u8 {
        MATERIAL_PRESETS.iter().find(|preset| preset.style == self)
            .map_or(MAX_BACKGROUND_OPACITY, |preset| preset.opacity)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackgroundImageFit {
    #[default]
    Cover,
    Contain,
}

/// Crop coordinates in ten-thousandths of the image after clockwise rotation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackgroundImageCrop {
    pub quarter_turns: u8,
    pub region: [u16; 4],
}

impl BackgroundImageCrop {
    pub const SCALE: u16 = 10_000;

    fn valid(self) -> bool {
        let [x, y, width, height] = self.region.map(u32::from);
        let scale = u32::from(Self::SCALE);
        self.quarter_turns < 4 && width > 0 && height > 0 && x + width <= scale && y + height <= scale
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowMaterialSettings {
    pub style: WindowMaterialStyle,
    pub background_image: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_crop: Option<BackgroundImageCrop>,
    pub image_opacity: u8,
    pub image_brightness: i8,
    pub image_blur: u8,
    pub image_fit: BackgroundImageFit,
}

impl Default for WindowMaterialSettings {
    fn default() -> Self {
        Self {
            style: WindowMaterialStyle::Solid,
            background_image: None,
            image_crop: None,
            image_opacity: 40,
            image_brightness: 0,
            image_blur: 18,
            image_fit: BackgroundImageFit::Cover,
        }
    }
}

impl WindowMaterialSettings {
    pub fn clamped(mut self) -> Self {
        self.background_image = self
            .background_image
            .map(|p| p.trim().to_owned())
            .filter(|p| !p.is_empty());
        self.image_crop = self.image_crop.filter(|crop| self.background_image.is_some() && crop.valid());
        self.image_opacity = self.image_opacity.min(100);
        self.image_brightness = self.image_brightness.clamp(-50, 50);
        self.image_blur = self.image_blur.min(100);
        self
    }

    pub fn has_background_image(&self) -> bool {
        self.background_image
            .as_deref()
            .is_some_and(|p| !p.trim().is_empty())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowMaterialPreset {
    pub id: &'static str,
    pub style: WindowMaterialStyle,
    pub opacity: u8,
    pub image_opacity: u8,
    pub image_brightness: i8,
    pub image_blur: u8,
}

pub const MATERIAL_PRESETS: [WindowMaterialPreset; 5] = [
    WindowMaterialPreset {
        id: "solid_clean",
        style: WindowMaterialStyle::Solid,
        opacity: 100,
        image_opacity: 35,
        image_brightness: 0,
        image_blur: 0,
    },
    WindowMaterialPreset {
        id: "mica_soft",
        style: WindowMaterialStyle::Mica,
        opacity: 76,
        image_opacity: 38,
        image_brightness: 0,
        image_blur: 16,
    },
    WindowMaterialPreset {
        id: "frosted_glass",
        style: WindowMaterialStyle::FrostedGlass,
        opacity: 64,
        image_opacity: 48,
        image_brightness: -6,
        image_blur: 36,
    },
    WindowMaterialPreset {
        id: "deep_acrylic",
        style: WindowMaterialStyle::Acrylic,
        opacity: 56,
        image_opacity: 55,
        image_brightness: -14,
        image_blur: 24,
    },
    WindowMaterialPreset {
        id: "crystal_clear",
        style: WindowMaterialStyle::Transparent,
        opacity: 34,
        image_opacity: 62,
        image_brightness: -10,
        image_blur: 8,
    },
];

impl crate::Preferences {
    pub fn search_launcher_enabled(&self) -> bool {
        self.extensions.get(SEARCH_LAUNCHER_ENABLED)
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(true)
    }

    pub fn desktop_recycle_bin(&self) -> Option<bool> {
        self.extensions.get(DESKTOP_RECYCLE_BIN).and_then(serde_json::Value::as_bool)
    }

    pub fn dialog_companion_explicit(&self) -> Option<bool> {
        self.extensions.get(DIALOG_COMPANION_ENABLED)
            .and_then(serde_json::Value::as_bool)
    }

    pub fn dialog_companion_enabled_with_default(&self, default_folders_active: bool) -> bool {
        self.dialog_companion_explicit().unwrap_or(default_folders_active)
    }

    pub fn dialog_companion_enabled(&self) -> bool {
        self.dialog_companion_enabled_with_default(false)
    }

    pub fn dialog_companion_auto_handoff(&self) -> bool {
        self.extensions.get(DIALOG_COMPANION_AUTO_HANDOFF)
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(true)
    }

    pub fn media_volume(&self) -> f64 {
        self.extensions
            .get(MEDIA_VOLUME)
            .and_then(serde_json::Value::as_f64)
            .filter(|v| v.is_finite())
            .map(|v| v.clamp(0.0, 1.0))
            .unwrap_or(0.5)
    }

    pub fn media_muted(&self) -> bool {
        self.extensions
            .get(MEDIA_MUTED)
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
    }

    pub fn media_play_mode(&self) -> &str {
        self.extensions
            .get(MEDIA_PLAY_MODE)
            .and_then(serde_json::Value::as_str)
            .filter(|mode| matches!(*mode, "list_loop" | "single_loop" | "shuffle"))
            .unwrap_or("list_loop")
    }

    pub fn window_material(&self) -> WindowMaterialSettings {
        self.extensions
            .get(WINDOW_MATERIAL)
            .and_then(|v| serde_json::from_value::<WindowMaterialSettings>(v.clone()).ok())
            .map(WindowMaterialSettings::clamped)
            .unwrap_or_default()
    }

    pub fn set_window_material(&mut self, settings: WindowMaterialSettings) {
        let cleaned = settings.clamped();
        if let Ok(val) = serde_json::to_value(cleaned) {
            self.extensions.insert(WINDOW_MATERIAL.into(), val);
        }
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

    #[test]
    fn dialog_companion_follows_default_folders_unless_explicitly_overridden() {
        let mut prefs = crate::Preferences::default();
        assert_eq!(prefs.dialog_companion_explicit(), None);
        assert!(!prefs.dialog_companion_enabled_with_default(false));
        assert!(prefs.dialog_companion_enabled_with_default(true));
        prefs.extensions.insert(DIALOG_COMPANION_ENABLED.into(), false.into());
        assert!(!prefs.dialog_companion_enabled_with_default(true));
        prefs.extensions.insert(DIALOG_COMPANION_ENABLED.into(), true.into());
        assert!(prefs.dialog_companion_enabled_with_default(false));
    }

    #[test]
    fn media_volume_mute_and_play_mode_persist_and_clamp() {
        let mut prefs = crate::Preferences::default();
        assert!((prefs.media_volume() - 0.5).abs() < 1e-6);
        assert!(!prefs.media_muted());
        assert_eq!(prefs.media_play_mode(), "list_loop");
        prefs.extensions.insert(MEDIA_VOLUME.into(), serde_json::json!(0.82));
        prefs.extensions.insert(MEDIA_MUTED.into(), true.into());
        prefs.extensions.insert(MEDIA_PLAY_MODE.into(), serde_json::json!("shuffle"));
        let roundtrip: crate::Preferences =
            serde_json::from_slice(&serde_json::to_vec(&prefs).unwrap()).unwrap();
        assert!((roundtrip.media_volume() - 0.82).abs() < 1e-6);
        assert!(roundtrip.media_muted());
        assert_eq!(roundtrip.media_play_mode(), "shuffle");
        let mut out_of_range = crate::Preferences::default();
        out_of_range.extensions.insert(MEDIA_VOLUME.into(), serde_json::json!(1.8));
        out_of_range.extensions.insert(MEDIA_PLAY_MODE.into(), serde_json::json!("invalid"));
        assert!((out_of_range.media_volume() - 1.0).abs() < 1e-6);
        assert_eq!(out_of_range.media_play_mode(), "list_loop");
    }

    #[test]
    fn window_material_round_trips_and_clamps_values() {
        let mut prefs = crate::Preferences::default();
        assert_eq!(prefs.window_material(), WindowMaterialSettings::default());
        let crop = BackgroundImageCrop { quarter_turns: 1, region: [100, 200, 8000, 7000] };
        prefs.set_window_material(WindowMaterialSettings {
            style: WindowMaterialStyle::FrostedGlass,
            background_image: Some("  C:\\Wallpapers\\frost.png  ".into()),
            image_opacity: 140,
            image_brightness: -90,
            image_blur: 120,
            image_fit: BackgroundImageFit::Contain,
            image_crop: Some(crop),
        });
        let restored: crate::Preferences =
            serde_json::from_slice(&serde_json::to_vec(&prefs).unwrap()).unwrap();
        let mat = restored.window_material();
        assert_eq!(mat.style, WindowMaterialStyle::FrostedGlass);
        assert_eq!(mat.background_image.as_deref(), Some("C:\\Wallpapers\\frost.png"));
        assert_eq!(mat.image_opacity, 100);
        assert_eq!(mat.image_brightness, -50);
        assert_eq!(mat.image_blur, 100);
        assert_eq!(mat.image_fit, BackgroundImageFit::Contain);
        assert_eq!(mat.image_crop, Some(crop));
        assert!(restored.validate().is_ok());
    }
}
