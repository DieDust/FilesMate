//! Static Kubai Icons line assets. Only one page of icons is mounted at a time.
use crate::*;
use std::sync::OnceLock;

const SVG: &[u8] = include_bytes!("../../assets/kubai-tag-icons/line.svgpack");
const INDEX: &str = include_str!("../../assets/kubai-tag-icons/line.tsv");
// Keep the saved asset id and the existing search aliases independent of the UI language.
const SUGGESTED: &[(&str, &str, &str)] = &[
    ("tag", "标签", "标签"),
    ("briefcase", "公文包", "工作"),
    ("graduation-cap", "学位帽", "学习"),
    ("home", "主页", "个人 生活 家庭"),
    ("book-open", "书籍", "阅读 书籍"),
    ("folder", "文件夹", "项目 文件夹"),
    ("calendar", "日历", "日程"),
    ("star", "星标", "重要 星标"),
    ("bookmark", "书签", "收藏"),
    ("palette", "调色板", "设计 绘画"),
    ("camera", "相机", "相片 摄影"),
    ("music", "音乐", "音乐"),
    ("video", "视频", "视频 电影"),
    ("code", "代码", "开发 代码"),
    ("plane", "飞机", "旅行"),
    ("wallet", "钱包", "财务"),
    ("heart", "爱心", "喜欢 健康"),
    ("shopping-bag", "购物袋", "购物"),
    ("monitor", "显示器", "电脑"),
    ("lightbulb", "灯泡", "灵感"),
    ("globe", "地球", "网络 世界"),
    ("building", "大楼", "公司"),
    ("users", "团队", "团队 联系人"),
    ("gamepad", "游戏手柄", "游戏"),
    ("file-text", "文档", "文档 正文"),
    ("archive", "归档", "归档"),
    ("lock", "锁", "保密"),
    ("cloud", "云盘", "云盘"),
    ("flag", "旗帜", "标记"),
    ("clock", "时钟", "时间"),
];

fn suggestion(name: &str) -> Option<(&'static str, &'static str)> {
    SUGGESTED.iter().find_map(|&(id, key, aliases)| (id == name).then_some((key, aliases)))
}

struct Icon {
    name: &'static str,
    keywords: &'static str,
    offset: usize,
    len: usize,
}

fn catalog() -> &'static [Icon] {
    static CATALOG: OnceLock<Vec<Icon>> = OnceLock::new();
    CATALOG.get_or_init(|| INDEX.lines().filter_map(|row| {
        let mut fields = row.splitn(4, '\t');
        Some(Icon {
            name: fields.next()?,
            offset: fields.next()?.parse().ok()?,
            len: fields.next()?.parse().ok()?,
            keywords: fields.next()?,
        })
    }).collect())
}

pub(super) fn entries(query: &str) -> Vec<&'static str> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        let mut names = SUGGESTED.iter().map(|(name, _, _)| *name)
            .filter(|name| icon(name).is_some()).collect::<Vec<_>>();
        names.extend(catalog().iter().map(|icon| icon.name)
            .filter(|name| suggestion(name).is_none()));
        return names;
    }
    catalog().iter().filter(|icon| {
        let suggested = suggestion(icon.name).map(|(key, aliases)| {
            (fm_settings::localization::tr(key).to_lowercase(), aliases)
        });
        query.split_whitespace().all(|part| {
            icon.name.contains(part) || icon.keywords.contains(part) || suggested.as_ref()
                .is_some_and(|(label, aliases)| label.contains(part) || aliases.contains(part))
        })
    }).map(|icon| icon.name).collect()
}

pub(super) fn label(name: &str) -> &str {
    suggestion(name).map_or(name, |(key, _)| fm_settings::localization::tr(key))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_settings::localization::{Language, lookup};
    use std::prelude::v1::test;

    #[test]
    fn suggested_icon_names_are_localized_without_changing_assets_or_search_aliases() {
        let page = entries("");
        for (index, &(id, key, aliases)) in SUGGESTED.iter().enumerate() {
            assert_eq!(page[index], id);
            assert!(asset(id).is_some());
            for language in Language::ALL {
                assert!(lookup(language, key).is_some_and(|name| !name.is_empty()), "{key}");
            }
            assert!(entries(label(id)).contains(&id));
            assert!(entries(aliases).contains(&id));
        }
    }
}

fn icon(name: &str) -> Option<&'static Icon> {
    let items = catalog();
    items.binary_search_by(|item| item.name.cmp(name)).ok().map(|index| &items[index])
}

pub(crate) fn asset(name: &str) -> Option<&'static [u8]> {
    let icon = icon(name)?;
    SVG.get(icon.offset..icon.offset + icon.len)
}

pub(super) fn glyph(name: &str, size: f32, color: u32) -> Svg {
    let name = if icon(name).is_some() { name } else { "tag" };
    svg().path(SharedString::from(format!("tag-icons/{name}.svg")))
        .size(px(size)).flex_none().text_color(rgb(color))
}
