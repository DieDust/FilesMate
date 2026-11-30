//! Native subscription is a superset. Filter only ordinary, fully named events
//! against an actor-published union of logical interests before queue admission.
//! No filesystem reads, identity caches, native loss suppression or IO callbacks.
use std::{collections::{HashMap,HashSet},path::{Path,PathBuf},time::{Instant,Duration}};
use fm_contracts::{Ticket,LocatedFile};
use super::scope;

#[derive(Clone)]
pub(crate) struct Owner {
    pub ticket:Ticket,pub memory_revision:u64,pub root:LocatedFile,
    shallow:HashSet<String>,recursive:HashSet<String>,ancestors:HashSet<String>,wide:bool,bytes:usize,
}
fn parents(key:&str)->impl Iterator<Item=&str> {
    std::iter::successors(Some(key),|p|p.rsplit_once('/').map(|(head,_)|head).filter(|s|!s.is_empty()))
}
impl Owner {
    pub(crate) fn new(ticket:Ticket,memory_revision:u64,root:LocatedFile,wide:bool,paths:Vec<PathBuf>,intent:Option<(PathBuf,bool)>)->Self {
        let mut s=Self{ticket,memory_revision,root,shallow:HashSet::new(),recursive:HashSet::new(),ancestors:HashSet::new(),wide,bytes:0};
        let root=s.root.path.clone();s.add(&root,false);
        for path in paths{s.add(&path,false);}
        if let Some((path,recursive))=intent{s.add(&path,recursive);}
        s
    }
    fn add(&mut self,path:&Path,recursive:bool) {
        if self.wide{return;}
        if !scope::covered(&self.root.path,true,path){self.wide=true;return;}
        let key=scope::key(path);
        if self.shallow.len()+self.recursive.len()>8192 {self.broaden();return;}
        for parent in parents(&key){if self.ancestors.insert(parent.to_owned()){self.bytes+=parent.len()+128;}}
        let set=if recursive{&mut self.recursive}else{&mut self.shallow};
        if set.insert(key.clone()){self.bytes+=key.len()+128;}
        if self.bytes>4*1024*1024{self.broaden();}
    }
    fn broaden(&mut self){self.wide=true;self.shallow.clear();self.recursive.clear();self.ancestors.clear();self.bytes=0;}
    fn permits(&self,key:&str)->bool {
        self.wide||self.shallow.contains(key)||self.ancestors.contains(key)
            || key.rsplit_once('/').is_some_and(|(parent,_)|self.shallow.contains(parent))
            || parents(key).any(|p|self.recursive.contains(p))
    }
    fn boundary(&self,key:&str)->bool {self.ancestors.contains(key)}
}

#[derive(Clone,Copy,Debug)]
pub(crate) enum Loss {NativeRescan,NativeError,Oversized,QueueFull,Disconnected}
#[derive(Default,Clone)]
struct Counts {seen:u64,accepted:u64,filtered_uninterested:u64,unknown_paths:u64,boundary_fallbacks:u64,
    native_rescan:u64,native_error:u64,oversized:u64,queue_full:u64,disconnected:u64}
