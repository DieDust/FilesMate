//! Only a successful, user-requested stop of an authenticated, previously serving observer may hand off.
//! Use the final stable head in the exact output directory; not a timer or a stale selection.
use super::*;
#[path="stopped_final_checkpoint.rs"]pub(crate) mod final_checkpoint;
use std::sync::{Mutex,OnceLock};
type Binding=fm_application::lertaro_query::LiveBinding;
type Config=fm_application::lertaro_query::Config;
pub(super) struct Deferred{pub old:Binding,slot:std::cell::RefCell<Option<Config>>}
pub(crate) struct Prepared{guard:Guard,config:Config,head_pins:Vec<std::fs::File>,pointer:Option<final_checkpoint::Pointer>}
pub(crate) struct Receipt{pub root:fm_contracts::LocatedFile,pub source_id:String,pub binding:Binding,pub output:PathBuf,pub compound:bool,pub plan:serde_json::Value,pub floor:Option<(u64,i64)>}
static PROFILE:OnceLock<fm_settings::profile_paths::Plan>=OnceLock::new();
static EXTRA:Mutex<Vec<(PathBuf,Guard)>>=Mutex::new(Vec::new());
pub(super) fn remember(p:&fm_settings::profile_paths::Plan){let _=PROFILE.set(p.clone());}
pub(crate) fn static_mode(root:&Path)->bool{
 let Some(ticket)=verified_seed::current_for(root) else{return false};let Some(pid)=ticket.host_pid()else{return false};
 let Ok(actual)=fm_platform_windows::locate(root)else{return false};
 actual.id.volume==ticket.record.identity.volume_serial as u64 && u128::from(actual.id.object)==ticket.record.identity.root_file_id &&
 fm_application::lertaro_query::static_serving_for(&actual,pid)
}
pub(super) fn bind_config(c:fm_application::lertaro_query::Config,old:Option<&Deferred>)->Result<(),String>{
 match old{Some(d)=>{if d.slot.borrow_mut().replace(c).is_some(){return Err("重复的静态查询接管".into())}Ok(())},None=>fm_application::lertaro_query::configure_explicit_source(c,fm_application::ReadScope::ordinary())}
}
pub(crate) fn save_exit_checkpoint(root: &fm_contracts::LocatedFile, source: &str,
    plan: &serde_json::Value, floor: Option<(u64, i64)>) -> Result<(), String> {
    let output = Path::new(plan["OutputPath"].as_str().ok_or("缺少本次更新的保存位置")?);
    let input = Path::new(plan["RecordPath"].as_str().ok_or("缺少本次更新的输入记录")?);
    let latest = output.join("current.compound.source.json");
    let (base, identity) = scoped_choices().into_iter().filter_map(Result::ok).find_map(|(_, _, choice)| {
        (choice.source_id == source && choice.identity.root_path == root.path &&
         choice.identity.root_file_id == u128::from(root.id.object) &&
         choice.identity.volume_serial as u64 == root.id.volume)
            .then_some((choice.record_path, choice.identity))
    }).or_else(|| {
        // Older installs can still have a single saved source instead of a
        // per-source choice. The already-verified ordinary host pins its base.
        let seed = verified_seed::current_for(&root.path)?;
        verified_seed::validate(&seed).ok()?;
        let identity = seed.record.identity;
        (seed.record.source_id == source && identity.root_path == root.path
            && identity.root_file_id == u128::from(root.id.object)
            && identity.volume_serial as u64 == root.id.volume)
            .then_some((seed.authority_path, identity))
    }).ok_or("找不到本盘保存的基准索引")?;
    let pointer = fresh_compound_lookup(source, &identity, &base)?
        .unwrap_or(compound_selection_path_for(&root.path)?);
    let saved = crate::lertaro_live_setup::saved_compound_for_cold(&pointer, &base, source, &root.path)?;
    if saved.as_deref() == Some(latest.as_path()) { return Ok(()); }
    if !final_checkpoint::acceptable_predecessor(saved.as_deref(), &base, input, &latest) {
        return Err("索引来源已更换".into());
    }
    let _output = final_checkpoint::pin_output(plan, output)?;
    let _head = head_digest(&latest)?.0;
    let record = versioned_source::VersionedSourceRecord::load(&latest)
        .map_err(|_| "无法验证最后一次增量保存")?;
    let current = record.binding();
    if current.source_id != source || current.identity != identity ||
        !final_checkpoint::cursor_ok(floor, current.journal_id, current.applied_usn)
    {
        return Err("最后一次增量与当前磁盘不一致".into());
    }
    let staged = final_checkpoint::Pointer::prepare(&pointer, &base, &root.path, plan,
        source, &current.generation, &latest, saved.as_deref())?;
    let _writer = crate::lertaro_live_driver::compound_source_selection::pointer_writer()?;
    staged.recheck()?;
    staged.publish()
}

