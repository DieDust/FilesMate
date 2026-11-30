//! Presentation only: every supplied action keeps its identity and capability.
use crate::chrome_ui::model::Item;
const MORE_FILES:u64=73201;
const EXTENSIONS:u64=73200;
pub(super) fn primary(rows:Vec<(&str,Item)>,label:&str)->Vec<Item>{
    let mut common=Vec::new(); let mut other=Vec::new();
    for (key,item) in rows {
        if matches!(key,"system-open"|"system-open-with"|"system-copy-path"|"bookmark-selection"|"system-terminal") {common.push(item);}
        else {other.push(item);}
    }
    if !other.is_empty(){common.push(Item::submenu(MORE_FILES,label,other));}
    common
}
pub(super) fn extensions(direct:bool,rows:Vec<Item>,label:&str,status:&str)->Vec<Item>{
    if direct && !rows.is_empty(){return rows;}
    let rows=if rows.is_empty(){vec![Item::heading(status)]}else{rows};
    vec![Item::submenu(EXTENSIONS,label,rows)]
}
#[cfg(test)] mod compact_tests {
 use super::*; use crate::chrome_ui::model::Kind;
 #[test] fn common_actions_precede_group_without_losing_capabilities(){
  let blocked=Item::command(3,"Move").enabled(false).disabled_reason(Some("blocked".into()));
  let rows=primary(vec![("manage-tags",Item::command(1,"Tags")),("system-copy-path",Item::command(2,"Path")),("move-target",blocked.clone())],"More");
  assert_eq!(rows[0].id,2); let Kind::Submenu(children)=&rows[1].kind else{panic!()};
  assert_eq!(children.len(),2);assert_eq!(children[0].id,1);assert_eq!(children[1],blocked);
 }
 #[test] fn empty_background_does_not_create_fake_file_actions(){assert!(primary(vec![],"More").is_empty());}
 #[test] fn multi_selection_actions_remain_accessible_once(){
  let rows=primary(vec![("manage-tags",Item::command(1,"Tags")),("collect-selection",Item::command(2,"Collect")),("move-target",Item::command(3,"Move"))],"More");
  assert_eq!(rows.len(),1);let Kind::Submenu(children)=&rows[0].kind else{panic!()};assert_eq!(children.iter().map(|x|x.id).collect::<Vec<_>>(),vec![1,2,3]);
 }
 #[test] fn extension_owner_exists_before_and_after_load(){
  let pending=extensions(false,vec![],"Windows","Loading");let ready=extensions(false,vec![Item::command(77,"Vendor")],"Windows","Empty");
  assert_eq!(pending[0].id,ready[0].id);assert!(pending[0].focusable());
  let Kind::Submenu(rows)=&pending[0].kind else{panic!()};assert!(!rows[0].focusable());
  let Kind::Submenu(rows)=&ready[0].kind else{panic!()};assert_eq!(rows[0].id,77);
 }
 #[test] fn explicit_direct_mode_retains_vendor_order(){let rows=vec![Item::command(9,"A"),Item::command(4,"B")];assert_eq!(extensions(true,rows.clone(),"Windows","Loading"),rows);}
}

// Replace status-only placeholders, not commands. Otherwise reconciliation keeps
// an obsolete Loading heading above the authenticated extension snapshot.
pub(super) fn clear_status(items:&mut Vec<Item>,direct_ready:bool){
 if direct_ready {items.retain(|item|item.id!=EXTENSIONS);}
 use crate::chrome_ui::model::Kind;
 for item in items {if item.id==EXTENSIONS {if let Kind::Submenu(rows)=&mut item.kind {rows.retain(|row|!matches!(row.kind,Kind::Heading));}}}
}
#[cfg(test)] mod placeholder_tests{
 use super::*; use crate::chrome_ui::model::Kind;
 #[test]fn clearing_status_preserves_real_disabled_command(){
 let mut rows=extensions(false,vec![Item::heading("Loading"),Item::command(42,"Disabled").enabled(false)],"Windows","");clear_status(&mut rows,false);
 let Kind::Submenu(children)=&rows[0].kind else{panic!()};assert_eq!(children.len(),1);assert_eq!(children[0].id,42);assert!(!children[0].enabled);
 }
}

#[cfg(test)]mod direct_transition_tests{
 use super::*;
 #[test]fn explicit_direct_transition_drops_only_placeholder_wrapper(){
 let mut old=extensions(true,vec![],"Windows","Loading");old.push(Item::command(12,"Properties"));clear_status(&mut old,true);assert_eq!(old.len(),1);assert_eq!(old[0].id,12);
 }
}
