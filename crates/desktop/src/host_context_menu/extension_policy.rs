//! Filters only the optional FilesMate extension projection, never the native menu.
use std::collections::BTreeSet;
pub fn include(id:u32,submenu:bool,verb:Option<&str>,seen:&mut BTreeSet<u32>)->bool {
    // Submenus have no command identity and often share sentinel IDs.
    if submenu {return true;}
    // Remove only verbs already implemented in FilesMate. Windows pin, Open With,
    // Send To and unknown extension verbs are NOT equivalent to our local actions.
    if verb.is_some_and(|verb| matches!(verb.to_ascii_lowercase().as_str(),
        "cut"|"copy"|"paste"|"delete"|"rename"|"properties"|"copyaspath")) {return false;}
    if id==0 || id==u32::MAX {return true;}
    seen.insert(id)
}
#[cfg(test)] mod tests {
 use super::*;
 #[test]fn builtins_use_verbs_not_translated_labels(){for v in ["copy","COPY","cut","paste","delete","rename","properties","copyaspath"]{assert!(!include(7,false,Some(v),&mut BTreeSet::new()));}}
 #[test]fn windows_pin_is_not_filesmate_pin(){for v in ["pintohome","pinToStartScreen","unpinfromhome","openwith","runas","sendto"]{assert!(include(7,false,Some(v),&mut BTreeSet::new()));}}
 #[test]fn same_caption_or_verb_different_identity_survives(){let mut s=BTreeSet::new();assert!(include(7,false,Some("vendor"),&mut s));assert!(include(8,false,Some("vendor"),&mut s));assert!(!include(7,false,Some("vendor"),&mut s));}
 #[test]fn unknown_metadata_stays_available(){assert!(include(7,false,None,&mut BTreeSet::new()));}
 #[test]fn dynamic_submenus_never_deduplicated_or_filtered(){let mut s=BTreeSet::new();assert!(include(u32::MAX,true,Some("copy"),&mut s));assert!(include(u32::MAX,true,None,&mut s));}
}

/// Keep the same captured command identities in direct and grouped modes.
/// The complete native-menu fallback remains separately owned by the host.
pub fn project<T>(direct: bool, rows: Vec<T>, group: impl FnOnce(Vec<T>) -> T) -> Vec<T> {
    if direct || rows.is_empty() { rows } else { vec![group(rows)] }
}
#[cfg(test)]
mod presentation_tests {
    use super::project;
    #[derive(Debug, PartialEq)]
    enum Row { Command(u32), Group(Vec<Row>) }
    #[test]
    fn collapsed_preserves_all_captured_identities_in_one_group() {
        assert_eq!(project(false, vec![Row::Command(7), Row::Command(8)], Row::Group),
            vec![Row::Group(vec![Row::Command(7), Row::Command(8)])]);
    }
    #[test]
    fn empty_has_no_dead_group() {
        assert!(project(false, Vec::<Row>::new(), Row::Group).is_empty());
    }
    #[test]
    fn direct_preserves_extension_order_and_identity() {
        assert_eq!(project(true, vec![Row::Command(7),Row::Command(8)], Row::Group),
            vec![Row::Command(7),Row::Command(8)]);
    }
}


/// Presentation only. The captured snapshot index remains the activation key.
pub(super) fn snapshot_row(index:usize,entry:&fm_platform_windows::shell_menu::Item,available:bool)->crate::chrome_ui::model::Item{
 let row=crate::chrome_ui::model::Item::command(73000+index as u64,format!("{}{}",entry.label.replace('&',""),if entry.submenu{"  ›"}else{""})).enabled(entry.enabled&&available);
 if entry.checked{row.selected(true)}else{row}
}
#[cfg(test)]mod checked_projection_tests{
 use super::*;
 #[test]fn native_checked_state_preserves_captured_command_index_and_disabled_state(){
  let mut e=fm_platform_windows::shell_menu::Item{id:27,label:"Native toggle".into(),enabled:true,checked:true,separator:false,owner_drawn:false,owner_drawn_text:false,canonical_verb:None,icon:None,submenu:false};
  let row=snapshot_row(6,&e,true);assert_eq!(row.id,73006);assert!(row.selected&&row.choice&&row.enabled);
  assert!(!snapshot_row(6,&e,false).enabled);e.enabled=false;assert!(!snapshot_row(6,&e,true).enabled);
  e.checked=false;let row=snapshot_row(6,&e,true);assert!(!row.selected&&!row.choice);assert_eq!(row.id,73006);
  e.submenu=true;e.checked=true;let row=snapshot_row(6,&e,true);assert!(row.selected);assert!(row.label.ends_with('›'));assert_eq!(row.id,73006);
 }
}


