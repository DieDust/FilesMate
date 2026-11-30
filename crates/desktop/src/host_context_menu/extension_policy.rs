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
  let mut e=fm_platform_windows::shell_menu::Item{id:27,label:"Native toggle".into(),enabled:true,checked:true,separator:false,owner_drawn:false,owner_drawn_text:false,canonical_verb:None,submenu:false};
  let row=snapshot_row(6,&e,true);assert_eq!(row.id,73006);assert!(row.selected&&row.choice&&row.enabled);
  assert!(!snapshot_row(6,&e,false).enabled);e.enabled=false;assert!(!snapshot_row(6,&e,true).enabled);
  e.checked=false;let row=snapshot_row(6,&e,true);assert!(!row.selected&&!row.choice);assert_eq!(row.id,73006);
  e.submenu=true;e.checked=true;let row=snapshot_row(6,&e,true);assert!(row.selected);assert!(row.label.ends_with('›'));assert_eq!(row.id,73006);
 }
}


const NATIVE_FALLBACK_FIRST: u64 = 7_980_000;
const PROJECTED_NODE_LIMIT: u64 = 4224;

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
    lazy: &mut BTreeSet<u64>,
) -> Vec<crate::chrome_ui::model::Item> {
    use crate::chrome_ui::model::Item;
    let mut rows = Vec::new();
    let mut needs_native_menu = false;
    for (id, entry) in entries {
        needs_native_menu |= entry.owner_drawn_needs_native_menu();
        if entry.separator {
            rows.push(Item::separator());
        } else if !entry.label.replace('&', "").trim().is_empty() {
            rows.push(projected_row(id, entry, available, branches, lazy));
        }
    }
    if needs_native_menu && let Some(parent) = parent {
        rows.push(Item::command(
            NATIVE_FALLBACK_FIRST + u64::from(parent),
            fm_settings::localization::tr("显示完整 Windows 菜单"),
        ).enabled(available));
    }
    rows
}

/// IDs are helper-session projection identities, not allocated Shell command IDs.
/// Only a selected leaf crosses fresh binding/history admission for invocation.
pub(super) fn projected_row(node:u32,entry:&fm_platform_windows::shell_menu::Item,available:bool,
    branches:&std::collections::BTreeMap<u32,fm_application::native_shell_menu::ProjectedBranch>,lazy:&mut BTreeSet<u64>)->crate::chrome_ui::model::Item{
 use crate::chrome_ui::model::Item;
 let id=7_970_000+node as u64;
 let label=entry.label.replace('&',"");
 let mut row=if entry.submenu{
    let children=if let Some(branch)=branches.get(&node){
        let mut children = projected_rows(
            branch.items.iter().map(|(id, entry)| (*id, entry)), Some(node), available, branches, lazy,
        );
        if branch.truncated||branch.error{children.push(Item::heading("请使用完整 Windows 菜单查看其余操作"));}
        if children.is_empty(){children.push(Item::heading("没有可用操作"));}children
    }else{lazy.insert(id);vec![Item::heading("正在读取 Windows 扩展…")]};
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

// Existing reconciliation deliberately retains disappeared real commands disabled.
// A loading-only placeholder is not a command and must not remain above real rows.
pub(super) fn clear_loading(items:&mut [crate::chrome_ui::model::Item],branches:&std::collections::BTreeMap<u32,fm_application::native_shell_menu::ProjectedBranch>){
 use crate::chrome_ui::model::Kind;
 for item in items{
    if let Kind::Submenu(children)=&mut item.kind{
        if item.id.checked_sub(7_970_000).and_then(|n|u32::try_from(n).ok()).is_some_and(|n|branches.contains_key(&n))
            &&children.len()==1&&children[0].kind==Kind::Heading&&children[0].label=="正在读取 Windows 扩展…"{children.clear();}
        clear_loading(children,branches);
    }
 }
}
