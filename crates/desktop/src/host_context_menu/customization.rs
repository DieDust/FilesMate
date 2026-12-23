//! Reorder presentation, preserving every captured dispatch ID and enabled reason.
use crate::chrome_ui::model::{Item,Kind,Model};
use fm_settings::context_menu::{COMPRESS_COPY, ContextMenuPreferences, MenuLevel, SEARCH_COMMANDS, WINDOWS_EXTENSIONS, tree::{self, MenuTree}};
use fm_contracts::context_menu::MENU_COMMANDS;
use std::{collections::BTreeMap, rc::Rc};

#[derive(Default)]
pub(crate) struct LayoutCache {
    entry: Option<Layout>,
}

pub(super) struct Layout {
    preferences: ContextMenuPreferences,
    custom: bool,
    tree: Result<MenuTree, String>,
    quick: Vec<String>,
    pins: Rc<BTreeMap<u64, String>>,
    pub(super) shows_shell_items: bool,
}

impl LayoutCache {
    pub(super) fn get(&mut self, preferences: &ContextMenuPreferences) -> &Layout {
        if self.entry.as_ref().is_none_or(|layout| layout.preferences != *preferences) {
            self.entry = Some(Layout::compile(preferences));
            crate::record(serde_json::json!({"event":"file_context_layout_compiled"}));
        }
        self.entry.as_ref().unwrap()
    }
}

impl Layout {
    fn compile(preferences: &ContextMenuPreferences) -> Self {
        fn shows_shell_items(tree: &MenuTree, parent: Option<tree::NodeId>) -> bool {
            tree.children(parent).into_iter().any(|node| match &node.kind {
                tree::Kind::Command(key) => key == WINDOWS_EXTENSIONS || key.starts_with("shell:"),
                _ => shows_shell_items(tree, Some(node.id)),
            })
        }
        let custom = preferences.tree.is_some() || !preferences.layout.is_empty();
        let tree = preferences.effective_tree();
        let shows_shell_items = tree.as_ref().is_ok_and(|tree| shows_shell_items(tree, None));
        let pins = super::pinned::label_map(preferences, tree.as_ref().ok());
        let quick = preferences.quick_keys().into_iter().filter(|key| tree.as_ref().is_ok_and(|tree| {
            tree.children(None).iter().any(|item| {
                matches!(&item.kind, tree::Kind::Command(command) if command == key)
            })
        })).collect();
        Self { preferences: preferences.clone(), custom, tree, quick, pins, shows_shell_items }
    }

    pub(super) fn pinned(&self) -> super::pinned::Pinned {
        super::pinned::Pinned::from_labels(self.pins.clone())
    }
}

