//! Additive sidebar preferences. References never create, move or delete directories.
use fm_contracts::{LocatedFile, path_key};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const CLOUD_LIMIT: usize = 32;
pub const MIN_WIDTH: u16 = 176;
pub const MAX_WIDTH: u16 = 480;
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Group { Pins, Drives, Tags, Cloud, Devices, Tools }
impl Group { pub const ALL:[Self;6]=[Self::Pins,Self::Drives,Self::Tags,Self::Cloud,Self::Devices,Self::Tools]; }
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudFolder { pub id: u64, pub label: String, pub directory: LocatedFile }
fn deserialize_order<'de, D>(deserializer: D) -> Result<Vec<Group>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let mut order = Vec::<Group>::deserialize(deserializer)?;
    // Upgrade legacy 5-group profiles by inserting newly added groups right before Tools.
    for group in Group::ALL {
        if !order.contains(&group) {
            if let Some(tools_idx) = order.iter().position(|g| *g == Group::Tools) {
                order.insert(tools_idx, group);
            } else {
                order.push(group);
            }
        }
    }
    Ok(order)
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sidebar {
    /// Preferred expanded width in logical pixels. Narrow-window clipping is never saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u16>,
    pub collapsed: BTreeSet<Group>,
    /// Visibility is independent of folding and never removes the group's contents.
    pub hidden: BTreeSet<Group>,
    #[serde(deserialize_with = "deserialize_order")]
    pub order: Vec<Group>,
    pub retracted: bool,
    pub cloud_folders: Vec<CloudFolder>,
    pub next_cloud_id: u64,
}
impl Default for Sidebar {
    fn default() -> Self { Self { width: None, collapsed: BTreeSet::new(), hidden: BTreeSet::new(), order:Group::ALL.to_vec(), retracted:false, cloud_folders: Vec::new(), next_cloud_id: 1 } }
}
impl Sidebar {
    pub fn visible_order(&self, transfer_enabled: bool) -> Vec<Group> {
        self.order.iter().copied()
            .filter(|g| !self.hidden.contains(g) && (*g != Group::Devices || transfer_enabled))
            .collect()
    }

    /// Reorder only visible slots so a restored group keeps its previous position.
    pub fn reorder_visible(&mut self, order: &[Group], transfer_enabled: bool) -> bool {
        let visible = self.visible_order(transfer_enabled);
        if visible.len() != order.len() || !visible.iter().all(|g| order.contains(g)) {
            return false;
        }
        for (slot, group) in self.order.iter_mut().filter(|g| visible.contains(g)).zip(order) {
            *slot = *group;
        }
        true
    }

