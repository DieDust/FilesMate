use super::{
    DEFAULT_PANE_ORDER, HISTORY_LIMIT, Navigation, NavigationPoint, SavedPageKind, SavedTab, TAB_LIMIT,
    default_pane_order, is_default_pane_order, tab_move_indices, validate_point,
};
use fm_contracts::SavedRoot;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Independent of the tabs and browsing history of any one window.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PaneFolderPins([Vec<PaneFolderPin>; 4]);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneFolderPin {
    #[serde(flatten)]
    pub directory: SavedRoot,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_title: Option<String>,
}

const TITLE_LIMIT: usize = 96;

pub fn pane_tab_title(value: &str) -> Result<Option<String>, String> {
    let trimmed = value.trim();
    if trimmed.chars().take(TITLE_LIMIT + 1).count() > TITLE_LIMIT || trimmed.chars().any(char::is_control) {
        return Err(crate::localization::tr("workspace.pane_tab.invalid_title").into());
    }
    Ok((!trimmed.is_empty()).then(|| trimmed.to_owned()))
}

pub(super) fn validate_title(value: Option<&str>) -> Result<(), String> {
    if let Some(value) = value
        && pane_tab_title(value)?.as_deref() != Some(value) {
        return Err(crate::localization::tr("workspace.pane_tab.invalid_title").into());
    }
    Ok(())
}

impl PaneFolderPins {
    pub fn slot(&self, index: usize) -> &[PaneFolderPin] {
        self.0.get(index).map(Vec::as_slice).unwrap_or_default()
    }

    pub fn set(&mut self, index: usize, directory: SavedRoot, pinned: bool) -> Result<(), String> {
        let slot = self.0.get_mut(index).ok_or("Invalid pane folder pin slot")?;
        let existing = slot.iter().position(|pin| same_pane_folder(&pin.directory, &directory));
        match (pinned, existing) {
            (true, None) if slot.len() == TAB_LIMIT => {
                return Err(crate::localization::tr("workspace.pane_pins.full").into());
            }
            (true, None) => {
                validate_pin(&directory)?;
                slot.push(PaneFolderPin { directory, custom_title: None });
            }
            (false, Some(index)) => {
                slot.remove(index);
            }
            _ => {}
        }
        Ok(())
    }

    pub fn rename(&mut self, index: usize, directory: &SavedRoot, title: Option<String>) -> Result<(), String> {
        validate_title(title.as_deref())?;
        let target = self.0.get_mut(index).and_then(|slot|
            slot.iter_mut().find(|pin| same_pane_folder(&pin.directory, directory)))
            .ok_or("Saved pane folder pin is missing")?;
        target.custom_title=title;
        Ok(())
    }

    /// Change the order of the pins visible in this pane, retaining other
    /// saved pins in their existing positions.
    pub fn reorder_visible(&mut self, index: usize, ordered: impl IntoIterator<Item = SavedRoot>) {
        let Some(pins) = self.0.get_mut(index) else { return; };
        let mut indices = Vec::new();
        for directory in ordered {
            if let Some(at) = pins.iter().position(|pin| same_pane_folder(&pin.directory, &directory))
                && !indices.contains(&at)
            {
                indices.push(at);
            }
        }
        let reordered: Vec<_> = indices.iter().map(|&at| pins[at].clone()).collect();
        indices.sort_unstable();
        for (index, pin) in indices.into_iter().zip(reordered) {
            pins[index] = pin;
        }
    }

    pub(super) fn validate(&self) -> Result<(), String> {
        for slot in &self.0 {
            if slot.len() > TAB_LIMIT {
                return Err("Saved pane folder pins exceed the tab limit".into());
            }
            for (index, directory) in slot.iter().enumerate() {
                validate_pin(&directory.directory)?;
                validate_title(directory.custom_title.as_deref())?;
                if slot[..index].iter().any(|pin| same_pane_folder(&pin.directory, &directory.directory)) {
                    return Err("Duplicate pane folder pin".into());
                }
            }
        }
        Ok(())
    }
}