const NATIVE_FALLBACK_FIRST: u64 = 7_980_000;
pub(super) const PROJECTED_FIRST: u64 = 7_970_000;
const PROJECTED_NODE_LIMIT: u64 = 4224;

fn canonical_guid(verb: &str) -> Option<u128> {
    let verb = verb.trim();
    let raw = verb.strip_prefix("packaged:").unwrap_or(verb);
    let raw = raw.strip_prefix('{').and_then(|part| part.strip_suffix('}')).unwrap_or(raw);
    let dashed = raw.len() == 36;
    if raw.len() != 32 && !dashed {
        return None;
    }
    let mut value = 0u128;
    for (index, byte) in raw.bytes().enumerate() {
        if dashed && [8, 13, 18, 23].contains(&index) {
            if byte != b'-' {
                return None;
            }
        } else {
            value = (value << 4) | u128::from((byte as char).to_digit(16)?);
        }
    }
    (value != 0).then_some(value)
}

#[derive(Default)]
struct CanonicalCommands<'a> {
    guids: BTreeSet<(u128, bool, bool, String)>,
    illustrated_leaves: Vec<(&'a fm_platform_windows::shell_menu::Item, String)>,
}

impl<'a> CanonicalCommands<'a> {
    fn include(&mut self, entry: &'a fm_platform_windows::shell_menu::Item) -> bool {
        let invokable = if entry.submenu {
            entry.enabled && !entry.owner_drawn
        } else {
            entry.projected_command_enabled()
        };
        if !invokable {
            return true;
        }
        let caption = entry.label.replace('&', "").split_whitespace().collect::<Vec<_>>().join(" ");
        let verb = entry.canonical_verb.as_deref().map(str::trim).filter(|verb| !verb.is_empty());
        if let Some(command) = verb.and_then(canonical_guid) {
            return self.guids.insert((command, entry.submenu, entry.checked, caption));
        }
        // Classic registrations sometimes omit a verb or give each alias a
        // fresh command ID. Match the complete visible leaf and any disclosed
        // verb. Dynamic submenus and unrelated same-caption commands survive.
        if !entry.submenu && let Some(icon) = &entry.icon {
            if self.illustrated_leaves.iter().any(|(prior, label)| {
                *label == caption && prior.checked == entry.checked
                    && prior.icon.as_ref() == Some(icon)
                    && match (prior.canonical_verb.as_deref().map(str::trim).filter(|s| !s.is_empty()), verb) {
                        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                        _ => true,
                    }
            }) {
                return false;
            }
            self.illustrated_leaves.push((entry, caption));
        }
        true
    }
}

pub(super) fn native_node(id: u64) -> Option<u32> {
    id.checked_sub(PROJECTED_FIRST).filter(|&node| node < PROJECTED_NODE_LIMIT).map(|node| node as u32)
}

pub(super) fn is_native_menu_fallback(id: u64) -> bool {
    (NATIVE_FALLBACK_FIRST..NATIVE_FALLBACK_FIRST + PROJECTED_NODE_LIMIT).contains(&id)
}

