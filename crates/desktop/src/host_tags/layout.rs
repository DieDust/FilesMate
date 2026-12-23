use super::metadata::{Scope, Snapshot, Tag};

pub(super) const COLOR_SIZE: f32 = 26.;
pub(super) const COLOR_GAP: f32 = 6.;
pub(super) const COLOR_ROW_WIDTH: f32 =
    COLORS.len() as f32 * COLOR_SIZE + COLORS.len().saturating_sub(1) as f32 * COLOR_GAP;

pub(super) const COLORS: [(u32, &str); 5] = [
    (0xe95750, "红色"), (0x50ae91, "绿色"), (0x4b89d5, "蓝色"),
    (0xa575d5, "紫色"), (0xd99932, "橙色"),
];

pub(super) fn color_name(color: u32) -> String {
    COLORS.iter().find(|(rgb, _)| *rgb == color)
        .map_or_else(|| format!("#{color:06X}"), |(_, title)| fm_settings::localization::tr(title).to_owned())
}

pub(super) fn type_name(catalog: &Snapshot, id: Option<i64>) -> &str {
    match id {
        None => fm_settings::localization::tr("未分类"),
        Some(id) => catalog.types.iter().find(|item| item.id == id)
            .map_or(fm_settings::localization::tr("已删除"), |item| match item.name.as_str() {
                "工作" => fm_settings::localization::tr("工作"),
                "学习" => fm_settings::localization::tr("学习"),
                "个人" => fm_settings::localization::tr("个人"),
                name => name,
            }),
    }
}

pub(super) struct Group<'a> {
    pub id: Option<i64>,
    pub title: &'a str,
    pub icon: &'a str,
    pub tags: Vec<&'a Tag>,
}

pub(super) fn groups<'a>(catalog: &'a Snapshot, preferred: Option<&[i64]>, include_empty: bool) -> Vec<Group<'a>> {
    let mut tags = catalog.tags.iter().collect::<Vec<_>>();
    if let Some(order) = preferred {
        let positions = order.iter().enumerate().map(|(i, id)| (*id, i)).collect::<std::collections::BTreeMap<_, _>>();
        tags.sort_by_key(|tag| positions.get(&tag.id).copied().unwrap_or(usize::MAX));
    }
    let mut groups: Vec<Group<'_>> = Vec::new();
    for tag in tags {
        let id = catalog.tag_type(tag.id);
        let group = find_or_push(&mut groups, |group| group.id == id, || new_group(catalog, id));
        group.tags.push(tag);
    }
    if include_empty {
        if groups.iter().all(|group| group.id.is_some()) {
            groups.insert(0, new_group(catalog, None));
        }
        for item in &catalog.types {
            let id = Some(item.id);
            find_or_push(&mut groups, |group| group.id == id, || new_group(catalog, id));
        }
    }
    groups
}

fn new_group(catalog: &Snapshot, id: Option<i64>) -> Group<'_> {
    let icon = id.and_then(|id| catalog.types.iter().find(|item| item.id == id))
        .map_or("tag", |item| item.icon.as_str());
    Group { id, title: type_name(catalog, id), icon, tags: Vec::new() }
}

fn find_or_push<T>(items: &mut Vec<T>, matches: impl Fn(&T) -> bool, new: impl FnOnce() -> T) -> &mut T {
    if let Some(index) = items.iter().position(matches) { return &mut items[index]; }
    items.push(new());
    items.last_mut().unwrap()
}

fn tag_group(catalog: &Snapshot, id: i64) -> Option<Option<i64>> {
    catalog.tags.iter().any(|tag| tag.id == id).then(|| catalog.tag_type(id))
}

pub(super) fn same_lane(catalog: &Snapshot, source: Scope, target: Scope) -> bool {
    match (source, target) {
        (Scope::Tag(a), Scope::Tag(b)) => tag_group(catalog, a).is_some_and(|group| Some(group) == tag_group(catalog, b)),
        (Scope::Type { color: None, .. }, Scope::Type { color: None, .. }) => true,
        _ => false,
    }
}

pub(super) fn reordered(catalog: &Snapshot, source: Scope, target: Scope, after: bool) -> Option<Vec<i64>> {
    if source == target || !same_lane(catalog, source, target) { return None; }
    let mut blocks = Vec::<(Scope, Vec<i64>)>::new();
    for group in groups(catalog, None, false) {
        match source {
            Scope::Type { color: None, .. } => blocks.push((Scope::Type { id: group.id, color: None },
                group.tags.iter().map(|tag| tag.id).collect())),
            Scope::Tag(id) if tag_group(catalog, id) == Some(group.id) => {
                blocks.extend(group.tags.iter().map(|tag| (Scope::Tag(tag.id), vec![tag.id])));
            }
            _ => {}
        }
    }
    let from = blocks.iter().position(|(key, _)| *key == source)?;
    let to = blocks.iter().position(|(key, _)| *key == target)? + usize::from(after);
    let to = to - usize::from(from < to);
    if from == to { return None; }
    let members = blocks.iter().flat_map(|(_, ids)| ids.iter().copied()).collect::<std::collections::BTreeSet<_>>();
    let moved = blocks.remove(from);
    blocks.insert(to, moved);
    let mut ordered = blocks.into_iter().flat_map(|(_, ids)| ids);
    Some(catalog.tags.iter().map(|tag| {
        if members.contains(&tag.id) { ordered.next().expect("group permutation") } else { tag.id }
    }).collect())
}
