//! Classifying a visible row must not touch the filesystem or the registry.
//! Actual handler discovery only happens for admitted background requests.
use fm_contracts::Entry;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Raster,
    Design,
    Video,
    Audio,
    Pdf,
    Office,
    Epub,
    Cad,
    Registered,
}

pub fn source(path: &Path) -> Option<Source> {
    let raw = path.extension()?.to_str()?;
    let mut buffer = [0u8; 32];
    let suffix = buffer.get_mut(..raw.len())?;
    suffix.copy_from_slice(raw.as_bytes());
    suffix.make_ascii_lowercase();
    let ext = std::str::from_utf8(suffix).ok()?;
    Some(match ext {
        "png" | "apng" | "jpg" | "jpeg" | "jfif" | "gif" | "webp" | "bmp" | "tif" | "tiff"
        | "heic" | "heif" | "avif" => Source::Raster,
        "svg" | "psd" | "psb" | "raw" | "nef" | "cr2" | "arw" | "dng" => Source::Design,
        "mp4" | "m4v" | "mov" | "wmv" | "avi" | "mkv" | "webm" | "mpg" | "mpeg" | "m2ts"
        | "3gp" | "flv" => Source::Video,
        "mp3" | "flac" | "m4a" | "wma" | "ogg" | "opus" | "aac" | "aiff" | "wav" => Source::Audio,
        "pdf" => Source::Pdf,
        "epub" => Source::Epub,
        "doc" | "docx" | "dotx" | "docm" | "xls" | "xlsx" | "xlsm" | "ppt" | "pptx" | "ppsx"
        | "pptm" | "odt" | "odp" | "ods" | "vsdx" => Source::Office,
        _ if fm_platform_windows::thumbnail_preview::cad_kind(ext).is_some() => Source::Cad,
        // Never activate shortcuts, executables, Internet locations or scripts.
        "" | "ico" | "lnk" | "url" | "website" | "exe" | "msi" | "com" | "scr" | "cpl"
        | "appref-ms" | "application" | "scf" | "library-ms" | "search-ms" | "vbs" | "hta"
        | "wsf" | "pif" | "cmd" | "bat" | "ps1" | "svgz" | "tmp" | "bak" | "log" => return None,
        "ttf" | "otf" | "ttc" => Source::Registered,
        _ if super::bundled_file_kind(ext) == "generic"
            && ext
                .bytes()
                .all(|v| v.is_ascii_alphanumeric() || matches!(v, b'_' | b'-' | b'+')) =>
        {
            Source::Registered
        }
        _ => return None,
    })
}

pub fn is_image(path: &Path) -> bool {
    matches!(source(path), Some(Source::Raster | Source::Design))
}

pub fn is_video(path: &Path) -> bool {
    source(path) == Some(Source::Video)
}

pub fn is_cad(path: &Path) -> bool {
    path.extension()
        .and_then(|v| v.to_str())
        .and_then(fm_platform_windows::thumbnail_preview::cad_kind)
        .is_some()
}

pub fn supports_file(path: &Path) -> bool {
    match source(path) {
        Some(Source::Registered) => path
            .extension()
            .and_then(|x| x.to_str())
            .is_some_and(fm_platform_windows::thumbnail_preview::has_thumbnail_provider),
        Some(_) => true,
        None => false,
    }
}

/// Do not hydrate an offline file or traverse a reparse point for a thumbnail.
pub fn can_read(entry: &Entry) -> bool {
    const REMOTE_CONTENT: u32 = 0x400 | 0x1000 | 0x4_0000 | 0x40_0000;
    !entry.is_link
        && (entry.is_dir || entry.size > 0)
        && entry.details.attributes.unwrap_or(0) & REMOTE_CONTENT == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sources_keep_documents_audio_and_custom_handlers_out_of_photo_covers() {
        for (name, wanted) in [
            ("cat.jpg", Source::Raster),
            ("xyz.SVG", Source::Design),
            ("abc.nef", Source::Design),
            ("show.PsD", Source::Design),
            ("clip.MP4", Source::Video),
            ("song.flac", Source::Audio),
            ("work.PDF", Source::Pdf),
            ("spec.docx", Source::Office),
            ("read.epub", Source::Epub),
            ("motor.SLDASM", Source::Cad),
            ("view.ttf", Source::Registered),
            ("a.vendor42", Source::Registered),
        ] {
            let path = Path::new(name);
            assert_eq!(source(path), Some(wanted));
            assert_eq!(
                is_image(path),
                matches!(wanted, Source::Design | Source::Raster)
            );
        }
        for name in [
            "f", "a.exe", "a.lnk", "file.url", "a.ps1", "b.txt", "a.ICO", "a.dll", "a.js", "a.cmd",
            "b.zip", "x.tmp", "a.a#b",
        ] {
            assert_eq!(source(Path::new(name)), None, "{name}");
        }
        assert!(!supports_file(Path::new("a.fmunknown461")));
    }
    #[test]
    fn offline_files_and_placeholders_never_request_decoding() {
        let mut entry = fm_platform_windows::inspect(&std::env::current_exe().unwrap()).unwrap();
        assert!(can_read(&entry));
        for v in [0x400, 0x1000, 0x40000, 0x400000] {
            entry.details.attributes = Some(v);
            assert!(!can_read(&entry));
        }
        entry.details.attributes = None;
        entry.size = 0;
        assert!(!can_read(&entry));
    }
}