pub(super) fn enabled_native_menu_fallback(model: &crate::chrome_ui::model::Model, id: u64) -> bool {
    use crate::chrome_ui::model::{Item, Kind};
    fn contains(rows: &[Item], id: u64) -> bool {
        rows.iter().filter(|row| row.enabled).any(|row| match &row.kind {
            Kind::Command => row.id == id,
            Kind::Submenu(children) => contains(children, id),
            _ => false,
        })
    }
    is_native_menu_fallback(id) && contains(&model.items, id)
}

pub(super) fn projected_rows<'a>(
    entries: impl IntoIterator<Item = (u32, &'a fm_platform_windows::shell_menu::Item)>,
    parent: Option<u32>,
    available: bool,
    branches: &std::collections::BTreeMap<u32, fm_application::native_shell_menu::ProjectedBranch>,
    full_menu_actions: &mut BTreeSet<u64>,
) -> Vec<crate::chrome_ui::model::Item> {
    use crate::chrome_ui::model::Item;
    let mut rows = Vec::new();
    let mut needs_native_menu = false;
    let mut commands = CanonicalCommands::default();
    for (id, entry) in entries {
        needs_native_menu |= entry.owner_drawn_needs_native_menu();
        if entry.separator {
            rows.push(Item::separator());
        } else if entry.enabled && !entry.label.replace('&', "").trim().is_empty() && commands.include(entry) {
            rows.push(projected_row(id, entry, available, branches, full_menu_actions));
        }
    }
    if needs_native_menu && let Some(parent) = parent {
        let id = NATIVE_FALLBACK_FIRST + u64::from(parent);
        full_menu_actions.insert(id);
        rows.push(Item::command(
            id,
            fm_settings::localization::tr("显示完整 Windows 菜单"),
        ));
    }
    rows
}

#[cfg(test)]
mod canonical_command_tests {
    use super::*;
    use fm_platform_windows::shell_menu::Item;

    fn command(id: u32, verb: Option<&str>) -> Item {
        Item {
            id, label: "Open with vendor".into(), enabled: true, checked: false,
            separator: false, owner_drawn: false, owner_drawn_text: false,
            canonical_verb: verb.map(str::to_owned), icon: None, submenu: false,
        }
    }

    #[test]
    fn classic_and_packaged_projections_keep_the_first_row_for_the_same_guid() {
        let mut seen = CanonicalCommands::default();
        let classic = command(3, Some("{1FA0E654-C9F2-4A1F-9800-B9A75D744B01}"));
        let packaged = command(8, Some("packaged:1fa0e654c9f24a1f9800b9a75d744b01"));
        assert!(seen.include(&classic));
        assert!(!seen.include(&packaged));
    }

    #[test]
    fn same_caption_keeps_different_or_undisclosed_commands() {
        let mut seen = CanonicalCommands::default();
        let commands: Vec<_> = [
            Some("{1FA0E654-C9F2-4A1F-9800-B9A75D744B01}"),
            Some("packaged:b4e9a1201b3c4f62a8d07b3fa5a2c9e1"),
            Some("edit"),
            Some("edit"),
            None,
            None,
        ].into_iter().enumerate().map(|(index, verb)| command(index as u32, verb)).collect();
        for item in &commands {
            assert!(seen.include(item));
        }
        assert_eq!(canonical_guid("packaged:{aabbccdd--0033-4455-6677-8899aabbccdd}"), None);
    }

    #[test]
    fn matching_caption_and_icon_hide_an_alias_without_merging_other_verbs() {
        use fm_platform_windows::shell_menu::MenuIcon;
        let mut first = command(1, Some("vendor.edit"));
        first.icon = Some(MenuIcon { width: 1, height: 1, bgra: vec![0, 0, 0, 255] });
        let mut alias = first.clone();
        alias.id = 2;
        alias.canonical_verb = None;
        let mut different = first.clone();
        different.id = 3;
        different.canonical_verb = Some("vendor.inspect".into());
        let mut seen = CanonicalCommands::default();
        assert!(seen.include(&first));
        assert!(!seen.include(&alias));
        assert!(seen.include(&different));
    }
}

