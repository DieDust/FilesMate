use super::{is_image, FolderFileTypes, COVER_IMAGES};
use std::{cmp::Ordering, ffi::OsString, path::Path};

struct Pick {
    name: OsString,
    key: String,
    suffix: [u8; 16],
    kind: &'static str,
}

impl Pick {
    fn compare(&self, other: &Self) -> Ordering {
        fm_directory::catalog::natural(&self.key, &other.key)
            .then_with(|| self.name.cmp(&other.name))
    }
}

#[derive(Default)]
pub(super) struct Representatives {
    files: Vec<Pick>,
    directories: u8,
    saw_non_directory: bool,
}

impl Representatives {
    pub(super) fn observe(&mut self, path: &Path, directory: Option<bool>) {
        if directory == Some(true) {
            self.directories = (self.directories + 1).min(COVER_IMAGES as u8);
            return;
        }
        self.saw_non_directory = true;
        if directory != Some(false) || is_image(path) { return; }
        let Some(name) = path.file_name() else { return };
        let mut suffix = [0; 16];
        let ext = path.extension().and_then(|x| x.to_str()).unwrap_or("");
        let length = if ext.len() <= suffix.len() && ext.bytes().all(|b| b.is_ascii_alphanumeric()) {
            for (target, byte) in suffix.iter_mut().zip(ext.bytes()) {
                *target = byte.to_ascii_lowercase();
            }
            ext.len()
        } else { 0 };
        let kind = bundled_file_kind(std::str::from_utf8(&suffix[..length]).unwrap());
        let pick = Pick {name: name.to_owned(), key: name.to_string_lossy().to_lowercase(), suffix, kind};
        // Keep each visible family's earliest file and only the earliest three families.
        // A family discarded here cannot outrank the current cut unless a better file arrives.
        if let Some(old) = self.files.iter().position(|p| p.kind == kind) {
            if pick.compare(&self.files[old]) != Ordering::Less { return; }
            self.files.remove(old);
        } else if self.files.len() == COVER_IMAGES {
            if pick.compare(self.files.last().unwrap()) != Ordering::Less { return; }
            self.files.pop();
        }
        let index = self.files.partition_point(|other| other.compare(&pick) == Ordering::Less);
        self.files.insert(index, pick);
    }

    pub(super) fn video_name(&self) -> Option<&std::ffi::OsStr> {
        self.files.iter().find(|p| p.kind == "video").map(|p| p.name.as_os_str())
    }

    pub(super) fn finish(&self) -> FolderFileTypes {
        let mut result = FolderFileTypes::default();
        if !self.saw_non_directory {
            result.count = self.directories;
            result.directories = (1 << self.directories) - 1;
        } else {
            result.count = self.files.len() as u8;
            for (out, pick) in result.suffixes.iter_mut().zip(&self.files) { *out = pick.suffix; }
        }
        result
    }
}

/// FilesMate bundled file art, shared by discovery and painting. Input is a lower-case suffix.
pub fn bundled_file_kind(ext: &str) -> &'static str {
    use fm_platform_windows::thumbnail_preview::{CadKind, cad_kind};
    if let Some(kind) = cad_kind(ext) {
        return match kind {
            CadKind::Part => "cad-part",
            CadKind::Assembly => "cad-assembly",
            CadKind::Drawing => "cad-drawing",
        };
    }
    match ext {
            "pdf" => "pdf",
            "doc" | "docx" | "odt" | "rtf" => "word",
            "xls" | "xlsx" | "ods" => "spreadsheet",
            "ppt" | "pptx" | "odp" => "presentation",
            "txt" => "text",
            "md" | "markdown" => "markdown",
            "json" | "jsonc" => "json",
            "xml" | "xaml" => "xml",
            "html" | "htm" | "xhtml" => "html",
            "csv" | "tsv" => "csv",
            "log" => "log",
            "epub" | "mobi" | "azw" | "azw3" => "ebook",
            "js" | "jsx" | "mjs" | "cjs" => "javascript",
            "ts" | "tsx" | "mts" | "cts" => "typescript",
            "cs" => "csharp",
            "c" | "cc" | "cpp" | "cxx" | "h" | "hh" | "hpp" | "hxx" => "cpp",
            "py" | "pyw" | "pyi" => "python",
            "rs" => "rust",
            "go" => "go",
            "java" | "kt" | "kts" => "java",
            "yaml" | "yml" => "yaml",
            "toml" => "toml",
            "css" | "scss" | "sass" | "less" | "sh" | "bash" | "ps1" | "bat" | "cmd" | "sql" | "lua" | "php" | "rb" | "swift" | "dart" => "code",
            "zip" => "zip",
            "7z" => "sevenzip",
            "rar" => "rar",
            "tar" | "tgz" | "tbz" | "tbz2" | "txz" => "tar",
            "gz" | "bz2" | "xz" | "zst" | "iso" | "cab" | "lz" | "lz4" | "lzh" | "zipx" | "gzip" | "bzip2" | "lzma" | "wim" | "swm" | "esd" | "ar" | "cpio" | "rpm" | "deb" | "dmg" => "archive",
            "lnk" | "url" | "website" => "link",
            "png" | "apng" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "tif" | "tiff" | "ico" | "heic" | "svg" => "image",
            "mp3" | "wav" | "flac" | "aac" | "m4a" | "wma" | "ogg" | "opus" | "aiff" => "audio",
            "mp4" | "mkv" | "avi" | "mov" | "wmv" | "webm" | "m4v" | "mpeg" | "mpg" => "video",
            "db" | "db3" | "sqlite" | "sqlite3" | "mdb" | "accdb" => "database",
            "vdf" | "ini" | "cfg" | "conf" | "config" | "properties" | "reg" => "configuration",
            "dll" | "sys" | "drv" | "ocx" => "system",
        _=>"generic",
    }
}
