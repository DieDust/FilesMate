//! Width-based overflow and per-command presentation. Commands retain their existing keys.
use serde::{Deserialize, Serialize};

pub const ITEM_KEYS: [&str; 27] = [
    "toolbar-new-folder",
    "toolbar-cut",
    "toolbar-copy",
    "toolbar-paste",
    "toolbar-rename",
    "toolbar-recycle",
    "refresh",
    "up",
    "copy",
    "move",
    "search-window",
    "settings",
    "theme",
    "sort-menu",
    "view-menu",
    "show-hidden-files",
    "preview-pane",
    "menu",
    "pin-current",
    "collection",
    "filter-menu",
    "folder-size-menu",
    "new-file-window",
    "split-workspace",
    "back",
    "forward",
    "alphabet-locator",
];
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Item {
    pub key: String,
    pub visible: bool,
    pub show_text: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hide_icon: bool,
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<u8>,
}
impl Default for Item {
    fn default() -> Self {
        Self {
            key: String::new(),
            visible: true,
            show_text: false,
            hide_icon: false,
            label: None,
            group: None,
        }
    }
}
impl Item {
    pub fn resolved_label<'a>(&'a self,default:&'a str)->&'a str {self.display_text(default)}
    pub fn accessible_label<'a>(&'a self,default:&'a str)->&'a str {self.accessible_text(default)}

    /// None uses the current locale's default; Some("") is explicitly icon-only.
    pub fn display_text<'a>(&'a self,default:&'a str)->&'a str {self.label.as_deref().unwrap_or(default)}
    pub fn accessible_text<'a>(&'a self,default:&'a str)->&'a str {
        let text=self.display_text(default);if text.is_empty(){default}else{text}
    }
    pub fn icon_visible(&self) -> bool { !self.hide_icon || !self.text_visible() }
    pub fn text_visible(&self)->bool {self.show_text && self.label.as_deref()!=Some("")}
    pub fn set_icon_visible(&mut self, show: bool) {
        self.hide_icon = !show;
        if !show && !self.text_visible() {
            if self.label.as_deref() == Some("") { self.label = None; }
            self.show_text = true;
        }
    }
    pub fn set_text_visible(&mut self, show: bool) {
        if show && self.label.as_deref() == Some("") { self.label = None; }
        self.show_text = show;
        if !show { self.hide_icon = false; }
    }
    pub fn rename(&mut self,text:&str) {self.label=Some(text.trim().to_owned());self.show_text=!text.trim().is_empty();}
    pub fn restore_label(&mut self) {self.label=None;self.show_text=default_show_text(&self.key);}

    pub fn validate(&self) -> Result<(), String> {
        if !ITEM_KEYS.contains(&self.key.as_str()) {
            return Err("Unknown toolbar command key".into());
        }
        if self.group.is_some_and(|group| usize::from(group) >= EDIT_GROUPS.len() || edit_group(&self.key).is_none()) {
            return Err("Invalid toolbar item group".into());
        }
        if self.label.as_ref().is_some_and(|label| {
            (!label.is_empty() && label.trim().is_empty())
                || label.chars().count() > 64
                || label.chars().any(char::is_control)
        }) {
            return Err("Toolbar label must be empty or contain at most 64 visible characters".into());
        }
        Ok(())
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Plan {
    pub primary: Vec<String>,
    pub overflow: Vec<String>,
}
#[derive(Clone, Copy, Debug)]
pub struct Measured<'a> {
    pub key: &'a str,
    pub width: f32,
}
/// Only missing preferences use these defaults; saved visibility always wins.
pub fn default_visible(key: &str) -> bool {
    key != "new-file-window"
}
/// The two existing toolbar groups retain their production placement.
pub fn default_show_text(key:&str)->bool {matches!(key,
    "toolbar-new-folder"|"sort-menu"|"collection"|"view-menu"|"filter-menu")}
pub const EDIT_GROUPS: [&[&str];2] = [
    &["toolbar-new-folder","toolbar-cut","toolbar-copy","toolbar-paste","toolbar-rename","toolbar-recycle","copy","move","search-window","theme","folder-size-menu","show-hidden-files"],
    &["filter-menu","sort-menu","alphabet-locator","collection","view-menu","new-file-window","split-workspace","preview-pane"],
];
pub fn edit_group(key:&str)->Option<usize> { EDIT_GROUPS.iter().position(|group|group.contains(&key)) }
impl super::Toolbar {
    pub fn stored_keys(&self, primary: bool) -> Vec<&'static str> {
        let mut keys: Vec<_> = EDIT_GROUPS.iter().flat_map(|group| group.iter().copied())
            .filter(|key| self.is_stored(key, primary)).collect();
        keys.sort_by_key(|key| self.stored_order.iter().position(|saved| saved == key).unwrap_or(usize::MAX));
        keys
    }

