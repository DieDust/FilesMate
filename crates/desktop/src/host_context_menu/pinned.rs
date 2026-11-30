//! Saved placement is presentation data. Native menu IDs belong to this selection only.
use crate::chrome_ui::model::{Item, Kind};
use fm_settings::context_menu::{ContextMenuPreferences, tree};
use std::collections::{BTreeMap, BTreeSet};

const FIRST: u64 = 8_080_000;

#[derive(Clone, Copy)]
pub(super) enum Request {
    Pin(u64),
    Full(u64),
}

#[derive(Clone, Copy)]
pub(super) enum Route {
    Prepare(Request),
    Expand(u64),
    Command(u64),
}

#[derive(Default)]
pub(super) struct Pinned {
    labels: BTreeMap<u64, String>,
    pub routes: BTreeMap<u64, Route>,
    pub requested: bool,
    pub pending: Option<Request>,
    pub settled: bool,
    pub warmed: BTreeSet<u32>,
}

pub(super) fn uncontended_preload(mut nodes: impl Iterator<Item = u32>) -> Option<u32> {
    let node = nodes.next()?;
    nodes.next().is_none().then_some(node)
}

#[cfg(test)]
#[test]
fn preload_leaves_competing_native_submenus_for_the_user_to_choose() {
    assert_eq!(uncontended_preload([7].into_iter()), Some(7));
    assert_eq!(uncontended_preload([7, 9].into_iter()), None);
    assert_eq!(uncontended_preload(std::iter::empty()), None);
}

impl Pinned {
    pub fn new(prefs: &ContextMenuPreferences) -> Self {
        let keys = prefs.effective_tree().ok().map(|tree| {
            tree.children(None).into_iter().filter_map(|node| {
                let tree::Kind::Command(key) = &node.kind else { return None; };
                let name = key.strip_prefix("shell:")?;
                prefs.visible(name).then(|| key.clone())
            }).collect::<BTreeSet<_>>()
        }).unwrap_or_default();
        Self {
            labels: keys.into_iter().enumerate().map(|(index, key)| (FIRST + index as u64, key)).collect(),
            ..Default::default()
        }
    }

    pub fn prefetch(&mut self) { self.requested |= !self.labels.is_empty(); }

    pub fn can_prepare(&self) -> bool {
        self.requested
    }

    pub fn project(&mut self, rows: &mut Vec<Item>, keys: &mut BTreeMap<u64, String>,
        lazy: &mut BTreeSet<u64>, ready: bool, failed: bool) {
        self.routes.clear();
        self.settled = ready || failed;
        for (&pin, key) in &self.labels {
            let (mut matches, rest): (Vec<_>, Vec<_>) = std::mem::take(rows).into_iter()
                .partition(|row| keys.get(&row.id) == Some(key));
            *rows = rest;
            let label = key.trim_start_matches("shell:").replace('&', "");
            let row = match matches.len() {
                0 if self.settled => Item::submenu(pin, label, vec![]).enabled(false)
                    .disabled_reason(Some(if failed {"暂时无法读取 Windows 扩展"}else{"此扩展不适用于当前选择"}.into())),
                0 => {
                    self.routes.insert(pin, Route::Prepare(Request::Pin(pin)));
                    lazy.insert(pin);
                    Item::submenu(pin, label, vec![Item::heading("正在读取 Windows 扩展…")])
                }
                1 => {
                    let mut item = matches.pop().unwrap();
                    let original = item.id;
                    if lazy.remove(&original) && item.enabled {
                        self.routes.insert(pin, Route::Expand(original));
                        lazy.insert(pin);
                    } else if item.enabled && item.kind == Kind::Command {
                        self.routes.insert(pin, Route::Command(original));
                    }
                    item.id = pin;
                    item
                }
                _ => Item::submenu(pin, label, matches),
            };
            keys.insert(pin, key.clone());
            rows.push(row);
        }
    }

    pub fn defer_full_menu(&mut self, row: &mut Item, lazy: &mut BTreeSet<u64>, selection: bool) {
        if !selection || self.can_prepare() || self.settled {
            return;
        }
        let id = row.id;
        row.enabled = true;
        row.disabled_reason = None;
        lazy.insert(id);
        self.routes.insert(id, Route::Prepare(Request::Full(id)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_settings::context_menu::{MenuLevel, Placement};

    #[test]
    fn pinned_vendor_stays_in_place_without_granting_old_dispatch() {
        let mut prefs = ContextMenuPreferences::default();
        prefs.remember(vec!["Test Extension".into()]);
        prefs.layout.push(Placement { key: "shell:Test Extension".into(), level: MenuLevel::Root });
        let mut state = Pinned::new(&prefs);
        assert!(!state.can_prepare());
        let mut rows = Vec::new();
        let mut keys = BTreeMap::new();
        let mut lazy = BTreeSet::new();
        state.project(&mut rows, &mut keys, &mut lazy, false, false);
        assert_eq!(rows.len(), 1);
        let id = rows[0].id;
        assert!(matches!(state.routes.get(&id), Some(Route::Prepare(Request::Pin(pin))) if *pin == id));
        assert!(lazy.contains(&id));
        state.prefetch();
        assert!(state.can_prepare());
        let live_id = 7_970_013;
        rows = vec![Item::submenu(live_id, "Test Extension", vec![Item::heading("Read")])];
        keys.insert(live_id, "shell:Test Extension".into());
        lazy = BTreeSet::from([live_id]);
        state.project(&mut rows, &mut keys, &mut lazy, true, false);
        assert_eq!(rows[0].id, id);
        assert!(matches!(state.routes.get(&id), Some(Route::Expand(current)) if *current == live_id));
        assert_eq!(lazy, BTreeSet::from([id]));
        rows.clear();
        lazy.clear();
        state.project(&mut rows, &mut keys, &mut lazy, true, false);
        assert_eq!(rows[0].id, id);
        assert!(!rows[0].enabled && !state.routes.contains_key(&id));
    }
}
