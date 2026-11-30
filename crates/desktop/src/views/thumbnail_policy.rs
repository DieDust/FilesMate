//! Shared admission policy for viewport demand, late replies and cached display.
use fm_settings::view_preferences::ThumbnailPreferences;
use std::path::Path;

pub(super) fn allowed(preferences: &ThumbnailPreferences, path: &Path, is_dir: bool) -> bool {
    if is_dir {
        preferences.folders
    } else if fm_application::view_thumbnails::is_image(path) {
        preferences.images
    } else if fm_application::view_thumbnails::is_video(path) {
        preferences.videos
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn independent_categories_gate_real_file_types_and_folder_covers() {
        let p=ThumbnailPreferences {images:false,..ThumbnailPreferences::default()};
        assert!(allowed(&p,Path::new("folder"),true));
        assert!(!allowed(&p,Path::new("photo.PNG"),false));
        assert!(allowed(&p,Path::new("clip.Mp4"),false));
        assert!(!allowed(&p,Path::new("audio.mp3"),false));
        let disabled=ThumbnailPreferences {folders:false,images:false,videos:false,..ThumbnailPreferences::default()};
        for (path,dir) in [("folder",true),("photo.png",false),("clip.mp4",false)] {
            assert!(!allowed(&disabled,Path::new(path),dir));
        }
    }
}
