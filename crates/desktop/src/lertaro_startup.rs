//! Explicit isolated snapshot mode. No default spawn, no old-index fallback.
use std::{path::{Path,PathBuf},time::Duration};
#[path="lertaro_sidecar.rs"]mod sidecar;
#[path="versioned_source.rs"]mod versioned_source;
#[path="cold_compound_startup.rs"]mod cold_compound;
#[path="stopped_snapshot_handoff.rs"]pub(crate) mod stop_handoff;
pub(crate) fn serving_static_for(root: &Path) -> bool {
    if crate::search_process::manager() { return crate::search_process_index::drive(root).static_source; }
    stop_handoff::static_mode(root)
}
pub(crate) fn selected(args:&[String])->bool{crate::lertaro_mode_flags::snapshot_selected(args)}
pub(crate) fn validate_profile(args:&[String],profile:&fm_settings::profile_paths::Plan)->Result<(),String>{
#[cfg(feature="lertaro-qa")]
 if selected(args)&&record_arg(args)?.is_some(){return Err("Choose either QA snapshot or a source record, not both".into())}
 if record_arg(args)?.is_some()&&conflicting_args(args){return Err("Explicit source record cannot combine another index route".into())}
 #[cfg(feature="lertaro-qa")]
 {
 if !selected(args){return Ok(())}
 let base=Path::new(r"C:\FilesMate-QA\development\Lertaro-upstream-feasibility");
 if conflicting_args(args){return Err("Snapshot QA mode cannot combine another index route".into())}
 if !profile.settings_directory.starts_with(base)||!profile.data_directory.starts_with(base){return Err("Snapshot QA requires explicitly isolated project profile and data paths; user profile unchanged".into())}
 }
 #[cfg(not(feature="lertaro-qa"))]
 let _ = profile;
 Ok(())
}
// The source module owns Child; this application guard outlives all search tabs.
pub(crate) struct Guard{child:sidecar::Sidecar,seed_token:Option<u64>,siblings:Vec<Guard>,_payload_pins:Vec<std::fs::File>}
impl Drop for Guard{fn drop(&mut self){if let Some(t)=self.seed_token.take(){verified_seed::revoke(t);}}}
impl Guard{
 fn begin_stop_all(&mut self){self.child.begin_stop();for s in &mut self.siblings{s.begin_stop_all();}}
 fn stop_children(&mut self,deadline:std::time::Instant)->Vec<String>{let mut errors=Vec::new();if let Some(t)=self.seed_token.take(){verified_seed::revoke(t);}for sibling in &mut self.siblings{errors.extend(sibling.stop_children(deadline));}match self.child.stop_for(deadline.saturating_duration_since(std::time::Instant::now())){Ok(sidecar::State::Closed(Some(0)))=>{},s=>errors.push(format!("Source close={s:?}"))};errors}
 pub(crate) fn shutdown(&mut self)->Result<(),String>{let q=fm_application::lertaro_query::shutdown_qa();self.begin_stop_all();let mut errors=self.stop_children(std::time::Instant::now()+Duration::from_secs(10));if let Err(e)=q{errors.push(e);}if errors.is_empty(){Ok(())}else{Err(errors.join("; "))}}
}
#[cfg(feature="lertaro-qa")]
fn start_qa(args:&[String],profile:&fm_settings::profile_paths::Plan)->Result<Option<Guard>,String>{
 validate_profile(args,profile)?;if !selected(args){return Ok(None)}
 let base=PathBuf::from(r"C:\FilesMate-QA\development\Lertaro-upstream-feasibility");
 let dotnet=std::env::var_os("FM_LERTARO_DOTNET").map(PathBuf::from).ok_or("Explicit verified QA .NET runtime required")?;
 let dll=base.join(r"ipc-snapshot-host\bin\Release\net10.0-windows\Host.dll");
 let snapshot=base.join(r"native-readonly-qa\runs\428b4eb9-9ca3-45fb-b201-b82f6365b01f\c.idx");
 let sha="A785BD349BD00A4E1F843106402655AE3F4F133DD4AA8E21610CC7416664C96D";
 let endpoint=format!("FilesMate-Lertaro-QA-{:016x}{:016x}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|e|e.to_string())?.as_nanos()as u64);
 let mut child=sidecar::Sidecar::spawn(&sidecar::Config{dotnet,host_dll:dll,snapshot,endpoint:endpoint.clone(),snapshot_sha256:sha.into()}).map_err(str::to_string)?;
 let hello=match child.ready_line(Duration::from_secs(15)){Ok(v)=>v,Err(e)=>{let state=child.stop_for(Duration::from_secs(10));return Err(format!("Source greeting unavailable: {e}; close={state:?}"))}};
 let bind=(||{let h:serde_json::Value=serde_json::from_str(&hello).map_err(|_|"Invalid source greeting")?;
 if h["ready"].as_bool()!=Some(true)||h["pid"].as_u64()!=Some(child.pid()as u64)||h["endpoint"].as_str()!=Some(endpoint.as_str())||h["snapshot_only"].as_bool()!=Some(true)||h["snapshot_sha256"].as_str()!=Some(sha){return Err("Source identity/hash greeting mismatch".into())}
 let root=fm_platform_windows::locate(Path::new(r"C:\")).map_err(|_|"Volume context unavailable")?;
 let expected=fm_platform_windows::locate(&base.join(r"native-readonly-qa\binding-428b4eb9-9ca3-45fb-b201-b82f6365b01f.json")).map_err(|_|"Owned QA binding unavailable")?;
 fm_application::lertaro_query::configure_snapshot_qa(fm_application::lertaro_query::Config{compound_client:false,endpoint,server_pid:child.pid(),root},expected)
 })();
 if let Err(e)=bind{let state=child.stop_for(Duration::from_secs(10));return Err(format!("{e}; close={state:?}"))}
 Ok(Some(Guard{child,seed_token:None,siblings:Vec::new(),_payload_pins:Vec::new()}))
}

fn conflicting_args(args:&[String])->bool{args.iter().any(|a|a=="--sample-root"||a=="--sample-peer"||a.starts_with("--sample-root=")||a.starts_with("--sample-peer=")||a.starts_with("--experimental-compact-")||a.starts_with("--compact-"))}
#[cfg(test)]mod tests{use super::*;#[test]fn snapshot_mode_rejects_all_old_source_modes(){for arg in ["--experimental-compact-create","--experimental-compact-recover","--experimental-compact-root=C:\\","--sample-root","--sample-peer=x"]{assert!(conflicting_args(&[arg.into()]));}}#[test]fn ordinary_launch_does_not_select_or_spawn(){assert!(!selected(&["--installed".into()]));assert!(!conflicting_args(&["--open".into(),"owned".into()]));}}

#[path="source_record.rs"]mod source_record;
use std::sync::{Mutex,OnceLock};
static SELECTION_STORE:OnceLock<PathBuf>=OnceLock::new();
static UI_NOTICE:OnceLock<Mutex<String>>=OnceLock::new();
static EXTERNAL_MODE:std::sync::atomic::AtomicBool=std::sync::atomic::AtomicBool::new(false);
fn notice(message:String){*UI_NOTICE.get_or_init(||Mutex::new(String::new())).lock().unwrap_or_else(|e|e.into_inner())=message;}
pub(crate) fn enabled()->bool{EXTERNAL_MODE.load(std::sync::atomic::Ordering::Acquire)}
pub(super) fn set_borrowed_mode() {
    EXTERNAL_MODE.store(true, std::sync::atomic::Ordering::Release);
}
pub(crate) fn external_mode(args:&[String])->bool{!conflicting_args(args)}
fn record_arg(args:&[String])->Result<Option<PathBuf>,String>{let mut selected=None;for(i,arg)in args.iter().enumerate(){if arg=="--search-source-record"{if selected.is_some(){return Err("Only one explicit search source is supported in this version".into())}let p=args.get(i+1).filter(|s|!s.starts_with("--")).ok_or("Missing source record path")?;let p=PathBuf::from(p);if !p.is_absolute(){return Err("Source record path must be absolute".into())}selected=Some(p);}else if arg.starts_with("--search-source-record="){return Err("Use separate source-record flag and path".into())}}Ok(selected)}
#[derive(serde::Serialize,serde::Deserialize)]#[serde(deny_unknown_fields)]struct Selection{schema:u32,record_path:PathBuf}
fn load_selection(path:&Path)->Result<Option<PathBuf>,String>{use std::io::Read;let file=match source_record::input_paths::open_record(path){Ok(f)=>f,Err(e)if e.kind()==std::io::ErrorKind::NotFound=>return Ok(None),Err(_)=>return Err("搜索来源选择无法读取；未启用旧索引".into())};let mut bytes=Vec::new();file.take(4097).read_to_end(&mut bytes).map_err(|_|"来源选择读取失败")?;if bytes.len()>4096{return Err("来源选择文件过大".into())}let s:Selection=serde_json::from_slice(&bytes).map_err(|_|"来源选择格式无效")?;if s.schema!=1||!s.record_path.is_absolute(){return Err("来源选择格式无效".into())}Ok(Some(s.record_path))}
pub(crate) fn status_text()->String{let detail=UI_NOTICE.get_or_init(||Mutex::new("尚未选择搜索来源。请选择已有快照的源配置，不会自动扫描磁盘。".into())).lock().unwrap_or_else(|e|e.into_inner()).clone();if fm_application::lertaro_query::configured(){if fm_application::lertaro_query::source_ready(){format!("快照可搜索，尚未启用实时更新。{detail}")}else{format!("搜索来源暂不可用；旧索引未启动。{detail}")}}else{detail}}
pub(crate) fn save_selection(path:PathBuf)->Result<(),String>{
 let record=source_record::SourceRecord::load(&path).map_err(|_|"源配置格式无效或无法读取；未保存")?;if !is_commit(&path){record.check_snapshot_present().map_err(|_|"快照缺失；未保存")?;}
 let store=SELECTION_STORE.get().ok_or("搜索设置尚未初始化")?;
 let bytes=serde_json::to_vec(&Selection{schema:1,record_path:path}).map_err(|e|e.to_string())?;
 if bytes.len()>4096{return Err("源配置路径过长".into())}
 let temp=store.with_extension(format!("{}.pending",std::process::id()));
 {use std::io::Write;let mut f=std::fs::OpenOptions::new().write(true).create_new(true).open(&temp).map_err(|_|"无法创建来源选择暂存；请重试")?;f.write_all(&bytes).map_err(|_|"来源选择保存失败")?;f.sync_all().map_err(|_|"来源选择保存失败")?;}
 // Explicit settings action replaces only this data-only pointer; source/index bytes untouched.
 std::fs::rename(&temp,store).map_err(|_|"来源选择未提交；原选择保持不变")?;
 verified_seed::clear_root(&record.identity.root_path);
 notice("已保存新的来源选择，重启后校验并启用；当前来源未切换，也未新建索引。".into());Ok(())
}
fn start_product(args:&[String],profile:&fm_settings::profile_paths::Plan)->Result<Option<Guard>,String>{start_product_bound(args,profile,None)}
fn start_product_bound(args:&[String],profile:&fm_settings::profile_paths::Plan,old:Option<&stop_handoff::Deferred>)->Result<Option<Guard>,String>{
 validate_profile(args,profile)?;
 if !external_mode(args){return Ok(None)}
 EXTERNAL_MODE.store(true,std::sync::atomic::Ordering::Release);
 crate::lertaro_live_ui::output_preference::init(&profile.settings_directory);let _=SELECTION_STORE.set(profile.settings_directory.join("search-source-selection.json"));
#[cfg(feature="lertaro-qa")]
 if selected(args){notice("当前使用明确选择的测试快照，仅用于受控验证。".into());return start_qa(args,profile)}
 let explicit=record_arg(args)?;let pending=if explicit.is_none(){load_pending()?}else{None};
 let record_path=match explicit{Some(p)=>Some(p),None=>match pending.as_ref(){Some(p)=>Some(p.record_path.clone()),None=>load_selection(SELECTION_STORE.get().unwrap())?}};
 let Some(record_path)=record_path else{notice("尚未选择搜索来源。请选择已有快照的源配置；不会自动扫描磁盘或恢复旧索引。".into());return Ok(None)};
 let held=if old.is_some(){Some(stop_handoff::head_digest(&record_path)?)}else{None};
 let payload_pins=if old.is_some(){let files=crate::trusted_live_payload::FILES.iter().map(|(p,h)|(PathBuf::from(p),h.to_string())).collect::<Vec<_>>();crate::lertaro_approved_launcher::verify_installed_payload(&files).map_err(|_|"普通索引组件未通过校验")?}else{Vec::new()};
 let (_authority_pin,record)=source_record::SourceRecord::load_pinned(&record_path).map_err(|_|"源配置无效或不可读取；未启用搜索来源")?;
 if old.is_some_and(|b|b.old.source_id!=record.source_id){return Err("停止的来源与已发布快照不匹配".into())}
 if let Some(candidate)=pending.as_ref(){if record.source_id!=candidate.source_id||(!is_commit(&record_path)&&record.current.generation!=candidate.generation){return Err("待验证来源与已发布身份不一致；上一选择保留，未重建".into())}}
 if !is_commit(&record_path){record.check_snapshot_present().map_err(|_|"快照缺失；旧索引未启动，也未自动重建")?;}
 let host_exe=std::env::current_exe().map_err(|e|e.to_string())?.parent().ok_or("Application directory unavailable")?.join(r"companions\lertaro-live\FilesMate.Lertaro.Host.exe");
 let endpoint=format!("FilesMate-Lertaro-{:016x}{:016x}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|e|e.to_string())?.as_nanos()as u64);
 let mut child=if is_commit(&record_path){sidecar::Sidecar::spawn_commit(&host_exe,&record_path,&endpoint)}else{sidecar::Sidecar::spawn_record(&host_exe,&record_path,&endpoint)}.map_err(|_|"可信来源组件缺失或无法启动；请检查安装完整性")?;
 let mut verified_choice=None;let mut previous_fallback=false;let mut selection_note=String::new();let admission=(||{let line=child.ready_line(Duration::from_secs(15)).map_err(str::to_string)?;let h:serde_json::Value=serde_json::from_str(&line).map_err(|_|"来源握手格式无效")?;
 if let Some((_,digest))=&held{if !h["source_authority_sha256"].as_str().is_some_and(|v|v.eq_ignore_ascii_case(digest))||h["generation"].as_str()!=Some(record.current.generation.as_str()){return Err("停止后的最新稳定来源未通过校验".into())}}
 let selected=if is_commit(&record_path){Some(selected_commit_record(&record_path,&record,&h)?)}else{None};let record=selected.as_ref().unwrap_or(&record);previous_fallback=selected.is_some()&&h["verified_previous_fallback"].as_bool()==Some(true);if selected.is_some(){selection_note=format!("实际快照代 {}；快照日志水位 {}。",record.current.generation,record.current.applied_usn);}
 if h["ready"].as_bool()!=Some(true)||h["snapshot_only"].as_bool()!=Some(true)||h["pid"].as_u64()!=Some(child.pid()as u64)||h["endpoint"].as_str()!=Some(endpoint.as_str())||h["source_id"].as_str()!=Some(record.source_id.as_str())||h["generation"].as_str()!=Some(record.current.generation.as_str())||h["snapshot_sha256"].as_str().map(str::to_ascii_uppercase)!=Some(record.current.snapshot_sha256.to_ascii_uppercase())||h["root_file_id"].as_str()!=Some(record.identity.root_file_id.to_string().as_str())||h["volume_guid"].as_str()!=Some(record.identity.volume_guid.as_str())||h["volume_serial"].as_u64()!=Some(record.identity.volume_serial as u64){return Err("来源身份或快照校验不匹配；未启用搜索".into())}
 if old.is_some()&&previous_fallback{return Err("本次已发布快照未能验证；不会在停止后切换到上一代".into())}
 let root=fm_platform_windows::locate(&record.identity.root_path).map_err(|_|"普通用户无法访问来源目录")?;
 if u128::from(root.id.object)!=record.identity.root_file_id||root.id.volume!=record.identity.volume_serial as u64{return Err("来源身份改变或当前文件身份宽度不支持；未启用搜索".into())}
 verified_choice=Some((if is_commit(&record_path){record_path.parent().unwrap().join(format!("{}.idx.source.json",record.current.generation))}else{record_path.clone()},record.clone()));
 stop_handoff::bind_config(fm_application::lertaro_query::Config{compound_client:false,endpoint,server_pid:child.pid(),root},old)
 })();if let Err(e)=admission{let state=child.stop_for(Duration::from_secs(10));notice(format!("搜索来源不可用：{e}；未启动旧索引。{}",if matches!(state,Ok(sidecar::State::Closed(_))){"来源后台已关闭。"}else{"仍在等待来源后台退出。"}));return Ok(Some(Guard{child,seed_token:None,siblings:Vec::new(),_payload_pins:payload_pins}))}
 // Promotion persists selection and invalidates any old ticket. Issue this session's
 // ticket only afterwards, including a nonfatal promotion/archive failure.
 let promotion_error=pending.as_ref().and_then(|candidate|promote_pending(candidate).err());
 let (verified_path,verified_record)=verified_choice.ok_or("Missing verified static choice")?;let ticket=verified_seed::issue(child.pid(),record_path.clone(),verified_path,&verified_record)?;if old.is_some(){snapshot_statistics::stage_stopped_summary(&ticket)?;}else{snapshot_statistics::refresh(&ticket);}let seed_token=Some(ticket.token());if old.is_none(){stop_handoff::track_peer(&ticket.root(),&ticket.record.source_id,&child,false); }
 if let Some(e)=promotion_error{notice(format!("已验证快照可查询，但恢复选择尚未保存：{e}；上一选择保留"));return Ok(Some(Guard{child,seed_token,siblings:Vec::new(),_payload_pins:payload_pins}))}
 notice(format!("{}已选择来源 {}。结果按当前用户权限核验；快照记录数不代表磁盘当前文件总数。",format!("{}{}",if previous_fallback{"已使用验证通过的上一代快照，不代表实时或日志连续。"}else{""},selection_note),record.identity.root_path.display()));Ok(Some(Guard{child,seed_token,siblings:Vec::new(),_payload_pins:payload_pins}))
}

pub(crate) fn start(args:&[String],profile:&fm_settings::profile_paths::Plan)->Result<Option<Guard>,String>{
 stop_handoff::remember(profile);verified_seed::clear();crate::lertaro_live_ui::output_preference::init(&profile.settings_directory);let _=SELECTION_STORE.set(profile.settings_directory.join("search-source-selection.json"));
 let normal=external_mode(args)&&!selected(args)&&record_arg(args)?.is_none();let choices=if normal{scoped_choices()}else{Vec::new()};
 // This is the previous single-choice layout of the same Lertaro engine, not
 // the pre-Rust application's search-index.json or SQLite cache.
 let skip_single_choice=normal&&single_choice_overridden(&choices);
 if skip_single_choice{EXTERNAL_MODE.store(true,std::sync::atomic::Ordering::Release);}
 let mut guard=if skip_single_choice{None}else{match start_product(args,profile){Ok(v)=>v,Err(e)if !selected(args)=>{notice(format!("Source unavailable: {e}"));None},Err(e)=>return Err(e)}};
 if external_mode(args)&&!selected(args)&&record_arg(args)?.is_none(){
  for choice in choices{match choice{
   Err(e)=>notice(format!("A saved source was not restored: {e}")),
   Ok((path,pending,c))=>{
    if verified_seed::current_for(&c.identity.root_path).is_some(){continue;}
    let result=(||{let record=source_record::SourceRecord::load(&c.record_path).map_err(|_|"Saved source record unavailable")?;if record.source_id!=c.source_id||record.identity!=c.identity{return Err("Saved source identity changed".to_string())}
     let explicit=vec!["--search-source-record".to_string(),c.record_path.to_string_lossy().into_owned()];let pointer=fresh_compound_lookup(&c.source_id,&c.identity,&c.record_path)?.unwrap_or(compound_selection_path_for(&c.identity.root_path)?);
     let compound=crate::lertaro_live_setup::saved_compound_for_cold(&pointer,&c.record_path,&c.source_id,&c.identity.root_path)?;
     let child=match compound{Some(head)=>Some(cold_compound::start_saved(&c.record_path,&record,&head)?),None=>start_product(&explicit,profile)?};
     let verified=verified_seed::current_for(&c.identity.root_path).filter(|s|s.record.source_id==c.source_id);
      if pending && verified.is_some() {
          let result = scoped_choice_path(&c.source_id, false)
              .and_then(|selected| promote_verified_scoped_choice(&path, &selected, &c));
          if let Err(error) = result { notice(error); }
      }
     Ok(child)
    })();match result{Ok(Some(child))=>{if let Some(g)=guard.as_mut(){g.siblings.push(child)}else{guard=Some(child)}},Ok(None)=>{},Err(e)=>notice(format!("Source {} unavailable: {e}",c.identity.root_path.display()))}
   }
  }}
 }
 Ok(guard)
}

pub(crate) fn selection_error(error:&str){notice(format!("来源选择未保存：{error}。当前来源保持不变。"));}

#[cfg(test)]mod record_selection_tests{use super::*;
 #[test]fn explicit_record_arguments_do_not_select_runtime(){assert_eq!(record_arg(&["--search-source-record".into(),r"C:\owned\source.json".into()]).unwrap(),Some(PathBuf::from(r"C:\owned\source.json")));assert!(record_arg(&["--search-source-record".into(),"relative.json".into()]).is_err());assert!(record_arg(&["--search-source-record=x".into()]).is_err());}
 #[test]fn normal_empty_source_mode_never_selects_old_index(){assert!(external_mode(&["--installed".into()]));assert!(!external_mode(&["--experimental-compact-create".into()]));}
 #[test]fn pointer_has_no_executable_or_fallback(){let good=serde_json::json!({"schema":1,"record_path":"C:\\owned\\source.json"});assert!(serde_json::from_value::<Selection>(good.clone()).is_ok());let mut bad=good;bad["command"]=serde_json::json!("unsafe");assert!(serde_json::from_value::<Selection>(bad).is_err());}
}

fn is_commit(path:&Path)->bool{path.file_name().and_then(|n|n.to_str())==Some("current.source.json")}
/// Trusted host pins the selected immutable record and snapshot until actual close.
/// The stable discovery pointer can advance without changing this session's tuple.
fn selected_commit_record(authority:&Path,expected:&source_record::SourceRecord,h:&serde_json::Value)->Result<source_record::SourceRecord,String>{
 if h["source_authority_path"].as_str().map(Path::new)!=Some(authority)||!h["source_authority_sha256"].as_str().is_some_and(|s|s.len()==64&&s.bytes().all(|b|b.is_ascii_hexdigit()))||h["verified_previous_fallback"].as_bool().is_none(){return Err("稳定来源选择凭据无效".into())}
 let generation=h["generation"].as_str().filter(|s|s.len()==32&&s.bytes().all(|b|b.is_ascii_hexdigit())).ok_or("选定代无效")?;
 let path=authority.parent().ok_or("稳定来源目录无效")?.join(format!("{generation}.idx.source.json"));
 if h["source_record_path"].as_str().map(Path::new)!=Some(path.as_path()){return Err("选定代不属于此来源目录".into())}
 let selected=source_record::SourceRecord::load(&path).map_err(|_|"选定代记录不可读取")?;
 if selected.source_id!=expected.source_id||selected.identity!=expected.identity||selected.current.generation!=generation||h["snapshot_sha256"].as_str().map(str::to_ascii_uppercase)!=Some(selected.current.snapshot_sha256.to_ascii_uppercase())||selected.current.snapshot_path!=authority.parent().unwrap().join(format!("{generation}.idx")){return Err("选定代来源身份不匹配".into())}
 // Existing common admission checks exact selected SHA/root/PID/endpoint.
 Ok(selected)
}

#[path="verified_source_seed.rs"]mod verified_seed;
pub(crate) use verified_seed::VerifiedSeed;
#[path="snapshot_statistics.rs"]mod snapshot_statistics;
pub(crate) use snapshot_statistics::{VerifiedSummary,verified_summary_for,allow_snapshot_counts_for_verified_source,revoke_snapshot_counts_for_verified_source};
pub(crate) fn active_verified_v1_seed()->Option<VerifiedSeed>{verified_seed::current().filter(|v|validate_verified_seed(v).is_ok())}
pub(crate) fn active_verified_v1_root()->Option<PathBuf>{
    if crate::search_process::manager() { return crate::search_process_index::observe(|view| view.drives.iter().find(|(_, drive)| drive.static_source).map(|(path, _)| path.clone())); }
active_verified_v1_seed().map(|v|v.root())}
pub(crate) fn active_source_seed()->Option<(PathBuf,String)>{active_verified_v1_seed().map(|v|(v.authority_path,v.record.source_id))}
pub(crate) fn validate_verified_seed(v:&VerifiedSeed)->Result<(),String>{let root=fm_platform_windows::locate(&v.root()).map_err(|_|"Source root unavailable")?;if root.id.volume!=v.record.identity.volume_serial as u64||u128::from(root.id.object)!=v.record.identity.root_file_id{verified_seed::revoke(v.token());return Err("Static source root changed".into())}if !fm_application::lertaro_query::source_ready_for(&root){return Err("Source has not been admitted for queries".into())}verified_seed::validate(v)}
// No generation in this *preference* key: checkpoint rotation on the same verified source is legitimate.
// The ordinary owner separately validates the full, current, revocable generation ticket at submission and again in FIFO.
pub(crate) fn live_remember_key(t:&VerifiedSeed)->Option<(u8,String)>{
 let i=&t.record.identity;remember_identity_parts(&i.root_path,&t.record.source_id,&i.volume_guid,i.volume_serial,i.root_file_id)
}
pub(crate) fn remember_identity_parts(root:&Path,source:&str,guid:&str,serial:u32,object:u128)->Option<(u8,String)>{
 use sha2::{Digest,Sha256};let r=root.to_str()?.as_bytes();let volume=guid.strip_prefix(r"\\?\Volume{")?.strip_suffix("}\\")?;
 if r.len()!=3||!r[0].is_ascii_alphabetic()||r[1..]!=[b':',b'\\']||object==0||source.len()!=32||!source.bytes().all(|b|b.is_ascii_hexdigit())
 ||volume.len()!=36||!volume.bytes().enumerate().all(|(i,c)|if [8,13,18,23].contains(&i){c==b'-'}else{c.is_ascii_hexdigit()}){return None}
 let letter=r[0].to_ascii_uppercase();let mut h=Sha256::new();h.update(b"filesmate-live-intent-v1:");
 h.update([letter]);h.update(source.to_ascii_lowercase().as_bytes());h.update(guid.to_ascii_lowercase().as_bytes());h.update(serial.to_le_bytes());h.update(object.to_le_bytes());
 Some((letter,format!("{:x}",h.finalize())))
}
pub(crate) fn active_verified_v1_seed_for(root:&Path)->Option<VerifiedSeed>{verified_seed::current_for(root).filter(|v|validate_verified_seed(v).is_ok())}

/// Reuse the verified snapshot's volume if the configured destination is offline.
pub(crate) fn resume_output_volume(root: &Path) -> Option<PathBuf> {
    use std::path::{Component, Prefix};
    let seed = verified_seed::current_for(root)?;
    match seed.record_path.components().next()? {
        Component::Prefix(part) => match part.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) =>
                Some(PathBuf::from(format!("{}:\\", letter.to_ascii_uppercase() as char))),
            _ => None,
        },
        _ => None,
    }
}

/// Only a still-serving snapshot of the same drive and source qualifies for a remembered resume.
pub(crate) fn remembered_resume_targets(
    intents: &fm_settings::search_preferences::LiveResumeIntents,
) -> Vec<(PathBuf, String)> {
    verified_seed::known_roots().into_iter().filter_map(|root| {
        let seed = verified_seed::current_for(&root)?;
        let (letter, key) = live_remember_key(&seed)?;
        (intents.contains(letter, &key) && serving_static_for(&root)).then_some((root, key))
    }).collect()
}

fn resume_destination(
    preferred: Option<&Path>, snapshot_volume: Option<PathBuf>, available: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    preferred.filter(|path| available(path)).map(Path::to_path_buf)
        .or_else(|| snapshot_volume.filter(|path| available(path)))
}

pub(crate) fn resume_output_parent(root: &Path, preferred: Option<&Path>) -> Option<PathBuf> {
    if crate::search_process::manager() { return crate::search_process_index::drive(root).static_source.then(|| preferred.map(Path::to_path_buf)).flatten(); }

    resume_destination(preferred, resume_output_volume(root), |path| {
        path.is_dir() && crate::lertaro_live_ui::output_preference::check(path).is_ok()
    })
}

/// Resume only profiles whose previous live intent and Windows approval are still valid.
pub(crate) fn queue_authorized_resume(
    intents: fm_settings::search_preferences::LiveResumeIntents,
) {
    if !enabled() { return; }
    let _ = std::thread::Builder::new().name("fm-resume-index".into()).spawn(move || {
        use crate::lertaro_approved_launcher::{ApprovalBatch, already_elevated, index_access};
        let elevated = already_elevated();
        let approved = index_access::check();
        if !approved && index_access::refresh_previous_approval(intents.clone()) { return; }
        if !elevated && !approved { return; }
        let protection = crate::lertaro_live_setup::SnapshotProtection::default();
        let selected = crate::lertaro_live_ui::output_preference::saved();
        let targets: Vec<_> = remembered_resume_targets(&intents).into_iter().filter_map(|(root, identity)| {
            let parent = resume_output_parent(&root, selected.as_deref());
            if parent.is_none() {
                crate::diagnostics::append(crate::diagnostics::Log::Index,
                    &format!("{} 已保存快照的输出位置不可用", root.display()));
            }
            parent.map(|parent| (root, identity, parent))
        }).collect();
        if targets.is_empty() { return; }
        let batch = if approved {
            match ApprovalBatch::for_automatic(targets.iter().map(|(root, _, _)| root.as_path())) {
                Ok(Some(batch)) => Some(batch),
                _ => return,
            }
        } else { None };
        for (root, identity, parent) in targets {
            let result = crate::lertaro_live_setup::enqueue_batch_at(
                root.clone(), protection, Some(parent), true, Some(identity), batch.clone(),
            );
            if let Err(error) = result {
                crate::diagnostics::append(crate::diagnostics::Log::Index, &format!("{} {error}", root.display()));
            }
        }
    });
}

#[cfg(test)]
mod resume_destination_tests {
    use super::resume_destination;
    use std::path::{Path, PathBuf};

    #[test]
    fn picks_online_original_or_verified_snapshot_volume() {
        let chosen = Path::new(r"E:\Saved");
        let verified = PathBuf::from(r"C:\");
        assert_eq!(resume_destination(Some(chosen), Some(verified.clone()), |_| true), Some(chosen.into()));
        assert_eq!(resume_destination(Some(chosen), Some(verified.clone()), |path| path != chosen), Some(verified));
        assert_eq!(resume_destination(Some(chosen), None, |_| false), None);
    }
}

pub(crate) fn active_source_seed_for(root:&Path)->Option<(PathBuf,String)>{active_verified_v1_seed_for(root).map(|v|(v.authority_path,v.record.source_id))}
#[derive(Clone,Debug,PartialEq,Eq,serde::Serialize,serde::Deserialize)]#[serde(deny_unknown_fields)]struct PendingSource{schema:u32,source_id:String,generation:String,output_path:PathBuf,record_path:PathBuf}
fn pending_path()->Result<PathBuf,String>{Ok(SELECTION_STORE.get().ok_or("来源选择存储尚未初始化")?.with_file_name("search-source-pending.json"))}
fn candidate(source_id:&str,generation:&str,output:&Path,record:&Path)->Result<PendingSource,String>{if source_id.len()!=32||generation.len()!=32||!source_id.bytes().all(|b|b.is_ascii_hexdigit())||!generation.bytes().all(|b|b.is_ascii_hexdigit())||!output.is_absolute()||output.components().any(|c|matches!(c,std::path::Component::ParentDir))||(record!=output.join(format!("{generation}.idx.source.json"))&&record!=output.join("current.source.json")){return Err("后台发布路径与本次已授权输出不一致，未保存".into())}Ok(PendingSource{schema:1,source_id:source_id.into(),generation:generation.into(),output_path:output.into(),record_path:record.into()})}
fn small_temp(path:&Path,bytes:&[u8])->Result<PathBuf,String>{use std::io::Write;if bytes.len()>4096{return Err("来源指针过大".into())}let stamp=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|_|"时间不可用")?.as_nanos();let temp=path.with_extension(format!("{}.{stamp}.pending",std::process::id()));let mut f=std::fs::OpenOptions::new().write(true).create_new(true).open(&temp).map_err(|_|"来源指针暂存失败")?;f.write_all(bytes).and_then(|_|f.sync_all()).map_err(|_|"来源指针写入失败")?;drop(f);Ok(temp)}
pub(super) fn write_small(path:&Path,bytes:&[u8])->Result<(),String>{let temp=small_temp(path,bytes)?;std::fs::rename(temp,path).map_err(|_|"来源指针尚未提交".into())}

pub(super) fn read_small_record(path: &Path) -> Result<Option<Vec<u8>>, String> {
    use std::io::Read;
    let file = match source_record::input_paths::open_record(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    let mut bytes = Vec::new();
    file.take(4097).read_to_end(&mut bytes).map_err(|error| error.to_string())?;
    if bytes.len() > 4096 { return Err("Index settings record exceeds the size limit".into()); }
    Ok(Some(bytes))
}
/// Only an authenticated, exact-incarnation Status may call this. A candidate is
/// not Ready and does not replace the last verified selection.
pub(crate) fn stage_live_publication(source_id:&str,generation:&str,output:&Path,record:&Path)->Result<(),String>{let p=candidate(source_id,generation,output,record)?;let bytes=serde_json::to_vec(&p).map_err(|_|"候选来源指针无效")?;let path=pending_path()?;let temp=small_temp(&path,&bytes)?;crate::lertaro_live_ui::commit_source_choice(||std::fs::rename(temp,path).map_err(|_|"候选恢复指针尚未提交".into()))}
fn load_pending()->Result<Option<PendingSource>,String>{use std::io::Read;let path=pending_path()?;let f=match source_record::input_paths::open_record(&path){Ok(f)=>f,Err(e)if e.kind()==std::io::ErrorKind::NotFound=>return Ok(None),Err(_)=>return Err("待验证来源指针不可读；上一选择保留，未自动重建".into())};let mut b=Vec::new();f.take(4097).read_to_end(&mut b).map_err(|_|"待验证来源指针读取失败")?;if b.len()>4096{return Err("待验证来源指针过大".into())}let p:PendingSource=serde_json::from_slice(&b).map_err(|_|"待验证来源指针无效")?;if p.schema!=1||candidate(&p.source_id,&p.generation,&p.output_path,&p.record_path)?!=p{return Err("待验证来源指针身份无效".into())}Ok(Some(p))}
fn promote_pending(p:&PendingSource)->Result<(),String>{if load_pending()?.as_ref()!=Some(p){return Err("待验证指针已变化，未覆盖".into())}let store=SELECTION_STORE.get().ok_or("选择存储不可用")?;if let Some(previous)=load_selection(store)?{let bytes=serde_json::to_vec(&Selection{schema:1,record_path:previous}).map_err(|_|"旧选择备份失败")?;write_small(&store.with_file_name("search-source-previous.json"),&bytes)?;}
 // Caller has already completed the existing normal host SHA/header/identity and
 // ready handshake. Presence/schema alone never reaches this promotion function.
 save_selection(p.record_path.clone())?;let pending=pending_path()?;let accepted=pending.with_file_name(format!("search-source-accepted-{}.json",p.generation));std::fs::rename(pending,accepted).map_err(|_|"选择已保存，待验证记录归档未完成")?;Ok(())}
#[cfg(test)]mod pending_tests{use super::*;
 #[test]fn pending_path_must_be_exact_authorized_output_and_generation(){let output=Path::new(r"C:\owned\new-source");let generation="11111111111111111111111111111111";let source="22222222222222222222222222222222";let p=output.join(format!("{generation}.idx.source.json"));assert!(candidate(source,generation,output,&p).is_ok());assert!(candidate(source,generation,output,Path::new(r"C:\other\source.json")).is_err());assert!(candidate(source,"../bad",output,&p).is_err());}
 #[test]fn pending_record_never_contains_executable_or_authority_options(){let bad=serde_json::json!({"schema":1,"source_id":"a","generation":"b","output_path":"C:\\owned","record_path":"C:\\owned\\x","command":"run"});assert!(serde_json::from_value::<PendingSource>(bad).is_err());}
}

#[cfg(test)]mod pending_cold_tests{use super::*;
 fn run(bad_sha:bool){let base=PathBuf::from(std::env::var_os("FM_LERTARO_PENDING_TEST_ROOT").expect("new owned pending fixture"));let allowed=Path::new(r"C:\FilesMate-QA\development\Lertaro-upstream-feasibility");assert!(base.starts_with(allowed)&&base.is_dir());let original=PathBuf::from(std::env::var_os("FM_LERTARO_SOURCE_RECORD").expect("existing explicitly authorized source record fixture"));assert!(original.starts_with(allowed));let original_bytes=std::fs::read(&original).unwrap();assert!(original_bytes.len()<=16384);let mut record:source_record::SourceRecord=serde_json::from_slice(&original_bytes).unwrap();record.validate().unwrap();for n in ["profile","data","published"]{std::fs::create_dir(base.join(n)).unwrap();}let output=base.join("published");let path=output.join(format!("{}.idx.source.json",record.current.generation));if bad_sha{record.current.snapshot_sha256="0".repeat(64);}std::fs::write(&path,serde_json::to_vec(&record).unwrap()).unwrap();
 let selected=base.join("profile/search-source-selection.json");let old=serde_json::to_vec(&Selection{schema:1,record_path:original.clone()}).unwrap();std::fs::write(&selected,&old).unwrap();let pending=candidate(&record.source_id,&record.current.generation,&output,&path).unwrap();let pending_file=base.join("profile/search-source-pending.json");std::fs::write(&pending_file,serde_json::to_vec(&pending).unwrap()).unwrap();
 let plan=fm_settings::profile_paths::resolve(&std::env::current_exe().unwrap(),&fm_settings::profile_paths::Request{mode:fm_settings::profile_paths::RequestedMode::Auto,data_override:Some(base.join("data")),settings_override:Some(base.join("profile")),local_app_data:None}).unwrap();let stderr_path=base.join("source-stderr.json");sidecar::TEST_STDERR.set(stderr_path.clone()).expect("separate test process");let mut guard=start(&[],&plan).unwrap();
 if bad_sha{assert!(!fm_application::lertaro_query::source_ready());assert_eq!(std::fs::read(&selected).unwrap(),old);assert!(pending_file.exists());let g=guard.as_mut().expect("bad SHA test must actually spawn the trusted host");assert!(matches!(g.child.stop_for(Duration::from_secs(10)),Ok(sidecar::State::Closed(Some(1)))));let stderr=std::fs::read(&stderr_path).unwrap();assert!(stderr.len()<=8192,"bounded fixed-code evidence");let evidence:serde_json::Value=serde_json::from_slice(&stderr).expect("host fixed error JSON");assert_eq!(evidence["error"].as_str(),Some("snapshot_hash"));assert_eq!(evidence["type"].as_str(),Some("InvalidDataException"));}
 else{assert!(fm_application::lertaro_query::source_ready(),"pending source did not pass full ordinary restore");let selected_value:Selection=serde_json::from_slice(&std::fs::read(&selected).unwrap()).unwrap();assert_eq!(selected_value.record_path,path);let previous:Selection=serde_json::from_slice(&std::fs::read(base.join("profile/search-source-previous.json")).unwrap()).unwrap();assert_eq!(previous.record_path,original);assert!(!pending_file.exists());assert!(base.join("profile").join(format!("search-source-accepted-{}.json",record.current.generation)).is_file());let ticket=active_verified_v1_seed().expect("successful pending promotion must retain verified eligibility");validate_verified_seed(&ticket).unwrap();assert_eq!(ticket.record.source_id,record.source_id);assert_eq!(ticket.record.current.generation,record.current.generation);
 // An explicit settings selection still revokes eligibility without closing the query.
 save_selection(path.clone()).unwrap();assert!(active_verified_v1_seed().is_none());assert!(validate_verified_seed(&ticket).is_err());assert!(fm_application::lertaro_query::source_ready());
 guard.as_mut().unwrap().shutdown().unwrap();}
 assert_eq!(std::fs::read(original).unwrap(),original_bytes);assert!(!base.join("data/compact-product-v1").exists());
 }
 #[test]#[ignore="separate process; explicit new QA root and existing authorized record; ordinary snapshot host only"]fn valid_pending_promotes_only_after_full_host_restore(){run(false)}
 #[test]#[ignore="separate process; own copied record wrong SHA; preserve old pointer and snapshot"]fn invalid_pending_sha_keeps_previous_choice_without_fallback(){run(true)}
}

