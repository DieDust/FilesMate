//! Shared admission policy for viewport demand, late replies and cached display.
use fm_settings::view_preferences::ThumbnailPreferences;
use std::path::Path;

pub(super) fn allowed(preferences: &ThumbnailPreferences, path: &Path, is_dir: bool) -> bool {
    use fm_application::view_thumbnails::{Source, source};
    use fm_settings::view_preferences::ThumbnailKind;
    if is_dir {
        return preferences.folders;
    }
    match source(path) {
        Some(Source::Raster | Source::Design) => preferences.images,
        Some(Source::Video | Source::Audio) => preferences.videos,
        Some(_) => preferences.enabled(ThumbnailKind::Document),
        None => false,
    }
}

/// Compact lists show saved designs only for visible CAD files. Other
/// thumbnail types keep their original grid and folder thresholds.
pub(super) fn fits(path: &Path, is_dir: bool, edge: f32) -> bool {
    if is_dir {
        edge >= 48.
    } else {
        edge >= 32. || edge >= 16. && fm_application::view_thumbnails::is_cad(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detail_rows_admit_cad_only_and_respect_the_image_preference() {
        let prefs = ThumbnailPreferences {
            images: true,
            ..Default::default()
        };
        for (name, kind) in [
            ("壳体.SLDPRT", "part"),
            ("test.SldAsm", "assembly"),
            ("図面.slddrw", "drawing"),
        ] {
            assert!(allowed(&prefs, Path::new(name), false));
            assert!(fits(Path::new(name), false, 20.));
            assert!(!fits(Path::new(name), false, 12.));
            assert!(!fits(Path::new(name), true, 20.));
            assert_eq!(
                crate::ui_icons::bundled_icon_path(name, false).as_ref(),
                format!("filesmate/cad-{kind}.svg")
            );
        }
        for name in ["photo.jpg", "video.mp4", "data.txt"] {
            assert!(!fits(Path::new(name), false, 20.));
            assert!(fits(Path::new(name), false, 32.));
        }
        assert!(!fits(Path::new("dir"), true, 32.));
        assert!(fits(Path::new("dir"), true, 48.));
    }

    #[test]
    fn independent_categories_gate_real_file_types_and_folder_covers() {
        let p = ThumbnailPreferences {
            images: false,
            ..ThumbnailPreferences::default()
        };
        assert!(!allowed(&p, Path::new("part.SLDPRT"), false));
        assert!(allowed(&p, Path::new("folder"), true));
        assert!(!allowed(&p, Path::new("photo.PNG"), false));
        assert!(allowed(&p, Path::new("clip.Mp4"), false));
        assert!(allowed(&p, Path::new("audio.mp3"), false));
        assert!(!allowed(&p, Path::new("spec.pdf"), false));
        let doc_only = ThumbnailPreferences {
            documents: Some(true),
            images: false,
            videos: false,
            ..p
        };
        for path in [
            "spec.PDF",
            "测量.sldprt",
            "book.epub",
            "font.ttf",
            "report.docx",
        ] {
            assert!(allowed(&doc_only, Path::new(path), false));
        }
        assert!(!allowed(&doc_only, Path::new("song.mp3"), false));
        let disabled = ThumbnailPreferences {
            folders: false,
            images: false,
            videos: false,
            ..ThumbnailPreferences::default()
        };
        for (path, dir) in [("folder", true), ("photo.png", false), ("clip.mp4", false)] {
            assert!(!allowed(&disabled, Path::new(path), dir));
        }
    }
}
