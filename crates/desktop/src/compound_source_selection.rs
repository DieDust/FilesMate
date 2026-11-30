//! Separate opt-in pointer. Never updates the ordinary V1 source selection.
#[path="source_record.rs"]mod source_record;
#[path="versioned_source.rs"]mod versioned_source;
use serde::{Deserialize,Serialize};use std::{path::{Path,PathBuf},io::{Read,Write}};
use versioned_source::{VersionedSourceRecord,LaunchBinding};
#[derive(Serialize,Deserialize)]#[serde(deny_unknown_fields)]struct Pointer{schema:u32,source_id:String,identity:source_record::SourceIdentity,record_path:PathBuf}

/// Each authorized source has its own pointer; legacy global pointer is read-only.
pub(crate) fn pointer_writer()->Result<std::sync::MutexGuard<'static,()>,String>{static WRITE:std::sync::Mutex<()>=std::sync::Mutex::new(());WRITE.lock().map_err(|_|"选择记录锁不可用".into())}
pub(crate) fn scoped_pointer(legacy:&Path,source_id:&str)->Result<PathBuf,String>{if source_id.len()!=32||!source_id.bytes().all(|b|b.is_ascii_hexdigit()){return Err("Invalid compound source ID".into())}if let Some(n)=legacy.file_name().and_then(|n|n.to_str()).and_then(|n|n.strip_prefix("search-rebuild-compound-")){
 let (owner,leaf)=n.strip_suffix(".json").and_then(|x|x.split_once('-')).ok_or("Invalid fresh lineage")?;if owner!=source_id||leaf.len()!=32||!leaf.bytes().all(|b|b.is_ascii_hexdigit()){return Err("Fresh compound lineage mismatch".into())}return Ok(legacy.to_owned())}Ok(legacy.with_file_name(format!("search-source-compound-{}.json",source_id.to_ascii_lowercase())))}
fn legacy_matches(p:&Pointer,expected:&LaunchBinding)->bool{p.source_id==expected.source_id&&p.identity==expected.identity}

