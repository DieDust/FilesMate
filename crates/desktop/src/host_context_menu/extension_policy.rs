//! Filters only the optional FilesMate extension projection, never the native menu.
use std::collections::BTreeSet;
fn mixed_parents(files: &[fm_contracts::LocatedFile]) -> bool {
    files.first().is_some_and(|first| {
        files
            .iter()
            .skip(1)
            .any(|f| f.path.parent() != first.path.parent())
    })
}

pub(super) fn can_retry(files: &[fm_contracts::LocatedFile]) -> bool {
    !files.is_empty() && files.len() <= super::NATIVE_ITEM_LIMIT && !mixed_parents(files)
}

pub(super) fn failure_label(
    files: &[fm_contracts::LocatedFile],
    timed_out: bool,
    had_inventory: bool,
) -> &'static str {
    if files.len() > super::NATIVE_ITEM_LIMIT {
        "原生菜单支持 1–64 个所选项目"
    } else if mixed_parents(files) {
        "无法打开 Windows 完整菜单（跨目录多选不支持）"
    } else if timed_out {
        "context.compact.extensions_timeout"
    } else if had_inventory {
        "context.compact.extensions_expired"
    } else {
        "context.compact.extension_failed"
    }
}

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
  let mut e=fm_platform_windows::shell_menu::Item{id:27,label:"Native toggle".into(),enabled:true,checked:true,separator:false,owner_drawn:false,owner_drawn_text:false,package_class:None,canonical_verb:None,icon:None,submenu:false};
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
            // The same provider can expose its CLSID to IContextMenu and a
            // different GetCanonicalName to IExplorerCommand. Keep the first
            // position only when the display state and a real ID agree.
            let key = |guid| (guid, entry.submenu, entry.checked, caption.clone());
            let keep = self.guids.insert(key(command));
            if let Some(class) = entry.package_class.map(u128::from_be_bytes).filter(|c| *c != 0 && *c != command) {
                return self.guids.insert(key(class)) && keep;
            }
            return keep;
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
    let mut app_commands = Vec::new();
    for (id, entry) in entries {
        needs_native_menu |= entry.owner_drawn_needs_native_menu();
        if entry.separator {
            rows.push(Item::separator());
        } else if entry.enabled && !entry.label.replace('&', "").trim().is_empty() && commands.include(entry) {
            if parent.is_none() && !entry.submenu && entry.package_class.is_some() {
                app_commands.push(rows.len());
            }
            rows.push(projected_row(id, entry, available, branches, full_menu_actions));
        }
    }
    distinguish_classic(&mut rows, &app_commands);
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

// Titles alone never establish command identity. When both registration
// paths produce an indistinguishable action, retain both IDs and annotate
// only the classic row in the existing secondary-text column.
fn distinguish_classic(rows: &mut [crate::chrome_ui::model::Item], app_commands: &[usize]) {
    use crate::chrome_ui::model::Kind;
    if app_commands.is_empty() {
        return;
    }
    let collisions: Vec<_> = rows
        .iter()
        .enumerate()
        .filter(|(index, row)| {
            row.kind == Kind::Command
                && row.shortcut.is_none()
                && app_commands.binary_search(index).is_err()
                && app_commands.iter().any(|&app| {
                    rows[app].label.trim() == row.label.trim() && rows[app].selected == row.selected
                })
        })
        .map(|(i, _)| i)
        .collect();
    for index in collisions {
        rows[index].shortcut =
            Some(fm_settings::localization::tr("context.compact.classic_extension").into());
    }
}

#[cfg(test)]
mod canonical_command_tests {
    use super::*;
    use fm_platform_windows::shell_menu::Item;

    fn command(id: u32, verb: Option<&str>) -> Item {
        Item {
            id, label: "Open with vendor".into(), enabled: true, checked: false,
            separator: false, owner_drawn: false, owner_drawn_text: false,
            package_class: None, canonical_verb: verb.map(str::to_owned), icon: None, submenu: false,
        }
    }