fn flatten(items:Vec<Item>,level:MenuLevel,out:&mut Vec<(String,MenuLevel,Item)>,rest:&mut Vec<Item>,transfer:&mut Option<Item>,extra_tools:&mut Vec<Item>,native_keys:&std::collections::BTreeMap<u64,String>){
 for row in items {
  if row.id == 73201 {if let Kind::Submenu(children)=row.kind {flatten(children,MenuLevel::Secondary,out,rest,transfer,extra_tools,native_keys);}continue;}
  if row.id == super::SEND_TO_DEVICE_MENU_ID { *transfer = Some(row); continue; }
  if matches!(row.id, super::EXTRACT_SUBFOLDER_ID | super::EXTRACT_CURRENT_ID | super::FILE_HASH_ID | super::SPACE_MAP_ID) {
      extra_tools.push(row);
      continue;
  }
  let extra = match row.id {
      super::REVEAL_ID => Some("system-reveal"),
      super::PREVIEW_ID => Some("system-preview"),
      super::SEARCH_MENU_ID => Some(SEARCH_COMMANDS),
      super::COMPRESS_ID => Some(COMPRESS_COPY),
      super::WINDOWS_EXTENSIONS_ID => Some(WINDOWS_EXTENSIONS),
      _ => None,
  };
  if let Some(key)=extra {out.push((key.into(),level,row));}
  else if let Some(spec)=row.id.checked_sub(super::ID_BASE).and_then(|i|MENU_COMMANDS.get(i as usize)) {out.push((spec.key.into(),level,row));}
  else if let Some(key) = native_keys.get(&row.id) {out.push((key.clone(),level,row));}
  else if (7_970_000..7_974_224).contains(&row.id) {out.push((format!("shell:{}",row.label),level,row));}
  else if !matches!(row.kind,Kind::Separator|Kind::Heading) {rest.push(row);}
 }
}
pub(super) fn apply_layout(model:Model,layout:&Layout,batch:bool,native_keys:&BTreeMap<u64,String>,
 labels:Option<&fm_settings::Preferences>, extension_status: Option<&Item>)->Model {

 let mut rows=Vec::new();let mut rest=Vec::new();let mut transfer_menu=None;let mut extra_tools=Vec::new();
 if let Some(quick)=model.quick{flatten(quick.into(),MenuLevel::Root,&mut rows,&mut rest,&mut transfer_menu,&mut extra_tools,native_keys);}
 flatten(model.items,MenuLevel::Root,&mut rows,&mut rest,&mut transfer_menu,&mut extra_tools,native_keys);
 if let Some(labels) = labels {
    for (key,_,item) in &mut rows {
        if let Some(title) = crate::shell_ui::context_menu::editor::editing::alias(labels, key) {
            item.label = title.into();
        }
    }
 }
 if batch {
    if let Some((_, _, item)) = rows.iter_mut().find(|(key, _, _)| key == "rename") {
        item.label = fm_settings::localization::tr("批量重命名").into();
    }
 }
 let batch_rename = if batch && !layout.custom {
    rows.iter().position(|(key,_,_)|key=="rename").map(|index|rows.remove(index).2)
 } else {
    None
 };
 let quick=layout.quick.iter().filter_map(|key|{
   if batch && key == "rename" { return None; }
   rows.iter().find(|(k,_,i)|k==key&&matches!(i.kind,Kind::Command)).map(|(_,_,i)|i.clone())
 }).collect::<Vec<_>>();
 let captured=rows.into_iter().map(|(key,_,item)|(key,item));
 let mut result=crate::chrome_ui::menu_layout::model_from_tree(&layout.preferences,layout.tree.as_ref(),captured,extension_status);
 if !quick.is_empty() {
   fn remove(items:&mut Vec<Item>,quick:&[Item]){items.retain(|i|!quick.iter().any(|q|q.id==i.id));for i in items {if let Kind::Submenu(c)=&mut i.kind{remove(c,quick);}}}
   remove(&mut result.items,&quick);
   result.quick=Some(quick);
 }
 if let Some(rename) = batch_rename {
    result.items.insert(0,rename);
 }
 // Keep transient tools in one block, anchored to the user's Compress
 // command if present. With the default layout this block precedes Windows.
 if let Some(transfer) = transfer_menu { extra_tools.push(transfer); }
 if !rest.is_empty() {
    extra_tools.push(Item::submenu(73402, fm_settings::localization::tr("递归视图"), rest));
 }
 if !extra_tools.is_empty() {
    let at = result.items.iter().position(|row| row.id == super::COMPRESS_ID)
        .map(|index| index + 1)
        .or_else(|| result.items.iter().position(|row| !layout.custom && row.id == super::WINDOWS_EXTENSIONS_ID))
        .or_else(|| result.items.iter().position(|row| row.kind == Kind::Separator).map(|index| index + 1))
        .unwrap_or_else(|| result.items.len().saturating_sub(2));
    result.items.splice(at..at, extra_tools);
 }
 // Keep built-in file operations and Windows commands visually separate.
 // Never insert separators into a layout the user has arranged.
 if !layout.custom {
    let mut previous = false;
    let mut in_tools = false;
    let mut grouped = Vec::with_capacity(result.items.len() + 3);
    for row in result.items {
        let tool = matches!(row.id, super::COMPRESS_ID | super::SEND_TO_DEVICE_MENU_ID
            | super::EXTRACT_SUBFOLDER_ID | super::EXTRACT_CURRENT_ID | super::FILE_HASH_ID
            | super::SPACE_MAP_ID | 73402);
        let boundary = row.id == super::WINDOWS_EXTENSIONS_ID
            || (tool && !in_tools)
            || row.id.checked_sub(super::ID_BASE).and_then(|i| MENU_COMMANDS.get(i as usize))
                .is_some_and(|spec| spec.command == fm_contracts::context_menu::MenuCommand::CopyPath);
        if previous && boundary { grouped.push(Item::separator()); }
        in_tools = tool;
        previous = matches!(row.kind, Kind::Command | Kind::Submenu(_));
        grouped.push(row);
    }
    result.items = grouped;
 }

 result
}

