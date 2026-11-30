//! Static Kubai Icons line assets. Only one page of icons is mounted at a time.
use crate::*;
use std::sync::OnceLock;

const SVG: &[u8] = include_bytes!("../../assets/kubai-tag-icons/line.svgpack");
const INDEX: &str = include_str!("../../assets/kubai-tag-icons/line.tsv");
const SUGGESTED: &[(&str, &str)] = &[
    ("tag", "标签"), ("briefcase", "工作"), ("graduation-cap", "学习"),
    ("home", "个人 生活 家庭"), ("book-open", "阅读 书籍"), ("folder", "项目 文件夹"),
    ("calendar", "日程"), ("star", "重要 星标"), ("bookmark", "收藏"),
    ("palette", "设计 绘画"), ("camera", "相片 摄影"), ("music", "音乐"),
    ("video", "视频 电影"), ("code", "开发 代码"), ("plane", "旅行"),
    ("wallet", "财务"), ("heart", "喜欢 健康"), ("shopping-bag", "购物"),
    ("monitor", "电脑"), ("lightbulb", "灵感"), ("globe", "网络 世界"),
    ("building", "公司"), ("users", "团队 联系人"), ("gamepad", "游戏"),
    ("file-text", "文档 正文"), ("archive", "归档"), ("lock", "保密"),
    ("cloud", "云盘"), ("flag", "标记"), ("clock", "时间"),
];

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
        let mut names = SUGGESTED.iter().map(|(name, _)| *name)
            .filter(|name| icon(name).is_some()).collect::<Vec<_>>();
        names.extend(catalog().iter().map(|icon| icon.name)
            .filter(|name| !SUGGESTED.iter().any(|(preferred, _)| preferred == name)));
        return names;
    }
    catalog().iter().filter(|icon| {
        let label = label(icon.name);
        query.split_whitespace().all(|part| {
            icon.name.contains(part) || icon.keywords.contains(part) || label.contains(part)
        })
    }).map(|icon| icon.name).collect()
}

pub(super) fn label(name: &str) -> &str {
    SUGGESTED.iter().find_map(|(id, alias)| (*id == name).then_some(*alias)).unwrap_or(name)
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
