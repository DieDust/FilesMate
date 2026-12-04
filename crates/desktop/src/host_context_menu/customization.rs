//! Reorder presentation, preserving every captured dispatch ID and enabled reason.
use crate::chrome_ui::model::{Item,Kind,Model};
use fm_settings::context_menu::{COMPRESS_COPY, ContextMenuPreferences, MenuLevel, SEARCH_COMMANDS, tree::{self, MenuTree}};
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
        let custom = preferences.tree.is_some() || !preferences.layout.is_empty();
        let tree = preferences.effective_tree();
        let pins = super::pinned::label_map(preferences, tree.as_ref().ok());
        let quick = preferences.quick_keys().into_iter().filter(|key| tree.as_ref().is_ok_and(|tree| {
            tree.children(None).iter().any(|item| {
                matches!(&item.kind, tree::Kind::Command(command) if command == key)
            })
        })).collect();
        Self { preferences: preferences.clone(), custom, tree, quick, pins }
    }

    pub(super) fn pinned(&self) -> super::pinned::Pinned {
        super::pinned::Pinned::from_labels(self.pins.clone())
    }
}

fn flatten(items:Vec<Item>,level:MenuLevel,out:&mut Vec<(String,MenuLevel,Item)>,rest:&mut Vec<Item>,native_keys:&std::collections::BTreeMap<u64,String>){
 for row in items {
  if matches!(row.id,73200|73201) {if let Kind::Submenu(children)=row.kind {flatten(children,MenuLevel::Secondary,out,rest,native_keys);}continue;}
  let extra = match row.id {
      super::REVEAL_ID => Some("system-reveal"),
      super::PREVIEW_ID => Some("system-preview"),
      super::SEARCH_MENU_ID => Some(SEARCH_COMMANDS),
      super::COMPRESS_ID => Some(COMPRESS_COPY),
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

 let mut rows=Vec::new();let mut rest=Vec::new();
 if let Some(quick)=model.quick{flatten(quick.into(),MenuLevel::Root,&mut rows,&mut rest,native_keys);}
 flatten(model.items,MenuLevel::Root,&mut rows,&mut rest,native_keys);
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
 // Recursive-view controls have their own captured IDs and remain available.
 if !rest.is_empty(){let at=result.items.len().saturating_sub(2);result.items.insert(at,Item::submenu(73402,"文件夹视图",rest));}
 result
}

/// A late inventory fills one submenu without moving the rows already under the pointer.
pub(super) fn place_deferred_extensions(
    model: &mut Model, native_keys: &BTreeMap<u64, String>, pins: &super::pinned::Pinned, status: Item,
) {
    fn move_native(
        items: &mut Vec<Item>, native_keys: &BTreeMap<u64, String>,
        pins: &super::pinned::Pinned,
        native: &mut Vec<Item>,
    ) {
        items.retain_mut(|item| {
            if native_keys.contains_key(&item.id) && pins.registered_verb(item.id).is_none() {
                native.push(item.clone());
                return false;
            }
            if let Kind::Submenu(children) = &mut item.kind {
                move_native(children, native_keys, pins, native);
                return !children.is_empty();
            }
            true
        });
        let mut last_was_separator = true;
        items.retain(|item| {
            let separator = item.kind == Kind::Separator;
            let keep = !separator || !last_was_separator;
            last_was_separator = separator;
            keep
        });
        if items.last().is_some_and(|item| item.kind == Kind::Separator) {
            items.pop();
        }
    }
    let mut native = Vec::new();
    if let Some(quick) = &mut model.quick {
        move_native(quick, native_keys, pins, &mut native);
        if quick.is_empty() {
            model.quick = None;
        }
    }
    move_native(&mut model.items, native_keys, pins, &mut native);
    if native.is_empty() {
        native.push(status);
    }
    let end = model.items.len().saturating_sub(1);
    let at = if end > 0 && model.items[end - 1].kind == Kind::Separator { end - 1 } else { end };
    model.items.insert(at, Item::submenu(73203,
        fm_settings::localization::tr("context.compact.windows_extensions"), native));
}

#[cfg(test)]
fn apply(model: Model, preferences: &ContextMenuPreferences, batch: bool,
    native_keys: &BTreeMap<u64, String>, labels: Option<&fm_settings::Preferences>) -> Model {
    let mut preferences = preferences.clone();
    let mut rows = Vec::new();
    flatten(model.items.clone(), MenuLevel::Root, &mut rows, &mut Vec::new(), native_keys);
    preferences.remember(rows.into_iter().filter_map(|(key, _, _)| key.strip_prefix("shell:").map(str::to_owned)).collect());
    apply_layout(model, &Layout::compile(&preferences), batch, native_keys, labels, None)
}

#[cfg(test)]mod tests{
 #[test]
 fn deferred_extension_inventory_keeps_the_root_identical() {
    use super::*;
    let local = Item::command(12, "Properties");
    let windows = Item::command(13, "Full Windows menu");
    let extension = Item::command(30, "Vendor").enabled(false).disabled_reason(Some("Unavailable".into()));
    let pin = Item::command(8_080_000, "Pinned extension");
    let keys = BTreeMap::from([(pin.id, "shell:Pinned extension".into()), (extension.id, "shell:Vendor".into())]);
    let mut pending = Model::plain(vec![local.clone(), Item::separator(), windows.clone()]);
    let pins = super::super::pinned::Pinned::default();
    place_deferred_extensions(&mut pending, &BTreeMap::new(), &pins, super::super::pinned::loading_heading());
    let mut ready = Model::plain(vec![
        pin.clone(), Item::submenu(21, "Unpinned", vec![extension.clone()]), local, Item::separator(), windows,
    ]);
    place_deferred_extensions(&mut ready, &keys, &pins, Item::heading("Empty"));
    let identities = |model: &Model| model.items.iter().map(|row| row.id).collect::<Vec<_>>();
    assert_eq!(identities(&pending), identities(&ready));
    let branch = ready.items.iter().find(|row| row.id == 73203).unwrap();
    assert_eq!(branch.kind, Kind::Submenu(vec![pin, extension]));
 }
 use super::*;use fm_settings::context_menu::Placement;
 fn id(k:&str)->u64{super::super::ID_BASE+MENU_COMMANDS.iter().position(|s|s.key==k).unwrap()as u64}
 #[test]fn custom_layout_preserves_authority_and_hides_without_exec(){let mut p=ContextMenuPreferences::default();p.layout=vec![Placement{key:"system-open".into(),level:MenuLevel::Tertiary},Placement{key:"system-copy-path".into(),level:MenuLevel::Hidden}];let blocked=Item::command(id("system-open"),"Open").enabled(false).disabled_reason(Some("Denied".into()));let m=apply(Model::plain(vec![blocked.clone(),Item::command(id("system-copy-path"),"Path"),Item::command(id("shell-more-options"),"Windows")]),&p,false,&Default::default(),None);let Kind::Submenu(second)=&m.items[0].kind else{panic!()};let Kind::Submenu(third)=&second[0].kind else{panic!()};assert_eq!(third,&vec![blocked]);assert_eq!(m.items.last().unwrap().id,id("shell-more-options"));assert!(m.quick.is_none());}

}

#[cfg(test)]mod scene_tests {
 use super::*;
 fn command(k:&str)->Item{Item::command(super::super::ID_BASE+MENU_COMMANDS.iter().position(|s|s.key==k).unwrap() as u64,k)}
 fn source()->Model{let q=["clipboard-cut","clipboard-copy","clipboard-paste","recycle","rename"].map(command);let mut m=Model::plain(vec![command("system-open"),command("system-copy-path"),command("system-properties"),Item::command(super::super::REVEAL_ID,"Reveal"),Item::command(super::super::PREVIEW_ID,"Preview"),Item::command(7_970_000,"Vendor"),command("shell-more-options")]);m.quick=Some(q.into());m}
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
