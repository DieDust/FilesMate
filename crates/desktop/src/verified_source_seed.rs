//! Session-owned, revocable verification ticket. Never serialized as authority.
use super::source_record::SourceRecord;
use std::{path::{Path,PathBuf},sync::{Mutex,OnceLock},io::Read};
use sha2::{Digest,Sha256};
#[derive(Clone,Debug,PartialEq,Eq)]
pub(super) struct CompoundTag{pub(super) head:PathBuf,pub(super) generation:String,pub(super) sha256:String}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) struct VerifiedSeed{token:u64,pub(super) compound:Option<CompoundTag>,pub(crate) record_path:PathBuf,pub(crate) authority_path:PathBuf,pub(crate) record:SourceRecord,record_sha256:[u8;32],host:Option<std::sync::Arc<HostLife>>}
impl VerifiedSeed{pub(crate) fn root(&self)->PathBuf{self.record.identity.root_path.clone()} pub(crate) fn token(&self)->u64{self.token} pub(super) fn host_pid(&self)->Option<u32>{self.host.as_ref().filter(|h|h.alive()).map(|h|h.1)}}
#[derive(Default)]struct Registry{next:u64,active:Vec<VerifiedSeed>,summaries:std::collections::HashMap<u64,super::VerifiedSummary>}
impl Registry{
 fn install(&mut self,path:PathBuf,record:SourceRecord,hash:[u8;32])->Result<VerifiedSeed,String>{self.next=self.next.checked_add(1).ok_or("Verification token exhausted")?;let v=VerifiedSeed{token:self.next,compound:None,authority_path:path.clone(),record_path:path,record,record_sha256:hash,host:None};self.active.retain(|old|old.record.source_id!=v.record.source_id&&!same_root(&old.root(),&v.root()));self.summaries.retain(|t,_|self.active.iter().any(|a|a.token==*t));self.active.push(v.clone());Ok(v)}
 fn revoke(&mut self,token:u64){self.summaries.remove(&token);self.active.retain(|v|v.token!=token);}
 fn valid(&self,v:&VerifiedSeed)->bool{self.active.iter().any(|a|a==v)}
}
static STATE:OnceLock<Mutex<Registry>>=OnceLock::new();
fn state()->&'static Mutex<Registry>{STATE.get_or_init(||Mutex::new(Registry::default()))}
fn read_bound(path:&Path)->Result<(SourceRecord,[u8;32]),String>{let f=std::fs::File::open(path).map_err(|_|"Verified seed record unavailable")?;let mut bytes=Vec::new();f.take(16385).read_to_end(&mut bytes).map_err(|_|"Verified seed read failed")?;if bytes.len()>16384{return Err("Verified seed too large".into())}let r:SourceRecord=serde_json::from_slice(&bytes).map_err(|_|"Verified seed malformed")?;r.validate().map_err(|_|"Verified seed invalid")?;Ok((r,Sha256::digest(&bytes).into()))}
pub(crate) fn issue(pid:u32,authority_path:PathBuf,path:PathBuf,expected:&SourceRecord)->Result<VerifiedSeed,String>{issue_tagged(pid,authority_path,path,expected,None)}
pub(super) fn issue_compound(pid:u32,base_authority:PathBuf,base_selected_path:PathBuf,expected:&SourceRecord,head:&Path,generation:&str,head_sha256:&str)->Result<VerifiedSeed,String>{
 if !super::snapshot_statistics::compound_matches(expected,head,generation,head_sha256){return Err("Compound head changed during admission".into())}
 issue_tagged(pid,base_authority,base_selected_path,expected,Some(CompoundTag{head:head.into(),generation:generation.into(),sha256:head_sha256.to_ascii_uppercase()}))
}
fn issue_tagged(pid:u32,authority_path:PathBuf,path:PathBuf,expected:&SourceRecord,compound:Option<CompoundTag>)->Result<VerifiedSeed,String>{let(r,h)=read_bound(&path)?;if &r!=expected{return Err("Seed changed after static admission".into())}let host=std::sync::Arc::new(HostLife::open(pid)?);let mut state=state().lock().map_err(|_|"Seed registry unavailable")?;let mut ticket=state.install(path,r,h)?;ticket.authority_path=authority_path;ticket.host=Some(host);ticket.compound=compound;if let Some(v)=state.active.iter_mut().find(|v|v.token==ticket.token){*v=ticket.clone();}Ok(ticket)}
fn same_root(a:&Path,b:&Path)->bool{a.as_os_str().to_string_lossy().eq_ignore_ascii_case(&b.as_os_str().to_string_lossy())}
pub(crate) fn current()->Option<VerifiedSeed>{let mut s=state().lock().ok()?;s.active.retain(|v|v.host.as_ref().is_some_and(|h|h.alive()));if s.active.len()==1{s.active.first().cloned()}else{None}}
pub(super) fn known_roots() -> Vec<PathBuf> {
    state().lock().map(|registry| registry.active.iter().map(VerifiedSeed::root).collect()).unwrap_or_default()
}
pub(crate) fn current_for(root:&Path)->Option<VerifiedSeed>{let mut s=state().lock().ok()?;s.active.retain(|v|v.host.as_ref().is_some_and(|h|h.alive()));s.active.iter().find(|v|same_root(&v.root(),root)).cloned()}
pub(super) fn cache_first_compound_summary(v:&VerifiedSeed,summary:super::VerifiedSummary)->Result<(),String>{cache(v,summary,true)}
pub(super) fn cache_summary(v:&VerifiedSeed,summary:super::VerifiedSummary)->Result<(),String>{cache(v,summary,false)}
fn cache(v:&VerifiedSeed,summary:super::VerifiedSummary,first:bool)->Result<(),String>{
 let mut s=state().lock().map_err(|_|"Seed registry unavailable")?;
 if !s.valid(v)||!v.host.as_ref().is_some_and(|h|h.alive()){return Err("The verified snapshot changed or was closed".into())}
 if summary.compound!=v.compound.is_some() || (first && (!summary.compound||s.summaries.contains_key(&v.token))){return Err("Stale or duplicate statistics admission".into())}
 s.summaries.insert(v.token,summary);Ok(())
}
pub(super) fn cached_for(root:&Path)->Option<super::VerifiedSummary>{
 let s=state().lock().ok()?;let v=s.active.iter().find(|v|same_root(&v.record.identity.root_path,root)&&v.host.as_ref().is_some_and(|h|h.alive()))?;
 s.summaries.get(&v.token).copied()
}
pub(crate) fn clear(){if let Ok(mut s)=state().lock(){s.active.clear();s.summaries.clear();}}
pub(crate) fn clear_root(root:&Path){if let Ok(mut s)=state().lock(){s.active.retain(|v|!same_root(&v.root(),root));}}
pub(crate) fn revoke(token:u64){if let Ok(mut s)=state().lock(){s.revoke(token);}}
pub(crate) fn validate(ticket:&VerifiedSeed)->Result<(),String>{
 if !ticket.host.as_ref().is_some_and(|h|h.alive()){revoke(ticket.token);return Err("Verified static host exited".into())}
 if !state().lock().map_err(|_|"Seed registry unavailable")?.valid(ticket){return Err("Verified source closed or changed; prepare again".into())}
 let(r,h)=read_bound(&ticket.record_path)?;if r!=ticket.record||h!=ticket.record_sha256{return Err("Verified seed record changed; static verification required".into())}
 if !state().lock().map_err(|_|"Seed registry unavailable")?.valid(ticket){return Err("Verified source expired during validation".into())}Ok(())
}
#[cfg(test)]mod tests{use super::*;
 fn record()->SourceRecord{serde_json::from_str(include_str!("fixtures/v1.json")).unwrap()}
 #[test]fn old_guard_cannot_revoke_new_session(){let mut s=Registry::default();let a=s.install("a".into(),record(),[1;32]).unwrap();let b=s.install("b".into(),record(),[2;32]).unwrap();s.revoke(a.token);assert!(s.valid(&b));assert!(!s.valid(&a));s.revoke(b.token);assert!(!s.valid(&b));}
 #[test]fn independent_sources_keep_separate_tickets(){let mut s=Registry::default();let a=s.install("a".into(),record(),[1;32]).unwrap();let mut r=record();r.source_id="b".repeat(32);r.identity.root_path=r"D:\".into();r.identity.volume_serial+=1;let b=s.install("b".into(),r,[2;32]).unwrap();assert!(s.valid(&a)&&s.valid(&b));s.revoke(a.token);assert!(!s.valid(&a)&&s.valid(&b));}
 #[test]fn replacement_volume_same_letter_revokes_only_that_letter(){let mut s=Registry::default();let a=s.install("a".into(),record(),[1;32]).unwrap();let mut r=record();r.source_id="c".repeat(32);r.identity.volume_serial+=1;let b=s.install("b".into(),r,[2;32]).unwrap();assert!(!s.valid(&a)&&s.valid(&b));}
 #[test]fn full_ticket_not_root_only(){let mut s=Registry::default();let a=s.install("a".into(),record(),[1;32]).unwrap();let mut bad=a.clone();bad.record.source_id="different".into();assert!(!s.valid(&bad));let mut bad=a.clone();bad.record.identity.root_file_id+=1;assert!(!s.valid(&bad));let mut bad=a.clone();bad.record.current.generation="f".repeat(32);assert!(!s.valid(&bad));let mut bad=a.clone();bad.record_sha256=[2;32];assert!(!s.valid(&bad));let mut bad=a.clone();bad.record_path="other".into();assert!(!s.valid(&bad));}
 #[test]fn cleared_registry_rejects_captured_ticket(){let mut s=Registry::default();let a=s.install("a".into(),record(),[1;32]).unwrap();s.active.clear();assert!(!s.valid(&a));}
}

