//! Selection paint feedback and bounded freshness of authoritative row flags.
//! No capture, operation authority, window I/O or actor behavior lives here.
use std::{collections::{BTreeMap,HashSet},ops::Range};

pub(crate) fn drag_ready(selection_fresh:bool,selection_pending:bool)->bool{selection_fresh&&!selection_pending}

pub(crate) fn fresh_window(top:usize,page_size:usize,max_pages:usize)->Range<usize>{
    if page_size==0||max_pages==0{return 0..0;}
    let start=top.saturating_sub(page_size)/page_size*page_size;
    start..start.saturating_add(page_size.saturating_mul(max_pages))
}
/// Only callers that accepted an actual inline View or actual Page supply rows.
/// Empty rows prune only. Metadata and retained cache contents cannot mark fresh.
pub(crate) fn commit_fresh_rows(fresh:&mut HashSet<usize>,epoch_changed:bool,
    retained:Range<usize>,rows:impl IntoIterator<Item=usize>,cache_contains:impl Fn(usize)->bool){
    if epoch_changed{fresh.clear();}
    fresh.retain(|index|retained.contains(index)&&cache_contains(*index));
    fresh.extend(rows.into_iter().filter(|index|retained.contains(index)&&cache_contains(*index)));
}

pub(crate) struct Pending<S,K>{scope:S,base_selection_revision:u64,rows:BTreeMap<usize,(K,bool)>}
impl<S:PartialEq,K:PartialEq> Pending<S,K>{
    pub fn new(scope:S,base_selection_revision:u64,rows:BTreeMap<usize,(K,bool)>)->Self{Self{scope,base_selection_revision,rows}}
    pub fn scope(&self)->&S{&self.scope}
    pub fn selected(&self,index:usize,key:&K)->Option<bool>{self.rows.get(&index).filter(|(expected,_)|expected==key).map(|(_,value)|*value)}
    pub fn identities_match(&self,mut matches:impl FnMut(usize,&K)->bool)->bool{self.rows.iter().all(|(index,(key,_))|matches(*index,key))}
    pub fn retain(&self,scope:&S,selection_revision:u64,mut authoritative_fresh:impl FnMut(usize,&K)->bool)->bool{
        if &self.scope!=scope{return false;}
        let advance=selection_revision.wrapping_sub(self.base_selection_revision);
        if advance==0||advance>u64::MAX/2{return true;}
        // A same-number ack need not be our command. Actual same-key inline/Page
        // flags win even when they differ from the prediction. Never write the
        // prediction into cache or wait forever for its booleans to become true.
        advance==1&&!self.rows.iter().all(|(index,(key,_))|authoritative_fresh(*index,key))
    }
}
#[cfg(test)] mod tests{
    use super::*;
    fn pending()->Pending<(u64,u64,u64,u64),(u64,u64)>{Pending::new((10,3,7,22),40,[(0,((100,200),true)),(2,((102,202),false))].into())}
    #[test] fn release_waits_for_real_same_key_freshness_not_a_numeric_ack_or_old_flags(){
        let p=pending();let s=*p.scope();
        assert!(p.retain(&s,40,|_,_|true));assert!(p.retain(&s,39,|_,_|true));
        assert!(p.retain(&s,41,|i,_|i!=2));assert!(!p.retain(&s,41,|_,_|true));
    }
    #[test] fn authoritative_fresh_flags_win_even_when_prediction_is_wrong(){
        let p=pending();let actual=[(0,((100,200),false)),(2,((102,202),true))].into_iter().collect::<BTreeMap<_,_>>();
        assert_eq!(p.selected(0,&(100,200)),Some(true));assert!(!actual[&0].1);
        assert!(p.identities_match(|i,k|actual.get(&i).is_some_and(|(key,_)|key==k)));
        assert!(!p.retain(p.scope(),41,|i,k|actual.get(&i).is_some_and(|(key,_)|key==k)));
        assert_eq!(actual[&0].1,false,"overlay must never overwrite actual flags");
    }
    #[test] fn later_selection_scope_change_or_wrong_identity_cannot_replay_feedback(){
        let p=pending();assert!(!p.retain(p.scope(),42,|_,_|false));
        for changed in [(11,3,7,22),(10,4,7,22),(10,3,8,22),(10,3,7,23)]{assert!(!p.retain(&changed,40,|_,_|false));}
        assert!(!p.identities_match(|i,k|i!=0||*k==(101,200)));
        assert_eq!(p.selected(0,&(101,200)),None);assert_eq!(p.selected(0,&(100,201)),None);
    }
    #[test] fn wrapped_revision_still_requires_actual_next_ack_rows(){
        let p=Pending::new(1,u64::MAX,[(0,(9,true))].into());
        assert!(p.retain(&1,u64::MAX,|_,_|false));assert!(p.retain(&1,0,|_,_|false));
        assert!(!p.retain(&1,0,|_,_|true));assert!(!p.retain(&1,1,|_,_|false));
    }
    #[test] fn new_epoch_marks_only_inline_rows_and_real_later_pages_converge_without_losing_entries(){
        let cache=(0..384).map(|i|(i,format!("retained-entry-{i}"))).collect::<BTreeMap<_,_>>();let before=cache.clone();
        let mut fresh=(0..384).collect::<HashSet<_>>();let keep=fresh_window(0,128,4);
        commit_fresh_rows(&mut fresh,true,keep.clone(),0..128,|i|cache.contains_key(&i));
        assert!(fresh.contains(&0));assert!(!fresh.contains(&200));assert_eq!(cache,before);
        commit_fresh_rows(&mut fresh,false,keep.clone(),128..256,|i|cache.contains_key(&i));
        commit_fresh_rows(&mut fresh,false,keep,256..384,|i|cache.contains_key(&i));
        assert_eq!(fresh.len(),384);assert!(fresh.contains(&383));assert_eq!(cache,before);
    }
    #[test] fn same_epoch_inline_view_preserves_fresh_pages_and_sixty_thousand_indices_stay_bounded(){
        let mut fresh=HashSet::new();commit_fresh_rows(&mut fresh,true,fresh_window(0,128,4),0..384,|_|true);
        commit_fresh_rows(&mut fresh,false,fresh_window(0,128,4),0..20,|_|true);assert!(fresh.contains(&383));
        for top in (0..60000).step_by(128){let window=fresh_window(top,128,4);commit_fresh_rows(&mut fresh,false,window.clone(),window.clone(),|i|i!=top);assert!(fresh.len()<=512);assert!(fresh.iter().all(|i|window.contains(i)));assert!(!fresh.contains(&top));}
        commit_fresh_rows(&mut fresh,true,fresh_window(60000,128,4),std::iter::empty(),|_|true);assert!(fresh.is_empty());
    }
}
