//! Ordinary, read-only cold admission. The selected V1 stays an independently pinned restore seed.
//! A saved compound pointer is authoritative: never silently substitute its V1 baseline on failure.
use super::{source_record::SourceRecord,versioned_source::{VersionedSourceRecord,LaunchBinding},*};
use std::fs::File;
use std::io::Read;
use std::os::windows::fs::MetadataExt;
use sha2::{Digest,Sha256};

struct Head { path:PathBuf, binding:LaunchBinding, sha:String, _pin:File }
fn read_head(path:&Path,base:&SourceRecord)->Result<Head,String>{
 if !path.is_absolute() || path.file_name().and_then(|n|n.to_str())!=Some("current.compound.source.json") {return Err("增量来源路径无效".into())}
 let f=source_record::input_paths::open_record(path).map_err(|_|"无法锁定增量来源")?;
 let m=f.metadata().map_err(|_|"缺少增量来源")?;if !m.is_file()||m.file_attributes()&0x400!=0||m.len()>32768{return Err("增量来源文件无效".into())}
 let mut b=Vec::new();(&f).take(32769).read_to_end(&mut b).map_err(|_|"增量来源不可读")?;
 let r=VersionedSourceRecord::from_bytes(&b).map_err(|_|"增量来源记录无效")?;
 let VersionedSourceRecord::V2(c)=&r else{return Err("增量来源版本不符".into())};
 let parent=path.parent().ok_or("增量目录无效")?;
 if !c.matches_seed(base,parent){return Err("增量和已选基线不匹配".into())}
 if c.delta.path!=parent.join(format!("{}.delta",c.generation)){return Err("增量文件不在已选目录".into())}
 Ok(Head{path:path.to_owned(),binding:r.binding(),sha:format!("{:x}",Sha256::digest(&b)),_pin:f})
}
#[derive(serde::Deserialize)]struct BindingReport{compound_binding:LaunchBinding}
fn validate_hello(raw:&str,h:&serde_json::Value,head:&Head,pid:u32,endpoint:&str)->Result<(),String>{
 let b=&head.binding;let actual:BindingReport=serde_json::from_str(raw).map_err(|_|"缺少增量来源凭据")?;
 let audit=head.path.with_file_name(format!("{}.delta.source.json",b.generation));
 if b.verify_admitted(&actual.compound_binding).is_err()||h["ready"]!=true||h["snapshot_only"]!=true||h["verified_previous_fallback"]!=false||h["pid"].as_u64()!=Some(pid as u64)||h["endpoint"].as_str()!=Some(endpoint)||h["source_id"].as_str()!=Some(b.source_id.as_str())||h["generation"].as_str()!=Some(b.generation.as_str())||!h["snapshot_sha256"].as_str().is_some_and(|v|v.eq_ignore_ascii_case(&b.base_sha256))||h["root_file_id"].as_str()!=Some(&b.identity.root_file_id.to_string())||h["volume_guid"].as_str()!=Some(b.identity.volume_guid.as_str())||h["volume_serial"].as_u64()!=Some(b.identity.volume_serial as u64)||h["source_authority_path"].as_str().map(Path::new)!=Some(&head.path)||!h["source_authority_sha256"].as_str().is_some_and(|s|s.eq_ignore_ascii_case(&head.sha))||h["source_record_path"].as_str().map(Path::new)!=Some(audit.as_path()){return Err("最新增量的身份校验不符，未加载旧快照".into())}
 Ok(())
}
pub(super) fn start_saved(authority:&Path,record:&SourceRecord,head_path:&Path)->Result<Guard,String>{start_with_stop(authority,record,head_path,None)}
pub(super) fn start_with_stop(authority:&Path,record:&SourceRecord,head_path:&Path,old:Option<&stop_handoff::Deferred>)->Result<Guard,String>{
 if !is_commit(authority){return Err("增量必须对应已选完整来源".into())}
 let (_authority_pin,latest)=SourceRecord::load_pinned(authority).map_err(|_|"已选完整来源不可读取")?;
 if &latest!=record{return Err("已选完整来源已变更".into())}
 let dir=authority.parent().ok_or("基线目录无效")?;let audit=dir.join(format!("{}.idx.source.json",record.current.generation));
 let base=SourceRecord::load(&audit).map_err(|_|"完整来源审计记录不可用")?;
 if base.source_id!=record.source_id||base.identity!=record.identity||base.current!=record.current||base.current.snapshot_path!=dir.join(format!("{}.idx",base.current.generation)){return Err("已选基线身份不匹配".into())}
 let head=read_head(head_path,&base)?;
 let root=fm_platform_windows::locate(&base.identity.root_path).map_err(|_|"普通用户无法读取此卷")?;
 if u128::from(root.id.object)!=base.identity.root_file_id||root.id.volume!=base.identity.volume_serial as u64{return Err("当前卷身份不匹配".into())}
 let counts=snapshot_statistics::compound_counts_allowed(&base,head_path);
 let exe=std::env::current_exe().map_err(|_|"应用路径无效")?.parent().ok_or("应用目录无效")?.join(r"companions\lertaro-live\FilesMate.Lertaro.Host.exe");
 let hashes=crate::trusted_live_payload::FILES.iter().map(|(p,h)|(PathBuf::from(p),h.to_string())).collect::<Vec<_>>();
 let pins=crate::lertaro_approved_launcher::verify_installed_payload(&hashes).map_err(|_|"普通索引组件未通过校验")?;
 let endpoint=format!("FilesMate-Lertaro-{:016x}{:016x}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|_|"系统时钟无效")?.as_nanos() as u64);
 let mut child=sidecar::Sidecar::spawn_compound(&exe,authority,head_path,&endpoint,counts).map_err(|_|"无法启动普通增量索引组件")?;
 let mut token=None;
 let admit=(||->Result<(),String>{
  let raw=child.ready_line(Duration::from_secs(60)).map_err(str::to_owned)?;let h:serde_json::Value=serde_json::from_str(&raw).map_err(|_|"来源握手格式无效")?;
  validate_hello(&raw,&h,&head,child.pid(),&endpoint)?;
  let ticket=verified_seed::issue_compound(child.pid(),authority.to_owned(),audit,&base,head_path,&head.binding.generation,&head.sha)?;token=Some(ticket.token());
  stop_handoff::bind_config(fm_application::lertaro_query::Config{compound_client:true,endpoint,server_pid:child.pid(),root},old)?;
  snapshot_statistics::register_compound_summary(&ticket,counts,&h)?;
  Ok(())
 })();
 if let Err(e)=admit{if let Some(t)=token.take(){verified_seed::revoke(t)}let _=child.stop_for(Duration::from_secs(10));return Err(e)}
 if old.is_none(){stop_handoff::track_peer(&base.identity.root_path,&base.source_id,&child,false);}
 Ok(Guard{child,seed_token:token,siblings:Vec::new(),_payload_pins:pins})
}

#[cfg(test)]mod tests {
 use super::*;
 use std::fs::OpenOptions;
 fn fixture()->(PathBuf,SourceRecord,Head,serde_json::Value){
  let dir=std::env::temp_dir().join(format!("fm-cold04-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));std::fs::create_dir(&dir).unwrap();
  let mut d:serde_json::Value=serde_json::from_str(include_str!("fixtures/v2.json")).unwrap();let g=d["generation"].as_str().unwrap().to_owned();
  d["delta"]["path"]=serde_json::json!(dir.join(format!("{g}.delta")));let path=dir.join("current.compound.source.json");std::fs::write(&path,serde_json::to_vec(&d).unwrap()).unwrap();
  let base:SourceRecord=serde_json::from_value(d["baseline_v1"].clone()).unwrap();let h=read_head(&path,&base).unwrap();
  let value=serde_json::json!({"ready":true,"snapshot_only":true,"verified_previous_fallback":false,"pid":7,"endpoint":"test","source_id":base.source_id,"generation":g,"snapshot_sha256":base.current.snapshot_sha256,"root_file_id":base.identity.root_file_id.to_string(),"volume_guid":base.identity.volume_guid,"volume_serial":base.identity.volume_serial,"source_authority_path":path,"source_authority_sha256":h.sha,"source_record_path":dir.join(format!("{g}.delta.source.json")),"compound_binding":h.binding});
  (dir,base,h,value)
 }
 #[test]fn verified_compound_admission_is_exact_and_pins_head(){
  let (_dir,base,h,v)=fixture();let good=|q:&serde_json::Value|validate_hello(&q.to_string(),q,&h,7,"test").is_ok();assert!(good(&v));
  for(k,x)in [("generation",serde_json::json!(base.current.generation)),("source_authority_sha256",serde_json::json!("b".repeat(64))),("source_record_path",serde_json::json!(h.path)),("pid",serde_json::json!(8)),("verified_previous_fallback",serde_json::json!(true)),("snapshot_only",serde_json::json!(false)),("endpoint",serde_json::json!("wrong"))]{let mut q=v.clone();q[k]=x;assert!(!good(&q),"{k}")}
  let mut q=v.clone();q["compound_binding"]["delta"]["sha256"]=serde_json::json!("A".repeat(64));assert!(!good(&q));assert!(OpenOptions::new().write(true).open(&h.path).is_err());
 }
 #[test]fn corrupt_or_foreign_current_compound_never_returns_a_v1_view(){
  let(_,mut base,h,_)=fixture();let p=h.path.clone();drop(h);base.current.applied_usn+=1;assert!(read_head(&p,&base).is_err());
  std::fs::write(&p,b"{}").unwrap();assert!(read_head(&p,&base).is_err());std::fs::write(&p,include_bytes!("fixtures/v1.json")).unwrap();assert!(read_head(&p,&base).is_err());
 }
}