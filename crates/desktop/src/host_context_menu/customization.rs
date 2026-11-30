//! Reorder presentation, preserving every captured dispatch ID and enabled reason.
use crate::chrome_ui::model::{Item,Kind,Model};
use fm_settings::context_menu::{ContextMenuPreferences,MenuLevel};
use fm_contracts::context_menu::MENU_COMMANDS;

fn flatten(items:Vec<Item>,level:MenuLevel,out:&mut Vec<(String,MenuLevel,Item)>,rest:&mut Vec<Item>,native_keys:&std::collections::BTreeMap<u64,String>){
 for row in items {
  if matches!(row.id,73200|73201) {if let Kind::Submenu(children)=row.kind {flatten(children,MenuLevel::Secondary,out,rest,native_keys);}continue;}
  if matches!(row.id,super::REVEAL_ID|super::PREVIEW_ID){out.push((if row.id==super::REVEAL_ID{"system-reveal"}else{"system-preview"}.into(),level,row));}
  else if let Some(spec)=row.id.checked_sub(super::ID_BASE).and_then(|i|MENU_COMMANDS.get(i as usize)) {out.push((spec.key.into(),level,row));}
  else if let Some(key) = native_keys.get(&row.id) {out.push((key.clone(),level,row));}
  else if (7_970_000..7_974_224).contains(&row.id) {out.push((format!("shell:{}",row.label),level,row));}
  else if !matches!(row.kind,Kind::Separator|Kind::Heading) {rest.push(row);}
 }
}
pub(super) fn apply(model:Model,p:&ContextMenuPreferences,indexed:bool,batch:bool,native_keys:&std::collections::BTreeMap<u64,String>, labels:Option<&fm_settings::Preferences>)->Model {
 let custom=p.tree.is_some()||!p.layout.is_empty();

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
 let batch_rename = if batch && !custom {
    rows.iter().position(|(key,_,_)|key=="rename").map(|index|rows.remove(index).2)
 } else {
    None
 };
 let mut presentation=p.clone();
 if indexed&&!custom {
   presentation.remember(rows.iter().filter_map(|(key,_,_)|key.strip_prefix("shell:").map(str::to_owned)).collect());
   if let Ok(mut tree)=fm_settings::context_menu::tree::indexed_default_tree(&presentation.command_catalog()) {
     for node in &mut tree.nodes {if let fm_settings::context_menu::tree::Kind::Command(key)=&node.kind {
       if let Some(label)=key.strip_prefix("shell:"){node.hidden=!presentation.visible(label);}
     }}
     // Transient context default only; never overwrite the user's persisted customization.
     presentation.tree=Some(fm_settings::context_menu::TreeDocument::from_tree(&tree));
   }
 }
 let keys=if indexed{Vec::new()}else{p.quick_keys()};
 let tree=p.effective_tree().ok();
 let quick=keys.iter().filter_map(|key|{
   if batch && key == "rename" { return None; }
   let visible=tree.as_ref().is_some_and(|t|t.nodes.iter().any(|n|matches!(&n.kind,fm_settings::context_menu::tree::Kind::Command(k) if k==key)&&!n.hidden&&n.parent.is_none()));
   if !visible{return None;}
   rows.iter().find(|(k,_,i)|k==key&&matches!(i.kind,Kind::Command)).map(|(_,_,i)|i.clone())
 }).collect::<Vec<_>>();
 let captured=rows.into_iter().map(|(key,_,item)|(key,item));
 let mut result=crate::chrome_ui::menu_layout::model_from_capture(&presentation,captured);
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
#[cfg(test)]mod tests{
 use super::*;use fm_settings::context_menu::Placement;
 fn id(k:&str)->u64{super::super::ID_BASE+MENU_COMMANDS.iter().position(|s|s.key==k).unwrap()as u64}
 #[test]fn custom_layout_preserves_authority_and_hides_without_exec(){let mut p=ContextMenuPreferences::default();p.layout=vec![Placement{key:"system-open".into(),level:MenuLevel::Tertiary},Placement{key:"system-copy-path".into(),level:MenuLevel::Hidden}];let blocked=Item::command(id("system-open"),"Open").enabled(false).disabled_reason(Some("Denied".into()));let m=apply(Model::plain(vec![blocked.clone(),Item::command(id("system-copy-path"),"Path"),Item::command(id("shell-more-options"),"Windows")]),&p,false,false,&Default::default(),None);let Kind::Submenu(second)=&m.items[0].kind else{panic!()};let Kind::Submenu(third)=&second[0].kind else{panic!()};assert_eq!(third,&vec![blocked]);assert_eq!(m.items.last().unwrap().id,id("shell-more-options"));assert!(m.quick.is_none());}

}

#[cfg(test)]mod scene_tests {
 use super::*;
 fn command(k:&str)->Item{Item::command(super::super::ID_BASE+MENU_COMMANDS.iter().position(|s|s.key==k).unwrap() as u64,k)}
 fn source()->Model{let q=["clipboard-cut","clipboard-copy","clipboard-paste","recycle","rename"].map(command);let mut m=Model::plain(vec![command("system-open"),command("system-copy-path"),command("system-properties"),Item::command(super::super::REVEAL_ID,"Reveal"),Item::command(super::super::PREVIEW_ID,"Preview"),Item::command(7_970_000,"Vendor"),command("shell-more-options")]);m.quick=Some(q.into());m}
 #[test]fn topbar_zero_reorder_and_identity(){let mut p=ContextMenuPreferences::default();p.quick_commands=Some(vec![]);assert!(apply(source(),&p,false,false,&Default::default(),None).quick.is_none());p.quick_commands=Some(vec!["rename".into(),"clipboard-cut".into()]);let m=apply(source(),&p,false,false,&Default::default(),None);assert_eq!(m.quick.unwrap().iter().map(|i|i.id).collect::<Vec<_>>(),vec![command("rename").id,command("clipboard-cut").id]);}
 #[test]fn directory_restores_quick_strip_and_properties(){let m=apply(source(),&ContextMenuPreferences::default(),false,false,&Default::default(),None);assert_eq!(m.quick.unwrap().len(),5);assert_eq!(m.items[0].label,"system-open");assert!(m.items.iter().any(|i|i.label=="system-properties"));assert!(!m.items.iter().any(|i|i.label=="clipboard-copy"));}
 #[test]fn index_retains_compact_context_defaults(){let m=apply(source(),&ContextMenuPreferences::default(),true,false,&Default::default(),None);assert!(m.quick.is_none());assert_eq!(m.items[..4].iter().map(|i|i.label.as_str()).collect::<Vec<_>>(),vec!["system-open","system-copy-path","Reveal","Preview"]);}
 #[test]fn explicit_tree_has_priority_in_both_scenes(){let mut p=ContextMenuPreferences::default();let mut t=p.effective_tree().unwrap();let id=t.nodes.iter().find(|n|matches!(&n.kind,fm_settings::context_menu::tree::Kind::Command(k) if k=="clipboard-copy")).unwrap().id;t.hide(id,&p.command_catalog()).unwrap();p.save_tree(t).unwrap();let a=apply(source(),&p,false,false,&Default::default(),None);let b=apply(source(),&p,true,false,&Default::default(),None);assert_eq!(a.quick.as_ref().unwrap().len(),4);assert!(b.quick.is_none());assert!(!a.items.iter().any(|i|i.label=="clipboard-copy"));}
}
