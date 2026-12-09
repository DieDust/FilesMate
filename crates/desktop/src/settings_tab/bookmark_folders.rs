//! The existing bookmark-folder extension also stores parent relationships.
use fm_settings::{Pin, Preferences, bookmarks::Surface};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const FOLDERS: &str = "filesmate.bookmark_folders";
const LIMIT: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) enum BookmarkKey { Bookmark(u64), Folder(u64) }

pub(crate) enum Item<'a> { Bookmark(&'a Pin), Folder(u64, &'a str) }

impl Item<'_> {
    pub(crate) fn key(&self) -> BookmarkKey {
        match self {
            Self::Bookmark(pin) => BookmarkKey::Bookmark(pin.id),
            Self::Folder(id, _) => BookmarkKey::Folder(*id),
        }
    }
}

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct Folders {
    pub(crate) names: BTreeMap<u64, String>,
    placed: Vec<(u8, u64, u64)>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    parents: BTreeMap<u64, u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    order: Vec<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    item_order: Vec<BookmarkKey>,
    #[serde(default)]
    next_id: u64,
}

impl Folders {
    pub(crate) fn read(prefs: &Preferences) -> Self {
        let mut folders = prefs.extensions.get(FOLDERS)
            .and_then(|value| serde_json::from_value::<Self>(value.clone()).ok()).unwrap_or_default();
        folders.placed.retain(|(kind, id, folder)| folders.names.contains_key(folder)
            && match kind {
                0 => prefs.navigation.references(Surface::Bar),
                1 => prefs.navigation.references(Surface::Sidebar),
                _ => return false,
            }.iter().any(|entry| entry.id == *id));
        folders.normalize_parents();
        let mut seen = BTreeSet::new();
        folders.order.retain(|id| folders.names.contains_key(id) && seen.insert(*id));
        let bar = prefs.navigation.references(Surface::Bar);
        let mut seen = BTreeSet::new();
        folders.item_order.retain(|key| seen.insert(*key) && match key {
            BookmarkKey::Bookmark(id) => bar.iter().any(|pin| pin.id == *id),
            BookmarkKey::Folder(id) => folders.names.contains_key(id),
        });
        folders
    }

    fn normalize_parents(&mut self) {
        self.parents.retain(|id, parent| self.names.contains_key(id) && self.names.contains_key(parent));
        let mut cyclic = Vec::new();
        for &start in self.parents.keys() {
            let mut seen = BTreeSet::new();
            let mut current = Some(start);
            while let Some(id) = current {
                if !seen.insert(id) {
                    cyclic.push(start);
                    break;
                }
                current = self.parent(id);
            }
        }
        for id in cyclic { self.parents.remove(&id); }
    }

    pub(crate) fn parent(&self, folder: u64) -> Option<u64> {
        self.parents.get(&folder).copied()
    }

    pub(crate) fn children(&self, parent: Option<u64>) -> impl Iterator<Item = (u64, &str)> {
        self.order.iter().copied().chain(self.names.keys().copied().filter(|id| !self.order.contains(id)))
            .filter_map(move |id| (self.parent(id) == parent).then(|| (id, self.names[&id].as_str())))
    }

    pub(crate) fn items<'a>(&'a self, parent: Option<u64>, bar: &'a [Pin]) -> Vec<Item<'a>> {
        let mut items = self.children(parent).map(|(id, name)| Item::Folder(id, name))
            .chain(bar.iter().filter(|pin| self.location(pin.id) == parent).map(Item::Bookmark))
            .collect::<Vec<_>>();
        if !self.item_order.is_empty() {
            let positions = self.item_order.iter().copied().enumerate()
                .map(|(index, key)| (key, index)).collect::<BTreeMap<_, _>>();
            items.sort_by_key(|item| positions.get(&item.key()).copied().unwrap_or(usize::MAX));
        }
        items
    }

