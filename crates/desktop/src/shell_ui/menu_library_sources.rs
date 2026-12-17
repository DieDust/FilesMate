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
        closing = end_quote(character);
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

/// Some archive and transfer handlers embed this selection's name in
/// their captions. Keep these commands in the live menu only. Remembering
/// them as persistent actions consumes catalog slots and stores filenames.
pub(crate) fn transient_caption<'a>(
    label: &str,
    mut files: impl Iterator<Item = &'a std::path::Path>,
) -> bool {
    if !label.contains(['"', '“', '‘', '「', '『', '«']) {
        return false;
    }
    let Some(first) = files.next() else {
        return false;
    };
    if selection_caption(label, first) {
        return true;
    }
    // Archive providers also generate an output name from the common
    // directory when multiple siblings are selected.
    let parent = first.parent();
    let mut siblings = false;
    let mut common = true;
    for path in files {
        if selection_caption(label, path) {
            return true;
        }
        common &= path.parent() == parent;
        siblings = true;
    }
    siblings && common && parent.is_some_and(|path| selection_caption(label, path))
}

fn selection_caption(label: &str, selected: &std::path::Path) -> bool {
    let Some(name) = selected.file_name().and_then(|v| v.to_str()) else {
        return false;
    };
    let stem = selected
        .file_stem()
        .and_then(|v| v.to_str())
        .unwrap_or(name);
    let name = name.replace('&', "");
    let stem = stem.replace('&', "");
    let label = label.replace('&', "");
    if name.is_empty() || stem.is_empty() {
        return false;
    }
    let mut start = None;
    for (i, ch) in label.char_indices() {
        if let Some((from, close)) = start {
            if ch == close {
                let quoted = &label[from..i];
                let literal = |base: &str| {
                    quoted.eq_ignore_ascii_case(base)
                        || quoted
                            .get(..base.len())
                            .is_some_and(|v| v.eq_ignore_ascii_case(base))
                            && quoted[base.len()..].starts_with(['.', '\\', '/'])
                };
                if literal(&name) || literal(&stem) {
                    return true;
                }
                start = None;
            }
        } else if let Some(close) = end_quote(ch) {
            start = Some((i + ch.len_utf8(), close));
        }
    }
    false
}

fn end_quote(character: char) -> Option<char> {
    match character {
        '"' => Some('"'),
        '“' => Some('”'),
        '‘' => Some('’'),
        '「' => Some('」'),
        '『' => Some('』'),
        '«' => Some('»'),
        _ => None,
    }
}

#[cfg(test)]
#[test]
fn only_complete_quoted_selection_names_are_transient() {
    let path = std::path::Path::new("苏一 01.md");
    for title in [
        "压缩为“苏一 01.&zip”",
        "Add to \"苏一 01.7z\"",
        "將「苏一 01.MD」傳送到裝置",
        "『苏一 01.zip』に圧縮",
    ] {
        assert!(selection_caption(title, path), "{title}");
    }
    for title in [
        "Bandizip (&B)",
        "移动至“Downloads”",
        "使用「编辑器」打开",
        "压缩为“苏一 010.zip”",
        "Edit \"苏一 01",
    ] {
        assert!(!selection_caption(title, path), "{title}");
    }
    assert!(selection_caption(
        "Archive «A&&B.tar.gz»",
        std::path::Path::new("A&B.txt")
    ));
    assert!(!selection_caption(
        "Use “文書”",
        std::path::Path::new("a.md")
    ));
}

#[cfg(test)]
#[test]
fn multi_selection_archive_name_is_not_a_reusable_action() {
    use std::path::Path;
    let a = Path::new("03 Documents 测试/苏一 01.md");
    let b = Path::new("03 Documents 测试/其他文件.txt");
    let c = Path::new("elsewhere/其他文件.txt");
    let archive = "压缩为“03 Documents 测试.&zip”";
    assert!(transient_caption(archive, [a, b].into_iter()));
    assert!(transient_caption(
        "壓縮為「其他文件.7z」",
        [a, b].into_iter()
    ));
    assert!(!transient_caption(archive, [a, c].into_iter()));
    assert!(!transient_caption(
        "Open in “Documents”",
        [a, b].into_iter()
    ));
    assert!(!transient_caption("压缩到文件", std::iter::empty()));
}
