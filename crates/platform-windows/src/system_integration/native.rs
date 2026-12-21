//! Thin Win32 value adapter. Only Plan's finite HKCU targets are accepted.
use super::policy::{Registry,RUN_KEY,VERB_KEY};
use std::{ffi::c_void,ptr};
type H=*mut c_void;
const HKCU:H=0x80000001u32 as i32 as isize as H;
#[link(name="advapi32")]
unsafe extern "system" {
    fn RegOpenKeyExW(key:H,path:*const u16,options:u32,access:u32,out:*mut H)->i32;
    fn RegCreateKeyExW(key:H,path:*const u16,reserved:u32,class:*mut u16,options:u32,access:u32,security:*const c_void,out:*mut H,disposition:*mut u32)->i32;
    fn RegQueryValueExW(key:H,name:*const u16,reserved:*mut u32,kind:*mut u32,data:*mut u8,bytes:*mut u32)->i32;
    fn RegSetValueExW(key:H,name:*const u16,reserved:u32,kind:u32,data:*const u8,bytes:u32)->i32;
    fn RegDeleteValueW(key:H,name:*const u16)->i32;
    fn RegCloseKey(key:H)->i32;
}
#[link(name="shell32")]
unsafe extern "system" {fn ShellExecuteW(hwnd:H,operation:*const u16,file:*const u16,parameters:*const u16,directory:*const u16,show:i32)->H;}
fn wide(s:&str)->Vec<u16>{s.encode_utf16().chain(Some(0)).collect()}
fn error(code:i32)->String{format!("Windows 系统集成失败：{}",std::io::Error::from_raw_os_error(code))}
struct Key(H);impl Drop for Key{fn drop(&mut self){unsafe{RegCloseKey(self.0);}}}
pub(super) struct CurrentUser;
fn allow(key:&str,name:&str)->bool {
    (key==RUN_KEY && name=="FilesMate") || (key==VERB_KEY && matches!(name,""|"FilesMate.Owner"))
        || (key==format!("{VERB_KEY}\\command") && name.is_empty())
}
impl Registry for CurrentUser {
    fn read(&mut self,key:&str,name:&str)->Result<Option<String>,String>{
        if !allow(key,name){return Err("拒绝非 FilesMate 系统集成目标".into());}
        let mut h=ptr::null_mut();let path=wide(key);let name=wide(name);
        let status=unsafe{RegOpenKeyExW(HKCU,path.as_ptr(),0,1,&mut h)};
        if status==2{return Ok(None);}if status!=0{return Err(error(status));}let key=Key(h);
        let mut kind=0;let mut bytes=0;
        let status=unsafe{RegQueryValueExW(key.0,name.as_ptr(),ptr::null_mut(),&mut kind,ptr::null_mut(),&mut bytes)};
        if status==2{return Ok(None);}if status!=0{return Err(error(status));}
        if kind!=1 || bytes<2 || bytes>65536 || bytes%2!=0{return Err("系统集成值不是受支持的 REG_SZ；未更改".into());}
        let mut data=vec![0u16;bytes as usize/2];
        let status=unsafe{RegQueryValueExW(key.0,name.as_ptr(),ptr::null_mut(),&mut kind,data.as_mut_ptr().cast(),&mut bytes)};
        if status!=0{return Err(error(status));}
        if kind!=1 || bytes<2 || bytes%2!=0 || bytes as usize/2>data.len(){return Err("系统集成值读取期间已变化".into());}
        data.truncate(bytes as usize/2);
        if data.pop()!=Some(0) || data.contains(&0){return Err("系统集成值终止符无效；未更改".into());}
        String::from_utf16(&data).map(Some).map_err(|e|e.to_string())
    }
    fn compare_set(&mut self,key:&str,name:&str,expected:Option<&str>,new:Option<&str>)->Result<(),String>{
        if self.read(key,name)?.as_deref()!=expected{return Err("系统集成已被外部修改；未覆盖".into());}
        let mut h=ptr::null_mut();let path=wide(key);let label=wide(name);
        let status=if new.is_some(){unsafe{RegCreateKeyExW(HKCU,path.as_ptr(),0,ptr::null_mut(),0,3,ptr::null(),&mut h,ptr::null_mut())}}
            else{unsafe{RegOpenKeyExW(HKCU,path.as_ptr(),0,3,&mut h)}};
        if status==2 && new.is_none(){return Ok(());}if status!=0{return Err(error(status));}let handle=Key(h);
        // Repeat after opening. Win32 has no atomic value CAS; external writers
        // can still race this final compare. Never recursively remove keys.
        if self.read(key,name)?.as_deref()!=expected{return Err("系统集成写入前已变化；未覆盖".into());}
        let status=if let Some(value)=new{let data=wide(value);unsafe{RegSetValueExW(handle.0,label.as_ptr(),0,1,data.as_ptr().cast(),(data.len()*2) as u32)}}
            else{unsafe{RegDeleteValueW(handle.0,label.as_ptr())}};
        if status!=0 && !(status==2 && new.is_none()){return Err(error(status));}
        if self.read(key,name)?.as_deref()!=new{return Err("系统集成写入回读不一致".into());}Ok(())
    }
}
pub(super) fn open_settings(startup:bool)->Result<(),String>{
    open_settings_page(if startup{"ms-settings:startupapps"}else{"ms-settings:defaultapps"})
        .map_err(|result|format!("Windows 设置打开失败（{result}）"))
}
pub(super) fn open_settings_page(page: &'static str) -> Result<(), isize> {
    let verb=wide("open");let uri=wide(page);
    let result=unsafe{ShellExecuteW(ptr::null_mut(),verb.as_ptr(),uri.as_ptr(),ptr::null(),ptr::null(),1)} as isize;
    if result<=32{Err(result)}else{Ok(())}
}
