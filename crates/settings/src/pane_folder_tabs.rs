use super::{
    DEFAULT_PANE_ORDER, HISTORY_LIMIT, NavigationPoint, SavedPageKind, SavedTab, TAB_LIMIT,
    default_pane_order, is_default_pane_order, validate_point,
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedPaneFolderTab {
    pub id: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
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
            point,
            back: source.back.clone(),
            forward: source.forward.clone(),
        });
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
        if self.tabs.len() > TAB_LIMIT
            || self.tabs.is_empty() != self.active.is_none()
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
}