// Retain a synchronization-only handle, not PID-only liveness (PID reuse is unsafe).
#[derive(Debug,PartialEq,Eq)]struct HostLife(isize,u32);
#[link(name="kernel32")]unsafe extern "system"{fn OpenProcess(access:u32,inherit:i32,pid:u32)->*mut std::ffi::c_void;fn WaitForSingleObject(h:*mut std::ffi::c_void,millis:u32)->u32;fn CloseHandle(h:*mut std::ffi::c_void)->i32;}
impl HostLife{fn open(pid:u32)->Result<Self,String>{let h=unsafe{OpenProcess(0x00100000,0,pid)};if h.is_null(){return Err("Cannot verify static host lifetime".into())}let v=Self(h as isize,pid);if !v.alive(){return Err("Static host already exited".into())}Ok(v)}fn alive(&self)->bool{unsafe{WaitForSingleObject(self.0 as *mut std::ffi::c_void,0)==258}}}
impl Drop for HostLife{fn drop(&mut self){unsafe{CloseHandle(self.0 as *mut std::ffi::c_void);}}}

/// Handler-only test value: never registered and cannot pass production validate().
#[cfg(test)]impl VerifiedSeed{pub(crate) fn test_handler_fixture()->Self{
 let record:SourceRecord=serde_json::from_str(include_str!("fixtures/v1.json")).unwrap();
 Self{token:991,compound:None,record_path:r"C:\handler-fixture\verified.source.json".into(),authority_path:r"C:\handler-fixture\current.source.json".into(),record,record_sha256:[0x51;32],host:None}
}}

