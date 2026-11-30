#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Source {
    FilesMate,
    Application(&'static str),
    UnknownExtension,
}

impl Source {
    pub(super) fn of(key: &str) -> Self {
        let Some(caption) = key.strip_prefix("shell:") else { return Self::FilesMate; };
        // The native menu protocol exposes a caption, but COM handlers need not
        // identify their publisher. Recognize explicit product names in captions.
        let caption = caption.split('\t').next().unwrap_or_default().replace('&', "").to_lowercase();
        for (product, names) in [
            ("CompactMate", &["compactmate"][..]),
            ("7-Zip", &["7-zip", "7-zip zstd"][..]),
            ("WinRAR", &["winrar"][..]),
            ("WinZip", &["winzip"][..]),
            ("Windows Terminal", &["windows terminal", "windows 终端"][..]),
            ("WPS Office", &["wps office", "wps 云盘", "wps云盘", "wps 文字", "wps 表格", "wps 演示", "wps pdf"][..]),
            ("Visual Studio Code", &["visual studio code", "open with code", "通过 code 打开", "用 code 打开"][..]),
            ("OneDrive", &["onedrive"][..]),
            ("Dropbox", &["dropbox"][..]),
            ("PowerToys", &["powertoys", "powerrename"][..]),
            ("Bandizip", &["bandizip"][..]),
            ("PeaZip", &["peazip"][..]),
            ("TortoiseGit", &["tortoisegit"][..]),
            ("TortoiseSVN", &["tortoisesvn"][..]),
            ("百度网盘", &["百度网盘"][..]),
            ("腾讯微云", &["腾讯微云"][..]),
        ] {
            if names.iter().any(|name| has_product(&caption, name)) {
                return Self::Application(product);
            }
        }
        Self::UnknownExtension
    }
}

fn has_product(caption: &str, product: &str) -> bool {
    // Accept Chinese words next to a Latin brand name. Latin letters and digits
    // need a boundary so a similar command name does not claim the same source.
    caption.match_indices(product).any(|(index, found)| {
        let left = caption[..index].chars().next_back();
        let right = caption[index + found.len()..].chars().next();
        !left.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
            && !right.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

pub(super) fn matches(query: &str, caption: &str, original: &str, key: &str, source: &str) -> bool {
    if query.trim().is_empty() { return true; }
    let haystack = format!("{caption} {original} {} {source}", key.trim_start_matches("shell:")).to_lowercase();
    query.split_whitespace().all(|word| haystack.contains(word))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_brands_and_legacy_titles_are_grouped_without_guessing_unnamed_providers() {
        assert_eq!(Source::of("clipboard-copy"), Source::FilesMate);
        assert_eq!(Source::of("shell:&CompactMate"), Source::Application("CompactMate"));
        assert_eq!(Source::of("shell:用 7-Zip 压缩"), Source::Application("7-Zip"));
        assert_eq!(Source::of("shell:上传到WPS云盘"), Source::Application("WPS Office"));
        assert_eq!(Source::of("shell:通过 Code 打开"), Source::Application("Visual Studio Code"));
        assert_eq!(Source::of("shell:压缩到文件"), Source::UnknownExtension);
        assert_eq!(Source::of("shell:MyCompactMateTool"), Source::UnknownExtension);
    }

    #[test]
    fn search_keeps_original_names_and_matches_software_and_action_together() {
        assert!(matches("filesmate 复制", "我的操作", "复制路径", "system-copy-path", "FilesMate"));
        assert!(matches("7-zip 压缩", "压缩", "压缩", "shell:压缩", "7-Zip"));
        assert!(!matches("filesmate 删除", "我的操作", "复制路径", "system-copy-path", "FilesMate"));
    }
}
