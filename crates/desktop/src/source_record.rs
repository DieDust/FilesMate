//! Persistent data only. Executable paths, endpoint/PID and elevation commands are NOT serialized.
use serde::{Deserialize,Serialize};
use std::{io::Read,path::{Path,PathBuf}};
#[path="lertaro_input_paths.rs"] pub(super) mod input_paths;
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]#[serde(deny_unknown_fields)]
pub struct SourceIdentity {pub root_path:PathBuf,pub volume_guid:String,pub volume_serial:u32,pub root_file_id:u128}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]#[serde(deny_unknown_fields)]
pub struct SnapshotGeneration {pub generation:String,pub snapshot_path:PathBuf,pub snapshot_sha256:String,pub journal_id:u64,pub applied_usn:i64}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]#[serde(deny_unknown_fields)]
pub struct SourceRecord {pub schema:u32,pub source_id:String,pub identity:SourceIdentity,pub current:SnapshotGeneration,pub previous:Option<SnapshotGeneration>}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]pub enum SourceFailure {InvalidRecord,RecordTooLarge,RecordUnavailable,IdentityChanged,SnapshotMissing}
#[derive(Clone,Debug,PartialEq,Eq)]pub enum SourceState {Configured,Starting,ReadySnapshot{incarnation:u64},Unavailable(SourceFailure),ClosingPending,Closed}
fn hex(s:&str,n:usize)->bool{s.len()==n&&s.bytes().all(|x|x.is_ascii_hexdigit())}
impl SourceRecord {
pub fn validate(&self)->Result<(),SourceFailure>{
if self.schema!=1||!hex(&self.source_id,32)||!self.identity.root_path.is_absolute()||self.identity.root_file_id==0{return Err(SourceFailure::InvalidRecord)}
let guid=&self.identity.volume_guid;let body=guid.strip_prefix("\\\\?\\Volume{").and_then(|s|s.strip_suffix("}\\")).ok_or(SourceFailure::InvalidRecord)?;if body.len()!=36||!body.bytes().enumerate().all(|(i,b)|if [8,13,18,23].contains(&i){b==b'-'}else{b.is_ascii_hexdigit()}){return Err(SourceFailure::InvalidRecord)}
for g in std::iter::once(&self.current).chain(self.previous.iter()){if !hex(&g.generation,32)||!input_paths::valid(&g.snapshot_path,input_paths::Role::Snapshot)||!hex(&g.snapshot_sha256,64)||g.applied_usn<0{return Err(SourceFailure::InvalidRecord)}}
if let Some(old)=&self.previous{if old.generation==self.current.generation||old.snapshot_path==self.current.snapshot_path{return Err(SourceFailure::InvalidRecord)}}Ok(())}
pub fn load(path:&Path)->Result<Self,SourceFailure>{Self::load_pinned(path).map(|(_,record)|record)}
pub fn load_pinned(path:&Path)->Result<(std::fs::File,Self),SourceFailure>{let file=input_paths::open_record(path).map_err(|e|if e.kind()==std::io::ErrorKind::InvalidInput{SourceFailure::InvalidRecord}else{SourceFailure::RecordUnavailable})?;if file.metadata().map_err(|_|SourceFailure::RecordUnavailable)?.len()>16384{return Err(SourceFailure::RecordTooLarge)}let mut bytes=Vec::new();(&file).take(16385).read_to_end(&mut bytes).map_err(|_|SourceFailure::RecordUnavailable)?;if bytes.len()>16384{return Err(SourceFailure::RecordTooLarge)}let r:Self=serde_json::from_slice(&bytes).map_err(|_|SourceFailure::InvalidRecord)?;r.validate()?;Ok((file,r))}
/// Fresh ordinary metadata identity is supplied by the normal scoped platform adapter.
/// This equality never permits disk scanning or elevation and never consumes an old index.
pub fn check_identity(&self,fresh:&SourceIdentity)->Result<(),SourceFailure>{self.validate()?;if &self.identity!=fresh{return Err(SourceFailure::IdentityChanged)}Ok(())}
pub fn check_snapshot_present(&self)->Result<(),SourceFailure>{self.validate()?;if !self.current.snapshot_path.is_file(){return Err(SourceFailure::SnapshotMissing)}Ok(())}
}
#[cfg(test)]mod tests{use super::*;
fn record()->SourceRecord{SourceRecord{schema:1,source_id:"1".repeat(32),identity:SourceIdentity{root_path:PathBuf::from(r"C:\"),volume_guid:r"\\?\Volume{01234567-89ab-cdef-0123-456789abcdef}\".into(),volume_serial:9,root_file_id:5},current:SnapshotGeneration{generation:"2".repeat(32),snapshot_path:PathBuf::from(r"C:\owned\current.idx"),snapshot_sha256:"a".repeat(64),journal_id:7,applied_usn:100},previous:None}}
#[test]fn identity_change_is_not_a_rebuild_or_fallback(){let r=record();assert_eq!(r.validate(),Ok(()));let mut fresh=r.identity.clone();fresh.root_file_id+=1;assert_eq!(r.check_identity(&fresh),Err(SourceFailure::IdentityChanged));}
#[test]fn serialized_record_has_no_process_authority(){let r=record();let bytes=serde_json::to_string(&r).unwrap();assert!(!bytes.contains("endpoint"));assert!(!bytes.contains("dotnet"));let mut value=serde_json::to_value(&r).unwrap();value["command"]=serde_json::json!("unsafe");assert!(serde_json::from_value::<SourceRecord>(value).is_err());}
#[test]fn a_legacy_payload_is_not_admitted_as_a_lertaro_generation(){let mut r=record();r.current.snapshot_path=PathBuf::from(r"E:\old\search-index.db");assert_eq!(r.validate(),Err(SourceFailure::InvalidRecord));r.current.snapshot_path=PathBuf::from(r"E:\索引\base.idx");assert!(r.validate().is_ok());}
#[test]fn previous_generation_cannot_alias_current(){let mut r=record();r.previous=Some(r.current.clone());assert_eq!(r.validate(),Err(SourceFailure::InvalidRecord));}
}
