use std::collections::BTreeMap;

const KEY: &str = "shell_menu_source_names_v1";

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Source {
    FilesMate,
    Application(String),
    UnknownExtension,
}

impl Source {
    pub(super) fn of(key: &str, registered: Option<&str>) -> Self {
        let Some(caption) = key.strip_prefix("shell:") else { return Self::FilesMate; };
        if caption.eq_ignore_ascii_case("FilesMate.DefaultFolder") {
            return Self::FilesMate;
        }
        // The native menu protocol exposes a caption, but COM handlers need not
        // identify their publisher. Recognize explicit product names in captions.
        let caption = unquoted_caption(caption.split('\t').next().unwrap_or_default())
            .replace('&', "").to_lowercase();
        for (product, names) in [
            ("CompactMate", &["compactmate"][..]),
            ("Snow Shot", &["snow shot", "snow-shot", "snowshot", "snow_shot", "snow_shot_mini"][..]),
            ("FS PDF Compressor", &["fs pdf compressor", "fs pdf compre"][..]),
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
            if registered.is_some_and(|name| names.iter().any(|alias| name.eq_ignore_ascii_case(alias)))
                || registered.is_none() && names.iter().any(|name| has_product(&caption, name))
            {
                return Self::Application(product.to_owned());
            }
        }
        registered.map_or(Self::UnknownExtension, |name| Self::Application(name.to_owned()))
    }

    pub(super) fn title(&self) -> &str {
        match self {
            Self::FilesMate => "FilesMate",
            Self::Application(name) => name,
            Self::UnknownExtension => fm_settings::localization::tr("来源未标明的 Windows 扩展"),
        }
    }
}

pub(crate) fn recorded<'a>(preferences: &'a fm_settings::Preferences, caption: &str) -> Option<&'a str> {
    preferences.extensions.get(KEY)?.get(caption)?.as_str()
        .filter(|name| !name.trim().is_empty() && name.len() <= 96 && !name.chars().any(char::is_control))
}

pub(crate) fn remember(preferences: &mut fm_settings::Preferences, sources: &BTreeMap<String, String>) {
    let records = preferences.extensions.entry(KEY.to_owned()).or_insert_with(|| serde_json::json!({}));
    if let Some(records) = records.as_object_mut() {
        for caption in &preferences.context_menu.known_entries {
            if let Some(name) = sources.get(caption) {
                records.insert(caption.clone(), name.clone().into());
            }
        }
    }
}

fn unquoted_caption(label: &str) -> String {
    let mut caption = String::with_capacity(label.len());
    let mut closing = None;
    for character in label.chars() {
        if let Some(end) = closing {
            if character == end { closing = None; }
            continue;
        }
        closing = match character {
            '"' => Some('"'),
            '“' => Some('”'),
            '‘' => Some('’'),
            '「' => Some('」'),
            '『' => Some('』'),
            '«' => Some('»'),
            _ => None,
        };
        // Windows may insert the current filename in a quoted command title.
        caption.push(if closing.is_some() { ' ' } else { character });
    }
    caption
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
        assert_eq!(Source::of("clipboard-copy", None), Source::FilesMate);
        assert_eq!(Source::of("shell:FilesMate.DefaultFolder", None), Source::FilesMate);
        assert_eq!(Source::of("shell:&CompactMate", None).title(), "CompactMate");
        assert_eq!(Source::of("shell:用 7-Zip 压缩", None).title(), "7-Zip");
        assert_eq!(Source::of("shell:上传到WPS云盘", None).title(), "WPS Office");
        assert_eq!(Source::of("shell:通过 Code 打开", None).title(), "Visual Studio Code");
        assert_eq!(Source::of("shell:使用 Snow Shot 编辑", Some("SnowShot")).title(), "Snow Shot");
        assert_eq!(Source::of("shell:压缩到文件", Some("Document Tools")).title(), "Document Tools");
        assert_eq!(Source::of("shell:压缩到文件", None), Source::UnknownExtension);
        assert_eq!(Source::of("shell:MyCompactMateTool", None), Source::UnknownExtension);
        assert_eq!(Source::of("shell:压缩为“Snow Shot 测试.zip”", None), Source::UnknownExtension);
        assert_eq!(Source::of(r#"shell:Compress "Snow Shot.txt" with 7-Zip"#, None).title(), "7-Zip");
        assert_eq!(Source::of("shell:用 Snow Shot 编辑「样本.png」", None).title(), "Snow Shot");
    }

    #[test]
    fn search_keeps_original_names_and_matches_software_and_action_together() {
        assert!(matches("filesmate 复制", "我的操作", "复制路径", "system-copy-path", "FilesMate"));
        assert!(matches("7-zip 压缩", "压缩", "压缩", "shell:压缩", "7-Zip"));
        assert!(!matches("filesmate 删除", "我的操作", "复制路径", "system-copy-path", "FilesMate"));
    }
}