    pub(crate) fn place_item(&mut self, parent: Option<u64>, bar: &[Pin], source: BookmarkKey,
        anchor: Option<(BookmarkKey, bool)>) -> bool {
        if anchor.is_some_and(|(key, _)| key == source) {
            return false;
        }
        self.place_items(parent, bar, &[source], anchor)
    }

    pub(crate) fn place_items(&mut self, parent: Option<u64>, bar: &[Pin], sources: &[BookmarkKey],
        anchor: Option<(BookmarkKey, bool)>) -> bool {
        if sources.is_empty() {
            return true;
        }
        let mut siblings = self.items(parent, bar).iter().map(Item::key).collect::<Vec<_>>();
        let source_keys = sources.iter().copied().collect::<BTreeSet<_>>();
        if source_keys.len() != sources.len() || !source_keys.iter().all(|key| siblings.contains(key)) {
            return false;
        }
        let boundary = match anchor {
            Some((key, after)) => {
                let Some(index) = siblings.iter().position(|item| *item == key) else { return false; };
                index + usize::from(after)
            }
            None => siblings.len(),
        };
        let index = siblings[..boundary].iter().filter(|key| !source_keys.contains(key)).count();
        siblings.retain(|key| !source_keys.contains(key));
        siblings.splice(index..index, sources.iter().copied());
        let keys = siblings.iter().copied().collect::<BTreeSet<_>>();
        self.item_order.retain(|key| !keys.contains(key));
        self.item_order.extend(siblings.iter().copied());
        let folder_ids = siblings.into_iter().filter_map(|key| match key {
            BookmarkKey::Folder(id) => Some(id),
            BookmarkKey::Bookmark(_) => None,
        }).collect::<Vec<_>>();
        self.order.retain(|id| !folder_ids.contains(id));
        self.order.extend(folder_ids);
        true
    }

    pub(crate) fn ancestry(&self, folder: u64) -> Vec<u64> {
        let mut ids = Vec::new();
        let mut current = self.names.contains_key(&folder).then_some(folder);
        while let Some(id) = current {
            ids.push(id);
            current = self.parent(id);
        }
        ids.reverse();
        ids
    }

