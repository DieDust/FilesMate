//! Read-only App Paths discovery. Expansion applies only to REG_EXPAND_SZ.
use super::*;
use super::target_policy::{self,Failure,Target};
use std::{ffi::c_void,ptr};
type HKey=*mut c_void;
#[link(name="advapi32")]unsafe extern "system"{
 fn RegOpenKeyExW(key:HKey,subkey:*const u16,options:u32,access:u32,out:*mut HKey)->i32;
 fn RegCloseKey(key:HKey)->i32;
 fn RegEnumKeyExW(key:HKey,index:u32,name:*mut u16,len:*mut u32,reserved:*mut u32,class:*mut u16,class_len:*mut u32,time:*mut c_void)->i32;
 fn RegQueryValueExW(key:HKey,name:*const u16,reserved:*mut u32,kind:*mut u32,data:*mut u8,bytes:*mut u32)->i32;
}
#[link(name="kernel32")]unsafe extern "system"{fn ExpandEnvironmentStringsW(source:*const u16,dest:*mut u16,size:u32)->u32;}
struct Key(HKey);impl Drop for Key{fn drop(&mut self){unsafe{RegCloseKey(self.0);}}}
fn open(parent:HKey,path:&str,view:u32)->Result<Key,i32>{
 let name:Vec<_>=path.encode_utf16().chain(Some(0)).collect();let mut out=ptr::null_mut();
 let status=unsafe{RegOpenKeyExW(parent,name.as_ptr(),0,0x1|0x8|view,&mut out)};
 if status==0{Ok(Key(out))}else{Err(status)}
}
fn failure(stage:&'static str,kind:&'static str,code:Option<i32>)->Failure{Failure{stage,kind,raw_os_error:code,registry_type:None}}
fn diagnostic(hive:&str,view:u32,key:&str,error:Failure)->String{
 serde_json::json!({"source":"AppPaths","hive":hive,"view":if view==0x100{64}else{32},"key":key,"stage":error.stage,"kind":error.kind,"raw_os_error":error.raw_os_error,"registry_type":error.registry_type}).to_string()
}
fn note(plan:&mut Plan,hive:&str,view:u32,key:&str,error:Failure){if plan.notes.len()<16{plan.notes.push(diagnostic(hive,view,key,error));}}
fn issue(plan:&mut Plan,hive:&str,view:u32,key:&str,error:Failure){if plan.issues.len()<16{plan.issues.push(diagnostic(hive,view,key,error));}}
fn scan_issue(plan:&mut Plan,hive:&str,view:u32,key:&str,error:Failure){plan.scan_incomplete=true;issue(plan,hive,view,key,error);}
pub(super) fn expand(text:&str)->Result<String,Failure>{
 let input:Vec<_>=text.encode_utf16().chain(Some(0)).collect();
 let needed=unsafe{ExpandEnvironmentStringsW(input.as_ptr(),ptr::null_mut(),0)};
 if needed==0{return Err(failure("registry.expand","native_failed",std::io::Error::last_os_error().raw_os_error()))}
 if needed as usize>target_policy::MAX_UNITS+1{return Err(failure("registry.expand","oversized_value",None))}
 let mut output=vec![0u16;needed as usize];
 let written=unsafe{ExpandEnvironmentStringsW(input.as_ptr(),output.as_mut_ptr(),needed)};
 if written==0{return Err(failure("registry.expand","native_failed",std::io::Error::last_os_error().raw_os_error()))}
 if written>needed{return Err(failure("registry.expand","environment_changed_size",None))}
 let payload=output.get(..written as usize).and_then(|v|v.strip_suffix(&[0])).ok_or_else(||failure("registry.expand","invalid_native_output",None))?;
 String::from_utf16(payload).map_err(|_|failure("registry.expand","invalid_utf16",None))
}
#[path = "tool_paths.rs"]
mod tools;
pub use tools::tool_paths;