fn same_identity(a:&LaunchBinding,b:&LaunchBinding)->bool{a.source_id==b.source_id&&a.identity==b.identity}
fn read_record(p:&Path)->Result<VersionedSourceRecord,String>{VersionedSourceRecord::load(p).map_err(|_|"增量来源记录损坏或不可读取；未回退旧基准".into())}
fn validate_pointer(p:&Pointer,expected:&LaunchBinding,root:&Path)->Result<(),String>{if p.schema!=1||p.source_id!=expected.source_id||p.identity!=expected.identity||p.identity.root_path!=root||!p.record_path.is_absolute()||p.record_path.components().any(|c|matches!(c,std::path::Component::ParentDir))||p.record_path.file_name().and_then(|s|s.to_str())!=Some("current.compound.source.json"){return Err("增量来源指针与当前授权来源不一致".into())}Ok(())}
pub(crate) fn prefer_saved(pointer:&Path,authorized_seed:&Path,source_id:&str,root:&Path)->Result<Option<PathBuf>,String>{
 let scoped=scoped_pointer(pointer,source_id)?;
 let (file,legacy)=match std::fs::File::open(&scoped){Ok(f)=>(f,false),Err(e)if e.kind()==std::io::ErrorKind::NotFound=>{let f=match std::fs::File::open(pointer){Ok(f)=>f,Err(e)if e.kind()==std::io::ErrorKind::NotFound=>return Ok(None),Err(_)=>return Err("Legacy compound pointer unavailable".into())};(f,true)},Err(_)=>return Err("Source compound pointer unavailable".into())};

 let mut bytes=Vec::new();file.take(16385).read_to_end(&mut bytes).map_err(|_|"增量来源指针读取失败")?;if bytes.len()>16384{return Err("增量来源指针过大".into())}
 let p:Pointer=serde_json::from_slice(&bytes).map_err(|_|"增量来源指针格式无效")?;let seed=read_record(authorized_seed)?.binding();if seed.source_id!=source_id{return Err("当前来源身份不一致".into())}if legacy&&p.source_id!=seed.source_id{return Ok(None)}validate_pointer(&p,&seed,root)?;
 let chosen=read_record(&p.record_path)?;let checkpoint=chosen.binding();
 if !matches!(chosen,VersionedSourceRecord::V2(_))||!same_identity(&checkpoint,&seed){return Err("增量来源版本或身份不匹配".into())}
 // A complete snapshot can advance independently of an old delta pointer.
 // Compare applied positions only within the same NTFS journal. The caller
 // still opens and verifies the selected snapshot before serving or replaying it.
 if seed.journal_id==checkpoint.journal_id&&seed.applied_usn>checkpoint.applied_usn{return Ok(None);}
 Ok(Some(p.record_path))
}
pub(crate) fn observed_cursor(path:&Path,source:&str,generation:&str)->Result<(u64,i64),String>{let v=read_record(path)?;if !matches!(v,VersionedSourceRecord::V2(_)){return Err("预期增量发布".into())}let b=v.binding();if b.source_id!=source||b.generation!=generation{return Err("发布代已改变".into())}Ok((b.journal_id,b.applied_usn))}
pub(crate) fn save_verified_publication(pointer:&Path,plan:&serde_json::Value,source_id:&str,generation:&str,record_path:&Path)->Result<(),String>{let _writer=pointer_writer()?;let(temp,pointer)=prepare_verified_publication(pointer,plan,source_id,generation,record_path)?;crate::lertaro_live_ui::commit_source_choice_for(source_id,||std::fs::rename(temp,pointer).map_err(|_|"Compound source choice commit failed".into()))}
pub(crate) fn prepare_verified_publication(pointer:&Path,plan:&serde_json::Value,source_id:&str,generation:&str,record_path:&Path)->Result<(PathBuf,PathBuf),String>{
 if plan["CompoundCheckpointV2"]!=true||plan["Schema"]!=3{return Err("未明确选择增量来源".into())}
 let output=Path::new(plan["OutputPath"].as_str().ok_or("缺少增量输出目录")?);if !output.is_absolute()||record_path!=output.join("current.compound.source.json"){return Err("增量来源不在本次输出目录".into())}
 let record=read_record(record_path)?;if !matches!(record,VersionedSourceRecord::V2(_)){return Err("增量发布记录版本不匹配".into())}let b=record.binding();
 let root_id=plan["RootId"].as_str().and_then(|s|s.parse::<u128>().ok());if b.source_id!=source_id||b.generation!=generation||plan["SourceId"].as_str()!=Some(source_id)||plan["Root"].as_str().map(Path::new)!=Some(b.identity.root_path.as_path())||plan["VolumeGuid"].as_str()!=Some(b.identity.volume_guid.as_str())||plan["Serial32"].as_u64()!=Some(b.identity.volume_serial as u64)||root_id!=Some(b.identity.root_file_id){return Err("增量发布身份与已授权计划不一致".into())}
 let scoped=scoped_pointer(pointer,source_id)?;let pointer=scoped.as_path();
 let bytes=serde_json::to_vec(&Pointer{schema:1,source_id:b.source_id,identity:b.identity,record_path:record_path.into()}).map_err(|_|"增量指针序列化失败")?;if bytes.len()>16384{return Err("增量指针过大".into())}
 let stamp=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|_|"时钟不可用")?.as_nanos();let temp=pointer.with_extension(format!("{}.{stamp}.pending",std::process::id()));let mut f=std::fs::OpenOptions::new().write(true).create_new(true).open(&temp).map_err(|_|"增量指针暂存失败")?;f.write_all(&bytes).and_then(|_|f.sync_all()).map_err(|_|"增量指针写入失败")?;drop(f);Ok((temp,pointer.to_path_buf()))
}
#[cfg(test)]mod tests{use super::*;
 fn binding()->LaunchBinding{VersionedSourceRecord::from_bytes(include_bytes!("fixtures/v2.json")).unwrap().binding()}
 #[test]
 fn newer_complete_snapshot_takes_precedence_over_an_older_delta_in_the_same_journal() {
  let stamp=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
  let dir=std::env::temp_dir().join(format!("fm-saved-index-{}-{stamp}",std::process::id()));
  std::fs::create_dir(&dir).unwrap();
  let head=dir.join("current.compound.source.json");
  let seed=dir.join("current.source.json");
  let pointer=dir.join("search-source-compound.json");
  let base=binding();
  std::fs::write(&head,include_bytes!("fixtures/v2.json")).unwrap();
  std::fs::write(&pointer,serde_json::to_vec(&Pointer{schema:1,source_id:base.source_id.clone(),identity:base.identity.clone(),record_path:head.clone()}).unwrap()).unwrap();
  let mut record:source_record::SourceRecord=serde_json::from_slice(include_bytes!("fixtures/v1.json")).unwrap();
  for (journal,cursor,expected) in [(123,100,Some(&head)),(123,200,Some(&head)),(123,201,None),(124,201,Some(&head))] {
   record.current.journal_id=journal;
   record.current.applied_usn=cursor;
   std::fs::write(&seed,serde_json::to_vec(&record).unwrap()).unwrap();
   assert_eq!(prefer_saved(&pointer,&seed,&base.source_id,&base.identity.root_path).unwrap().as_ref(),expected);
  }
 }
 #[test]fn pointer_cannot_cross_authorized_source_or_root(){let b=binding();let mut p=Pointer{schema:1,source_id:b.source_id.clone(),identity:b.identity.clone(),record_path:r"C:\fixture\current.compound.source.json".into()};assert!(validate_pointer(&p,&b,&b.identity.root_path).is_ok());p.source_id="f".repeat(32);assert!(validate_pointer(&p,&b,&b.identity.root_path).is_err());p.source_id=b.source_id.clone();assert!(validate_pointer(&p,&b,Path::new(r"D:\")).is_err());}
 #[test]fn old_static_pointer_path_and_relative_pointer_are_not_compound(){let b=binding();for path in [r"C:\fixture\current.source.json",r"relative.json",r"C:\fixture\..\current.compound.source.json"]{let p=Pointer{schema:1,source_id:b.source_id.clone(),identity:b.identity.clone(),record_path:path.into()};assert!(validate_pointer(&p,&b,&b.identity.root_path).is_err());}}
 #[test]fn saved_compound_pointer_keeps_legacy_selection_and_corruption_fails_closed(){
  let stamp=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();let dir=std::env::temp_dir().join(format!("fm-compound-selection-{}-{stamp}",std::process::id()));std::fs::create_dir(&dir).unwrap();
  let record=VersionedSourceRecord::from_bytes(include_bytes!("fixtures/v2.json")).unwrap();let b=record.binding();let authority=dir.join("current.compound.source.json");std::fs::write(&authority,serde_json::to_vec(&record).unwrap()).unwrap();let VersionedSourceRecord::V2(c)=&record else{panic!()};let seed=dir.join("seed.source.json");std::fs::write(&seed,serde_json::to_vec(&c.baseline_v1).unwrap()).unwrap();
  let legacy=dir.join("search-source-selection.json");std::fs::write(&legacy,b"legacy-selection-preserved").unwrap();let pointer=dir.join("search-source-compound.json");
  let plan=serde_json::json!({"Schema":3,"CompoundCheckpointV2":true,"OutputPath":dir,"SourceId":b.source_id,"Root":b.identity.root_path,"VolumeGuid":b.identity.volume_guid,"Serial32":b.identity.volume_serial,"RootId":b.identity.root_file_id.to_string()});
  let old=Pointer{schema:1,source_id:b.source_id.clone(),identity:b.identity.clone(),record_path:authority.clone()};let old_bytes=serde_json::to_vec(&old).unwrap();std::fs::write(&pointer,&old_bytes).unwrap();assert_eq!(prefer_saved(&pointer,&seed,&b.source_id,&b.identity.root_path).unwrap(),Some(authority.clone()));
  let mut foreign=old;foreign.source_id="f".repeat(32);std::fs::write(&pointer,serde_json::to_vec(&foreign).unwrap()).unwrap();assert!(prefer_saved(&pointer,&seed,&b.source_id,&b.identity.root_path).unwrap().is_none());
  foreign.source_id=b.source_id.clone();foreign.identity.root_file_id+=1;std::fs::write(&pointer,serde_json::to_vec(&foreign).unwrap()).unwrap();assert!(prefer_saved(&pointer,&seed,&b.source_id,&b.identity.root_path).is_err());std::fs::write(&pointer,&old_bytes).unwrap();
  let(temp,destination)=prepare_verified_publication(&pointer,&plan,&b.source_id,&b.generation,&authority).unwrap();std::fs::rename(temp,destination).unwrap();assert_eq!(prefer_saved(&pointer,&seed,&b.source_id,&b.identity.root_path).unwrap(),Some(authority));assert_eq!(std::fs::read(&legacy).unwrap(),b"legacy-selection-preserved");assert_eq!(std::fs::read(&pointer).unwrap(),old_bytes);
  std::fs::write(scoped_pointer(&pointer,&b.source_id).unwrap(),b"broken-json").unwrap();assert!(prefer_saved(&pointer,&seed,&b.source_id,&b.identity.root_path).is_err());assert_eq!(std::fs::read(&legacy).unwrap(),b"legacy-selection-preserved");assert_eq!(std::fs::read(&pointer).unwrap(),old_bytes);

 }
 #[test]fn pointers_are_per_source_without_touching_global_legacy(){let legacy=Path::new(r"C:\profile\search-source-compound.json");let a=scoped_pointer(legacy,&"a".repeat(32)).unwrap();let b=scoped_pointer(legacy,&"b".repeat(32)).unwrap();assert_ne!(a,b);assert_ne!(a,legacy);assert_eq!(a,scoped_pointer(legacy,&"A".repeat(32)).unwrap());assert!(scoped_pointer(legacy,"../escape").is_err());}
 #[test]fn legacy_other_source_is_not_reused_but_same_source_is(){let b=binding();let mut p=Pointer{schema:1,source_id:b.source_id.clone(),identity:b.identity.clone(),record_path:r"C:\fixture\current.compound.source.json".into()};assert!(legacy_matches(&p,&b));p.source_id="f".repeat(32);assert!(!legacy_matches(&p,&b));p.source_id=b.source_id.clone();p.identity.root_file_id+=1;assert!(!legacy_matches(&p,&b));}
 #[test]fn two_roots_restart_independently_and_corrupt_one_never_rolls_back(){
 let dir=std::env::temp_dir().join(format!("fm-two-source-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));std::fs::create_dir(&dir).unwrap();let pointer=dir.join("search-source-compound.json");let mut items=Vec::new();
 for (i,text) in [include_str!("fixtures/v2.json").to_string(),include_str!("fixtures/v2.json").replace(&"a".repeat(32),&"f".repeat(32)).replace("C:","D:")].into_iter().enumerate(){let record=VersionedSourceRecord::from_bytes(text.as_bytes()).unwrap();let b=record.binding();let out=dir.join(i.to_string());std::fs::create_dir(&out).unwrap();let authority=out.join("current.compound.source.json");std::fs::write(&authority,serde_json::to_vec(&record).unwrap()).unwrap();let VersionedSourceRecord::V2(c)=record else{panic!()};let seed=out.join("seed.source.json");std::fs::write(&seed,serde_json::to_vec(&c.baseline_v1).unwrap()).unwrap();let plan=serde_json::json!({"Schema":3,"CompoundCheckpointV2":true,"OutputPath":out,"SourceId":b.source_id,"Root":b.identity.root_path,"VolumeGuid":b.identity.volume_guid,"Serial32":b.identity.volume_serial,"RootId":b.identity.root_file_id.to_string()});let(temp,dest)=prepare_verified_publication(&pointer,&plan,&b.source_id,&b.generation,&authority).unwrap();std::fs::rename(temp,&dest).unwrap();items.push((b,seed,authority,dest));}
 assert_ne!(items[0].3,items[1].3);for(b,seed,authority,_)in &items{assert_eq!(prefer_saved(&pointer,seed,&b.source_id,&b.identity.root_path).unwrap(),Some(authority.clone()));}
 let(b,_,authority,dest)=&items[0];std::fs::write(&pointer,serde_json::to_vec(&Pointer{schema:1,source_id:b.source_id.clone(),identity:b.identity.clone(),record_path:authority.clone()}).unwrap()).unwrap();let legacy_bytes=std::fs::read(&pointer).unwrap();std::fs::write(dest,b"broken").unwrap();assert!(prefer_saved(&pointer,&items[0].1,&b.source_id,&b.identity.root_path).is_err());let(b,seed,authority,_)=&items[1];assert_eq!(prefer_saved(&pointer,seed,&b.source_id,&b.identity.root_path).unwrap(),Some(authority.clone()));assert_eq!(std::fs::read(&pointer).unwrap(),legacy_bytes);
 }

 }