    #[test]
    fn only_the_current_node_owns_its_artwork_even_with_identical_captions() {
        use fm_application::native_shell_menu::ProjectedBranch;
        use fm_platform_windows::shell_menu::{MenuIcon, Snapshot};
        use std::collections::BTreeMap;
        let mut illustrated = command(12, None);
        illustrated.icon = Some(MenuIcon { width: 1, height: 1, bgra: vec![0, 48, 128, 255] });
        let mut snapshot = Snapshot {
            token: 1, items: vec![command(7, None), illustrated.clone()],
            application_names: Default::default(), registered_verbs: Default::default(),
            total_top_level: 2, truncated: false, allocated_commands: 2,
            context_menu2: false, context_menu3: false, native_required: true,
        };
        let branches = BTreeMap::from([(0, ProjectedBranch {
            items: vec![(305, illustrated), (306, command(13, None))], truncated: false, error: false,
        })]);
        let mut pins = super::super::pinned::Pinned::default();
        let pin = 8_080_009;
        pins.artwork.insert(pin, PROJECTED_FIRST + 1);
        let cache = Default::default();
        let image = shell_row_icons(Some(&snapshot), &branches, &pins, &cache).unwrap();
        assert!(image(PROJECTED_FIRST, 17.).is_none());
        assert!(image(PROJECTED_FIRST + 1, 17.).is_some());
        assert!(image(pin, 17.).is_some());
        assert!(image(PROJECTED_FIRST + 305, 17.).is_some());
        assert!(image(PROJECTED_FIRST + 306, 17.).is_none());
        snapshot.items[1].icon = None;
        assert!(shell_row_icons(Some(&snapshot), &BTreeMap::new(), &pins, &cache).is_none());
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
    fn a_package_can_report_both_its_class_and_a_different_command_guid() {
        let mut packaged = command(0, Some("packaged:aabbccdd0033445566778899aabbccdd"));
        packaged.package_class = Some(0x12345678_1111_4444_8888_000000000011u128.to_be_bytes());
        let classic = command(6, Some("{12345678-1111-4444-8888-000000000011}"));
        let mut seen = CanonicalCommands::default();
        assert!(seen.include(&packaged));
        assert!(!seen.include(&classic));
        let mut different = classic.clone();
        different.label.push('2');
        assert!(seen.include(&different));
        let mut reverse = CanonicalCommands::default();
        assert!(reverse.include(&classic));
        assert!(!reverse.include(&packaged));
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
    fn a_same_title_classic_extension_stays_addressable_and_distinguishable() {
        let legacy = command(22, None);
        let mut packaged = command(21, Some("packaged:00000000000000000000000000000001"));
        packaged.package_class = Some(1u128.to_be_bytes());
        let render = |p: &Item, c: &Item| {
            projected_rows(
                [(0, p), (1, c)].into_iter(),
                None,
                true,
                &Default::default(),
                &mut BTreeSet::new(),
            )
        };
        for (rows, index) in [
            (render(&packaged, &legacy), 1),
            (render(&legacy, &packaged), 0),
        ] {
            assert_eq!(rows.len(), 2);
            assert_eq!(rows[0].label, rows[1].label);
            assert_ne!(rows[0].id, rows[1].id);
            assert!(
                rows[index]
                    .shortcut
                    .as_deref()
                    .is_some_and(|s| !s.is_empty())
            );
            assert!(rows[1 - index].shortcut.is_none());
        }
        packaged.label.push('!');
        assert!(
            render(&packaged, &legacy)
                .iter()
                .all(|row| row.shortcut.is_none())
        );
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
            children.push(Item::heading(fm_settings::localization::tr("context.compact.extensions_truncated")));
        }
        if children.is_empty(){children.push(Item::heading(fm_settings::localization::tr("没有可用操作")));}children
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
    pinned: &super::pinned::Pinned,
    cache: &crate::shell_ui::context_menu::editor::library_icons::ArtworkCache,
) -> Option<crate::chrome_ui::menu::RowIcon> {
    use gpui::{ObjectFit, img, prelude::*};
    use std::{collections::BTreeMap, rc::Rc};
    let roots = snapshot.into_iter().flat_map(|snapshot| snapshot.items.iter().enumerate())
        .map(|(node, entry)| (node as u32, entry));
    let descendants = branches.values().flat_map(|branch| branch.items.iter().map(|(node, entry)| (*node, entry)));
    let mut images = BTreeMap::new();
    for (node, item) in roots.chain(descendants) {
        if let Some(image) = item.icon.as_ref().and_then(|icon| cache.image(icon)) {
            images.insert(PROJECTED_FIRST + u64::from(node), image);
        }
    }
    // Live rows use only their own snapshot. Saved pictures keyed by title
    // belong to the offline editor and could otherwise mask a new logo or
    // give two unrelated extensions with the same caption each other's art.
    for (&pin, source) in &pinned.artwork {
        if let Some(image) = images.get(source).cloned() {
            images.insert(pin, image);
        }
    }
    if images.is_empty() { return None; }
    Some(Rc::new(move |id, side| images.get(&id).map(|image|
        img(image.clone()).size(gpui::px(side)).object_fit(ObjectFit::Contain).into_any_element())))
}
