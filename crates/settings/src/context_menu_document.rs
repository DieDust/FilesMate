//! Versioned persistence boundary; core tree has no storage or command-dispatch dependencies.
use super::tree::{MenuTree,Node,Kind};
use serde::{Deserialize,Serialize};
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TreeDocument {pub version:u32,pub nodes:Vec<StoredNode>}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoredNode {pub id:u64,pub parent:Option<u64>,pub hidden:bool,pub kind:StoredKind}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(tag="type",content="value",rename_all="snake_case",deny_unknown_fields)]
pub enum StoredKind {Command(String),Group(String),Separator}
impl TreeDocument {
 pub fn from_tree(t:&MenuTree)->Self{Self{version:1,nodes:t.nodes.iter().map(|n|StoredNode{id:n.id,parent:n.parent,hidden:n.hidden,kind:match &n.kind{Kind::Command(k)=>StoredKind::Command(k.clone()),Kind::Group(k)=>StoredKind::Group(k.clone()),Kind::Separator=>StoredKind::Separator}}).collect()}}
 pub fn read(&self,catalog:&std::collections::BTreeSet<String>)->Result<MenuTree,String>{
  if self.version!=1{return Err("Unsupported menu tree version; original settings retained".into());}
  let t=MenuTree{nodes:self.nodes.iter().map(|n|Node{id:n.id,parent:n.parent,hidden:n.hidden,kind:match &n.kind{StoredKind::Command(k)=>Kind::Command(k.clone()),StoredKind::Group(k)=>Kind::Group(k.clone()),StoredKind::Separator=>Kind::Separator}}).collect()};
  t.validate(catalog).map_err(|e|format!("Invalid menu tree: {e:?}"))?;Ok(t)
 }
}
#[cfg(test)]mod tests{
 use super::*;
 fn catalog()->std::collections::BTreeSet<String>{["system-open","system-copy-path","shell-more-options"].into_iter().map(str::to_owned).collect()}
 #[test]fn exact_roundtrip_with_unicode_parent_and_hidden(){let c=catalog();let mut t=super::super::tree::default_tree(&c).unwrap();let id=t.add(Kind::Group("我的操作".into()),None,&c).unwrap();t.hide(id,&c).unwrap();let d=TreeDocument::from_tree(&t);let json=serde_json::to_string(&d).unwrap();let loaded:TreeDocument=serde_json::from_str(&json).unwrap();assert_eq!(loaded.read(&c).unwrap(),t);}
 #[test]fn future_version_and_unknown_fields_fail_without_reset(){let mut d=TreeDocument::from_tree(&MenuTree::default());d.version=2;assert!(d.read(&catalog()).is_err());assert!(serde_json::from_str::<TreeDocument>(r#"{"version":1,"nodes":[],"new_authority":true}"#).is_err());}
 #[test]fn corrupted_parent_is_not_silently_repaired(){let mut d=TreeDocument::from_tree(&super::super::tree::default_tree(&catalog()).unwrap());d.nodes[0].parent=Some(999);assert!(d.read(&catalog()).is_err());}
}
