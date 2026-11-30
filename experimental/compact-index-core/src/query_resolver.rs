//! Bounded selection within a validated full query. No new SQL functions or authority.
use super::*;
use std::collections::{BTreeMap,BTreeSet};
pub const RESOLVE_BUDGET_EXCEEDED:&str="query resolver budget exceeded";
pub const MAX_RESOLVE_ENTRIES:usize=65536;
pub const MAX_RESOLVE_BYTES:usize=64*1024*1024;
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct LocatedIdentity{pub path:Vec<u16>,pub volume:u64,pub file_id:[u8;16]}
#[derive(Clone,Debug)]
pub enum Selector{Locations(Vec<i64>),Ordinals{start:usize,end:usize},Located(Vec<LocatedIdentity>)}
/// Bounds input and returned logical payload independently, not RSS, SQLite TEMP,
/// or total query work. Cancellation is retained for the complete ordered scan.
#[derive(Clone,Copy,Debug)]
pub struct ResolveBudget{pub max_entries:usize,pub max_bytes:usize}
#[derive(Debug)]
pub struct ResolvedEntry{pub ordinal:usize,pub entry:Entry}
#[derive(Debug)]
pub struct Resolved{pub total:usize,pub entries:Vec<ResolvedEntry>}
pub fn is_budget_error(error:&Error)->bool{match error{
 Error::Invalid(message)=>*message==RESOLVE_BUDGET_EXCEEDED,
 #[cfg(feature="guarded")]
 Error::Transaction(f)=>f.phase==TransactionPhase::Body&&f.end==TransactionEnd::RolledBack&&is_budget_error(&f.primary),
 _=>false,
}}
pub(super) fn budget_error()->Error{Error::Invalid(RESOLVE_BUDGET_EXCEEDED)}
pub(super) enum Selection{Locations(BTreeSet<i64>),Ordinals{start:usize,end:usize},Located(BTreeMap<Vec<u16>,(u64,[u8;16])>)}
impl Selection{
 pub(super) fn new(selector:Selector,budget:ResolveBudget)->Result<Self>{
  if budget.max_entries==0||budget.max_entries>MAX_RESOLVE_ENTRIES||budget.max_bytes==0||budget.max_bytes>MAX_RESOLVE_BYTES{return Err(budget_error())}
  match selector{
   Selector::Locations(ids)=>{
    if ids.len()>budget.max_entries||ids.len().checked_mul(std::mem::size_of::<i64>()).is_none_or(|n|n>budget.max_bytes){return Err(budget_error())}
    let mut set=BTreeSet::new();for id in ids{if id<=0||!set.insert(id){return Err(Error::Invalid("invalid or duplicate resolver location"))}}Ok(Self::Locations(set))
   },
   Selector::Ordinals{start,end}=>{
    let count=end.checked_sub(start).ok_or(Error::Invalid("resolver ordinal range"))?;
    if count>budget.max_entries||end>i64::MAX as usize{return Err(budget_error())}Ok(Self::Ordinals{start,end})
   },
   Selector::Located(values)=>{
    if values.len()>budget.max_entries{return Err(budget_error())}
    let mut bytes=0usize;let mut map=BTreeMap::new();
    for value in values{
     if value.path.is_empty()||value.path.len()>MAX_PATH_UNITS{return Err(Error::Invalid("resolver identity path"))}
     bytes=bytes.checked_add(value.path.len()*2+std::mem::size_of::<LocatedIdentity>()).ok_or_else(budget_error)?;
     if bytes>budget.max_bytes{return Err(budget_error())}
     if map.insert(value.path,(value.volume,value.file_id)).is_some(){return Err(Error::Invalid("duplicate resolver identity path"))}
    }Ok(Self::Located(map))
   }
  }
 }
 pub(super) fn wants(&self,ordinal:usize,id:i64,path:impl FnOnce()->Result<Vec<u16>>)->Result<bool>{Ok(match self{
  Self::Locations(ids)=>ids.contains(&id),Self::Ordinals{start,end}=>(*start..*end).contains(&ordinal),
  Self::Located(paths)=>paths.contains_key(&path()?),
 })}
 pub(super) fn accepts(&self,e:&Entry)->bool{match self{Self::Located(paths)=>paths.get(&e.path).is_some_and(|(v,f)|*v==e.volume&&*f==e.file_id),_=>true}}
}

/// Ranges are a union of half-open ordinal intervals that invert the default.
/// Explicit location overrides win last. IDs remain query/token-relative data.
#[derive(Clone,Debug,Default)]
pub struct SymbolicSelection{pub default_selected:bool,pub ranges:Vec<(usize,usize)>,pub overrides:Vec<(i64,bool)>}
pub const MAX_SYMBOLIC_PARTS:usize=4096;
#[derive(Debug)]
pub struct ResolvedSelection{pub total:usize,pub selected:usize,pub entries:Vec<ResolvedEntry>}
pub(super) struct SymbolicPrepared{default_selected:bool,ranges:Vec<(usize,usize)>,overrides:BTreeMap<i64,bool>}
impl SymbolicPrepared{
 pub(super) fn new(mut input:SymbolicSelection,budget:Option<ResolveBudget>)->Result<Self>{
  if input.ranges.len()>MAX_SYMBOLIC_PARTS||input.overrides.len()>MAX_SYMBOLIC_PARTS{return Err(budget_error())}
  if let Some(b)=budget{if b.max_entries==0||b.max_entries>MAX_RESOLVE_ENTRIES||b.max_bytes==0||b.max_bytes>MAX_RESOLVE_BYTES{return Err(budget_error())}}
  for &(start,end) in &input.ranges{if start>end{return Err(Error::Invalid("symbolic ordinal range"))}if end>i64::MAX as usize{return Err(budget_error())}}
  input.ranges.sort_unstable();let mut ranges:Vec<(usize,usize)>=Vec::new();
  for (start,end) in input.ranges{if start==end{continue}if let Some(last)=ranges.last_mut(){if start<=last.1{last.1=last.1.max(end);continue}}ranges.push((start,end));}
  let mut overrides=BTreeMap::new();for (id,value) in input.overrides{if id<=0||overrides.insert(id,value).is_some(){return Err(Error::Invalid("invalid or duplicate symbolic override"))}}
  Ok(Self{default_selected:input.default_selected,ranges,overrides})
 }
 pub(super) fn wants(&self,ordinal:usize,id:i64)->bool{
  if let Some(value)=self.overrides.get(&id){return *value}
  let pos=self.ranges.partition_point(|(start,_)|*start<=ordinal);
  let covered=pos>0&&ordinal<self.ranges[pos-1].1;
  self.default_selected^covered
 }
}
