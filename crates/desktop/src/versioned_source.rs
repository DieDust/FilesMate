use super::source_record::{input_paths, SourceIdentity, SourceRecord};
use serde::{Deserialize, Serialize, Serializer};
use std::{io::Read, path::{Path, PathBuf}};

#[derive(Clone,Debug,PartialEq,Eq)]
pub enum ProtocolError { Invalid, TooLarge, Unavailable, UnsupportedVersion, UnsupportedHost, NestedPrevious, BindingMismatch }
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
pub struct Delta { pub path:PathBuf, pub sha256:String, pub journal_id:u64, pub applied_usn:i64 }
#[derive(Clone,Debug,PartialEq,Eq)]
pub enum VersionedSourceRecord { V1(SourceRecord), V2(Compound) }
#[derive(Clone,Debug,Serialize,PartialEq,Eq)]
pub struct Compound { pub schema:u32, pub baseline_v1:SourceRecord, pub generation:String, pub delta:Delta, pub previous:Option<Box<VersionedSourceRecord>> }
impl Compound {
    /// The ordinary host verifies the replacement file against the private
    /// writer ledger, then verifies its bytes and the delta before admission.
    pub fn matches_seed(&self, seed: &SourceRecord, output: &Path) -> bool {
        let base = &self.baseline_v1;
        base.source_id == seed.source_id && base.identity == seed.identity &&
            (base.current == seed.current ||
                (base.current.generation != seed.current.generation &&
                 base.current.journal_id == seed.current.journal_id &&
                 base.current.applied_usn >= seed.current.applied_usn &&
                 base.current.snapshot_path == output.join(format!("{}.idx", base.current.generation))))
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CompoundWire { schema:u32, baseline_v1:SourceRecord, generation:String, delta:Delta, #[serde(default)] previous:Option<Box<serde_json::value::RawValue>> }
impl Serialize for VersionedSourceRecord {
 fn serialize<S:Serializer>(&self,s:S)->Result<S::Ok,S::Error>{match self{Self::V1(r)=>r.serialize(s),Self::V2(r)=>r.serialize(s)}}
}
fn hex(s:&str,n:usize)->bool{s.len()==n&&s.bytes().all(|c|c.is_ascii_hexdigit())}
fn invalid<T>(_:T)->ProtocolError{ProtocolError::Invalid}
impl VersionedSourceRecord {
 pub fn from_bytes(bytes:&[u8])->Result<Self,ProtocolError>{Self::parse(bytes,false)}
 fn parse(bytes:&[u8],is_previous:bool)->Result<Self,ProtocolError>{
  if bytes.len()>32768{return Err(ProtocolError::TooLarge)}
  #[derive(Deserialize)]struct Schema{schema:u32}
  let schema:Schema=serde_json::from_slice(bytes).map_err(invalid)?;
  match schema.schema {
   1=>{if bytes.len()>16384{return Err(ProtocolError::TooLarge)}let r:SourceRecord=serde_json::from_slice(bytes).map_err(invalid)?;r.validate().map_err(invalid)?;Ok(Self::V1(r))},
   2=>{let w:CompoundWire=serde_json::from_slice(bytes).map_err(invalid)?;w.baseline_v1.validate().map_err(invalid)?;
    if !hex(&w.generation,32)||w.generation==w.baseline_v1.current.generation||!input_paths::valid(&w.delta.path,input_paths::Role::Delta)||!hex(&w.delta.sha256,64)||w.delta.journal_id!=w.baseline_v1.current.journal_id||w.delta.applied_usn<w.baseline_v1.current.applied_usn||w.delta.path.to_string_lossy().eq_ignore_ascii_case(&w.baseline_v1.current.snapshot_path.to_string_lossy()){return Err(ProtocolError::Invalid)}
    if is_previous&&w.previous.is_some(){return Err(ProtocolError::NestedPrevious)}
    let previous=w.previous.as_ref().map(|p|Self::parse(p.get().as_bytes(),true).map(Box::new)).transpose()?;
    let r=Self::V2(Compound{schema:w.schema,baseline_v1:w.baseline_v1,generation:w.generation,delta:w.delta,previous});
    if let Self::V2(c)=&r {if let Some(p)=&c.previous {let a=r.binding();let b=p.binding();if a.source_id!=b.source_id||a.identity!=b.identity||a.journal_id!=b.journal_id||b.applied_usn>a.applied_usn||a.generation==b.generation{return Err(ProtocolError::BindingMismatch)}}}
    Ok(r)
   },
   _=>Err(ProtocolError::UnsupportedVersion)
  }
 }
 pub fn load(path:&Path)->Result<Self,ProtocolError>{let f=input_paths::open_record(path).map_err(|e|if e.kind()==std::io::ErrorKind::InvalidInput{ProtocolError::Invalid}else{ProtocolError::Unavailable})?;let mut b=Vec::new();f.take(32769).read_to_end(&mut b).map_err(|_|ProtocolError::Unavailable)?;Self::from_bytes(&b)}
 pub fn binding(&self)->LaunchBinding{
  let (b,g,d)=match self{Self::V1(b)=>(b,&b.current.generation,None),Self::V2(c)=>(&c.baseline_v1,&c.generation,Some(&c.delta))};
  LaunchBinding{source_id:b.source_id.clone(),identity:b.identity.clone(),generation:g.clone(),base_path:b.current.snapshot_path.clone(),base_sha256:b.current.snapshot_sha256.clone(),base_usn:b.current.applied_usn,journal_id:b.current.journal_id,applied_usn:d.map_or(b.current.applied_usn,|d|d.applied_usn),delta:d.cloned()}
 }
 /// Capability is compiled/verified host support, never an untrusted record field.
 /// V2 never degrades to its baseline: that would silently lose durable changes.
 pub fn prepare_for_host(&self,capability:HostProtocol)->Result<LaunchBinding,ProtocolError>{
  if matches!(self,Self::V2(_))&&capability!=HostProtocol::CompoundV2{return Err(ProtocolError::UnsupportedHost)}Ok(self.binding())
 }
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]pub enum HostProtocol{SnapshotV1,CompoundV2}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
pub struct LaunchBinding{pub source_id:String,pub identity:SourceIdentity,pub generation:String,pub base_path:PathBuf,pub base_sha256:String,pub base_usn:i64,pub journal_id:u64,pub applied_usn:i64,pub delta:Option<Delta>}
impl LaunchBinding {
 /// The host must announce this exact admitted tuple after it verifies/restores both files.
 /// Caller additionally checks process incarnation, authenticated endpoint and ready state.
 pub fn verify_admitted(&self,admitted:&Self)->Result<(),ProtocolError>{if self!=admitted{return Err(ProtocolError::BindingMismatch)}Ok(())}
}