/// IDs are helper-session projection identities, not allocated Shell command IDs.
/// Only a selected leaf crosses fresh binding/history admission for invocation.
pub(super) fn projected_row(node:u32,entry:&fm_platform_windows::shell_menu::Item,available:bool,
    branches:&std::collections::BTreeMap<u32,fm_application::native_shell_menu::ProjectedBranch>,
    full_menu_actions:&mut BTreeSet<u64>)->crate::chrome_ui::model::Item{
 use crate::chrome_ui::model::Item;
 let id=PROJECTED_FIRST+node as u64;
 let label=entry.label.replace('&',"");
 let mut row=if entry.submenu{
    let children=if let Some(branch)=branches.get(&node){
        let mut children = projected_rows(
            branch.items.iter().map(|(id, entry)| (*id, entry)), Some(node), available, branches, full_menu_actions,
        );
        if branch.error {
            children.push(Item::heading(fm_settings::localization::tr("context.compact.extension_failed")));
        } else if branch.truncated {
            children.push(Item::heading("请使用完整 Windows 菜单查看其余操作"));
        }
        if children.is_empty(){children.push(Item::heading("没有可用操作"));}children
    }else{vec![super::pinned::loading_heading()]};
    Item::submenu(id,label,children)
 }else{Item::command(id,label)};
 let enabled = if entry.submenu { entry.enabled && !entry.owner_drawn }
     else { entry.projected_command_enabled() };
 row=row.enabled(available && enabled);
 if entry.owner_drawn_needs_native_menu() {
     row = row.disabled_reason(Some(fm_settings::localization::tr("显示完整 Windows 菜单").into()));
 }
 if entry.checked{row=row.selected(true);}row
}

pub(super) fn shell_row_icons(
    snapshot: Option<&fm_platform_windows::shell_menu::Snapshot>,
    branches: &std::collections::BTreeMap<u32, fm_application::native_shell_menu::ProjectedBranch>,
    rows: &[crate::chrome_ui::model::Item],
    pinned: &super::pinned::Pinned,
    native_keys: &std::collections::BTreeMap<u64, String>,
    preferences: &fm_settings::Preferences,
) -> Option<crate::chrome_ui::menu::RowIcon> {
    use crate::chrome_ui::model::Kind;
    use gpui::{ObjectFit, img, prelude::*};
    use std::{collections::BTreeMap, rc::Rc};
    let roots = snapshot.into_iter().flat_map(|snapshot| snapshot.items.iter().enumerate())
        .map(|(node, entry)| (node as u32, entry));
    let descendants = branches.values().flat_map(|branch| branch.items.iter().map(|(node, entry)| (*node, entry)));
    let mut images = BTreeMap::new();
    for (node, item) in roots.chain(descendants) {
        let Some(icon) = item.icon.as_ref().filter(|icon| icon.valid()) else { continue; };
        let pixels = fm_application::PreviewPixels {
            width: icon.width, height: icon.height, bgra: icon.bgra.clone(),
        };
        images.insert(7_970_000 + u64::from(node), crate::preview_window::render_image(pixels));
    }
    for row in rows {
        let source = match pinned.routes.get(&row.id) {
            Some(super::pinned::Route::Command(target) | super::pinned::Route::Expand(target)) => Some(*target),
            _ => match &row.kind {
                Kind::Submenu(children) if row.id >= 8_080_000 =>
                    children.iter().find(|child| images.contains_key(&child.id)).map(|child| child.id),
                _ => None,
            }
        };
        let image = source.and_then(|id| images.get(&id)).cloned().or_else(|| {
            let key = native_keys.get(&row.id)?;
            crate::shell_ui::context_menu::editor::library_icons::image(preferences, key)
        });
        if let Some(image) = image {
            images.insert(row.id, image);
        }
    }
    if images.is_empty() { return None; }
    Some(Rc::new(move |id, side| images.get(&id).map(|image|
        img(image.clone()).size(gpui::px(side)).object_fit(ObjectFit::Contain).into_any_element())))
}