impl Counts {fn json(&self)->serde_json::Value{serde_json::json!({"seen":self.seen,"accepted":self.accepted,"filtered_uninterested":self.filtered_uninterested,"unknown_paths":self.unknown_paths,"boundary_fallbacks":self.boundary_fallbacks,"native_rescan":self.native_rescan,"native_error":self.native_error,"oversized":self.oversized,"queue_full":self.queue_full,"disconnected":self.disconnected})}}
#[derive(Default,Clone)]
struct RootLoss {native_rescan:u64,native_error:u64,oversized:u64,queue_full:u64,disconnected:u64}
impl RootLoss {fn json(&self)->serde_json::Value{serde_json::json!({"native_rescan":self.native_rescan,"native_error":self.native_error,"oversized":self.oversized,"queue_full":self.queue_full,"disconnected":self.disconnected})}}
#[derive(Default)]
pub(crate) struct State {
    enabled:bool,dirty:bool,revision:u64,owners:HashMap<u64,Owner>,
    intents:HashMap<u64,(Ticket,PathBuf,bool)>,uncertain:HashSet<PathBuf>,
    counts:Counts,root_losses:HashMap<PathBuf,RootLoss>,last_report:Option<Instant>,
}
impl State {
    pub(crate) fn begin(&mut self)->u64{self.enabled=true;self.dirty=true;self.revision=self.revision.wrapping_add(1);self.revision}
    pub(crate) fn pending(&self)->Option<u64>{(self.enabled&&self.dirty).then_some(self.revision)}
    pub(crate) fn publish(&mut self,revision:u64,owners:Vec<Owner>)->bool {
        if self.revision!=revision{return false;}
        let mut ids=HashMap::new();let aliases=owners.iter().any(|o|ids.insert(o.root.id,scope::key(&o.root.path)).is_some_and(|old|old!=scope::key(&o.root.path)));
        let over_budget=owners.iter().map(|o|o.bytes).sum::<usize>()>32*1024*1024;
        self.owners=owners.into_iter().map(|mut o|{if aliases||over_budget{o.broaden();}(o.ticket.session,o)}).collect();
        self.intents.retain(|id,(ticket,_,_)|self.owners.get(id).is_some_and(|o|o.ticket==*ticket));
        self.dirty=false;true
    }
    pub(crate) fn intent(&mut self,ticket:Ticket,path:PathBuf,recursive:bool,collapse:bool) {
        if collapse {self.intents.remove(&ticket.session);}else{self.intents.insert(ticket.session,(ticket,path,recursive));}
    }
    pub(crate) fn get_intent(&self,ticket:Ticket)->Option<(PathBuf,bool)> {
        self.intents.get(&ticket.session).filter(|(t,_,_)|*t==ticket).map(|(_,p,r)|(p.clone(),*r))
    }
    pub(crate) fn add_admitted(&mut self,ticket:Ticket,memory_revision:u64,path:&Path,recursive:bool) {
        if self.dirty{return;}
        if let Some(owner)=self.owners.get_mut(&ticket.session).filter(|o|o.ticket==ticket&&o.memory_revision==memory_revision){owner.add(path,recursive);}
    }
    pub(crate) fn unwatch(&mut self,path:&Path){self.uncertain.remove(path);}
    pub(crate) fn mark_uncertain(&mut self,paths:impl IntoIterator<Item=PathBuf>){self.uncertain.extend(paths);}
    pub(crate) fn admit(&mut self,wanted:&HashMap<PathBuf,bool>,paths:&[PathBuf],boundary:bool,native_gap:bool)->bool {
        self.counts.seen+=1;
        let unknown=paths.is_empty();if unknown{self.counts.unknown_paths+=1;}
        let accept= !self.enabled||self.dirty||native_gap||unknown
            || self.uncertain.iter().any(|r|paths.iter().any(|p|scope::covered(r,true,p)))
            || self.owners.values().any(|o|paths.iter().any(|p|o.permits(&scope::key(p))));
        if !accept{self.counts.filtered_uninterested+=1;return false;}
        self.counts.accepted+=1;
        if boundary&&paths.iter().any(|p|self.owners.values().any(|o|o.boundary(&scope::key(p)))) {
            // A watched logical directory may have moved, been replaced or vanished.
            // Do not republish a catalog-only old path as proof. Retain wide native
            // coverage until this native root is actually retired/unwatched.
            let roots=scope::lost_roots(wanted,paths,true);self.uncertain.extend(roots);self.counts.boundary_fallbacks+=1;
        }
        true
    }
    pub(crate) fn loss(&mut self,wanted:&HashMap<PathBuf,bool>,paths:&[PathBuf],cause:Loss) {
        let mut related=scope::lost_roots(wanted,paths,true);
        if related.is_empty(){related.extend(wanted.keys().cloned());}
        self.uncertain.extend(related.iter().cloned());
        match cause{Loss::NativeRescan=>self.counts.native_rescan+=1,Loss::NativeError=>self.counts.native_error+=1,Loss::Oversized=>self.counts.oversized+=1,Loss::QueueFull=>self.counts.queue_full+=1,Loss::Disconnected=>self.counts.disconnected+=1}
        for root in related{let r=self.root_losses.entry(root).or_default();match cause{Loss::NativeRescan=>r.native_rescan+=1,Loss::NativeError=>r.native_error+=1,Loss::Oversized=>r.oversized+=1,Loss::QueueFull=>r.queue_full+=1,Loss::Disconnected=>r.disconnected+=1}}
    }
    pub(crate) fn report(&mut self,force:bool)->Option<serde_json::Value> {
        if !force&&self.last_report.is_some_and(|t|t.elapsed()<Duration::from_secs(1)){return None;}
        self.last_report=Some(Instant::now());
        Some(serde_json::json!({"cumulative":self.counts.json(),"root_loss_sources":self.root_losses.iter().map(|(p,n)|serde_json::json!({"root":p,"counts":n.json()})).collect::<Vec<_>>(),"interest_owners":self.owners.len(),"interest_revision":self.revision,"transition_wide":self.dirty,"uncertain_native_roots":self.uncertain,"statistics_are_cumulative":true}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;use fm_contracts::{Lane,FileId};
    fn ticket(id:u64,g:u64)->Ticket{Ticket{session:id,lane:Lane::Directory,generation:g}}
    fn owner(id:u64,g:u64,root:&str,scopes:&[&str],recursive:Option<&str>)->Owner {
        Owner::new(ticket(id,g),3,LocatedFile{id:FileId{volume:1,object:id},path:root.into()},false,scopes.iter().map(PathBuf::from).collect(),recursive.map(|p|(p.into(),true)))
    }
    fn scopes()->HashMap<PathBuf,bool>{HashMap::from([(PathBuf::from("E:/"),true)])}
    fn ready()->State{let mut s=State::default();let rev=s.begin();assert!(s.publish(rev,vec![owner(1,1,"E:/",&["E:/games","E:/games/mc"],Some("E:/games/mc/world"))]));s}
    #[test]fn flood_outside_expansion_never_fills_actor_queue(){
        let mut s=ready();let(tx,rx)=std::sync::mpsc::sync_channel(1);
        for n in 0..10000{let p=vec![format!("E:/unexpanded/render/{n}.png").into()];if s.admit(&scopes(),&p,false,false){tx.try_send(p).expect("uninterested event filled bounded queue");}}
        let p=vec![PathBuf::from("E:/games/mc/world/region/new.mca")];assert!(s.admit(&scopes(),&p,false,false));tx.try_send(p.clone()).unwrap();assert_eq!(rx.try_recv().unwrap(),p);assert_eq!(s.counts.filtered_uninterested,10000);
    }
    #[test]fn bare_native_scope_red_control_fills_queue(){
        let mut s=State::default();let(tx,_rx)=std::sync::mpsc::sync_channel(1);
        for n in 0..2{let p=vec![format!("E:/unexpanded/{n}").into()];assert!(s.admit(&scopes(),&p,false,false));if tx.try_send(p).is_err(){s.loss(&scopes(),&[],Loss::QueueFull);}}
        assert_eq!(s.counts.queue_full,1);
    }
    #[test]fn direct_children_and_target_changes_pass_unknown_sibling_deep_does_not(){
        let mut s=ready();for p in ["E:/new-root-file","E:/games/renamed-dir","E:/games/mc/new-dir","E:/games/mc/world/deep/new-file"]{assert!(s.admit(&scopes(),&[p.into()],false,false),"{p}");}
        for p in ["E:/other/deep/file","E:/games/unknown/deep/file","E:/games/mc/world2/file"]{assert!(!s.admit(&scopes(),&[p.into()],false,false),"{p}");}
    }
    #[test]fn mixed_rename_keeps_both_endpoints_and_boundary_move_becomes_wide(){
        let mut s=ready();let paths=vec![PathBuf::from("E:/games/mc/world/a"),PathBuf::from("E:/other/moved")];assert!(s.admit(&scopes(),&paths,true,false));assert_eq!(paths.len(),2);
        assert!(s.admit(&scopes(),&["E:/games/mc".into(),"E:/moved".into()],true,false));assert!(s.admit(&scopes(),&["E:/moved/world/late-file".into()],false,false));
        let rev=s.begin();s.publish(rev,vec![owner(1,1,"E:/",&[],None)]);assert!(s.admit(&scopes(),&["E:/moved/world/still-unresolved".into()],false,false),"catalog-only publication must not clear uncertainty");
    }
    #[test]fn ancestor_remove_root_replace_and_pathless_native_loss_are_never_hidden(){
        let mut s=ready();assert!(s.admit(&scopes(),&["E:/games".into()],true,false));assert!(s.admit(&scopes(),&[],false,false));assert!(s.admit(&scopes(),&["E:/unrelated".into()],false,true));s.loss(&scopes(),&[],Loss::NativeRescan);assert_eq!(s.counts.native_rescan,1);assert!(s.uncertain.contains(Path::new("E:/")));
    }
    #[test]fn multiple_panels_union_and_close_removes_only_its_interest(){
        let mut s=ready();let rev=s.begin();s.publish(rev,vec![owner(1,1,"E:/",&[],Some("E:/games")),owner(2,1,"E:/",&[],Some("E:/work"))]);assert!(s.admit(&scopes(),&["E:/work/deep/a".into()],false,false));
        let rev=s.begin();s.publish(rev,vec![owner(1,1,"E:/",&[],Some("E:/games"))]);assert!(!s.admit(&scopes(),&["E:/work/deep/a".into()],false,false));assert!(s.admit(&scopes(),&["E:/games/deep/a".into()],false,false));
    }
    #[test]fn transition_new_expand_old_publish_and_late_admission_obey_revision(){
        let mut s=ready();let a=s.begin();assert!(s.admit(&scopes(),&["E:/new/deep/change-before-scan".into()],false,false));let b=s.begin();assert!(!s.publish(a,vec![owner(1,1,"E:/",&[],None)]));assert!(s.publish(b,vec![owner(1,2,"E:/",&[],Some("E:/new"))]));
        s.add_admitted(ticket(1,1),3,Path::new("E:/stale"),true);assert!(!s.admit(&scopes(),&["E:/stale/deep/event".into()],false,false));assert!(s.admit(&scopes(),&["E:/new/deep/event".into()],false,false));
        s.add_admitted(ticket(1,2),2,Path::new("E:/wrong-memory"),true);assert!(!s.admit(&scopes(),&["E:/wrong-memory/deep/event".into()],false,false));
    }
    #[test]fn new_scan_directory_is_added_before_io_and_collapse_drops_old_all_intent(){
        let mut s=ready();s.add_admitted(ticket(1,1),3,Path::new("E:/another/known"),false);assert!(s.admit(&scopes(),&["E:/another/known/new-file".into()],false,false));
        let rev=s.begin();s.publish(rev,vec![owner(1,1,"E:/",&["E:/games"],None)]);assert!(!s.admit(&scopes(),&["E:/games/mc/world/new-file".into()],false,false));assert!(s.admit(&scopes(),&["E:/games/child".into()],false,false));
    }
    #[test]fn collapsed_cached_members_still_invalidate_before_reuse(){
        let mut s=ready();let rev=s.begin();s.publish(rev,vec![owner(1,1,"E:/",&["E:/games","E:/games/mc/world/known-cached"],None)]);assert!(s.admit(&scopes(),&["E:/games/mc/world/known-cached/new-file".into()],false,false));assert!(!s.admit(&scopes(),&["E:/never-read/deep/new-file".into()],false,false));
    }
    #[test]fn alias_identity_and_outside_lexical_binding_fall_back_to_native_coverage(){
        let mut s=ready();let a=owner(1,1,"E:/alias-a",&[],None);let mut b=owner(2,1,"E:/alias-b",&[],None);b.root.id=a.root.id;let rev=s.begin();s.publish(rev,vec![a,b]);assert!(s.admit(&scopes(),&["E:/unresolved-alias/new-file".into()],false,false));
        let mut s=State::default();let rev=s.begin();s.publish(rev,vec![owner(1,1,"E:/alias",&["E:/native-target"],None)]);assert!(s.admit(&scopes(),&["E:/native-target/deep/new-file".into()],false,false));
    }
    #[test]fn native_and_queue_loss_sources_are_distinct_and_both_conservative(){
        let mut s=ready();for cause in [Loss::NativeRescan,Loss::NativeError,Loss::Oversized,Loss::QueueFull,Loss::Disconnected]{s.loss(&scopes(),&["E:/games/mc/world/a".into()],cause);}
        assert_eq!(s.counts.native_rescan,1);assert_eq!(s.counts.native_error,1);assert_eq!(s.counts.oversized,1);assert_eq!(s.counts.queue_full,1);assert_eq!(s.counts.disconnected,1);assert!(s.admit(&scopes(),&["E:/any/deep/event".into()],false,false));
        let r=&s.root_losses[Path::new("E:/")];assert_eq!(r.queue_full,1);assert_eq!(r.native_rescan,1);
    }
    #[test]fn case_unc_extended_names_and_subtree_prefix_boundaries_use_existing_policy(){
        let mut s=ready();assert!(s.admit(&scopes(),&[r"\\?\e:\GAMES\mc\WORLD\deep\a".into()],false,false));assert!(!s.admit(&scopes(),&["E:/games/mc/world-other/deep/a".into()],false,false));
        let owner=owner(1,1,r"\\server\share",&[r"\\server\share\one"],None);assert!(owner.permits(&scope::key(Path::new(r"\\?\UNC\server\share\one\file"))));
    }
    #[test]fn interest_memory_budget_falls_back_instead_of_dropping_changes(){
        let paths=(0..9000).map(|n|PathBuf::from(format!("E:/games/{n}"))).collect();let mut s=State::default();let rev=s.begin();s.publish(rev,vec![Owner::new(ticket(1,1),3,LocatedFile{id:FileId{volume:1,object:1},path:"E:/".into()},false,paths,None)]);assert!(s.admit(&scopes(),&["E:/otherwise/unlisted/deep/file".into()],false,false));
    }
}