fn choice_for(r:&Receipt)->Result<(PathBuf,bool,ScopedChoice),String>{
 let mut it=scoped_choices().into_iter().filter_map(Result::ok).filter(|(_,_,c)|c.source_id==r.source_id && c.identity.root_path==r.root.path && c.identity.root_file_id==u128::from(r.root.id.object) && c.identity.volume_serial as u64==r.root.id.volume);
 let v=it.next().ok_or("本盘未保存可验证的快照选择")?;if it.next().is_some(){return Err("本盘来源冲突".into())}Ok(v)
}
pub(crate) fn prepare(r:&Receipt)->Result<Prepared,String>{
 if r.source_id!=r.binding.source_id||!r.output.is_absolute(){return Err("停止回执身份不一致".into())}
 let profile=PROFILE.get().ok_or("设置上下文不可用")?;
 let(_path,_pending,c)=choice_for(r)?;let deferred=Deferred{old:r.binding.clone(),slot:Default::default()};let record=source_record::SourceRecord::load(&c.record_path).map_err(|_|"已保存快照来源不可读")?;
 if record.source_id!=c.source_id||record.identity!=c.identity{return Err("来源归属已变化".into())}
 let pointer=fresh_compound_lookup(&c.source_id,&c.identity,&c.record_path)?.unwrap_or(compound_selection_path_for(&c.identity.root_path)?);
 let head=crate::lertaro_live_setup::saved_compound_for_cold(&pointer,&c.record_path,&c.source_id,&c.identity.root_path)?;
 let mut head_pins=Vec::new();let mut staged_pointer=None;let g=if r.compound{
  let latest=r.output.join("current.compound.source.json");
  let input=Path::new(r.plan["RecordPath"].as_str().ok_or("缺少本次已授权恢复来源")?);
  if !final_checkpoint::acceptable_predecessor(head.as_deref(),&c.record_path,input,&latest){return Err("原增量选择已更改；未替换".into())}
  head_pins.extend(final_checkpoint::pin_output(&r.plan,&r.output)?);
  head_pins.push(head_digest(&c.record_path)?.0);head_pins.push(head_digest(&latest)?.0);
  let g=cold_compound::start_with_stop(&c.record_path,&record,&latest,Some(&deferred))?;
  let v=versioned_source::VersionedSourceRecord::load(&latest).map_err(|_|"末次增量记录不可读")?;let binding=v.binding();
  if binding.source_id!=r.source_id||!final_checkpoint::cursor_ok(r.floor,binding.journal_id,binding.applied_usn){return Err("末次增量早于本次已验证的日志位置".into())}
  staged_pointer=Some(final_checkpoint::Pointer::prepare(&pointer,&c.record_path,&r.root.path,&r.plan,&r.source_id,&binding.generation,&latest,head.as_deref())?);g
 }else{
  if head.is_some()||c.record_path!=r.output.join("current.source.json"){return Err("保存的快照不是本次停止的来源".into())}
  head_pins.push(head_digest(&c.record_path)?.0);
  let args=vec!["--search-source-record".to_owned(),c.record_path.to_string_lossy().into_owned()];
  start_product_bound(&args,profile,Some(&deferred))?.ok_or("未启动普通快照来源")?
 };
 let config=deferred.slot.into_inner().ok_or("静态查询未就绪")?;
 let t=verified_seed::current_for(&r.root.path).filter(|v|Some(v.token())==g.seed_token&&v.host_pid()==Some(g.child.pid())&&v.record.source_id==r.source_id).ok_or("已准备的静态票无效")?;
 verified_seed::validate(&t)?;
 // A saved rebuild may have been selected while serving. The verified peer
 // above uses the same durable authority when switching to static queries.
 Ok(Prepared{guard:g,config,head_pins,pointer:staged_pointer})
}
pub(crate) fn commit(r:&Receipt,prepared:Prepared)->Result<(),String>{
 let Prepared{guard:g,config,head_pins:_keep_until_cas,pointer}=prepared;
 let t=verified_seed::current_for(&r.root.path).filter(|v|Some(v.token())==g.seed_token&&v.host_pid()==Some(g.child.pid())&&v.record.source_id==r.source_id).ok_or("普通快照会话已更换")?;
 if config.root!=r.root||config.server_pid!=g.child.pid(){return Err("未绑定同一来源进程".into())}
 verified_seed::validate(&t)?;
 let mut extra=EXTRA.lock().map_err(|_|"无法持有静态查询会话")?;extra.try_reserve(1).map_err(|_|"无法预留静态会话")?;
 // All fallible identity/summary/ticket/ownership/slot-capacity checks precede the CAS.
 let _pointer_lock=if let Some(p)=&pointer{let g=crate::lertaro_live_driver::compound_source_selection::pointer_writer()?;p.recheck()?;Some(g)}else{None};
 fm_application::lertaro_query::configure_after_verified_stop_with_commit(config,&r.binding,||match &pointer{Some(p)=>p.publish(),None=>Ok(())})?;
 track_peer(&r.root.path,&t.record.source_id,&g.child,true);
 extra.retain(|(p,_)|p!=&r.root.path);extra.push((r.root.path.clone(),g));Ok(())
}
pub(crate) fn shutdown()->Result<(),String>{
 let mut all=std::mem::take(&mut *EXTRA.lock().map_err(|_|"快照会话退出状态不可用")?);
 for (_,g) in &mut all{g.begin_stop_all();}
 let deadline=std::time::Instant::now()+Duration::from_secs(10);let mut errors=Vec::new();
 for(_,g)in &mut all{errors.extend(g.stop_children(deadline));}
 if errors.is_empty(){Ok(())}else{Err(errors.join("; "))}
}
type Peer=std::sync::Weak<Mutex<Option<std::process::ChildStdin>>>;
static PEERS:Mutex<Vec<(PathBuf,String,Peer)>>=Mutex::new(Vec::new());
pub(super) fn track_peer(root:&Path,id:&str,child:&sidecar::Sidecar,replace:bool){
 let Ok(mut peers)=PEERS.lock()else{return};let mut prior=None;
 peers.retain(|(p,s,w)|{if p==root&&s==id{prior=w.upgrade();false}else{w.strong_count()>0}});
 peers.push((root.to_owned(),id.to_owned(),child.stop_ticket()));drop(peers);
 // The prior immutable static peer, if any, is no longer the route. Close only its
 // own retained standard-input handle (no PID-based signalling, no force kill).
 if replace{if let Some(w)=prior{if let Ok(mut input)=w.lock(){input.take();}}}
}
pub(super) fn head_digest(path:&Path)->Result<(std::fs::File,String),String>{
 use std::{io::Read,os::windows::fs::MetadataExt};use sha2::{Digest,Sha256};
 let f=source_record::input_paths::open_record(path).map_err(|_|"无法锁定已停止任务的最新记录")?;
 let max=if path.file_name().and_then(|x|x.to_str())==Some("current.compound.source.json"){32768}else{16384};let m=f.metadata().map_err(|_|"静态来源记录不可读")?;if !m.is_file()||m.file_attributes()&0x400!=0||m.len()>max{return Err("静态来源记录无效".into())}
 let mut bytes=Vec::new();(&f).take(max+1).read_to_end(&mut bytes).map_err(|_|"静态来源记录不可读")?;if bytes.len() as u64>max{return Err("静态来源过大".into())}Ok((f,format!("{:x}",Sha256::digest(bytes))))
}