    fn validate_name(&self, name: &str, parent: Option<u64>, editing: Option<u64>) -> Result<String, &'static str> {
        if parent.is_some_and(|id| !self.names.contains_key(&id)) { return Err("书签文件夹已移除"); }
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 64 || name.chars().any(char::is_control) {
            return Err("请输入 1 至 64 个字符的文件夹名称");
        }
        let key = name.to_lowercase();
        if self.children(parent).any(|(id, name)| Some(id) != editing && name.to_lowercase() == key) {
            return Err("同名书签文件夹已存在");
        }
        Ok(name.to_owned())
    }

    pub(crate) fn add(&mut self, label: &str, parent: Option<u64>) -> Result<u64, &'static str> {
        let label = self.validate_name(label, parent, None)?;
        if self.names.len() >= LIMIT { return Err("书签文件夹数量已达上限"); }
        let id = self.next_id.max(self.names.keys().next_back().copied().unwrap_or(0).saturating_add(1));
        if id > 1_000_000 { return Err("书签文件夹数量已达上限"); }
        self.next_id = id + 1;
        self.names.insert(id, label);
        if let Some(parent) = parent { self.parents.insert(id, parent); }
        Ok(id)
    }

    pub(crate) fn rename(&mut self, id: u64, label: &str) -> Result<(), &'static str> {
        if !self.names.contains_key(&id) { return Err("书签文件夹已移除"); }
        let label = self.validate_name(label, self.parent(id), Some(id))?;
        self.names.insert(id, label);
        Ok(())
    }

    pub(crate) fn move_folder(&mut self, id: u64, parent: Option<u64>, before: Option<u64>) -> Result<bool, &'static str> {
        let name = self.names.get(&id).ok_or("书签文件夹已移除")?;
        if parent.is_some_and(|parent| self.ancestry(parent).contains(&id)) {
            return Ok(false);
        }
        let previous = self.parent(id);
        if parent != previous {
            self.validate_name(name, parent, Some(id))?;
        }
        if before.is_some_and(|target| target == id || !self.names.contains_key(&target) || self.parent(target) != parent) {
            return Ok(false);
        }
        let mut siblings = self.children(parent).map(|(id, _)| id).collect::<Vec<_>>();
        let original = siblings.clone();
        siblings.retain(|sibling| *sibling != id);
        let insert = before.and_then(|target| siblings.iter().position(|sibling| *sibling == target))
            .unwrap_or(siblings.len());
        siblings.insert(insert, id);
        if previous == parent && original == siblings {
            return Ok(false);
        }

        if let Some(parent) = parent { self.parents.insert(id, parent); }
        else { self.parents.remove(&id); }
        if previous != parent {
            self.item_order.retain(|key| *key != BookmarkKey::Folder(id));
        }
        self.order.retain(|id| !siblings.contains(id));
        self.order.extend(siblings);
        Ok(true)
    }

    pub(crate) fn remove_items(&mut self, prefs: &mut Preferences, selection: &BTreeSet<BookmarkKey>) -> bool {
        let removed_folders: BTreeSet<_> = self.names.keys().copied().filter(|&id| {
            self.ancestry(id).into_iter().any(|ancestor| selection.contains(&BookmarkKey::Folder(ancestor)))
        }).collect();
        let bar = prefs.navigation.references(Surface::Bar);
        let removed_bookmarks: BTreeSet<_> = bar.iter().map(|pin| pin.id).filter(|&id| {
            selection.contains(&BookmarkKey::Bookmark(id))
                || self.location(id).is_some_and(|folder| removed_folders.contains(&folder))
        }).collect();
        if removed_folders.is_empty() && removed_bookmarks.is_empty() {
            return false;
        }
        if !removed_bookmarks.is_empty() {
            // An old profile can share the sidebar list. Materialize the bookmark bar on edit.
            prefs.navigation.bookmarks = Some(bar.iter().filter(|pin| !removed_bookmarks.contains(&pin.id)).cloned().collect());
        }
        if let Some(&last) = removed_folders.last() {
            self.next_id = self.next_id.max(last.saturating_add(1));
        }
        self.names.retain(|id, _| !removed_folders.contains(id));
        self.parents.retain(|id, _| !removed_folders.contains(id));
        self.order.retain(|id| !removed_folders.contains(id));
        self.placed.retain(|&(kind, id, folder)| {
            !removed_folders.contains(&folder) && (kind != 0 || !removed_bookmarks.contains(&id))
        });
        self.item_order.retain(|item| match item {
            BookmarkKey::Bookmark(id) => !removed_bookmarks.contains(id),
            BookmarkKey::Folder(id) => !removed_folders.contains(id),
        });
        self.write(prefs);
        true
    }

    pub(crate) fn assign(&mut self, id: u64, folder: Option<u64>) -> Result<(), String> {
        if folder.is_some_and(|id| !self.names.contains_key(&id)) { return Err("书签文件夹已移除".into()); }
        if self.location(id) != folder {
            self.item_order.retain(|item| *item != BookmarkKey::Bookmark(id));
        }
        self.placed.retain(|(kind, member, _)| *kind != 0 || *member != id);
        if let Some(folder) = folder { self.placed.push((0, id, folder)); }
        Ok(())
    }

    pub(crate) fn write(&self, prefs: &mut Preferences) {
        prefs.extensions.insert(FOLDERS.into(), serde_json::json!(self));
    }

    pub(crate) fn location(&self, id: u64) -> Option<u64> {
        self.placed.iter().find_map(|(kind, candidate, folder)|
            (*kind == 0 && *candidate == id).then_some(*folder))
    }
}
