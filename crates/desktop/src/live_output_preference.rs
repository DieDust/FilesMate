//! Last explicitly selected output parent. A preference is not a lease or permission to write.
//! Read once at startup, then revalidate directory identity on each action, never per render.
use std::{path::{Path,PathBuf},sync::{Mutex,OnceLock},io::{Read,Write},os::windows::fs::MetadataExt};
#[derive(Clone,serde::Serialize,serde::Deserialize)]#[serde(deny_unknown_fields)]
struct Choice{schema:u32,path:PathBuf,volume:u64,object:u64}
struct State{file:PathBuf,choice:Option<Choice>,invalid:bool}
static STATE:OnceLock<Mutex<State>>=OnceLock::new();
fn local(p:&Path)->bool{let s=p.to_string_lossy();let a=s.as_bytes();p.is_absolute()&&a.len()>=3&&a[0].is_ascii_alphabetic()&&a[1]==b':'&&a[2]==92&&!p.components().any(|c|matches!(c,std::path::Component::ParentDir))}
pub(crate) fn init(profile:&Path){STATE.get_or_init(||{
 let file=profile.join("search-index-output-directory.json");
 let parsed=(||->Result<Option<Choice>,()>{let m=match std::fs::symlink_metadata(&file){Ok(m)=>m,Err(e)if e.kind()==std::io::ErrorKind::NotFound=>return Ok(None),_=>return Err(())};if !m.is_file()||m.file_attributes()&0x400!=0||m.len()>32768{return Err(())}
  let mut b=Vec::new();std::fs::File::open(&file).map_err(|_|())?.take(32769).read_to_end(&mut b).map_err(|_|())?;let v:Choice=serde_json::from_slice(&b).map_err(|_|())?;if v.schema!=1||!local(&v.path){return Err(())}Ok(Some(v))})();
 Mutex::new(State{file,invalid:parsed.is_err(),choice:parsed.ok().flatten()})
 });}
pub(crate) fn saved()->Option<PathBuf>{
STATE.get()?.lock().ok()?.choice.as_ref().map(|v|v.path.clone())}
fn identity(path:&Path)->Result<(u64,u64),String>{if !local(path){return Err(fm_settings::localization::tr("请选择本地绝对目录").into())}let meta=std::fs::symlink_metadata(path).map_err(|_|fm_settings::localization::tr("保存位置不存在或不可访问，请重新选择"))?;if !meta.is_dir()||meta.file_attributes()&0x400!=0{return Err(fm_settings::localization::tr("保存位置不是普通本地目录，请重新选择").into())}
 let v=fm_platform_windows::locate(path).map_err(|_|fm_settings::localization::tr("保存位置身份无法验证，请重新选择"))?;Ok((v.id.volume,v.id.object))}
pub(crate) fn check(path:&Path)->Result<(),String>{let Some(x)=STATE.get()else{return Err(fm_settings::localization::tr("保存位置设置尚未就绪").into())};let g=x.lock().map_err(|_|fm_settings::localization::tr("保存位置设置暂不可用"))?;if g.invalid{return Err(fm_settings::localization::tr("上次的保存位置设置损坏，请重新选择").into())}
 if let Some(c)=&g.choice{if c.path==path&&identity(path)?!=(c.volume,c.object){return Err(fm_settings::localization::tr("保存目录或磁盘已更换，请重新选择").into())}}Ok(())}
pub(crate) fn set(path:&Path)->Result<(),String>{let (volume,object)=identity(path)?;let c=Choice{schema:1,path:path.to_owned(),volume,object};let mut g=STATE.get().ok_or(fm_settings::localization::tr("保存位置设置尚未就绪"))?.lock().map_err(|_|fm_settings::localization::tr("保存位置设置暂不可用"))?;
 let t=g.file.with_extension(format!("{}-{}.tmp",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos()));
 let mut f=std::fs::OpenOptions::new().write(true).create_new(true).open(&t).map_err(|_|fm_settings::localization::tr("无法保存索引位置"))?;let bytes=serde_json::to_vec(&c).map_err(|_|fm_settings::localization::tr("索引位置格式错误"))?;let result=(||->std::io::Result<()>{f.write_all(&bytes)?;f.sync_all()?;drop(f);std::fs::rename(&t,&g.file)})();if result.is_err(){let _=std::fs::remove_file(t);return Err(fm_settings::localization::tr("索引位置未保存，原设置保留").into())}g.choice=Some(c);g.invalid=false;Ok(())}
#[cfg(test)]mod tests{use super::*;
 #[test]fn preference_is_local_absolute_and_cannot_traverse(){for invalid in [r"relative",r"Z:relative",r"\\server\share",r"\\?\E:\foo",r"E:\foo\..\bar"]{assert!(!local(Path::new(invalid)),"{invalid}")}for ok in [r"E:\",r"D:\index data",r"C:\测试"]{assert!(local(Path::new(ok)))}}
 #[test]fn malformed_preference_is_not_an_authority(){let s=r#"{"schema":1,"path":"E:\\","volume":5,"object":7,"execute":true}"#;assert!(serde_json::from_str::<Choice>(s).is_err())}
}
