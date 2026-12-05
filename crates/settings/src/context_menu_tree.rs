//! Presentation-only parent/child menu document. Never contains executable commands.
//! The host supplies an allow-listed catalog and retains every runtime capability check.
use super::WINDOWS_EXTENSIONS;
use std::collections::{BTreeMap, BTreeSet};
pub type NodeId = u64;
pub const MAX_NODES: usize = 256;
pub const MAX_DEPTH: usize = 3;
pub const NATIVE_ESCAPE: &str = "shell-more-options";
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind { Command(String), Group(String), Separator }
impl Kind {
    pub fn is_group(&self) -> bool {
        matches!(self, Self::Group(_))
            || matches!(self, Self::Command(key) if key == WINDOWS_EXTENSIONS)
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub id: NodeId,
    pub parent: Option<NodeId>,
    pub hidden: bool,
    pub kind: Kind,
}
/// Vector order is sibling order. Parent links, not visual columns, define ownership.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MenuTree { pub nodes: Vec<Node> }
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error { TooManyNodes, DuplicateId, DuplicateCommand, UnknownCommand, MissingParent,
    CommandParent, Cycle, TooDeep, EmptyLabel, MissingNode, InvalidTarget, ProtectedEscape }
impl MenuTree {
    pub fn validate(&self, catalog: &BTreeSet<String>) -> Result<(), Error> {
        if self.nodes.len() > MAX_NODES { return Err(Error::TooManyNodes); }
        let mut ids=BTreeMap::new(); let mut commands=BTreeSet::new();
        for n in &self.nodes {
            if n.id==0 || n.id>1_000_000 || ids.insert(n.id,n).is_some() {return Err(Error::DuplicateId);}
            match &n.kind {
                Kind::Command(k) => {
                    if !catalog.contains(k) {return Err(Error::UnknownCommand);}
                    if !commands.insert(k) {return Err(Error::DuplicateCommand);}
                    if k==NATIVE_ESCAPE && (n.parent.is_some()||n.hidden) {return Err(Error::ProtectedEscape);}
                }
                Kind::Group(name) if name.trim().is_empty()||name.len()>256||name.chars().any(char::is_control)=>return Err(Error::EmptyLabel),
                _=>{}
            }
        }
        for n in &self.nodes {
            let mut seen=BTreeSet::from([n.id]); let mut parent=n.parent; let mut depth=1;
            while let Some(id)=parent {
                if !seen.insert(id) {return Err(Error::Cycle);}
                let p=ids.get(&id).ok_or(Error::MissingParent)?;
                if !p.kind.is_group(){return Err(Error::CommandParent);}
                depth+=1; if depth>MAX_DEPTH{return Err(Error::TooDeep);}
                parent=p.parent;
            }
            if matches!(&n.kind, Kind::Command(key) if key == WINDOWS_EXTENSIONS) && depth >= MAX_DEPTH {
                return Err(Error::TooDeep);
            }
        }
        Ok(())
    }
    /// Exact direct children only. A hidden parent hides its subtree, without losing it.
    pub fn children(&self,parent:Option<NodeId>)->Vec<&Node>{
        self.nodes.iter().filter(|n|n.parent==parent&&!n.hidden).collect()
    }
    pub fn hidden_roots(&self)->Vec<&Node>{self.nodes.iter().filter(|n|n.hidden).collect()}
    /// Atomic move. `before` must name a sibling in the destination. Cancelled drags call nothing.
    pub fn move_node(&mut self,id:NodeId,parent:Option<NodeId>,before:Option<NodeId>,catalog:&BTreeSet<String>)->Result<(),Error>{
        self.validate(catalog)?;
        if parent==Some(id)||before==Some(id){return Err(Error::InvalidTarget);}
        let mut next=self.clone();
        let index=next.nodes.iter().position(|n|n.id==id).ok_or(Error::MissingNode)?;
        if matches!(&next.nodes[index].kind,Kind::Command(k) if k==NATIVE_ESCAPE){return Err(Error::ProtectedEscape);}
        let mut node=next.nodes.remove(index);node.parent=parent;node.hidden=false;
        let index=match before {
            Some(before)=>next.nodes.iter().position(|n|n.id==before&&n.parent==parent&&!n.hidden).ok_or(Error::InvalidTarget)?,
            None=>next.nodes.iter().rposition(|n|n.parent==parent).map(|i|i+1).unwrap_or(next.nodes.len()),
        };
        next.nodes.insert(index,node);next.validate(catalog)?;*self=next;Ok(())
    }
    pub fn hide(&mut self,id:NodeId,catalog:&BTreeSet<String>)->Result<(),Error>{
        let mut next=self.clone();let n=next.nodes.iter_mut().find(|n|n.id==id).ok_or(Error::MissingNode)?;
        n.hidden=true;next.validate(catalog)?;*self=next;Ok(())
    }
    pub fn rename_group(&mut self,id:NodeId,label:String,catalog:&BTreeSet<String>)->Result<(),Error>{
        let mut next=self.clone();let n=next.nodes.iter_mut().find(|n|n.id==id).ok_or(Error::MissingNode)?;
        if !matches!(n.kind,Kind::Group(_)){return Err(Error::InvalidTarget);}
        n.kind=Kind::Group(label);next.validate(catalog)?;*self=next;Ok(())
    }
    pub fn add(&mut self,kind:Kind,parent:Option<NodeId>,catalog:&BTreeSet<String>)->Result<NodeId,Error>{
        let mut next=self.clone();let id=self.nodes.iter().map(|n|n.id).max().unwrap_or(0).checked_add(1).ok_or(Error::TooManyNodes)?;
        next.nodes.push(Node{id,parent,hidden:false,kind});next.validate(catalog)?;*self=next;Ok(id)
    }
    /// A column is the selected parent's actual child list, never all nodes at a depth.
    pub fn branch_columns(&self,path:&[NodeId])->Vec<Vec<&Node>>{
        let mut columns=vec![self.children(None)];let mut parent=None;
        for id in path.iter().take(MAX_DEPTH-1){
            if !self.nodes.iter().any(|n|n.id==*id&&n.parent==parent&&!n.hidden&&n.kind.is_group()){break;}
            parent=Some(*id);columns.push(self.children(parent));
        }columns
    }
    /// Schema-v1 flat levels migrate to explicit group parents without losing hidden commands.
    pub fn from_legacy(entries:&[(String,u8)],catalog:&BTreeSet<String>)->Result<Self,Error>{
        let mut tree=Self::default();
        let second=tree.add(Kind::Group("更多操作".into()),None,catalog)?;
        let third=tree.add(Kind::Group("其他操作".into()),Some(second),catalog)?;
        for (key,level) in entries {
            let parent=match level {0|3=>None,1=>Some(second),2=>Some(third),_=>return Err(Error::InvalidTarget)};
            let id=tree.add(Kind::Command(key.clone()),parent,catalog)?;
            if *level==3 {tree.hide(id,catalog)?;}
        }Ok(tree)
    }
}
/// A menu row is a captured capability, not a key-to-command dispatcher.
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Capability { pub key:String,pub dispatch_id:u64,pub enabled:bool,pub reason:Option<String> }
#[derive(Clone,Debug,PartialEq,Eq)]
pub enum Row { Command(Capability), Group{node:NodeId,label:String,children:Vec<Row>}, Separator }
/// Shared directory/search presentation. Missing capabilities are omitted, never fabricated.
/// The caller's command map retains identity/session/selection validation at activation time.
pub fn project(tree:&MenuTree,capabilities:&BTreeMap<String,Capability>)->Vec<Row>{
    fn visit(tree:&MenuTree,parent:Option<NodeId>,caps:&BTreeMap<String,Capability>,depth:usize)->Vec<Row>{
        if depth>MAX_DEPTH{return vec![];}
        let mut out=Vec::new();
        for n in tree.children(parent){match &n.kind{
            Kind::Command(key)=>if let Some(c)=caps.get(key){out.push(Row::Command(c.clone()));},
            Kind::Group(label)=>{let children=visit(tree,Some(n.id),caps,depth+1);if !children.is_empty(){out.push(Row::Group{node:n.id,label:label.clone(),children});}},
            Kind::Separator=>if !out.is_empty()&&!matches!(out.last(),Some(Row::Separator)){out.push(Row::Separator);},
        }}
        while matches!(out.last(),Some(Row::Separator)){out.pop();}out
    }visit(tree,None,capabilities,1)
}
/// Shared default root order; directory callers may add their contextual quick strip separately.
/// Additional native and file commands belong to one explicit More group.
pub fn indexed_default_tree(catalog:&BTreeSet<String>)->Result<MenuTree,Error> {
    let mut t=MenuTree::default();
    for key in ["system-open","system-copy-path","system-reveal","system-preview"]{
        if catalog.contains(key){t.add(Kind::Command(key.into()),None,catalog)?;}
    }
    let more=t.add(Kind::Group("更多操作".into()),None,catalog)?;
    for key in catalog.iter().filter(|k|!matches!(k.as_str(),"system-open"|"system-copy-path"|"system-reveal"|"system-preview"|NATIVE_ESCAPE)){
        let id=t.add(Kind::Command(key.clone()),Some(more),catalog)?;
        if key==super::SEARCH_COMMANDS {t.hide(id,catalog)?;}
    }
    if catalog.contains(NATIVE_ESCAPE){t.add(Kind::Command(NATIVE_ESCAPE.into()),None,catalog)?;}
    Ok(t)
}
/// Full ordinary-file default. User documents override this presentation unchanged.
pub fn default_tree(catalog:&BTreeSet<String>)->Result<MenuTree,Error> {
    let mut t=MenuTree::default();
    for key in ["clipboard-cut","clipboard-copy","clipboard-paste","recycle","rename",
        "system-open","system-open-with","system-copy-path","bookmark-selection","system-terminal"] {
        if catalog.contains(key){t.add(Kind::Command(key.into()),None,catalog)?;}
    }
    let more=t.add(Kind::Group("更多操作".into()),None,catalog)?;
    let extension_group = catalog.contains(WINDOWS_EXTENSIONS)
        .then(|| t.add(Kind::Command(WINDOWS_EXTENSIONS.into()), None, catalog)).transpose()?;
    for key in catalog {
        if matches!(key.as_str(), NATIVE_ESCAPE|"system-properties"|super::COMPRESS_COPY|WINDOWS_EXTENSIONS)
            || t.nodes.iter().any(|n|matches!(&n.kind,Kind::Command(k)if k==key)){continue;}
        let parent = if key.starts_with("shell:") { extension_group.unwrap_or(more) } else { more };
        let id=t.add(Kind::Command(key.clone()),Some(parent),catalog)?;
        if key==super::SEARCH_COMMANDS {t.hide(id,catalog)?;}
    }
    for key in ["system-properties",super::COMPRESS_COPY,NATIVE_ESCAPE] {
        if catalog.contains(key){t.add(Kind::Command(key.into()),None,catalog)?;}
    }
    if let Some(group) = extension_group {
        let full_menu = t.nodes.iter().find(|node| matches!(&node.kind, Kind::Command(key) if key == NATIVE_ESCAPE))
            .map(|node| node.id);
        t.move_node(group, None, full_menu, catalog)?;
    }
    Ok(t)
}
#[cfg(test)]mod tests{
 use super::*;
 fn cat()->BTreeSet<String>{["system-open","system-copy-path","system-reveal","system-preview","clipboard-copy",NATIVE_ESCAPE].into_iter().map(str::to_owned).collect()}
 fn group(t:&mut MenuTree,parent:Option<NodeId>)->NodeId{t.add(Kind::Group("Group".into()),parent,&cat()).unwrap()}
 #[test]fn columns_follow_actual_selected_parent(){let mut t=MenuTree::default();let a=group(&mut t,None);let b=group(&mut t,None);let x=t.add(Kind::Command("system-open".into()),Some(a),&cat()).unwrap();let y=t.add(Kind::Command("system-copy-path".into()),Some(b),&cat()).unwrap();assert_eq!(t.branch_columns(&[a])[1][0].id,x);assert_eq!(t.branch_columns(&[b])[1][0].id,y);assert_eq!(t.branch_columns(&[x]).len(),1);}
 #[test]fn moving_group_to_descendant_is_atomic(){let mut t=MenuTree::default();let a=group(&mut t,None);let b=group(&mut t,Some(a));let saved=t.clone();assert!(t.move_node(a,Some(b),None,&cat()).is_err());assert_eq!(t,saved);}
 #[test]fn subtree_move_depth_is_checked(){let mut t=MenuTree::default();let a=group(&mut t,None);let b=group(&mut t,Some(a));t.add(Kind::Command("system-open".into()),Some(b),&cat()).unwrap();let c=group(&mut t,None);let saved=t.clone();assert_eq!(t.move_node(a,Some(c),None,&cat()),Err(Error::TooDeep));assert_eq!(t,saved);}
 #[test]fn same_parent_reorder_and_cross_parent_move(){let mut t=MenuTree::default();let a=group(&mut t,None);let b=group(&mut t,None);let x=t.add(Kind::Command("system-open".into()),Some(a),&cat()).unwrap();let y=t.add(Kind::Command("system-copy-path".into()),Some(a),&cat()).unwrap();t.move_node(y,Some(a),Some(x),&cat()).unwrap();assert_eq!(t.children(Some(a)).iter().map(|n|n.id).collect::<Vec<_>>(),vec![y,x]);t.move_node(y,Some(b),None,&cat()).unwrap();assert_eq!(t.children(Some(b))[0].id,y);}
 #[test]fn hiding_group_retains_subtree_and_restore(){let mut t=MenuTree::default();let a=group(&mut t,None);let x=t.add(Kind::Command("system-open".into()),Some(a),&cat()).unwrap();t.hide(a,&cat()).unwrap();assert!(t.children(None).is_empty());assert_eq!(t.nodes.len(),2);t.move_node(a,None,None,&cat()).unwrap();assert_eq!(t.branch_columns(&[a])[1][0].id,x);}
 #[test]fn reject_unknown_duplicate_and_invalid_parent(){let mut t=MenuTree::default();assert_eq!(t.add(Kind::Command("run:anything".into()),None,&cat()),Err(Error::UnknownCommand));let x=t.add(Kind::Command("system-open".into()),None,&cat()).unwrap();assert_eq!(t.add(Kind::Command("system-open".into()),None,&cat()),Err(Error::DuplicateCommand));assert_eq!(t.add(Kind::Command("system-copy-path".into()),Some(x),&cat()),Err(Error::CommandParent));assert_eq!(t.move_node(x,Some(999),None,&cat()),Err(Error::MissingParent));}
 #[test]fn native_escape_remains_root_and_visible(){let mut t=default_tree(&cat()).unwrap();let id=t.nodes.iter().find(|n|matches!(&n.kind,Kind::Command(k)if k==NATIVE_ESCAPE)).unwrap().id;let old=t.clone();assert_eq!(t.hide(id,&cat()),Err(Error::ProtectedEscape));assert_eq!(t.move_node(id,None,None,&cat()),Err(Error::ProtectedEscape));assert_eq!(t,old);}
 #[test]fn old_flat_layout_migrates_losslessly(){let entries=vec![("system-open".into(),0),("system-copy-path".into(),2),("system-preview".into(),3)];let t=MenuTree::from_legacy(&entries,&cat()).unwrap();assert_eq!(t.hidden_roots().len(),1);assert!(matches!(&t.children(None)[1].kind,Kind::Command(k)if k=="system-open"));assert_eq!(t.nodes.len(),5);t.validate(&cat()).unwrap();}
 #[test]fn projection_preserves_disabled_captured_dispatch(){let t=default_tree(&cat()).unwrap();let cap=Capability{key:"system-open".into(),dispatch_id:934,enabled:false,reason:Some("identity changed".into())};let caps=BTreeMap::from([(cap.key.clone(),cap.clone())]);assert_eq!(project(&t,&caps),vec![Row::Command(cap)]);}
 #[test]fn indexed_defaults_have_requested_order(){let c=cat();let t=indexed_default_tree(&c).unwrap();let caps=c.iter().enumerate().map(|(i,k)|(k.clone(),Capability{key:k.clone(),dispatch_id:i as u64,enabled:true,reason:None})).collect();let rows=project(&t,&caps);let keys=rows.iter().take(4).map(|r|match r{Row::Command(c)=>c.key.as_str(),_=>panic!()}).collect::<Vec<_>>();assert_eq!(keys,vec!["system-open","system-copy-path","system-reveal","system-preview"]);assert!(matches!(&rows[4],Row::Group{label,..}if label=="更多操作"));}
 #[test]fn rename_group_invalid_label_is_atomic(){let mut t=MenuTree::default();let id=group(&mut t,None);let old=t.clone();assert_eq!(t.rename_group(id,"\n".into(),&cat()),Err(Error::EmptyLabel));assert_eq!(t,old);t.rename_group(id,"我的工具".into(),&cat()).unwrap();}
 #[test]fn oversized_catalog_returns_error_not_panic(){let c=(0..300).map(|i|format!("shell:{i}")).collect();assert_eq!(default_tree(&c),Err(Error::TooManyNodes));}
 #[test]fn stale_sibling_drop_does_not_change_document(){let mut t=default_tree(&cat()).unwrap();let old=t.clone();let id=t.nodes.iter().find(|n|matches!(&n.kind,Kind::Command(k)if k=="system-open")).unwrap().id;assert_eq!(t.move_node(id,None,Some(999),&cat()),Err(Error::InvalidTarget));assert_eq!(t,old);}
 #[test]fn migration_unknown_command_is_explicit_error(){assert_eq!(MenuTree::from_legacy(&[("future-command".into(),0)],&cat()),Err(Error::UnknownCommand));}

}

