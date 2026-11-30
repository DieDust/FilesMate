//! Opt-in V2 admission. Existing process/endpoint/nonce authentication remains mandatory.
#[path="source_record.rs"] mod source_record;
#[path="versioned_source.rs"] mod versioned_source;
use serde::{Deserialize,Serialize};
use serde_json::Value;
use std::path::{Path,PathBuf};
use versioned_source::VersionedSourceRecord;
pub(crate) type CompoundBinding = versioned_source::LaunchBinding;
#[derive(Clone,Debug)]pub(crate) struct Expected{current:CompoundBinding,previous:Option<CompoundBinding>,allow_previous:bool}
fn requested(p:&Value)->Result<bool,&'static str>{match p.get("CompoundCheckpointV2"){None=>Ok(false),Some(Value::Bool(b))=>Ok(*b),_=>Err("增量检查点选项格式无效")}}
fn flag(p:&Value,k:&str)->Result<bool,&'static str>{match p.get(k){None=>Ok(false),Some(Value::Bool(b))=>Ok(*b),_=>Err("来源权限选项格式无效")}}
pub(crate) fn validate_request(p:&Value)->Result<(),&'static str>{
 if !p.is_object(){return Err("来源计划格式无效")}
 if !requested(p)? {if p["Schema"]==3{return Err("新版计划必须明确请求增量检查点")}return Ok(())}
 if p["Schema"]!=3||p["Intent"]!="restore"||!p["RecordPath"].as_str().is_some_and(|s|Path::new(s).is_absolute())||!p["SnapshotWriteBudgetBytes"].as_i64().is_some_and(|n|n>0)||!p["VolumeFreeReserveBytes"].as_i64().is_some_and(|n|n>=0){return Err("增量检查点仅支持已有来源恢复且必须设置空间预算")}
 let owned=flag(p,"OwnedCommit")?;if flag(p,"AllowVerifiedPrevious")?&&!owned{return Err("未授权选择上一代")}
 if owned&&!matches!(Path::new(p["RecordPath"].as_str().unwrap()).file_name().and_then(|s|s.to_str()),Some("current.source.json"|"current.compound.source.json")){return Err("稳定来源路径不匹配")}
 Ok(())
}
pub(crate) fn validate_connected(p:&Value,h:&Value)->Result<(),&'static str>{
 validate_request(p)?;
 if requested(p)? {if h["compound_checkpoint_v2"]!=true||h["checkpoint_mode"]!="base_delta_v2"{return Err("后台不支持请求的增量检查点协议")}}
 else if h.get("checkpoint_mode").is_some_and(|m|m!="snapshot_v1"){return Err("后台选择的检查点模式与请求不一致")}
 Ok(())
}
fn binding(r:&VersionedSourceRecord)->CompoundBinding{r.binding()}
fn identity_matches(r:&VersionedSourceRecord,p:&Value)->bool{let b=r.binding();let id=p["RootId"].as_str().and_then(|x|x.parse::<u128>().ok());p["SourceId"].as_str()==Some(b.source_id.as_str())&&p["Root"].as_str().is_some_and(|x|x.eq_ignore_ascii_case(&b.identity.root_path.to_string_lossy()))&&p["VolumeGuid"].as_str().is_some_and(|x|x.eq_ignore_ascii_case(&b.identity.volume_guid))&&p["Serial32"].as_u64()==Some(b.identity.volume_serial as u64)&&id==Some(b.identity.root_file_id)}
pub(crate) fn prepare(p:&Value)->Result<Option<Expected>,String>{
 validate_request(p).map_err(str::to_owned)?;if !requested(p).map_err(str::to_owned)?{return Ok(None)}
 let path=Path::new(p["RecordPath"].as_str().unwrap());let r=VersionedSourceRecord::load(path).map_err(|_|"增量来源记录无法读取或格式无效")?;
 prepare_record(p,path,r).map(Some)
}
fn prepare_record(p:&Value,path:&Path,r:VersionedSourceRecord)->Result<Expected,String>{
 if !flag(p,"OwnedCommit").map_err(str::to_owned)?&&matches!(&r,VersionedSourceRecord::V2(_)){return Err("非稳定来源模式仅允许旧版种子".into())}
 if !identity_matches(&r,p){return Err("增量来源与已捕获身份不一致".into())}
 if flag(p,"OwnedCommit").map_err(str::to_owned)?{let expected=if matches!(&r,VersionedSourceRecord::V2(_)){"current.compound.source.json"}else{"current.source.json"};if path.file_name().and_then(|s|s.to_str())!=Some(expected){return Err("稳定来源文件名与记录版本不一致".into())}}
 let previous=match &r{VersionedSourceRecord::V2(c)=>c.previous.as_deref().map(binding),VersionedSourceRecord::V1(v)=>v.previous.as_ref().map(|old|{let mut v=v.clone();v.current=old.clone();v.previous=None;binding(&VersionedSourceRecord::V1(v))})};
 let current=binding(&r);if let Some(prior)=&previous{if prior.source_id!=current.source_id||prior.journal_id!=current.journal_id||prior.applied_usn>current.applied_usn||prior.generation==current.generation{return Err("上一代来源关系无效".into())}}
 Ok(Expected{current,previous,allow_previous:flag(p,"AllowVerifiedPrevious").map_err(str::to_owned)?})
}
fn equal(a:&CompoundBinding,b:&CompoundBinding)->bool{a.verify_admitted(b).is_ok()}
pub(crate) fn validate_status(expected:Option<&Expected>,s:&Value,actual:Option<&CompoundBinding>)->Result<(),String>{
 let Some(e)=expected else{return Ok(())};
 if s["ready"]!=true||s["continuous_observer"]!=true||s["phase"]!="observing"{return Err("增量来源尚未完成恢复与追赶".into())}
 let actual=actual.ok_or("缺少已验证的增量来源绑定")?;
 if s["restored_generation"].as_str()!=Some(actual.generation.as_str())||s["restored_applied_usn"].as_i64()!=Some(actual.applied_usn){return Err("恢复来源回执不一致".into())}
 match s["verified_previous_fallback"].as_bool(){Some(false)if equal(actual,&e.current)=>Ok(()),Some(true)if e.allow_previous&&e.previous.as_ref().is_some_and(|p|equal(actual,p))=>Ok(()),_=>Err("后台恢复了未授权或不匹配的来源代".into())}
}

