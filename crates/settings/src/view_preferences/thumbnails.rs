//! Independent persisted thumbnail categories. Folder covers may still use image
//! children when standalone image thumbnails are disabled.
use serde::{Deserialize, Serialize};

/// File-list large-icon presentation; folder-photo artwork has its own framing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThumbnailFit {
    #[default]
    Contain,
    Cover,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThumbnailKind {
    Folder,
    Image,
    Video,
    Document,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThumbnailPreferences {
    pub folders: bool,
    pub images: bool,
    pub videos: bool,
    /// Profiles created before this switch follow their existing image choice.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub documents: Option<bool>,
    pub persist: bool,
    pub local_max_mib: u32,
    pub network_max_mib: u32,
}
impl Default for ThumbnailPreferences {
    fn default() -> Self {
        // Missing settings use the product default; serde keeps explicit choices.
        Self { folders: true, images: true, videos: true, documents: None, persist: true,
            local_max_mib: u32::MAX, network_max_mib: 8 }
    }
}
impl ThumbnailPreferences {
    pub fn permits_size(self, size: u64, network: bool) -> bool {
        let limit = if network { self.network_max_mib } else { self.local_max_mib };
        limit == u32::MAX || limit > 0 && size <= u64::from(limit) * 1024 * 1024
    }

    pub fn enabled(self, kind: ThumbnailKind) -> bool {
        match kind {
            ThumbnailKind::Folder => self.folders,
            ThumbnailKind::Image => self.images,
            ThumbnailKind::Video => self.videos,
            ThumbnailKind::Document => self.documents.unwrap_or(self.images),
        }
    }
    pub fn set_enabled(&mut self, kind: ThumbnailKind, enabled: bool) {
        match kind {
            ThumbnailKind::Folder => self.folders = enabled,
            ThumbnailKind::Image => {
                self.documents.get_or_insert(self.images);
                self.images = enabled;
            }
            ThumbnailKind::Document => self.documents = Some(enabled),
            ThumbnailKind::Video => self.videos = enabled,
        }
    }
    pub fn any_enabled(self) -> bool {
        self.folders || self.images || self.videos || self.enabled(ThumbnailKind::Document)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn old_thumbnail_settings_do_not_reenable_reads_and_new_choices_are_independent() {
        let mut p: ThumbnailPreferences = serde_json::from_str(
            r#"{"folders":false,"images":false,"videos":false}"#
        ).unwrap();
        assert!(!p.any_enabled());
        p.set_enabled(ThumbnailKind::Image, true);
        assert!(!p.enabled(ThumbnailKind::Document));
        p.set_enabled(ThumbnailKind::Document, true);
        p.set_enabled(ThumbnailKind::Image, false);
        let saved: ThumbnailPreferences = serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap();
        assert!(saved.any_enabled() && saved.enabled(ThumbnailKind::Document));
        assert!(!saved.images && !saved.videos && !saved.folders);
    }
    #[test]
    fn thumbnail_fit_migrates_to_contain_and_explicit_cover_survives_restart() {
        let legacy:crate::Preferences=serde_json::from_str(r#"{"view":{"thumbnails":{"images":false}}}"#).unwrap();
        assert_eq!(legacy.view.thumbnail_fit,ThumbnailFit::Contain);
        let mut changed=legacy;
        changed.view.thumbnail_fit=ThumbnailFit::Cover;
        let bytes=serde_json::to_vec(&changed).unwrap();
        let restarted:crate::Preferences=serde_json::from_slice(&bytes).unwrap();
        assert_eq!(restarted.view.thumbnail_fit,ThumbnailFit::Cover);
        assert!(!restarted.view.thumbnails.images);
        assert!(restarted.view.thumbnails.folders);
    }
    #[test]
    fn new_and_missing_preferences_enable_all_thumbnail_categories() {
        let new = crate::Preferences::default();
        assert!(new.view.thumbnails.enabled(ThumbnailKind::Video));
        let p:crate::Preferences=serde_json::from_str("{}").unwrap();
        assert_eq!(p.view.thumbnails,ThumbnailPreferences::default());
        assert!(p.view.thumbnails.videos);
        let missing:crate::Preferences=serde_json::from_str(r#"{"view":{"thumbnails":{"images":false}}}"#).unwrap();
        assert!(missing.view.thumbnails.folders);
        assert!(!missing.view.thumbnails.images);
        assert!(missing.view.thumbnails.videos);
    }
    #[test]
    fn explicit_disabled_categories_survive_serialization_and_partial_legacy_fields() {
        let p:ThumbnailPreferences=serde_json::from_str(r#"{"folders":false,"images":false,"videos":true}"#).unwrap();
        assert_eq!(p,serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap());
        let partial:ThumbnailPreferences=serde_json::from_str(r#"{"images":false}"#).unwrap();
        assert!(partial.folders);assert!(!partial.images);assert!(partial.videos);
    }
    #[test]
    fn explicit_disabled_video_survives_complete_preferences_roundtrip() {
        let source = r#"{"view":{"show_hidden":false,"thumbnails":{"folders":true,"images":false,"videos":false}},"name_size":16.0}"#;
        let preferences:crate::Preferences=serde_json::from_str(source).unwrap();
        assert!(!preferences.view.thumbnails.enabled(ThumbnailKind::Video));
        let encoded = serde_json::to_vec(&preferences).unwrap();
        let restarted:crate::Preferences=serde_json::from_slice(&encoded).unwrap();
        assert!(!restarted.view.thumbnails.videos);
        assert!(restarted.view.thumbnails.folders);
        assert!(!restarted.view.thumbnails.images);
        assert!(!restarted.view.show_hidden);
        assert_eq!(restarted.name_size, 16.0);
    }
}