#[cfg(test)] mod separator_editor_tests {
 use super::*;
 fn catalog()->BTreeSet<String>{["system-open","system-preview",NATIVE_ESCAPE].into_iter().map(str::to_owned).collect()}
 #[test] fn separator_can_move_hide_and_restore_in_real_parent_branch(){
  let c=catalog();let mut t=default_tree(&c).unwrap();
  let g=t.add(Kind::Group("Tools".into()),None,&c).unwrap();
  let sub=t.add(Kind::Group("Nested".into()),Some(g),&c).unwrap();
  let sep=t.add(Kind::Separator,Some(sub),&c).unwrap();
  assert!(t.branch_columns(&[g,sub])[2].iter().any(|n|n.id==sep));
  t.hide(sep,&c).unwrap();assert!(t.children(Some(sub)).is_empty());
  t.move_node(sep,Some(g),Some(sub),&c).unwrap();assert_eq!(t.children(Some(g))[0].id,sep);
  t.move_node(sep,None,Some(g),&c).unwrap();assert_eq!(t.children(None).iter().position(|n|n.id==sep).unwrap()+1,t.children(None).iter().position(|n|n.id==g).unwrap());
 }
 #[test] fn separator_projection_is_lightweight_and_never_an_action(){
  let c=catalog();let mut t=MenuTree::default();
  t.add(Kind::Separator,None,&c).unwrap();
  t.add(Kind::Command("system-open".into()),None,&c).unwrap();
  t.add(Kind::Separator,None,&c).unwrap();t.add(Kind::Separator,None,&c).unwrap();
  t.add(Kind::Command("system-preview".into()),None,&c).unwrap();
  t.add(Kind::Separator,None,&c).unwrap();
  let caps=["system-open","system-preview"].into_iter().enumerate().map(|(i,k)|(k.into(),Capability{key:k.into(),dispatch_id:i as u64,enabled:true,reason:None})).collect();
  let rows=project(&t,&caps);assert_eq!(rows.len(),3);assert!(matches!(rows[1],Row::Separator));assert!(matches!(rows[0],Row::Command(_)));assert!(matches!(rows[2],Row::Command(_)));
 }
}
