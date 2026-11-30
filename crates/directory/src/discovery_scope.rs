//! A coverage plan owns a logical root, not the actor's entire panel set.
//! Catalog roots are parent-NULL trees; child reconciliation never crosses them.
//! Same-root panels and native aliases are deliberately not independent proofs.
use super::{Catalog,Panel,Reads};
use fm_contracts::{FileId,RowId};
use std::collections::{HashMap,HashSet};

#[derive(Clone,Copy)]
struct Root {session:u64,row:RowId,identity:FileId}
fn unique(roots:&[Root])->HashSet<u64>{
    let mut rows=HashMap::new();let mut ids=HashMap::new();
    for root in roots {*rows.entry(root.row).or_insert(0usize)+=1;*ids.entry(root.identity).or_insert(0usize)+=1;}
    roots.iter().filter(|root|rows[&root.row]==1&&ids[&root.identity]==1).map(|root|root.session).collect()
}
pub(super) fn eligible(c:&Catalog,panels:&HashMap<u64,Panel>,reads:&Reads)->HashSet<u64>{
    // Pending root identity cannot be used to prove that it is not an alias.
    if !reads.opens.is_empty()||!reads.waiting.is_empty(){return HashSet::new();}
    let mut roots=Vec::with_capacity(panels.len());
    for panel in panels.values(){
        let Ok(entry)=c.entry(panel.root)else{return HashSet::new()};
        if !entry.is_dir||entry.is_link||!entry.details.verification.verified()||entry.file.path!=panel.path{return HashSet::new();}
        roots.push(Root{session:panel.ticket.session,row:panel.root,identity:entry.file.id});
    }
    // Bounded by DIRECTORY_PANELS, with no descendant enumeration or O(N) query.
    unique(&roots)
}
pub(super) fn membership_command(panels:&mut HashMap<u64,Panel>){
    // Even an open+close drained in the same actor turn must not evade admission
    // rechecking. A held plan becomes unclean; its existing debt demands repair.
    for panel in panels.values_mut(){if panel.coverage.bounded_scope(){panel.coverage.distrust();}}
}
#[cfg(test)]mod tests{
 use super::*;
 fn root(session:u64,row:i64,volume:u64,object:u64)->Root{Root{session,row:RowId(row),identity:FileId{volume,object}}}
 #[test]fn unrelated_and_ancestor_logical_roots_are_independent(){let roots=[root(1,10,1,20),root(2,11,1,21),root(3,12,2,20)];assert_eq!(unique(&roots),HashSet::from([1,2,3]));}
 #[test]fn shared_catalog_or_native_alias_cannot_own_coverage(){for peer in [root(2,10,1,21),root(2,11,1,20)]{assert!(unique(&[root(1,10,1,20),peer]).is_empty());}}
 #[test]fn alias_does_not_invalidate_unrelated_verified_root(){assert_eq!(unique(&[root(1,10,1,20),root(2,11,1,20),root(3,12,1,22)]),HashSet::from([3]));}
}

pub(super) fn subtree_target(c:&Catalog,panels:&HashMap<u64,Panel>,session:u64,row:RowId)->Option<fm_contracts::LocatedFile>{
    let owner=panels.get(&session)?;
    if row==owner.root||!c.contains(owner.root,row).ok()?{return None;}
    let entry=c.entry(row).ok()?;
    if !entry.is_dir||entry.is_link||matches!(entry.details.verification,fm_contracts::EntryVerification::Failed(_)){return None;}
    for peer in panels.values().filter(|p|p.ticket.session!=session){
        let native=c.entry(peer.root).ok()?;
        if peer.root==row||native.file.id==entry.file.id{return None;}
    }
    Some(entry.file)
}
