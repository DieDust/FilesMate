use serde::Deserialize;
use fm_settings::localization::{Language, current};

pub(super) const REPOSITORY: &str = "DieDust/FilesMate";
pub(super) const RELEASES: &str = "https://api.github.com/repos/DieDust/FilesMate/releases?per_page=20";
pub(super) const MAX_PACKAGE: u64 = 256 * 1024 * 1024;
pub(super) const NOTES_LIMIT: usize = 16 * 1024;
const EMBEDDED_NOTES: &str = include_str!(concat!(env!("OUT_DIR"), "/release-notes.md"));

#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(super) struct Version([u32; 3], u32, u32);

pub(super) fn version(tag: &str) -> Option<Version> {
    let tag = tag.strip_prefix('v').unwrap_or(tag);
    let (base, build) = tag.split_once("-test-beta.")?;
    let (date, polish) = build.split_once(".polish")?;
    let mut base = base.split('.');
    let number = |part: &str| {
        (!part.is_empty() && part.len() <= 9 && part.bytes().all(|c| c.is_ascii_digit()))
            .then(|| part.parse::<u32>().ok()).flatten()
    };
    let fields = [number(base.next()?)?, number(base.next()?)?, number(base.next()?)?];
    if base.next().is_some() || date.len() != 8 { return None; }
    let date = number(date)?;
    if date < 20000101 || !(1..=12).contains(&(date / 100 % 100)) ||
        !(1..=31).contains(&(date % 100)) { return None; }
    Some(Version(fields, date, number(polish)?))
}

#[derive(Clone, Debug)]
pub(super) struct Available {
    pub version: String,
    pub notes: String,
    pub asset_url: String,
    pub bytes: u64,
    pub sha: String,
    pub mirror: Option<&'static str>,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    body: Option<String>,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    state: String,
    size: u64,
    digest: Option<String>,
}

pub(super) fn installer(name: &str, version: Version) -> bool {
    let polish = version.2;
    if name == format!("FilesMate-Polish{polish}-Setup-x64.exe")
        || name == format!("FilesMate-Rust-Polish{polish}-Upgrade-x64.exe")
    {
        return true;
    }
    let prefix = format!("FilesMate-TestBeta-Polish{polish}-SetupR");
    name.strip_prefix(&prefix).and_then(|name| name.strip_suffix("-x64-Setup.exe"))
        .is_some_and(|revision| !revision.is_empty() && revision.len() <= 6
            && revision.bytes().all(|c| c.is_ascii_digit()) && revision != "0")
}

pub(super) fn update_notes(notes: &str) -> String {
    notes.chars().filter(|&c| c == '\n' || (c != '\r' && !c.is_control()))
        .scan(0, |bytes, c| {
            *bytes += c.len_utf8();
            (*bytes <= NOTES_LIMIT).then_some(c)
        }).collect::<String>().trim().to_owned()
}

pub(super) fn has_current_notes() -> bool {
    !EMBEDDED_NOTES.trim().is_empty()
}

pub(crate) fn current_notes() -> String {
    display_notes(EMBEDDED_NOTES, current())
}

pub(crate) fn current_raw_section() -> String {
    raw_section(EMBEDDED_NOTES, current())
}

pub(super) fn raw_section(notes: &str, language: Language) -> String {
    let preferred = match language {
        Language::ZhCn => "简体中文",
        Language::ZhTw => "繁體中文",
        Language::En => "English",
        Language::Ja => "日本語",
    };
    let lines: Vec<_> = notes.lines().collect();
    let section = [preferred, "English", "简体中文"].into_iter().find_map(|wanted| {
        let start = lines.iter().position(|line| line.trim().strip_prefix("## ") == Some(wanted))? + 1;
        let tail = &lines[start..];
        let end = tail.iter().position(|line| line.trim().starts_with("## ")).unwrap_or(tail.len());
        Some(&tail[..end])
    }).unwrap_or(&lines);
    section.join("\n").trim().to_owned()
}

