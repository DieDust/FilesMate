//! Saved placement is presentation data. Native menu IDs belong to this selection only.
use crate::chrome_ui::model::{Item, Kind};
use fm_settings::context_menu::{ContextMenuPreferences, tree};
use std::{collections::{BTreeMap, BTreeSet}, rc::Rc};

const FIRST: u64 = 8_080_000;
const LOADING: u64 = 7_990_001;

pub(super) fn loading_heading() -> Item {
    let mut heading = Item::heading(fm_settings::localization::tr("context.compact.extensions_loading"));
    heading.id = LOADING;
    heading
}

pub(super) fn awaits_extension(item: &Item) -> bool {
    matches!(&item.kind, Kind::Submenu(children) if
        children.iter().any(|child| child.id == LOADING && child.kind == Kind::Heading))
}

fn former_snow_shot_key(key: &str) -> bool {
    matches!(key,
        "shell:使用 Snow Shot 编辑" | "shell:使用 Snow Shot 編輯" | "shell:Edit with Snow Shot")
}

fn snow_shot_action(verb: &str) -> Option<&str> {
    let (prefix, action) = verb.split_once(".File.")?;
    (prefix.eq_ignore_ascii_case("SnowShot") || prefix.eq_ignore_ascii_case("SnowShotMini"))
        .then_some(action)
}

#[derive(Clone, Copy)]
pub(super) enum Route {
    Expand(u64),
    Command(u64),
}

#[derive(Default)]
pub(super) struct Pinned {
    labels: Rc<BTreeMap<u64, String>>,
    pub routes: BTreeMap<u64, Route>,
    pub requested: bool,
    pub settled: bool,
}

pub(super) fn label_map(prefs: &ContextMenuPreferences, tree: Option<&tree::MenuTree>) -> Rc<BTreeMap<u64, String>> {
    let keys = tree.map(|tree| {
        tree.children(None).into_iter().filter_map(|node| {
            let tree::Kind::Command(key) = &node.kind else { return None; };
            let name = key.strip_prefix("shell:")?;
            prefs.visible(name).then(|| key.clone())
        }).collect::<BTreeSet<_>>()
    }).unwrap_or_default();
    Rc::new(keys.into_iter().enumerate().map(|(index, key)| (FIRST + index as u64, key)).collect())
}

impl Pinned {
    pub(super) fn from_labels(labels: Rc<BTreeMap<u64, String>>) -> Self {
        Self { labels, ..Default::default() }
    }

    #[cfg(test)]
    pub fn new(prefs: &ContextMenuPreferences) -> Self {
        Self::from_labels(label_map(prefs, prefs.effective_tree().as_ref().ok()))
    }

    pub(super) fn contains(&self, id: u64) -> bool {
        self.labels.contains_key(&id)
    }

    pub(super) fn restore_open_pin(&mut self, previous: &Self, open_pin: Option<u64>) {
        self.requested = open_pin.is_some_and(|id|
            self.labels.get(&id).is_some_and(|key| previous.labels.get(&id) == Some(key)));
    }