#[cfg(test)]mod stopped_peer_tests{
 use super::*;
 #[test]fn shared_committed_head_is_readonly_and_releases_writers_after_verification(){
  let p=std::env::temp_dir().join(format!("fm-stophead-{}-{}.json",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));std::fs::write(&p,b"{}").unwrap();
  let(pin,h)=head_digest(&p).unwrap();assert_eq!(h,"44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a");assert!(std::fs::OpenOptions::new().write(true).open(&p).is_err());drop(pin);assert!(std::fs::OpenOptions::new().write(true).open(&p).is_ok());
 }
 #[test]#[ignore="explicit verified ordinary host and owned source fixture"]fn actual_old_static_child_retires_when_the_new_child_owns_the_same_root(){
  let exe=PathBuf::from(std::env::var_os("FM_STOP06_OWN_STATIC_HOST").unwrap());let src=PathBuf::from(std::env::var_os("FM_STOP06_OWN_STATIC_SEED").unwrap());
  let code=std::fs::read(exe.with_extension("dll")).unwrap();use sha2::{Digest,Sha256};assert_eq!(format!("{:x}",Sha256::digest(code)),"cb41e367b630ace07fea9cb8f244662f408c7dc03abf4159db1ad20af736be19");
  let rec=source_record::SourceRecord::load(&src).unwrap();let mut children=Vec::new();
  for i in 0..2{let end=format!("FilesMate-Lertaro-{:016x}{:016x}",std::process::id(),i+78164);let mut child=sidecar::Sidecar::spawn_commit(&exe,&src,&end).unwrap();let h:serde_json::Value=serde_json::from_str(&child.ready_line(Duration::from_secs(15)).unwrap()).unwrap();assert_eq!(h["source_id"].as_str(),Some(rec.source_id.as_str()));assert_eq!(h["pid"].as_u64(),Some(child.pid() as u64));track_peer(&rec.identity.root_path,&rec.source_id,&child,i==1);children.push(child);}
  let deadline=std::time::Instant::now()+Duration::from_secs(10);while children[0].poll().unwrap()!=sidecar::State::Closed(Some(0)){assert!(std::time::Instant::now()<deadline);std::thread::sleep(Duration::from_millis(10));}
  assert_eq!(children[1].poll().unwrap(),sidecar::State::Running);assert_eq!(children[1].stop_for(Duration::from_secs(10)).unwrap(),sidecar::State::Closed(Some(0)));
 }
}

