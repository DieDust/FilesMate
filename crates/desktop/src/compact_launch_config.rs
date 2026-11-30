//! Explicit policy/bootstrap only. No Store is consumed or opened here.
//! Namespace must already exist. Create means a new registered child, not adoption.
use crate::compact_launch_args::{LaunchArgs,Mode};
use fm_application::{ReadScope,IndexExclusionSnapshot,IndexExclusionRule,IndexExclusionKind,IndexExclusionNameTarget};
use fm_application::compact_runtime::{Config,Capacity,Limits,Decision,RebuildPolicy};
use fm_contracts::{Cancel,LocatedFile,file_reads};
use fm_settings::{Loaded,profile_paths::Plan,compact_registry::Binding};
use serde::Deserialize;
use std::{path::{Path,PathBuf},time::{Duration,SystemTime,UNIX_EPOCH},sync::atomic::{AtomicU64,Ordering},io::Read};
use std::os::windows::fs::{OpenOptionsExt,MetadataExt};
const MAX_POLICY:usize=256*1024;
pub(crate) struct PreparedLaunch{pub config:Config,pub exit_timeout:Duration}
#[derive(Deserialize)]#[serde(deny_unknown_fields)]
struct Policy{version:u32,exit_timeout_ms:u64,rebuild:Retention,exclusions:Exclusions}
#[derive(Deserialize)]#[serde(deny_unknown_fields)]
struct Retention{max_children:usize,max_retained_bytes:u64,build_reserve_bytes:u64,free_floor_bytes:u64}
#[derive(Deserialize)]#[serde(deny_unknown_fields)]
struct Exclusions{schema:u32,revision:u64,rules:Vec<Rule>}
#[derive(Deserialize)]#[serde(deny_unknown_fields)]
struct Rule{id:u64,volume:Option<u64>,kind:Kind}
#[derive(Deserialize)]#[serde(deny_unknown_fields)]
enum Kind{Directory{path:PathBuf},NameGlob{pattern:String,target:Target}}
#[derive(Deserialize)]enum Target{Files,Directories,Any}
fn decode(bytes:&[u8])->Result<(RebuildPolicy,IndexExclusionSnapshot,Duration),String>{
 if bytes.is_empty()||bytes.len()>MAX_POLICY{return Err("policy file exceeds bounded input".into())}
 // Decode original bytes directly: duplicate fields must not be collapsed by Value.
 let p:Policy=serde_json::from_slice(bytes).map_err(|e|format!("invalid explicit compact policy: {e}"))?;
 if p.version!=1||!(1000..=300000).contains(&p.exit_timeout_ms){return Err("unsupported policy version or exit_timeout_ms outside 1000..300000".into())}
 let r=p.rebuild;
 if r.max_children==0||r.max_children>32||r.build_reserve_bytes==0||r.free_floor_bytes<64*1024*1024||r.build_reserve_bytes.checked_add(r.free_floor_bytes).is_none(){return Err("invalid explicit retention/reserve policy".into())}
 let e=p.exclusions;
 if e.schema!=1||e.revision>i64::MAX as u64||e.rules.len()>fm_application::INDEX_EXCLUSION_RULE_LIMIT{return Err("invalid exclusions version/revision/count".into())}
 let mut ids=std::collections::HashSet::new();
 let mut rules=Vec::with_capacity(e.rules.len());
 for r in e.rules{
  if r.id==0||!ids.insert(r.id){return Err("invalid/duplicate exclusion rule ID".into())}
  let kind=match r.kind{Kind::Directory{path}=>IndexExclusionKind::Directory{path},Kind::NameGlob{pattern,target}=>IndexExclusionKind::NameGlob{pattern,target:match target{Target::Files=>IndexExclusionNameTarget::Files,Target::Directories=>IndexExclusionNameTarget::Directories,Target::Any=>IndexExclusionNameTarget::Any}}};
  rules.push(IndexExclusionRule{id:r.id,volume:r.volume,kind});
 }
 let snapshot=IndexExclusionSnapshot{schema:e.schema,revision:e.revision,rules};
 // Pattern/normalization validation is repeated by the actual Source before dirty I/O.
 Ok((RebuildPolicy{max_children:r.max_children,max_retained_bytes:r.max_retained_bytes,build_reserve_bytes:r.build_reserve_bytes,free_floor_bytes:r.free_floor_bytes},snapshot,Duration::from_millis(p.exit_timeout_ms)))
}
fn disjoint(a:&Path,b:&Path)->bool{
 let a=fm_contracts::path_key(a);let b=fm_contracts::path_key(b);
 a!=b&&!a.starts_with(&(b.clone()+"005c"))&&!b.starts_with(&(a+"005c"))
}
fn physical(scope:&ReadScope,path:&Path)->Result<LocatedFile,String>{
 let e=scope.inspect(path).map_err(|e|e.to_string())?;
 if !e.is_dir||e.is_link||e.details.attributes.unwrap_or(0)&0x400!=0{return Err("compact launch requires a physical no-follow directory".into())}Ok(e.file)
}
fn policy_bytes(authority:&ReadScope,path:&Path,cancel:&Cancel)->Result<Vec<u8>,String>{
 let guard=file_reads().enter(path,false,cancel)?;
 if guard.cancel.is_cancelled(){return Err("policy read cancelled".into())}
 let _authority=authority.authorize(path)?;
 let parent=path.parent().ok_or("policy has no parent")?;
 let scope=ReadScope::private(vec![parent.to_path_buf()])?;
 let _lease=scope.authorize(path)?;
 let expected=scope.inspect(path).map_err(|e|e.to_string())?;
 if expected.is_dir||expected.is_link||expected.size>MAX_POLICY as u64{return Err("policy is not a bounded ordinary file".into())}
 let mut file=std::fs::OpenOptions::new().read(true).share_mode(1).custom_flags(0x00200000).open(path).map_err(|e|e.to_string())?;
 let m=file.metadata().map_err(|e|e.to_string())?;
 if !m.is_file()||m.file_attributes()&0x400!=0||fm_platform_windows::identity(&file).map_err(|e|e.to_string())?!=expected.file.id{return Err("policy identity/type changed".into())}
 let mut bytes=Vec::new();file.by_ref().take((MAX_POLICY+1)as u64).read_to_end(&mut bytes).map_err(|e|e.to_string())?;
 if guard.cancel.is_cancelled(){return Err("policy read cancelled".into())}
 if bytes.len()>MAX_POLICY||scope.inspect(path).map_err(|e|e.to_string())?.file!=expected.file{return Err("policy changed or exceeded byte budget".into())}Ok(bytes)
}
fn fresh_name()->Result<String,String>{
 static NEXT:AtomicU64=AtomicU64::new(1);
 let n=NEXT.fetch_update(Ordering::Relaxed,Ordering::Relaxed,|v|v.checked_add(1)).map_err(|_|"launch name counter exhausted")?;
 let tick=SystemTime::now().duration_since(UNIX_EPOCH).map_err(|e|e.to_string())?.as_nanos();
 let suffix=tick.checked_add(n as u128).ok_or("launch name overflow")?;
 // Uniqueness hint only. Native create_new/registration collision checks remain authoritative.
 Ok(format!("{suffix:032x}"))
}
/// Caller retains its one Store. Run native setup off the UI thread before install.
/// Existing namespace is explicit input, never a marker-derived authorization.
/// No directory is created here; Runtime creates only its own cache and registered child.
pub(crate) fn prepare(args:&LaunchArgs,profile:&Plan,loaded:&Loaded,authority:&ReadScope,cancel:&Cancel)->Result<PreparedLaunch,String>{
 if !authority.volume_allowed(){return Err("experimental launch requires original Ordinary authority".into())}
 if profile.settings_directory!=args.settings||profile.data_directory!=args.data{return Err("resolved profile differs from explicit CLI paths".into())}
 if !loaded.writable||loaded.snapshot.schema!=fm_settings::SCHEMA{return Err("settings are not current writable schema".into())}
 loaded.snapshot.preferences.validate()?;
 for(a,b)in[(&args.root,&args.settings),(&args.root,&args.namespace),(&args.root,&args.data),(&args.settings,&args.namespace),(&args.data,&args.namespace)]{
  if !disjoint(a,b){return Err("source/profile/data/namespace layout is not disjoint".into())}
 }
 let(rebuild,exclusions,exit_timeout)=decode(&policy_bytes(authority,&args.policy,cancel)?)?;
 let guards=[&args.root,&args.settings,&args.namespace,&args.data].into_iter().map(|p|file_reads().enter(p,true,cancel)).collect::<Result<Vec<_>,_>>()?;
 let paths=[&args.root,&args.settings,&args.namespace,&args.data];
 let scopes=paths.iter().map(|p|ReadScope::private(vec![(*p).clone()])).collect::<Result<Vec<_>,_>>()?;
 let leases=scopes.iter().zip(paths).map(|(scope,p)|scope.authorize(p)).collect::<Result<Vec<_>,_>>()?;
 let root=physical(&scopes[0],&args.root)?;let profile_id=physical(&scopes[1],&args.settings)?;let namespace=physical(&scopes[2],&args.namespace)?;let _data=physical(&scopes[3],&args.data)?;
 if matches!(args.mode,Mode::Create)&&std::fs::read_dir(&args.namespace).map_err(|e|e.to_string())?.next().is_some(){return Err("create requires explicitly supplied empty namespace; unknown inventory is not adopted".into())}
 if guards.iter().any(|g|g.cancel.is_cancelled()){return Err("launch setup cancelled".into())}
 let suffix=fresh_name()?;
 let config=Config{binding:Binding{profile:profile_id,namespace},root,authority:authority.binding(),directory_cache:args.data.join(format!("compact-directory-{suffix}")),new_child:format!("store-{suffix}"),decision:match args.mode{Mode::Create=>Decision::ExplicitRebuild,Mode::Recover=>Decision::RecoverOnly},limits:Limits{capacity:Capacity::Automatic,max_batch_bytes:1024*1024},rebuild,exclusions,native_notifications:true};
 // All temporary pins are released before the worker takes its own admissions.
 drop(leases);drop(scopes);drop(guards);
 Ok(PreparedLaunch{config,exit_timeout})
}
#[cfg(test)]mod tests{
 use super::*;
 const VALID:&str=r#"{"version":1,"exit_timeout_ms":30000,"rebuild":{"max_children":3,"max_retained_bytes":1073741824,"build_reserve_bytes":67108864,"free_floor_bytes":67108864},"exclusions":{"schema":1,"revision":0,"rules":[]}}"#;
 #[test]fn policy_requires_explicit_version_deadline_and_full_fields(){let(r,e,t)=decode(VALID.as_bytes()).unwrap();assert_eq!(r.max_children,3);assert!(e.rules.is_empty());assert_eq!(t,Duration::from_secs(30));for s in [VALID.replace("30000","999"),VALID.replace("30000","300001"),VALID.replace("\"version\":1","\"version\":2"),VALID.replace("\"rules\":[]","\"rules\":[],\"unknown\":1"),VALID.replace("\"version\":1","\"version\":1,\"version\":1")]{assert!(decode(s.as_bytes()).is_err());}}
 #[test]fn layout_is_component_bounded_and_case_insensitive(){assert!(!disjoint(Path::new(r"C:\root"),Path::new(r"c:\root\child")));assert!(disjoint(Path::new(r"C:\root"),Path::new(r"C:\root2")));assert!(!disjoint(Path::new(r"C:\root"),Path::new(r"C:\root")));}
 #[test]fn actual_policy_read_is_bounded_cancelled_and_does_not_create_namespace(){
  static NEXT:AtomicU64=AtomicU64::new(1);let base=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture root")).join(format!("s9-launch-policy-{}-{}",std::process::id(),NEXT.fetch_add(1,Ordering::Relaxed)));assert!(!base.exists());std::fs::create_dir(&base).unwrap();let file=base.join("policy.json");std::fs::write(&file,VALID).unwrap();let scope=ReadScope::ordinary();let cancel=Cancel::default();assert_eq!(policy_bytes(&scope,&file,&cancel).unwrap(),VALID.as_bytes());cancel.cancel();assert!(policy_bytes(&scope,&file,&cancel).is_err());std::fs::write(&file,vec![b' ';MAX_POLICY+1]).unwrap();assert!(policy_bytes(&scope,&file,&Cancel::default()).is_err());assert!(!base.join("namespace").exists());
 }
 #[test]fn actual_prepare_keeps_four_single_root_scopes_and_rejects_unknown_namespace(){
  let base=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture root")).join(format!("s9-launch-prepare-{}",std::process::id()));
  assert!(!base.exists());std::fs::create_dir(&base).unwrap();
  let args=LaunchArgs{root:base.join("source"),namespace:base.join("namespace"),settings:base.join("profile"),data:base.join("data"),policy:base.join("policy.json"),mode:Mode::Create};
  for p in [&args.root,&args.namespace,&args.settings,&args.data]{std::fs::create_dir(p).unwrap();}
  std::fs::write(&args.policy,VALID).unwrap();
  let profile=fm_settings::profile_paths::resolve(&std::env::current_exe().unwrap(),&fm_settings::profile_paths::Request{mode:fm_settings::profile_paths::RequestedMode::Auto,data_override:Some(args.data.clone()),settings_override:Some(args.settings.clone()),local_app_data:None}).unwrap();
  let(store,loaded)=fm_settings::Store::open(args.settings.clone(),None).unwrap();
  let prepared=prepare(&args,&profile,&loaded,&ReadScope::ordinary(),&Cancel::default()).unwrap();
  assert_eq!(prepared.config.root.path,args.root);assert_eq!(prepared.config.binding.namespace.path,args.namespace);
  assert!(matches!(prepared.config.decision,Decision::ExplicitRebuild));assert!(matches!(prepared.config.limits.capacity,Capacity::Automatic));
  assert!(!prepared.config.directory_cache.exists());assert_eq!(std::fs::read_dir(&args.namespace).unwrap().count(),0);
  let mut overlapping=args.clone();overlapping.namespace=args.root.clone();
  assert!(prepare(&overlapping,&profile,&loaded,&ReadScope::ordinary(),&Cancel::default()).err().unwrap().contains("disjoint"));
  let mut volume=args.clone();volume.root=args.root.ancestors().last().unwrap().to_path_buf();
  assert!(prepare(&volume,&profile,&loaded,&ReadScope::ordinary(),&Cancel::default()).is_err());
  let mut missing=args.clone();missing.root=base.join("absent-source");
  assert!(prepare(&missing,&profile,&loaded,&ReadScope::ordinary(),&Cancel::default()).is_err());
  std::fs::write(args.namespace.join("unknown"),b"keep").unwrap();
  assert!(prepare(&args,&profile,&loaded,&ReadScope::ordinary(),&Cancel::default()).err().unwrap().contains("empty namespace"));
  assert_eq!(std::fs::read(args.namespace.join("unknown")).unwrap(),b"keep");drop(store);
 }
}
