//! Exact-byte HKCU adapter. Only the finite values used by toggle_policy are writable.
//! No recursive key deletion; checked writes explicitly do not promise atomic CAS.
use super::toggle_policy::{Backend,Raw,Gate,DIRECTORY,DIRECTORY_OPEN,DIRECTORY_OPEN_COMMAND,FOLDER,RUN,JOURNAL,DEFAULT_VERB};
use std::{ffi::c_void,ptr};
type H=*mut c_void;
const HKCU:H=0x80000001u32 as i32 as isize as H;
const HKCR:H=0x80000000u32 as i32 as isize as H;
const POLICY:&str=r"Software\Microsoft\Windows\CurrentVersion\Policies\Explorer";
#[link(name="advapi32")] unsafe extern "system" {
 fn RegOpenKeyExW(key:H,path:*const u16,options:u32,access:u32,out:*mut H)->i32;
 fn RegCreateKeyExW(key:H,path:*const u16,reserved:u32,class:*mut u16,options:u32,access:u32,security:*const c_void,out:*mut H,disposition:*mut u32)->i32;
 fn RegQueryValueExW(key:H,name:*const u16,reserved:*mut u32,kind:*mut u32,data:*mut u8,bytes:*mut u32)->i32;
 fn RegSetValueExW(key:H,name:*const u16,reserved:u32,kind:u32,data:*const u8,bytes:u32)->i32;
 fn RegDeleteValueW(key:H,name:*const u16)->i32;
 fn RegCloseKey(key:H)->i32;
 fn RegEnumValueW(key:H,index:u32,name:*mut u16,len:*mut u32,reserved:*mut u32,kind:*mut u32,data:*mut u8,bytes:*mut u32)->i32;
 fn RegEnumKeyExW(key:H,index:u32,name:*mut u16,len:*mut u32,reserved:*mut u32,class:*mut u16,classlen:*mut u32,time:*mut c_void)->i32;
}
fn wide(s:&str)->Vec<u16>{s.encode_utf16().chain(Some(0)).collect()}
fn error(c:i32)->String{format!("Windows：{}",std::io::Error::from_raw_os_error(c))}
struct Key(H);impl Drop for Key{fn drop(&mut self){unsafe{RegCloseKey(self.0);}}}
pub(super) struct CurrentUser;
fn writable(key:&str,name:&str)->bool {
 if key==JOURNAL{return matches!(name,"Startup"|"DefaultFolders");}
 if key==RUN{return name=="FilesMate";}
 if key==DIRECTORY_OPEN_COMMAND{return name.is_empty();}
 [DIRECTORY,FOLDER].iter().any(|root|{
  let verb=format!("{root}\\{DEFAULT_VERB}");
  (key==*root&&name.is_empty())||(key==verb&&matches!(name,""|"FilesMate.Owner"))||(key==format!("{verb}\\command")&&name.is_empty())
 })
}
fn contract_key(root:H,path:&str,values:&[&str],children:&[&str])->Result<bool,String>{
 let mut h=ptr::null_mut();let path=wide(path);let code=unsafe{RegOpenKeyExW(root,path.as_ptr(),0,9,&mut h)};
 if code==2{return Ok(true);}if code!=0{return Err(error(code));}let key=Key(h);
 for subkey in [false,true]{
  let mut finished=false;
  for index in 0..32 {
   let mut buffer=[0u16;1024];let mut len=buffer.len() as u32;
   let code=if subkey{unsafe{RegEnumKeyExW(key.0,index,buffer.as_mut_ptr(),&mut len,ptr::null_mut(),ptr::null_mut(),ptr::null_mut(),ptr::null_mut())}}
    else{unsafe{RegEnumValueW(key.0,index,buffer.as_mut_ptr(),&mut len,ptr::null_mut(),ptr::null_mut(),ptr::null_mut(),ptr::null_mut())}};
   if code==259{finished=true;break;}if code!=0{return Err(error(code));}
   if len as usize>buffer.len(){return Err("系统登记名字长度变化".into());}
   let name=String::from_utf16(&buffer[..len as usize]).map_err(|e|e.to_string())?;
   if !(if subkey{children}else{values}).iter().any(|allowed|name.eq_ignore_ascii_case(allowed)){return Ok(false);}
  }
  if !finished{return Ok(false);}
 }
 Ok(true)
}
impl Backend for CurrentUser {
 fn read(&mut self,key:&str,name:&str)->Result<Option<Raw>,String>{
  if !writable(key,name)&&!(key==POLICY&&name=="DisableCurrentUserRun"){return Err("拒绝非有限系统目标".into());}
  let mut h=ptr::null_mut();let path=wide(key);let label=wide(name);
  let code=unsafe{RegOpenKeyExW(HKCU,path.as_ptr(),0,1,&mut h)};
  if code==2{return Ok(None);}if code!=0{return Err(error(code));}let handle=Key(h);
  let(mut kind,mut length)=(0,0);
  let code=unsafe{RegQueryValueExW(handle.0,label.as_ptr(),ptr::null_mut(),&mut kind,ptr::null_mut(),&mut length)};
  if code==2{return Ok(None);}if code!=0{return Err(error(code));}
  let limit=if key==JOURNAL{1048576}else{65536};if length>limit{return Err("系统登记值过大，未更改".into());}
  let expected_kind=kind;let expected_length=length;let mut data=vec![0u8;length as usize];
  let code=unsafe{RegQueryValueExW(handle.0,label.as_ptr(),ptr::null_mut(),&mut kind,data.as_mut_ptr(),&mut length)};
  if code!=0{return Err(error(code));}if kind!=expected_kind||length!=expected_length{return Err("登记值在读取中变化".into());}
  Ok(Some(Raw{kind,bytes:data}))
 }
 fn checked_write(&mut self,key:&str,name:&str,expected:Option<&Raw>,new:Option<&Raw>)->Result<(),String>{
  if !writable(key,name){return Err("拒绝非有限写入目标".into());}
  if self.read(key,name)?.as_ref()!=expected{return Err("登记值已被其他程序修改".into());}
  let mut h=ptr::null_mut();let path=wide(key);let label=wide(name);
  let code=if new.is_some(){unsafe{RegCreateKeyExW(HKCU,path.as_ptr(),0,ptr::null_mut(),0,3,ptr::null(),&mut h,ptr::null_mut())}}
   else{unsafe{RegOpenKeyExW(HKCU,path.as_ptr(),0,3,&mut h)}};
  if code==2&&new.is_none(){return Ok(());}if code!=0{return Err(error(code));}let handle=Key(h);
  // Win32 has no value CAS here. A non-cooperating writer can race the final check.
  if self.read(key,name)?.as_ref()!=expected{return Err("写入前登记已变化".into());}
  let code=if let Some(v)=new{unsafe{RegSetValueExW(handle.0,label.as_ptr(),0,v.kind,v.bytes.as_ptr(),v.bytes.len() as u32)}}else{unsafe{RegDeleteValueW(handle.0,label.as_ptr())}};
  if code!=0&&!(code==2&&new.is_none()){return Err(error(code));}
  if self.read(key,name)?.as_ref()!=new{return Err("登记写入后回读不一致".into());}Ok(())
 }
 fn folder_contract(&mut self)->Result<bool,String>{
  for root in [DIRECTORY,FOLDER]{
   let verb=format!("{root}\\{DEFAULT_VERB}");
   let mut h=ptr::null_mut();let path=wide(&verb);let machine=0x80000002u32 as i32 as isize as H;
   let code=unsafe{RegOpenKeyExW(machine,path.as_ptr(),0,1,&mut h)};
   if code==0{let _key=Key(h);return Ok(false);}if code!=2{return Err(error(code));}
   if !contract_key(HKCU,&verb,&["","FilesMate.Owner"],&["command"])?||!contract_key(HKCU,&format!("{verb}\\command"),&[""],&[])?{return Ok(false);}
  }
  // A delegate, DDE or drop target can take precedence over the command.
  // Check the merged view that ShellExecute will actually read.
  let open=DIRECTORY_OPEN.strip_prefix(r"Software\Classes\").unwrap();
  let command=DIRECTORY_OPEN_COMMAND.strip_prefix(r"Software\Classes\").unwrap();
  Ok(contract_key(HKCR,open,&["","Icon","MultiSelectModel"],&["command"])?
      &&contract_key(HKCR,command,&[""],&[])?)
 }
 fn startup_gate(&mut self)->Result<Gate,String>{
  if let Some(v)=self.read(POLICY,"DisableCurrentUserRun")? {
   if v.kind!=4||v.bytes.len()!=4{return Ok(Gate::Unknown);}
   if v.bytes==1u32.to_le_bytes(){return Ok(Gate::Disabled);}
  }
  // An unpackaged Run entry has no documented StartupTask enablement readback.
  // Do not guess StartupApproved binary flags, overwrite Windows disablement,
  // or claim matching Run bytes prove actual enabled execution.
  Ok(Gate::Unknown)
 }
}

pub(super) fn notify_folder_associations(){
 #[link(name="shell32")]
 unsafe extern "system" {fn SHChangeNotify(event:i32,flags:u32,first:*const c_void,second:*const c_void);}
 const SHCNE_ASSOCCHANGED:i32=0x08000000;
 unsafe{SHChangeNotify(SHCNE_ASSOCCHANGED,0,ptr::null(),ptr::null());}
}