#[cfg(test)]mod stopped_worker_fixture{
 use super::*;use std::{io::Write,process::{Command,Stdio},os::windows::process::CommandExt,sync::mpsc};
 struct OwnedFixture(PathBuf);
 impl crate::lertaro_live_driver::ApprovalLauncher for OwnedFixture{
 fn request(&mut self,_:PathBuf,args:Vec<String>)->Result<mpsc::Receiver<Result<crate::lertaro_approved_launcher::Process,crate::lertaro_live_driver::LaunchFailure>>,crate::lertaro_live_driver::LaunchFailure>{
  let(tx,rx)=mpsc::channel();let p=Command::new(&self.0).args(args).creation_flags(0x08000000).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::inherit()).spawn().map_err(|e|crate::lertaro_live_driver::LaunchFailure::NotStarted(e.to_string()))?;tx.send(Ok(p.into())).unwrap();Ok(rx)
 }}
 fn wait_for(root:&Path,tag:&str,check:impl Fn()->bool){let deadline=std::time::Instant::now()+Duration::from_secs(90);let mut last=String::new();while !check(){let s=crate::lertaro_live_ui::snapshot_for(root);if s.label!=last{eprintln!("{tag}: {}",s.label);last=s.label;}assert!(std::time::Instant::now()<deadline,"{tag}: {last}");std::thread::sleep(Duration::from_millis(25));}}
 #[test]#[ignore="explicit own unprivileged live fixture plus real ordinary static host; isolated process"]fn normal_stop_of_owned_observer_binds_current_static_source_in_this_session(){
  use sha2::{Digest,Sha256};use crate::lertaro_live_ui::{self as ui,Action};
  let fixture=PathBuf::from(std::env::var_os("FM_STOP06_OWN_LIVE_EXE").unwrap());assert_eq!(format!("{:x}",Sha256::digest(std::fs::read(&fixture).unwrap())),"cf83390ba9670248f6b17a5f97e940d17762ead787f1d7675cfd16cea4a37e98");
  let base=PathBuf::from(std::env::var_os("FM_STOP06_OWN_PROFILE").unwrap());assert_eq!(base.parent().unwrap().file_name().unwrap(),"INDEX-HANDOFF06");std::fs::create_dir(&base).unwrap();let profile=base.join("profile");let data=base.join("data");std::fs::create_dir_all(&profile).unwrap();std::fs::create_dir_all(&data).unwrap();
  let seed=PathBuf::from(std::env::var_os("FM_STOP06_OWN_STATIC_SEED").unwrap());assert!(seed.starts_with(PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap()).join("FilesMate-StaticCompoundQA")));let rec=source_record::SourceRecord::load(&seed).unwrap();let out=seed.parent().unwrap();
  let nonce=std::fs::read_to_string(out.join("OUTPUT-NONCE")).unwrap();assert_eq!(nonce.len(),32);assert!(nonce.bytes().all(|b|b.is_ascii_hexdigit()));
  let root=fm_platform_windows::locate(&rec.identity.root_path).unwrap();let settings=fm_settings::profile_paths::resolve(&std::env::current_exe().unwrap(),&fm_settings::profile_paths::Request{mode:fm_settings::profile_paths::RequestedMode::Auto,data_override:Some(data),settings_override:Some(profile),local_app_data:None}).unwrap();
  assert!(super::start(&[],&settings).unwrap().is_none());
  let spec=serde_json::json!({"Schema":1,"Intent":"build","Visibility":"explicit_owner_metadata","SourceId":rec.source_id,"Root":root.path,"VolumeGuid":rec.identity.volume_guid,"Serial32":rec.identity.volume_serial,"Serial64":1,"RootId":rec.identity.root_file_id.to_string(),"RecordPath":null,"OutputPath":out,"OutputSerial64":1,"OutputId":"1","OutputNonce":nonce,"MemoryBudgetBytes":67108864});
  crate::lertaro_live_driver::install_captured(crate::lertaro_live_driver::CapturedPlan{bytes:serde_json::to_vec(&spec).unwrap(),source_id:rec.source_id.clone(),allow_build:true,allow_restore:false,root:root.clone()},OwnedFixture(fixture)).unwrap(); ui::submit_for(&root.path,Action::Build).unwrap();wait_for(&root.path,"ordinary injected live",||fm_application::lertaro_query::source_ready_for(&root)&&ui::snapshot_for(&root.path).can_stop);
  // Inject only the already authenticated writer's durable-publication input. No raw volume scanner runs.
  super::stage_live_publication_for(&root,&rec.source_id,&rec.current.generation,out,&seed,false,false).unwrap();assert!(!super::serving_static_for(&root.path));ui::submit_for(&root.path,Action::Stop).unwrap();
  wait_for(&root.path,"ordinary serving after Stop",||{let _=super::active_verified_v1_seed_for(&root.path);super::serving_static_for(&root.path)&&!ui::installed_for(&root.path)});
  let t=super::active_verified_v1_seed_for(&root.path).unwrap();assert_eq!(t.record.current.generation,rec.current.generation);assert!(fm_application::lertaro_query::static_serving_for(&root,t.host_pid().unwrap()));assert!(super::verified_summary_for(&root.path).unwrap().snapshot_bytes.unwrap()>0);
  eprintln!("normal stop, actual observer exit and ordinary authenticated host/route with current base generation; no reboot");ui::shutdown(Duration::from_secs(10)).unwrap();fm_application::lertaro_query::shutdown_qa().unwrap();super::stop_handoff::shutdown().unwrap();assert!(!super::serving_static_for(&root.path));
 }

 struct FinalReceiptFixture<L:crate::lertaro_live_driver::ApprovalLauncher>{inner:crate::lertaro_live_driver::BootstrapDriver<L>,plan:serde_json::Value,floor:(u64,i64)}
 impl<L:crate::lertaro_live_driver::ApprovalLauncher> crate::lertaro_live_ui::Driver for FinalReceiptFixture<L>{
 fn action(&mut self,a:crate::lertaro_live_ui::Action)->Result<crate::lertaro_live_ui::Snapshot,String>{self.inner.action(a)}
 fn poll(&mut self)->Result<crate::lertaro_live_ui::Snapshot,String>{self.inner.poll()}
 fn startup_complete(&self)->bool{self.inner.startup_complete()}
 fn actually_closed(&self)->bool{self.inner.actually_closed()}
 fn interrupt_handle(&self)->std::sync::Arc<std::sync::atomic::AtomicBool>{self.inner.interrupt_handle()}
 fn take_stopped(&mut self)->Option<Receipt>{let mut r=self.inner.take_stopped()?;r.compound=true;r.plan=self.plan.clone();r.floor=Some(self.floor);Some(r)}
 }
 #[test]#[ignore="explicit private two-source fixture, real ordinary helper and read-only Host"]fn first_compound_head_at_stop_without_prior_pointer_is_served_and_saved(){
  use crate::lertaro_live_ui::{self as ui,Action,Driver};
  use sha2::{Digest,Sha256};
  let fixture=PathBuf::from(std::env::var_os("FM_STOP06_OWN_LIVE_EXE").unwrap());assert_eq!(format!("{:x}",Sha256::digest(std::fs::read(&fixture).unwrap())),"cf83390ba9670248f6b17a5f97e940d17762ead787f1d7675cfd16cea4a37e98");
  let base=PathBuf::from(std::env::var_os("FM_FASTSTOP07_OWN_PROFILE").unwrap());assert_eq!(base.parent().unwrap().file_name().unwrap(),"INDEX-HANDOFF06-FASTSTOP");std::fs::create_dir(&base).unwrap();let profile=base.join("profile");let data=base.join("data");std::fs::create_dir(&profile).unwrap();std::fs::create_dir(&data).unwrap();
  let spec:serde_json::Value=serde_json::from_slice(&std::fs::read(std::env::var_os("FM_FASTSTOP07_OWN_RECEIPT").unwrap()).unwrap()).unwrap();
  let seed=PathBuf::from(spec["seed"].as_str().unwrap());let head=PathBuf::from(spec["head"].as_str().unwrap());let trusted_root=PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap()).join("FilesMate-StaticCompoundQA");assert!(seed.starts_with(&trusted_root)&&head.starts_with(&trusted_root));let output=head.parent().unwrap();
  let rec=source_record::SourceRecord::load(&seed).unwrap();let root=fm_platform_windows::locate(&rec.identity.root_path).unwrap();
  let nonce=std::fs::read_to_string(output.join("OUTPUT-NONCE")).unwrap();let (serial,id)=final_checkpoint::test_output_id(output);
  let plan=serde_json::json!({"Schema":3,"Intent":"restore","CompoundCheckpointV2":true,"OwnedCommit":true,"SourceId":rec.source_id,"Root":root.path,"VolumeGuid":rec.identity.volume_guid,"Serial32":rec.identity.volume_serial,"RootId":rec.identity.root_file_id.to_string(),"RecordPath":seed,"OutputPath":output,"OutputSerial64":serial,"OutputId":id.to_string(),"OutputNonce":nonce});
  let make=serde_json::json!({"Schema":1,"Intent":"build","Visibility":"explicit_owner_metadata","SourceId":rec.source_id,"Root":root.path,"VolumeGuid":rec.identity.volume_guid,"Serial32":rec.identity.volume_serial,"Serial64":1,"RootId":rec.identity.root_file_id.to_string(),"RecordPath":null,"OutputPath":output,"OutputSerial64":1,"OutputId":"1","OutputNonce":nonce,"MemoryBudgetBytes":67108864});
  let settings=fm_settings::profile_paths::resolve(&std::env::current_exe().unwrap(),&fm_settings::profile_paths::Request{mode:fm_settings::profile_paths::RequestedMode::Auto,data_override:Some(data),settings_override:Some(profile),local_app_data:None}).unwrap();assert!(super::start(&[],&settings).unwrap().is_none());
  let driver=crate::lertaro_live_driver::BootstrapDriver::new(crate::lertaro_live_driver::CapturedPlan{bytes:serde_json::to_vec(&make).unwrap(),source_id:rec.source_id.clone(),allow_build:true,allow_restore:false,root:root.clone()},OwnedFixture(fixture)).unwrap();
  let mut initial=ui::Snapshot::default();initial.can_build=true;
  ui::install_for(root.clone(),rec.source_id.clone(),FinalReceiptFixture{inner:driver,plan:plan.clone(),floor:(rec.current.journal_id,rec.current.applied_usn)},initial).unwrap();
  ui::submit_for(&root.path,Action::Build).unwrap();wait_for(&root.path,"ordinary injected observer",||fm_application::lertaro_query::source_ready_for(&root)&&ui::snapshot_for(&root.path).can_stop);
  super::stage_live_publication_for(&root,&rec.source_id,&rec.current.generation,seed.parent().unwrap(),&seed,false,false).unwrap();
  let ptr=super::compound_selection_path_for(&root.path).unwrap();assert!(crate::lertaro_live_setup::saved_compound_for_cold(&ptr,&seed,&rec.source_id,&root.path).unwrap().is_none());
  ui::submit_for(&root.path,Action::Stop).unwrap();wait_for(&root.path,"new final head not previously selected",||super::serving_static_for(&root.path)&&!ui::installed_for(&root.path));
  assert_eq!(crate::lertaro_live_setup::saved_compound_for_cold(&ptr,&seed,&rec.source_id,&root.path).unwrap(),Some(head.clone()));
  let t=super::active_verified_v1_seed_for(&root.path).unwrap();assert_eq!(t.compound.as_ref().unwrap().head,head);assert!(fm_application::lertaro_query::static_serving_for(&root,t.host_pid().unwrap()));
  ui::shutdown(Duration::from_secs(10)).unwrap();fm_application::lertaro_query::shutdown_qa().unwrap();super::stop_handoff::shutdown().unwrap();assert!(!super::serving_static_for(&root.path));
 }
}