    pub fn is_stored(&self, key: &str, primary: bool) -> bool {
        !self.item(key).visible || self.hidden.iter().any(|action| action.key(false) == key)
            || (primary && self.item("menu").visible && matches!(key, "copy" | "move" | "search-window" | "theme")
                && !self.items.iter().any(|item| item.key == key))
    }

    pub fn move_stored(&mut self, key: &'static str, before: Option<&str>, primary: bool) {
        let mut keys = self.stored_keys(primary);
        let Some(source) = keys.iter().position(|item| *item == key) else { return; };
        if before == Some(key) { return; }
        keys.remove(source);
        let target = before.and_then(|target| keys.iter().position(|item| *item == target)).unwrap_or(keys.len());
        keys.insert(target, key);
        self.stored_order = keys.into_iter().map(str::to_owned).collect();
    }

    pub fn group_for(&self, key: &str) -> Option<usize> {
        self.items.iter().find(|item| item.key == key).and_then(|item| item.group.map(usize::from))
            .or_else(|| edit_group(key))
    }

    pub fn edit_keys(&self,group:usize)->Vec<&'static str> {
        let defaults = EDIT_GROUPS[0];
        let mut keys = defaults[..6].to_vec();
        keys.extend(self.order.iter().map(|action|action.key(false)).filter(|key|defaults.contains(key)));
        keys.extend(["folder-size-menu", "show-hidden-files"]);
        keys.extend(EDIT_GROUPS[1]);
        keys.retain(|key| self.group_for(key) == Some(group));
        keys.sort_by_key(|key|self.item_order.iter().position(|saved|saved==key).unwrap_or(usize::MAX));
        keys
    }
    /// Move before a member of the same group; None appends. Invalid cross-group drops are ignored.
    pub fn move_item(&mut self,key:&str,before:Option<&str>) {
        let Some(group)=self.group_for(key) else {return;};
        if before==Some(key) || before.is_some_and(|target|self.group_for(target)!=Some(group)){return;}
        let mut keys=self.edit_keys(group);
        let Some(position)=keys.iter().position(|candidate|*candidate==key) else {return;};
        let source=keys.remove(position);
        let at=before.and_then(|target|keys.iter().position(|key|*key==target)).unwrap_or(keys.len());
        keys.insert(at,source);
        self.item_order = self.item_order.iter().filter(|key| self.group_for(key)!=Some(group)).cloned().collect();
        self.item_order.extend(keys.into_iter().map(str::to_owned));
    }
    pub fn order_keys(&self,keys:&mut [&'static str]) {
        for group in 0..EDIT_GROUPS.len() {
            let ordered=self.edit_keys(group);let mut members=keys.iter().copied().filter(|key|self.group_for(key)==Some(group)).collect::<Vec<_>>();
            members.sort_by_key(|key|ordered.iter().position(|candidate|candidate==key).unwrap());
            let mut members=members.into_iter();
            for key in keys.iter_mut().filter(|key|self.group_for(key)==Some(group)) {*key=members.next().unwrap();}
        }
    }
    pub fn item(&self, key: &str) -> Item {
        self.items
            .iter()
            .find(|item| item.key == key)
            .cloned()
            .unwrap_or_else(|| Item {
                key: key.to_owned(),
                visible: default_visible(key),
                ..Default::default()
            })
    }
    pub fn set_item(&mut self, item: Item) -> Result<(), String> {
        item.validate()?;
        if let Some(old) = self.items.iter_mut().find(|old| old.key == item.key) {
            *old = item;
        } else {
            self.items.push(item);
        }
        Ok(())
    }
    /// Legacy hidden actions keep their menu-only contract. Explicit visible=false hides everywhere.
    pub fn plan(
        &self,
        measured: &[Measured<'_>],
        available: f32,
        more_width: f32,
        gap: f32,
    ) -> Result<Plan, String> {
        self.validate()?;
        if !available.is_finite()
            || available < 0.
            || !more_width.is_finite()
            || more_width < 0.
            || !gap.is_finite()
            || gap < 0.
        {
            return Err("Invalid toolbar width measurement".into());
        }
        let mut primary = Vec::new();
        let mut overflow = Vec::new();
        for (i, value) in measured.iter().enumerate() {
            if !ITEM_KEYS.contains(&value.key)
                || !value.width.is_finite()
                || value.width < 0.
                || measured[..i].iter().any(|old| old.key == value.key)
            {
                return Err("Invalid or duplicate measured toolbar command".into());
            }
            if !self.item(value.key).visible {
                continue;
            }
            let menu_only = self
                .hidden
                .iter()
                .any(|action| action.key(false) == value.key);
            if menu_only {
                overflow.push(value.key.to_owned());
            } else {
                primary.push(*value);
            }
        }
        let total = |values: &[Measured<'_>]| {
            values.iter().map(|v| v.width as f64).sum::<f64>()
                + gap as f64 * values.len().saturating_sub(1) as f64
        };
        if !overflow.is_empty() || total(&primary) > available as f64 {
            let mut retained = primary.len();
            while retained > 0
                && total(&primary[..retained]) + more_width as f64 + gap as f64 > available as f64
            {
                retained -= 1;
            }
            overflow.extend(primary.drain(retained..).map(|v| v.key.to_owned()));
            overflow.sort_by_key(|key| measured.iter().position(|m| m.key == key).unwrap());
        }
        Ok(Plan {
            primary: primary.into_iter().map(|v| v.key.to_owned()).collect(),
            overflow,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quiet_defaults_keep_saved_visibility_labels_and_order() {
        let mut toolbar: crate::Toolbar = serde_json::from_str("{}").unwrap();
        let keys = ["view-menu", "new-file-window", "split-workspace", "preview-pane"];
        let measured = keys.map(|key| Measured { key, width: 30. });
        let default_plan = toolbar.plan(&measured, 200., 30., 2.).unwrap();
        assert_eq!(default_plan.primary, ["view-menu", "split-workspace", "preview-pane"]);
        assert!(default_plan.overflow.is_empty());
        for key in &keys[1..] {
            assert!(toolbar.edit_keys(1).contains(key));
            let mut item = toolbar.item(key);
            assert_eq!(item.visible, *key != "new-file-window");
            item.visible = true;
            toolbar.set_item(item).unwrap();
        }
        assert_eq!(toolbar.plan(&measured, 200., 30., 2.).unwrap().primary, keys);
        let saved: crate::Toolbar = serde_json::from_str(r#"{
            "items":[
                {"key":"new-file-window","visible":true,"show_text":true,"label":"My window"},
                {"key":"split-workspace","visible":false},
                {"key":"preview-pane","visible":true}
            ],
            "item_order":["preview-pane","new-file-window","split-workspace"]
        }"#).unwrap();
        let restored: crate::Toolbar = serde_json::from_slice(&serde_json::to_vec(&saved).unwrap()).unwrap();
        assert_eq!(restored, saved);
        assert_eq!(restored.item("new-file-window").label.as_deref(), Some("My window"));
        assert!(restored.item("new-file-window").text_visible());
        let mut ordered = keys;
        restored.order_keys(&mut ordered);
        let ordered_measured = ordered.map(|key| Measured { key, width: 30. });
        assert_eq!(restored.plan(&ordered_measured, 200., 30., 2.).unwrap().primary,
            ["preview-pane", "new-file-window", "view-menu"]);
    }
    #[test]
    fn default_custom_and_empty_labels_are_distinct_and_roundtrip() {
        let mut item=Item {key:"filter-menu".into(),show_text:true,..Default::default()};
        assert_eq!(item.display_text("Filter"),"Filter");assert_eq!(item.display_text("筛选"),"筛选");
        item.rename("My filter");assert_eq!(item.display_text("筛选"),"My filter");assert!(item.text_visible());
        item.rename("");item.validate().unwrap();assert_eq!(item.label.as_deref(),Some(""));assert!(!item.text_visible());
        assert_eq!(item.accessible_text("Filter"),"Filter");
        let saved:Item=serde_json::from_slice(&serde_json::to_vec(&item).unwrap()).unwrap();assert_eq!(saved,item);
        item.restore_label();assert!(item.label.is_none() && item.text_visible());assert_eq!(item.display_text("筛选"),"筛选");
        for key in ["filter-menu","folder-size-menu","new-file-window","split-workspace","back","forward"] {assert!(ITEM_KEYS.contains(&key));}
    }
    #[test]
    fn drag_order_roundtrips_and_preserves_group_and_overflow_identity() {
        let mut toolbar=crate::Toolbar::default();
        let defaults=toolbar.edit_keys(0);assert!(toolbar.item_order.is_empty());
        toolbar.move_item("toolbar-copy",Some("toolbar-new-folder"));
        assert_eq!(toolbar.edit_keys(0)[0],"toolbar-copy");
        toolbar.move_item("view-menu",Some("filter-menu"));
        assert_eq!(toolbar.edit_keys(1)[0],"view-menu");
        let saved=toolbar.clone();toolbar.move_item("toolbar-copy",Some("view-menu"));assert_eq!(toolbar,saved);
        let restored:crate::Toolbar=serde_json::from_slice(&serde_json::to_vec(&toolbar).unwrap()).unwrap();
        assert_eq!(restored,toolbar);restored.validate().unwrap();
        let mut keys=vec!["toolbar-new-folder","toolbar-cut","toolbar-copy","sort-menu","collection","view-menu"];
        restored.order_keys(&mut keys);assert_eq!(keys,vec!["toolbar-copy","toolbar-new-folder","toolbar-cut","view-menu","sort-menu","collection"]);
        let measured=keys.iter().map(|key|Measured{key,width:30.}).collect::<Vec<_>>();
        let plan=restored.plan(&measured,90.,0.,0.).unwrap();assert_eq!(plan.primary,keys[..3]);assert_eq!(plan.overflow,keys[3..]);
        toolbar.move_item("toolbar-copy",Some("toolbar-paste"));assert_eq!(toolbar.edit_keys(0),defaults);
        toolbar.item_order.push("toolbar-copy".into());assert!(toolbar.validate().is_err());
        let legacy:crate::Toolbar=serde_json::from_str("{}").unwrap();assert!(legacy.item_order.is_empty());assert_eq!(legacy.edit_keys(0),defaults);
    }
    #[test]
    fn overflow_uses_measured_widths_and_preserves_command_identity() {
        let mut toolbar = crate::Toolbar::default();
        let measured = [
            Measured {
                key: "toolbar-copy",
                width: 30.,
            },
            Measured {
                key: "copy",
                width: 90.,
            },
            Measured {
                key: "theme",
                width: 30.,
            },
        ];
        let full = toolbar.plan(&measured, 160., 30., 5.).unwrap();
        assert_eq!(full.primary.len(), 3);
        assert!(full.overflow.is_empty());
        let narrow = toolbar.plan(&measured, 100., 30., 5.).unwrap();
        assert_eq!(narrow.primary, vec!["toolbar-copy"]);
        assert_eq!(narrow.overflow, vec!["copy", "theme"]);
        toolbar
            .set_item(Item {
                key: "copy".into(),
                visible: false,
                ..Default::default()
            })
            .unwrap();
        let hidden = toolbar.plan(&measured, 100., 30., 5.).unwrap();
        assert_eq!(hidden.primary, vec!["toolbar-copy", "theme"]);
        assert!(hidden.overflow.is_empty());
        toolbar.toggle(crate::ToolbarAction::Theme);
        assert_eq!(
            toolbar.plan(&measured, 100., 30., 5.).unwrap().overflow,
            vec!["theme"]
        );
        let empty = toolbar.plan(&measured, 0., 30., 5.).unwrap();
        assert!(empty.primary.is_empty());
        assert_eq!(empty.overflow, vec!["toolbar-copy", "theme"]);
    }
    #[test]
    fn text_preferences_are_validated_and_old_toolbar_json_still_loads() {
        let mut toolbar: crate::Toolbar = serde_json::from_str(r#"{"order":["Refresh","Parent","CopyTarget","MoveTarget","SearchWindow","Settings","Theme"],"hidden":["Theme"]}"#).unwrap();
        assert!(toolbar.items.is_empty());
        toolbar
            .set_item(Item {
                key: "toolbar-copy".into(),
                show_text: true,
                label: Some("Copy files".into()),
                ..Default::default()
            })
            .unwrap();
        toolbar.validate().unwrap();
        let saved: crate::Toolbar =
            serde_json::from_slice(&serde_json::to_vec(&toolbar).unwrap()).unwrap();
        assert_eq!(
            saved.item("toolbar-copy").label.as_deref(),
            Some("Copy files")
        );
        assert!(
            toolbar
                .set_item(Item {
                    key: "unknown".into(),
                    ..Default::default()
                })
                .is_err()
        );
        assert!(
            toolbar
                .plan(
                    &[Measured {
                        key: "theme",
                        width: f32::NAN
                    }],
                    100.,
                    30.,
                    0.
                )
                .is_err()
        );
    }

    #[test]
    fn moved_toolbar_item_preserves_order_and_alphabet_visibility() {
        let mut toolbar = crate::Toolbar::default();
        toolbar.set_item(Item { group: Some(1), ..toolbar.item("theme") }).unwrap();
        toolbar.move_item("theme", Some("alphabet-locator"));
        toolbar.set_item(Item { visible: false, ..toolbar.item("alphabet-locator") }).unwrap();
        let saved: crate::Toolbar = serde_json::from_slice(&serde_json::to_vec(&toolbar).unwrap()).unwrap();
        assert!(!saved.edit_keys(0).contains(&"theme"));
        assert!(saved.edit_keys(1).windows(2).any(|pair| pair == ["theme", "alphabet-locator"]));
        assert!(!saved.item("alphabet-locator").visible);
        saved.validate().unwrap();
    }
}
