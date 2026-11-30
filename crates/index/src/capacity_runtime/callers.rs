//! Caller helpers; cache identity/storage lease must already be retained.
use super::*;
pub fn register_bundled(policy:&Policy)->Result<(),String>{
 let tables=["program_entry","search_entry","program_diagnostic","root_build_intent","index_exclusions","fm_tag_sort"];
 for script in [bundled::SETTINGS,bundled::BUILD_INTENT,bundled::EXCLUSIONS,bundled::TAG_TABLE,bundled::TAG_VIEW,bundled::MFT_SETTINGS_SCHEMA,bundled::MIGRATE,bundled::PROGRAM_SCHEMA]{policy.register_schema_script(script,&tables)?;}
 policy.register_schema_script(&format!("DROP TABLE temp.fm_tag_sort;{}",bundled::TAG_VIEW),&tables)?;
 // Auto-policy caller may remove only inherited defaults, never saved user caps.
 policy.register_schema_script(&bundled::SETTINGS.replace("PRAGMA temp.max_page_count=131072; ",""),&tables)?;
 policy.register_schema_script(&bundled::MFT_SETTINGS_SCHEMA.replace("PRAGMA max_page_count=65536;",""),&tables)?;
 Ok(())
}
#[cfg(windows)]
fn ordinary_dir(path:&Path)->Result<(),String>{let m=std::fs::symlink_metadata(path).map_err(|e|e.to_string())?;
 #[cfg(windows)]{use std::os::windows::fs::MetadataExt;if m.file_attributes()&0x400!=0{return Err("owned TEMP path is a reparse point".into())}}
 if !m.is_dir()||m.file_type().is_symlink(){return Err("owned TEMP path is not an ordinary directory".into())}Ok(())}
#[cfg(windows)]
pub fn open_planned_for_cache(cache:&Path,path:&Path,role:Role)->rusqlite::Result<Opened>{
 // Do not normalize away a reparse point before inspecting it. Existing cache
 // identity checks protect the ancestors; this helper checks its new child.
 ordinary_dir(cache).map_err(sqlerr)?;let cache=cache.canonicalize().map_err(|e|sqlerr(e.to_string()))?;
 let temp=cache.join("sqlite-owned-temp");match std::fs::create_dir(&temp){Ok(())=>{},Err(e)if e.kind()==std::io::ErrorKind::AlreadyExists=>{},Err(e)=>return Err(sqlerr(e.to_string()))}
 ordinary_dir(&temp).map_err(sqlerr)?;
 static FACTORIES:std::sync::OnceLock<Mutex<std::collections::BTreeMap<PathBuf,Arc<Factory>>>>=std::sync::OnceLock::new();
 let factory={let mut map=FACTORIES.get_or_init(||Mutex::new(std::collections::BTreeMap::new())).lock().map_err(|_|sqlerr("factory registry poisoned"))?;
  if let Some(f)=map.get(&cache){f.clone()}else{let f=Arc::new(Factory::windows(&temp).map_err(sqlerr)?);map.insert(cache.clone(),f.clone());f}};
 let opened=factory.open_index(path,role)?;register_bundled(&opened.policy).map_err(sqlerr)?;Ok(opened)
}
#[cfg(windows)]pub fn open_for_cache(cache:&Path,path:&Path,role:Role)->rusqlite::Result<Connection>{Ok(open_planned_for_cache(cache,path,role)?.db)}
#[cfg(not(windows))]pub fn open_for_cache(_cache:&Path,_path:&Path,_role:Role)->rusqlite::Result<Connection>{Err(sqlerr("real Windows storage adapter required"))}
