use fm_contracts::SearchResultType as Kind;

/// Shared type ordering for compact sources and verified Lertaro results.
pub fn type_rank(name: &str, is_dir: bool, priority: &[Kind]) -> u8 {
    if priority.is_empty() {
        return 0;
    }
    let kind = if is_dir {
        Kind::Folder
    } else {
        let extension = std::path::Path::new(name).extension()
            .and_then(|value| value.to_str()).unwrap_or_default().to_ascii_lowercase();
        match extension.as_str() {
            "exe" | "com" => Kind::Application,
            "lnk" | "url" | "appref-ms" => Kind::Shortcut,
            "pdf" | "doc" | "docx" | "odt" | "rtf" | "xls" | "xlsx" | "ods"
            | "ppt" | "pptx" | "odp" | "txt" | "md" | "markdown" | "csv" | "tsv"
            | "log" | "epub" | "mobi" | "azw" | "azw3" | "pages" | "tex" | "nfo" | "readme" => Kind::Document,
            "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "tif" | "tiff" | "ico" | "heic" => Kind::Image,
            "mp3" | "wav" | "flac" | "aac" | "m4a" | "wma" | "ogg" | "opus" | "aiff"
            | "mp4" | "mkv" | "avi" | "mov" | "wmv" | "webm" | "m4v" | "mpeg" | "mpg" => Kind::Media,
            _ => Kind::Other,
        }
    };
    priority.iter().position(|value| *value == kind).unwrap_or(priority.len()) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn priority_is_case_insensitive_and_dotted_folders_are_still_folders() {
        let priority = [Kind::Application, Kind::Document, Kind::Folder];
        assert_eq!(type_rank("report.PDF", false, &priority), 1);
        assert_eq!(type_rank("report.PDF", true, &priority), 2);
        assert_eq!(type_rank("archive.zip", false, &priority), 3);
        assert_eq!(type_rank("tool.ExE", false, &priority), 0);
        assert_eq!(type_rank("tool.ExE", false, &[]), 0);
    }
}
