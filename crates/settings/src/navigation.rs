use crate::{SearchScope, ViewReference};
use fm_contracts::{LocatedFile, ViewOptions};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[path = "pane_folder_tabs.rs"]
mod pane_folder_tabs;
pub use pane_folder_tabs::{
    PaneFolderPin, PaneFolderPins, SavedPaneFolderSlot, SavedPaneFolderTab, SavedPaneFolderTabs,
    pane_tab_title, same_pane_folder,
};

pub const PIN_LIMIT: usize = 32;
pub const BOOKMARK_LIMIT: usize = 256;
/// Legacy serialized schemas 1..=16 accepted at most eight logical tabs.
pub const LEGACY_TAB_LIMIT: usize = 8;
/// Current bounded resident experiment; legacy schemas remain capped at eight.
pub const TAB_LIMIT: usize = fm_contracts::DIRECTORY_PANELS;

/// A drop on a tab takes its position. A drop on the trailing space goes last.
pub fn tab_move_indices<T>(
    tabs: &[T],
    source: u64,
    target: Option<u64>,
    identity: impl Fn(&T) -> u64,
) -> Option<(usize, usize)> {
    let from = tabs.iter().position(|tab| identity(tab) == source)?;
    let to = match target {
        Some(target) => tabs.iter().position(|tab| identity(tab) == target)?,
        None => tabs.len() - 1,
    };
    (from != to).then_some((from, to))
}
pub const HISTORY_LIMIT: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DefaultPinnedFolder {
    Desktop,
    Downloads,
    Documents,
    Pictures,
    Music,
    Videos,
}

