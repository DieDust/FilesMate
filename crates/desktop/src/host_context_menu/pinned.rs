//! Saved placement is presentation data. Native menu IDs belong to this selection only.
use crate::chrome_ui::model::{Item, Kind};
use fm_settings::context_menu::{ContextMenuPreferences, tree};
use std::{collections::{BTreeMap, BTreeSet}, rc::Rc};

const FIRST: u64 = 8_080_000;
const LOADING: u64 = 7_990_001;

pub(super) fn is_pin(id: u64) -> bool {
    (FIRST..FIRST + tree::MAX_NODES as u64).contains(&id)
}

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
    // Unlike a dispatch route, an artwork identity can belong to a disabled row.
    pub(super) artwork: BTreeMap<u64, u64>,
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

    pub fn project(&mut self, rows: &mut Vec<Item>, keys: &mut BTreeMap<u64, String>,
        registrations: Option<&BTreeMap<String, String>>) {
        self.routes.clear();
        self.artwork.clear();
        if rows.is_empty() {
            return;
        }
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
                }
            }
            let row = match matches.len() {
                0 => continue,
                1 => {
                    let mut item = matches.pop().unwrap();
                    let original = item.id;
                    self.artwork.insert(pin, original);
                    if item.enabled && matches!(item.kind, Kind::Submenu(_)) {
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
    fn a_disabled_pin_has_artwork_without_a_route_and_never_reuses_a_stale_icon() {
        let mut state = Pinned::from_labels(Rc::new(BTreeMap::from([(FIRST, "shell:Vendor".into())])));
        let mut keys = BTreeMap::from([(7_970_002, "shell:Vendor".into()), (7_970_007, "shell:Vendor".into())]);
        let disabled = Item::command(7_970_002, "Vendor").enabled(false);
        state.project(&mut vec![disabled.clone()], &mut keys, None);
        assert_eq!(state.artwork.get(&FIRST), Some(&disabled.id));
        assert!(state.routes.is_empty());
        let mut rows = vec![disabled, Item::command(7_970_007, "Vendor")];
        state.project(&mut rows, &mut keys, None);
        assert!(matches!(&rows[0].kind, Kind::Submenu(children) if children.len() == 2));
        assert!(state.routes.is_empty() && state.artwork.is_empty());
        state.project(&mut vec![Item::command(7_970_007, "Vendor")], &mut keys, None);
        assert_eq!(state.artwork.get(&FIRST), Some(&7_970_007));
        state.project(&mut Vec::new(), &mut keys, None);
        assert!(state.artwork.is_empty() && state.routes.is_empty());
    }

    #[test]
    fn a_saved_default_position_does_not_invent_an_applicable_command() {
        let mut state = Pinned::from_labels(Rc::new(BTreeMap::from([(FIRST, "shell:Example".into())])));
        let mut rows = vec![Item::command(7_970_001, "Another command")];
        let mut keys = BTreeMap::from([(7_970_001, "shell:Another command".into())]);
        state.project(&mut rows, &mut keys, None);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, 7_970_001);
        assert!(!keys.contains_key(&FIRST));
        assert!(state.routes.is_empty());
    }

    #[test]
    fn a_renamed_edit_verb_reuses_the_position_without_replacing_it_with_annotation() {
        let mut state = Pinned::from_labels(Rc::new(BTreeMap::from([
            (FIRST, "shell:使用 Snow Shot 编辑".into()),
        ])));
        let annotation = Item::command(7_970_007, "Annotate");
        let edit = Item::command(7_970_008, "Edit image");
        let bindings = BTreeMap::from([
            ("Annotate".into(), "SnowShot.File.pin_to_screen_and_annotate".into()),
            ("Edit image".into(), "SnowShot.File.edit_images".into()),
        ]);
        let mut keys = BTreeMap::from([
            (annotation.id, "shell:Annotate".into()),
            (edit.id, "shell:Edit image".into()),
        ]);
        let mut rows = vec![annotation.clone()];
        state.project(&mut rows, &mut keys, Some(&bindings));
        assert_eq!(rows, vec![annotation.clone()]);
        assert!(state.routes.is_empty());

        rows.push(edit);
        state.project(&mut rows, &mut keys, Some(&bindings));
        assert_eq!(rows[0], annotation);
        assert_eq!(rows[1].id, FIRST);
        assert!(matches!(state.routes.get(&FIRST), Some(Route::Command(7_970_008))));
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
        state.project(&mut rows, &mut keys, None);
        assert!(rows.is_empty() && state.routes.is_empty());
        let live_id = 7_970_013;
        rows = vec![Item::submenu(live_id, "Test Extension", vec![loading_heading()])];
        keys.insert(live_id, "shell:Test Extension".into());
        state.project(&mut rows, &mut keys, None);
        assert_eq!(rows[0].id, FIRST);
        assert!(awaits_extension(&rows[0]));
        assert!(matches!(state.routes.get(&FIRST), Some(Route::Expand(current)) if *current == live_id));
        rows.clear();
        state.project(&mut rows, &mut keys, None);
        assert!(rows.is_empty() && state.routes.is_empty());
    }

}
