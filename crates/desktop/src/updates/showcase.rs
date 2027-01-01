//! Structured parser & interactive action catalog for FilesMate's visual "What's New" showcase.
//!
//! Reads the active language section of `release-notes/<version>.md` while remaining 100% compatible
//! with standard GitHub Releases Markdown (HTML comments `<!-- ... -->` are invisible on GitHub and
//! enrich the in-app experience with native live-themed visuals, micro-chips, and "Try it now" CTAs).

use crate::{Browser, TabKind, settings_tab::category::Category};
use fm_settings::localization::tr;
use gpui::Context;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VisualScene {
    SpaceMap,
    AiMcp,
    Git,
    Updates,
    SplitTabs,
    Search,
    Preview,
    Transfer,
    Collection,
    Themes,
    General,
}

impl VisualScene {
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "space-map" | "spacemap" | "space" => Some(Self::SpaceMap),
            "git" => Some(Self::Git),
            "ai-mcp" | "mcp" | "ai" => Some(Self::AiMcp),
            "updates" | "update" => Some(Self::Updates),
            "split-tabs" | "split" | "tabs" => Some(Self::SplitTabs),
            "search" | "launcher" => Some(Self::Search),
            "preview" | "quick-preview" => Some(Self::Preview),
            "transfer" | "share" => Some(Self::Transfer),
            "collection" => Some(Self::Collection),
            "themes" | "skins" | "appearance" => Some(Self::Themes),
            "general" => Some(Self::General),
            _ => None,
        }
    }

    fn infer(text: &str) -> Self {
        let lower = text.to_lowercase();
        if lower.contains("空间分析") || lower.contains("空間分析") || lower.contains("disk space") || lower.contains("treemap") || lower.contains("容量") || lower.contains("ディスク使用量") {
            Self::SpaceMap
        } else if lower.contains("mcp") || lower.contains("ai ") || lower.contains("ai与") || lower.contains("ai與") || lower.contains("aiと") {
            Self::AiMcp
        } else if lower.contains("收件") || lower.contains("受信") || lower.contains("incoming file") || lower.contains("received file") {
            // 收件自動更新 and 受信時の自動更新 refer to a folder refresh.
            Self::Transfer
        } else if lower.contains("更新") || lower.contains("update") || lower.contains("アップデート") {
            Self::Updates
        } else if lower.contains("分栏") || lower.contains("分割") || lower.contains("split") || lower.contains("标签页") || lower.contains("分頁") || lower.contains("タブ") {
            Self::SplitTabs
        } else if lower.contains("搜索") || lower.contains("搜尋") || lower.contains("search") || lower.contains("検索") || lower.contains("索引") {
            Self::Search
        } else if lower.contains("预览") || lower.contains("預覽") || lower.contains("preview") || lower.contains("プレビュー") {
            Self::Preview
        } else if lower.contains("快传") || lower.contains("傳輸") || lower.contains("transfer") || lower.contains("転送") {
            Self::Transfer
        } else if lower.contains("收纳") || lower.contains("收納") || lower.contains("collection") || lower.contains("コレクション") {
            Self::Collection
        } else if lower.contains("皮肤") || lower.contains("主題") || lower.contains("skin") || lower.contains("theme") || lower.contains("テーマ") || lower.contains("スキン") {
            Self::Themes
        } else {
            Self::General
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TryAction {
    SpaceAnalyzer,
    SettingsMcp,
    SettingsGit,
    SettingsUpdates,
    SettingsAppearance,
    SettingsSearch,
    SettingsDevices,
    SettingsToolbar,
    GlobalSearch,
    SplitView,
    Collection,
}

impl TryAction {
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "space" | "space-map" | "analyze-space" => Some(Self::SpaceAnalyzer),
            "settings:git" | "git" => Some(Self::SettingsGit),
            "settings:mcp" | "mcp" => Some(Self::SettingsMcp),
            "settings:updates" | "updates" => Some(Self::SettingsUpdates),
            "settings:appearance" | "appearance" | "skins" => Some(Self::SettingsAppearance),
            "settings:search" | "search-settings" => Some(Self::SettingsSearch),
            "settings:devices" | "devices" | "transfer" => Some(Self::SettingsDevices),
            "settings:toolbar" | "toolbar" => Some(Self::SettingsToolbar),
            "search" | "global-search" => Some(Self::GlobalSearch),
            "split" | "split-view" => Some(Self::SplitView),
            "collection" => Some(Self::Collection),
            _ => None,
        }
    }

    fn infer(scene: VisualScene) -> Option<Self> {
        match scene {
            VisualScene::SpaceMap => Some(Self::SpaceAnalyzer),
            VisualScene::AiMcp => Some(Self::SettingsMcp),
            VisualScene::Git => Some(Self::SettingsGit),
            VisualScene::Updates => Some(Self::SettingsUpdates),
            VisualScene::Themes => Some(Self::SettingsAppearance),
            VisualScene::Search => Some(Self::GlobalSearch),
            VisualScene::Transfer => Some(Self::SettingsDevices),
            VisualScene::Collection => Some(Self::Collection),
            VisualScene::SplitTabs => Some(Self::SplitView),
            VisualScene::Preview | VisualScene::General => None,
        }
    }

    pub(crate) fn label_key(self) -> &'static str {
        match self {
            Self::SpaceAnalyzer => "whats_new.try_space",
            Self::SettingsMcp => "whats_new.try_mcp",
            Self::SettingsGit => "打开设置",
            Self::SettingsUpdates => "whats_new.try_updates",
            Self::SettingsAppearance => "whats_new.try_appearance",
            Self::SettingsSearch => "whats_new.try_search_settings",
            Self::SettingsDevices => "whats_new.try_transfer",
            Self::SettingsToolbar => "whats_new.try_toolbar",
            Self::GlobalSearch => "whats_new.try_search",
            Self::SplitView => "whats_new.try_split",
            Self::Collection => "whats_new.try_collection",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        tr(self.label_key())
    }

    pub(crate) fn execute(self, browser: &mut Browser, cx: &mut Context<Browser>) {
        match self {
            Self::SpaceAnalyzer => {
                let target = browser
                    .tabs
                    .iter()
                    .rev()
                    .find(|tab| tab.kind == TabKind::Directory && tab.session.directory.is_dir())
                    .map(|tab| tab.session.directory.clone())
                    .or_else(|| {
                        std::env::var_os("USERPROFILE")
                            .map(PathBuf::from)
                            .map(|home| {
                                let docs = home.join("Documents");
                                if docs.is_dir() { docs } else { home }
                            })
                            .filter(|p| p.is_dir())
                    });
                if let Some(dir) = target {
                    browser.analyze_space(dir, cx);
                }
            }
            Self::SettingsMcp => {
                browser.open_settings_category(Category::Mcp.index(), cx);
            }
            Self::SettingsUpdates | Self::SettingsGit => {
                browser.open_settings_category(Category::General.index(), cx);
            }
            Self::SettingsAppearance => {
                browser.open_settings_category(Category::Appearance.index(), cx);
            }
            Self::SettingsSearch => {
                browser.open_settings_category(Category::SearchIndex.index(), cx);
            }
            Self::SettingsDevices => {
                browser.open_settings_category(Category::Devices.index(), cx);
            }
            Self::SettingsToolbar => {
                browser.open_settings_category(Category::Toolbar.index(), cx);
            }
            Self::GlobalSearch => {
                browser.open_search(cx);
            }
            Self::SplitView => {
                crate::workspace_host::request_split(browser, cx);
            }
            Self::Collection => {
                browser.collection.set_open(true, false);
                cx.notify();
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FeatureHighlight {
    pub title: String,
    pub description: String,
    pub visual: VisualScene,
    pub badge: Option<String>,
    pub try_action: Option<TryAction>,
    pub chips: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MinorNote {
    pub lead: Option<String>,
    pub detail: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ReleaseShowcase {
    pub summary: Option<String>,
    pub highlights: Vec<FeatureHighlight>,
    pub more_title: Option<String>,
    pub more_items: Vec<MinorNote>,
}

impl ReleaseShowcase {
    pub(crate) fn is_empty(&self) -> bool {
        self.summary.is_none() && self.highlights.is_empty() && self.more_items.is_empty()
    }
}

#[derive(Default)]
struct Directives {
    visual: Option<VisualScene>,
    try_action: Option<TryAction>,
    badge: Option<String>,
    chips: Vec<String>,
}

fn split_comment_directives(line: &str) -> (&str, Directives) {
    let Some(start) = line.find("<!--") else {
        return (line.trim(), Directives::default());
    };
    let Some(end_rel) = line[start + 4..].find("-->") else {
        return (line.trim(), Directives::default());
    };
    let title = line[..start].trim();
    let meta = line[start + 4..start + 4 + end_rel].trim();
    let mut dir = Directives::default();
    for part in meta.split('|') {
        let Some((k, v)) = part.split_once(':') else { continue };
        let key = k.trim().to_ascii_lowercase();
        let val = v.trim();
        if val.is_empty() {
            continue;
        }
        match key.as_str() {
            "visual" | "scene" => dir.visual = VisualScene::parse(val),
            "try" | "action" => dir.try_action = TryAction::parse(val),
            "badge" | "tag" => dir.badge = Some(val.to_owned()),
            "chips" | "points" => {
                dir.chips = val
                    .split([',', '，', '、'])
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .take(4)
                    .map(str::to_owned)
                    .collect();
            }
            _ => {}
        }
    }
    (title, dir)
}

fn clean_inline_md(text: &str) -> String {
    strip_html_comments(text)
        .replace("**", "")
        .replace('`', "")
        .trim()
        .to_owned()
}

pub(crate) fn strip_html_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 4..];
        if let Some(end) = after.find("-->") {
            rest = &after[end + 3..];
        } else {
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    out
}

fn split_lead(text: &str) -> Option<(String, String)> {
    let sep = text
        .find('：')
        .map(|i| (i, '：'.len_utf8()))
        .or_else(|| text.find(": ").map(|i| (i, 2)));
    let (idx, len) = sep?;
    let head = text[..idx].trim();
    let tail = text[idx + len..].trim();
    let chars = head.chars().count();
    if (2..=26).contains(&chars) && !tail.is_empty() {
        Some((head.to_owned(), tail.to_owned()))
    } else {
        None
    }
}

fn concise_title_from_sentence(text: &str) -> String {
    if let Some((lead, _)) = split_lead(text) {
        return lead;
    }
    for delim in ['。', '，', '.', ','] {
        if let Some(pos) = text.find(delim) {
            let head = text[..pos].trim();
            let count = head.chars().count();
            if (4..=24).contains(&count) {
                return head.to_owned();
            }
        }
    }
    let clipped: String = text.chars().take(18).collect();
    if text.chars().count() > 18 {
        format!("{clipped}…")
    } else {
        clipped
    }
}

/// Parses a single-language release-notes Markdown section into a visual `ReleaseShowcase`.
/// Works both with rich `### Title <!-- visual: ... -->` sections and legacy plain bullet lists.
pub(crate) fn parse_showcase(section: &str) -> ReleaseShowcase {
    let mut out = ReleaseShowcase::default();
    let mut in_more = false;
    let mut current_highlight: Option<FeatureHighlight> = None;
    let mut loose_bullets: Vec<String> = Vec::new();

    let flush_current = |cur: &mut Option<FeatureHighlight>, list: &mut Vec<FeatureHighlight>| {
        if let Some(mut item) = cur.take() {
            if item.description.is_empty() {
                item.description = item.title.clone();
            }
            list.push(item);
        }
    };

    for raw in section.lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('|') {
            continue;
        }
        if trimmed.starts_with('>') {
            let q = clean_inline_md(trimmed.trim_start_matches('>'));
            if !q.is_empty() && out.summary.is_none() {
                out.summary = Some(q);
            }
            continue;
        }
        if let Some(h4) = trimmed.strip_prefix("#### ") {
            flush_current(&mut current_highlight, &mut out.highlights);
            in_more = true;
            let clean = clean_inline_md(h4);
            if !clean.is_empty() {
                out.more_title = Some(clean);
            }
            continue;
        }
        if let Some(h3) = trimmed.strip_prefix("### ") {
            flush_current(&mut current_highlight, &mut out.highlights);
            in_more = false;
            let (raw_title, dir) = split_comment_directives(h3);
            let title = clean_inline_md(raw_title);
            if !title.is_empty() {
                let visual = dir.visual.unwrap_or_else(|| VisualScene::infer(&title));
                let try_action = dir.try_action.or_else(|| TryAction::infer(visual));
                current_highlight = Some(FeatureHighlight {
                    title,
                    description: String::new(),
                    visual,
                    badge: dir.badge,
                    try_action,
                    chips: dir.chips,
                });
            }
            continue;
        }
        if trimmed.starts_with('#') {
            continue;
        }

        let is_bullet = trimmed.starts_with("- ") || trimmed.starts_with("* ") || trimmed.starts_with("• ");
        let body = if is_bullet {
            clean_inline_md(
                trimmed
                    .strip_prefix("- ")
                    .or_else(|| trimmed.strip_prefix("* "))
                    .or_else(|| trimmed.strip_prefix("• "))
                    .unwrap_or(trimmed),
            )
        } else {
            clean_inline_md(trimmed)
        };
        if body.is_empty() {
            continue;
        }

        if in_more {
            let note = match split_lead(&body) {
                Some((lead, detail)) => MinorNote { lead: Some(lead), detail },
                None => MinorNote { lead: None, detail: body },
            };
            out.more_items.push(note);
        } else if let Some(ref mut hl) = current_highlight {
            if is_bullet {
                if hl.chips.len() < 4 && body.chars().count() <= 24 {
                    hl.chips.push(body);
                } else {
                    if !hl.description.is_empty() {
                        hl.description.push(' ');
                    }
                    hl.description.push_str(&body);
                }
            } else {
                if !hl.description.is_empty() {
                    hl.description.push(' ');
                }
                hl.description.push_str(&body);
            }
        } else if is_bullet {
            loose_bullets.push(body);
        } else if out.summary.is_none() && out.highlights.is_empty() && loose_bullets.is_empty() {
            out.summary = Some(body);
        } else {
            loose_bullets.push(body);
        }
    }
    flush_current(&mut current_highlight, &mut out.highlights);

    // Graceful upgrade for legacy bullet-only release notes:
    // Promote up to 3 distinct key bullets into visual spotlight highlights and place the rest under more_items.
    if out.highlights.is_empty() && !loose_bullets.is_empty() {
        for (idx, item) in loose_bullets.into_iter().enumerate() {
            if idx < 3 {
                let visual = VisualScene::infer(&item);
                let try_action = TryAction::infer(visual);
                let (title, description) = match split_lead(&item) {
                    Some((lead, detail)) => (lead, detail),
                    None => (concise_title_from_sentence(&item), item),
                };
                out.highlights.push(FeatureHighlight {
                    title,
                    description,
                    visual,
                    badge: None,
                    try_action,
                    chips: Vec::new(),
                });
            } else {
                let note = match split_lead(&item) {
                    Some((lead, detail)) => MinorNote { lead: Some(lead), detail },
                    None => MinorNote { lead: None, detail: item },
                };
                out.more_items.push(note);
            }
        }
    } else if !loose_bullets.is_empty() {
        for item in loose_bullets {
            let note = match split_lead(&item) {
                Some((lead, detail)) => MinorNote { lead: Some(lead), detail },
                None => MinorNote { lead: None, detail: item },
            };
            out.more_items.push(note);
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incoming_files_refresh_links_to_transfers_in_every_language() {
        for title in ["收件自动刷新", "收件自動更新", "Incoming files", "受信時の自動更新"] {
            let notes = parse_showcase(&format!("### {title}\n\n- Report.zip"));
            let feature = &notes.highlights[0];
            assert_eq!(feature.visual, VisualScene::Transfer, "{title}");
            assert_eq!(feature.try_action, Some(TryAction::SettingsDevices), "{title}");
        }
        for title in ["软件更新", "軟體更新", "Software updates", "ソフトウェアの更新"] {
            assert_eq!(VisualScene::infer(title), VisualScene::Updates, "{title}");
        }
    }

    #[test]
    fn windows_skin_opens_appearance_in_each_language() {
        for title in ["Windows 11 皮肤", "Windows 11 外觀主題", "Windows 11 skin", "Windows 11 スキン"] {
            let scene = VisualScene::infer(title);
            assert_eq!(scene, VisualScene::Themes, "{title}");
            assert_eq!(TryAction::infer(scene), Some(TryAction::SettingsAppearance), "{title}");
        }
    }

    #[test]
    fn parses_rich_directive_sections_and_more_items() {
        let md = r#"
> 空间分析与可选的 MCP 接入。

### 磁盘空间分析焕新 <!-- visual: space-map | try: space | badge: 新功能 | chips: 矩形图, Ctrl+F 筛选, 分栏拖放 -->
右键目录即可一眼看清大文件占用。

### MCP 接入 <!-- visual: ai-mcp | try: settings:mcp | badge: 新功能 | chips: 一键配置, 只读预演 -->
向外部客户端提供文件工具。

#### 更多改进
- **自定义布局**：拖动分隔线调整列表比例。
- **右键联动**：支持快速预览和打标签。
"#;
        let sc = parse_showcase(md);
        assert_eq!(sc.summary.as_deref(), Some("空间分析与可选的 MCP 接入。"));
        assert_eq!(sc.highlights.len(), 2);
        assert_eq!(sc.highlights[0].title, "磁盘空间分析焕新");
        assert_eq!(sc.highlights[0].visual, VisualScene::SpaceMap);
        assert_eq!(sc.highlights[0].try_action, Some(TryAction::SpaceAnalyzer));
        assert_eq!(sc.highlights[0].badge.as_deref(), Some("新功能"));
        assert_eq!(sc.highlights[0].chips, vec!["矩形图", "Ctrl+F 筛选", "分栏拖放"]);
        assert_eq!(sc.highlights[1].visual, VisualScene::AiMcp);
        assert_eq!(sc.highlights[1].try_action, Some(TryAction::SettingsMcp));
        assert_eq!(sc.more_title.as_deref(), Some("更多改进"));
        assert_eq!(sc.more_items.len(), 2);
        assert_eq!(sc.more_items[0].lead.as_deref(), Some("自定义布局"));
    }

    #[test]
    fn gracefully_upgrades_legacy_bullet_notes() {
        let md = "- 右键目录打开磁盘空间分析。\n- 在设置 → AI 与 MCP 复制配置。\n- 手动检查更新就地显示结果。\n- 其他优化细节。";
        let sc = parse_showcase(md);
        assert_eq!(sc.highlights.len(), 3);
        assert_eq!(sc.highlights[0].visual, VisualScene::SpaceMap);
        assert_eq!(sc.highlights[1].visual, VisualScene::AiMcp);
        assert_eq!(sc.highlights[2].visual, VisualScene::Updates);
        assert_eq!(sc.more_items.len(), 1);
    }
}
