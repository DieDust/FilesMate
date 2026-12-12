use fm_contracts::{SearchRanking, SearchResultType as Kind};

/// Shared type ordering for compact sources and verified Lertaro results.
pub fn type_rank(name: &str, is_dir: bool, ranking: &SearchRanking) -> u8 {
    if ranking.priority_count() == 0 {
        return 0;
    }
    let kind = if is_dir {
        Kind::Folder
    } else {
        let extension = std::path::Path::new(name).extension()
            .and_then(|value| value.to_str()).unwrap_or_default();
        let folded;
        let extension = if extension.bytes().any(|b| b.is_ascii_uppercase()) {
            folded = extension.to_ascii_lowercase();
            folded.as_str()
        } else { extension };
        if let Some(index) = ranking.extension_priority.iter().position(|rule| rule.extension.as_str() == extension) {
            return ranking.extension_rank(index) as u8;
        }
        match extension {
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
    ranking.type_priority.iter().position(|value| *value == kind)
        .map_or(ranking.priority_count(), |index| ranking.builtin_rank(index)) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn priority_is_case_insensitive_and_dotted_folders_are_still_folders() {
        let priority = SearchRanking {
            type_priority: vec![Kind::Application, Kind::Document, Kind::Folder],
            ..Default::default()
        };
        assert_eq!(type_rank("report.PDF", false, &priority), 1);
        assert_eq!(type_rank("report.PDF", true, &priority), 2);
        assert_eq!(type_rank("archive.zip", false, &priority), 3);
        assert_eq!(type_rank("tool.ExE", false, &priority), 0);
        assert_eq!(type_rank("tool.ExE", false, &SearchRanking::default()), 0);
    }

    #[test]
    fn an_explicit_extension_takes_its_own_rank_even_below_its_builtin_type() {
        use fm_contracts::{CustomFileExtension, SearchExtensionPriority};
        let ranking = SearchRanking {
            type_priority: vec![Kind::Document, Kind::Folder, Kind::Other],
            extension_priority: vec![
                SearchExtensionPriority { extension: CustomFileExtension::parse("YAML").unwrap(), before_type: 0 },
                SearchExtensionPriority { extension: CustomFileExtension::parse(".pdf").unwrap(), before_type: 2 },
            ],
            ..Default::default()
        };
        ranking.validate().unwrap();
        assert_eq!(type_rank("workflow.YaML", false, &ranking), 0);
        assert_eq!(type_rank("notes.txt", false, &ranking), 1);
        assert_eq!(type_rank("workflow.yaml", true, &ranking), 2);
        assert_eq!(type_rank("report.PDF", false, &ranking), 3);
        assert_eq!(type_rank("archive.zip", false, &ranking), 4);
    }
}
