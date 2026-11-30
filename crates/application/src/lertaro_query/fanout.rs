//! Bounded per-source revision vectors and monotonic opaque tokens.
//! A token is never a substitute for source identity or authority.
use std::collections::VecDeque;
#[derive(Clone,Debug,PartialEq,Eq)]
pub(super) struct Stamp { pub source:String, pub revision:u64, pub live:bool }
#[derive(Default)]
pub(super) struct History { observed:Vec<Stamp>, status_token:u64, next:u64, batches:VecDeque<(u64,Vec<Stamp>)> }
impl History {
 fn normalized(mut v:Vec<Stamp>)->Result<Vec<Stamp>,String>{
  if v.is_empty()||v.len()>26{return Err("No active sources or source budget exceeded".into())}
  v.sort_by(|a,b|a.source.cmp(&b.source));
  if v.windows(2).any(|w|w[0].source==w[1].source){return Err("Duplicate source identity".into())}Ok(v)
 }
 pub fn clear(&mut self){self.observed.clear();self.status_token=0;self.batches.clear();}
 fn allocate(&mut self,v:Vec<Stamp>)->Result<u64,String>{
  self.next=self.next.checked_add(1).ok_or("Aggregate token exhausted")?;let token=self.next;
  self.batches.push_back((token,v));if self.batches.len()>256{self.batches.pop_front();}Ok(token)
 }
 pub fn record(&mut self,v:Vec<Stamp>)->Result<u64,String>{
  let v=Self::normalized(v)?;
  if self.status_token!=0&&v==self.observed&&self.status_token==self.next{return Ok(self.status_token)}
  self.allocate(v)
 }
 pub fn observe(&mut self,v:Vec<Stamp>)->Result<u64,String>{
  let v=Self::normalized(v)?;
  if !self.observed.is_empty()&&(v.len()!=self.observed.len()||v.iter().zip(&self.observed).any(|(a,b)|a.source!=b.source||a.live!=b.live||a.revision<b.revision)){return Err("Source set or revision regressed without a new authority epoch".into())}
  if v==self.observed&&self.status_token!=0&&self.status_token==self.next{return Ok(self.status_token)}
  let token=self.allocate(v.clone())?;self.observed=v;self.status_token=token;Ok(token)
 }
 pub fn for_source(&self,token:u64,source:&str)->Option<u64>{self.batches.iter().find(|(n,_)|*n==token)?.1.iter().find(|s|s.source==source).map(|s|s.revision)}
 pub fn verify(&self,token:u64,current:&[Stamp])->Result<(),String>{
  let current=Self::normalized(current.to_vec())?;let batch=&self.batches.iter().find(|(n,_)|*n==token).ok_or("Query batch expired; repeat the query")?.1;
  if batch.len()!=current.len()||batch.iter().zip(&current).any(|(b,c)|b.source!=c.source||b.live!=c.live||if b.live{c.revision<b.revision}else{c.revision!=b.revision}){return Err("Query source identity or revision no longer matches".into())}Ok(())
 }
}
pub(super) fn merge_bounded<T>(groups:Vec<Vec<T>>,limit:usize)->Vec<T>{
 let mut groups=groups.into_iter().map(|g|g.into_iter()).collect::<Vec<_>>();let mut out=Vec::with_capacity(limit.min(1000));
 while out.len()<limit {let mut added=false;for g in &mut groups {if let Some(v)=g.next(){out.push(v);added=true;if out.len()==limit{break}}}if !added{break}}out
}
#[cfg(test)]mod tests{use super::*;fn s(k:&str,r:u64,l:bool)->Stamp{Stamp{source:k.into(),revision:r,live:l}}
 #[test]fn each_source_monotonic_not_merely_sum(){let mut h=History::default();h.observe(vec![s("C",2,true),s("D",8,true)]).unwrap();assert!(h.observe(vec![s("C",3,true),s("D",7,true)]).is_err());}
 #[test]fn independent_equal_revisions_do_not_alias(){let mut h=History::default();let t=h.observe(vec![s("C",4,true),s("D",4,true)]).unwrap();assert!(h.verify(t,&[s("C",4,true),s("E",4,true)]).is_err());assert!(h.verify(t,&[s("D",5,true),s("C",4,true)]).is_ok());}
 #[test]fn stopped_replaced_or_snapshot_advance_rejects_old_batch(){let mut h=History::default();let t=h.observe(vec![s("C",3,false),s("D",4,true)]).unwrap();assert!(h.verify(t,&[s("C",4,false),s("D",4,true)]).is_err());assert!(h.verify(t,&[s("C",3,false)]).is_err());h.clear();assert!(h.verify(t,&[s("C",3,false),s("D",4,true)]).is_err());}
 #[test]fn duplicate_empty_overflow_and_limit_fail_closed(){let mut h=History::default();assert!(h.observe(vec![]).is_err());assert!(h.observe(vec![s("C",1,true),s("C",2,true)]).is_err());h.next=u64::MAX;assert!(h.observe(vec![s("C",1,true)]).is_err());assert!(h.observe((0..27).map(|n|s(&n.to_string(),0,true)).collect()).is_err());}
 #[test]fn history_is_bounded_and_old_tokens_expire(){let mut h=History::default();let old=h.observe(vec![s("C",0,true)]).unwrap();for n in 1..300{h.observe(vec![s("C",n,true)]).unwrap();}assert!(h.verify(old,&[s("C",300,true)]).is_err());assert_eq!(h.batches.len(),256);}
 #[test]fn merge_round_robins_sources_without_exceeding_global_budget(){assert_eq!(merge_bounded(vec![vec![1,2,3],vec![4,5,6]],4),vec![1,4,2,5]);assert!(merge_bounded(vec![vec![1]],0).is_empty());assert_eq!(merge_bounded(vec![vec![],vec![4]],5),vec![4]);}
}
/// Debounce membership changes, at most two fresh-query attempts per epoch.
pub(super) struct Reissue {epoch:u64,due:u64,attempts:u8}
impl Reissue {pub fn new(epoch:u64,now:u64)->Self{Self{epoch,due:now.saturating_add(250),attempts:0}}pub fn epoch(&self)->u64{self.epoch}pub fn begin(&mut self,now:u64)->bool{if self.attempts>=2||now<self.due{return false}self.attempts+=1;self.due=now.saturating_add(1000);true}}
#[cfg(test)]mod reissue_tests{use super::*;#[test]fn membership_churn_is_debounced_and_failures_bounded(){let mut r=Reissue::new(3,100);assert_eq!(r.epoch(),3);assert!(!r.begin(349));assert!(r.begin(350));assert!(!r.begin(1349));assert!(r.begin(1350));assert!(!r.begin(u64::MAX));let mut newer=Reissue::new(4,2000);assert!(!newer.begin(2200));assert!(newer.begin(2250));}}