impl DefaultPinnedFolder {
    pub const ALL: [Self; 6] = [
        Self::Desktop, Self::Downloads, Self::Documents, Self::Pictures, Self::Music, Self::Videos,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Desktop => "桌面",
            Self::Downloads => "下载",
            Self::Documents => "文档",
            Self::Pictures => "图片",
            Self::Music => "音乐",
            Self::Videos => "视频",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum BookmarkTarget {
    Local { directory: LocatedFile },
    Website { url: String },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pin {
    pub id: u64,
    pub label: String,
    #[serde(flatten)]
    pub target: BookmarkTarget,
    #[serde(default)]
    pub unavailable: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_folder: Option<DefaultPinnedFolder>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub custom_label: bool,
}

impl Pin {
    pub fn location(&self) -> Option<&LocatedFile> {
        match &self.target {
            BookmarkTarget::Local { directory } => Some(directory),
            BookmarkTarget::Website { .. } => None,
        }
    }

    pub fn website(&self) -> Option<&str> {
        match &self.target {
            BookmarkTarget::Website { url } => Some(url),
            BookmarkTarget::Local { .. } => None,
        }
    }

    pub fn address(&self) -> std::borrow::Cow<'_, str> {
        match &self.target {
            BookmarkTarget::Local { directory } => directory.path.to_string_lossy(),
            BookmarkTarget::Website { url } => url.as_str().into(),
        }
    }

    pub fn rebind_local(&mut self, directory: LocatedFile) {
        let generated_label = |file: &LocatedFile| {
            file.path.file_name().map(|name| name.to_string_lossy().chars()
                .filter(|character| !character.is_control()).take(64).collect::<String>())
        };
        if !self.custom_label && self.default_folder.is_none()
            && self.location().and_then(generated_label).as_deref() == Some(self.label.as_str())
            && let Some(label) = generated_label(&directory).filter(|label| !label.trim().is_empty())
        {
            self.label = label;
        }
        self.target = BookmarkTarget::Local { directory };
        self.unavailable = None;
    }

    pub fn display_label(&self) -> &str {
        self.default_folder.map(|folder| crate::localization::tr(folder.label())).unwrap_or(&self.label)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SavedPageKind { #[default] Directory, Search }
impl SavedPageKind { fn is_directory(&self)->bool { *self==Self::Directory } }
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedTab {
    #[serde(default, skip_serializing_if="SavedPageKind::is_directory")]
    pub page_kind: SavedPageKind,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_title: Option<String>,
    /// Optional in older profiles; peer points never recursively contain pane layouts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub panes: Option<SavedPanes>,
    pub directory: fm_contracts::SavedRoot,
    pub options: ViewOptions,
    pub scope: SearchScope,
    pub depth: u16,
    /// None migrates older sessions from the actor's complete restored expansion set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recursive: Option<bool>,
    #[serde(default)]
    pub sleeping: bool,
    #[serde(default)]
    pub view: Option<ViewReference>,
    #[serde(default)]
    pub unavailable: Option<String>,
    #[serde(default)]
    pub back: Vec<NavigationPoint>,
    #[serde(default)]
    pub forward: Vec<NavigationPoint>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NavigationPoint {
    pub directory: fm_contracts::SavedRoot,
    pub options: ViewOptions,
    pub scope: SearchScope,
    pub depth: u16,
    /// None migrates older sessions from the actor's complete restored expansion set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recursive: Option<bool>,
    #[serde(default)]
    pub sleeping: bool,
    #[serde(default)]
    pub view: Option<ViewReference>,
    #[serde(default)]
    pub unavailable: Option<String>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SavedPaneLayout {
    Single, LeftRight, TopBottom, LeftOneRightTwo, TopOneBottomTwo, ThreeColumns,
    LeftTwoRightOne, TopTwoBottomOne, ThreeRows, FourGrid,
}
impl SavedPaneLayout {
    pub fn count(self) -> usize {
        match self { Self::Single => 1, Self::LeftRight | Self::TopBottom => 2, Self::FourGrid => 4, _ => 3 }
    }
}
pub const DEFAULT_PANE_ORDER: [usize; 4] = [0, 1, 2, 3];
fn default_pane_order() -> [usize; 4] { DEFAULT_PANE_ORDER }
fn is_default_pane_order(order: &[usize; 4]) -> bool { *order == DEFAULT_PANE_ORDER }

mod pane_order {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(order: &[usize; 4], serializer: S) -> Result<S::Ok, S::Error> {
        let len = if order[3] == 3 { 3 } else { 4 };
        order[..len].serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<[usize; 4], D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Order { Four([usize; 4]), Three([usize; 3]) }
        Ok(match Order::deserialize(deserializer)? {
            Order::Four(order) => order,
            Order::Three([a, b, c]) => [a, b, c, 3],
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SavedPeerKind { #[default] Directory, RecycleBin, Search, Home }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SavedTagScope {
    Tag(i64),
    Type { id: Option<i64>, color: Option<u32> },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedPanes {
    pub layout: SavedPaneLayout,
    pub ratios: [f32;2],
    pub active: usize,
    pub peers: Vec<NavigationPoint>,
    #[serde(default = "default_pane_order", skip_serializing_if = "is_default_pane_order", with = "pane_order")]
    pub order: [usize; 4],
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub peer_kinds: Vec<SavedPeerKind>,
    /// An older version can restore these peers as ordinary directories.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub peer_tags: BTreeMap<usize, SavedTagScope>,
    /// Top-level captions keyed by peer index, with zero denoting the first peer.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub peer_titles: BTreeMap<usize, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_tabs: Option<SavedPaneFolderTabs>,
}
impl SavedPanes {
    fn validate(&self) -> Result<(),String> {
        let count = self.layout.count();
        let order = &self.order[..count];
        if self.active>=count || self.peers.len()!=count-1
            || self.peer_titles.keys().any(|&index| index >= self.peers.len())
            || !self.peer_kinds.is_empty() && self.peer_kinds.len() != self.peers.len()
            || order.iter().enumerate().any(|(index, slot)| *slot >= count || order[..index].contains(slot))
            || self.ratios.iter().any(|r|!r.is_finite() || *r<=0. || *r>=1.) {
            return Err("Saved pane layout, ratios or peer count are invalid".into());
        }
        for peer in &self.peers {validate_point(peer)?;}
        for title in self.peer_titles.values() {
            pane_folder_tabs::validate_title(Some(title))?;
        }
        for (&index, scope) in &self.peer_tags {
            if index >= self.peers.len()
                || self.peer_kinds.get(index).is_some_and(|kind| *kind != SavedPeerKind::Directory)
                || match scope {
                    SavedTagScope::Tag(id) => *id <= 0,
                    SavedTagScope::Type { id, color } => id.is_some_and(|id| id <= 0)
                        || color.is_some_and(|color| color > 0xFF_FFFF),
                }
            {
                return Err("Saved tag scope has an invalid peer, identifier or color".into());
            }
        }
        if let Some(folder_tabs) = &self.folder_tabs {
            folder_tabs.validate()?;
        }
        Ok(())
    }
}
impl SavedTab {
    pub fn point(&self) -> NavigationPoint {
        NavigationPoint {
            directory: self.directory.clone(),
            options: self.options.clone(),
            scope: self.scope,
            depth: self.depth,
            recursive: self.recursive,
            sleeping: self.sleeping,
            view: self.view.clone(),
            unavailable: self.unavailable.clone(),
        }
    }
    pub fn from_point(p: NavigationPoint) -> Self {
        Self {
            page_kind: SavedPageKind::Directory,
            pinned: false,
            custom_title: None,
            panes: None,
            directory: p.directory,
            options: p.options,
            scope: p.scope,
            depth: p.depth,
            recursive: p.recursive,
            sleeping: p.sleeping,
            view: p.view,
            unavailable: p.unavailable,
            back: vec![],
            forward: vec![],
        }
    }
    pub fn navigation_only(&self) -> Self {
        let mut saved=Self::from_point(self.point());saved.page_kind=self.page_kind;saved
    }
}
/// Old profiles contain only the snapshot needed by Reopen Closed Tab.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedClosedTab {
    #[serde(flatten)]
    pub tab: SavedTab,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_at_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Navigation {
    pub initialized: bool,
    pub pins: Vec<Pin>,
    /// None is the historical shared list. Do not guess old items' ownership:
    /// read both surfaces until an explicit edit snapshots them independently.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bookmarks: Option<Vec<Pin>>,
    pub tabs: Vec<SavedTab>,
    pub active: usize,
    pub restore: bool,
    pub closed: Vec<SavedClosedTab>,
    /// Folder locations explicitly pinned to the four logical split-pane slots.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pane_folder_pins: Option<PaneFolderPins>,
}
impl Default for Navigation {
    fn default() -> Self {
        Self {
            initialized: false,
            pins: vec![],
            bookmarks: None,
            tabs: vec![],
            active: 0,
            restore: true,
            closed: vec![],
            pane_folder_pins: None,
        }
    }
}
impl Navigation {
    pub fn default_pin(&self, folder: DefaultPinnedFolder, location: Option<&LocatedFile>) -> Option<&Pin> {
        self.pins.iter().find(|pin| pin.default_folder == Some(folder)
            || location.is_some_and(|file| pin.location().is_some_and(|target| file.id == target.id)))
    }

    pub fn references(&self, surface: crate::bookmarks::Surface) -> &[Pin] {
        match surface {
            crate::bookmarks::Surface::Sidebar => &self.pins,
            crate::bookmarks::Surface::Bar => self.bookmarks.as_deref().unwrap_or(&self.pins),
        }
    }
    pub fn validate(&self) -> Result<(), String> {
        self.validate_for_schema(crate::SCHEMA)
    }
    pub fn validate_for_schema(&self, schema: u16) -> Result<(), String> {
        if !(1..=crate::SCHEMA).contains(&schema) {
            return Err("Unsupported navigation schema".into());
        }
        if let Some(pins) = &self.pane_folder_pins {
            pins.validate()?;
        }
        if schema >= 17 && self.tabs.len() > TAB_LIMIT {
            return Err(format!("Navigation exceeds current bounded tab limit ({TAB_LIMIT})"));
        }
        if schema <= 16 && self.tabs.len() > LEGACY_TAB_LIMIT {
            return Err("Legacy navigation supports at most eight tabs".into());
        }
        validate_references(&self.pins, PIN_LIMIT, false)?;
        if let Some(bookmarks) = &self.bookmarks {
            let limit = if schema >= 18 { BOOKMARK_LIMIT } else { PIN_LIMIT };
            validate_references(bookmarks, limit, schema >= 18)?;
        }
        if !self.tabs.is_empty() && self.active >= self.tabs.len() {
            return Err(crate::localization::tr("恢复标签的活动位置无效").into());
        }
        if self.closed.len() > 16
            || serde_json::to_vec(&self.closed)
                .map_err(|e| e.to_string())?
                .len()
                > 1024 * 1024
        {
            return Err(crate::localization::tr("关闭历史超过16项/1MiB预算").into());
        }
        for t in self.tabs.iter().chain(self.closed.iter().map(|closed| &closed.tab)) {
            validate_point(&t.point())?;
            pane_folder_tabs::validate_title(t.custom_title.as_deref())?;
            if t.page_kind==SavedPageKind::Search {
                if t.options.query.is_none() || t.options.search.is_none() || t.panes.is_some() {
                    return Err("Saved search page requires a captured query and a single result owner".into());
                }
                t.options.search.as_ref().unwrap().validate()?;
            }
            if let Some(panes)=&t.panes {panes.validate()?;}
            if t.back.len() > HISTORY_LIMIT || t.forward.len() > HISTORY_LIMIT {
                return Err(crate::localization::tr("导航历史超过每方向64项预算").into());
            }
            for point in t.back.iter().chain(t.forward.iter()) {
                validate_point(point)?;
            }
        }
        Ok(())
    }
}
fn validate_references(items: &[Pin], limit: usize, websites: bool) -> Result<(), String> {
    if items.len() > limit {
        return Err(crate::localization::tr("书签数量已达上限").into());
    }
    let mut ids = std::collections::BTreeSet::new();
    for item in items {
        if item.id == 0 || item.id > 1_000_000 || !ids.insert(item.id)
            || item.label.trim().is_empty() || item.label.chars().count() > 64
            || item.label.chars().any(char::is_control)
            || item.unavailable.as_ref().is_some_and(|reason| reason.chars().count() > 512)
        {
            return Err(crate::localization::tr("固定目录身份或名称无效").into());
        }
        match &item.target {
            BookmarkTarget::Local { directory } => valid_path(directory)?,
            BookmarkTarget::Website { url } if websites && item.default_folder.is_none()
                && crate::bookmarks::valid_website(url) => {}
            BookmarkTarget::Website { .. } => {
                return Err(crate::localization::tr("请输入有效的 HTTP 或 HTTPS 网页地址").into());
            }
        }
    }
    Ok(())
}

fn validate_point(t: &NavigationPoint) -> Result<(), String> {
    t.directory.validate()?;
    if t.directory.id.is_none() && t.unavailable.as_ref().is_none_or(|x| x.is_empty()) {
        return Err(crate::localization::tr("未知根身份需要保留不可用原因").into());
    }
    if t.depth == 0
        || t.options.filter.len() > 4096
        || t.options.query.as_ref().is_some_and(|q| q.len() > 4096)
        || t.options.query_offset > i64::MAX as usize
        || t.unavailable
            .as_ref()
            .is_some_and(|x| x.chars().count() > 512)
    {
        return Err(crate::localization::tr("恢复导航点的查询/层数/状态超过预算").into());
    }
    if let Some(reference) = &t.view {
        reference.validate()?;
    }
    Ok(())
}
#[cfg(test)]
mod recursive_presentation_tests {
    use super::*;
    #[test]
    fn recursive_state_roundtrips_history_and_distinguishes_legacy_sessions() {
        let mut tab = SavedTab {
            page_kind: SavedPageKind::Directory,
            pinned: false,
            custom_title: None,
            panes: None,
            directory: fm_contracts::SavedRoot { id: None, path: std::env::temp_dir() },
            options: ViewOptions::default(), scope: SearchScope::Directory, depth: 1,
            recursive: Some(true), sleeping: false, view: None, unavailable: None,
            back: vec![], forward: vec![],
        };
        tab.back.push(tab.point());
        tab.recursive = Some(false);
        let value = serde_json::to_value(&tab).unwrap();
        let restored: SavedTab = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(restored.recursive, Some(false));
        assert_eq!(SavedTab::from_point(restored.back[0].clone()).recursive, Some(true));
        let mut legacy = value;
        legacy.as_object_mut().unwrap().remove("recursive");
        assert_eq!(serde_json::from_value::<SavedTab>(legacy).unwrap().recursive, None);
    }
}
fn valid_path(file: &LocatedFile) -> Result<(), String> {
    fm_contracts::valid_saved_location(file)
}
impl Navigation {
    pub fn referenced_views(&self) -> std::collections::HashSet<String> {
        let mut keys = std::collections::HashSet::new();
        for tab in self.tabs.iter().chain(self.closed.iter().map(|closed| &closed.tab)) {
            for point in std::iter::once(tab.point())
                .chain(tab.back.iter().cloned())
                .chain(tab.forward.iter().cloned())
                .chain(tab.panes.iter().flat_map(|panes|panes.peers.iter().cloned()))
            {
                if let Some(key) = point.view.and_then(|v| v.key) {
                    keys.insert(key);
                }
            }
            keys.extend(tab.panes.iter()
                .filter_map(|panes| panes.folder_tabs.as_ref())
                .flat_map(SavedPaneFolderTabs::points)
                .filter_map(|point| point.view.as_ref()?.key.clone()));
        }
        keys
    }
}
#[cfg(test)]
mod pane_persistence_tests {
    use super::*;
    fn point(name:&str)->NavigationPoint {
        NavigationPoint {directory:fm_contracts::SavedRoot {
            id:Some(fm_contracts::FileId {volume:1,object:2}),path:std::env::temp_dir().join(name)},
            options:ViewOptions::default(),scope:SearchScope::Directory,depth:1,
            recursive:Some(false),sleeping:false,view:None,unavailable:None}
    }
    fn panes()->SavedPanes {
        SavedPanes {layout:SavedPaneLayout::LeftOneRightTwo,ratios:[0.37,0.61],active:2,
            peers:vec![point("peer-a"),point("peer-b")],order:DEFAULT_PANE_ORDER,peer_kinds:vec![],peer_tags:BTreeMap::new(),peer_titles:BTreeMap::new(),folder_tabs:None}
    }
    #[test]
    fn layouts_ratios_active_peer_and_paths_roundtrip_with_legacy_default() {
        let mut tab=SavedTab::from_point(point("primary"));tab.panes=Some(panes());
        let value=serde_json::to_value(&tab).unwrap();
        let restored:SavedTab=serde_json::from_value(value.clone()).unwrap();
        assert_eq!(restored,tab);restored.panes.as_ref().unwrap().validate().unwrap();
        let mut legacy=value;legacy.as_object_mut().unwrap().remove("panes");
        assert_eq!(serde_json::from_value::<SavedTab>(legacy).unwrap().panes,None);
        assert!(tab.navigation_only().panes.is_none());
    }
    #[test]
    fn top_and_folder_tab_names_roundtrip_independently() {
        let mut tab = SavedTab::from_point(point("primary"));
        let mut split = panes();
        let mut folders = SavedPaneFolderTabs::default();
        let right_folder = &mut folders.slots[1];
        let id = right_folder.append(&SavedTab::from_point(split.peers[0].clone())).unwrap();
        assert!(right_folder.rename(id, Some("Folder alias".into())));
        split.folder_tabs = Some(folders);
        tab.panes = Some(split);

        // Older sessions have the folder alias but no saved top-level names.
        let legacy: SavedTab = serde_json::from_value(serde_json::to_value(&tab).unwrap()).unwrap();
        assert!(legacy.custom_title.is_none());
        assert!(legacy.panes.as_ref().unwrap().peer_titles.is_empty());
        assert_eq!(legacy.panes.as_ref().unwrap().folder_tabs, tab.panes.as_ref().unwrap().folder_tabs);

        tab.custom_title = Some("Primary alias".into());
        tab.panes.as_mut().unwrap().peer_titles.insert(0, "Peer alias".into());
        let nav = Navigation { initialized: true, tabs: vec![tab.clone()], ..Default::default() };
        let mut restored: Navigation = serde_json::from_slice(&serde_json::to_vec(&nav).unwrap()).unwrap();
        restored.validate().unwrap();
        assert_eq!(restored.tabs[0], tab);
        assert!(restored.tabs[0].navigation_only().custom_title.is_none());

        restored.tabs[0].panes.as_mut().unwrap().peer_titles.insert(2, "Missing peer".into());
        assert!(restored.validate().is_err());
    }
    #[test]
    fn unbounded_or_invalid_layout_records_are_rejected_before_restore() {
        for ratios in [[0.,0.5],[1.,0.5],[f32::NAN,0.5],[0.5,f32::INFINITY]] {
            let mut saved=panes();saved.ratios=ratios;assert!(saved.validate().is_err());
        }
        let mut saved=panes();saved.active=3;assert!(saved.validate().is_err());
        let mut saved=panes();saved.peers.push(point("extra"));assert!(saved.validate().is_err());
        let mut saved=panes();saved.peers[0].directory.id=None;assert!(saved.validate().is_err());
    }
    #[test]
    fn peer_view_snapshots_remain_referenced_for_session_gc() {
        let mut saved=panes();let key="a".repeat(64);
        saved.peers[1].view=Some(ViewReference {key:Some(key.clone()),notice:None});
        let mut tab=SavedTab::from_point(point("primary"));tab.panes=Some(saved);
        let nav=Navigation {initialized:true,tabs:vec![tab],..Default::default()};
        nav.validate().unwrap();assert!(nav.referenced_views().contains(&key));
    }
    #[test]
    fn unclassified_scope_roundtrips_beside_a_saved_tool_pane() {
        let mut saved = panes();
        saved.peer_kinds = vec![SavedPeerKind::RecycleBin, SavedPeerKind::Directory];
        saved.peer_tags.insert(1, SavedTagScope::Type { id: None, color: None });
        let mut encoded = serde_json::to_value(&saved).unwrap();
        let restored: SavedPanes = serde_json::from_value(encoded.clone()).unwrap();
        assert_eq!(saved, restored);
        assert!(restored.validate().is_ok());
        encoded.as_object_mut().unwrap().remove("peer_tags");
        let previous: SavedPanes = serde_json::from_value(encoded).unwrap();
        assert!(previous.peer_tags.is_empty() && previous.validate().is_ok());
        saved.peer_tags.insert(0, SavedTagScope::Tag(1));
        assert!(saved.validate().is_err());
    }
}

#[cfg(test)]
mod search_page_persistence_tests {
    use super::*;
    fn saved()->SavedTab {
        SavedTab::from_point(NavigationPoint {directory:fm_contracts::SavedRoot {
            id:Some(fm_contracts::FileId {volume:1,object:2}),path:std::env::temp_dir().join("owned-search-root")},
            options:ViewOptions::default(),scope:SearchScope::Global,depth:1,recursive:Some(false),sleeping:false,view:None,unavailable:None})
    }
    #[test]
    fn search_page_kind_and_query_roundtrip_without_reinterpreting_legacy_directories(){
        let mut tab=saved();let old=serde_json::to_value(&tab).unwrap();assert!(old.get("page_kind").is_none());
        assert_eq!(serde_json::from_value::<SavedTab>(old).unwrap().page_kind,SavedPageKind::Directory);
        tab.page_kind=SavedPageKind::Search;tab.options.query=Some("owned query".into());
        tab.options.search=Some(fm_contracts::SearchSnapshot {sort:"tags".into(),descending:true,..Default::default()});
        let nav=Navigation {initialized:true,tabs:vec![tab.clone()],..Default::default()};nav.validate().unwrap();
        let decoded:Navigation=serde_json::from_slice(&serde_json::to_vec(&nav).unwrap()).unwrap();
        assert_eq!(decoded.tabs[0],tab);assert_eq!(decoded.tabs[0].page_kind,SavedPageKind::Search);
    }

    #[test]
    fn top_pin_roundtrips_and_legacy_tabs_default_to_unpinned() {
        let mut tab = saved();
        let legacy = serde_json::to_value(&tab).unwrap();
        assert!(legacy.get("pinned").is_none());
        assert!(!serde_json::from_value::<SavedTab>(legacy).unwrap().pinned);

        tab.pinned = true;
        let restored: SavedTab = serde_json::from_slice(&serde_json::to_vec(&tab).unwrap()).unwrap();
        assert!(restored.pinned);
        assert!(!restored.navigation_only().pinned);
        assert!(!SavedTab::from_point(restored.point()).pinned);
    }

    #[test]
    fn corrupt_search_page_cannot_silently_restore_as_a_directory(){
        let mut tab=saved();tab.page_kind=SavedPageKind::Search;
        assert!(Navigation {tabs:vec![tab.clone()],..Default::default()}.validate().is_err());
        let mut raw=serde_json::to_value(tab).unwrap();raw["page_kind"]=serde_json::json!("unknown-page");
        assert!(serde_json::from_value::<SavedTab>(raw).is_err());
    }
}