pub(super) fn display_notes(notes: &str, language: Language) -> String {
    raw_section(notes, language)
        .lines()
        .filter_map(|line| {
            let line = super::showcase::strip_html_comments(line);
            let line = line.trim();
            if line.is_empty() || line.starts_with('|') { return None; }
            let text = line.strip_prefix("- ").or_else(|| line.strip_prefix("* "))
                .or_else(|| line.strip_prefix("> "))
                .unwrap_or_else(|| line.trim_start_matches('#').trim());
            let clean = text.replace("**", "").replace('`', "").trim().to_owned();
            (!clean.is_empty()).then_some(clean)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn select(bytes: &[u8], current: &str) -> Result<Option<Available>, &'static str> {
    let current = version(current).ok_or(fm_settings::localization::tr("此版本未加入 Rust 测试版更新通道"))?;
    let releases: Vec<Release> = serde_json::from_slice(bytes).map_err(|_| fm_settings::localization::tr("GitHub 发布信息格式有误"))?;
    let selected = releases.into_iter().filter(|r| !r.draft).filter_map(|r| {
        let version = version(&r.tag_name)?;
        (version > current && r.assets.iter().any(|a| installer(&a.name, version)))
            .then_some((version, r))
    }).max_by_key(|(version, _)| *version);
    let Some((version, release)) = selected else { return Ok(None); };
    let mut assets = release.assets.into_iter().filter(|a| installer(&a.name, version));
    let asset = assets.next().ok_or(fm_settings::localization::tr("发布缺少 Windows x64 安装包"))?;
    if assets.next().is_some() || asset.state != "uploaded" || !(1024..=MAX_PACKAGE).contains(&asset.size) {
        return Err(fm_settings::localization::tr("GitHub 上的安装包尚未就绪"));
    }
    let sha = asset.digest.as_deref().and_then(|digest| digest.strip_prefix("sha256:"))
        .filter(|sha| sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or(fm_settings::localization::tr("GitHub 未提供安装包的 SHA-256 校验值"))?.to_ascii_lowercase();
    Ok(Some(Available {
        version: release.tag_name.trim_start_matches('v').to_owned(),
        notes: update_notes(release.body.as_deref().unwrap_or("")),
        asset_url: asset_url(&release.tag_name, &asset.name),
        bytes: asset.size, sha, mirror: None,
    }))
}

pub(super) fn asset_url(tag: &str, name: &str) -> String {
    format!("https://github.com/{REPOSITORY}/releases/download/{tag}/{name}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn release(tag: &str, asset: &str, digest: Option<String>, draft: bool) -> serde_json::Value {
        json!({"tag_name":tag,"draft":draft,"body":"## 修正\n标签表头", "assets":[{"name":asset,
            "state":"uploaded","size":120000,"digest":digest}]})
    }
    const CURRENT: &str = "0.1.0-test-beta.20261126.polish141";
    const NEWER: &str = "v0.1.0-test-beta.20261126.polish142";
    const ASSET: &str = "FilesMate-TestBeta-Polish142-SetupR18-x64-Setup.exe";
    #[test]
    fn rejects_legacy_drafts_and_downgrades() {
        let all = json!([
            release("v1.1.210-preview.1", "FilesMate-Setup-1.1.210-preview.1-win-x64.exe", None, false),
            release(NEWER, ASSET, None, true),
            release(CURRENT, "FilesMate-TestBeta-Polish141-SetupR17-x64-Setup.exe",None,false),
        ]);
        assert!(select(&all.to_string().into_bytes(), CURRENT).unwrap().is_none());
        assert!(version("v0.1.0-test-beta.20261526.polish141").is_none());
    }
    #[test]
    fn requires_git_hub_digest_and_canonical_download_target() {
        let run = |digest| select(json!([release(NEWER, ASSET, digest, false)]).to_string().as_bytes(), CURRENT);
        assert!(run(None).is_err());
        let value = run(Some(format!("sha256:{}", "A".repeat(64)))).unwrap().unwrap();
        assert_eq!(value.sha, "a".repeat(64));
        assert_eq!(value.version, &NEWER[1..]);
        assert_eq!(value.asset_url, format!("https://github.com/DieDust/FilesMate/releases/download/{NEWER}/{ASSET}"));
        assert_eq!(value.notes, "## 修正\n标签表头");
    }

    #[test]
    fn discovers_both_github_installer_names_without_selecting_portable() {
        let digest = format!("sha256:{}", "a".repeat(64));
        for name in ["FilesMate-Polish142-Setup-x64.exe", "FilesMate-Rust-Polish142-Upgrade-x64.exe"] {
            let result = select(json!([release(NEWER, name, Some(digest.clone()), false)])
                .to_string().as_bytes(), CURRENT).unwrap().unwrap();
            assert!(result.asset_url.ends_with(name));
        }
        let portable = release(NEWER, "FilesMate-Polish142-Portable-x64.zip", Some(digest), false);
        assert!(select(json!([portable]).to_string().as_bytes(), CURRENT).unwrap().is_none());
    }

    #[test]
    fn polish371_notes_are_available_in_each_supported_language() {
        let source = include_str!("../../../../release-notes/0.1.0-test-beta.20261210.polish371.md");
        let notes = update_notes(source);
        let sections: std::collections::BTreeSet<_> = Language::ALL.into_iter().map(|language| {
            let section = display_notes(&notes, language);
            assert!(section.lines().count() >= 5, "{}", language.tag());
            section
        }).collect();
        assert_eq!(sections.len(), Language::ALL.len());
    }

    #[test]
    fn polish398_skill_disk_and_search_notes_in_all_four_languages() {
        let notes = update_notes(include_str!("../../../../release-notes/0.1.0-test-beta.20261216.polish398.md"));
        let mut summaries = std::collections::BTreeSet::new();
        for language in Language::ALL {
            let text = display_notes(&notes, language);
            assert!(text.contains("Skill") && text.contains("MCP") && !text.contains("<!--"));
            let sc = super::super::showcase::parse_showcase(&raw_section(&notes, language));
            summaries.insert(sc.summary.unwrap());
            assert_eq!(sc.highlights.len(), 4);
            assert_eq!(sc.highlights[0].visual, super::super::showcase::VisualScene::SpaceMap);
            assert_eq!(sc.highlights[1].visual, super::super::showcase::VisualScene::AiMcp);
            assert_eq!(sc.highlights[2].visual, super::super::showcase::VisualScene::Search);
            assert!(!sc.highlights[2].description.is_empty());
            assert_eq!(sc.highlights[3].visual, super::super::showcase::VisualScene::Transfer);
            assert!(sc.highlights[3].description.contains("Enter"));
            assert_eq!(sc.more_items.len(), 2);
        }
        assert_eq!(summaries.len(), Language::ALL.len());
    }

    #[test]
    fn polish397_showcase_parses_cleanly_in_all_four_languages() {
        let source = include_str!("../../../../release-notes/0.1.0-test-beta.20261215.polish397.md");
        let notes = update_notes(source);
        let mut summaries = std::collections::BTreeSet::new();
        for language in Language::ALL {
            let plain = display_notes(&notes, language);
            assert!(!plain.contains("<!--"), "raw directive leaked in {}", language.tag());
            let section = raw_section(&notes, language);
            let sc = super::super::showcase::parse_showcase(&section);
            assert!(sc.summary.is_some(), "missing summary in {}", language.tag());
            summaries.insert(sc.summary.clone().unwrap());
            assert_eq!(sc.highlights.len(), 4, "expected 4 highlights in {}", language.tag());
            assert_eq!(sc.more_items.len(), 7, "expected 7 more items in {}", language.tag());
            assert!(plain.contains("Kivio") && plain.contains("DeepSeek Harness"),
                "missing MCP client names in {}", language.tag());
            let opt_in = match language.tag() {
                "zh-CN" => "默认关闭",
                "zh-TW" => "預設關閉",
                "en-US" => "off by default",
                "ja-JP" => "既定でオフ",
                tag => panic!("missing Git note check for {tag}"),
            };
            assert!(plain.contains(opt_in), "missing Git setting in {}", language.tag());
            let git = &sc.highlights[3];
            assert_eq!(git.visual, super::super::showcase::VisualScene::Git);
            assert_eq!(git.try_action, Some(super::super::showcase::TryAction::SettingsGit));
            assert!(git.title.contains("Git") && git.description.contains(opt_in),
                "Git opt-in missing from the showcase in {}", language.tag());
            assert_eq!(sc.highlights[0].visual, super::super::showcase::VisualScene::SpaceMap);
            assert_eq!(sc.highlights[1].visual, super::super::showcase::VisualScene::AiMcp);
            assert_eq!(sc.highlights[2].visual, super::super::showcase::VisualScene::Updates);
        }
        assert_eq!(summaries.len(), Language::ALL.len());
    }

    #[test]
    fn localized_notes_hide_other_languages_and_the_asset_table() {
        let notes = "# FilesMate\n\n## 简体中文\n- **索引。** 显示数量。\n\n## English\n- Index progress.\n\n## Assets\n| Package |";
        assert_eq!(display_notes(notes, Language::ZhCn), "索引。 显示数量。");
        assert_eq!(display_notes(notes, Language::Ja), "Index progress.");
        let version = version("v0.1.0-test-beta.20261205.polish195").unwrap();
        assert!(installer("FilesMate-Rust-Polish195-Upgrade-x64.exe", version));
        assert!(!installer("FilesMate-Rust-Polish194-Upgrade-x64.exe", version));
    }
}