pub(crate) fn decode_status_binding(bytes:&[u8])->Result<Option<CompoundBinding>,String>{
 #[derive(Deserialize)]struct Status{#[serde(default)]compound_binding:Option<CompoundBinding>}
 serde_json::from_slice::<Status>(bytes).map(|s|s.compound_binding).map_err(|_|"增量状态绑定格式无效".into())
}
#[cfg(test)]mod tests{
 use super::*;
 fn record()->VersionedSourceRecord{VersionedSourceRecord::from_bytes(include_bytes!("fixtures/v2.json")).unwrap()}
 fn plan(r:&VersionedSourceRecord)->Value{let b=r.binding();serde_json::json!({"Schema":3,"CompoundCheckpointV2":true,"Intent":"restore","OwnedCommit":true,"AllowVerifiedPrevious":true,"RecordPath":r"C:\fixture\current.compound.source.json","SnapshotWriteBudgetBytes":1024,"VolumeFreeReserveBytes":0,"SourceId":b.source_id,"Root":b.identity.root_path,"VolumeGuid":b.identity.volume_guid,"Serial32":b.identity.volume_serial,"RootId":b.identity.root_file_id.to_string()})}
 fn prepared()->Expected{let r=record();let p=plan(&r);prepare_record(&p,Path::new(p["RecordPath"].as_str().unwrap()),r).unwrap()}
 fn status(b:&CompoundBinding,fallback:bool)->(Value,Option<CompoundBinding>){let bytes=format!("{{\"ready\":true,\"continuous_observer\":true,\"phase\":\"observing\",\"restored_generation\":\"{}\",\"restored_applied_usn\":{},\"verified_previous_fallback\":{},\"compound_binding\":{}}}",b.generation,b.applied_usn,fallback,serde_json::to_string(b).unwrap());(serde_json::from_str(&bytes).unwrap(),decode_status_binding(bytes.as_bytes()).unwrap())}
 #[test]fn explicit_schema_budget_and_capability_required(){let p=plan(&record());assert!(validate_request(&p).is_ok());assert!(validate_connected(&p,&serde_json::json!({"compound_checkpoint_v2":true,"checkpoint_mode":"base_delta_v2"})).is_ok());assert!(validate_connected(&p,&serde_json::json!({})).is_err());for key in ["SnapshotWriteBudgetBytes","VolumeFreeReserveBytes","RecordPath"]{let mut bad=p.clone();bad[key]=Value::Null;assert!(validate_request(&bad).is_err())}let mut bad=p.clone();bad["Schema"]=2.into();assert!(validate_request(&bad).is_err());bad=p;bad["Intent"]="build".into();assert!(validate_request(&bad).is_err());}
 #[test]fn legacy_remains_legacy_despite_capability_advertisement(){let p=serde_json::json!({"Schema":1});assert!(validate_connected(&p,&serde_json::json!({"compound_checkpoint_v2":true})).is_ok());assert!(validate_connected(&p,&serde_json::json!({"checkpoint_mode":"base_delta_v2"})).is_err());assert!(validate_request(&serde_json::json!({"Schema":3,"CompoundCheckpointV2":false})).is_err());}
 #[test]fn current_requires_exact_verified_initial_binding(){let e=prepared();let(v,b)=status(&e.current,false);assert!(validate_status(Some(&e),&v,b.as_ref()).is_ok());let mut changed=b.unwrap();changed.delta.as_mut().unwrap().sha256="0".repeat(64);assert!(validate_status(Some(&e),&v,Some(&changed)).is_err());assert!(validate_status(Some(&e),&v,None).is_err());}
 #[test]fn previous_requires_explicit_permission_and_exact_prior(){let mut e=prepared();let(v,b)=status(e.previous.as_ref().unwrap(),true);assert!(validate_status(Some(&e),&v,b.as_ref()).is_ok());e.allow_previous=false;assert!(validate_status(Some(&e),&v,b.as_ref()).is_err());let(v,b)=status(&e.current,true);assert!(validate_status(Some(&e),&v,b.as_ref()).is_err());}
 #[test]fn ready_catchup_and_restoration_receipts_are_mandatory(){let e=prepared();let(mut v,b)=status(&e.current,false);v["phase"]="catching_up".into();assert!(validate_status(Some(&e),&v,b.as_ref()).is_err());v["phase"]="observing".into();v["restored_applied_usn"]=100.into();assert!(validate_status(Some(&e),&v,b.as_ref()).is_err());}
 #[test]fn wrong_source_identity_and_wrong_owned_filename_rejected(){let r=record();let mut p=plan(&r);p["RootId"]="2".into();assert!(prepare_record(&p,Path::new(r"C:\fixture\current.compound.source.json"),r.clone()).is_err());p=plan(&r);assert!(prepare_record(&p,Path::new(r"C:\fixture\current.source.json"),r).is_err());}
 #[test]fn v1_owned_upgrade_preserves_explicit_previous(){let VersionedSourceRecord::V2(c)=record()else{panic!()};let mut v=c.baseline_v1;let mut old=v.current.clone();old.generation="f".repeat(32);old.snapshot_path=r"C:\fixture\prior.idx".into();old.applied_usn=50;v.previous=Some(old);let r=VersionedSourceRecord::V1(v);let mut p=plan(&r);p["RecordPath"]=r"C:\fixture\current.source.json".into();let e=prepare_record(&p,Path::new(p["RecordPath"].as_str().unwrap()),r).unwrap();let(s,b)=status(e.previous.as_ref().unwrap(),true);assert!(validate_status(Some(&e),&s,b.as_ref()).is_ok());}
 #[test]fn raw_status_binding_preserves_uint128_identity(){let mut e=prepared();e.current.identity.root_file_id=(1u128<<100)+7;let(v,b)=status(&e.current,false);assert_eq!(b.as_ref().unwrap().identity.root_file_id,(1u128<<100)+7);assert!(validate_status(Some(&e),&v,b.as_ref()).is_ok());}
}