    pub fn move_to(&mut self,source:Group,target:Group)->Result<(),String> {
        if source==target {return Ok(());}
        let mut next=self.clone();
        let index=next.order.iter().position(|group|*group==target).ok_or(crate::localization::tr("侧栏分组目标不存在"))?;
        next.order.retain(|group|*group!=source);
        next.order.insert(index,source);next.validate()?;*self=next;Ok(())
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.width.is_some_and(|width| !(MIN_WIDTH..=MAX_WIDTH).contains(&width)) {
            return Err(crate::localization::tr("sidebar.width.invalid").into());
        }
        if self.order.len()!=Group::ALL.len() || self.order.iter().copied().collect::<BTreeSet<_>>().len()!=Group::ALL.len() {
            return Err(crate::localization::tr("侧栏分组顺序必须完整且不重复").into());
        }
        if self.cloud_folders.len() > CLOUD_LIMIT || !(1..=1_000_001).contains(&self.next_cloud_id) {
            return Err(crate::localization::tr("本地同步目录数量或标识超出范围").into());
        }
        for (index, folder) in self.cloud_folders.iter().enumerate() {
            let path = &folder.directory.path;
            if folder.id == 0 || folder.id >= self.next_cloud_id || folder.label.trim().is_empty()
                || folder.label.chars().count() > 64 || folder.label.chars().any(char::is_control)
                || !path.is_absolute() || path.as_os_str().len() > 32767 {
                return Err(crate::localization::tr("本地同步目录引用无效").into());
            }
            if self.cloud_folders[..index].iter().any(|other| other.id == folder.id
                || other.directory.id == folder.directory.id || path_key(&other.directory.path) == path_key(path)) {
                return Err(crate::localization::tr("该本地同步目录已添加").into());
            }
        }
        Ok(())
    }
    pub fn add(&mut self, directory: LocatedFile) -> Result<u64, String> {
        let mut next = self.clone();
        let label = directory.path.file_name().unwrap_or(directory.path.as_os_str())
            .to_string_lossy().chars().take(64).collect::<String>();
        let id = next.next_cloud_id;
        next.next_cloud_id = id.checked_add(1).ok_or(crate::localization::tr("目录标识已用尽"))?;
        next.cloud_folders.push(CloudFolder { id, label, directory });
        next.validate()?;
        *self = next;
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn file(path: &str, object: u64) -> LocatedFile {
        LocatedFile { id: fm_contracts::FileId { volume: 1, object }, path: path.into() }
    }
    #[test]
    fn optional_width_is_backward_compatible_and_roundtrips_without_touching_other_preferences() {
        let old:Sidebar=serde_json::from_str("{}").unwrap();assert_eq!(old.width,None);
        assert!(serde_json::to_value(&old).unwrap().get("width").is_none());
        let mut p=crate::Preferences::default();let columns=p.view.clone();let navigation=p.navigation.clone();
        p.sidebar.width=Some(340);p.validate().unwrap();
        let restored:crate::Preferences=serde_json::from_value(serde_json::to_value(&p).unwrap()).unwrap();
        assert_eq!(restored.sidebar.width,Some(340));assert_eq!(restored.view,columns);assert_eq!(restored.navigation,navigation);
    }
    #[test]
    fn stored_width_rejects_out_of_range_values_and_accepts_both_bounds() {
        for width in [0,MIN_WIDTH-1,MAX_WIDTH+1,u16::MAX] {let mut s=Sidebar::default();s.width=Some(width);assert!(s.validate().is_err());}
        for width in [MIN_WIDTH,320,MAX_WIDTH] {let mut s=Sidebar::default();s.width=Some(width);assert!(s.validate().is_ok());}
    }
    #[test]
    fn sidebar_older_profile_defaults_and_roundtrip_preserve_groups_and_references() {
        let mut prefs: crate::Preferences = serde_json::from_str("{\"future_setting\":42}").unwrap();
        assert_eq!(prefs.sidebar, Sidebar::default());
        prefs.sidebar.collapsed.extend([Group::Pins, Group::Cloud]);
        prefs.sidebar.move_to(Group::Cloud,Group::Pins).unwrap();prefs.sidebar.retracted=true;
        prefs.sidebar.add(file(r"C:\sync", 1)).unwrap();
        let saved = serde_json::to_value(&prefs).unwrap();
        let restored: crate::Preferences = serde_json::from_value(saved.clone()).unwrap();
        assert_eq!(restored.sidebar, prefs.sidebar);
        assert_eq!(restored.extensions["future_setting"], 42);
        // Schema-13 rollback readers preserve this additive property via extensions.
        #[derive(Deserialize, Serialize)]
        struct Earlier { #[serde(flatten)] extensions: std::collections::BTreeMap<String, serde_json::Value> }
        let earlier: Earlier = serde_json::from_value(saved).unwrap();
        let restored: crate::Preferences = serde_json::from_value(serde_json::to_value(earlier).unwrap()).unwrap();
        assert_eq!(restored.sidebar, prefs.sidebar);
    }
    #[test]
    fn sidebar_duplicate_path_or_identity_is_atomic_and_removed_ids_are_not_reused() {
        let mut s = Sidebar::default();
        assert_eq!(s.add(file(r"C:\Sync", 1)).unwrap(), 1);
        let before = s.clone();
        assert!(s.add(file(r"c:\sync", 2)).is_err());
        assert_eq!(s, before);
        assert!(s.add(file(r"C:\alias", 1)).is_err());
        assert_eq!(s, before);
        s.cloud_folders.clear();
        assert_eq!(s.add(file(r"C:\second", 2)).unwrap(), 2);
    }
    #[test]
    fn sidebar_order_moves_without_losing_groups_and_old_values_default() {
        let mut s:Sidebar=serde_json::from_str("{\"collapsed\":[\"tags\"]}").unwrap();
        s.move_to(Group::Tools,Group::Pins).unwrap();
        assert_eq!(s.order,[Group::Tools,Group::Pins,Group::Drives,Group::Tags,Group::Cloud,Group::Devices]);
        assert!(s.collapsed.contains(&Group::Tags));assert!(!s.retracted);
        s.order[1]=Group::Tools;assert!(s.validate().is_err());
    }
    #[test]
    fn sidebar_legacy_five_group_order_upgrades_to_include_devices() {
        let s: Sidebar = serde_json::from_str(r#"{"order":["pins","drives","tags","cloud","tools"]}"#).unwrap();
        assert_eq!(s.order, [Group::Pins, Group::Drives, Group::Tags, Group::Cloud, Group::Devices, Group::Tools]);
        assert!(s.validate().is_ok());
    }
    #[test]
    fn hiding_groups_preserves_references_and_reorders_only_visible_slots() {
        use Group::*;
        let mut s: Sidebar = serde_json::from_str(r#"{"collapsed":["cloud"]}"#).unwrap();
        assert_eq!(s.visible_order(true), Group::ALL);
        s.add(file(r"C:\Sync", 1)).unwrap();
        s.hidden.extend([Cloud, Tags]);
        let mut s: Sidebar = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(s.visible_order(false), [Pins, Drives, Tools]);
        assert!(!s.reorder_visible(&[Cloud, Pins, Tools], false));
        assert!(!s.reorder_visible(&[Pins, Pins, Tools], false));
        assert!(s.reorder_visible(&[Tools, Drives, Pins], false));
        assert_eq!(s.order, [Tools, Drives, Tags, Cloud, Devices, Pins]);
        assert!(s.validate().is_ok());
        s.hidden.extend(Group::ALL);
        assert!(s.visible_order(true).is_empty());
        s.hidden.remove(&Cloud);
        assert_eq!(s.visible_order(true), [Cloud]);
        assert!(s.collapsed.contains(&Cloud));
        assert_eq!(s.cloud_folders.len(), 1);
    }
    #[test]
    fn sidebar_limits_reject_without_mutation() {
        let mut s = Sidebar::default();
        for n in 1..=CLOUD_LIMIT { s.add(file(&format!(r"C:\sync{n}"), n as u64)).unwrap(); }
        let before = s.clone();
        assert!(s.add(file(r"C:\overflow", 100)).is_err());
        assert_eq!(s, before);
        s.cloud_folders[0].directory.path = "relative".into();
        assert!(s.validate().is_err());
    }
}