#[cfg(test)]mod rebuilt_lineage_tests{use super::*;
 #[test]fn rebuilding_cannot_select_old_valid_or_corrupt_compound_pointer(){
 let dir=std::env::temp_dir().join(format!("fm-fresh-compound-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));std::fs::create_dir(&dir).unwrap();let id="a".repeat(32);let base=dir.join("search-source-compound.json");let a=scoped_pointer(&base,&id).unwrap();std::fs::write(&a,b"legacy compound pointer unchanged").unwrap();std::fs::write(&base,b"legacy global unchanged").unwrap();
 let new=base.with_file_name(format!("search-rebuild-compound-{}-{}.json",id,"f".repeat(32)));let seed=dir.join("v1.json");std::fs::write(&seed,include_bytes!("fixtures/v1.json")).unwrap();
 assert_eq!(scoped_pointer(&new,&id).unwrap(),new);assert!(scoped_pointer(&new,&"b".repeat(32)).is_err());assert!(prefer_saved(&new,&seed,&id,Path::new(r"C:\")).unwrap().is_none());std::fs::write(&new,b"corrupt").unwrap();assert!(prefer_saved(&new,&seed,&id,Path::new(r"C:\")).is_err());assert_eq!(std::fs::read(&a).unwrap(),b"legacy compound pointer unchanged");
 }
}