fn target(key:&Key)->Result<(Target,i32),Failure>{
 let mut data=vec![0u16;target_policy::MAX_UNITS];let mut kind=0;let mut bytes=(data.len()*2)as u32;
 let status=unsafe{RegQueryValueExW(key.0,ptr::null(),ptr::null_mut(),&mut kind,data.as_mut_ptr().cast(),&mut bytes)};
 target_policy::decode(status,kind,bytes,&data,expand).map(|target|(target,status))
}
pub(super) fn append(plan:&mut Plan,cancel:&Cancel,deadline:Instant){
 let mut path_bytes=0usize;
 for (hive,label,source)in[(-2147483647isize,"HKCU",Source::UserAppPaths),(-2147483646isize,"HKLM",Source::MachineAppPaths)]{
  for view in[0x100,0x200]{
   let parent=match open(hive as HKey,r"Software\Microsoft\Windows\CurrentVersion\App Paths",view){
    Ok(key)=>key,Err(code)if matches!(code,2|3)=>{note(plan,label,view,"",failure("registry.open","source_missing",Some(code)));continue},Err(code)=>{scan_issue(plan,label,view,"",failure("registry.open","open_failed",Some(code)));continue}
   };
   for index in 0..=MAX_ENTRIES{
    if cancel.is_cancelled()||Instant::now()>deadline{scan_issue(plan,label,view,"",failure("registry.enumerate",if cancel.is_cancelled(){"cancelled"}else{"timed_out"},None));return}
    let mut name=[0u16;256];let mut len=name.len()as u32;
    let status=unsafe{RegEnumKeyExW(parent.0,index as u32,name.as_mut_ptr(),&mut len,ptr::null_mut(),ptr::null_mut(),ptr::null_mut(),ptr::null_mut())};
    if status==259{break}
    if status!=0{scan_issue(plan,label,view,"",failure("registry.enumerate","enum_failed",Some(status)));break}
    if index==MAX_ENTRIES||len as usize>name.len(){scan_issue(plan,label,view,"",failure("registry.enumerate","entry_budget",None));break}
    let Ok(name)=String::from_utf16(&name[..len as usize])else{issue(plan,label,view,"",failure("registry.enumerate","invalid_utf16",None));continue};
    let key=match open(parent.0,&name,view){Ok(key)=>key,Err(code)if matches!(code,2|3)=>{note(plan,label,view,&name,failure("registry.open_entry","entry_disappeared",Some(code)));continue},Err(code)=>{issue(plan,label,view,&name,failure("registry.open_entry","open_failed",Some(code)));continue}};
    let text=match target(&key){Ok((Target::Path(p),_))=>p,Ok((Target::Missing,status))=>{note(plan,label,view,&name,failure("registry.read","default_missing",Some(status)));continue},Err(e)=>{issue(plan,label,view,&name,e);continue}};
    let path=PathBuf::from(text);
    if !native::local_path(&path)||!path.extension().and_then(|s|s.to_str()).is_some_and(|s|s.eq_ignore_ascii_case("exe")){issue(plan,label,view,&name,failure("registry.validate","not_local_executable",None));continue}
    let mut failed=false;
    for field in["Path","DropTarget","UseUrl"]{
     let special:Vec<_>=field.encode_utf16().chain(Some(0)).collect();let mut kind=0;let mut bytes=0;
     let status=unsafe{RegQueryValueExW(key.0,special.as_ptr(),ptr::null_mut(),&mut kind,ptr::null_mut(),&mut bytes)};
     if status==0||status==234{plan.opaque_paths.insert(path.clone());}
     else if status!=2{issue(plan,label,view,&name,failure("registry.special_metadata","query_failed",Some(status)));failed=true;break}
    }
    if failed{continue}
    path_bytes=path_bytes.saturating_add(path.as_os_str().len()+name.len());
    if plan.direct.len()==MAX_NODES||path_bytes>MAX_SOURCE_BYTES{scan_issue(plan,label,view,&name,failure("registry.collect","source_budget",None));return}
    plan.direct.push((path,source,name));
   }
  }
 }
}

#[cfg(test)]
mod coverage_tests {
 use super::*;
 #[test]fn source_interruption_flag_survives_diagnostic_cap(){let mut plan=Plan::default();plan.issues=vec!["synthetic entry error".into();16];scan_issue(&mut plan,"synthetic",0x100,"",failure("registry.enumerate","enum_failed",Some(5)));assert!(plan.scan_incomplete);assert_eq!(plan.issues.len(),16);}
 #[test]fn visited_entry_failure_does_not_mark_source_frontier_incomplete(){let mut plan=Plan::default();issue(&mut plan,"synthetic",0x100,"synthetic",failure("registry.decode","invalid_quotes",None));assert_eq!(plan.issues.len(),1);assert!(!plan.scan_incomplete);}
}