#[cfg(test)]
fn apply(model: Model, preferences: &ContextMenuPreferences, batch: bool,
    native_keys: &BTreeMap<u64, String>, labels: Option<&fm_settings::Preferences>) -> Model {
    let mut preferences = preferences.clone();
    let mut rows = Vec::new();
    let mut transfer = None;
    let mut extra_tools = Vec::new();
    flatten(model.items.clone(), MenuLevel::Root, &mut rows, &mut Vec::new(), &mut transfer, &mut extra_tools, native_keys);
    preferences.remember(rows.into_iter().filter_map(|(key, _, _)| key.strip_prefix("shell:").map(str::to_owned)).collect());
    apply_layout(model, &Layout::compile(&preferences), batch, native_keys, labels, None)
}

#[cfg(test)]mod tests{
 #[test]
 fn delayed_selection_inventory_uses_the_saved_placement() {
    let mut preferences = ContextMenuPreferences::default();
    preferences.remember(vec!["Annotate".into(), "Archive".into(), "Other".into()]);
    preferences.layout = ["Annotate", "Archive"].map(|label| Placement {
        key: format!("shell:{label}"), level: MenuLevel::Root,
    }).into();
    let extensions_id = super::super::WINDOWS_EXTENSIONS_ID;
    let local = Item::command(id("system-copy-path"), "Copy path");
    let status = super::super::pinned::loading_heading();
    let source = || vec![
        local.clone(), Item::submenu(extensions_id, "Windows extensions", vec![status.clone()]),
        Item::command(id("shell-more-options"), "Full menu"),
    ];
    let annotation = Item::command(7_970_001, "Annotate");
    let archive = Item::submenu(7_970_002, "Archive", vec![status.clone()]);
    let other = Item::command(7_970_003, "Other");
    let layout = Layout::compile(&preferences);
    let render = |native: Vec<Item>| {
        let mut rows = source();
        rows.extend(native);
        apply_layout(Model::plain(rows), &layout, true, &BTreeMap::new(), None, None)
    };
    let waiting = render(vec![]);
    assert!(!waiting.items.iter().any(|row| row.id == annotation.id || row.id == archive.id));
    let images = render(vec![annotation.clone(), archive.clone(), other.clone()]);
    let pinned = |model: &Model| model.items.iter()
        .filter(|row| row.id == annotation.id || row.id == archive.id).cloned().collect::<Vec<_>>();
    assert_eq!(pinned(&images), [annotation.clone(), archive.clone()]);
    let group = images.items.iter().find(|row| row.id == extensions_id).unwrap();
    assert_eq!(group.kind, Kind::Submenu(vec![other.clone()]));
    let mixed = render(vec![archive.clone(), other]);
    assert_eq!(pinned(&mixed), [archive]);
 }
 use super::*;use fm_settings::context_menu::Placement;
 fn id(k:&str)->u64{super::super::ID_BASE+MENU_COMMANDS.iter().position(|s|s.key==k).unwrap()as u64}
 #[test]fn custom_layout_preserves_authority_and_hides_without_exec(){let mut p=ContextMenuPreferences::default();p.layout=vec![Placement{key:"system-open".into(),level:MenuLevel::Tertiary},Placement{key:"system-copy-path".into(),level:MenuLevel::Hidden}];let blocked=Item::command(id("system-open"),"Open").enabled(false).disabled_reason(Some("Denied".into()));let m=apply(Model::plain(vec![blocked.clone(),Item::command(id("system-copy-path"),"Path"),Item::command(id("shell-more-options"),"Windows")]),&p,false,&Default::default(),None);let Kind::Submenu(second)=&m.items[0].kind else{panic!()};let Kind::Submenu(third)=&second[0].kind else{panic!()};assert_eq!(third,&vec![blocked]);assert_eq!(m.items.last().unwrap().id,id("shell-more-options"));assert!(m.quick.is_none());}

}