#[cfg(test)]impl Guard{pub(crate) fn test_source_pid(&self)->u32{self.child.pid()}}

#[cfg(test)]mod stable_selection_tests{use super::*;
 fn fixture()->(PathBuf,source_record::SourceRecord,serde_json::Value){
 let root=std::env::temp_dir().join(format!("FilesMate-StableReceipt-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));std::fs::create_dir(&root).unwrap();
 let generation="2".repeat(32);let record=source_record::SourceRecord{schema:1,source_id:"1".repeat(32),identity:source_record::SourceIdentity{root_path:PathBuf::from(r"C:\"),volume_guid:r"\\?\Volume{01234567-89ab-cdef-0123-456789abcdef}\".into(),volume_serial:9,root_file_id:5},current:source_record::SnapshotGeneration{generation:generation.clone(),snapshot_path:root.join(format!("{generation}.idx")),snapshot_sha256:"a".repeat(64),journal_id:7,applied_usn:100},previous:None};
 let selected=root.join(format!("{generation}.idx.source.json"));std::fs::write(&selected,serde_json::to_vec(&record).unwrap()).unwrap();
 let authority=root.join("current.source.json");let hello=serde_json::json!({"source_authority_path":authority,"source_authority_sha256":"b".repeat(64),"source_record_path":selected,"generation":generation,"snapshot_sha256":"a".repeat(64),"verified_previous_fallback":false});(authority,record,hello)
 }
 #[test]fn stable_advance_keeps_source_identity_but_selects_exact_pinned_generation(){let(a,mut expected,h)=fixture();expected.current.generation="3".repeat(32);expected.current.snapshot_sha256="c".repeat(64);let chosen=selected_commit_record(&a,&expected,&h).unwrap();assert_eq!(chosen.current.generation,"2".repeat(32));assert_eq!(chosen.current.snapshot_sha256,"a".repeat(64));}
 #[test]fn verified_previous_is_explicit_and_does_not_relax_selected_hash(){let(a,r,mut h)=fixture();h["verified_previous_fallback"]=true.into();assert!(selected_commit_record(&a,&r,&h).is_ok());h["snapshot_sha256"]="c".repeat(64).into();assert!(selected_commit_record(&a,&r,&h).is_err());}
 #[test]fn stable_receipt_cannot_change_source_scope_or_selected_path(){let(a,mut r,mut h)=fixture();r.identity.root_file_id+=1;assert!(selected_commit_record(&a,&r,&h).is_err());r.identity.root_file_id-=1;h["source_record_path"]=serde_json::json!(a.parent().unwrap().join("unrelated.source.json"));assert!(selected_commit_record(&a,&r,&h).is_err());}
 #[test]fn stable_pending_only_accepts_exact_authorized_directory(){let output=Path::new(r"C:\owned\source");let source="1".repeat(32);let generation="2".repeat(32);assert!(candidate(&source,&generation,output,&output.join("current.source.json")).is_ok());assert!(candidate(&source,&generation,output,Path::new(r"C:\other\current.source.json")).is_err());}
}

pub(crate) fn compound_selection_path()->Result<PathBuf,String>{Ok(SELECTION_STORE.get().ok_or("来源选择存储尚未初始化")?.with_file_name("search-source-compound.json"))}

// Durable choices are data, never serialized runtime authority. Every restart repeats host verification.
#[derive(Clone,PartialEq,serde::Serialize,serde::Deserialize)]#[serde(deny_unknown_fields)]struct ScopedChoice{#[serde(default,skip_serializing_if="Option::is_none")]rebuilt_output:Option<String>,schema:u32,source_id:String,identity:source_record::SourceIdentity,record_path:PathBuf}
fn valid_source_id(id:&str)->bool{id.len()==32&&id.bytes().all(|b|b.is_ascii_hexdigit())}
fn scoped_choice_path(source:&str,pending:bool)->Result<PathBuf,String>{if !valid_source_id(source){return Err("Invalid source identity".into())}Ok(SELECTION_STORE.get().ok_or("Selection store unavailable")?.with_file_name(format!("search-drive-{}-{}.json",source.to_ascii_lowercase(),if pending{"pending"}else{"selected"})))}
fn read_scoped(path:&Path,source:&str)->Result<ScopedChoice,String>{use std::io::Read;let mut bytes=Vec::new();source_record::input_paths::open_record(path).map_err(|_|"Source choice unavailable")?.take(4097).read_to_end(&mut bytes).map_err(|_|"Source choice read failed")?;if bytes.len()>4096{return Err("Source choice too large".into())}let c:ScopedChoice=serde_json::from_slice(&bytes).map_err(|_|"Source choice malformed")?;if c.schema!=1||c.source_id!=source||!c.record_path.is_absolute()||c.record_path.components().any(|p|matches!(p,std::path::Component::ParentDir)){return Err("Source choice identity invalid".into())}Ok(c)}
fn scoped_choices()->Vec<Result<(PathBuf,bool,ScopedChoice),String>>{let Some(dir)=SELECTION_STORE.get().and_then(|p|p.parent())else{return Vec::new()};let mut sources=std::collections::BTreeSet::new();let entries=match std::fs::read_dir(dir){Ok(e)=>e,Err(_)=>return vec![Err("Source directory unavailable".into())]};for entry in entries.flatten(){let name=entry.file_name();let Some(name)=name.to_str()else{continue};let Some(tail)=name.strip_prefix("search-drive-")else{continue};let Some(id)=tail.strip_suffix("-pending.json").or_else(||tail.strip_suffix("-selected.json"))else{continue};if valid_source_id(id){sources.insert(id.to_string());}}if sources.len()>32{return vec![Err("Too many source choices; no additional sources started".into())]}let choices:Vec<_>=sources.into_iter().map(|id|{let p=scoped_choice_path(&id,true)?;let pending=p.try_exists().map_err(|_|"Pending source unreadable")?;let path=if pending{p}else{scoped_choice_path(&id,false)?};let c=read_scoped(&path,&id)?;Ok((path,pending,c))}).collect();let mut roots=std::collections::HashMap::<String,usize>::new();for (_,_,c) in choices.iter().filter_map(|c|c.as_ref().ok()){*roots.entry(c.identity.root_path.to_string_lossy().to_ascii_lowercase()).or_default()+=1;}choices.into_iter().map(|c|match c{Ok((p,b,c)) if roots.get(&c.identity.root_path.to_string_lossy().to_ascii_lowercase()).copied().unwrap_or(0)>1=>Err("Conflicting saved identities for the same drive; no source chosen".into()),other=>other}).collect()}
pub(crate) fn stage_live_publication_for(root:&fm_contracts::LocatedFile,source_id:&str,generation:&str,output:&Path,record:&Path,explicit_rebuild:bool,allow_aggregate:bool)->Result<(),String>{
 let _candidate=candidate(source_id,generation,output,record)?;
 let r=source_record::SourceRecord::load(record).map_err(|_|"Published source unreadable")?;
 if r.source_id!=source_id||r.current.generation!=generation||r.identity.root_path!=root.path||r.identity.volume_serial as u64!=root.id.volume||r.identity.root_file_id!=u128::from(root.id.object){return Err("Published source does not match captured drive".into())}
 let rebuilt_output=if explicit_rebuild{Some(output.file_name().and_then(|s|s.to_str()).filter(|s|valid_source_id(s)).ok_or("New baseline output identity invalid")?.to_owned())}else{None};
 let c=ScopedChoice{rebuilt_output,schema:1,source_id:source_id.into(),identity:r.identity.clone(),record_path:record.into()};
 let selected = scoped_choice_path(source_id, false)?;
 if is_commit(record) && read_scoped(&selected, source_id).is_ok_and(|existing| existing == c) {
     return crate::lertaro_live_ui::commit_source_choice_for(source_id, || {
         snapshot_statistics::remember_live_scope(&r, allow_aggregate)
     });
 }
 let path=scoped_choice_path(source_id,true)?;let bytes=serde_json::to_vec(&c).map_err(|_|"Source choice encoding failed")?;let temp=small_temp(&path,&bytes)?;crate::lertaro_live_ui::commit_source_choice_for(source_id,||{
 std::fs::rename(temp,path).map_err(|_|"Source choice commit failed".to_string())?;
 snapshot_statistics::remember_live_scope(&r,allow_aggregate)?; Ok(())
 })
}
fn promote_verified_scoped_choice(pending: &Path, selected: &Path, choice: &ScopedChoice) -> Result<(), String> {
    if read_scoped(pending, &choice.source_id)? != *choice {
        return Err("待接管索引已更换，保留当前选择".into());
    }
    if choice.rebuilt_output.is_some() {
        preserve_prior_choice(selected, choice)?;
    }
    let bytes = serde_json::to_vec(choice).map_err(|_| "索引选择无法保存")?;
    write_small(selected, &bytes)?;
    let accepted = pending.with_extension(format!("{}.accepted", std::process::id()));
    if let Err(error) = std::fs::rename(pending, accepted) {
        crate::record(serde_json::json!({"event":"index_choice_archive_deferred","error":error.to_string()}));
    }
    Ok(())
}

/// The exact live query peer is already serving this rebuilt generation.
/// Persist the new choice now. A cold start still verifies its snapshot before serving it.
pub(crate) fn select_serving_rebuild(
    root: &fm_contracts::LocatedFile, source: &str, generation: &str, output: &Path, record: &Path,
) -> Result<(), String> {
    candidate(source, generation, output, record)?;
    let pending = scoped_choice_path(source, true)?;
    let selected = scoped_choice_path(source, false)?;
    let choice = read_scoped(&pending, source)?;
    let (_record_pin, head) = source_record::SourceRecord::load_pinned(record)
        .map_err(|_| "无法验证本次重建快照")?;
    let output_id = output.file_name().and_then(|name| name.to_str()).filter(|id| valid_source_id(id));
    if output_id.is_none() || output_id != choice.rebuilt_output.as_deref() ||
        choice.record_path != record || head.source_id != source ||
        head.identity != choice.identity || head.current.generation != generation ||
        head.identity.root_path != root.path || head.identity.volume_serial as u64 != root.id.volume ||
        head.identity.root_file_id != u128::from(root.id.object)
    {
        return Err("本次实时索引与待接管快照不匹配".into());
    }
    head.check_snapshot_present().map_err(|_| "本次重建的快照不可用")?;
    crate::lertaro_live_ui::commit_source_choice_for(source, || {
        promote_verified_scoped_choice(&pending, &selected, &choice)
    })
}

/// Preserve the original tiny authority record before promotion. Previous index files are never moved.
fn preserve_prior_choice(selected:&Path,new:&ScopedChoice)->Result<(),String>{
 if !selected.try_exists().map_err(|_|"无法核查原索引选择")?{return Ok(())}
 let old=read_scoped(selected,&new.source_id)?;if old.identity!=new.identity{return Err("原索引身份不同，未覆盖".into())}if old.record_path==new.record_path{return Ok(())}
 let bytes=serde_json::to_vec(&old).map_err(|_|"原选择无法保存")?;use sha2::{Digest,Sha256};let key=format!("{:x}",Sha256::digest(&bytes));let backup=selected.with_file_name(format!("search-drive-{}-before-rebuild-{key}.json",new.source_id));
 if backup.try_exists().map_err(|_|"原索引归档不可读")?{let existing=read_scoped(&backup,&new.source_id)?;if serde_json::to_vec(&existing).ok().as_ref()!=Some(&bytes){return Err("原索引选择归档内容不符".into())}return Ok(())}write_small(&backup,&bytes)
}
/// The fresh V1 choice and its compound lineage are selected in a single atomic choice write.
pub(crate) fn fresh_compound_for_seed(seed:&VerifiedSeed)->Result<Option<PathBuf>,String>{
 fresh_compound_lookup(&seed.record.source_id,&seed.record.identity,&seed.record_path)
}
fn fresh_compound_lookup(id:&str,identity:&source_record::SourceIdentity,seed_path:&Path)->Result<Option<PathBuf>,String>{for pending in [true,false]{
 let path=scoped_choice_path(id,pending)?;if !path.try_exists().map_err(|_|"无法核查基线来源")?{continue}
 let c=read_scoped(&path,id)?;if &c.identity!=identity||c.record_path.parent()!=seed_path.parent(){continue}
 let Some(output)=c.rebuilt_output else{return Ok(None)};
 if !valid_source_id(&output)||seed_path.parent().and_then(|x|x.file_name()).and_then(|x|x.to_str())!=Some(output.as_str()){return Err("新基线身份不符，未使用旧指针".into())}
 return Ok(Some(path.with_file_name(format!("search-rebuild-compound-{id}-{output}.json"))));
 }Ok(None)
}
// Legacy lookup base only. compound_source_selection scopes ALL write destinations by verified source ID.
pub(crate) fn compound_selection_path_for(root:&Path)->Result<PathBuf,String>{let value=root.as_os_str().to_string_lossy();if value.len()!=3||!value.as_bytes()[0].is_ascii_alphabetic()||&value[1..]!=":\\"{return Err("Whole-volume source required".into())}compound_selection_path()}
#[cfg(test)]mod multi_choice_tests{use super::*;
 #[test]fn source_ids_cannot_escape_store(){assert!(valid_source_id(&"a".repeat(32)));for s in ["../x","C:\\","", "123"]{assert!(!valid_source_id(s));}}
 #[test]fn scoped_choice_rejects_unknown_authority_fields(){let mut v=serde_json::json!({"schema":1,"source_id":"a".repeat(32),"identity":serde_json::from_str::<source_record::SourceRecord>(include_str!("fixtures/v1.json")).unwrap().identity,"record_path":r"C:\owned\source.json"});v["command"]="run".into();assert!(serde_json::from_value::<ScopedChoice>(v).is_err());}
}

fn single_choice_overridden(choices:&[Result<(PathBuf,bool,ScopedChoice),String>])->bool{let legacy=load_pending().ok().flatten().map(|p|p.record_path).or_else(||SELECTION_STORE.get().and_then(|p|load_selection(p).ok().flatten()));let Some(record)=legacy.and_then(|p|source_record::SourceRecord::load(&p).ok())else{return false};let Some(dir)=SELECTION_STORE.get().and_then(|p|p.parent())else{return false};single_source_overridden(dir,&record,choices)}
fn single_source_overridden(dir:&Path,record:&source_record::SourceRecord,choices:&[Result<(PathBuf,bool,ScopedChoice),String>])->bool{
 for suffix in ["pending","selected"]{let p=dir.join(format!("search-drive-{}-{suffix}.json",record.source_id.to_ascii_lowercase()));if p.try_exists().unwrap_or(true){return true}}
 if choices.iter().filter_map(|c|c.as_ref().ok()).any(|(_,_,c)|c.source_id==record.source_id||c.identity.root_path.to_string_lossy().eq_ignore_ascii_case(&record.identity.root_path.to_string_lossy())){return true}
 // Preserve root-conflict evidence even when scoped_choices rejected both identities.
 let Ok(entries)=std::fs::read_dir(dir)else{return true};for entry in entries.flatten(){let name=entry.file_name();let Some(name)=name.to_str()else{continue};let Some(tail)=name.strip_prefix("search-drive-")else{continue};let Some(id)=tail.strip_suffix("-pending.json").or_else(||tail.strip_suffix("-selected.json"))else{continue};if valid_source_id(id){if let Ok(c)=read_scoped(&entry.path(),id){if c.identity.root_path.to_string_lossy().eq_ignore_ascii_case(&record.identity.root_path.to_string_lossy()){return true}}}}false
}
#[cfg(test)]mod legacy_isolation_tests{use super::*;
 #[test]fn corrupt_unrelated_source_does_not_hide_legacy_but_own_corruption_blocks_rollback(){let dir=std::env::temp_dir().join(format!("fm-legacy-isolation-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));std::fs::create_dir(&dir).unwrap();let r:source_record::SourceRecord=serde_json::from_slice(include_bytes!("fixtures/v1.json")).unwrap();let foreign=if r.source_id=="f".repeat(32){"e".repeat(32)}else{"f".repeat(32)};std::fs::write(dir.join(format!("search-drive-{foreign}-pending.json")),b"bad").unwrap();assert!(!single_source_overridden(&dir,&r,&[Err("unrelated unavailable".into())]));std::fs::write(dir.join(format!("search-drive-{}-pending.json",r.source_id)),b"bad").unwrap();assert!(single_source_overridden(&dir,&r,&[]));}
}

#[cfg(test)]mod replacement_choice_tests{use super::*;
 #[test]fn explicit_rebuild_lineage_survives_promotion_and_original_choice_is_archived(){
 let dir=std::env::temp_dir().join(format!("fm-fresh-choice-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));std::fs::create_dir(&dir).unwrap();SELECTION_STORE.set(dir.join("settings.json")).unwrap();
 let seed:source_record::SourceRecord=serde_json::from_slice(include_bytes!("fixtures/v1.json")).unwrap();let id=&seed.source_id;
 let old=ScopedChoice{schema:1,source_id:id.clone(),identity:seed.identity.clone(),record_path:dir.join("earlier/current.source.json"),rebuilt_output:None};let leaf="3".repeat(32);let new=ScopedChoice{record_path:dir.join(&leaf).join("current.source.json"),rebuilt_output:Some(leaf.clone()),..old.clone()};
 let old_b=serde_json::to_vec(&old).unwrap();let sc=scoped_choice_path(id,false).unwrap();let pen=scoped_choice_path(id,true).unwrap();write_small(&sc,&old_b).unwrap();assert_eq!(fresh_compound_lookup(id,&old.identity,&old.record_path).unwrap(),None);
 write_small(&pen,&serde_json::to_vec(&new).unwrap()).unwrap();let expected=Some(dir.join(format!("search-rebuild-compound-{id}-{leaf}.json")));assert_eq!(fresh_compound_lookup(id,&new.identity,&new.record_path).unwrap(),expected);assert_eq!(fresh_compound_lookup(id,&old.identity,&old.record_path).unwrap(),None);assert_eq!(scoped_choices().len(),1);
 preserve_prior_choice(&sc,&new).unwrap();preserve_prior_choice(&sc,&new).unwrap();let backups:Vec<_>=std::fs::read_dir(&dir).unwrap().flatten().filter(|x|x.file_name().to_string_lossy().contains("-before-rebuild-")).collect();assert_eq!(backups.len(),1);assert_eq!(std::fs::read(backups[0].path()).unwrap(),old_b);write_small(&sc,&serde_json::to_vec(&new).unwrap()).unwrap();std::fs::rename(&pen,dir.join("accepted")).unwrap();assert_eq!(fresh_compound_lookup(id,&new.identity,&new.record_path).unwrap(),expected);assert_eq!(scoped_choices().len(),1);
 }
}
