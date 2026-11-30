//! Common directory/index result presentation. Values remain the host's captured Items.
use std::collections::BTreeMap;
use super::model::{Item,Model};
use fm_settings::context_menu::{ContextMenuPreferences,tree::{Kind,MenuTree,NATIVE_ESCAPE}};
pub fn model_from_capture(preferences:&ContextMenuPreferences,captured:impl IntoIterator<Item=(String,Item)>)->Model{
    let mut items:BTreeMap<String,Vec<Item>>=BTreeMap::new();
    for (key,item) in captured {items.entry(key).or_default().push(item);}
    let mut observed=preferences.clone();
    observed.remember(items.keys().filter_map(|k|k.strip_prefix("shell:").map(str::to_owned)).collect());
    let tree=match observed.effective_tree(){Ok(t)=>t,Err(error)=>{
        let mut rows=vec![Item::heading(error)];if let Some(item)=items.get(NATIVE_ESCAPE){rows.extend(item.clone());}return Model::plain(rows);
    }};
    fn children(t:&MenuTree,parent:Option<u64>,items:&BTreeMap<String,Vec<Item>>,depth:usize,prefs:&ContextMenuPreferences)->Vec<Item>{
        if depth>3{return vec![];}
        let mut out=Vec::new();
        for n in t.children(parent){match &n.kind{
            Kind::Command(key)=>if key!=NATIVE_ESCAPE{if let Some(item)=items.get(key){out.extend(item.clone());}},
            Kind::Group(label)=>{let nested=children(t,Some(n.id),items,depth+1,prefs);if !nested.is_empty(){out.push(Item::submenu(8_100_000+n.id,prefs.group_caption(label),nested));}},
            Kind::Separator=>if !out.is_empty()&&!matches!(out.last().map(|i|&i.kind),Some(super::model::Kind::Separator)){out.push(Item::separator());},
        }}
        while matches!(out.last().map(|i|&i.kind),Some(super::model::Kind::Separator)){out.pop();}out
    }
    let mut out=children(&tree,None,&items,1,&observed);
    if let Some(item)=items.get(NATIVE_ESCAPE){if !out.is_empty(){out.push(Item::separator());}out.extend(item.clone());}
    Model::plain(out)
}

#[cfg(test)] mod tests {
 use super::*;
 #[test] fn default_projection_orders_captured_targets_and_combines_native_actions(){
  let mut prefs=ContextMenuPreferences::default();prefs.remember(vec!["Vendor".into()]);prefs.save_tree(fm_settings::context_menu::tree::indexed_default_tree(&prefs.command_catalog()).unwrap()).unwrap();
  let source=vec![("system-preview".into(),Item::command(4,"Preview")),("system-open".into(),Item::command(1,"Open")),("system-reveal".into(),Item::command(3,"Reveal")),("system-copy-path".into(),Item::command(2,"Path")),("shell:Vendor".into(),Item::command(5,"Vendor")),(NATIVE_ESCAPE.into(),Item::command(6,"Windows"))];
  let m=model_from_capture(&prefs,source);assert_eq!(m.items[..4].iter().map(|i|i.id).collect::<Vec<_>>(),vec![1,2,3,4]);
  let super::super::model::Kind::Submenu(items)=&m.items[4].kind else{panic!()};assert_eq!(items[0].id,5);assert_eq!(m.items.last().unwrap().id,6);
 }
 #[test] fn equal_native_labels_preserve_both_opaque_dispatches(){
  let m=model_from_capture(&ContextMenuPreferences::default(),[("shell:Vendor".into(),Item::command(100,"Vendor")),("shell:Vendor".into(),Item::command(101,"Vendor"))]);
  let super::super::model::Kind::Submenu(items)=&m.items[0].kind else{panic!()};assert_eq!(items.iter().map(|i|i.id).collect::<Vec<_>>(),vec![100,101]);
 }
 #[test] fn disabled_reason_and_native_submenu_are_not_reconstructed(){
  let native=Item::submenu(100,"Native",vec![Item::command(102,"Child")]).enabled(false).disabled_reason(Some("Denied".into()));
  let m=model_from_capture(&ContextMenuPreferences::default(),[("shell:Native".into(),native.clone())]);
  let super::super::model::Kind::Submenu(items)=&m.items[0].kind else{panic!()};assert_eq!(items,&vec![native]);
 }
 #[test] fn hidden_command_never_appears_but_native_escape_remains(){
  let mut p=ContextMenuPreferences::default();let mut tree=p.effective_tree().unwrap();let id=tree.nodes.iter().find(|n|matches!(&n.kind,Kind::Command(k) if k=="system-open")).unwrap().id;tree.hide(id,&p.command_catalog()).unwrap();p.save_tree(tree).unwrap();
  let m=model_from_capture(&p,[("system-open".into(),Item::command(1,"Open")),(NATIVE_ESCAPE.into(),Item::command(2,"Windows"))]);assert_eq!(m.items,vec![Item::command(2,"Windows")]);
 }
}