fn validate_pin(directory: &SavedRoot) -> Result<(), String> {
    if !directory.path.is_absolute() {
        return Err("A pane folder pin requires an absolute path".into());
    }
    directory.validate()
}

pub fn same_pane_folder(left: &SavedRoot, right: &SavedRoot) -> bool {
    left.path == right.path || left.id.is_some_and(|id| right.id == Some(id))
}

impl Navigation {
    pub fn pane_folder_pins(&self) -> PaneFolderPins {
        if let Some(pins) = &self.pane_folder_pins {
            return pins.clone();
        }
        // Older versions stored pins only in the owning tab's pane snapshot.
        let mut pins = PaneFolderPins::default();
        let tabs = self.tabs.get(self.active).into_iter().chain(&self.tabs).chain(self.closed.iter().rev().map(|closed| &closed.tab));
        for tabs in tabs.filter_map(|tab| tab.panes.as_ref()?.folder_tabs.as_ref()) {
            for (index, slot) in tabs.slots.iter().enumerate() {
                for tab in slot.tabs.iter().take_while(|tab| tab.pinned) {
                    let _ = pins.set(index, tab.point.directory.clone(), true);
                    if tab.custom_title.is_some() {
                        let _=pins.rename(index,&tab.point.directory,tab.custom_title.clone());
                    }
                }
            }
        }
        pins
    }