#[cfg(test)]mod scene_tests {
 use super::*;
 fn command(k:&str)->Item{Item::command(super::super::ID_BASE+MENU_COMMANDS.iter().position(|s|s.key==k).unwrap() as u64,k)}
 fn source()->Model{let q=["clipboard-cut","clipboard-copy","clipboard-paste","recycle","rename"].map(command);let mut m=Model::plain(vec![command("system-open"),command("system-copy-path"),command("system-properties"),Item::command(super::super::REVEAL_ID,"Reveal"),Item::command(super::super::PREVIEW_ID,"Preview"),Item::command(7_970_000,"Vendor"),command("shell-more-options")]);m.quick=Some(q.into());m}
 #[test]
 fn default_tools_form_one_block_and_full_windows_menu_stays_last() {
    use super::super::{COMPRESS_ID, FILE_HASH_ID, WINDOWS_EXTENSIONS_ID, SEND_TO_DEVICE_MENU_ID};
    for compress in [true, false] {
        let mut model = source();
        if compress { model.items.push(Item::command(COMPRESS_ID, "Compress").enabled(false)); }
        model.items.push(Item::command(FILE_HASH_ID, "Hash"));
        model.items.push(Item::submenu(SEND_TO_DEVICE_MENU_ID, "Send", vec![Item::command(1, "Peer")]));
        model.items.push(Item::submenu(WINDOWS_EXTENSIONS_ID, "Extensions", vec![Item::heading("Loading")]));
        let layout = apply(model, &Default::default(), false, &Default::default(), None);
        let items = &layout.items;
        let index = items.iter().position(|row| row.id == FILE_HASH_ID).unwrap();
        assert_eq!(items[index - 1 - usize::from(compress)].kind, Kind::Separator);
        if compress { assert_eq!(items[index - 1].id, COMPRESS_ID); }
        assert_eq!(items[index + 1].id, SEND_TO_DEVICE_MENU_ID);
        assert_eq!(items[index + 2].kind, Kind::Separator);
        assert_eq!(items[index + 3].id, WINDOWS_EXTENSIONS_ID);
        assert_eq!(items.last().unwrap().id, command("shell-more-options").id);
        assert!(items.windows(2).all(|pair| pair.iter().any(|row| row.kind != Kind::Separator)));
    }
 }
 #[test]fn topbar_zero_reorder_and_identity(){let mut p=ContextMenuPreferences::default();p.quick_commands=Some(vec![]);assert!(apply(source(),&p,false,&Default::default(),None).quick.is_none());p.quick_commands=Some(vec!["rename".into(),"clipboard-cut".into()]);let m=apply(source(),&p,false,&Default::default(),None);assert_eq!(m.quick.unwrap().iter().map(|i|i.id).collect::<Vec<_>>(),vec![command("rename").id,command("clipboard-cut").id]);}
 #[test]fn directory_restores_quick_strip_and_properties(){let m=apply(source(),&ContextMenuPreferences::default(),false,&Default::default(),None);assert_eq!(m.quick.unwrap().len(),5);assert_eq!(m.items[0].label,"system-open");assert!(m.items.iter().any(|i|i.label=="system-properties"));assert!(!m.items.iter().any(|i|i.label=="clipboard-copy"));}
 #[test]
 fn cached_layout_keeps_the_order_and_uses_only_current_dispatches() {
    let mut preferences = ContextMenuPreferences::default();
    preferences.remember(vec!["Vendor".into()]);
    let mut cache = LayoutCache::default();
    let first = cache.get(&preferences).pins.clone();
    let build = |layout: &Layout, id, enabled| {
        apply_layout(Model::plain(vec![
            Item::command(id, "Vendor").enabled(enabled),
            command("shell-more-options"),
        ]), layout, false, &BTreeMap::new(), None, None)
    };
    let old = build(cache.get(&preferences), 7_970_004, true);
    let new = build(cache.get(&preferences), 7_970_021, false);
    assert!(Rc::ptr_eq(&first, &cache.get(&preferences).pins));
    let vendor = |model: Model| model.items.into_iter().find_map(|item| match item.kind {
        Kind::Submenu(children) => children.into_iter().find(|item| item.label == "Vendor"),
        _ => None,
    }).unwrap();
    assert_eq!(vendor(old).id, 7_970_004);
    let current = vendor(new);
    assert_eq!(current.id, 7_970_021);
    assert!(!current.enabled);
    preferences.set_visible("Vendor", false);
    assert!(!Rc::ptr_eq(&first, &cache.get(&preferences).pins));
 }
 #[test]
 fn saved_quick_actions_follow_the_menu_editor_order_and_visibility() {
    let mut p = ContextMenuPreferences::default();
    p.quick_commands = Some(vec!["rename".into(), "clipboard-copy".into(), "clipboard-cut".into()]);
    let mut tree = p.effective_tree().unwrap();
    let id = tree.nodes.iter().find(|n|matches!(&n.kind, tree::Kind::Command(k) if k == "clipboard-copy")).unwrap().id;
    tree.hide(id, &p.command_catalog()).unwrap();
    p.save_tree(tree).unwrap();
    let menu = apply(source(), &p, false, &Default::default(), None);
    assert_eq!(menu.quick.unwrap().iter().map(|row| row.label.as_str()).collect::<Vec<_>>(),
        vec!["rename", "clipboard-cut"]);
    assert!(!menu.items.iter().any(|row|matches!(row.label.as_str(), "clipboard-copy" | "clipboard-cut" | "rename")));
 }
}