#[cfg(test)]
mod compound_ticket_tests{
    use super::*;
    use sha2::{Sha256,Digest};
    #[test]fn compound_registration_is_once_per_live_token_never_reuses_baseline_or_replays_after_deny(){
        let dir=std::env::temp_dir().join(format!("fm-cmp-stats-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir(&dir).unwrap();
        let r:SourceRecord=serde_json::from_slice(include_bytes!("fixtures/v1.json")).unwrap();let path=dir.join("base.source.json");std::fs::write(&path,serde_json::to_vec(&r).unwrap()).unwrap();
        let b=include_bytes!("fixtures/v2.json");let sha=format!("{:x}",Sha256::digest(b));let h=dir.join("current.compound.source.json");std::fs::write(&h,b).unwrap();
        let g="c".repeat(32);assert!(issue_compound(std::process::id(),path.clone(),path.clone(),&r,&h,&g,&"0".repeat(64)).is_err());
        let make=||issue_compound(std::process::id(),path.clone(),path.clone(),&r,&h,&g,&sha).unwrap();
        let v=make();let sum=super::super::VerifiedSummary{compound:true,counts_enabled:true,indexed_files:Some(0),indexed_directories:Some(1),snapshot_bytes:Some(1234)};
        assert!(cache_summary(&v,Default::default()).is_err());cache_first_compound_summary(&v,sum).unwrap();
        let hidden=super::super::VerifiedSummary{compound:true,..Default::default()};cache_summary(&v,hidden).unwrap();assert!(cache_first_compound_summary(&v,sum).is_err());
        let newer=make();assert!(cache_first_compound_summary(&v,sum).is_err());assert_eq!(cached_for(&r.identity.root_path),None);
        cache_first_compound_summary(&newer,hidden).unwrap();assert_eq!(cached_for(&r.identity.root_path),Some(hidden));revoke(newer.token());
        std::fs::remove_file(h).unwrap();std::fs::remove_file(path).unwrap();std::fs::remove_dir(dir).unwrap();
    }
}