    pub fn project(&mut self, rows: &mut Vec<Item>, keys: &mut BTreeMap<u64, String>,
        registrations: Option<&BTreeMap<String, String>>,
        ready: bool, failure: Option<&str>, open_pin: Option<u64>) {
        self.routes.clear();
        self.settled = ready || failure.is_some();
        for (&pin, key) in self.labels.iter() {
            let (mut matches, rest): (Vec<_>, Vec<_>) = std::mem::take(rows).into_iter()
                .partition(|row| keys.get(&row.id) == Some(key));
            *rows = rest;
            let label = key.trim_start_matches("shell:").replace('&', "");
            if matches.is_empty() && former_snow_shot_key(key) {
                let action = |row: &Item| {
                    let caption = keys.get(&row.id)?.strip_prefix("shell:")?;
                    let binding = registrations?.get(caption)?.as_str();
                    snow_shot_action(binding).filter(|_| row.enabled && row.kind == Kind::Command)
                };
                // A renamed registered edit verb keeps the saved root placement.
                let edits = rows.iter().filter(|row| action(row) == Some("edit_images")).count();
                if edits == 1 {
                    if let Some(index) = rows.iter().position(|row| action(row) == Some("edit_images")) {
                        matches.push(rows.remove(index));
                    }
                } else if edits == 0 {
                    // Snow Shot may expose annotations as its only editing action.
                    // Show that command using its own caption and explicit selection.
                    let available = rows.iter()
                        .filter(|row| action(row) == Some("pin_to_screen_and_annotate"))
                        .cloned().collect::<Vec<_>>();
                    if !available.is_empty() {
                        keys.insert(pin, key.clone());
                        rows.push(Item::submenu(pin, "Snow Shot", available));
                        continue;
                    }
                }
            }
            let row = match matches.len() {
                0 if self.settled => {
                    let reason = failure.unwrap_or_else(|| fm_settings::localization::tr(
                        "context.compact.extension_not_applicable"));
                    if open_pin == Some(pin) {
                        Item::submenu(pin, label, vec![Item::heading(reason)])
                    } else {
                        Item::submenu(pin, label, vec![]).enabled(false).disabled_reason(Some(reason.into()))
                    }
                }
                0 => Item::submenu(pin, label, vec![loading_heading()]),
                1 => {
                    let mut item = matches.pop().unwrap();
                    let original = item.id;
                    if !item.enabled && open_pin == Some(pin) && matches!(item.kind, Kind::Submenu(_)) {
                        let reason = item.disabled_reason.as_deref().unwrap_or_else(||
                            fm_settings::localization::tr("context.compact.extension_not_applicable"));
                        item.kind = Kind::Submenu(vec![Item::heading(reason)]);
                        item.enabled = true;
                    } else if item.enabled && matches!(item.kind, Kind::Submenu(_)) {
                        self.routes.insert(pin, Route::Expand(original));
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

}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_settings::context_menu::{MenuLevel, Placement};

    #[test]
    fn refresh_resumes_a_visible_pin_after_its_first_request_was_consumed() {
        let labels = Rc::new(BTreeMap::from([(FIRST, "shell:Example".into())]));
        let mut previous = Pinned::from_labels(labels.clone());
        previous.settled = true;
        previous.routes.insert(FIRST, Route::Expand(7_970_005));
        let mut fresh = Pinned::from_labels(labels.clone());
        fresh.restore_open_pin(&previous, Some(FIRST));
        assert!(fresh.requested);
        assert!(fresh.routes.is_empty());
        let mut remapped = Pinned::from_labels(Rc::new(BTreeMap::from([(FIRST, "shell:Other".into())])));
        remapped.restore_open_pin(&previous, Some(FIRST));
        assert!(!remapped.requested);
        let mut fresh = Pinned::from_labels(labels);
        fresh.restore_open_pin(&previous, None);
        assert!(!fresh.requested);
    }

    #[test]
    fn a_terminal_reply_keeps_an_open_pin_browsable_without_native_commands() {
        for (ready, failure) in [(true, None), (false, Some("Extension timed out"))] {
            let mut state = Pinned::from_labels(Rc::new(BTreeMap::from([(FIRST, "shell:Example".into())])));
            let mut rows = Vec::new();
            state.project(&mut rows, &mut BTreeMap::new(), None,
                ready, failure, Some(FIRST));
            assert!(rows[0].focusable());
            let Kind::Submenu(children) = &rows[0].kind else { panic!("Expected a status submenu"); };
            assert_eq!(children.len(), 1);
            assert_eq!(children[0].kind, Kind::Heading);
            assert!(!awaits_extension(&rows[0]) && state.routes.is_empty());
        }
    }

    #[test]
    fn pinned_vendor_stays_in_place_without_granting_old_dispatch() {
        let mut prefs = ContextMenuPreferences::default();
        prefs.remember(vec!["Test Extension".into()]);
        prefs.layout.push(Placement { key: "shell:Test Extension".into(), level: MenuLevel::Root });
        let mut state = Pinned::new(&prefs);
        assert!(!state.requested);
        let mut rows = Vec::new();
        let mut keys = BTreeMap::new();
        state.project(&mut rows, &mut keys, None, false, None, None);
        assert_eq!(rows.len(), 1);
        let id = rows[0].id;
        assert!(awaits_extension(&rows[0]));
        assert!(!state.routes.contains_key(&id));
        let live_id = 7_970_013;
        rows = vec![Item::submenu(live_id, "Test Extension", vec![loading_heading()])];
        keys.insert(live_id, "shell:Test Extension".into());
        state.project(&mut rows, &mut keys, None, true, None, None);
        assert_eq!(rows[0].id, id);
        assert!(awaits_extension(&rows[0]));
        assert!(matches!(state.routes.get(&id), Some(Route::Expand(current)) if *current == live_id));
        rows.clear();
        state.project(&mut rows, &mut keys, None, true, None, None);
        assert_eq!(rows[0].id, id);
        assert!(!rows[0].enabled && !state.routes.contains_key(&id));
    }
}