    pub fn preserve_legacy_pane_folder_pins(&mut self) {
        if self.pane_folder_pins.is_none() {
            let pins = self.pane_folder_pins();
            if pins != PaneFolderPins::default() {
                self.pane_folder_pins = Some(pins);
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedPaneFolderTab {
    pub id: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_title: Option<String>,
    pub point: NavigationPoint,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub back: Vec<NavigationPoint>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forward: Vec<NavigationPoint>,
}

impl SavedPaneFolderTab {
    /// Convert to the ordinary navigation record without a nested workspace.
    pub fn to_saved(&self) -> SavedTab {
        let mut saved = SavedTab::from_point(self.point.clone());
        saved.back.clone_from(&self.back);
        saved.forward.clone_from(&self.forward);
        saved
    }

    fn points(&self) -> impl Iterator<Item = &NavigationPoint> {
        std::iter::once(&self.point)
            .chain(self.back.iter())
            .chain(self.forward.iter())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedPaneFolderSlot {
    pub tabs: Vec<SavedPaneFolderTab>,
    pub active: Option<u64>,
    /// Remember removed IDs so a queued UI action cannot hit a replacement tab.
    #[serde(skip_serializing_if = "zero")]
    last_id: u64,
}

fn zero(value: &u64) -> bool {
    *value == 0
}

impl SavedPaneFolderSlot {
    /// A cleared slot is still initialized and does not need a default tab.
    pub fn was_initialized(&self) -> bool {
        self.last_id != 0 || !self.tabs.is_empty()
    }

    pub fn tab(&self, id: u64) -> Option<&SavedPaneFolderTab> {
        self.tabs.iter().find(|tab| tab.id == id)
    }

    pub fn active_tab(&self) -> Option<&SavedPaneFolderTab> {
        self.tab(self.active?)
    }

    pub fn append(&mut self, source: &SavedTab) -> Option<u64> {
        if self.tabs.len() >= TAB_LIMIT || source.page_kind != SavedPageKind::Directory {
            return None;
        }
        let point = source.point();
        validate_navigation(&point, &source.back, &source.forward).ok()?;
        let latest = self.tabs.iter().map(|tab| tab.id).max().unwrap_or_default();
        let id = self.last_id.max(latest).checked_add(1)?;
        self.tabs.push(SavedPaneFolderTab {
            id,
            pinned: false,
            custom_title: None,
            point,
            back: source.back.clone(),
            forward: source.forward.clone(),
        });
        self.last_id = id;
        self.active = Some(id);
        Some(id)
    }

    /// Insert a new unpinned folder tab before `before` (clamped after pinned tabs),
    /// preserving an optional custom title, and activate it.
    pub fn insert_before(
        &mut self,
        source: &SavedTab,
        before: Option<u64>,
        custom_title: Option<String>,
    ) -> Option<u64> {
        if self.tabs.len() >= TAB_LIMIT || source.page_kind != SavedPageKind::Directory {
            return None;
        }
        let point = source.point();
        validate_navigation(&point, &source.back, &source.forward).ok()?;
        let title = custom_title.filter(|t| validate_title(Some(t.as_str())).is_ok());
        let latest = self.tabs.iter().map(|tab| tab.id).max().unwrap_or_default();
        let id = self.last_id.max(latest).checked_add(1)?;
        let pinned_count = self.tabs.iter().take_while(|tab| tab.pinned).count();
        let insert_at = before
            .and_then(|target_id| self.tabs.iter().position(|tab| tab.id == target_id))
            .map(|idx| idx.max(pinned_count))
            .unwrap_or(self.tabs.len());
        self.tabs.insert(
            insert_at,
            SavedPaneFolderTab {
                id,
                pinned: false,
                custom_title: title,
                point,
                back: source.back.clone(),
                forward: source.forward.clone(),
            },
        );
        self.last_id = id;
        self.active = Some(id);
        Some(id)
    }

    pub fn select(&mut self, id: u64) -> bool {
        if self.active == Some(id) || self.tab(id).is_none() {
            return false;
        }
        self.active = Some(id);
        true
    }

    pub fn rename(&mut self, id: u64, title: Option<String>) -> bool {
        if validate_title(title.as_deref()).is_err() {return false;}
        let Some(tab)=self.tabs.iter_mut().find(|tab|tab.id==id && tab.custom_title!=title) else{return false;};
        tab.custom_title=title;
        true
    }

    pub fn reorder_indices(&self, id: u64, target: Option<u64>) -> Option<(usize, usize)> {
        let (from, to) = tab_move_indices(&self.tabs, id, target, |tab| tab.id)?;
        (self.tabs[from].pinned == self.tabs[to].pinned).then_some((from, to))
    }

    pub fn reorder(&mut self, id: u64, target: Option<u64>) -> bool {
        let Some((from, to)) = self.reorder_indices(id, target) else { return false; };
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        true
    }

    pub fn set_pinned(&mut self, id: u64, pinned: bool) -> bool {
        let Some(index) = self
            .tabs
            .iter()
            .position(|tab| tab.id == id && tab.pinned != pinned)
        else {
            return false;
        };
        let mut tab = self.tabs.remove(index);
        tab.pinned = pinned;
        let boundary = self.tabs.iter().take_while(|tab| tab.pinned).count();
        self.tabs.insert(boundary, tab);
        true
    }

    pub fn close(&mut self, id: u64) -> bool {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id && !tab.pinned) else {
            return false;
        };
        self.tabs.remove(index);
        self.last_id = self.last_id.max(id);
        if self.active == Some(id) {
            self.active = self
                .tabs
                .get(index)
                .or_else(|| self.tabs.last())
                .map(|tab| tab.id);
        }
        true
    }

    pub fn refresh_active(&mut self, source: &SavedTab) -> bool {
        if source.page_kind != SavedPageKind::Directory {
            return false;
        }
        let Some(tab) = self.tabs.iter_mut().find(|tab| Some(tab.id) == self.active) else {
            return false;
        };
        let point = source.point();
        if (tab.point == point && tab.back == source.back && tab.forward == source.forward)
            || validate_navigation(&point, &source.back, &source.forward).is_err()
        {
            return false;
        }
        tab.point = point;
        tab.back.clone_from(&source.back);
        tab.forward.clone_from(&source.forward);
        true
    }

    fn validate(&self) -> Result<(), String> {
        // A newly split pane can be showing a directory alongside a full slot
        // of pinned tabs. Its current directory has no secondary tab yet.
        if self.tabs.len() > TAB_LIMIT
            || self.active.is_some_and(|id| self.tab(id).is_none())
            || self
                .tabs
                .windows(2)
                .any(|pair| !pair[0].pinned && pair[1].pinned)
        {
            return Err(
                "Saved pane folder tab count, active tab or pinned order is invalid".into(),
            );
        }

        let mut ids = HashSet::with_capacity(self.tabs.len());
        for tab in &self.tabs {
            if tab.id == 0 || !ids.insert(tab.id) {
                return Err("Saved pane folder tab identities must be unique and non-zero".into());
            }
            validate_title(tab.custom_title.as_deref())?;
            validate_navigation(&tab.point, &tab.back, &tab.forward)?;
        }
        Ok(())
    }
}

fn validate_navigation(
    point: &NavigationPoint,
    back: &[NavigationPoint],
    forward: &[NavigationPoint],
) -> Result<(), String> {
    if back.len() > HISTORY_LIMIT || forward.len() > HISTORY_LIMIT {
        return Err("Saved pane folder tab navigation history exceeds its limit".into());
    }
    for cursor in std::iter::once(point).chain(back).chain(forward) {
        validate_point(cursor)?;
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedPaneFolderTabs {
    pub slots: [SavedPaneFolderSlot; 4],
    /// Maps physical panes to fixed logical slots, including parked slots.
    #[serde(
        default = "default_pane_order",
        skip_serializing_if = "is_default_pane_order"
    )]
    pub physical_slots: [usize; 4],
}

impl Default for SavedPaneFolderTabs {
    fn default() -> Self {
        Self {
            slots: std::array::from_fn(|_| SavedPaneFolderSlot::default()),
            physical_slots: DEFAULT_PANE_ORDER,
        }
    }
}

impl SavedPaneFolderTabs {
    pub fn is_empty(&self) -> bool {
        self.physical_slots == DEFAULT_PANE_ORDER
            && self.slots.iter().all(|slot| !slot.was_initialized())
    }

    pub(super) fn validate(&self) -> Result<(), String> {
        let mut seen = [false; 4];
        for slot in self.physical_slots {
            if slot >= self.slots.len() || std::mem::replace(&mut seen[slot], true) {
                return Err("Saved pane folder slot mapping is invalid".into());
            }
        }
        for slot in &self.slots {
            slot.validate()?;
        }
        Ok(())
    }

    pub(super) fn points(&self) -> impl Iterator<Item = &NavigationPoint> {
        self.slots
            .iter()
            .flat_map(|slot| slot.tabs.iter())
            .flat_map(SavedPaneFolderTab::points)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Navigation, SavedPaneLayout, SavedPanes, SearchScope, ViewReference};

    fn folder(name: &str) -> SavedTab {
        SavedTab::from_point(NavigationPoint {
            directory: fm_contracts::SavedRoot {
                id: Some(fm_contracts::FileId {
                    volume: 1,
                    object: 2,
                }),
                path: std::env::temp_dir().join(name),
            },
            options: Default::default(),
            scope: SearchScope::Directory,
            depth: 1,
            recursive: Some(false),
            sleeping: false,
            view: None,
            unavailable: None,
        })
    }

    fn ids(slot: &SavedPaneFolderSlot) -> Vec<u64> {
        slot.tabs.iter().map(|tab| tab.id).collect()
    }

    #[test]
    fn pins_protect_close_and_preserve_order_when_new_tabs_append() {
        let mut slot = SavedPaneFolderSlot::default();
        let mut source = folder("pane-source");
        source.pinned = true;
        let one = slot.append(&source).unwrap();
        let two = slot.append(&source).unwrap();
        let three = slot.append(&source).unwrap();
        assert!(slot.set_pinned(two, true));
        assert!(slot.set_pinned(one, true));
        assert_eq!(slot.active, Some(three));
        assert_eq!(ids(&slot), vec![two, one, three]);

        let four = slot.append(&source).unwrap();
        assert!(!slot.tab(four).unwrap().pinned);
        assert!(!slot.close(one));
        assert!(slot.select(three));
        assert!(slot.close(three));
        assert_eq!(slot.active, Some(four));
        assert!(slot.close(four));
        assert_eq!(slot.active, Some(one));
        assert!(slot.set_pinned(two, false));
        assert_eq!(ids(&slot), vec![one, two]);

        let later = slot.append(&source).unwrap();
        assert!(later > four);
        assert!(slot.validate().is_ok());
    }

    #[test]
    fn drag_and_step_preserve_active_identity_and_keep_fixed_tabs_first() {
        let mut slot = SavedPaneFolderSlot::default();
        let first = slot.append(&folder("first")).unwrap();
        let second = slot.append(&folder("second")).unwrap();
        let third = slot.append(&folder("third")).unwrap();
        let fourth = slot.append(&folder("fourth")).unwrap();
        slot.set_pinned(first, true);
        slot.set_pinned(second, true);

        assert!(slot.reorder(first, Some(second)));
        assert!(slot.reorder(third, None));
        assert!(!slot.reorder(first, None));
        assert!(!slot.reorder(fourth, Some(second)));
        assert!(!slot.reorder(third, Some(99)));
        assert_eq!(ids(&slot), [second, first, fourth, third]);
        assert_eq!(slot.active, Some(fourth));
        assert!(slot.validate().is_ok());
    }

    #[test]
    fn reordered_visible_pins_survive_serialization_and_preserve_unseen_pins() {
        let root = |name| SavedRoot { id: None, path: folder(name).directory.path };
        let a = root("order-a");
        let b = root("order-b");
        let hidden = root("other-workspace");
        let mut pins = PaneFolderPins::default();
        for pin in [&a, &hidden, &b] {
            pins.set(1, pin.clone(), true).unwrap();
        }
        pins.reorder_visible(1, [b.clone(), b.clone(), a.clone()]);
        let restored: PaneFolderPins = serde_json::from_value(serde_json::to_value(pins).unwrap()).unwrap();
        let paths: Vec<_> = restored.slot(1).iter().map(|pin| &pin.directory).collect();
        assert_eq!(paths, [&b, &hidden, &a]);
        assert!(restored.slot(0).is_empty());
    }

    #[test]
    fn refreshing_active_state_keeps_pins_and_restores_independent_history() {
        let mut slot = SavedPaneFolderSlot::default();
        let first = slot.append(&folder("first")).unwrap();
        let mut destination = folder("second");
        destination.back.push(folder("back").point());
        destination.forward.push(folder("forward").point());
        let second = slot.append(&destination).unwrap();
        assert!(slot.set_pinned(second, true));
        assert_eq!(slot.active_tab().unwrap().to_saved(), destination);
        let next = folder("next");
        assert!(slot.refresh_active(&next));
        assert!(!slot.refresh_active(&next));
        assert!(slot.active_tab().unwrap().pinned);
        assert_eq!(slot.active_tab().unwrap().to_saved(), next);
        assert!(slot.select(first));
        assert_eq!(slot.active_tab().unwrap().to_saved(), folder("first"));
    }

    #[test]
    fn parked_slot_state_and_history_views_survive_a_single_pane_round_trip() {
        let mut hidden = folder("hidden-fourth-pane");
        let active_key = "a".repeat(64);
        let history_key = "b".repeat(64);
        hidden.view = Some(ViewReference {
            key: Some(active_key.clone()),
            notice: None,
        });
        let mut older = folder("older-hidden-pane");
        older.view = Some(ViewReference {
            key: Some(history_key.clone()),
            notice: None,
        });
        hidden.back.push(older.point());

        let mut folder_tabs = SavedPaneFolderTabs::default();
        folder_tabs.physical_slots = [0, 2, 3, 1];
        let id = folder_tabs.slots[3].append(&hidden).unwrap();
        assert!(folder_tabs.slots[3].set_pinned(id, true));
        let mut owner = folder("primary-pane");
        owner.panes = Some(SavedPanes {
            layout: SavedPaneLayout::Single,
            ratios: [0.5, 0.5],
            active: 0,
            peers: vec![],
            order: DEFAULT_PANE_ORDER,
            peer_kinds: vec![],
            peer_tags: Default::default(),
            peer_titles: Default::default(),
            folder_tabs: Some(folder_tabs),
        });
        let navigation = Navigation {
            tabs: vec![owner],
            ..Default::default()
        };
        navigation.validate().unwrap();
        let bytes = serde_json::to_vec(&navigation).unwrap();
        let restored: Navigation = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(restored, navigation);
        assert_eq!(
            restored.referenced_views(),
            HashSet::from([active_key, history_key])
        );
    }

    #[test]
    fn workspace_pins_survive_replacing_the_saved_session_and_unpin_stays_removed() {
        let root = folder("fixed-second-pane");
        let mut old_tabs = SavedPaneFolderTabs::default();
        old_tabs.physical_slots.swap(1, 3);
        let id = old_tabs.slots[3].append(&root).unwrap();
        assert!(old_tabs.slots[3].set_pinned(id, true));
        old_tabs.slots[2].append(&folder("unfixed-folder")).unwrap();
        let mut owner = folder("old-window");
        owner.panes = Some(SavedPanes {
            layout: SavedPaneLayout::Single,
            ratios: [0.5, 0.5],
            active: 0,
            peers: vec![],
            order: DEFAULT_PANE_ORDER,
            peer_kinds: vec![],
            peer_tags: Default::default(),
            peer_titles: Default::default(),
            folder_tabs: Some(old_tabs),
        });
        let mut navigation = Navigation {
            tabs: vec![owner.clone()],
            ..Default::default()
        };
        navigation.preserve_legacy_pane_folder_pins();
        navigation.tabs = vec![folder("new-window")];
        let bytes = serde_json::to_vec(&navigation).unwrap();
        let mut loaded: Navigation = serde_json::from_slice(&bytes).unwrap();
        loaded.validate().unwrap();
        assert_eq!(loaded.pane_folder_pins().slot(3), &[PaneFolderPin { directory:root.directory.clone(), custom_title:None }]);
        assert!(loaded.pane_folder_pins().slot(1).is_empty());
        assert!(loaded.pane_folder_pins().slot(2).is_empty());

        loaded.pane_folder_pins.as_mut().unwrap().set(3, root.directory, false).unwrap();
        loaded.closed.push(crate::SavedClosedTab { tab: owner, closed_at_ms: None });
        loaded.preserve_legacy_pane_folder_pins();
        assert!(loaded.pane_folder_pins().slot(3).is_empty());
    }

    #[test]
    fn clearing_the_last_tab_stays_initialized_after_restore() {
        let mut model = SavedPaneFolderTabs::default();
        assert!(model.is_empty());
        assert!(!model.slots[0].was_initialized());

        let source = folder("closable-tab");
        let id = model.slots[0].append(&source).unwrap();
        assert!(model.slots[0].was_initialized());
        assert!(model.slots[0].close(id));
        assert!(model.slots[0].tabs.is_empty());
        assert_eq!(model.slots[0].active, None);
        assert!(!model.is_empty());

        let stored = serde_json::to_vec(&model).unwrap();
        let mut restored: SavedPaneFolderTabs = serde_json::from_slice(&stored).unwrap();
        assert!(restored.slots[0].was_initialized());
        assert!(restored.slots[0].append(&source).unwrap() > id);
    }

    #[test]
    fn custom_title_survives_restore_and_close_discards_it() {
        let source = folder("reading");
        let mut slot = SavedPaneFolderSlot::default();
        let first = slot.append(&source).unwrap();
        let second = slot.append(&source).unwrap();
        let title = pane_tab_title("  今年的阅读  ").unwrap();
        assert!(slot.rename(first, title.clone()));
        assert_eq!(slot.active, Some(second));
        assert!(slot.tab(second).unwrap().custom_title.is_none());
        let mut slot: SavedPaneFolderSlot = serde_json::from_value(
            serde_json::to_value(slot).unwrap()
        ).unwrap();
        assert_eq!(slot.tab(first).unwrap().custom_title, title);
        assert!(slot.select(first));
        assert_eq!(slot.active_tab().unwrap().to_saved(), source);
        assert!(slot.close(first));
        let reopened = slot.append(&source).unwrap();
        assert!(reopened > second);
        assert!(slot.tab(reopened).unwrap().custom_title.is_none());
    }

    #[test]
    fn legacy_pin_shape_reads_and_named_pins_round_trip() {
        let directory = folder("pinned-reading").directory;
        let legacy = serde_json::json!([[&directory], [], [], []]);
        let mut pins: PaneFolderPins = serde_json::from_value(legacy.clone()).unwrap();
        assert_eq!(serde_json::to_value(&pins).unwrap(), legacy);
        assert!(pins.slot(0)[0].custom_title.is_none());
        pins.rename(0, &directory, pane_tab_title("Reading").unwrap()).unwrap();
        let json = serde_json::to_value(&pins).unwrap();
        assert_eq!(json[0][0]["path"], legacy[0][0]["path"]);
        let mut pins: PaneFolderPins = serde_json::from_value(json).unwrap();
        assert_eq!(pins.slot(0)[0].custom_title.as_deref(), Some("Reading"));
        pins.set(0, directory.clone(), false).unwrap();
        pins.set(0, directory, true).unwrap();
        assert!(pins.slot(0)[0].custom_title.is_none());
        assert!(pane_tab_title("ab\ncd").is_err());
        assert!(pane_tab_title(&"书".repeat(TITLE_LIMIT + 1)).is_err());
        assert_eq!(pane_tab_title("  ").unwrap(), None);
    }

    #[test]
    fn corrupt_slot_identity_and_tab_budget_are_rejected() {
        let mut model = SavedPaneFolderTabs::default();
        model.physical_slots = [0, 1, 3, 3];
        assert!(model.validate().is_err());
        model.physical_slots = [0, 1, 2, 4];
        assert!(model.validate().is_err());
        model.physical_slots = DEFAULT_PANE_ORDER;

        let source = folder("bounded-tabs");
        for _ in 0..TAB_LIMIT {
            assert!(model.slots[0].append(&source).is_some());
        }
        assert!(model.slots[0].append(&source).is_none());
        model.validate().unwrap();
        model.slots[0].tabs[1].id = model.slots[0].tabs[0].id;
        assert!(model.validate().is_err());
    }

    #[test]
    fn insert_before_respects_pinned_boundary_and_preserves_custom_title() {
        let mut slot = SavedPaneFolderSlot::default();
        let p1 = slot.append(&folder("pinned-a")).unwrap();
        assert!(slot.set_pinned(p1, true));
        let u1 = slot.append(&folder("ordinary-a")).unwrap();
        let u2 = slot.append(&folder("ordinary-b")).unwrap();

        // Inserting before a pinned tab clamps after the pinned section.
        let inserted = slot
            .insert_before(&folder("moved-in"), Some(p1), Some("自定义名".into()))
            .unwrap();
        let order: Vec<u64> = slot.tabs.iter().map(|t| t.id).collect();
        assert_eq!(order, vec![p1, inserted, u1, u2]);
        assert_eq!(slot.active, Some(inserted));
        assert_eq!(slot.tab(inserted).unwrap().custom_title.as_deref(), Some("自定义名"));
        assert!(!slot.tab(inserted).unwrap().pinned);
        slot.validate().unwrap();

        // Inserting before an ordinary tab places it right before that tab.
        let before_u2 = slot.insert_before(&folder("before-b"), Some(u2), None).unwrap();
        let order2: Vec<u64> = slot.tabs.iter().map(|t| t.id).collect();
        assert_eq!(order2, vec![p1, inserted, u1, before_u2, u2]);
        slot.validate().unwrap();
    }
}
